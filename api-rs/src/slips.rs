//! Slips: the BTB website as plain HTML pages served by this server, each one the answer of one API tool.
//! `/w/{wallet}` is the wallet slip: a public, read only statement of what a wallet holds (wallet_overview).
//! No JavaScript. A wallet takes 5 to 25 seconds to read, so the first visit answers at once with a slip that
//! refreshes itself (meta refresh) while the read runs in the background; results are kept for two minutes.

use serde_json::Value;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const FRESH: Duration = Duration::from_mins(2);
const FAILED_FOR: Duration = Duration::from_secs(30);
const MAX_ENTRIES: usize = 5_000;
/// Wallet reads running at once; more wait their turn (each one fans out to many RPCs).
pub static READS: LazyLock<tokio::sync::Semaphore> = LazyLock::new(|| tokio::sync::Semaphore::new(8));

enum Entry {
    Pending(Instant),
    Done(Instant, Result<Value, String>),
}

static CACHE: LazyLock<Mutex<HashMap<String, Entry>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

pub enum Lookup {
    Ready(Result<Value, String>, Instant),
    Reading,
    /// Nothing usable: the caller starts a read (this call has already marked it pending).
    Start,
}

/// What the cache holds for `key`; marks it pending when the caller must start a read.
pub fn lookup(key: &str) -> Lookup {
    let mut c = CACHE.lock().unwrap();
    match c.get(key) {
        Some(Entry::Done(at, Ok(v))) if at.elapsed() < FRESH => return Lookup::Ready(Ok(v.clone()), *at),
        Some(Entry::Done(at, Err(e))) if at.elapsed() < FAILED_FOR => return Lookup::Ready(Err(e.clone()), *at),
        Some(Entry::Pending(at)) if at.elapsed() < Duration::from_mins(2) => return Lookup::Reading,
        _ => {}
    }
    if c.len() >= MAX_ENTRIES {
        c.retain(|_, e| match e {
            Entry::Pending(at) | Entry::Done(at, _) => at.elapsed() < FRESH,
        });
    }
    c.insert(key.to_string(), Entry::Pending(Instant::now()));
    Lookup::Start
}

pub fn store(key: &str, result: Result<Value, String>) {
    CACHE.lock().unwrap().insert(key.to_string(), Entry::Done(Instant::now(), result));
}

/// The key a wallet is cached under, or None when it is not an address: EVM addresses lower case, Solana as given.
pub fn wallet_key(raw: &str) -> Option<String> {
    let w = raw.trim();
    if w.len() == 42 && w.starts_with("0x") && w[2..].chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(w.to_lowercase());
    }
    crate::solana::is_address(w).then(|| w.to_string())
}

// ---- HTML ----

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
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

fn num(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0.0)
}

/// $124,701 for large sums, $12.34 below a thousand, $0.0012 for dust.
fn usd(x: f64) -> String {
    let sign = if x < 0.0 { "-" } else { "" };
    let a = x.abs();
    if a >= 1000.0 {
        let s = format!("{a:.0}");
        let mut out = String::new();
        for (i, c) in s.chars().enumerate() {
            if i > 0 && (s.len() - i) % 3 == 0 {
                out.push(',');
            }
            out.push(c);
        }
        format!("{sign}${out}")
    } else if a >= 1.0 || a == 0.0 {
        format!("{sign}${a:.2}")
    } else {
        format!("{sign}${a:.4}")
    }
}

/// A token amount for people: about six significant digits, thousands separated, no float noise.
fn amount(raw: &str) -> String {
    let Ok(x) = raw.trim().parse::<f64>() else { return raw.to_string() };
    if x == 0.0 {
        return "0".into();
    }
    let a = x.abs();
    let s = if a >= 1e15 {
        format!("{:.3e}", x)
    } else if a >= 1000.0 {
        usd(x).trim_start_matches(['-', '$']).to_string().split('.').next().unwrap_or("").to_string()
    } else {
        let digits = (6 - (a.log10().floor() as i32) - 1).clamp(0, 10) as usize;
        let t = format!("{x:.digits$}");
        if t.contains('.') { t.trim_end_matches('0').trim_end_matches('.').to_string() } else { t }
    };
    s
}

fn short(w: &str) -> String {
    if w.len() > 12 { format!("{}...{}", &w[..6], &w[w.len() - 4..]) } else { w.to_string() }
}

