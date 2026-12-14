//! Screener, ready-made screens, sectors, dividends and compare.

use super::*;
use axum::extract::{Path, Query, RawQuery};

type Q = Query<HashMap<String, String>>;

fn title_case(s: &str) -> String {
    let mut out = String::new();
    let mut start = true;
    for c in s.to_lowercase().chars() {
        if start && c.is_alphanumeric() {
            out.extend(c.to_uppercase());
            start = false;
        } else {
            out.push(c);
            if !(c.is_alphanumeric() || c == '_') {
                start = true;
            }
        }
    }
    out
}

fn rows_of(v: &Value) -> &[Value] {
    if v.at("matches").is_array() { v.at("matches").rows() } else { v.at("data").rows() }
}

fn n0(v: &Value) -> String {
    v.f().map(|n| format!("{n:.0}")).unwrap_or_default()
}

const CHIP_ON: &str = "inline-flex h-[34px] items-center gap-1.5 whitespace-nowrap rounded-[10px] px-2.5 text-[12.5px] font-semibold transition-colors sm:px-3 bg-ink text-bg";
const CHIP_OFF: &str = "inline-flex h-[34px] items-center gap-1.5 whitespace-nowrap rounded-[10px] px-2.5 text-[12.5px] font-semibold transition-colors sm:px-3 bg-panel2 text-ink3 hover:text-ink";

fn seg_item(on: bool) -> &'static str {
    if on {
        "inline-flex h-[32px] items-center gap-1.5 whitespace-nowrap rounded-[9px] px-2.5 text-[12.5px] font-semibold transition-colors bg-bg text-ink shadow-sm"
    } else {
        "inline-flex h-[32px] items-center gap-1.5 whitespace-nowrap rounded-[9px] px-2.5 text-[12.5px] font-semibold transition-colors text-muted hover:text-ink"
    }
}

const SEG_WRAP: &str = "inline-flex max-w-full flex-wrap items-center gap-0.5 rounded-[12px] bg-panel2 p-[3px]";

// ---------------------------------------------------------------- screener

const WISHES: [(&str, &str, &str); 7] = [
    ("pays", "Pay a dividend", "dividend_yield_min=0.01"),
    ("high", "Pay 8%+ a year", "dividend_yield_min=8"),
    ("cheap", "Look cheap (P/E under 10)", "pe_min=0.01&pe_max=10"),
    ("big", "Are very big", "market_cap_min=100000000000"),
    ("low", "Are near their 1-year low", "pos_52w_max=33"),
    ("halal", "Are Shariah-compliant", "shariah=true"),
    ("steady", "Move less than the market", "beta_max=0.8"),
];
const ORDERS: [(&str, &str); 4] = [("yield", "Most paid"), ("pe", "Cheapest"), ("cap", "Biggest"), ("gain", "Best today")];

#[derive(Clone, Default)]
struct Find {
    w: Option<String>,
    o: Option<String>,
    every: Option<String>,
    fn_: Option<String>,
    sec: Option<String>,
}

/// The screener state a control would move to: the current query with one setting changed.
fn find_params(p: &Find, w: Option<&str>, o: Option<&str>, every: Option<&str>, fnn: Option<&str>, sec: Option<&str>) -> Vec<(String, String)> {
    let mut u: Vec<(String, String)> = Vec::new();
    let mut push = |k: &str, cur: &Option<String>, change: Option<&str>| {
        let v = change.map(|s| s.to_string()).or_else(|| cur.clone());
        if let Some(v) = v.filter(|v| !v.is_empty()) {
            u.push((k.into(), v));
        }
    };
    push("w", &p.w, w);
    push("o", &p.o, o);
    push("every", &p.every, every);
    push("sec", &p.sec, sec);
    if let Some(f) = fnn {
        u.push(("fn".into(), f.into()));
    }
    u
}

