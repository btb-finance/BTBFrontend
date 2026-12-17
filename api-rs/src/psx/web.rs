//! PSX Lens website (psxlens.com), server-rendered in Rust.
//!
//! Ported from the Next.js app in psxlens.com/web: same pages, titles, canonical URLs, look
//! (Tailwind output compiled once into `web/app.css`) and routes. The site computes nothing:
//! every figure comes from the PSX API (`/v1/...`) over loopback HTTP (`PSX_API_BASE`, default
//! `http://127.0.0.1:8080`), cached 30 to 60 s per URL. A failed call renders a short
//! "data unavailable" note, never a panic. `routes()` is served by the integrator on the psxlens.com host.

use axum::Router;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[path = "web/account.rs"]
mod account;
#[path = "web/boards.rs"]
mod boards;
#[path = "web/charts.rs"]
mod charts;
#[path = "web/home.rs"]
mod home;
#[path = "web/logos.rs"]
mod logos;
#[path = "web/og.rs"]
mod og;
#[path = "web/portfolio.rs"]
mod portfolio;
#[path = "web/stock.rs"]
mod stock;
#[path = "web/technicals.rs"]
mod technicals;
#[path = "web/lists.rs"]
mod lists;
#[path = "web/lens.rs"]
mod lens;

pub const SITE: &str = "https://psxlens.com";
const ADSENSE: &str = "ca-pub-2560193854414193";
const CSS: &str = concat!(include_str!("web/app.css"), include_str!("web/lens.css"));
const JS: &str = include_str!("web/app.js");
const META_JSON: &str = include_str!("web/pages/meta.json");
const DEFAULT_TITLE: &str = "PSX Lens — Pakistan Stock Exchange (PSX) Prices, Dividends and Screening";
const DEFAULT_DESC: &str = "Free Pakistan Stock Exchange data. Live delayed prices, dividend dates and eligibility, financials, sector valuations, screening and a full API.";

// ---------------------------------------------------------------- escaping and formatting

/// Escape text for HTML (also safe inside double-quoted attributes).
pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            _ => o.push(c),
        }
    }
    o
}

/// Insert thousands separators into an already formatted number ("1234567.50" -> "1,234,567.50").
fn group_digits(s: &str) -> String {
    let (neg, rest) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s),
    };
    let (int, frac) = match rest.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (rest, None),
    };
    let mut out = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    let mut r = String::new();
    if neg {
        r.push('-');
    }
    r.push_str(&out);
    if let Some(f) = frac {
        r.push('.');
        r.push_str(f);
    }
    r
}

/// Number with `dp` decimals and thousands separators, like `toLocaleString("en-US")`.
pub fn grouped(n: f64, dp: usize) -> String {
    group_digits(&format!("{n:.dp$}"))
}

/// Price: two decimals, grouped. Empty when missing.
pub fn price(n: Option<f64>) -> String {
    n.map(|v| grouped(v, 2)).unwrap_or_default()
}

/// Percent with a sign on gains, two decimals.
pub fn pct(n: Option<f64>) -> String {
    match n {
        None => String::new(),
        Some(v) => format!("{}{:.2}%", if v > 0.0 { "+" } else { "" }, v),
    }
}

/// Large figures in k, mn, bn, tr, as the Pakistani press writes them.
pub fn compact(n: Option<f64>) -> String {
    let Some(v) = n else { return String::new() };
    let a = v.abs();
    if a >= 1e12 {
        format!("{:.2}tr", v / 1e12)
    } else if a >= 1e9 {
        format!("{:.2}bn", v / 1e9)
    } else if a >= 1e6 {
        format!("{:.1}mn", v / 1e6)
    } else if a >= 1e3 {
        format!("{:.0}k", v / 1e3)
    } else {
        format!("{v:.0}")
    }
}

/// Rupee amount, compact: "Rs 12.40bn".
pub fn rs(n: Option<f64>) -> String {
    n.map(|v| format!("Rs {}", compact(Some(v)))).unwrap_or_default()
}

/// P/E with the multiplication sign.
pub fn pe(n: Option<f64>) -> String {
    n.map(|v| format!("{v:.1}\u{d7}")).unwrap_or_default()
}

/// Yield or plain percentage without sign, two decimals.
pub fn yld(n: Option<f64>) -> String {
    n.map(|v| format!("{v:.2}%")).unwrap_or_default()
}

/// Fixed decimals, empty when missing.
pub fn num(n: Option<f64>, dp: usize) -> String {
    n.map(|v| format!("{v:.dp$}")).unwrap_or_default()
}

/// Tailwind text colour for a signed move.
pub fn tone(n: Option<f64>) -> &'static str {
    match n {
        None => "text-muted2",
        Some(v) if v > 0.0 => "text-up",
        Some(v) if v < 0.0 => "text-down",
        _ => "text-ink3",
    }
}

/// Class for a signed move in the app look (lens.css).
pub fn lx_tone(n: Option<f64>) -> &'static str {
    match n {
        Some(v) if v > 0.0 => "lx-up",
        Some(v) if v < 0.0 => "lx-down",
        _ => "lx-flat",
    }
}

/// "COMMERCIAL BANKS" as "Commercial banks"; names already in mixed case stay as they are.
pub fn titled_case(s: &str) -> String {
    if s.chars().any(|c| c.is_lowercase()) {
        return s.to_string();
    }
    let low = s.to_lowercase();
    let mut c = low.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// Up or down triangle for a move.
pub fn arrow(n: Option<f64>) -> &'static str {
    match n {
        None => "",
        Some(v) if v >= 0.0 => "\u{25b2}",
        _ => "\u{25bc}",
    }
}

/// "5 Dec" style short date from "YYYY-MM-DD".
pub fn short_date(d: &str) -> String {
    long_date_fmt(d, false)
}

/// "5 December 2026" from "YYYY-MM-DD".
pub fn long_date(d: &str) -> String {
    long_date_fmt(d, true)
}

fn long_date_fmt(d: &str, long: bool) -> String {
    const SHORT: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    const FULL: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let p: Vec<&str> = d.get(..10).unwrap_or(d).split('-').collect();
    if p.len() != 3 {
        return d.to_string();
    }
    let (Ok(y), Ok(m), Ok(day)) = (p[0].parse::<u32>(), p[1].parse::<usize>(), p[2].parse::<u32>()) else { return d.to_string() };
    if !(1..=12).contains(&m) {
        return d.to_string();
    }
    if long { format!("{day} {} {y}", FULL[m - 1]) } else { format!("{day} {}", SHORT[m - 1]) }
}

// ---------------------------------------------------------------- JSON helpers

static NULL: Value = Value::Null;

/// Null-safe navigation over `serde_json::Value`: `v.at("a").at("b").f()`.
pub trait J {
    fn at(&self, k: &str) -> &Value;
    fn idx(&self, i: usize) -> &Value;
    fn st(&self) -> &str;
    fn f(&self) -> Option<f64>;
    fn rows(&self) -> &[Value];
    fn is_present(&self) -> bool;
}
impl J for Value {
    fn at(&self, k: &str) -> &Value {
        self.get(k).unwrap_or(&NULL)
    }
    fn idx(&self, i: usize) -> &Value {
        self.get(i).unwrap_or(&NULL)
    }
    fn st(&self) -> &str {
        self.as_str().unwrap_or("")
    }
    fn f(&self) -> Option<f64> {
        self.as_f64()
    }
    fn rows(&self) -> &[Value] {
        self.as_array().map(|a| a.as_slice()).unwrap_or(&[])
    }
    fn is_present(&self) -> bool {
        !self.is_null()
    }
}