const STYLE: &str = r#"
:root{--desk:#2A2925;--paper:#F5F1E6;--ink:#1C1B19;--muted:#5E5A52;--rule:#9A958A;--stamp:#B4410F;--onDesk:#D9D4C7}
*{box-sizing:border-box}
body{margin:0;background:var(--desk);color:var(--ink);font-family:"IBM Plex Sans",system-ui,sans-serif;line-height:1.45}
a{color:var(--ink)}a:hover{color:var(--stamp)}
.top{max-width:560px;margin:0 auto;padding:16px;display:flex;justify-content:space-between;align-items:center;gap:12px;font-family:"IBM Plex Mono",ui-monospace,monospace;font-size:13px;color:var(--onDesk)}
.top a{color:var(--onDesk);text-decoration:none}
.slip{max-width:560px;margin:0 auto 32px;background:var(--paper);border-top:3px dashed var(--desk);border-bottom:3px dashed var(--desk);padding:22px 20px;display:flex;flex-direction:column;gap:20px}
.mono{font-family:"IBM Plex Mono",ui-monospace,monospace}
.label{font-family:"IBM Plex Mono",ui-monospace,monospace;font-size:12px;color:var(--muted);letter-spacing:.08em;text-transform:uppercase}
.head{display:flex;justify-content:space-between}
.big{font-size:44px;font-weight:700;letter-spacing:-.02em;line-height:1.05;margin:2px 0}
.note{font-size:13px;color:var(--muted)}
.rows{display:flex;flex-direction:column;font-family:"IBM Plex Mono",ui-monospace,monospace;font-size:14px}
.row{display:flex;justify-content:space-between;gap:12px;padding:9px 0;border-bottom:1px dotted var(--rule)}
.row span:first-child{min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.row .sub{color:var(--muted)}
.box{border:1px solid var(--ink);padding:12px;font-size:14px}
.warn{border-color:var(--stamp)}
.warn b{color:var(--stamp)}
form{display:flex;gap:8px;flex-wrap:wrap}
input{flex:1 1 240px;min-height:44px;padding:0 12px;border:1px solid var(--ink);background:#fff;font:inherit;font-family:"IBM Plex Mono",ui-monospace,monospace;font-size:14px}
button{min-height:44px;padding:0 18px;border:0;background:var(--ink);color:var(--paper);font:inherit;font-weight:600;cursor:pointer}
.link{word-break:break-all;font-size:13px}
"#;

fn page(title: &str, refresh: Option<u32>, body: &str) -> String {
    let refresh = refresh.map(|s| format!(r#"<meta http-equiv="refresh" content="{s}">"#)).unwrap_or_default();
    format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">{refresh}<title>{}</title><link rel="preconnect" href="https://fonts.gstatic.com" crossorigin><link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=IBM+Plex+Mono:wght@400;500&family=IBM+Plex+Sans:wght@400;600;700&display=swap"><style>{STYLE}</style></head><body><div class="top"><a href="/w">BTB</a><span>Wallet slip</span></div>{body}</body></html>"#,
        esc(title)
    )
}

fn rows(items: impl IntoIterator<Item = (String, String, String)>) -> String {
    let mut out = String::from(r#"<div class="rows">"#);
    for (left, sub, right) in items {
        let sub = if sub.is_empty() { String::new() } else { format!(r#" <span class="sub">{}</span>"#, esc(&sub)) };
        out.push_str(&format!(r#"<div class="row"><span>{}{sub}</span><span>{}</span></div>"#, esc(&left), esc(&right)));
    }
    out.push_str("</div>");
    out
}

/// `/w`: paste a wallet.
pub fn home(error: Option<&str>) -> String {
    let err = error.map(|e| format!(r#"<div class="box warn"><b>{}</b></div>"#, esc(e))).unwrap_or_default();
    page(
        "BTB wallet slip",
        None,
        &format!(
            r#"<main class="slip"><div class="head"><span class="label">Wallet slip</span><span class="label">BTB</span></div><div><div class="big">Any wallet, in plain words.</div><p class="note">Paste an EVM or Solana address. You get a public, read only slip of what it holds across DeFi, which you can share as a link. Nothing to connect, nothing to sign.</p></div>{err}<form action="/w" method="get"><label class="label" for="wallet" style="flex-basis:100%">Wallet address</label><input id="wallet" name="wallet" placeholder="0x... or a Solana address" autocomplete="off" spellcheck="false" required><button type="submit">Read wallet</button></form></main>"#
        ),
    )
}

/// The slip shown while a wallet is being read; refreshes itself.
pub fn reading(wallet: &str) -> String {
    page(
        &format!("Reading {}", short(wallet)),
        Some(3),
        &format!(
            r#"<main class="slip"><div class="head"><span class="label">Wallet slip</span><span class="label">BTB</span></div><div><div class="mono">{}</div><div class="big">Reading...</div><p class="note">Checking tokens, pools and protocols on every chain this wallet uses. This takes 5 to 25 seconds; the page updates by itself.</p></div></main>"#,
            esc(wallet)
        ),
    )
}

pub fn failed(wallet: &str, error: &str) -> String {
    page(
        "Wallet slip",
        None,
        &format!(
            r#"<main class="slip"><div class="head"><span class="label">Wallet slip</span><span class="label">BTB</span></div><div class="mono">{}</div><div class="box warn"><b>Could not read this wallet.</b> {}</div><p class="note"><a href="">Try again</a> in a moment.</p></main>"#,
            esc(wallet),
            esc(error)
        ),
    )
}

/// The wallet slip itself, from a wallet_overview answer.
pub fn wallet(wallet: &str, o: &Value, read_at: Instant, base_url: &str) -> String {
    let b = &o["breakdown"];
    let net = num(&o["netWorthUsd"]);
    let age = read_at.elapsed().as_secs();
    let when = if age < 60 { "just now".to_string() } else { format!("{} min ago", age / 60) };

    let mut summary = vec![
        ("In the wallet".to_string(), String::new(), usd(num(&b["walletUsd"]))),
        ("In liquidity pools".to_string(), String::new(), usd(num(&b["liquidityPoolsUsd"]))),
        ("In protocols".to_string(), String::new(), usd(num(&b["protocolsUsd"]))),
    ];
    if num(&b["debtUsd"]) > 0.0 {
        summary.push(("Borrowed".into(), String::new(), usd(-num(&b["debtUsd"]))));
    }
    if num(&b["uncollectedFeesUsd"]) > 0.0 {
        summary.push(("Pool fees to collect".into(), String::new(), usd(num(&b["uncollectedFeesUsd"]))));
    }

    let mut body = format!(
        r#"<main class="slip"><div class="head"><span class="label">Wallet slip</span><span class="label">BTB</span></div><div><div class="mono">{}</div><div class="big">{}</div><p class="note">Net worth, read {when}. Tokens, pools and protocols, each counted once.</p></div>{}"#,
        esc(&short(wallet)),
        usd(net),
        rows(summary)
    );

    let warnings: Vec<&Value> = o["warnings"].as_array().into_iter().flatten().collect();
    if !warnings.is_empty() {
        body.push_str(r#"<section><div class="label">Needs attention</div>"#);
        for w in warnings {
            body.push_str(&format!(r#"<div class="box warn" style="margin-top:8px"><b>{}</b></div>"#, esc(w["message"].as_str().unwrap_or(""))));
        }
        body.push_str("</section>");
    }
    let opps: Vec<&Value> = o["opportunities"].as_array().into_iter().flatten().collect();
    if !opps.is_empty() {
        body.push_str(r#"<section><div class="label">Could earn more</div>"#);
        for p in opps.iter().take(5) {
            body.push_str(&format!(r#"<div class="box" style="margin-top:8px">{}</div>"#, esc(p["message"].as_str().unwrap_or(""))));
        }
        body.push_str("</section>");
    }

    let h = &o["holdings"];
    let mut lps: Vec<&Value> = h["liquidityPools"].as_array().into_iter().flatten().collect();
    lps.sort_by(|a, b| num(&b["valueUsd"]).total_cmp(&num(&a["valueUsd"])));
    if !lps.is_empty() {
        body.push_str(r#"<section><div class="label">Liquidity pools</div>"#);
        body.push_str(&rows(lps.iter().map(|p| {
            let range = match p["inRange"].as_bool() { Some(false) => ", out of range", _ => "" };
            (p["pair"].as_str().unwrap_or("?").to_string(), format!("{} on {}{range}", p["dex"].as_str().unwrap_or(""), p["chain"].as_str().unwrap_or("")), usd(num(&p["valueUsd"])))
        })));
        body.push_str("</section>");
    }

    let mut protocols: Vec<&Value> = h["protocols"].as_array().into_iter().flatten().filter(|g| num(&g["usd"]) >= 0.01).collect();
    protocols.sort_by(|a, b| num(&b["usd"]).total_cmp(&num(&a["usd"])));
    if !protocols.is_empty() {
        body.push_str(r#"<section><div class="label">Protocols</div>"#);
        for g in protocols {
            body.push_str(&format!(
                r#"<div class="row" style="font-weight:600;font-family:inherit;border-bottom:1px solid var(--ink);margin-top:10px"><span>{} <span class="sub" style="font-weight:400">{}</span></span><span class="mono">{}</span></div>"#,
                esc(g["protocol"].as_str().unwrap_or("?")),
                esc(g["category"].as_str().unwrap_or("")),
                usd(num(&g["usd"]))
            ));
            let mut ps: Vec<&Value> = g["positions"].as_array().into_iter().flatten().filter(|p| num(&p["usd"]) >= 0.01).collect();
            ps.sort_by(|a, b| num(&b["usd"]).total_cmp(&num(&a["usd"])));
            let more = ps.len().saturating_sub(8);
            body.push_str(&rows(ps.iter().take(8).map(|p| {
                let what = match p["kind"].as_str() { Some("locked") => "locked", Some("lp") => "pool", Some("vault") => "vault", Some("lent") => "supplied", Some("staked") => "staked", _ => "" };
                let held = match p["underlying"]["symbol"].as_str() {
                    Some(u) => format!("{} {u}", amount(p["underlying"]["amount"].as_str().unwrap_or(""))),
                    None => match p["tokens"].as_array() {
                        Some(t) => t.iter().map(|x| format!("{} {}", amount(x["amount"].as_str().unwrap_or("")), x["symbol"].as_str().unwrap_or(""))).collect::<Vec<_>>().join(" + "),
                        None => format!("{} {}", amount(p["amount"].as_str().unwrap_or("")), p["symbol"].as_str().unwrap_or("")).trim().to_string(),
                    },
                };
                let sub = [what.to_string(), held, format!("on {}", p["chain"].as_str().unwrap_or(""))].into_iter().filter(|x| !x.trim().is_empty()).collect::<Vec<_>>().join(", ");
                let value = p["usd"].as_f64().or(p["valueUsd"].as_f64()).unwrap_or(0.0);
                (p["name"].as_str().unwrap_or("?").to_string(), sub, usd(value))
            })));
            if more > 0 {
                body.push_str(&format!(r#"<p class="note">and {more} more</p>"#));
            }
        }
        body.push_str("</section>");
    }

    let mut tokens: Vec<&Value> = h["walletTokens"].as_array().into_iter().flatten().filter(|t| num(&t["usd"]) >= 0.01).collect();
    tokens.sort_by(|a, b| num(&b["usd"]).total_cmp(&num(&a["usd"])));
    if !tokens.is_empty() {
        body.push_str(r#"<section><div class="label">In the wallet</div>"#);
        body.push_str(&rows(tokens.iter().take(15).map(|t| {
            let chain = t["chain"].as_str().unwrap_or("");
            let chain = chain.chars().next().map(|c| c.to_uppercase().collect::<String>() + &chain[c.len_utf8()..]).unwrap_or_default();
            (t["symbol"].as_str().unwrap_or("?").to_string(), format!("{} on {chain}", amount(t["amount"].as_str().unwrap_or(""))), usd(num(&t["usd"])))
        })));
        body.push_str("</section>");
    }

    let missing: Vec<String> = o["sources"].as_object().into_iter().flatten().filter(|(_, v)| v.as_str().is_some_and(|s| s.starts_with("failed"))).map(|(k, _)| k.clone()).collect();
    if !missing.is_empty() {
        body.push_str(&format!(r#"<div class="box warn">Some of this wallet could not be read just now ({}), so the total may be low. <a href="">Read again</a>.</div>"#, esc(&missing.join(", "))));
    }

    body.push_str(&format!(
        r#"<section><div class="label">Share this slip</div><div class="mono link" style="margin-top:6px">{}/w/{}</div></section><p class="note">This page is public and read only. Nothing moves until the wallet owner signs. Not financial advice.</p><p class="note"><a href="/w">Read another wallet</a></p></main>"#,
        esc(base_url),
        esc(wallet)
    ));
    page(&format!("{} wallet slip", short(wallet)), None, &body)
}