/// A screener control as a GET form, not a link.
///
/// As links, every chip pointed at another filter combination, and each of those pages linked to more: crawlers
/// walked the combinations without end (ClaudeBot alone made 345k /screener requests on 2026-12-13). Crawlers do
/// not submit forms, so they now see one /screener page, while a click still loads the same URL as before, with no
/// script needed. Nothing is blocked: every company stays linked from the results and the sitemap.
fn find_control(params: &[(String, String)], class: &str, attrs: &str, inner: &str) -> String {
    let hidden: String = params.iter().map(|(k, v)| format!(r#"<input type="hidden" name="{}" value="{}">"#, esc(k), esc(v))).collect();
    format!(r#"<form method="get" action="/screener#find" style="display:contents">{hidden}<button type="submit" class="cursor-pointer {class}"{attrs}>{inner}</button></form>"#)
}

/// `/screener`: "find companies that fit what you want".
pub async fn screener(Query(q): Q) -> Response {
    let p = Find { w: q.get("w").cloned(), o: q.get("o").cloned(), every: q.get("every").cloned(), fn_: q.get("fn").cloned(), sec: q.get("sec").cloned() };
    let sec = p.sec.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let default_w = if sec.is_some() { "none" } else { "pays" };
    let on: Vec<String> = p.w.as_deref().unwrap_or(default_w).split(',').filter(|x| WISHES.iter().any(|w| w.0 == *x)).map(String::from).collect();
    let order = p.o.as_deref().filter(|o| ORDERS.iter().any(|x| x.0 == *o)).unwrap_or("yield").to_string();
    let all = p.every.as_deref() == Some("1") || (sec.is_some() && p.every.as_deref() != Some("0"));
    let n = p.fn_.as_deref().and_then(|v| v.parse::<usize>().ok()).unwrap_or(24).clamp(24, 200);
    let mut parts: Vec<String> = WISHES.iter().filter(|w| on.iter().any(|x| x == w.0) && !(w.0 == "pays" && on.iter().any(|x| x == "high"))).map(|w| w.2.to_string()).collect();
    if !all {
        parts.push("inside_kse100=true".into());
    }
    if let Some(s) = sec {
        parts.push(format!("sectors={}", enc(s)));
    }
    parts.push(format!("sort={}", enc(&order)));
    parts.push(format!("limit={n}"));
    let scr_path = format!("/v1/screener?{}", parts.join("&"));
    let (res, presets) = tokio::join!(fetch(&scr_path, 60), fetch("/v1/screener/presets", 60));
    let empty = Value::Null;
    let rv: &Value = res.as_deref().unwrap_or(&empty);
    let rows = rows_of(rv);
    let total = rv.at("total").f().unwrap_or(rows.len() as f64) as usize;
    let mut b = String::from(r#"<section id="find" class="mx-auto flex max-w-[1200px] scroll-mt-20 flex-col gap-5 px-4 pb-8 pt-5 sm:px-6 sm:pt-7"><h1 class="display text-[20px] text-ink sm:text-[26px]">Find stocks</h1><p class="-mt-3 text-[14px] text-muted">Tick what you want; the list shows the companies that fit all of it.</p>"#);
    if let Some(pr) = presets.as_ref().filter(|p| !p.at("data").rows().is_empty()) {
        b.push_str(r#"<nav aria-label="Ready-made screens" class="flex flex-wrap items-center gap-1.5"><span class="pr-1 text-[12.5px] font-semibold text-muted2">Ready-made:</span>"#);
        for x in pr.at("data").rows() {
            b.push_str(&format!(r#"<a href="/best/{}" class="{CHIP_OFF}">{}</a>"#, esc(x.at("id").st()), esc(x.at("title").st())));
        }
        b.push_str("</nav>");
    }
    b.push_str(r#"<div class="flex flex-col gap-3"><div class="flex flex-wrap items-center gap-1.5">"#);
    if let Some(s) = sec {
        b.push_str(&find_control(&find_params(&p, None, None, None, None, Some("")), CHIP_ON, &format!(r#" aria-label="Remove the {} filter""#, esc(s)), &format!(r#"{} <span aria-hidden="true">&#10005;</span>"#, esc(&title_case(s)))));
    }
    for (id, label, _) in WISHES {
        let sel = on.iter().any(|x| x == id);
        let mut next: Vec<String> = on.clone();
        if sel {
            next.retain(|x| x != id);
        } else {
            next.push(id.to_string());
        }
        let nw = if next.is_empty() { "none".to_string() } else { next.join(",") };
        let tick = if sel { r##"<svg width="8" height="8" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="3.6" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12l5 5 9-10"/></svg>"## } else { "" };
        b.push_str(&find_control(
            &find_params(&p, Some(&nw), None, None, None, None),
            if sel { CHIP_ON } else { CHIP_OFF },
            &format!(r#" aria-pressed="{sel}""#),
            &format!(r#"<span class="flex h-[14px] w-[14px] shrink-0 items-center justify-center rounded-full border-[1.5px] {}" aria-hidden="true">{tick}</span>{}"#, if sel { "border-bg bg-up" } else { "border-muted3" }, esc(label)),
        ));
    }
    b.push_str(&format!(
        r#"</div><div class="flex flex-wrap items-center gap-3 pt-1"><span class="text-[14px] text-ink3"><strong class="tnum text-[16px] text-ink">{total}</strong> {} {}</span>{}<div class="{SEG_WRAP} sm:ml-auto" role="group" aria-label="Order by">"#,
        if sec.is_some() { "" } else if all { "listed" } else { "KSE-100" },
        if total == 1 { "company matches" } else { "companies match" },
        find_control(&find_params(&p, None, None, Some(if all { "0" } else { "1" }), None, None), "text-[13px] font-bold text-accent hover:underline", "", if all { "Only the KSE-100" } else { "Search every listed share" })
    ));
    for (id, label) in ORDERS {
        b.push_str(&find_control(&find_params(&p, None, Some(id), None, None, None), seg_item(id == order), &format!(r#" aria-pressed="{}""#, id == order), label));
    }
    b.push_str("</div></div></div>");
    if rows.is_empty() {
        b.push_str(r#"<div class="flex flex-col items-center gap-1.5 rounded-card border-2 border-dashed border-line bg-panel px-5 py-10 text-center"><strong class="text-[14px] font-extrabold text-ink">Nothing fits all of those at once.</strong><span class="text-[13px] text-muted">Turn one off; each extra wish narrows the list.</span></div>"#);
    } else {
        b.push_str(r#"<div class="grid grid-cols-1 gap-3 sm:gap-4 md:grid-cols-2 xl:grid-cols-3">"#);
        for (i, r) in rows.iter().enumerate() {
            let cp = r.at("change_pct").f().or(r.at("daily_change_pct").f());
            let up = cp.unwrap_or(0.0) >= 0.0;
            let dy = r.at("dividend_yield").f();
            let pe_v = r.at("pe_ttm").f().or(r.at("pe").f());
            let ytxt = dy.filter(|v| *v > 0.0).map(|v| format!("{v:.1}%")).unwrap_or_default();
            let yw = dy.filter(|v| *v > 0.0).map(|v| (v / 20.0 * 100.0).min(100.0)).unwrap_or(0.0);
            let ptxt = match pe_v {
                Some(v) if v > 0.0 && v <= 100.0 => format!("{v:.1}"),
                _ => if r.at("pe_status").st() == "loss" { "Loss".into() } else { String::new() },
            };
            let pw = pe_v.filter(|v| *v > 0.0).map(|v| (v / 25.0 * 100.0).min(100.0)).unwrap_or(0.0);
            let chg = cp.map(|c| format!(r#"<span class="tnum text-[12.5px] font-bold {}">{} {}</span>"#, if up { "text-up" } else { "text-down" }, if up { "\u{25b2}" } else { "\u{25bc}" }, pct(Some(c)))).unwrap_or_default();
            b.push_str(&format!(
                r#"<a href="/stocks/{s}" class="pop flex flex-col gap-3 rounded-card border border-line bg-panel p-4 hover:border-accent/40 sm:p-5" style="animation-delay:{d:.2}s"><div class="flex items-start justify-between gap-3"><span class="min-w-0"><strong class="block text-[14px] font-extrabold text-ink">{s}</strong><span class="block truncate text-[12.5px] text-muted">{n}</span></span><span class="shrink-0 text-right"><strong class="tnum block text-[14px] text-ink">Rs {p}</strong>{chg}</span></div><div class="grid grid-cols-2 gap-3"><span class="flex flex-col gap-1.5"><span class="flex justify-between text-[12px]"><span class="text-muted">Pays a year</span><strong class="tnum text-ink">{yt}</strong></span><span class="block h-[6px] overflow-hidden rounded-full bg-panel2"><span class="grow block h-full rounded-full bg-up" style="width:{yw}%"></span></span></span><span class="flex flex-col gap-1.5"><span class="flex justify-between text-[12px]"><span class="text-muted">P/E</span><strong class="tnum text-ink">{pt}</strong></span><span class="block h-[6px] overflow-hidden rounded-full bg-panel2"><span class="grow block h-full rounded-full bg-accent" style="width:{pw}%"></span></span></span></div>{why}</a>"#,
                s = esc(r.at("symbol").st()),
                n = esc(r.at("name").st()),
                p = price(r.at("price").f()),
                d = (i.min(12)) as f64 * 0.04,
                yt = esc(&ytxt),
                pt = esc(&ptxt),
                yw = yw,
                pw = pw,
                why = if r.at("why").st().is_empty() { String::new() } else { format!(r#"<span class="text-[12.5px] leading-snug text-ink3">{}</span>"#, esc(r.at("why").st())) }
            ));
        }
        b.push_str("</div>");
    }
    b.push_str(r#"<p class="text-center text-[12.5px] text-muted2">Prices are delayed (read after each session) and not adjusted for splits or bonus shares. P/E is price over the last 12 months' earnings; yield is the last 12 months' cash dividends over the price.</p>"#);
    if rows.len() < total {
        b.push_str(&find_control(&find_params(&p, None, None, None, Some(&(n + 24).to_string()), None), "mx-auto rounded-full bg-panel2 px-5 py-2.5 text-[13px] font-bold text-ink hover:bg-line", "", &format!("Show {} more of {}", (total - rows.len()).min(24), total - rows.len())));
    }
    b.push_str("</section>");
    // P/E made simple
    let pes: Vec<Value> = rows.iter().filter_map(|r| {
        let v = r.at("pe_ttm").f().or(r.at("pe").f())?;
        if v > 0.0 && v < 60.0 { Some(serde_json::json!({"symbol": r.at("symbol").st(), "name": r.at("name").st(), "pe": v})) } else { None }
    }).take(4).collect();
    if !pes.is_empty() {
        let mut btns = String::new();
        for (i, r) in pes.iter().enumerate() {
            btns.push_str(&format!(r#"<button type="button" data-pe-i="{i}" aria-pressed="{}" class="h-[34px] rounded-[10px] px-3 text-[12.5px] font-semibold transition-colors {}">{}</button>"#, i == 0, if i == 0 { "bg-accent text-white" } else { "bg-[#141d30] text-[#c5cce0] hover:text-white" }, esc(r.at("symbol").st())));
        }
        b.push_str(&format!(
            r#"<section class="bg-navy text-white" data-pe-coins='{json}'><div class="mx-auto flex max-w-[1200px] flex-col gap-5 px-4 py-6 sm:px-6 sm:py-10"><span class="text-[12px] font-extrabold uppercase tracking-[0.06em] text-[#aeb9ff]">P/E, made simple</span><h2 class="display max-w-[760px] text-[19px] sm:text-[24px]">How many rupees do you pay for each rupee of profit?</h2><p class="max-w-[760px] text-[14px] leading-relaxed text-[#c5cce0] sm:text-[13px]">P/E is the share price divided by profit per share over the last 12 months. Lower means you pay less for the same profit, but a low number can also mean investors expect profits to fall.</p><div class="flex flex-wrap gap-2">{btns}</div><div aria-live="polite" class="flex flex-col gap-4 rounded-card border border-[#26324d] bg-[#141d30] p-5 sm:p-7"><p class="text-[14px] font-bold leading-snug sm:text-[16px]" data-pe-text></p><div class="flex flex-wrap gap-1.5" data-pe-coins-row role="img"></div><span class="text-[13px] leading-relaxed text-[#c5cce0]" data-pe-years></span></div></div></section>"#,
            json = esc(&Value::Array(pes).to_string())
        ));
    }
    let mut pg = Page::new(
        "PSX Stock Screener — Pakistan Stock Exchange by Dividend, P/E and Size",
        "Screen every listed Pakistan Stock Exchange company by dividend yield, P/E, market cap and where it sits in its 52-week range. Free, no sign-up, and every screen is a shareable link.",
        "/screener",
        "/screener",
        b,
    );
    pg.ttl = 60;
    serve(pg).await
}

// ---------------------------------------------------------------- best/{slug}

/// `/best/{slug}`: one ready-made screen as its own page.
pub async fn best(Path(slug): Path<String>) -> Response {
    let presets = fetch("/v1/screener/presets", 60).await;
    let list: &[Value] = presets.as_ref().map(|p| p.at("data").rows()).unwrap_or(&[]);
    let Some(preset) = list.iter().find(|p| p.at("id").st() == slug) else {
        let mut r = not_found().await;
        *r.status_mut() = StatusCode::NOT_FOUND;
        return r;
    };
    let query = preset.at("query").st();
    let res = fetch(&format!("/v1/screener?{query}&limit=50"), 60).await;
    let empty = Value::Null;
    let rv: &Value = res.as_deref().unwrap_or(&empty);
    let rows = rows_of(rv);
    let total = rv.at("total").f().unwrap_or(rows.len() as f64) as usize;
    let title = preset.at("title").st();
    let ld = serde_json::json!({
        "@context": "https://schema.org", "@type": "ItemList", "name": preset.at("headline").st(), "numberOfItems": rows.len(),
        "itemListElement": rows.iter().take(20).enumerate().map(|(i, r)| serde_json::json!({"@type": "ListItem", "position": i + 1, "url": format!("{SITE}/stocks/{}", r.at("symbol").st()), "name": format!("{} \u{2014} {}", r.at("symbol").st(), r.at("name").st())})).collect::<Vec<_>>()
    });
    let top3: Vec<&str> = rows.iter().take(3).map(|r| r.at("symbol").st()).collect();
    let share_text = format!("{title} on PSX: {}{}", top3.join(", "), if rows.len() > 3 { "\u{2026}" } else { "" });
    let mut b = format!(
        r#"<div class="mx-auto flex max-w-[1000px] flex-col gap-5 px-4 py-6 sm:px-6 sm:py-8"><div class="flex flex-col gap-2"><a href="/screener" class="text-[13px] font-semibold text-accent">Find stocks</a><h1 class="display text-[24px] text-ink sm:text-[34px]">{}</h1><p class="max-w-[680px] text-[14px] leading-relaxed text-ink3 sm:text-[15px]">{}</p><div class="flex flex-wrap items-center gap-3 pt-1"><span class="tnum text-[13px] text-muted">{total} {} today</span>{}</div></div>"#,
        esc(title),
        esc(preset.at("blurb").st()),
        if total == 1 { "company" } else { "companies" },
        share_button(&format!("/best/{}", preset.at("id").st()), &share_text)
    );
    if !preset.at("caveat").st().is_empty() {
        b.push_str(&format!(r#"<p class="rounded-control bg-warn/10 px-4 py-3 text-[13px] text-warn">{}</p>"#, esc(preset.at("caveat").st())));
    }
    if rows.is_empty() {
        b.push_str(r#"<p class="rounded-card bg-panel p-6 text-center text-[14px] text-muted">No company fits this screen today.</p>"#);
    } else {
        b.push_str(r#"<ol class="flex flex-col overflow-hidden rounded-card border border-line bg-panel">"#);
        for (i, r) in rows.iter().enumerate() {
            let dy = r.at("dividend_yield").f().filter(|v| *v > 0.0);
            let pe_v = r.at("pe_ttm").f().or(r.at("pe").f()).filter(|v| *v > 0.0);
            let side = if let Some(y) = dy { format!("Yield {}", yld(Some(y))) } else if let Some(p) = pe_v { format!("P/E {}", pe(Some(p))) } else { String::new() };
            b.push_str(&format!(
                r#"<li class="border-b border-linesoft last:border-0"><a href="/stocks/{s}" class="flex items-start gap-3 px-4 py-3 hover:bg-panel2"><span class="tnum w-6 shrink-0 pt-0.5 text-[12.5px] text-muted2">{n}</span><span class="min-w-0 flex-1"><span class="flex items-baseline gap-2"><strong class="text-[14px] text-ink">{s}</strong><span class="truncate text-[12.5px] text-muted">{nm}</span></span>{why}</span><span class="tnum shrink-0 text-right"><span class="block text-[13px] font-semibold text-ink">Rs {p}</span><span class="block text-[12px] text-muted2">{side}</span></span></a></li>"#,
                s = esc(r.at("symbol").st()),
                n = i + 1,
                nm = esc(r.at("name").st()),
                p = price(r.at("price").f()),
                side = esc(&side),
                why = if r.at("why").st().is_empty() { String::new() } else { format!(r#"<span class="mt-0.5 block text-[12.5px] leading-snug text-ink3">{}</span>"#, esc(r.at("why").st())) }
            ));
        }
        b.push_str("</ol>");
    }
    b.push_str(r#"<p class="text-[12.5px] text-muted2">Prices are delayed (read after each session) and not adjusted for splits or bonus shares. Yield is the last 12 months' cash dividends over the price; P/E is price over the last 12 months' earnings. Not investment advice.</p><nav aria-label="Other screens" class="flex flex-wrap gap-2">"#);
    for p in list.iter().filter(|p| p.at("id").st() != slug) {
        b.push_str(&format!(r#"<a href="/best/{}" class="inline-flex min-h-[40px] items-center rounded-full border border-line bg-panel px-4 text-[13px] font-semibold text-ink hover:border-accent/40">{}</a>"#, esc(p.at("id").st()), esc(p.at("title").st())));
    }
    b.push_str("</nav></div>");
    let mut pg = Page::new(
        &titled(preset.at("headline").st()),
        &format!("{} Updated after every Pakistan Stock Exchange session. Free, no sign-up.", preset.at("blurb").st()),
        &format!("/best/{}", preset.at("id").st()),
        "/screener",
        b,
    );
    pg.head = json_ld(&ld);
    pg.ttl = 3600;
    serve(pg).await
}

/// WhatsApp share button (opens the share sheet on phones, else wa.me).
pub fn share_button(path: &str, text: &str) -> String {
    let url = format!("{SITE}{path}{}utm_source=share", if path.contains('?') { "&" } else { "?" });
    let wa = format!("https://wa.me/?text={}", enc(&format!("{text}\n{url}")));
    format!(
        r#"<a href="{}" target="_blank" rel="noopener noreferrer" data-share-text="{}" data-share-url="{}" class="inline-flex h-[34px] items-center gap-1.5 whitespace-nowrap rounded-[10px] bg-[#25D366] px-2.5 sm:px-3 text-[12.5px] font-semibold text-white hover:opacity-90"><svg viewBox="0 0 32 32" width="15" height="15" fill="currentColor" aria-hidden="true"><path d="M16.04 3C9.08 3 3.42 8.65 3.42 15.6c0 2.22.58 4.39 1.69 6.3L3.3 28.5l6.78-1.78a12.6 12.6 0 0 0 5.96 1.52h.01c6.95 0 12.61-5.65 12.62-12.6 0-3.37-1.31-6.53-3.69-8.91A12.53 12.53 0 0 0 16.04 3Z"/></svg><span class="sr-only sm:not-sr-only">Share</span></a>"#,
        esc(&wa),
        esc(text),
        esc(&url)
    )
}

// ---------------------------------------------------------------- treemap

#[derive(Clone, Copy)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// Squarified treemap: rows of tiles kept near square.
fn squarify(values: &[f64], rect: Rect) -> Vec<Rect> {
    let mut out = Vec::new();
    let (mut x, mut y, mut w, mut h) = (rect.x, rect.y, rect.w, rect.h);
    let total: f64 = values.iter().sum::<f64>().max(1e-12);
    let areas: Vec<f64> = values.iter().map(|v| v / total * rect.w * rect.h).collect();
    let mut i = 0;
    while i < areas.len() {
        let short = w.min(h);
        let worst = |row: &[f64]| {
            let s: f64 = row.iter().sum();
            let mx = row.iter().cloned().fold(f64::MIN, f64::max);
            let mn = row.iter().cloned().fold(f64::MAX, f64::min);
            (short * short * mx / (s * s)).max(s * s / (short * short * mn))
        };
        let mut row = vec![areas[i]];
        let mut j = i + 1;
        while j < areas.len() {
            let mut next = row.clone();
            next.push(areas[j]);
            if worst(&next) <= worst(&row) {
                row.push(areas[j]);
                j += 1;
            } else {
                break;
            }
        }
        let s: f64 = row.iter().sum();
        if w >= h {
            let cw = s / h;
            let mut cy = y;
            for a in &row {
                out.push(Rect { x, y: cy, w: cw, h: a / cw });
                cy += a / cw;
            }
            x += cw;
            w -= cw;
        } else {
            let rh = s / w;
            let mut cx = x;
            for a in &row {
                out.push(Rect { x: cx, y, w: a / rh, h: rh });
                cx += a / rh;
            }
            y += rh;
            h -= rh;
        }
        i = j;
    }
    out
}

/// Tile colour for a move, saturating at `scale` percent.
fn move_color(v: Option<f64>) -> String {
    let Some(v) = v else { return "var(--color-panel2)".into() };
    let t = (v.abs() / 3.0).min(1.0);
    let hue = if v > 0.0 { "var(--color-up)" } else if v < 0.0 { "var(--color-down)" } else { "var(--color-muted3)" };
    format!("color-mix(in srgb, {hue} {}%, var(--color-panel2))", (18.0 + t * 62.0).round())
}

struct Tile {
    label: String,
    sub: String,
    value: f64,
    color: String,
    href: String,
    title: String,
}

fn treemap(tiles: Vec<Tile>, height: f64) -> String {
    let w = 1000.0;
    let mut items: Vec<Tile> = tiles.into_iter().filter(|t| t.value > 0.0).collect();
    items.sort_by(|a, b| b.value.partial_cmp(&a.value).unwrap_or(std::cmp::Ordering::Equal));
    let rects = squarify(&items.iter().map(|t| t.value).collect::<Vec<_>>(), Rect { x: 0.0, y: 0.0, w, h: height });
    let mut s = format!(r#"<div class="relative w-full overflow-hidden rounded-card" style="aspect-ratio:{w} / {height}">"#);
    for (rc, t) in rects.iter().zip(items.iter()) {
        let big = rc.w > 80.0 && rc.h > 46.0;
        let inner = if big { format!(r#"<div class="truncate text-[12.5px] font-semibold text-ink">{}</div><div class="tnum truncate text-[12px] text-ink2">{}</div>"#, esc(&t.label), esc(&t.sub)) } else { String::new() };
        s.push_str(&format!(
            r#"<a href="{}" title="{}" class="absolute overflow-hidden border border-bg p-2 transition-[filter] hover:brightness-125" style="left:{:.3}%;top:{:.3}%;width:{:.3}%;height:{:.3}%;background:{}">{inner}</a>"#,
            esc(&t.href),
            esc(&t.title),
            rc.x / w * 100.0,
            rc.y / height * 100.0,
            rc.w / w * 100.0,
            rc.h / height * 100.0,
            t.color
        ));
    }
    s.push_str("</div>");
    s
}

// ---------------------------------------------------------------- sectors

fn sector_sort(sort: &str) -> (&'static str, bool, fn(&Value) -> Option<f64>) {
    match sort {
        "size" => ("Size", false, |s| s.at("total_market_cap").f()),
        "yield" => ("Dividend yield", false, |s| s.at("median_dividend_yield_pct").f()),
        "pe" => ("Lowest P/E", true, |s| s.at("median_pe").f().filter(|p| *p > 0.0)),
        "count" => ("Companies", false, |s| s.at("company_count").f()),
        _ => ("Today's move", false, |s| s.at("median_change_pct").f()),
    }
}

fn sectors_href(sort: &str, sector: Option<&str>, hash: &str) -> String {
    let base = match sector {
        Some(s) => format!("/sectors/{}", enc(s)),
        None => "/sectors".to_string(),
    };
    format!("{base}{}{hash}", if sort != "move" { format!("?sort={sort}") } else { String::new() })
}

fn breadth_bar(up: f64, down: f64, total: f64) -> String {
    let flat = (total - up - down).max(0.0);
    let t = total.max(1.0);
    format!(
        r#"<span class="flex h-[6px] w-full gap-[2px] overflow-hidden rounded-full bg-panel2" title="{up:.0} up &middot; {down:.0} down &middot; {flat:.0} unchanged"><span class="h-full rounded-l-full bg-down" style="width:{:.2}%"></span><span class="h-full bg-muted3" style="width:{:.2}%"></span><span class="h-full rounded-r-full bg-up" style="width:{:.2}%"></span></span>"#,
        down / t * 100.0,
        flat / t * 100.0,
        up / t * 100.0
    )
}

fn move_pill(v: Option<f64>) -> String {
    let Some(v) = v else { return r#"<span class="text-muted3">&mdash;</span>"#.into() };
    let hex = if v > 0.0 { "var(--color-up)" } else if v < 0.0 { "var(--color-down)" } else { "var(--color-muted)" };
    let g = if v > 0.0 { "\u{25b2}" } else if v < 0.0 { "\u{25bc}" } else { "\u{2022}" };
    format!(r#"<span class="tnum inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[12.5px] font-semibold" style="color:{hex};background:color-mix(in srgb, {hex} 13%, transparent)">{g} {:.2}%</span>"#, v.abs())
}

fn shade(all: &[Option<f64>], v: Option<f64>, invert: bool) -> String {
    let mut xs: Vec<f64> = all.iter().flatten().cloned().collect();
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let Some(v) = v else { return "var(--color-panel2)".into() };
    if xs.len() < 2 {
        return "var(--color-panel2)".into();
    }
    let idx = xs.iter().position(|x| *x == v).unwrap_or(0) as f64;
    let mut t = idx / (xs.len() - 1) as f64;
    if invert {
        t = 1.0 - t;
    }
    format!("color-mix(in srgb, var(--color-accent) {}%, var(--color-panel2))", (10.0 + t * 65.0).round())
}

fn stat_tile(label: &str, sub: &str, value: &str, tone_cls: &str, extra: &str) -> String {
    let size = if value.chars().any(|c| c.is_ascii_digit()) { "text-[16px] sm:text-[19px]" } else { "text-[14px] sm:text-[16px]" };
    format!(
        r#"<div class="flex min-w-0 flex-col gap-1.5 rounded-card bg-panel p-3.5 first:col-span-2 sm:gap-2 sm:rounded-hero sm:p-5 lg:first:col-span-1"><div class="text-[12.5px] text-ink2 sm:text-[13px]">{}</div><div class="-mt-1 truncate text-[12px] text-muted2 sm:text-[12.5px]">{}</div><div class="tnum truncate font-semibold leading-tight tracking-[-0.03em] {size} {tone_cls}" title="{v}">{v}</div>{}</div>"#,
        esc(label),
        esc(sub),
        if extra.is_empty() { String::new() } else { format!(r#"<div class="mt-auto pt-2">{extra}</div>"#) },
        v = esc(value)
    )
}

fn info(text: &str) -> String {
    format!(r#"<span title="{0}" aria-label="{0}" role="img" class="inline-flex h-[17px] w-[17px] shrink-0 cursor-help items-center justify-center rounded-full border border-muted3 text-[11px] font-semibold text-muted2">i</span>"#, esc(text))
}

fn section_title(id: &str, title: &str, sub: &str, color: &str) -> String {
    format!(
        r#"<div id="{id}" class="mt-3 scroll-mt-4 sm:mb-1 sm:mt-7"><h2 class="flex items-center gap-3 text-[19px] font-semibold tracking-[-0.03em] text-ink sm:text-[20px]"><span class="h-[14px] w-[14px] rounded-[4px]" style="background:{color}"></span>{}</h2><p class="mt-1 text-[12.5px] text-muted sm:mt-2 sm:text-[13px]">{}</p></div>"#,
        esc(title),
        esc(sub)
    )
}

fn caveat(text: &str) -> String {
    format!(r#"<p class="flex items-start gap-2.5 rounded-2xl bg-warn/[0.07] px-4 py-3 text-[12.5px] leading-relaxed text-ink2"><span class="mt-[6px] h-[7px] w-[7px] shrink-0 rounded-full bg-warn"></span><span>{text}</span></p>"#)
}

fn upstream_down(title: &str, body: &str) -> String {
    format!(r#"<section class="rounded-hero bg-panel"><div class="flex flex-col items-start gap-3 px-5 py-8"><span class="tnum inline-flex items-center whitespace-nowrap rounded-full px-2 py-[4px] text-[11px] font-medium uppercase leading-none tracking-[0.06em]" style="color:var(--color-down);background:color-mix(in srgb, var(--color-down) 14%, transparent)">Upstream unavailable</span><span class="text-[15px] font-semibold text-ink">{}</span><span class="max-w-[46ch] text-[12.5px] leading-relaxed text-muted">{}</span></div></section>"#, esc(title), esc(body))
}

/// `/sectors` (and `/sectors?sector=...`).
pub async fn sectors(Query(q): Q) -> Response {
    let sort = q.get("sort").map(String::as_str).filter(|s| ["move", "size", "yield", "pe", "count"].contains(s)).unwrap_or("move").to_string();
    // The old address of a sector page: each sector now has its own URL.
    if let Some(sec) = q.get("sector").map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()) {
        return axum::response::Redirect::permanent(&sectors_href(&sort, Some(&sec), "")).into_response();
    }
    sectors_page(sort, None).await
}

/// The written background for each sector, keyed by sector id: what the industry does, what moves it, what to check.
fn sector_notes() -> &'static Value {
    static N: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    N.get_or_init(|| serde_json::from_str(include_str!("pages/sectors.json")).unwrap_or(Value::Null))
}

/// `/sectors/{slug}`: one sector, with its background written out and its companies listed.
pub async fn sector(Path(slug): Path<String>, Query(q): Q) -> Response {
    let sort = q.get("sort").map(String::as_str).filter(|s| ["move", "size", "yield", "pe", "count"].contains(s)).unwrap_or("move").to_string();
    let want = slug.trim().to_lowercase();
    if let Some(l) = fetch("/v1/sectors", 60).await {
        let rows = l.at("data").rows();
        if !rows.iter().any(|x| x.at("id").st() == want) {
            // A sector name in place of its id, or a sector that does not exist.
            return match rows.iter().find(|x| x.at("name").st().to_lowercase() == want) {
                Some(hit) => axum::response::Redirect::permanent(&sectors_href(&sort, Some(hit.at("id").st()), "")).into_response(),
                None => not_found().await,
            };
        }
    }
    if want != slug {
        return axum::response::Redirect::permanent(&sectors_href(&sort, Some(&want), "")).into_response();
    }
    sectors_page(sort, Some(want)).await
}

fn sector_intro(id: &str, name: &str) -> String {
    let n = sector_notes().at(id);
    let mut h = format!(r#"<header class="flex flex-col gap-1 pt-2"><p class="text-[13px] font-semibold text-accent"><a href="/sectors" class="hover:underline">Sectors</a></p><h1 class="display text-[24px] leading-tight text-ink sm:text-[34px]">{} stocks on the PSX</h1></header>"#, esc(name));
    if !n.is_object() {
        return h;
    }
    h.push_str(&format!(
        r#"<section class="flex max-w-[860px] flex-col gap-3 text-[15px] leading-relaxed text-ink2"><p>{}</p><h2 class="pt-1 text-[17px] font-bold text-ink">What moves the sector</h2><p>{}</p><h2 class="pt-1 text-[17px] font-bold text-ink">What to check</h2><ul class="flex list-disc flex-col gap-1.5 pl-5">"#,
        esc(n.at("about").st()),
        esc(n.at("drivers").st())
    ));
    for w in n.at("watch").rows() {
        h.push_str(&format!("<li>{}</li>", esc(w.st())));
    }
    h.push_str(r#"</ul><p class="text-[12.5px] text-muted2">General background written by PSX Lens, not investment advice. The figures below come from the exchange's latest session.</p></section>"#);
    h
}

async fn sectors_page(sort: String, picked_raw: Option<String>) -> Response {
    let slug_page = picked_raw.is_some();
    let (board, list) = tokio::join!(fetch("/v1/sectors/board", 60), fetch("/v1/sectors", 60));
    let mut b = String::from(r#"<div class="enter mx-auto flex max-w-[1280px] flex-col gap-3 px-4 py-3 sm:gap-5 sm:px-6 sm:py-6">"#);
    match (picked_raw.as_deref(), list.as_ref()) {
        (Some(sec), Some(l)) => {
            let name = l.at("data").rows().iter().find(|x| x.at("id").st() == sec).map(|x| title_case(x.at("name").st())).unwrap_or_else(|| title_case(&sec.replace('-', " ")));
            b.push_str(&sector_intro(sec, &name));
        }
        _ => {
            b.push_str(r#"<h1 class="sr-only">PSX industries: size, moves and the largest companies in each</h1>"#);
            b.push_str(&home::industry_row(&board));
        }
    }
    let mut title = "PSX Sectors — Pakistan Stock Exchange Sector P/E, Yield and Performance".to_string();
    let mut desc = "Every Pakistan Stock Exchange sector ranked by today's move, median P/E, median dividend yield and size, with the companies inside each one. Medians rather than means, so a single outlier does not distort the group.".to_string();
    let mut canon = "/sectors".to_string();
    if let (Some(sec), Some(l)) = (picked_raw.as_deref(), list.as_ref()) {
        if let Some(hit) = l.at("data").rows().iter().find(|x| x.at("id").st() == sec) {
            let name = title_case(hit.at("name").st());
            title = format!("{name} Stocks on PSX: P/E, Dividend Yield and Today's Moves");
            desc = format!("Every {name} company listed on the Pakistan Stock Exchange: share prices, P/E, dividend yields, market value and the sector's median figures. Free, updated after each session.");
            canon = format!("/sectors/{}", enc(sec));
            if let Some(a) = sector_notes().at(sec).at("about").as_str() {
                desc = a.to_string();
            }
        }
    }
    match board.as_ref().map(|bd| bd.at("data")).filter(|d| !d.rows().is_empty()) {
        None => b.push_str(&upstream_down("No sector board to show", "The API did not respond. Nothing is shown rather than stale or invented numbers. Reload in a moment.")),
        Some(sectors) => {
            let want = picked_raw.as_deref().map(|s| s.trim().to_lowercase());
            let picked: Option<String> = want.and_then(|w| sectors.rows().iter().find(|s| s.at("id").st() == w || s.at("name").st().to_lowercase() == w).map(|s| s.at("id").st().to_string()));
            let largest = sectors.rows().iter().max_by(|a, b| a.at("total_market_cap").f().unwrap_or(0.0).partial_cmp(&b.at("total_market_cap").f().unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal)).map(|s| s.at("id").st().to_string()).unwrap_or_default();
            let open_id = picked.clone().unwrap_or(largest);
            let mut detail: Option<Value> = sectors.rows().iter().find(|s| s.at("id").st() == open_id && s.at("constituents").is_array()).cloned();
            if detail.is_none() && picked.is_some() {
                if let Some(d) = fetch(&format!("/v1/sectors/board?sector={}", enc(&open_id)), 60).await {
                    detail = d.at("data").rows().iter().find(|s| s.at("id").st() == open_id).cloned();
                }
            }
            let (label, asc, pick) = sector_sort(&sort);
            let mut ordered: Vec<&Value> = sectors.rows().iter().collect();
            ordered.sort_by(|a, b| match (pick(a), pick(b)) {
                (None, None) => std::cmp::Ordering::Equal,
                (None, _) => std::cmp::Ordering::Greater,
                (_, None) => std::cmp::Ordering::Less,
                (Some(x), Some(y)) => {
                    let o = x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal);
                    if asc { o } else { o.reverse() }
                }
            });
            let caps: Vec<Option<f64>> = sectors.rows().iter().map(|x| x.at("total_market_cap").f()).collect();
            let pes: Vec<Option<f64>> = sectors.rows().iter().map(|x| x.at("median_pe").f()).collect();
            let ylds: Vec<Option<f64>> = sectors.rows().iter().map(|x| x.at("median_dividend_yield_pct").f()).collect();
            let table_start = b.len();
            b.push_str(&format!(r#"<section class="overflow-hidden rounded-hero bg-panel"><div class="flex flex-wrap items-center gap-3 px-5 pb-3 pt-5 sm:px-6"><h3 class="text-[14px] font-semibold tracking-[-0.015em] text-ink">All {} sectors</h3>{}<span class="text-[13px] text-muted2">sorted by {}</span><div class="{SEG_WRAP} md:ml-auto">"#, sectors.rows().len(), info("Each column is shaded by rank within that column. On P/E, darker is cheaper. The bar is the share of the sector's companies that rose and fell."), esc(&label.to_lowercase())));
            for k in ["move", "size", "yield", "pe", "count"] {
                b.push_str(&format!(r#"<a href="{}" class="{}">{}</a>"#, sectors_href(k, picked.as_deref(), "#table"), seg_item(k == sort), sector_sort(k).0));
            }
            b.push_str(r#"</div></div><div id="table"></div><ul class="border-t border-line lg:hidden">"#);
            for (i, s) in ordered.iter().enumerate() {
                let id = s.at("id").st();
                let mut sub = format!("{} companies &middot; Rs {}", n0(s.at("company_count")), compact(s.at("total_market_cap").f()));
                if let Some(p) = s.at("median_pe").f() {
                    sub.push_str(&format!(" &middot; P/E {p:.1}\u{d7}"));
                }
                if let Some(y) = s.at("median_dividend_yield_pct").f() {
                    sub.push_str(&format!(" &middot; Yield {y:.2}%"));
                }
                b.push_str(&format!(
                    r##"<li class="border-b border-linesoft last:border-0"><a href="{}" class="flex items-center gap-3 px-4 py-2.5 {}"><span class="tnum w-5 shrink-0 text-[12px] text-muted3">{}</span><div class="min-w-0 flex-1"><div class="truncate text-[13px] font-semibold text-ink">{}</div><div class="tnum truncate text-[12px] text-muted2">{}</div></div><span class="tnum shrink-0 rounded-full px-2 py-0.5 text-[12.5px] font-semibold text-ink" style="background:{}">{}</span></a></li>"##,
                    sectors_href(&sort, Some(id), "#inside"),
                    if id == open_id { "bg-accent/10" } else { "active:bg-panel2" },
                    i + 1,
                    esc(&title_case(s.at("name").st())),
                    sub,
                    move_color(s.at("median_change_pct").f()),
                    pct(s.at("median_change_pct").f())
                ));
            }
            b.push_str(r#"</ul><div class="hidden overflow-x-auto lg:block"><p class="px-6 pb-2 text-[12.5px] text-muted2">Shading: a darker cell ranks higher in its column (on P/E, darker is cheaper). Green or red in the move column is the size of the rise or fall.</p><div class="min-w-[960px]"><div class="grid grid-cols-[44px_minmax(240px,2fr)_70px_repeat(4,minmax(0,1fr))_150px] gap-2 border-y border-line px-6 py-3 text-[12.5px] font-medium text-muted2"><span>#</span><span>Sector</span><span class="text-right">Companies</span><span class="text-center">Market cap</span><span class="text-center">Median move</span><span class="text-center">Median P/E</span><span class="text-center">Median yield</span><span>Rose / fell</span></div>"#);
            for (i, s) in ordered.iter().enumerate() {
                let id = s.at("id").st();
                let cell = "tnum rounded-[8px] py-2 text-center text-[12.5px] font-medium text-ink";
                b.push_str(&format!(
                    r##"<a href="{}" class="grid grid-cols-[44px_minmax(240px,2fr)_70px_repeat(4,minmax(0,1fr))_150px] items-center gap-2 border-b border-linesoft px-6 py-2 transition-colors last:border-0 hover:bg-panel2 {}"><span class="tnum text-[12.5px] text-muted3">{}</span><span class="truncate text-[13px] font-medium text-ink">{}</span><span class="tnum text-right text-[12.5px] text-muted">{}</span><span class="{cell}" style="background:{}">Rs {}</span><span class="{cell}" style="background:{}">{}</span><span class="{cell}" style="background:{}">{}</span><span class="{cell}" style="background:{}">{}</span><span class="flex flex-col gap-1">{}<span class="tnum text-[12px] text-muted2">{} up &middot; {} down</span></span></a>"##,
                    sectors_href(&sort, Some(id), "#inside"),
                    if id == open_id { "bg-accent/10" } else { "" },
                    i + 1,
                    esc(&title_case(s.at("name").st())),
                    n0(s.at("company_count")),
                    shade(&caps, s.at("total_market_cap").f(), false),
                    compact(s.at("total_market_cap").f()),
                    move_color(s.at("median_change_pct").f()),
                    pct(s.at("median_change_pct").f()),
                    shade(&pes, s.at("median_pe").f(), true),
                    pe(s.at("median_pe").f()),
                    shade(&ylds, s.at("median_dividend_yield_pct").f(), false),
                    yld(s.at("median_dividend_yield_pct").f()),
                    breadth_bar(s.at("advancing").f().unwrap_or(0.0), s.at("declining").f().unwrap_or(0.0), s.at("company_count").f().unwrap_or(0.0)),
                    n0(s.at("advancing")),
                    n0(s.at("declining"))
                ));
            }
            b.push_str("</div></div></section>");
            // On a sector's own page its companies come first and the table of every sector follows.
            let table = b.split_off(table_start);
            if !slug_page {
                b.push_str(&table);
            }
            if slug_page && picked.is_none() {
                b.push_str(&section_title("all", "Every sector", "This sector has no traded companies on the latest board.", "#abff5a"));
                b.push_str(&table);
            }
            if picked.is_some() {
                let total_cap: f64 = sectors.rows().iter().filter_map(|s| s.at("total_market_cap").f()).sum();
                match &detail {
                    Some(d) if !d.at("constituents").rows().is_empty() => {
                        let mut cons: Vec<&Value> = d.at("constituents").rows().iter().collect();
                        cons.sort_by(|a, b| b.at("market_cap").f().unwrap_or(0.0).partial_cmp(&a.at("market_cap").f().unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal));
                        let up = cons.iter().filter(|c| c.at("change_pct").f().unwrap_or(0.0) > 0.0).count() as f64;
                        let down = cons.iter().filter(|c| c.at("change_pct").f().unwrap_or(0.0) < 0.0).count() as f64;
                        let name = title_case(d.at("name").st());
                        b.push_str(&section_title("inside", &format!("Inside {name}"), "The sector you picked, company by company.", "#abff5a"));
                        let mc = d.at("total_market_cap").f().unwrap_or(0.0);
                        let mm = d.at("median_change_pct").f();
                        b.push_str(r#"<div class="grid grid-cols-2 gap-2 sm:gap-3 lg:grid-cols-5">"#);
                        b.push_str(&stat_tile("Companies", &format!("{} listed in the sector", n0(d.at("company_count"))), &n0(d.at("company_count")), "text-ink", &format!(r#"{}<div class="mt-2 flex justify-between text-[12.5px] text-muted2"><span>{down:.0} fell</span><span>{up:.0} rose</span></div>"#, breadth_bar(up, down, cons.len() as f64))));
                        b.push_str(&stat_tile("Market value", &format!("{:.1}% of the exchange", mc / total_cap.max(1.0) * 100.0), &format!("Rs {}", compact(Some(mc))), "text-ink", ""));
                        b.push_str(&stat_tile("Median move", "last session", &pct(mm), if mm.unwrap_or(0.0) >= 0.0 { "text-up" } else { "text-down" }, ""));
                        b.push_str(&stat_tile("Median P/E", "companies with positive earnings", &pe(d.at("median_pe").f()), "text-ink", ""));
                        b.push_str(&stat_tile("Median yield", "paying companies", &yld(d.at("median_dividend_yield_pct").f()), "text-ink", ""));
                        b.push_str("</div>");
                        let top_desc = match cons.first() {
                            Some(t) if mc > 0.0 => format!("{} alone is {:.0}% of the sector's value", t.at("symbol").st(), t.at("market_cap").f().unwrap_or(0.0) / mc * 100.0),
                            _ => "By market value".into(),
                        };
                        let tiles: Vec<Tile> = cons.iter().map(|c| Tile { label: c.at("symbol").st().into(), sub: pct(c.at("change_pct").f()), value: c.at("market_cap").f().unwrap_or(0.0), color: move_color(c.at("change_pct").f()), href: format!("/stocks/{}", c.at("symbol").st()), title: format!("{} \u{b7} {} \u{b7} Rs {} \u{b7} {}", c.at("symbol").st(), c.at("name").st(), compact(c.at("market_cap").f()), pct(c.at("change_pct").f())) }).collect();
                        b.push_str(&format!(
                            r#"<div class="mt-4 grid grid-cols-[minmax(0,1fr)] gap-4 xl:grid-cols-[minmax(0,1.2fr)_minmax(0,1fr)]"><section class="flex min-w-0 flex-col gap-4 rounded-hero bg-panel p-4 sm:gap-5 sm:rounded-hero sm:p-7"><div class="flex flex-wrap items-start gap-3"><div class="min-w-0 flex-1 basis-[240px]"><div class="flex items-center gap-2"><h3 class="text-[13px] font-semibold tracking-[-0.015em] text-ink sm:text-[14px]">Who carries the sector</h3>{}</div><p class="mt-1 hidden text-[13px] leading-snug text-muted sm:block">{}</p></div></div>{}</section>"#,
                            info("Tile area is each company's market cap. Colour is its change since the previous close, saturating at \u{b1}3%."),
                            esc(&top_desc),
                            treemap(tiles, 620.0)
                        ));
                        b.push_str(&format!(r#"<section class="overflow-hidden rounded-hero bg-panel"><div class="flex items-center gap-2 px-6 pb-3 pt-6"><h3 class="text-[14px] font-semibold tracking-[-0.015em] text-ink">{} companies</h3><span class="text-[13px] text-muted2">largest first</span></div><div class="max-h-[640px] overflow-y-auto"><div class="sticky top-0 grid grid-cols-[minmax(0,1fr)_auto_auto] gap-2 border-y border-line bg-panel px-4 py-2.5 text-[12.5px] font-medium text-muted2 sm:grid-cols-[minmax(0,1.8fr)_0.9fr_0.9fr_0.6fr_0.7fr] sm:px-6 sm:py-3"><span>Company</span><span class="text-right">Last</span><span class="text-right">Move</span><span class="hidden text-right sm:block">P/E</span><span class="hidden text-right sm:block">Yield</span></div>"#, cons.len()));
                        for (i, c) in cons.iter().enumerate() {
                            let mut sm = Vec::new();
                            if let Some(p) = c.at("pe").f() {
                                sm.push(format!("P/E {p:.1}\u{d7}"));
                            }
                            if let Some(y) = c.at("dividend_yield_pct").f() {
                                sm.push(format!("Yield {y:.2}%"));
                            }
                            b.push_str(&format!(
                                r#"<a href="/stocks/{s}" class="grid grid-cols-[minmax(0,1fr)_auto_auto] items-center gap-2 border-b border-linesoft px-4 py-2.5 transition-colors last:border-0 hover:bg-panel2 sm:grid-cols-[minmax(0,1.8fr)_0.9fr_0.9fr_0.6fr_0.7fr] sm:px-6"><span class="flex min-w-0 items-center gap-3">{mk}<span class="min-w-0"><span class="flex items-center gap-1.5 text-[13px] font-semibold text-ink">{s}{k}</span><span class="block truncate text-[12px] text-muted2">{n} &middot; Rs {cap}</span><span class="tnum block truncate text-[11px] text-muted3 sm:hidden">{sm}</span></span></span><span class="tnum text-right text-[13px] text-ink">{p}</span><span class="text-right">{mp}</span><span class="tnum hidden text-right text-[13px] text-ink2 sm:block">{pe}</span><span class="tnum hidden text-right text-[13px] text-ink2 sm:block">{y}</span></a>"#,
                                s = esc(c.at("symbol").st()),
                                mk = mark(c.at("symbol").st(), i, 30),
                                k = if c.at("inside_kse100").as_bool() == Some(true) { r#"<span class="shrink-0 whitespace-nowrap rounded-full bg-accent/15 px-1.5 text-[11px] font-semibold text-accent">KSE 100</span>"# } else { "" },
                                n = esc(c.at("name").st()),
                                cap = compact(c.at("market_cap").f()),
                                sm = esc(&sm.join(" \u{b7} ")),
                                p = price(c.at("price").f()),
                                mp = move_pill(c.at("change_pct").f()),
                                pe = pe(c.at("pe").f()),
                                y = yld(c.at("dividend_yield_pct").f())
                            ));
                        }
                        b.push_str("</div></section></div>");
                        b.push_str(&format!(r#"<div class="mt-3 flex justify-end"><a href="/screener?sec={}" class="text-[14px] font-medium text-ink hover:opacity-75">Open {} in the screener</a></div>"#, enc(d.at("name").st()), esc(&title_case(d.at("name").st()))));
                        if slug_page {
                            b.push_str(&section_title("all", "Every sector", "How this sector compares with the rest of the exchange.", "#abff5a"));
                            b.push_str(&table);
                        }
                    }
                    _ => {
                        b.push_str(&section_title("inside", "Inside a sector", "The sector you picked, company by company.", "#abff5a"));
                        b.push_str(r#"<section class="rounded-hero bg-panel"><div class="flex flex-col items-start gap-3 px-5 py-8"><span class="text-[15px] font-semibold text-ink">This sector's companies did not load</span><span class="max-w-[46ch] text-[12.5px] leading-relaxed text-muted">The board loaded but the list of companies did not. Reload in a moment, or pick another sector.</span></div></section>"#);
                        if slug_page {
                            b.push_str(&section_title("all", "Every sector", "How this sector compares with the rest of the exchange.", "#abff5a"));
                            b.push_str(&table);
                        }
                    }
                }
            }
        }
    }
    b.push_str(&caveat("Every figure is a median across the sector's companies, computed by PSX Lens from the exchange's last quote. A sector with two companies has a median of two; read small sectors with that in mind. Prices are delayed (read after each session) and not adjusted for splits or bonus shares."));
    b.push_str("</div>");
    let mut pg = Page::new(&if canon == "/sectors" { title } else { titled(&title) }, &desc, &canon, "/sectors", b);
    pg.ttl = 300;
    serve(pg).await
}

// ---------------------------------------------------------------- dividends

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

fn pretty(d: Option<&str>, year: bool) -> String {
    let Some(d) = d.filter(|d| !d.is_empty()) else { return "not published".into() };
    let p: Vec<&str> = d.get(..10).unwrap_or(d).split('-').collect();
    if p.len() != 3 {
        return d.to_string();
    }
    let (Ok(y), Ok(m), Ok(day)) = (p[0].parse::<u32>(), p[1].parse::<usize>(), p[2].parse::<u32>()) else { return d.to_string() };
    if !(1..=12).contains(&m) {
        return d.to_string();
    }
    if year { format!("{day} {} {y}", MONTHS[m - 1]) } else { format!("{day} {}", MONTHS[m - 1]) }
}

fn countdown(days: i64) -> String {
    if days <= 0 {
        "today".into()
    } else if days == 1 {
        "tomorrow".into()
    } else if days < 7 {
        format!("in {days} days")
    } else if days < 14 {
        "in about a week".into()
    } else if days < 31 {
        format!("in about {} weeks", (days as f64 / 7.0).round())
    } else {
        format!("in about {} months", (days as f64 / 30.0).round())
    }
}

fn amount(d: &Value) -> String {
    if let Some(v) = d.at("dps").f() {
        format!("Rs {}", price(Some(v)))
    } else if let Some(p) = d.at("percent_of_face").f() {
        format!("{p}% of face")
    } else {
        "Amount not published".into()
    }
}

fn day_label(d: Option<&str>) -> String {
    match d.filter(|d| !d.is_empty()) {
        None => String::new(),
        Some(d) => format!("{} {}", super::boards::weekday_short(d), short_date(d)),
    }
}

fn dividend_story(example: Option<&Value>, just_ex: &[Value], open_count: f64, records_through: Option<&str>, payers: &[Value]) -> String {
    let mut s = String::from(r#"<div class="flex flex-col gap-10 sm:gap-14"><h1 class="sr-only">PSX dividends: who pays, the last day to buy, and what you would have been paid</h1>"#);
    if let Some(ex) = example {
        let raw_name = ex.at("name").st();
        let name = regex::Regex::new(r"(?i)\s+(Company\s+)?(Limited|Ltd\.?)$").map(|r| r.replace(raw_name, "").to_string()).unwrap_or_else(|_| raw_name.to_string());
        let name = if name.is_empty() { ex.at("symbol").st().to_string() } else { name };
        let dps_s = ex.at("dps").f().map(|v| format!("Rs {v}")).unwrap_or_default();
        let bc = match ex.at("book_closure_from").as_str() {
            Some(f) => {
                let t = ex.at("book_closure_to").as_str().filter(|t| *t != f);
                format!("{}{}", day_label(Some(f)), t.map(|t| format!(" to {}", day_label(Some(t)))).unwrap_or_default())
            }
            None => String::new(),
        };
        let steps: [(String, String, String, String); 5] = [
            ("Announced".into(), day_label(ex.at("announced_date").as_str()), "The company says how much it will pay.".into(), format!("{name} announced {}.", if dps_s.is_empty() { "a dividend".to_string() } else { format!("{dps_s} per share") })),
            ("Last day to buy".into(), day_label(ex.at("last_buy_date").as_str()), "Buy by the end of this day to get paid.".into(), "Shares bought on or before this trading day carry the dividend. This is the date that matters most to you.".into()),
            ("Ex-date".into(), day_label(ex.at("ex_date").as_str()), "From today, new buyers miss out.".into(), "PSX marks the share \"XD\". The price usually drops by about the dividend amount; that is expected, not bad news.".into()),
            ("Book closure".into(), bc, "The company writes down who gets paid.".into(), "Its register of owners is frozen for these days. If you owned the share before the ex-date, you are on the list.".into()),
            ("Paid to you".into(), "Weeks later".into(), "Cash lands in your account.".into(), "The payment date is not in our records, so we won't guess it. Companies usually pay within a few weeks of book closure.".into()),
        ];
        s.push_str(&format!(r#"<section class="flex flex-col gap-4" data-div-steps><div><h2 class="display text-[18px] text-ink sm:text-[20px]">How one dividend travels to you</h2><p class="mt-1 text-[14px] text-muted">Real example: {}'s {}dividend. Tap a step.</p></div><ol class="grid grid-cols-2 gap-2 sm:grid-cols-5">"#, esc(&name), if dps_s.is_empty() { String::new() } else { format!("{} ", esc(&dps_s)) }));
        for (i, (t, d, _, _)) in steps.iter().enumerate() {
            let on = i == 1;
            s.push_str(&format!(
                r#"<li><button type="button" data-step="{i}" aria-pressed="{on}" class="flex w-full flex-col items-start gap-1 rounded-card border-2 p-3.5 text-left transition-colors {}"><span class="text-[12px] font-extrabold opacity-80">{}</span><strong class="text-[14px] font-extrabold">{}</strong><span class="tnum text-[12.5px] font-semibold opacity-90">{}</span></button></li>"#,
                if on { "border-accent bg-accent text-white" } else { "border-line bg-panel text-ink3 hover:border-accent/40" },
                i + 1,
                esc(t),
                esc(d)
            ));
        }
        let data: Vec<Value> = steps.iter().map(|(_, _, a, b)| serde_json::json!([a, b])).collect();
        s.push_str(&format!(r#"</ol><div aria-live="polite" class="rounded-card p-5 bg-up/10" data-step-panel data-steps='{}'><p class="text-[14px] font-extrabold text-ink">{}</p><p class="mt-1 text-[14px] leading-relaxed text-ink3">{}</p></div></section>"#, esc(&Value::Array(data).to_string()), esc(&steps[1].2), esc(&steps[1].3)));
    }
    s.push_str(r#"<section class="grid grid-cols-1 gap-4 lg:grid-cols-2"><div class="flex flex-col gap-2 rounded-card border border-[#f3d9b1] bg-[#fff4e6] p-5 text-[#6b3a00]">"#);
    s.push_str(&format!(
        r#"<strong class="text-[14px] font-extrabold">{}</strong><p class="text-[13px] leading-relaxed">{}</p><p class="text-[12.5px]">Tip: the company's own PSX filings still arrive. Look for "book closure" or "dividend" on its page.</p></div>"#,
        if open_count > 0.0 { format!("{open_count:.0} announced payout{} still open to buyers.", if open_count == 1.0 { "" } else { "s" }) } else { "Coming up: we can't see them right now.".into() },
        match records_through {
            Some(r) => format!("PSX's dividend list has been unreachable, so our records stop at {}. Dividends announced after that are missing here. Rather than show an empty calendar and call it \"none\", we say it's unknown.", day_label(Some(r))),
            None => "Our dividend records may be incomplete.".into(),
        }
    ));
    if !just_ex.is_empty() {
        s.push_str(r#"<div class="flex flex-col gap-3 rounded-card border border-line bg-panel p-5"><strong class="text-[14px] font-extrabold text-ink">Just went ex-dividend</strong>"#);
        for x in just_ex.iter().take(6) {
            s.push_str(&format!(
                r#"<a href="/stocks/{sy}" class="flex items-center justify-between gap-3 rounded-control bg-panel2/60 px-4 py-3 hover:bg-panel2"><span class="min-w-0"><strong class="text-[14px] text-ink">{sy}</strong><span class="block truncate text-[12.5px] text-muted">{n} &middot; ex {d}, too late to buy for this one</span></span><span class="tnum shrink-0 text-[13px] font-extrabold text-ink">{cd}{star}</span></a>"#,
                sy = esc(x.at("symbol").st()),
                n = esc(x.at("name").st()),
                d = esc(&day_label(x.at("ex_date").as_str())),
                cd = x.at("cash_dividend").f().map(|v| format!("Rs {v}")).unwrap_or_default(),
                star = if x.at("cash_dividend_source").st() == "implied_from_reference_price" { r#"<sup class="text-muted">*</sup>"# } else { "" }
            ));
        }
        if just_ex.iter().any(|x| x.at("cash_dividend_source").st() == "implied_from_reference_price") {
            s.push_str(r#"<p class="text-[12.5px] text-muted">* Worked out from the price drop; PSX hasn't published the exact amount yet.</p>"#);
        }
        s.push_str("</div>");
    }
    s.push_str("</section>");
    if !payers.is_empty() {
        let pj: Vec<Value> = payers.iter().take(8).map(|p| serde_json::json!({"symbol": p.at("symbol"), "name": p.at("name"), "yield": p.at("dividend_yield"), "price": p.at("price"), "dps": p.at("trailing_12m_dps")})).collect();
        let mut btns = String::new();
        for (i, p) in payers.iter().take(8).enumerate() {
            btns.push_str(&format!(r#"<button type="button" data-pick="{i}" aria-pressed="{}" class="h-[34px] rounded-[10px] px-3 text-[12.5px] font-semibold transition-colors {}">{}</button>"#, i == 0, if i == 0 { "bg-accent text-white" } else { "bg-[#141d30] text-[#c5cce0] hover:text-white" }, esc(p.at("symbol").st())));
        }
        s.push_str(&format!(
            r#"<section class="flex flex-col gap-4 rounded-hero bg-navy p-5 text-white sm:p-8" data-div-calc='{}'><span class="text-[12px] font-extrabold uppercase tracking-[0.06em] text-[#aeb9ff]">Calculator</span><h2 class="display text-[18px] sm:text-[20px]">How much would I have been paid?</h2><div class="flex flex-col gap-2"><span class="text-[13px] font-bold text-[#c5cce0]">1. Pick a company</span><div class="flex flex-wrap gap-1.5">{btns}</div></div><div class="flex flex-col gap-2"><label for="div-shares" class="text-[13px] font-bold text-[#c5cce0]">2. How many shares?</label><div class="flex flex-wrap items-center gap-1 sm:gap-1.5"><button type="button" data-shares-delta="-1" aria-label="Fewer shares" class="h-[34px] w-[34px] rounded-[10px] bg-[#141d30] text-[15px] font-bold">&minus;</button><input id="div-shares" inputmode="numeric" value="100" class="tnum h-[34px] w-[64px] sm:w-[96px] rounded-[10px] border border-[#3a4766] bg-[#141d30] px-2 text-center text-[13px] font-bold text-white"><button type="button" data-shares-delta="1" aria-label="More shares" class="h-[34px] w-[34px] rounded-[10px] bg-[#141d30] text-[15px] font-bold">+</button><button type="button" data-shares-set="100" class="h-[34px] rounded-[10px] px-2 text-[12.5px] font-semibold sm:px-3 bg-[#141d30] text-[#c5cce0] hover:text-white">100</button><button type="button" data-shares-set="500" class="h-[34px] rounded-[10px] px-2 text-[12.5px] font-semibold sm:px-3 bg-[#141d30] text-[#c5cce0] hover:text-white">500</button><button type="button" data-shares-set="1000" class="h-[34px] rounded-[10px] px-2 text-[12.5px] font-semibold sm:px-3 bg-[#141d30] text-[#c5cce0] hover:text-white">1,000</button></div></div><div aria-live="polite" class="flex flex-col gap-3 rounded-card border border-[#26324d] bg-[#141d30] p-5"><p class="text-[14px] text-[#c5cce0]" data-calc-intro></p><p class="tnum text-[24px] font-extrabold leading-none text-[#7fe0b8]" data-calc-cash></p><p class="text-[13px] text-[#c5cce0]">in dividends over the last year.</p><div class="grid grid-cols-3 gap-3 border-t border-[#26324d] pt-3 text-[12.5px]"><span><span class="block text-[#8e99b4]">Those shares cost today</span><strong class="tnum text-[13px]" data-calc-cost></strong></span><span><span class="block text-[#8e99b4]">Paid per share last year</span><strong class="tnum text-[13px]" data-calc-dps></strong></span><span><span class="block text-[#8e99b4]">A yearly return of</span><strong class="tnum text-[13px]" data-calc-yield></strong></span></div></div><p class="text-[12.5px] text-[#8e99b4]">Based on what was paid in the past. Companies can raise, cut or skip dividends. Before tax. Not advice.</p></section>"#,
            esc(&Value::Array(pj).to_string())
        ));
    }
    s.push_str("</div>");
    s
}

/// `/dividends`.
pub async fn dividends(Query(q): Q) -> Response {
    let symbol = q.get("symbol").map(|s| s.trim().to_uppercase()).unwrap_or_default();
    let scope = if q.get("scope").map(String::as_str) == Some("k100") { "k100" } else { "" };
    let k = if scope == "k100" { "&inside_kse100=true" } else { "" };
    let cal_path = format!("/v1/calendar/dividends?days=150&limit=300&past_days=120{k}");
    let univ_path = if scope == "k100" { "/v1/screener?inside_kse100=true&summary=true&limit=1".to_string() } else { "/v1/screener?summary=true&limit=1".to_string() };
    let det_path = format!("/v1/dividends/{symbol}");
    let det_ok = !symbol.is_empty() && symbol.chars().all(|c| c.is_ascii_alphanumeric());
    let (cal, univ, det) = tokio::join!(fetch(&cal_path, 60), fetch(&univ_path, 60), async { if det_ok { fetch(&det_path, 60).await } else { None } });
    let mut b = String::from(r#"<div class="enter mx-auto flex max-w-[1200px] flex-col gap-3 px-4 py-3 sm:gap-5 sm:px-6 sm:py-6">"#);
    let empty = Value::Null;
    if cal.is_none() && univ.is_none() {
        b.push_str(&upstream_down("The dividend board did not load", "The API did not respond. Nothing is shown rather than stale or invented numbers. Reload in a moment."));
    } else {
        let cv: &Value = cal.as_deref().unwrap_or(&empty);
        let ys = univ.as_ref().map(|u| u.at("summary")).unwrap_or(&empty);
        let all = cv.at("data").rows();
        let open = cv.at("open").rows();
        let recent = cv.at("recent").rows();
        let cs = cv.at("summary");
        let today = cv.at("as_of").as_str().unwrap_or("").to_string();
        let payers = ys.at("dividend_yield").at("highest_liquid").rows();
        let example = recent.iter().find(|d| d.at("dps").is_present() && d.at("announced_date").is_present());
        b.push_str(r#"<a href="/dividends/this-week" class="mb-4 flex min-h-[48px] items-center justify-between rounded-card border border-line bg-panel px-4 text-[14px] font-semibold text-ink hover:border-accent/40">This week's ex-dates and last days to buy</a>"#);
        b.push_str(&dividend_story(example, cv.at("just_ex").rows(), cs.at("open_count").f().unwrap_or(0.0), cv.at("records_through").as_str(), payers));
        b.push_str(r#"<div class="mt-6 flex flex-col gap-1"><h2 class="display text-[18px] text-ink sm:text-[22px]">The dividend board</h2><p class="max-w-[70ch] text-[14px] leading-relaxed text-muted">Who is paying, the last day to buy and still get it, what the market recently paid out, and any company's record.</p></div>"#);
        b.push_str(&section_title("open", "Still open", "Announced payouts you can still get. Buy on or before the date shown and the shares carry the dividend.", "#5fd35a"));
        if !open.is_empty() {
            b.push_str(r#"<div class="-mx-2 flex gap-2 overflow-x-auto px-2 pb-2 [scrollbar-width:none] sm:-mx-[30px] sm:gap-4 sm:px-[30px]">"#);
            for (i, d) in open.iter().enumerate() {
                b.push_str(&format!(
                    r##"<a href="/dividends?symbol={s}#record" class="flex w-[min(420px,86vw)] shrink-0 flex-col gap-4 rounded-hero bg-panel p-6 transition-transform hover:-translate-y-0.5"><div class="flex items-center gap-3">{mk}<div class="min-w-0 flex-1"><div class="text-[13px] font-semibold text-ink">{s}</div><div class="truncate text-[12.5px] text-muted2">{n}</div></div>{sp}</div><div class="display text-[19px] text-ink">{am}<span class="text-[13px] font-normal tracking-normal text-muted2"> a share</span></div><div class="flex flex-wrap gap-2 text-[12.5px]"><span class="flex items-center gap-1.5 rounded-full bg-up/15 px-3 py-1 font-semibold text-up"><span class="h-[6px] w-[6px] rounded-full bg-up"></span> Buy by {lb}</span><span class="rounded-full bg-panel2 px-3 py-1 text-ink2">ex-date {cd}</span>{py}</div></a>"##,
                    s = esc(d.at("symbol").st()),
                    mk = mark(d.at("symbol").st(), i, 36),
                    n = esc(&if d.at("name").st().is_empty() { title_case(d.at("sector").st()) } else { d.at("name").st().to_string() }),
                    sp = if d.at("is_special").as_bool() == Some(true) { r#"<span class="tnum inline-flex shrink-0 items-center whitespace-nowrap rounded-full px-2 py-[4px] text-[11px] font-medium uppercase leading-none tracking-[0.06em]" style="color:var(--color-warn);background:color-mix(in srgb, var(--color-warn) 14%, transparent)">special</span>"# } else { "" },
                    am = esc(&amount(d)),
                    lb = esc(&pretty(d.at("last_buy_date").as_str(), false)),
                    cd = esc(&countdown(d.at("days_until_ex").as_i64().unwrap_or(0))),
                    py = d.at("payout_yield_pct").f().map(|y| format!(r#"<span class="tnum rounded-full bg-panel2 px-3 py-1 text-ink2">{y}% of price</span>"#)).unwrap_or_default()
                ));
            }
            b.push_str("</div>");
        } else {
            let last = cs.at("most_recent_ex_date").as_str().map(|d| format!("The most recent payout went ex on {} ({}). ", pretty(Some(d), true), cs.at("most_recent_ex_symbols").rows().iter().map(|s| s.st()).collect::<Vec<_>>().join(", "))).unwrap_or_default();
            b.push_str(&format!(r#"<section class="flex flex-col gap-2 rounded-hero bg-panel p-6 sm:p-7"><span class="text-[14px] font-semibold text-ink">Nothing is open to a new buyer right now</span><span class="max-w-[70ch] text-[14px] leading-relaxed text-muted">{}Companies announce a few weeks before the ex date, usually when their boards meet on results, so this fills up again each results season. Recent payouts are below.</span></section>"#, esc(&last)));
        }
        b.push_str(&section_title("recent", "Recently paid", "Every payout that went ex in the last 120 days, by date.", "#5151fc"));
        b.push_str(&format!(r#"<section class="flex min-w-0 flex-col gap-4 rounded-hero bg-panel p-4 sm:gap-5 sm:rounded-hero sm:p-7"><div class="min-w-0"><div class="flex items-center gap-2"><h3 class="text-[13px] font-semibold tracking-[-0.015em] text-ink sm:text-[14px]">Ex dates by day</h3>{}</div><p class="mt-1 hidden text-[13px] leading-snug text-muted sm:block">When entitlements closed, month by month</p></div>{}</section>"#, info("Each square is a day. The deeper the blue, the more companies went ex that day. Hover a day to see which."), ex_calendar(all, &today)));
        b.push_str(&format!(r#"<div class="mt-4 grid grid-cols-[minmax(0,1fr)] gap-4 xl:grid-cols-[minmax(0,1.5fr)_minmax(0,1fr)]"><section class="overflow-hidden rounded-hero bg-panel"><div class="flex items-center gap-2 px-6 pb-3 pt-6"><h3 class="text-[14px] font-semibold tracking-[-0.015em] text-ink">{} recent payouts</h3>{}</div>"#, recent.len(), info("Payouts whose ex date has passed. The yield is that one payout against the price at the time of the last quote, not an annual figure.")));
        if recent.is_empty() {
            b.push_str(r#"<p class="px-6 pb-6 text-[13px] text-muted2">No payout went ex in this window.</p>"#);
        } else {
            b.push_str(r#"<div class="max-h-[620px] overflow-y-auto"><div class="sticky top-0 grid grid-cols-[minmax(0,1fr)_auto] gap-3 border-y border-line bg-panel px-4 py-2.5 text-[12.5px] font-medium text-muted2 sm:grid-cols-[minmax(0,1.6fr)_0.9fr_0.7fr_0.8fr_0.9fr] sm:px-6 sm:py-3"><span>Company</span><span class="text-right">Per share</span><span class="hidden text-right sm:block">Of price</span><span class="hidden sm:block">Period</span><span class="hidden text-right sm:block">Ex date</span></div>"#);
            for (i, d) in recent.iter().enumerate() {
                let scope_q = if scope.is_empty() { String::new() } else { format!("&scope={scope}") };
                b.push_str(&format!(
                    r##"<a href="/dividends?symbol={s}{scope_q}#record" class="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-3 border-b border-linesoft px-4 py-2.5 transition-colors last:border-0 hover:bg-panel2 sm:grid-cols-[minmax(0,1.6fr)_0.9fr_0.7fr_0.8fr_0.9fr] sm:px-6"><span class="flex min-w-0 items-center gap-3">{mk}<span class="min-w-0"><span class="flex items-center gap-1.5 text-[13px] font-semibold text-ink">{s}{sp}</span><span class="block truncate text-[12px] text-muted2">{n}</span><span class="tnum block truncate text-[11px] text-muted3 sm:hidden">ex {exs}{per}</span></span></span><span class="tnum text-right text-[13px] text-ink">{am}{yy}</span><span class="tnum hidden text-right text-[13px] text-ink2 sm:block">{y}</span><span class="hidden truncate text-[12.5px] capitalize text-muted sm:block">{pe}</span><span class="tnum hidden text-right text-[12.5px] text-muted sm:block">{exs}</span></a>"##,
                    s = esc(d.at("symbol").st()),
                    mk = mark(d.at("symbol").st(), i, 30),
                    sp = if d.at("is_special").as_bool() == Some(true) { r#"<span class="rounded-full bg-warn/15 px-1.5 text-[11px] text-warn">special</span>"# } else { "" },
                    n = esc(&if d.at("name").st().is_empty() { title_case(d.at("sector").st()) } else { d.at("name").st().to_string() }),
                    exs = esc(&pretty(d.at("ex_date").as_str(), false)),
                    per = if d.at("period").st().is_empty() { String::new() } else { format!(" &middot; {}", esc(d.at("period").st())) },
                    am = esc(&amount(d)),
                    yy = d.at("payout_yield_pct").f().map(|y| format!(r#"<span class="block text-[12px] text-muted2 sm:hidden">{y}% of price</span>"#)).unwrap_or_default(),
                    y = d.at("payout_yield_pct").f().map(|y| format!("{y}%")).unwrap_or_default(),
                    pe = esc(d.at("period").st())
                ));
            }
            b.push_str("</div>");
        }
        b.push_str("</section></div>");
        // company record
        b.push_str(&section_title("record", "A company's record", "Every payout we hold for one company, and how its dividend has moved year by year.", "#abff5a"));
        b.push_str(r##"<section class="flex flex-col gap-5 rounded-hero bg-panel p-5 sm:p-7"><form method="get" action="/dividends#record" class="flex flex-wrap items-center gap-2">"##);
        if !scope.is_empty() {
            b.push_str(&format!(r#"<input type="hidden" name="scope" value="{scope}">"#));
        }
        b.push_str(&format!(r#"<input name="symbol" value="{}" placeholder="Ticker, e.g. OGDC" class="tnum h-[38px] min-w-0 flex-1 rounded-[10px] bg-panel2 px-3 text-[13px] sm:w-[220px] sm:flex-none uppercase text-ink placeholder:normal-case placeholder:text-muted3 focus:outline-none focus:ring-2 focus:ring-accent/50"><button type="submit" class="h-[38px] rounded-[10px] bg-accent px-4 text-[12.5px] font-bold text-onaccent hover:bg-accentdeep">Show record</button><span class="flex w-full flex-wrap gap-1.5">"#, esc(&symbol)));
        for r in payers.iter().take(8) {
            let s = r.at("symbol").st();
            b.push_str(&format!(r##"<a href="/dividends?symbol={s}{}#record" class="inline-flex h-[32px] items-center rounded-[9px] px-2.5 text-[12.5px] font-semibold {}">{s}</a>"##, if scope.is_empty() { String::new() } else { format!("&scope={scope}") }, if s == symbol { "bg-ink text-bg" } else { "bg-panel2 text-ink3 hover:text-ink" }, s = esc(s)));
        }
        b.push_str("</span></form>");
        let dv: Option<&Value> = det.as_ref().map(|d| if d.at("data").is_object() { d.at("data") } else { &**d });
        let history: &[Value] = dv.map(|d| if d.at("history").is_array() { d.at("history").rows() } else { d.at("data").rows() }).unwrap_or(&[]);
        if symbol.is_empty() {
            b.push_str(r#"<p class="text-[14px] text-muted">Enter a ticker, or pick one of the highest-yielding liquid shares above.</p>"#);
        } else if history.is_empty() {
            b.push_str(&format!(r#"<div class="flex flex-col items-start gap-3 px-5 py-8"><span class="tnum inline-flex items-center whitespace-nowrap rounded-full px-2 py-[4px] text-[11px] font-medium uppercase leading-none tracking-[0.06em]" style="color:var(--color-unverified);background:color-mix(in srgb, var(--color-unverified) 14%, transparent)">Unverified</span><span class="text-[15px] font-semibold text-ink">No dividend record for {}</span><span class="max-w-[46ch] text-[12.5px] leading-relaxed text-muted">PSX published nothing we could match to this ticker. That is an absent record, not a company that pays nothing.</span></div>"#, esc(&symbol)));
        } else if let Some(d) = dv {
            let mut fy: Vec<&Value> = d.at("five_year_history").rows().iter().collect();
            fy.sort_by(|a, b| a.at("fiscal_year").f().unwrap_or(0.0).partial_cmp(&b.at("fiscal_year").f().unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal));
            let fy_max = fy.iter().filter_map(|y| y.at("total_dps").f()).fold(1e-9, f64::max);
            b.push_str(&format!(r#"<div class="grid grid-cols-[minmax(0,1fr)] gap-4 lg:grid-cols-[minmax(0,1fr)_minmax(0,1.3fr)]"><div class="flex flex-col gap-4"><div class="flex items-center gap-3">{}<div><div class="text-[16px] font-semibold tracking-[-0.02em] text-ink">{s}</div><a href="/stocks/{s}" class="text-[12.5px] text-accent">Everything on {s}</a></div></div><div class="grid grid-cols-3 gap-2">"#, mark(&symbol, 2, 44), s = esc(&symbol)));
            for (l, v) in [
                ("Trailing DPS", d.at("trailing_12m_dps").f().map(|v| format!("Rs {}", price(Some(v)))).unwrap_or_default()),
                ("Trailing yield", d.at("trailing_yield_pct").f().map(|v| format!("{v}%")).unwrap_or_default()),
                ("5-year avg DPS", d.at("five_year_average_dps").f().map(|v| format!("Rs {}", price(Some(v)))).unwrap_or_default()),
            ] {
                b.push_str(&format!(r#"<div class="rounded-card bg-panel2 p-4"><div class="text-[12.5px] text-muted">{l}</div><div class="tnum mt-1 text-[14px] font-semibold tracking-[-0.02em] text-ink">{}</div></div>"#, esc(&v)));
            }
            b.push_str("</div>");
            if !fy.is_empty() {
                b.push_str(&format!(r#"<div class="flex flex-col gap-2 rounded-card bg-panel2 p-4"><div class="flex items-center gap-2 text-[13px] text-ink2">Dividend per share by fiscal year {}</div><div class="flex h-[150px] items-end gap-3 pt-4">"#, info("Total cash dividend per share declared for each fiscal year, ordinary plus special.")));
                for y in &fy {
                    let t = y.at("total_dps").f().unwrap_or(0.0);
                    let fyr = n0(y.at("fiscal_year"));
                    b.push_str(&format!(r#"<div class="flex h-full flex-1 flex-col items-center justify-end gap-1.5"><span class="tnum text-[12px] text-ink2">{}</span><span class="w-full max-w-[56px] rounded-t-[6px] bg-lime" style="height:{:.1}%;min-height:3px"></span><span class="tnum text-[12px] text-muted2">FY{}</span></div>"#, price(Some(t)), t / fy_max * 100.0, &fyr[fyr.len().saturating_sub(2)..]));
                }
                b.push_str("</div></div>");
            }
            b.push_str(r#"</div><div class="overflow-hidden rounded-card bg-panel2"><div class="grid grid-cols-[1fr_0.8fr_0.8fr_1fr] gap-3 border-b border-line px-5 py-3 text-[12.5px] font-medium text-muted2"><span>Announced</span><span>Period</span><span class="text-right">Per share</span><span class="text-right">Ex date</span></div><div class="max-h-[380px] overflow-y-auto">"#);
            for h in history.iter().take(30) {
                let per = if h.at("period").st().is_empty() { h.at("type").st() } else { h.at("period").st() };
                let ps = match h.at("dps").f() {
                    Some(v) => format!("Rs {}", price(Some(v))),
                    None => h.at("percent").f().map(|p| format!("{p}%")).unwrap_or_default(),
                };
                let ex = h.at("ex_date").as_str().or(h.at("book_closure_from").as_str());
                b.push_str(&format!(r#"<div class="grid grid-cols-[1fr_0.8fr_0.8fr_1fr] gap-3 border-b border-line/60 px-5 py-2.5 last:border-0"><span class="tnum text-[12.5px] text-ink3">{}</span><span class="truncate text-[12.5px] capitalize text-muted">{}</span><span class="tnum text-right text-[13px] font-medium text-ink">{}</span><span class="tnum text-right text-[12.5px] text-muted">{}</span></div>"#, esc(&pretty(h.at("announced_date").as_str(), true)), esc(per), esc(&ps), esc(&pretty(ex, true))));
            }
            b.push_str("</div></div></div>");
        }
        b.push_str("</section>");
    }
    b.push_str(r#"<div class="mt-2 flex flex-col gap-2">"#);
    b.push_str(&caveat("A trailing yield is what was paid over the last twelve months against today's price. It is a record, never a forecast. A company that paid a large special dividend once will show a high trailing yield it has no obligation to repeat."));
    b.push_str(&caveat("Eligibility follows the ex date as PSX published it. Confirm with your broker before trading on a deadline shown here, and remember that a purchase must settle, not merely be placed."));
    b.push_str("</div></div>");
    let mut pg = Page::new(
        "PSX Dividend Calendar — Pakistan Stock Exchange Payouts and Book Closure Dates",
        "Every announced PSX dividend still open, with the last day you can buy and still receive it, the book closure window and the yield on today's price. Plus recent payouts, the highest trailing yields and each company's payout record.",
        "/dividends",
        "/dividends",
        b,
    );
    pg.ttl = 300;
    serve(pg).await
}

/// Ex dates by day: one small month grid per month for the last four months.
fn ex_calendar(payouts: &[Value], today: &str) -> String {
    use chrono::Datelike;
    let mut by_day: HashMap<String, Vec<String>> = HashMap::new();
    for d in payouts {
        by_day.entry(d.at("ex_date").st().to_string()).or_default().push(d.at("symbol").st().to_string());
    }
    let max = by_day.values().map(|v| v.len()).max().unwrap_or(1).max(1) as f64;
    let Ok(t) = chrono::NaiveDate::parse_from_str(today.get(..10).unwrap_or(today), "%Y-%m-%d") else { return String::new() };
    let mut s = String::from(r#"<div class="grid grid-cols-2 gap-x-4 gap-y-5 sm:gap-6 xl:grid-cols-4">"#);
    for k in (0..4).rev() {
        let mut y = t.year();
        let mut m = t.month() as i32 - k;
        while m < 1 {
            m += 12;
            y -= 1;
        }
        let first = chrono::NaiveDate::from_ymd_opt(y, m as u32, 1).unwrap_or(t);
        let next = if m == 12 { chrono::NaiveDate::from_ymd_opt(y + 1, 1, 1) } else { chrono::NaiveDate::from_ymd_opt(y, m as u32 + 1, 1) }.unwrap_or(t);
        let days = (next - first).num_days() as u32;
        let lead = first.weekday().num_days_from_monday();
        let prefix = format!("{y}-{m:02}");
        let count: usize = by_day.iter().filter(|(k, _)| k.starts_with(&prefix)).map(|(_, v)| v.len()).sum();
        s.push_str(&format!(r#"<div class="flex flex-col gap-2"><div class="flex items-baseline justify-between"><span class="text-[12.5px] font-semibold text-ink sm:text-[14px]">{} {y}</span><span class="tnum text-[11px] text-muted2 sm:text-[12.5px]">{count}<span class="hidden sm:inline"> went ex</span></span></div><div class="grid grid-cols-7 gap-[3px] text-center text-[11px] text-muted3">"#, MONTHS[m as usize - 1]));
        for d in ["M", "T", "W", "T", "F", "S", "S"] {
            s.push_str(&format!("<span>{d}</span>"));
        }
        for _ in 0..lead {
            s.push_str("<span></span>");
        }
        for d in 1..=days {
            let key = format!("{prefix}-{d:02}");
            let list = by_day.get(&key);
            let n = list.map(|l| l.len()).unwrap_or(0);
            let title = match list {
                Some(l) => format!("{}: {}", pretty(Some(&key), true), l.join(", ")),
                None => pretty(Some(&key), true),
            };
            let bg = if n > 0 { format!("color-mix(in srgb, #5151fc {}%, var(--color-panel2))", (30.0 + n as f64 / max * 60.0).round()) } else { "var(--color-panel2)".into() };
            s.push_str(&format!(
                r#"<span title="{}" class="tnum flex aspect-square items-center justify-center rounded-[6px] text-[11px] {} {}" style="background:{bg}">{d}</span>"#,
                esc(&title),
                if n > 0 { "font-semibold text-ink" } else { "text-muted3" },
                if key == today { "ring-2 ring-ink" } else { "" }
            ));
        }
        s.push_str("</div></div>");
    }
    s.push_str("</div>");
    s
}

/// `/dividends/this-week`.
pub async fn dividends_this_week() -> Response {
    let cal = fetch("/v1/calendar/dividends?days=7&limit=300&past_days=7", 60).await;
    let empty = Value::Null;
    let cv: &Value = cal.as_deref().unwrap_or(&empty);
    let open = cv.at("open").rows();
    let just_ex = cv.at("just_ex").rows();
    let recent: Vec<&Value> = cv.at("recent").rows().iter().take(12).collect();
    let share = format!("PSX dividends this week: {}", if open.is_empty() { "see the list".to_string() } else { open.iter().take(3).map(|d| format!("{} (buy by {})", d.at("symbol").st(), day_label(d.at("last_buy_date").as_str()))).collect::<Vec<_>>().join(", ") });
    let mut b = format!(
        r#"<div class="mx-auto flex max-w-[900px] flex-col gap-5 px-4 py-6 sm:px-6 sm:py-8"><a href="/dividends" class="text-[13px] font-semibold text-accent">Dividends</a><h1 class="display text-[24px] text-ink sm:text-[32px]">PSX dividends this week</h1><div class="flex flex-wrap items-center gap-3"><span class="text-[14px] text-ink3">Updated {}</span>{}</div><section class="overflow-hidden rounded-card bg-panel"><h2 class="px-4 pb-2 pt-4 text-[16px] font-bold text-ink sm:px-5">Still open: buy by the date shown</h2>"#,
        esc(&cv.at("as_of").as_str().map(|d| day_label(Some(d))).unwrap_or_else(|| "after each session".into())),
        share_button("/dividends/this-week", &share)
    );
    if open.is_empty() {
        b.push_str(r#"<p class="px-5 pb-5 text-[13px] text-muted">No announced payout is open to buyers in the next 7 days in our records.</p>"#);
    } else {
        b.push_str("<ul>");
        for d in open {
            b.push_str(&format!(r#"<li class="border-t border-linesoft"><a href="/stocks/{s}/dividends" class="flex items-center justify-between gap-3 px-4 py-3 hover:bg-panel2 sm:px-5"><span class="min-w-0"><strong class="block text-[14px] text-ink">{s}</strong><span class="block truncate text-[12.5px] text-muted">{n}</span></span><span class="tnum shrink-0 text-right"><span class="block text-[14px] font-bold text-ink">{am}</span><span class="block text-[12.5px] text-up">Buy by {lb}</span></span></a></li>"#, s = esc(d.at("symbol").st()), n = esc(d.at("name").st()), am = d.at("dps").f().map(|v| format!("Rs {v}")).unwrap_or_default(), lb = esc(&day_label(d.at("last_buy_date").as_str()))));
        }
        b.push_str("</ul>");
    }
    b.push_str("</section>");
    if !just_ex.is_empty() || !recent.is_empty() {
        b.push_str(r#"<section class="overflow-hidden rounded-card bg-panel"><h2 class="px-4 pb-2 pt-4 text-[16px] font-bold text-ink sm:px-5">Just went ex-dividend</h2><ul>"#);
        for d in just_ex.iter().chain(recent.iter().cloned()).take(15) {
            let amt = d.at("cash_dividend").f().or(d.at("dps").f()).map(|v| format!("Rs {v}")).unwrap_or_default();
            b.push_str(&format!(r#"<li class="border-t border-linesoft"><a href="/stocks/{s}/dividends" class="flex items-center justify-between gap-3 px-4 py-3 hover:bg-panel2 sm:px-5"><span class="min-w-0"><strong class="block text-[14px] text-ink">{s}</strong><span class="block truncate text-[12.5px] text-muted">{n} &middot; ex {ex}</span></span><span class="tnum shrink-0 text-[14px] font-bold text-ink">{amt}</span></a></li>"#, s = esc(d.at("symbol").st()), n = esc(d.at("name").st()), ex = esc(&day_label(d.at("ex_date").as_str()))));
        }
        b.push_str("</ul></section>");
    }
    b.push_str(&format!(r#"<p class="text-[12.5px] text-muted2">{}Not investment advice.</p></div>"#, cv.at("records_through").as_str().map(|r| format!("Announced payouts in our records run to {}; payouts since then are recorded on their ex-date. ", day_label(Some(r)))).unwrap_or_default()));
    let mut pg = Page::new(
        "PSX Dividends This Week — Ex-Dates and Last Day to Buy",
        "Pakistan Stock Exchange dividends going ex this week: the last day to buy to get paid, the amount per share, and the shares that just went ex-dividend. Updated after every session.",
        "/dividends/this-week",
        "/dividends",
        b,
    );
    pg.ttl = 3600;
    serve(pg).await
}

// ---------------------------------------------------------------- compare

const COMPARE_MAX: usize = 8;

struct Co {
    symbol: String,
    name: String,
    sector: String,
    price: Option<f64>,
    change_pct: Option<f64>,
    m: Value,
    color: String,
}

fn as_pct(v: Option<f64>) -> Option<f64> {
    v.map(|x| if x.abs() <= 1.0 { x * 100.0 } else { x })
}

fn signed(n: f64, dp: usize) -> String {
    format!("{}{:.dp$}%", if n > 0.0 { "+" } else { "" }, n)
}

fn measure_card(title: &str, info_text: &str, better: Option<&str>, cos: &[Co], get: &dyn Fn(&Co) -> Option<f64>, format: &dyn Fn(f64) -> String, winner: Option<&str>) -> String {
    let mut known: Vec<(&Co, f64)> = cos.iter().filter_map(|c| get(c).map(|v| (c, v))).collect();
    known.sort_by(|a, b| if better == Some("low") { a.1.partial_cmp(&b.1) } else { b.1.partial_cmp(&a.1) }.unwrap_or(std::cmp::Ordering::Equal));
    let missing: Vec<&Co> = cos.iter().filter(|c| get(c).is_none()).collect();
    let max_abs = known.iter().map(|k| k.1.abs()).fold(0.0, f64::max);
    let max_abs = if max_abs == 0.0 { 1.0 } else { max_abs };
    let best: Option<String> = if better.is_some() { winner.map(String::from).or_else(|| known.first().map(|k| k.0.symbol.clone())) } else { None };
    let mut s = format!(
        r#"<div class="flex flex-col rounded-hero bg-panel p-4 sm:rounded-hero sm:p-7 gap-4"><div class="flex flex-wrap items-start gap-3"><div class="min-w-0 flex-1 basis-[240px]"><div class="flex items-center gap-2"><h3 class="text-[13px] font-semibold tracking-[-0.015em] text-ink sm:text-[14px]">{}</h3>{}</div><p class="mt-1 hidden text-[13px] leading-snug text-muted sm:block">{}</p></div></div><div class="flex flex-col gap-2.5">"#,
        esc(title),
        info(info_text),
        match better { Some("low") => "Lower ranks first", Some(_) => "Higher ranks first", None => "Largest first, no winner" }
    );
    for (c, v) in &known {
        s.push_str(&format!(
            r#"<div class="grid grid-cols-[64px_minmax(0,1fr)_auto] items-center gap-3"><a href="/stocks/{sy}" class="tnum flex items-center gap-1.5 text-[12.5px] font-semibold text-ink hover:text-accent"><span class="h-[9px] w-[9px] shrink-0 rounded-full" style="background:{col}"></span>{sy}</a><span class="h-[10px] rounded-full bg-panel2" title="{sy}: {f}"><span class="block h-full rounded-full" style="width:{w:.1}%;background:{col};opacity:{op}"></span></span><span class="tnum flex items-center gap-1.5 text-right text-[12.5px] text-ink">{f}{best}</span></div>"#,
            sy = esc(&c.symbol),
            col = c.color,
            f = esc(&format(*v)),
            w = (v.abs() / max_abs * 100.0).max(3.0),
            op = if *v < 0.0 { "0.35" } else { "1" },
            best = if best.as_deref() == Some(c.symbol.as_str()) { r#"<span class="rounded-full bg-up/15 px-1.5 py-px text-[11px] font-semibold text-up">best</span>"# } else { "" }
        ));
    }
    for c in missing {
        s.push_str(&format!(r#"<div class="grid grid-cols-[64px_minmax(0,1fr)_auto] items-center gap-3 text-muted3"><span class="tnum flex items-center gap-1.5 text-[12.5px]"><span class="h-[9px] w-[9px] shrink-0 rounded-full" style="background:{};opacity:0.4"></span>{}</span><span class="text-[12px]">Not published</span><span class="text-[12.5px]">&mdash;</span></div>"#, c.color, esc(&c.symbol)));
    }
    s.push_str("</div></div>");
    s
}

fn duel_unit(v: Option<f64>, u: &str) -> String {
    match (v, u) {
        (None, _) => String::new(),
        (Some(v), "x") => format!("{v:.2}"),
        (Some(v), "n") => format!("{v}"),
        (Some(v), _) => format!("{v:.1}%"),
    }
}

fn duel_view(d: &Value, quotes: &HashMap<String, (Option<f64>, Option<f64>)>) -> String {
    let side = |s: &Value, a: bool| {
        let q = quotes.get(s.at("symbol").st());
        let sector = if s.at("sector_name").st().is_empty() { String::new() } else { format!(" \u{b7} {}", title_case(s.at("sector_name").st())) };
        let qtxt = match q.and_then(|q| q.0) {
            Some(p) => format!(r#"<span class="tnum text-[12.5px] font-bold">Rs {}{}</span>"#, price(Some(p)), q.and_then(|q| q.1).map(|c| format!(" {}{:.2}%", if c >= 0.0 { "\u{25b2}" } else { "\u{25bc}" }, c.abs())).unwrap_or_default()),
            None => String::new(),
        };
        format!(
            r#"<a href="/stocks/{sy}" class="flex min-w-0 flex-col gap-1 rounded-card p-4 text-white sm:p-6 {cls}"><span class="text-[12px] font-bold opacity-85">{sy}{sec}</span><strong class="text-[14px] font-extrabold leading-tight sm:text-[16px]">{n}</strong>{qtxt}<span class="tnum mt-2 text-[26px] font-extrabold leading-none sm:text-[30px]">{w}</span><span class="text-[12px] font-bold opacity-90">wins</span></a>"#,
            sy = esc(s.at("symbol").st()),
            sec = esc(&sector),
            n = esc(if s.at("name").st().is_empty() { s.at("symbol").st() } else { s.at("name").st() }),
            w = n0(s.at("wins")),
            cls = if a { "bg-accent" } else { "items-end bg-[#0e8a62] text-right" }
        )
    };
    let (a, b) = (d.at("a"), d.at("b"));
    let mut s = format!(
        r#"<section class="flex flex-col gap-4" data-duel><div class="grid grid-cols-[minmax(0,1fr)_44px_minmax(0,1fr)] items-stretch gap-2 sm:gap-3">{}<span class="pop self-center justify-self-center rounded-full bg-ink px-2.5 py-2 text-[13px] font-extrabold text-bg">vs</span>{}</div><p class="rounded-card border border-line bg-panel px-4 py-3.5 text-[14px] leading-relaxed text-ink3"><strong class="text-ink">In short:</strong> {}</p><div class="{SEG_WRAP}" role="group" aria-label="Show">"#,
        side(a, true),
        side(b, false),
        esc(d.at("in_short").st())
    );
    for (id, label) in [("all", "Everything"), ("price", "Price"), ("profit", "Profit"), ("past", "Past"), ("dividends", "Dividends"), ("risk", "Risk")] {
        s.push_str(&format!(r#"<button type="button" data-duel-tab="{id}" aria-pressed="{}" class="{}">{label}</button>"#, id == "all", seg_item(id == "all")));
    }
    s.push_str(r#"</div><div class="rounded-card border border-line bg-panel px-4 sm:px-6">"#);
    for r in d.at("rounds").rows() {
        let unit = r.at("unit").st();
        let (av, bv) = (r.at("a").f(), r.at("b").f());
        let mx = av.unwrap_or(0.0).abs().max(bv.unwrap_or(0.0).abs());
        let mx = if mx == 0.0 { 1.0 } else { mx };
        let win = r.at("winner").st();
        let verdict = match win { "a" => format!("{} better", a.at("symbol").st()), "b" => format!("{} better", b.at("symbol").st()), "tie" => "Tie".into(), _ => "Not scored".into() };
        let vcls = match win { "a" => "bg-accent/10 text-accentdeep", "b" => "bg-[#ddf3ea] text-[#0b6347]", _ => "bg-panel2 text-ink3" };
        let acls = match win { "a" => "bg-accent", "" => "bg-line", _ => "bg-accent/30" };
        let bcls = match win { "b" => "bg-[#0e8a62]", "" => "bg-line", _ => "bg-[#0e8a62]/30" };
        s.push_str(&format!(
            r#"<div data-group="{g}" class="flex flex-col gap-2 border-b border-linesoft py-4 last:border-0"><div class="flex items-start justify-between gap-3"><strong class="text-[14px] font-extrabold text-ink">{l}</strong><span class="shrink-0 rounded-full px-2.5 py-1 text-[12px] font-extrabold {vcls}">{verdict}</span></div><span class="text-[12.5px] text-muted">{ex}</span><div class="grid grid-cols-[64px_minmax(0,1fr)_minmax(0,1fr)_64px] items-center gap-1.5"><strong class="tnum text-[14px] text-accentdeep {aw}">{af}</strong><div class="flex h-[14px] justify-end"><div class="h-[14px] rounded-l-[7px] {acls}" style="width:{aw_}%"></div></div><div class="flex h-[14px] border-l-2 border-ink"><div class="h-[14px] rounded-r-[7px] {bcls}" style="width:{bw_}%"></div></div><strong class="tnum text-right text-[14px] text-[#0b6347] {bw}">{bf}</strong></div></div>"#,
            g = esc(r.at("group").st()),
            l = esc(r.at("label").st()),
            verdict = esc(&verdict),
            ex = esc(r.at("explain").st()),
            af = esc(&duel_unit(av, unit)),
            bf = esc(&duel_unit(bv, unit)),
            aw = if win == "a" { "font-extrabold" } else { "font-semibold" },
            bw = if win == "b" { "font-extrabold" } else { "font-semibold" },
            aw_ = av.unwrap_or(0.0).abs() / mx * 100.0,
            bw_ = bv.unwrap_or(0.0).abs() / mx * 100.0
        ));
    }
    s.push_str(r#"<p class="py-3.5 text-[12px] text-muted">Brighter bar = the better side. Grey = not scored or no data.</p></div>"#);
    let eps = d.at("eps_by_year").rows();
    if !eps.is_empty() {
        let epsmax = eps.iter().flat_map(|e| [e.at("a").f().unwrap_or(0.0).abs(), e.at("b").f().unwrap_or(0.0).abs()]).fold(0.01, f64::max);
        s.push_str(&format!(r#"<div class="flex flex-col gap-4 rounded-card bg-navy p-5 text-white sm:p-7"><span class="text-[12px] font-extrabold uppercase tracking-[0.06em] text-[#aeb9ff]">Profit per share, by year</span><div class="grid h-[180px] items-end gap-3" style="grid-template-columns:repeat({n}, minmax(0, 1fr))">"#, n = eps.len()));
        for e in eps {
            s.push_str(r#"<div class="flex h-full items-end gap-1">"#);
            for (v, c) in [(e.at("a").f(), "bg-[#8b9bff]"), (e.at("b").f(), "bg-[#4fd1a1]")] {
                s.push_str(&format!(
                    r#"<div class="flex h-full flex-1 flex-col items-center justify-end gap-1"><span class="tnum text-[11px] font-bold text-[#c5cce0]">{}</span><div class="w-full rounded-t-[6px] {}" style="height:{:.0}px"></div></div>"#,
                    v.map(|x| format!("{x:.0}")).unwrap_or_default(),
                    if v.map(|x| x < 0.0).unwrap_or(false) { "bg-[#ff8a66]" } else { c },
                    v.map(|x| (x.abs() / epsmax * 140.0).max(3.0)).unwrap_or(0.0)
                ));
            }
            s.push_str("</div>");
        }
        s.push_str(&format!(r#"</div><div class="grid gap-3 text-center text-[12px] text-[#c5cce0]" style="grid-template-columns:repeat({}, minmax(0, 1fr))">"#, eps.len()));
        for e in eps {
            s.push_str(&format!("<span>{}</span>", esc(e.at("year").st())));
        }
        s.push_str(&format!(r#"</div><div class="flex gap-4 text-[12.5px] font-bold"><span class="flex items-center gap-1.5"><span class="h-3 w-3 rounded-[3px] bg-[#8b9bff]"></span>{}</span><span class="flex items-center gap-1.5"><span class="h-3 w-3 rounded-[3px] bg-[#4fd1a1]"></span>{}</span></div></div>"#, esc(a.at("symbol").st()), esc(b.at("symbol").st())));
    }
    s.push_str("</section>");
    s
}

/// Multi-line price chart, every series rebased to 100 at the first close in the window.
fn multi_line(dates: &[String], series: &[(String, String, Vec<Option<f64>>)]) -> String {
    let all: Vec<f64> = series.iter().flat_map(|s| s.2.iter().flatten().cloned()).collect();
    if dates.len() < 2 || all.is_empty() {
        return r#"<div class="flex items-center justify-center rounded-card bg-panel2 text-[12.5px] text-muted2" style="height:300px">Not enough shared history to draw this</div>"#.into();
    }
    let lo0 = all.iter().cloned().fold(100.0, f64::min);
    let hi0 = all.iter().cloned().fold(100.0, f64::max);
    let pad = ((hi0 - lo0) * 0.08).max(1.0);
    let (lo, hi) = (lo0 - pad, hi0 + pad);
    let (w, h) = (1000.0, 1000.0);
    let last = (dates.len() - 1) as f64;
    let x = |i: usize| i as f64 / last * w;
    let y = |v: f64| h - (v - lo) / (hi - lo) * h;
    let mut s = String::from(r#"<div class="flex flex-col gap-2"><div class="flex flex-wrap items-center gap-x-4 gap-y-1.5 text-[12.5px] text-ink2">"#);
    for (n, c, vs) in series {
        let lastv = vs.iter().rev().flatten().next();
        s.push_str(&format!(r#"<span class="tnum flex items-center gap-1.5"><span class="h-[9px] w-[9px] rounded-full" style="background:{c}"></span>{}{}</span>"#, esc(n), lastv.map(|v| format!(" {}", signed(v - 100.0, 1))).unwrap_or_default()));
    }
    s.push_str(r#"</div><div class="relative w-full" style="height:300px"><svg viewBox="0 0 1000 1000" preserveAspectRatio="none" class="h-full w-full" role="img" aria-label="Price performance, rebased to 100">"#);
    s.push_str(&format!(r#"<line x1="0" y1="{0:.1}" x2="1000" y2="{0:.1}" stroke="var(--color-line)" stroke-dasharray="6 6" vector-effect="non-scaling-stroke"/>"#, y(100.0)));
    for (_, c, vs) in series {
        let mut d = String::new();
        let mut pen = false;
        for (i, v) in vs.iter().enumerate() {
            if let Some(v) = v {
                d.push_str(&format!("{}{:.1},{:.1}", if pen { "L" } else { "M" }, x(i), y(*v)));
                pen = true;
            }
        }
        s.push_str(&format!(r#"<path d="{d}" fill="none" stroke="{c}" stroke-width="2" stroke-linejoin="round" vector-effect="non-scaling-stroke"/>"#));
    }
    s.push_str(&format!(r#"</svg></div><div class="flex justify-between text-[11.5px] text-muted2"><span>{}</span><span>{}</span></div></div>"#, esc(&long_date(&dates[0])), esc(&long_date(&dates[dates.len() - 1]))));
    s
}

/// `/compare`.
pub async fn compare(Query(q): Q) -> Response {
    let range = q.get("range").map(String::as_str).filter(|r| ["3M", "6M", "1Y", "5Y"].contains(r)).unwrap_or("1Y").to_string();
    let mut symbols: Vec<String> = Vec::new();
    for s in q.get("symbols").map(String::as_str).unwrap_or("").split(',') {
        let s = s.trim().to_uppercase();
        if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric()) && !symbols.contains(&s) && symbols.len() < COMPARE_MAX {
            symbols.push(s);
        }
    }
    let mut b = String::from(r#"<div class="enter mx-auto flex max-w-[1400px] flex-col gap-3 px-2 py-3 sm:gap-5 sm:px-6 sm:py-6"><h1 class="sr-only">Compare PSX companies side by side</h1>"#);
    // picker
    let full = symbols.len() >= COMPARE_MAX;
    b.push_str(r#"<section class="overflow-hidden rounded-xl bg-panel"><div class="flex flex-col gap-3 px-4 pb-4 pt-1 sm:px-[18px] sm:py-4">"#);
    if !symbols.is_empty() {
        b.push_str(r#"<div class="flex flex-wrap gap-2">"#);
        for s in &symbols {
            let rest: Vec<&String> = symbols.iter().filter(|x| *x != s).collect();
            let href = if rest.is_empty() { "/compare".to_string() } else { format!("/compare?symbols={}", rest.iter().map(|x| x.as_str()).collect::<Vec<_>>().join(",")) };
            b.push_str(&format!(r#"<span class="tnum inline-flex items-center gap-2 rounded-lg bg-panel2 py-1.5 pl-3 pr-2 text-[12.5px] text-ink">{s}<a href="{href}" aria-label="Remove {s}" class="text-muted3 transition-colors hover:text-down">&times;</a></span>"#, s = esc(s), href = esc(&href)));
        }
        b.push_str(r#"<a href="/compare" class="text-[12px] text-accent">Clear all</a></div>"#);
    }
    b.push_str(&format!(
        r#"<button type="button" data-psx-search="compare" data-compare-selected="{}" {} aria-haspopup="dialog" class="flex w-full items-center gap-3 rounded-control border border-line bg-bg px-3.5 py-3 text-left text-[13px] text-muted2 transition-colors hover:border-accentdeep disabled:opacity-50"><svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m21 21-4.34-4.34"/><circle cx="11" cy="11" r="8"/></svg><span class="min-w-0 flex-1 truncate">{}</span></button><p class="hidden text-[11px] leading-snug text-muted3 sm:block">Every company gets its own colour across the charts. Pick exactly two for a verdict on each measure as well. Free, with no cap on how many comparisons you run.</p></div></section>"#,
        esc(&symbols.join(",")),
        if full { "disabled" } else { "" },
        if full { format!("That is {COMPARE_MAX}. Remove one to add another.") } else if symbols.is_empty() { "Search by ticker or company name".into() } else { "Add another company".into() }
    ));
    let mut cos: Vec<Co> = Vec::new();
    let mut duel: Option<Arc<Value>> = None;
    let mut best_map = Value::Null;
    let mut price_runs: Vec<Vec<(String, f64)>> = Vec::new();
    let mut annual_hint = String::new();
    if !symbols.is_empty() {
        let joined = symbols.iter().map(|s| enc(s)).collect::<Vec<_>>().join(",");
        let prices = futures::future::join_all(symbols.iter().map(|s| fetch_prices(s, &range)));
        let cmp_path = format!("/v1/compare?symbols={joined}");
        let duel_path = if symbols.len() == 2 { format!("/v1/compare/duel?symbols={},{}", enc(&symbols[0]), enc(&symbols[1])) } else { String::new() };
        let (cr, dr, pr) = tokio::join!(fetch(&cmp_path, 60), async { if duel_path.is_empty() { None } else { fetch(&duel_path, 60).await } }, prices);
        if let Some(d) = dr.filter(|d| d.at("rounds").is_array()) {
            duel = Some(d);
        }
        price_runs = pr;
        if let Some(c) = &cr {
            best_map = c.at("best").clone();
            for (i, sym) in symbols.iter().enumerate() {
                if let Some(r) = c.at("data").rows().iter().find(|r| r.at("symbol").st() == sym) {
                    let m = r.at("metrics");
                    if m.at("price").is_present() || m.at("eps").is_present() {
                        cos.push(Co { symbol: sym.clone(), name: r.at("name").st().into(), sector: if r.at("sector_name").st().is_empty() { r.at("sector").st().into() } else { r.at("sector_name").st().into() }, price: m.at("price").f(), change_pct: as_pct(m.at("change_pct").f()), m: m.clone(), color: format!("var(--s-c{})", i + 1) });
                        if annual_hint.is_empty() {
                            annual_hint = r.at("fiscal_year").st().to_string();
                        }
                    }
                }
            }
        }
    }
    if cos.is_empty() {
        // popular comparisons
        if let Some(sb) = fetch("/v1/sectors/board", 60).await {
            let mut pairs: Vec<&Value> = sb.at("data").rows().iter().filter(|s| s.at("leaders").rows().len() >= 2).collect();
            pairs.sort_by(|a, b| b.at("total_market_cap").f().unwrap_or(0.0).partial_cmp(&a.at("total_market_cap").f().unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal));
            if !pairs.is_empty() {
                b.push_str(r#"<section class="flex flex-col gap-2"><h2 class="text-[16px] font-bold text-ink">Popular comparisons</h2><div class="grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-3">"#);
                for s in pairs.iter().take(12) {
                    let (l0, l1) = (s.at("leaders").idx(0), s.at("leaders").idx(1));
                    b.push_str(&format!(r#"<a href="/compare?symbols={},{}" class="group flex flex-col gap-2 rounded-card border border-line bg-panel p-4 hover:border-accent/40"><span class="flex items-center justify-between gap-2"><span class="truncate text-[13px] font-bold text-ink">{}</span><span class="shrink-0 rounded-full bg-panel2 px-2.5 py-1 text-[12px] font-bold text-accent group-hover:bg-accent group-hover:text-onaccent">Compare</span></span>"#, esc(l0.at("symbol").st()), esc(l1.at("symbol").st()), esc(if s.at("plain_name").st().is_empty() { s.at("name").st() } else { s.at("plain_name").st() })));
                    for (i, r) in [l0, l1].iter().enumerate() {
                        let cp = r.at("change_pct").f();
                        b.push_str(&format!(
                            r#"<span class="grid grid-cols-[28px_minmax(0,1fr)_auto] items-center gap-2.5">{}<span class="min-w-0"><span class="block text-[13px] font-semibold text-ink">{}</span><span class="block truncate text-[11px] text-muted">{}</span></span><span class="tnum text-right text-[12.5px] leading-tight"><span class="block font-semibold text-ink">{}</span>{}</span></span>"#,
                            mark(r.at("symbol").st(), i, 28),
                            esc(r.at("symbol").st()),
                            esc(r.at("name").st()),
                            price(r.at("price").f()),
                            cp.map(|c| format!(r#"<span class="block font-semibold {}">{}{:.2}%</span>"#, if c >= 0.0 { "text-up" } else { "text-down" }, if c >= 0.0 { "\u{25b2}" } else { "\u{25bc}" }, c.abs())).unwrap_or_default()
                        ));
                    }
                    b.push_str(&format!(r#"<span class="tnum text-[11px] text-muted">Size Rs {} vs Rs {}</span></a>"#, compact(l0.at("market_cap").f()), compact(l1.at("market_cap").f())));
                }
                b.push_str("</div></section>");
            }
        }
    } else {
        if let Some(d) = &duel {
            let quotes: HashMap<String, (Option<f64>, Option<f64>)> = cos.iter().map(|c| (c.symbol.clone(), (c.price, c.change_pct))).collect();
            b.push_str(&duel_view(d, &quotes));
        } else {
            b.push_str(r#"<section class="grid grid-cols-2 gap-2 sm:gap-3 lg:grid-cols-4">"#);
            for c in &cos {
                let idx = symbols.iter().position(|s| *s == c.symbol).unwrap_or(0);
                let ch = idx_change(&price_runs, idx);
                b.push_str(&format!(
                    r#"<a href="/stocks/{sy}" class="group relative flex min-w-0 flex-col gap-2 overflow-hidden rounded-card bg-panel p-3.5 transition-colors hover:bg-panel2 sm:gap-3 sm:rounded-hero sm:p-5"><span class="absolute inset-x-0 top-0 h-[5px]" style="background:{col}"></span><div class="flex items-center gap-3">{mk}<div class="min-w-0"><div class="tnum text-[13px] sm:text-[14px] font-semibold text-ink group-hover:text-accent">{sy}</div><div class="truncate text-[12px] text-muted">{n}</div></div></div><div class="flex flex-wrap items-baseline gap-x-2"><span class="tnum text-[14px] sm:text-[17px] font-semibold tracking-[-0.03em] text-ink">{p}</span>{cp}</div><div class="tnum flex flex-wrap gap-x-3 gap-y-0.5 text-[12px] text-muted sm:text-[12px]">{ch}{cap}{sec}</div></a>"#,
                    sy = esc(&c.symbol),
                    col = c.color,
                    mk = mark(&c.symbol, 0, 30),
                    n = esc(if c.name.is_empty() { &c.sector } else { &c.name }),
                    p = c.price.map(|p| format!("Rs {}", price(Some(p)))).unwrap_or_default(),
                    cp = c.change_pct.map(|v| format!(r#"<span class="tnum text-[12.5px] font-semibold" style="color:{}">{}</span>"#, if v >= 0.0 { "var(--color-up)" } else { "var(--color-down)" }, signed(v, 2))).unwrap_or_default(),
                    ch = ch.map(|c| format!("<span>{} over {}</span>", signed(c, 1), range)).unwrap_or_default(),
                    cap = c.m.at("market_cap").f().map(|v| format!("<span>Cap Rs {}</span>", compact(Some(v)))).unwrap_or_default(),
                    sec = if c.sector.is_empty() { String::new() } else { format!(r#"<span class="truncate">{}</span>"#, esc(&title_case(&c.sector))) }
                ));
            }
            b.push_str("</section>");
        }
        // performance
        let mut dates: Vec<String> = price_runs.iter().flatten().map(|p| p.0.clone()).collect();
        dates.sort();
        dates.dedup();
        let perf: Vec<(String, String, Vec<Option<f64>>, Option<f64>)> = cos.iter().map(|c| {
            let idx = symbols.iter().position(|s| *s == c.symbol).unwrap_or(0);
            let run = &price_runs[idx.min(price_runs.len().saturating_sub(1))];
            let base = run.first().map(|r| r.1);
            let map: HashMap<&str, f64> = run.iter().map(|(d, v)| (d.as_str(), *v)).collect();
            let vals = dates.iter().map(|d| match (base, map.get(d.as_str())) { (Some(b), Some(v)) if b != 0.0 => Some(v / b * 100.0), _ => None }).collect();
            (c.symbol.clone(), c.color.clone(), vals, idx_change(&price_runs, idx))
        }).collect();
        let mut ranked: Vec<&(String, String, Vec<Option<f64>>, Option<f64>)> = perf.iter().filter(|p| p.3.is_some()).collect();
        ranked.sort_by(|a, b| b.3.partial_cmp(&a.3).unwrap_or(std::cmp::Ordering::Equal));
        b.push_str(&format!(r#"<div class="flex flex-col rounded-hero bg-panel p-4 sm:rounded-hero sm:p-7 gap-3 sm:gap-5"><div class="flex flex-wrap items-start gap-3"><div class="min-w-0 flex-1 basis-[240px]"><div class="flex items-center gap-2"><h3 class="text-[13px] font-semibold tracking-[-0.015em] text-ink sm:text-[14px]">Price performance</h3>{}</div><p class="mt-1 hidden text-[13px] leading-snug text-muted sm:block">Change since the start of the window, {range}</p></div><div class="grid w-full grid-flow-col gap-1 rounded-full bg-panel2 p-1 sm:flex sm:w-auto sm:flex-wrap">"#, info("Each company's daily close rebased to 0% at the start of the window, so a Rs 30 stock and a Rs 700 stock share one scale. Not adjusted for bonus or rights issues.")));
        for r in ["3M", "6M", "1Y", "5Y"] {
            b.push_str(&format!(r#"<a href="/compare?symbols={}&amp;range={r}" class="tnum rounded-full px-2 py-1.5 text-center text-[12.5px] font-medium transition-colors sm:px-3 {}">{r}</a>"#, esc(&symbols.join(",")), if r == range { "bg-accent text-onaccent" } else { "text-muted hover:text-ink" }));
        }
        b.push_str("</div></div>");
        if let (Some(f), Some(l)) = (ranked.first(), ranked.last()) {
            b.push_str(&format!(r#"<div class="flex flex-wrap items-baseline gap-x-3 gap-y-1"><span class="text-[17px] font-semibold leading-none tracking-[-0.04em] text-ink sm:text-[20px]">{} {}</span><span class="text-[12.5px] text-muted">best over {range}{}</span></div>"#, esc(&f.0), signed(f.3.unwrap_or(0.0), 1), if ranked.len() > 1 { format!(" \u{b7} {} weakest at {}", esc(&l.0), signed(l.3.unwrap_or(0.0), 1)) } else { String::new() }));
        }
        b.push_str(&multi_line(&dates, &perf.iter().map(|p| (p.0.clone(), p.1.clone(), p.2.clone())).collect::<Vec<_>>()));
        b.push_str("</div>");
        if duel.is_none() {
            b.push_str(r#"<section class="flex flex-col gap-3"><h2 class="px-1 text-[15px] font-semibold tracking-[-0.02em] text-ink">How they rank</h2><div class="grid grid-cols-1 gap-3 md:grid-cols-2 xl:grid-cols-3">"#);
            let mf = |c: &Co, k: &str| c.m.at(k).f();
            let bw = |k: &str| best_map.at(k).as_str().map(String::from);
            b.push_str(&measure_card("P/E", "Price over trailing earnings: rupees paid per rupee of annual profit.", Some("low"), &cos, &|c| mf(c, "pe").filter(|p| *p > 0.0), &|n| format!("{n:.1}\u{d7}"), bw("pe").as_deref()));
            b.push_str(&measure_card("Dividend yield", "Trailing 12-month dividends over the price.", Some("high"), &cos, &|c| mf(c, "dividend_yield_pct"), &|n| format!("{n:.2}%"), bw("dividend_yield_pct").as_deref()));
            b.push_str(&measure_card("Profit margin", "Profit after tax as a share of revenue, latest fiscal year.", Some("high"), &cos, &|c| mf(c, "net_margin"), &|n| format!("{n:.1}%"), bw("net_margin").as_deref()));
            b.push_str(&measure_card("EPS growth", "Change in earnings per share from the year before.", Some("high"), &cos, &|c| mf(c, "eps_growth"), &|n| signed(n, 1), bw("eps_growth").as_deref()));
            b.push_str(&measure_card("1-year price change", "Share price change over the last year, excluding dividends.", Some("high"), &cos, &|c| mf(c, "year_change_pct"), &|n| signed(n, 1), None));
            b.push_str(&measure_card("Market cap", "Shares outstanding \u{d7} price. Bigger is only bigger, so no winner is marked.", None, &cos, &|c| mf(c, "market_cap"), &|n| format!("Rs {}", compact(Some(n))), None));
            b.push_str("</div></section>");
        }
        // every figure
        type Get = Box<dyn Fn(&Co) -> Option<f64>>;
        let fm = |k: &'static str| -> Get { Box::new(move |c: &Co| c.m.at(k).f()) };
        let rup: fn(f64) -> String = |n| format!("Rs {}", price(Some(n)));
        let pctf: fn(f64) -> String = |n| format!("{n:.1}%");
        let times: fn(f64) -> String = |n| format!("{n:.1}\u{d7}");
        let sg: fn(f64) -> String = |n| signed(n, 1);
        let covered = cos.first().and_then(|c| c.m.at("dividend_years_covered_5y").f()).unwrap_or(5.0);
        let figs: Vec<(String, Get, Box<dyn Fn(f64) -> String>, Option<&'static str>)> = vec![
            ("Price".into(), Box::new(|c: &Co| c.price), Box::new(rup), None),
            ("Today".into(), Box::new(|c: &Co| c.change_pct), Box::new(|n| signed(n, 2)), None),
            ("Market cap".into(), fm("market_cap"), Box::new(|n| format!("Rs {}", compact(Some(n)))), None),
            ("P/E".into(), fm("pe"), Box::new(times), Some("pe")),
            ("Mid-cycle P/E".into(), fm("mid_cycle_pe"), Box::new(times), Some("mid_cycle_pe")),
            ("Price / sales".into(), fm("price_to_sales"), Box::new(times), None),
            ("Dividend yield".into(), fm("dividend_yield_pct"), Box::new(|n| format!("{n:.2}%")), Some("dividend_yield_pct")),
            ("DPS, trailing 12m".into(), fm("trailing_dps"), Box::new(rup), None),
            ("Payout ratio".into(), fm("payout_ratio_pct"), Box::new(pctf), None),
            ("Dividend growth, 5y".into(), fm("dividend_growth_5y_pct"), Box::new(pctf), Some("dividend_growth_5y_pct")),
            (format!("Years paid of last {covered:.0}{}", if covered < 5.0 { " (record starts 2025)" } else { "" }), fm("dividend_years_paid_5y"), Box::new(move |n| format!("{n:.0} of {covered:.0}")), Some("dividend_years_paid_5y")),
            ("Revenue".into(), fm("revenue"), Box::new(|n| format!("Rs {}", compact(Some(n * 1e6)))), None),
            ("Net profit".into(), fm("net_profit"), Box::new(|n| format!("Rs {}", compact(Some(n * 1e6)))), None),
            ("EPS".into(), fm("eps"), Box::new(rup), Some("eps")),
            ("Profit margin".into(), fm("net_margin"), Box::new(pctf), Some("net_margin")),
            ("EPS growth".into(), fm("eps_growth"), Box::new(sg), Some("eps_growth")),
            ("5-year price CAGR".into(), fm("cagr_5y"), Box::new(sg), None),
            ("Free float".into(), fm("free_float_pct"), Box::new(pctf), None),
            ("Volatility, 20 days".into(), fm("volatility_20d_pct"), Box::new(pctf), None),
            ("Beta, 1 year (vs KSE-100)".into(), fm("beta_1y"), Box::new(|n| format!("{n:.2}")), None),
        ];
        b.push_str(&format!(r#"<section class="overflow-hidden rounded-xl bg-panel"><header class="flex flex-wrap items-center gap-x-3 gap-y-1 px-4 pb-2 pt-4 sm:gap-y-2 sm:px-5 sm:pb-3 sm:pt-5"><h2 class="text-[16px] font-semibold tracking-[-0.02em] text-ink">Every figure</h2>{}</header>"#, if annual_hint.is_empty() { String::new() } else { format!(r#"<span class="tnum text-[12px] text-muted2">annuals: FY{}</span>"#, esc(&annual_hint)) }));
        b.push_str(r#"<div class="overflow-x-auto"><table class="w-full min-w-[640px] border-collapse"><thead><tr class="border-b border-line"><th class="px-4 py-3 text-left align-bottom"><span class="eyebrow">Measure</span></th>"#);
        for c in &cos {
            b.push_str(&format!(r#"<th class="px-4 py-3 text-right align-bottom"><a href="/stocks/{s}" class="tnum inline-flex items-center gap-1.5 text-[13px] font-semibold text-ink hover:text-accent"><span class="h-[9px] w-[9px] rounded-full" style="background:{}"></span>{s}</a></th>"#, c.color, s = esc(&c.symbol)));
        }
        b.push_str("</tr></thead><tbody>");
        for (label, get, format, key) in &figs {
            let winner = key.and_then(|k| best_map.at(k).as_str());
            b.push_str(&format!(r#"<tr class="border-b border-linesoft/60 last:border-0 hover:bg-panel2/60"><td class="px-4 py-2.5 text-[12.5px] text-ink3">{}</td>"#, esc(label)));
            for c in &cos {
                let is_best = winner == Some(c.symbol.as_str());
                let cell = match get(c) {
                    Some(v) => format(v),
                    None => String::new(),
                };
                b.push_str(&format!(
                    r#"<td class="tnum px-4 py-2.5 text-right text-[12.5px] {}">{}{}</td>"#,
                    if is_best { "font-semibold text-up" } else { "text-ink3" },
                    if cell.is_empty() { r#"<span class="text-muted3">&mdash;</span>"#.to_string() } else { esc(&cell) },
                    if is_best { r#"<span class="ml-1.5 text-[11px] text-up">best</span>"# } else { "" }
                ));
            }
            b.push_str("</tr>");
        }
        b.push_str("</tbody></table></div></section>");
        b.push_str(&caveat(r#"The <span class="text-up">best</span> marker only appears where better has one clear direction, such as a lower P/E or a higher yield. It is never shown on size, and it is not a recommendation: a cheap multiple often prices in a real problem."#));
        b.push_str(&caveat("Return on equity, price to book and debt are not shown: they need balance-sheet lines that PSX publishes only inside the audited PDFs. Prices are daily closes, unadjusted. A dash means unknown, never zero. Every figure is reproducible from <code class=\"tnum text-[11px]\">https://api.psxlens.com/v1/compare?symbols=\u{2026}</code>"));
    }
    b.push_str("</div>");
    let mut pg = Page::new(
        "Compare PSX Stocks — Pakistan Stock Exchange Share Comparison Side by Side",
        "Compare Pakistan Stock Exchange companies head to head: price performance on one chart, P/E, dividend yield, profit margin and earnings growth ranked side by side, and four years of revenue and profit. Free, up to eight at once.",
        "/compare",
        "/compare",
        b,
    );
    pg.ttl = 300;
    serve(pg).await
}

fn idx_change(runs: &[Vec<(String, f64)>], idx: usize) -> Option<f64> {
    let run = runs.get(idx)?;
    let base = run.first()?.1;
    if run.len() > 1 && base != 0.0 { Some((run.last()?.1 / base - 1.0) * 100.0) } else { None }
}

/// Daily closes for a symbol and window, oldest first.
async fn fetch_prices(sym: &str, range: &str) -> Vec<(String, f64)> {
    let Some(r) = fetch(&format!("/v1/prices/{}?range={}&limit=2000", enc(sym), enc(range)), 60).await else { return Vec::new() };
    let raw = if r.at("prices").is_array() { r.at("prices") } else if r.at("data").is_array() { r.at("data") } else if r.at("data").at("data").is_array() { r.at("data").at("data") } else { r.at("data").at("prices") };
    let mut v: Vec<(String, f64)> = raw.rows().iter().filter_map(|x| Some((x.at("date").as_str().or(x.at("trade_date").as_str())?.to_string(), x.at("close").f()?))).collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

#[allow(dead_code)]
fn _unused(_: RawQuery) {}

#[cfg(test)]
mod find_control_tests {
    #[test]
    fn controls_are_forms_with_the_same_query_as_the_old_links() {
        let p = super::Find { w: Some("pays".into()), o: None, every: None, fn_: None, sec: Some("Oil & Gas".into()) };
        let h = super::find_control(&super::find_params(&p, Some("pays,high"), Some("pe"), None, None, None), "c", r#" aria-pressed="true""#, "High");
        assert!(!h.contains("<a "));
        assert!(h.starts_with(r#"<form method="get" action="/screener#find""#));
        assert!(h.contains(r#"<input type="hidden" name="w" value="pays,high"><input type="hidden" name="o" value="pe"><input type="hidden" name="sec" value="Oil &amp; Gas">"#));
        assert!(h.contains(r#"<button type="submit" class="cursor-pointer c" aria-pressed="true">High</button>"#));
    }
}