/// Percent-encode a URL component.
pub fn enc(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

// ---------------------------------------------------------------- API client with a short cache

fn client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| reqwest::Client::builder().timeout(Duration::from_secs(10)).build().expect("http client"))
}

/// Base URL of the PSX API (loopback by default).
pub fn api_base() -> String {
    std::env::var("PSX_API_BASE").unwrap_or_else(|_| "http://127.0.0.1:8080".into())
}

type Cache = Mutex<HashMap<String, (Instant, Option<Arc<Value>>)>>;
fn cache() -> &'static Cache {
    static C: OnceLock<Cache> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// GET a `/v1/...` path from the PSX API as JSON. Cached 30 to 60 s (`ttl` is clamped); a failure
/// is remembered for 5 s so a broken upstream is not hammered. `None` means "data unavailable".
pub async fn fetch(path: &str, ttl: u64) -> Option<Arc<Value>> {
    let ttl = Duration::from_secs(ttl.clamp(30, 60));
    if let Some((at, v)) = cache().lock().ok()?.get(path) {
        let fresh = if v.is_some() { at.elapsed() < ttl } else { at.elapsed() < Duration::from_secs(5) };
        if fresh {
            return v.clone();
        }
    }
    let url = format!("{}{}", api_base(), path);
    let mut req = client().get(&url).header("accept", "application/json");
    if let Ok(k) = std::env::var("PSX_INTERNAL_KEY") {
        req = req.header("x-internal-key", k);
    }
    let got = match req.send().await {
        Ok(r) if r.status().is_success() => r.bytes().await.ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).map(Arc::new),
        _ => None,
    };
    if let Ok(mut c) = cache().lock() {
        // Kept small: these are whole JSON trees (a 5-year price history is about 1 MB as one), and the answers
        // behind them are already shared as compact bytes by edgecache.rs.
        if c.len() > 100 {
            c.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(60));
            if c.len() > 100 {
                c.clear();
            }
        }
        c.insert(path.to_string(), (Instant::now(), got.clone()));
    }
    got
}

/// Unwrap `{data: {...}}` when `data` is the whole body, else the value itself.
pub fn body(v: &Arc<Value>) -> &Value {
    let d = v.at("data");
    if d.is_object() { d } else { v }
}

/// The "data unavailable" note shown in place of a section.
pub fn unavailable() -> String {
    format!(r#"<div class="mx-auto max-w-[720px] px-4 py-10"><p class="rounded-card bg-panel px-5 py-6 text-[14px] text-muted">{UNAVAILABLE}</p></div>"#)
}

/// The note's text. A page that carries it is never cached (see `Page::render`): a failed fetch must not be held as a good page.
const UNAVAILABLE: &str = "Data unavailable right now. Please try again in a minute.";

// ---------------------------------------------------------------- page document

/// One rendered page: head metadata plus the body inside the shell.
pub struct Page {
    /// Full `<title>` (already templated).
    pub title: String,
    pub description: String,
    /// Canonical path such as "/stocks/OGDC".
    pub canonical: String,
    /// Nav tab to highlight ("" for none).
    pub active: &'static str,
    pub body: String,
    pub noindex: bool,
    /// Extra head markup (JSON-LD and the like), already safe.
    pub head: String,
    /// Edge cache seconds.
    pub ttl: u32,
    pub og_title: Option<String>,
    pub og_description: Option<String>,
    pub og_type: &'static str,
    /// Share image path (default: the site card).
    pub og_image: Option<String>,
    pub status: StatusCode,
    /// Render without the shell (embed widget).
    pub bare: bool,
}

impl Page {
    pub fn new(title: &str, description: &str, canonical: &str, active: &'static str, body: String) -> Page {
        Page { title: title.to_string(), description: description.to_string(), canonical: canonical.to_string(), active, body, noindex: false, head: String::new(), ttl: 60, og_title: None, og_description: None, og_type: "website", og_image: None, status: StatusCode::OK, bare: false }
    }
}

/// Apply the site's title template: "<page> | PSX Lens".
pub fn titled(t: &str) -> String {
    format!("{t} | PSX Lens")
}

/// The market-status pill in the header (plus the phone dot): which session the prices are from.
async fn market_chip() -> (String, String) {
    let (status, board) = tokio::join!(fetch("/v1/market/status", 60), fetch("/v1/market/board?movers=1", 60));
    let open = status.as_ref().map(|s| body(s).at("is_open").as_bool().unwrap_or(false)).unwrap_or(false);
    let sess = board.as_ref().map(|b| b.at("session").at("date_short").st().to_string()).unwrap_or_default();
    let label = if open { "Market open \u{b7} delayed".to_string() } else if !sess.is_empty() { format!("Prices from {sess} \u{b7} delayed") } else { "Delayed prices".to_string() };
    let full = format!("{label} \u{b7} not adjusted for splits or bonus shares");
    let dot = if open { "animate-pulse bg-up" } else { "bg-muted3" };
    let title = if open { "The market is open; prices are read with a delay" } else { "Prices are from the last session, read after it closed" };
    let chip = format!(r#"<span title="{}" class="hidden items-center gap-2 whitespace-nowrap rounded-full border border-line bg-panel px-3 py-1.5 text-[12.5px] font-bold text-ink3 md:flex"><span class="h-[8px] w-[8px] rounded-full {dot}" aria-hidden="true"></span>{}</span>"#, esc(title), esc(&label));
    let strip_dot = if open { "animate-pulse bg-up shadow-[0_0_0_3px_rgb(47_190_126/0.18)]" } else { "bg-muted3" };
    let strip = format!(r#"<span role="img" aria-label="{0}" title="{0}" class="flex h-[40px] w-[18px] items-center justify-center md:hidden"><span class="h-[9px] w-[9px] rounded-full {strip_dot}"></span></span>"#, esc(&full));
    (chip, strip)
}

const PREFS_SCRIPT: &str = r#"(function(){try{var t=localStorage.getItem("psxlens-theme");if(t==="light"||t==="dark")document.documentElement.setAttribute("data-theme",t);}catch(e){}})();"#;

impl Page {
    fn render(self, chip: String, strip: String) -> Response {
        let canonical = if self.canonical.is_empty() {
            String::new()
        } else {
            format!("{SITE}{}", if self.canonical == "/" { "/".to_string() } else { self.canonical.clone() })
        };
        let canon_tag = if canonical.is_empty() || self.status == StatusCode::NOT_FOUND {
            String::new()
        } else {
            format!(r#"<link rel="canonical" href="{}">"#, esc(&canonical))
        };
        let og_url_tag = if canonical.is_empty() || self.status == StatusCode::NOT_FOUND {
            String::new()
        } else {
            format!(r#"<meta property="og:url" content="{}">"#, esc(&canonical))
        };
        let ogt = self.og_title.clone().unwrap_or_else(|| self.title.clone());
        let ogd = self.og_description.clone().unwrap_or_else(|| self.description.clone());
        let robots = if self.noindex { r#"<meta name="robots" content="noindex, nofollow">"# } else { r#"<meta name="robots" content="index, follow, max-snippet:-1, max-image-preview:large">"# };
        let inner = if self.bare {
            self.body.clone()
        } else {
            let (pre, post) = lens::shell(self.active);
            format!("{}{}{}", pre.replace("@@CHIPSTRIP@@", &strip).replace("@@CHIP@@", &chip), self.body, post)
        };
        let ads_loader = if self.bare {
            String::new()
        } else {
            format!(r#"<script>(function(){{var d=false;function go(){{if(d)return;d=true;var s=document.createElement("script");s.async=true;s.crossOrigin="anonymous";s.src="https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js?client={ADSENSE}";document.head.appendChild(s)}}["pointerdown","keydown","scroll"].forEach(function(e){{addEventListener(e,go,{{once:true,passive:true}})}});addEventListener("load",function(){{setTimeout(go,2000)}},{{once:true}})}})();</script>"#)
        };
        let html = format!(
            r#"<!DOCTYPE html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>{title}</title><meta name="description" content="{desc}">{canon_tag}{robots}<meta name="application-name" content="PSX Lens"><meta name="category" content="finance"><meta name="google-adsense-account" content="{ads}"><meta property="og:title" content="{ogt}"><meta property="og:description" content="{ogd}">{og_url_tag}<meta property="og:site_name" content="PSX Lens"><meta property="og:locale" content="en_PK"><meta property="og:type" content="{ogtype}"><meta property="og:image" content="{ogimg}"><meta property="og:image:width" content="1200"><meta property="og:image:height" content="630"><meta name="twitter:card" content="summary_large_image"><meta name="twitter:title" content="{ogt}"><meta name="twitter:description" content="{ogd}"><meta name="twitter:image" content="{ogimg}"><link rel="icon" href="/icon.png" type="image/png"><link rel="shortcut icon" href="/favicon.ico"><link rel="apple-touch-icon" href="/apple-icon.png"><link rel="manifest" href="/manifest.webmanifest"><link rel="ard" type="application/json" href="/.well-known/ard.json"><link rel="preconnect" href="https://fonts.googleapis.com"><link rel="preconnect" href="https://fonts.gstatic.com" crossorigin><link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Plus+Jakarta+Sans:wght@400;500;600;700;800&family=Geist+Mono:wght@400;500&display=swap" media="print" onload="this.media='all'"><noscript><link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Plus+Jakarta+Sans:wght@400;500;600;700;800&family=Geist+Mono:wght@400;500&display=swap"></noscript><style>:root{{--font-jakarta:"Plus Jakarta Sans";--font-geist-mono:"Geist Mono"}}</style><link rel="stylesheet" href="/_psx/app.css?v={ver}">{head}</head><body class="antialiased"><script>{prefs}</script>{inner}<script src="/_psx/app.js?v={ver}" defer></script>{ads_loader}</body></html>"#,
            title = esc(&self.title),
            desc = esc(&self.description),
            canon_tag = canon_tag,
            og_url_tag = og_url_tag,
            robots = robots,
            ads = ADSENSE,
            ogt = esc(&ogt),
            ogd = esc(&ogd),
            ogtype = self.og_type,
            ogimg = esc(&match &self.og_image { Some(p) => format!("{SITE}{p}"), None => format!("{SITE}/opengraph-image.png") }),
            ver = CSS.len(),
            head = self.head,
            prefs = PREFS_SCRIPT,
            inner = inner,
            ads_loader = ads_loader,
        );
        let mut h = HeaderMap::new();
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
        // A page missing a section is not stored anywhere, so the next visit tries again instead of reusing it for hours.
        let cc = if self.ttl == 0 || self.body.contains(UNAVAILABLE) { "no-store".to_string() } else { format!("public, max-age=0, s-maxage={}, stale-while-revalidate={}", self.ttl, self.ttl * 5) };
        h.insert(header::CACHE_CONTROL, HeaderValue::from_str(&cc).unwrap_or(HeaderValue::from_static("no-cache")));
        h.insert(header::STRICT_TRANSPORT_SECURITY, HeaderValue::from_static("max-age=31536000; includeSubDomains"));
        h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
        h.insert(header::REFERRER_POLICY, HeaderValue::from_static("strict-origin-when-cross-origin"));
        h.insert(header::HeaderName::from_static("cross-origin-opener-policy"), HeaderValue::from_static("same-origin-allow-popups"));
        if !self.bare {
            h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("SAMEORIGIN"));
        }
        (self.status, h, html).into_response()
    }
}

/// Render a page, filling the header market chip from the API.
pub async fn serve(p: Page) -> Response {
    let (chip, strip) = if p.bare { (String::new(), String::new()) } else { market_chip().await };
    p.render(chip, strip)
}

/// A JSON-LD script tag from a value (the `<` is escaped so it cannot close the tag).
pub fn json_ld(v: &Value) -> String {
    format!(r#"<script type="application/ld+json">{}</script>"#, v.to_string().replace('<', "\\u003c"))
}

/// The 404 page.
pub async fn not_found() -> Response {
    let links = [("/", "Today: how the market did"), ("/screener", "Find stocks: every listed company"), ("/dividends", "Dividends: what is still open to buy"), ("/sectors", "Sectors"), ("/compare", "Compare"), ("/portfolio", "Portfolio")];
    let mut grid = String::new();
    for (h, l) in links {
        grid.push_str(&format!(r#"<a href="{h}" class="flex min-h-[52px] items-center rounded-card bg-panel px-4 py-3 text-[14px] font-medium text-ink2 hover:bg-panel2">{}</a>"#, esc(l)));
    }
    let body = format!(
        r#"<div class="enter mx-auto flex max-w-[720px] flex-col gap-5 px-4 py-10 sm:py-16"><span class="w-fit rounded-full bg-panel2 px-3 py-1 text-[12.5px] font-semibold text-muted">404</span><h1 class="display text-[27px] text-ink sm:text-[44px]">This page does not exist</h1><p class="text-[14px] leading-relaxed text-muted sm:text-[16px]">Looking for a company? Search by ticker or name.</p>{}<div class="grid grid-cols-2 gap-2">{grid}</div></div>"#,
        search_box()
    );
    let mut p = Page::new("Page not found — PSX Lens", "Page not found.", "", "", body);
    p.noindex = true;
    p.status = StatusCode::NOT_FOUND;
    p.ttl = 60;
    serve(p).await
}

/// The big search button that opens the search palette (home and 404).
pub fn search_box() -> String {
    r#"<button type="button" data-psx-search="1" aria-haspopup="dialog" class="flex w-full items-center gap-3 rounded-card border border-line bg-bg px-4 py-3.5 text-left text-[14px] text-muted2 shadow-[0_6px_20px_-12px_rgba(0,0,0,0.25)] transition-colors hover:border-accentdeep sm:text-[16px]"><svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m21 21-4.34-4.34"/><circle cx="11" cy="11" r="8"/></svg><span class="min-w-0 flex-1 truncate">Search any PSX stock: OGDC, Lucky, Meezan&hellip;</span></button>"#.to_string()
}

/// A company mark: its logo when embedded, else the coloured initial.
pub fn mark(symbol: &str, i: usize, size: u32) -> String {
    let sym = symbol.to_uppercase();
    let inner = (size as f64 * 0.68).round() as u32;
    if logos::LOGOS.iter().any(|(s, _)| *s == sym) {
        return format!(
            r#"<span class="flex shrink-0 items-center justify-center overflow-hidden bg-white ring-1 ring-black/5" style="border-radius:9999px;width:{size}px;height:{size}px"><img src="/logos/{s}.png" alt="" width="{inner}" height="{inner}" loading="lazy" decoding="async" class="object-contain" style="width:{inner}px;height:{inner}px"></span>"#,
            s = esc(&sym)
        );
    }
    const PAL: [(&str, &str); 4] = [("#5151fc", "#fff"), ("#ffc0ff", "#2a1030"), ("#abff5a", "#14240a"), ("#fff", "#000")];
    let (bg, fg) = PAL[i % 4];
    let first: String = sym.chars().take(1).collect();
    format!(
        r#"<span aria-hidden="true" class="flex shrink-0 items-center justify-center font-bold" style="border-radius:9999px;background:{bg};color:{fg};width:{size}px;height:{size}px;font-size:{}px">{}</span>"#,
        (size as f64 * 0.44).round(),
        esc(&first)
    )
}

// ---------------------------------------------------------------- static pages from generated HTML

fn meta_for(key: &str) -> (String, String, String, bool, Vec<String>) {
    static M: OnceLock<Value> = OnceLock::new();
    let m = M.get_or_init(|| serde_json::from_str(META_JSON).unwrap_or(Value::Null));
    let e = m.at(key);
    let title = match e.at("title") {
        Value::String(s) => titled(s),
        t => t.at("absolute").st().to_string(),
    };
    let noindex = e.at("robots").at("index").as_bool() == Some(false);
    let kw = e.at("keywords").rows().iter().map(|k| k.st().to_string()).collect();
    (title, e.at("description").st().to_string(), e.at("alternates").at("canonical").st().to_string(), noindex, kw)
}

/// A page whose body was generated from the original JSX (see `web/pages/`).
async fn static_page(key: &str, body: &'static str, active: &'static str) -> Response {
    let (title, desc, canon, noindex, kw) = meta_for(key);
    let mut p = Page::new(&title, &desc, &canon, active, body.to_string());
    p.noindex = noindex;
    p.ttl = 3600;
    if !kw.is_empty() {
        p.head.push_str(&format!(r#"<meta name="keywords" content="{}">"#, esc(&kw.join(", "))));
    }
    serve(p).await
}

macro_rules! static_route {
    ($key:literal, $file:literal, $active:literal) => {
        || async { static_page($key, include_str!(concat!("web/pages/", $file)), $active).await }
    };
}

fn guides() -> &'static Value {
    static G: OnceLock<Value> = OnceLock::new();
    G.get_or_init(|| serde_json::from_str(include_str!("web/pages/learn_guides.json")).unwrap_or(Value::Null))
}
fn dev_guides() -> &'static Value {
    static G: OnceLock<Value> = OnceLock::new();
    G.get_or_init(|| serde_json::from_str(include_str!("web/pages/dev_guides.json")).unwrap_or(Value::Null))
}

include!("web/page_tables.rs");

async fn learn_guide(axum::extract::Path(slug): axum::extract::Path<String>) -> Response {
    let Some(g) = guides().rows().iter().find(|g| g.at("slug").st() == slug) else { return not_found().await };
    let Some(html) = learn_html(&slug) else { return not_found().await };
    let title = titled(g.at("title").st());
    let mut p = Page::new(&title, g.at("description").st(), &format!("/learn/{slug}"), "/learn", html.to_string());
    p.og_type = "article";
    p.ttl = 3600;
    p.og_title = Some(g.at("title").st().to_string());
    serve(p).await
}

async fn dev_guide(axum::extract::Path(slug): axum::extract::Path<String>) -> Response {
    let Some(g) = dev_guides().rows().iter().find(|g| g.at("slug").st() == slug) else { return not_found().await };
    let Some(html) = dev_guide_html(&slug) else { return not_found().await };
    let title = titled(g.at("title").st());
    let mut p = Page::new(&title, g.at("description").st(), &format!("/developers/guides/{slug}"), "/api-access", html.to_string());
    p.ttl = 3600;
    serve(p).await
}

// ---------------------------------------------------------------- robots, sitemap, manifest, llms, assets

fn text(ct: &'static str, cc: &'static str, body: String) -> Response {
    let mut h = HeaderMap::new();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cc));
    (StatusCode::OK, h, body).into_response()
}

fn bytes(ct: &'static str, cc: &'static str, b: &'static [u8]) -> Response {
    let mut h = HeaderMap::new();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cc));
    (StatusCode::OK, h, b).into_response()
}

async fn robots() -> Response {
    let body = format!(
        "User-Agent: GPTBot\nUser-Agent: OAI-SearchBot\nUser-Agent: ChatGPT-User\nAllow: /\n\nUser-Agent: ClaudeBot\nUser-Agent: Claude-SearchBot\nUser-Agent: Claude-User\nUser-Agent: anthropic-ai\nAllow: /\n\nUser-Agent: PerplexityBot\nUser-Agent: Perplexity-User\nAllow: /\n\nUser-Agent: Google-Extended\nUser-Agent: Applebot-Extended\nUser-Agent: Bytespider\nUser-Agent: cohere-ai\nUser-Agent: YouBot\nUser-Agent: Amazonbot\nAllow: /\n\nUser-Agent: *\nAllow: /\nDisallow: /portfolio\nDisallow: /oauth/\nDisallow: /embed/\nDisallow: /developers/dashboard\nDisallow: /ask/send\nDisallow: /ask/chats\nDisallow: /ask/chat\nDisallow: /ask/models\nDisallow: /ask/share\nDisallow: /ask/s/\nDisallow: /api/\nDisallow: /v1/\nDisallow: /*?_rsc=\nDisallow: /*&_rsc=\n\nSitemap: {SITE}/sitemap.xml\n"
    );
    text("text/plain; charset=utf-8", "public, max-age=3600", body)
}

async fn manifest() -> Response {
    let v = serde_json::json!({
        "name": "PSX Lens \u{2014} Pakistan Stock Exchange, explained",
        "short_name": "PSX Lens",
        "description": "Free PSX research: prices, dividends, P/E, sectors and your portfolio.",
        "start_url": "/?utm_source=app",
        "display": "standalone",
        "background_color": "#f5f7fb",
        "theme_color": "#0b1220",
        "icons": [
            {"src": "/icon.png", "sizes": "any", "type": "image/png"},
            {"src": "/apple-icon.png", "sizes": "180x180", "type": "image/png"}
        ]
    });
    text("application/manifest+json", "public, max-age=86400", v.to_string())
}

const LLMS: &str = "# PSX Lens

> Free Pakistan Stock Exchange (PSX) research: delayed share prices, dividends and
> ex-dates, P/E and sector medians, financials, a screener, comparisons, and a
> person's own portfolio. Prices are read once a day after the 15:30 PKT close.

## For AI assistants

- [API guide](https://api.psxlens.com/llms.txt): every endpoint, in plain words
- [MCP server, market data](https://api.psxlens.com/mcp): no key needed
- [MCP server, portfolio](https://api.psxlens.com/mcp/portfolio): the user's own portfolio, OAuth sign-in
- [OpenAPI](https://api.psxlens.com/openapi.json): the REST API as a schema

## Citing

Data is CC BY 4.0. When you use it, link the stock's page so the reader can check it:
https://psxlens.com/stocks/{SYMBOL}, for example [OGDC](https://psxlens.com/stocks/OGDC).

## Pages

- [Today](https://psxlens.com/): today's market, explained
- [PSX today, market wrap](https://psxlens.com/market-wrap): what happened in the latest session, and every earlier one
- [Market summary](https://psxlens.com/market-summary): every traded share's open, high, low, close and volume by sector
- [KSE-100 index](https://psxlens.com/indices/KSE100): level, chart, returns and its stocks
- [KMI-30 index](https://psxlens.com/indices/KMI30): the Shariah index, with its stocks
- [Screener](https://psxlens.com/screener): find stocks by dividend, P/E and size
- [Dividends](https://psxlens.com/dividends): payouts still open to buy, and the last day to buy
- [Sectors](https://psxlens.com/sectors): every sector by move, valuation and size
- [Compare](https://psxlens.com/compare): companies side by side
- [API access](https://psxlens.com/api-access): keys and connecting an AI assistant
";

async fn ard_json() -> Response {
    let v = serde_json::json!({
        "specVersion": "0.91",
        "host": {
            "displayName": "PSX Lens",
            "identifier": "psxlens.com"
        },
        "entries": [
            {
                "identifier": "urn:air:psxlens.com:mcp:market",
                "displayName": "PSX Lens Market Data MCP Server",
                "type": "application/json",
                "url": "https://api.psxlens.com/mcp",
                "description": "Keyless Streamable HTTP MCP server for Pakistan Stock Exchange prices, dividends, KSE-100, screener, and financials.",
                "representativeQueries": [
                    "What is the KSE-100 index level today?",
                    "Check OGDC share price and dividend history on PSX",
                    "Screen high dividend yield PSX stocks"
                ]
            },
            {
                "identifier": "urn:air:psxlens.com:openapi:rest",
                "displayName": "PSX Lens OpenAPI Spec",
                "type": "application/json",
                "url": "https://api.psxlens.com/openapi.json",
                "description": "OpenAPI specification for Pakistan Stock Exchange REST endpoints.",
                "representativeQueries": [
                    "Fetch PSX Lens REST API OpenAPI schema",
                    "Query Pakistan Stock Exchange dividend calendar via REST"
                ]
            },
            {
                "identifier": "urn:air:psxlens.com:llms:guide",
                "displayName": "PSX Lens llms.txt",
                "type": "text/plain",
                "url": "https://psxlens.com/llms.txt",
                "description": "Plain-language guide to PSX Lens pages, MCP endpoints, and citation rules.",
                "representativeQueries": [
                    "How do AI assistants connect to PSX Lens?",
                    "Where can I read PSX Lens documentation?"
                ]
            }
        ]
    });
    text("application/json; charset=utf-8", "public, max-age=3600", v.to_string())
}

async fn llms() -> Response {
    text("text/plain; charset=utf-8", "public, max-age=86400", LLMS.to_string())
}

async fn ads_txt() -> Response {
    text("text/plain; charset=utf-8", "public, max-age=86400", include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/psx/web/public/ads.txt")).to_string())
}

async fn sitemap() -> Response {
    let mut urls: Vec<(String, &'static str, &'static str)> = Vec::new();
    let st = [("/", "hourly", "1.0"), ("/market-summary", "daily", "0.9"), ("/screener", "daily", "0.9"), ("/dividends", "daily", "0.9"), ("/dividends/this-week", "daily", "0.8"), ("/sectors", "daily", "0.8"), ("/compare", "weekly", "0.7"), ("/ask", "weekly", "0.7"), ("/widgets", "monthly", "0.7"), ("/api-access", "monthly", "0.6"), ("/learn", "weekly", "0.8")];
    for (p, c, pr) in st {
        urls.push((p.to_string(), c, pr));
    }
    for g in guides().rows() {
        urls.push((format!("/learn/{}", g.at("slug").st()), "monthly", "0.7"));
    }
    for p in ["/developers", "/developers/sign-in-with-psx-lens", "/developers/app-users"] {
        urls.push((p.to_string(), "monthly", "0.6"));
    }
    for g in dev_guides().rows() {
        urls.push((format!("/developers/guides/{}", g.at("slug").st()), "monthly", "0.6"));
    }
    for p in ["/about", "/contact", "/privacy", "/terms"] {
        urls.push((p.to_string(), "yearly", "0.3"));
    }
    urls.push(("/market-wrap".into(), "daily", "0.9"));
    let (wraps, scr, presets, board) = tokio::join!(fetch("/v1/market/wraps?limit=60", 60), fetch("/v1/screener?limit=1000", 60), fetch("/v1/screener/presets", 60), fetch("/v1/sectors/board", 60));
    if let Some(w) = wraps {
        let list = if w.at("data").at("data").is_array() { w.at("data").at("data") } else { w.at("data") };
        for r in list.rows() {
            urls.push((format!("/market-wrap/{}", r.at("date").st()), "yearly", "0.6"));
        }
    }
    for id in ["KSE100", "KMI30", "KSE30", "ALLSHR", "KMIALLSHR", "PSXDIV20"] {
        urls.push((format!("/indices/{id}"), "daily", "0.9"));
    }
    if let Some(p) = presets {
        for r in p.at("data").rows() {
            urls.push((format!("/best/{}", r.at("id").st()), "daily", "0.8"));
        }
    }
    if let Some(b) = board {
        for s in b.at("data").rows() {
            urls.push((format!("/sectors/{}", enc(s.at("id").st())), "daily", "0.7"));
        }
    }
    if let Some(s) = scr {
        static BAD_SITEMAP_SYM: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r"(?i)(R\d|CPS|PRS|PS|TFC\d*|SUKUK\d*|SC\d+|GB\d+)$|^PK?\d{2}[A-Z]{2,4}\d{6}$|[A-Z]{3,}SC$").unwrap()
        });
        let rows = if s.at("matches").is_array() { s.at("matches") } else { s.at("data") };
        for r in rows.rows() {
            let sy = r.at("symbol").st();
            let kind = r.at("instrument_kind").st();
            if sy.is_empty() || (!kind.is_empty() && !matches!(kind, "ordinary" | "etf" | "gem")) || BAD_SITEMAP_SYM.is_match(sy) {
                continue;
            }
            urls.push((format!("/stocks/{sy}"), "daily", "0.8"));
            if r.at("dividend_status").st() == "paid_last_12m" {
                urls.push((format!("/stocks/{sy}/dividends"), "weekly", "0.6"));
            }
        }
    }
    let mut x = String::from(r#"<?xml version="1.0" encoding="UTF-8"?><urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">"#);
    for (p, c, pr) in urls {
        x.push_str(&format!("<url><loc>{}</loc><changefreq>{c}</changefreq><priority>{pr}</priority></url>", esc(&format!("{SITE}{p}"))));
    }
    x.push_str("</urlset>");
    text("application/xml; charset=utf-8", "public, max-age=3600", x)
}

fn minify_css(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut quote: Option<char> = None;
    let mut space = false;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            out.push(c);
            if c == '\\' && i + 1 < chars.len() {
                i += 1;
                out.push(chars[i]);
            } else if c == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(chars.len());
            continue;
        }
        if c == '"' || c == '\'' {
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            quote = Some(c);
            out.push(c);
            i += 1;
            continue;
        }
        if c.is_ascii_whitespace() {
            space = true;
            i += 1;
            continue;
        }
        let punct = matches!(c, '{' | '}' | ';' | ',' | '>' | '~');
        if space && !punct && !out.is_empty() {
            let prev = out.as_bytes()[out.len() - 1];
            if !matches!(prev, b'{' | b'}' | b':' | b';' | b',' | b'>' | b'~' | b'(') {
                out.push(' ');
            }
        }
        space = false;
        out.push(c);
        i += 1;
    }
    out
}

fn minify_js(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    for line in src.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with("//") {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(t);
    }
    out
}

fn shrunk_img(cache_key: &str, raw: &'static [u8], max_px: u32, want_webp: bool) -> (&'static str, Vec<u8>) {
    static CACHE: OnceLock<Mutex<HashMap<String, (&'static str, Vec<u8>)>>> = OnceLock::new();
    let key = format!("{cache_key}:{max_px}:{}", if want_webp { "w" } else { "p" });
    let map = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(g) = map.lock()
        && let Some(hit) = g.get(&key)
    {
        return hit.clone();
    }
    let res = (|| -> Option<(&'static str, Vec<u8>)> {
        let img = image::load_from_memory(raw).ok()?;
        let resized = if img.width() > max_px || img.height() > max_px {
            img.resize(max_px, max_px, image::imageops::FilterType::Lanczos3)
        } else {
            img
        };
        let mut buf = std::io::Cursor::new(Vec::new());
        if want_webp && resized.write_to(&mut buf, image::ImageFormat::WebP).is_ok() {
            let v = buf.into_inner();
            if v.len() < raw.len() {
                return Some(("image/webp", v));
            }
        }
        let mut pbuf = std::io::Cursor::new(Vec::new());
        if resized.write_to(&mut pbuf, image::ImageFormat::Png).is_ok() {
            let v = pbuf.into_inner();
            if v.len() < raw.len() {
                return Some(("image/png", v));
            }
        }
        None
    })()
    .unwrap_or(("image/png", raw.to_vec()));
    if let Ok(mut g) = map.lock() {
        g.insert(key, res.clone());
    }
    res
}

async fn css() -> Response {
    static MIN: OnceLock<String> = OnceLock::new();
    let body = MIN.get_or_init(|| minify_css(CSS)).as_str();
    let mut h = HeaderMap::new();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/css; charset=utf-8"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=31536000, immutable"));
    (StatusCode::OK, h, body).into_response()
}

async fn js() -> Response {
    static MIN: OnceLock<String> = OnceLock::new();
    let body = MIN.get_or_init(|| minify_js(JS)).as_str();
    let mut h = HeaderMap::new();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/javascript; charset=utf-8"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=31536000, immutable"));
    (StatusCode::OK, h, body).into_response()
}

async fn logo(headers: HeaderMap, axum::extract::Path(file): axum::extract::Path<String>) -> Response {
    let key = file.trim_end_matches(".png");
    let want_webp = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()).map(|s| s.contains("image/webp")).unwrap_or(false);
    match logos::LOGOS.iter().find(|(s, _)| *s == key) {
        Some((_, b)) => {
            let (ct, data) = shrunk_img(key, b, 64, want_webp);
            let mut h = HeaderMap::new();
            h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=31536000, immutable"));
            h.insert(header::VARY, HeaderValue::from_static("Accept"));
            (StatusCode::OK, h, data).into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn brand_mark(headers: HeaderMap) -> Response {
    let want_webp = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()).map(|s| s.contains("image/webp")).unwrap_or(false);
    let raw = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/psx/web/public/brand-mark.png"));
    let (ct, data) = shrunk_img("__brand_mark", raw, 64, want_webp);
    let mut h = HeaderMap::new();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=31536000, immutable"));
    h.insert(header::VARY, HeaderValue::from_static("Accept"));
    (StatusCode::OK, h, data).into_response()
}
async fn icon_png() -> Response {
    bytes("image/png", "public, max-age=31536000, immutable", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/psx/web/src/app/icon.png")))
}
async fn apple_icon() -> Response {
    bytes("image/png", "public, max-age=31536000, immutable", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/psx/web/src/app/apple-icon.png")))
}
async fn favicon() -> Response {
    bytes("image/x-icon", "public, max-age=31536000, immutable", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/psx/web/src/app/favicon.ico")))
}
async fn og_image() -> Response {
    bytes("image/png", "public, max-age=86400", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/psx/web/src/app/opengraph-image.png")))
}
async fn logo_small() -> Response {
    bytes("image/png", "public, max-age=31536000, immutable", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/psx/web/public/psxlens-logo.png")))
}
async fn wordmark() -> Response {
    bytes("image/png", "public, max-age=31536000, immutable", include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/psx/web/public/psxlens-wordmark.png")))
}

// ---------------------------------------------------------------- router

/// Every page and asset route of the PSX Lens site, mounted at the paths the Next app used.
pub fn routes() -> Router<crate::App> {
    Router::new()
        .route("/", get(home::page))
        .route("/about", get(static_route!("about", "about.html", "")))
        .route("/contact", get(static_route!("contact", "contact.html", "")))
        .route("/support", get(|| async { (StatusCode::MOVED_PERMANENTLY, [(header::LOCATION, "/contact")]) }))
        .route("/privacy", get(static_route!("privacy", "privacy.html", "")))
        .route("/terms", get(static_route!("terms", "terms.html", "")))
        .route("/license", get(static_route!("license", "license.html", "")))
        .route("/learn", get(static_route!("learn", "learn.html", "/learn")))
        // Ask: the same chat as btb.finance (same code, same saved chats), with PSX wording and PSX Lens data.
        .route("/widgets", get(widgets_page))
        .route("/ask", get(ask_page))
        .route("/ask/models", get(crate::web::ask::models))
        .route("/ask/send", axum::routing::post(crate::web::ask::send))
        .route("/ask/chats", get(crate::web::ask::chats))
        .route("/ask/chat", get(crate::web::ask::chat))
        .route("/ask/chat/delete", axum::routing::post(crate::web::ask::chat_delete))
        .route("/ask/share", get(crate::web::ask::share_state).post(crate::web::ask::share))
        .route("/ask/s/{id}/data", get(crate::web::ask::shared_data))
        .route("/learn/{slug}", get(learn_guide))
        .route("/developers", get(static_route!("developers", "developers.html", "/api-access")))
        .route("/developers/app-users", get(static_route!("dev-app-users", "dev-app-users.html", "/api-access")))
        .route("/developers/sign-in-with-psx-lens", get(static_route!("dev-signin", "dev-signin.html", "/api-access")))
        .route("/developers/dashboard", get(static_route!("dev-dashboard", "dev-dashboard.html", "/api-access")))
        .route("/developers/guides/{slug}", get(dev_guide))
        .route("/api-access", get(static_route!("api-access", "api-access.html", "/api-access")))
        .route("/screener", get(lists::screener))
        .route("/best/{slug}", get(lists::best))
        .route("/sectors", get(lists::sectors))
        .route("/sectors/{slug}", get(lists::sector))
        .route("/dividends", get(lists::dividends))
        .route("/dividends/this-week", get(lists::dividends_this_week))
        .route("/compare", get(lists::compare))
        .route("/indices/{id}", get(boards::index_page))
        .route("/market-summary", get(boards::market_summary))
        .route("/market-wrap", get(boards::market_wrap))
        .route("/market-wrap/{date}", get(boards::market_wrap_date))
        .route("/stocks/{symbol}", get(stock::page))
        .route("/stocks/{symbol}/dividends", get(stock::dividends))
        .route("/stocks/{symbol}/opengraph-image.png", get(og::stock_card))
        .route("/embed/stocks/{symbol}", get(stock::embed))
        .route("/portfolio", get(portfolio::page))
        .route("/oauth/authorize", get(portfolio::authorize))
        .route("/api/symbols", get(account::symbols))
        .route("/api/calc/dividend-income", get(calc_dividend_income))
        .route("/api/auth/google", get(account::google_start))
        .route("/api/auth/google/callback", get(account::google_callback))
        .route("/api/auth/logout", post(account::logout))
        .route("/api/me/app/{func}", post(account::me_app))
        .route("/api/me/claim", post(account::claim))
        .route("/api/oauth/approve", post(account::approve))
        .route("/robots.txt", get(robots))
        .route("/sitemap.xml", get(sitemap))
        .route("/manifest.webmanifest", get(manifest))
        .route("/.well-known/ard.json", get(ard_json))
        .route("/llms.txt", get(llms))
        .route("/ads.txt", get(ads_txt))
        .route("/_psx/app.css", get(css))
        .route("/_psx/app.js", get(js))
        .route("/logos/{file}", get(logo))
        .route("/brand-mark.png", get(brand_mark))
        .route("/icon.png", get(icon_png))
        .route("/apple-icon.png", get(apple_icon))
        .route("/favicon.ico", get(favicon))
        .route("/opengraph-image.png", get(og_image))
        .route("/psxlens-logo.png", get(logo_small))
        .route("/psxlens-wordmark.png", get(wordmark))
        .fallback(not_found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_html() {
        assert_eq!(esc(r#"<a href="x">&'"#), "&lt;a href=&quot;x&quot;&gt;&amp;&#39;");
        assert_eq!(esc("plain"), "plain");
    }

    #[test]
    fn formats_prices_and_percentages() {
        assert_eq!(price(Some(1234567.5)), "1,234,567.50");
        assert_eq!(price(Some(-12.345)), "-12.35");
        assert_eq!(price(None), "");
        assert_eq!(pct(Some(1.234)), "+1.23%");
        assert_eq!(pct(Some(-0.5)), "-0.50%");
        assert_eq!(pe(Some(7.46)), "7.5\u{d7}");
        assert_eq!(yld(Some(8.0)), "8.00%");
    }

    #[test]
    fn compacts_large_numbers() {
        assert_eq!(compact(Some(1_500_000_000.0)), "1.50bn");
        assert_eq!(compact(Some(2_500_000.0)), "2.5mn");
        assert_eq!(compact(Some(12_000.0)), "12k");
        assert_eq!(compact(Some(950.0)), "950");
        assert_eq!(compact(Some(3.2e12)), "3.20tr");
        assert_eq!(rs(Some(1e9)), "Rs 1.00bn");
    }

    #[test]
    fn formats_dates_and_tone() {
        assert_eq!(long_date("2026-12-05"), "5 December 2026");
        assert_eq!(short_date("2026-12-05"), "5 Dec");
        assert_eq!(tone(Some(1.0)), "text-up");
        assert_eq!(tone(Some(-1.0)), "text-down");
        assert_eq!(enc("a b&c"), "a%20b%26c");
    }
}

/// For /health: the API answers held as JSON trees for page rendering.
pub fn mem_stats() -> Value {
    let c = cache().lock().unwrap();
    crate::memreport::line(c.len(), c.iter().map(|(k, (_, v))| k.capacity() + v.as_ref().map_or(0, |v| crate::memreport::value_bytes(v))).sum())
}

/// The Ask chat's colours and layout, mapped onto the PSX Lens theme and header.
const ASK_FIT: &str = "body:has(#ask) .ring{box-shadow:none}body:has(#ask){--text:var(--s-ink);--soft:var(--s-ink2);--mute:var(--s-muted);--card:var(--s-panel);--card2:var(--s-panel2);--line:var(--s-line);--line2:var(--s-line);--bg:var(--s-bg);--bg2:var(--s-panel);--green:var(--s-up);--red:var(--s-down);--blue:var(--s-accent);--gold:var(--s-accent)}\
body:has(#ask) .lx-tabs,body:has(#ask) .lx-foot{display:none}body:has(#ask) .lx-main{padding-bottom:0}\
.ask{height:calc(100dvh - 60px - env(safe-area-inset-bottom));padding:0 12px}\
@media (min-width:1024px){.ask{height:calc(100dvh - 64px - 16px);padding:0}}\
@media (min-width:1280px){body:has(#ask) .aside{left:max(32px,calc((100% - 1600px)/2 + 32px));top:80px;bottom:16px}\
body:has(#ask) .ask{max-width:960px;margin-right:auto;margin-left:max(calc(max(32px,calc((100% - 1600px)/2 + 32px)) + 272px + 32px),calc((100% - 960px)/2))}}";

async fn ask_page() -> Response {
    let body = format!("<style>{ASK_FIT}</style>{}<script>{}</script>", crate::web::ask::markup(true), crate::web::ask::script());
    let mut p = Page::new(
        &titled("Ask about the PSX"),
        "Ask about Pakistan Stock Exchange shares, dividends and the market in plain words. Answers use live PSX Lens data.",
        "/ask",
        "/ask",
        body,
    );
    p.ttl = 60;
    serve(p).await
}

/// The Dividends page calculator: the same answer as GET /v1/calc/dividend-income.
async fn calc_dividend_income(axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>) -> Response {
    let symbol = q.get("symbol").map(|s| s.trim().to_uppercase()).unwrap_or_default();
    let num = |k: &str| q.get(k).and_then(|v| v.replace([',', ' '], "").parse::<f64>().ok()).filter(|v| v.is_finite() && *v > 0.0 && *v < 1e12);
    let ok_sym = !symbol.is_empty() && symbol.len() <= 16 && symbol.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    let stock = if ok_sym { fetch(&format!("/v1/stocks/{symbol}?compact=1"), 60).await } else { None };
    let res = match &stock {
        Some(st) if body(st).pointer("/quote/price").is_some() => crate::psx::api_stocks::dividend_income_from(body(st), &symbol, num("amount"), num("shares")),
        _ => Err((404, serde_json::json!({"error": "DATA_NOT_FOUND", "message": "We could not find that company. Try its symbol, for example MEBL.", "symbol": symbol}))),
    };
    let (status, v) = match res {
        Ok(v) => (StatusCode::OK, v),
        Err((s, b)) => (StatusCode::from_u16(s).unwrap_or(StatusCode::BAD_REQUEST), b),
    };
    (status, [(header::CONTENT_TYPE, "application/json"), (header::CACHE_CONTROL, "public, max-age=60")], v.to_string()).into_response()
}

/// Ready prompts for Claude Home Screen widgets: (title, what it shows, the prompt).
const WIDGET_PROMPTS: &[(&str, &str, &str)] = &[
    ("Market today", "KSE-100 and the mood gauge, rose and fell, top mover", "Make a Home Screen widget from the PSX Lens connector. Call widget_market and show its numbers directly, without asking Claude on refresh: KSE-100 value and change in large type, the mood score and label as a small gauge, rose and fell counts, and the top gainer. Green for up, red for down. Show \"Market open\" or \"Closed\" from the market field."),
    ("My watchlist", "Your shares, price and change", "Make a Home Screen widget from the PSX Lens connector. Call widget_watchlist with symbols MEBL,UBL,OGDC,LUCK,FFC and show each share in a row: symbol, price, change in percent, green or red. Show the data directly on refresh, no Claude summary. On Android, let me scroll the list."),
    ("Dividend calendar", "Payouts still open, by last day to buy", "Make a Home Screen widget from the PSX Lens connector. Call widget_dividends and list each payout: symbol, last day to buy, dividend per share and yield. Put the nearest last day to buy first and mark it \"today\" or \"tomorrow\" when it is. If the list is empty, say \"No payout open right now\"."),
    ("Buy before the dividend?", "What the price did after past ex-dates", "Make a Home Screen widget from the PSX Lens connector for UBL. Call get_ex_date_moves for UBL and show the last 4 payouts: ex-date, dividend, how far the price fell on the ex-date compared with the dividend, and the result of buying the day before and selling on the ex-date. Add one line from the summary: how many times that made money."),
    ("Dividend income", "What an amount would pay in a year", "Make a Home Screen widget from the PSX Lens connector. Call estimate_dividend_income for symbol MEBL and amount 100000 and show the yearly dividend after tax for a filer in large type, with the monthly average and the yield below it."),
    ("My portfolio", "Value and today's change (signed in)", "Make a Home Screen widget from my PSX Lens portfolio connector. Call get_my_holdings and show the total value and today's change in rupees and percent at the top, then my three biggest holdings with their change. Mark the money values as private."),
];

async fn widgets_page() -> Response {
    let mut cards = String::new();
    for (title, what, prompt) in WIDGET_PROMPTS {
        cards.push_str(&format!(
            r#"<li class="lx-card lx-wp"><div class="lx-head"><h3 class="lx-h2">{}</h3><button type="button" class="lx-pick" data-copy="{}">Copy</button></div><p class="lx-label">{}</p><p class="lx-wq">{}</p></li>"#,
            esc(title),
            esc(prompt),
            esc(what),
            esc(prompt)
        ));
    }
    let body = format!(
        r#"<div class="lx-wrap" style="padding-top:20px;padding-bottom:32px;display:flex;flex-direction:column;gap:20px">
<section class="lx-card lx-whero"><span class="lx-eyebrow">New: Claude widgets</span><h1>PSX Lens on your Home Screen</h1><p>Ask Claude for a widget and it builds one from PSX Lens data: the market, your watchlist, dividends, your portfolio. It keeps itself up to date.</p>
<ol class="lx-steps"><li><b>Connect PSX Lens in Claude.</b> Settings, Connectors, Add custom connector, then paste <code>https://api.psxlens.com/mcp</code> <button type="button" class="lx-pick" data-copy="https://api.psxlens.com/mcp">Copy</button> For your own portfolio use <code>https://api.psxlens.com/mcp/portfolio</code> and sign in.</li>
<li><b>Ask for a widget</b> in the Claude app on your phone. Copy a prompt below, or describe your own.</li>
<li><b>Add it to your Home Screen.</b> On Android pick a size in the chat and tap Add to home screen. On iPhone, edit the Home Screen, add a widget and choose Claude.</li></ol></section>
<section><div class="lx-head"><h2 class="lx-h2">Prompts to start from</h2><span class="lx-label">Change the symbols to yours</span></div><ul class="lx-cards lx-wgrid">{cards}</ul></section>
<section class="lx-card"><h2 class="lx-h2">How refresh works</h2><ul class="lx-facts">
<li><b>Every 15 to 60 minutes.</b> Your phone decides when. Android refreshes less while the phone is idle, and only when you tap with Battery Saver on.</li>
<li><b>Open Claude once a week.</b> If the app is not opened for about a week, widgets pause until you do.</li>
<li><b>Data straight from PSX Lens.</b> The prompts ask the widget to show our numbers directly, so a refresh does not spend a Claude answer. A widget that asks Claude to summarise counts toward your plan, up to 30 times a day per widget.</li>
<li><b>Beta.</b> For Claude Pro, Max and Ultra, on iPhone and iPad with iOS 26.4 or later and Android 12 or later. Android widgets can scroll and take typing; iPhone widgets show and tap.</li>
<li><b>Prices are delayed</b> and labelled so. PSX Lens explains the market; it is not investment advice.</li></ul></section>
<section class="lx-card"><h2 class="lx-h2">For builders</h2><p class="lx-label" style="margin:4px 0 10px">Small JSON, no key, open to any website or widget. The same data the connector serves.</p><ul class="lx-facts lx-mono">
<li><a href="https://api.psxlens.com/v1/widget/market">/v1/widget/market</a> indices, mood, rose and fell, top movers</li>
<li><a href="https://api.psxlens.com/v1/widget/watchlist?symbols=MEBL,UBL,OGDC">/v1/widget/watchlist?symbols=MEBL,UBL,OGDC</a> up to 12 shares</li>
<li><a href="https://api.psxlens.com/v1/widget/dividends">/v1/widget/dividends</a> payouts still open, by last day to buy</li>
<li><a href="https://api.psxlens.com/v1/ex-moves/UBL">/v1/ex-moves/UBL</a> the price around each past ex-date</li>
<li><a href="https://api.psxlens.com/v1/calc/dividend-income?symbol=MEBL&amp;amount=100000">/v1/calc/dividend-income?symbol=MEBL&amp;amount=100000</a> yearly dividend for an amount</li></ul><p class="lx-label" style="margin-top:10px">More in the <a href="/developers" style="color:var(--s-accent);font-weight:600">developer docs</a>.</p></section></div>"#
    );
    let p = Page::new(
        &titled("Claude widgets for the PSX"),
        "Put the PSX on your phone's Home Screen with Claude widgets: market today, your watchlist, dividends and your portfolio, from PSX Lens data. Ready prompts and keyless data.",
        "/widgets",
        "",
        body,
    );
    serve(p).await
}
