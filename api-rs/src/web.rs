//! BTB Data: the website for BTB's DeFi data API, served by this server as plain HTML. It sells the data: what is
//! covered (Home, Data), a live playground (Try it), plans (Pricing), health (Status) and the reference (Docs).
//! Pages are built only from the API's own tools. /sign stays: the API's build tools hand out links to it.

use crate::{signlink, tools, App};
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::time::Instant;

type Q = Query<HashMap<String, String>>;

pub fn routes(r: Router<App>) -> Router<App> {
    // The root is also the MCP address (mcp.btb.finance): MCP clients POST to it, browsers GET the home page.
    r.route("/", get(root_get).post(crate::mcp))
        .route("/logo.png", get(|| async { png(LOGO_192) }))
        .route("/favicon.png", get(|| async { png(LOGO_192) }))
        .route("/favicon.ico", get(|| async { png(LOGO_192) }))
        .route("/logo-512.png", get(|| async { png(LOGO_512) }))
        .route("/data", get(data))
        .route("/try", get(try_it))
        .route("/pricing", get(pricing))
        .route("/status", get(status))
        .route("/account", get(account))
        .route("/docs", get(docs))
        .route("/sign", get(|| async { page_only(sign_redirect()) }))
        .route("/sign/{token}", get(sign))
        // Links from the first version: sign links keep working, the old app pages go to the data pages.
        .route("/s", get(|| async { page_only(sign_redirect()) }))
        .route("/s/{token}", get(|Path(t): Path<String>| async move { redirect(&format!("/sign/{t}")) }))
        .route("/portfolio", get(|| async { redirect("/data#wallets") }))
        .route("/portfolio/{w}", get(|| async { redirect("/data#wallets") }))
        .route("/pools", get(|| async { redirect("/data#pools") }))
        .route("/protocols", get(|| async { redirect("/data#protocols") }))
        .route("/call", get(|| async { redirect("/try") }))
}

// ---- calling the API ----

/// One API tool call, the way /api/mcp answers it: Rust tools here, the others from the TypeScript connector.
async fn api(app: &App, tool: &str, args: Map<String, Value>) -> Result<Value, String> {
    let started = Instant::now();
    let r = api_uncounted(app, tool, args).await;
    crate::stats::record("Web app", tool, r.is_ok(), started);
    r
}

async fn api_uncounted(app: &App, tool: &str, args: Map<String, Value>) -> Result<Value, String> {
    if tools::has(tool) {
        return crate::run_tool(app, tool, &args).await.map_err(|e| e.0.trim_start_matches("Input validation error: ").to_string());
    }
    let msg = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": args } });
    let v = crate::upstream_rpc(app, &msg).await.map_err(|e| format!("could not reach the API ({e})"))?;
    if let Some(e) = v.get("error") {
        return Err(e["message"].as_str().unwrap_or("the API refused").to_string());
    }
    let text = v["result"]["content"][0]["text"].as_str().unwrap_or("");
    if v["result"]["isError"] == true {
        return Err(text.trim_matches('"').to_string());
    }
    Ok(serde_json::from_str(text).unwrap_or_else(|_| json!(text)))
}

fn args(pairs: &[(&str, Value)]) -> Map<String, Value> {
    pairs.iter().filter(|(_, v)| !v.is_null() && v.as_str() != Some("")).map(|(k, v)| (k.to_string(), v.clone())).collect()
}
fn q<'a>(q: &'a HashMap<String, String>, k: &str) -> &'a str {
    q.get(k).map(|s| s.trim()).unwrap_or("")
}
/// The wallet this browser connected (a cookie the connect script sets), if any.
fn cookie_wallet(h: &HeaderMap) -> Option<String> {
    let c = h.get("cookie")?.to_str().ok()?;
    let w = c.split(';').filter_map(|p| p.trim().strip_prefix("btb_wallet=")).next()?.to_string();
    is_wallet(&w).then_some(w)
}
fn is_evm(w: &str) -> bool {
    w.len() == 42 && w.starts_with("0x") && w[2..].chars().all(|c| c.is_ascii_hexdigit())
}
fn is_wallet(w: &str) -> bool {
    is_evm(w) || crate::solana::is_address(w)
}

fn redirect(to: &str) -> Response {
    (StatusCode::SEE_OTHER, [("location", to.to_string())]).into_response()
}
fn page_only(body: String) -> Response {
    (StatusCode::OK, [("content-type", "text/html; charset=utf-8"), ("cache-control", "public, max-age=3600")], body).into_response()
}

// ---- formatting ----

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
fn usd(x: f64) -> String {
    let sign = if x < 0.0 { "-" } else { "" };
    let a = x.abs();
    if a >= 1e9 {
        format!("{sign}${:.2}B", a / 1e9)
    } else if a >= 1e6 {
        format!("{sign}${:.2}M", a / 1e6)
    } else if a >= 1000.0 {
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
fn amount(raw: &str) -> String {
    let Ok(x) = raw.trim().parse::<f64>() else { return raw.to_string() };
    let a = x.abs();
    if a == 0.0 {
        "0".into()
    } else if a >= 1e15 {
        format!("{x:.3e}")
    } else if a >= 1000.0 {
        usd(x).trim_start_matches(['-', '$']).split('.').next().unwrap_or("").to_string()
    } else {
        let d = (6 - (a.log10().floor() as i32) - 1).clamp(0, 10) as usize;
        let t = format!("{x:.d$}");
        if t.contains('.') { t.trim_end_matches('0').trim_end_matches('.').to_string() } else { t }
    }
}
fn short(w: &str) -> String {
    if w.len() > 12 { format!("{}...{}", &w[..6], &w[w.len() - 4..]) } else { w.to_string() }
}
fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

// ---- layout ----

const LOGO_192: &[u8] = include_bytes!("../assets/logo-192.png");
const LOGO_512: &[u8] = include_bytes!("../assets/logo-512.png");
fn png(b: &'static [u8]) -> Response {
    (StatusCode::OK, [("content-type", "image/png"), ("cache-control", "public, max-age=604800")], b).into_response()
}

const CSS: &str = r#"
:root{--bg:#0A0C10;--bg2:#0F131A;--card:#121722;--card2:#161C29;--line:#212837;--line2:#2B3446;--text:#E8ECF2;--soft:#B6BFCC;--mute:#8590A1;--gold:#EF2B33;--gold2:#FF7A6E;--blue:#6EA8FF;--green:#4FD1A5;--red:#FF8A6A;--r:12px}
*{box-sizing:border-box}
html{scroll-behavior:smooth}
body{margin:0;background:var(--bg);color:var(--text);font-family:"Inter","IBM Plex Sans",system-ui,sans-serif;font-size:14px;line-height:1.55;-webkit-font-smoothing:antialiased}
body:before{content:"";position:fixed;inset:0;pointer-events:none;background:radial-gradient(900px 500px at 85% -10%,rgba(110,168,255,.10),transparent 60%),radial-gradient(800px 420px at 0% 0%,rgba(239,43,51,.08),transparent 60%);z-index:0}
a{color:var(--blue);text-decoration:none}a:hover{color:#A9C9FF}
.mono,td.n,th.n,input,select,textarea,code,kbd,pre{font-family:"JetBrains Mono",ui-monospace,monospace}
.shell{position:relative;z-index:1;min-height:100vh;display:flex;flex-direction:column}
header{position:sticky;top:0;z-index:5;backdrop-filter:blur(12px);background:rgba(10,12,16,.72);border-bottom:1px solid var(--line);padding:0 max(16px,calc((100vw - 1200px)/2));display:flex;flex-wrap:wrap;align-items:center;gap:10px 28px;min-height:60px}
.brand{display:flex;align-items:center;gap:10px;font-weight:700;font-size:16px;color:var(--text);letter-spacing:.01em}.brand:hover{color:var(--text)}
.logo{width:32px;height:32px;border-radius:50%;box-shadow:0 4px 18px rgba(239,43,51,.35)}
nav{display:flex;flex-wrap:wrap;gap:4px 4px;align-items:center}
nav a{color:var(--soft);padding:6px 10px;border-radius:8px;font-size:13.5px}nav a:hover{color:var(--text);background:var(--card)}nav a.on{color:var(--text);background:var(--card2)}
main{flex:1;width:100%;max-width:1200px;margin:0 auto;padding:0 16px}
input,select,textarea{height:38px;background:var(--bg2);border:1px solid var(--line2);border-radius:10px;color:var(--text);padding:0 12px;font-size:13px;min-width:0}
textarea{height:auto;padding:10px 12px}
input:focus,select:focus,textarea:focus{outline:2px solid rgba(239,43,51,.45);border-color:var(--gold)}
button,.btn{height:38px;padding:0 16px;background:var(--card2);color:var(--text);border:1px solid var(--line2);border-radius:10px;font-family:inherit;font-size:13.5px;font-weight:500;cursor:pointer;display:inline-flex;align-items:center;justify-content:center;gap:8px;white-space:nowrap;transition:transform .12s,border-color .12s,background .12s}
button:hover,.btn:hover{border-color:var(--gold);color:var(--text);transform:translateY(-1px)}
button.go,.btn.go{background:linear-gradient(135deg,#F2363E,#C8141C);color:#fff;border:0;font-weight:600;box-shadow:0 6px 24px rgba(239,43,51,.25)}
.btn.big,button.big{height:46px;padding:0 22px;font-size:15px;border-radius:12px}
kbd{font-size:11px;color:var(--text);background:var(--card2);border:1px solid var(--line2);border-radius:5px;padding:1px 6px}
h1{margin:0;font-size:24px;font-weight:700;letter-spacing:-.01em}
h2{margin:0;font-size:15px;font-weight:600}
h3{margin:0;font-size:15px;font-weight:600}
.muted{color:var(--mute)}
.bar{padding:28px 0 18px;display:flex;flex-direction:column;gap:10px}
.section{padding:56px 0 8px}
.eyebrow{font-family:"JetBrains Mono",monospace;font-size:12px;letter-spacing:.12em;text-transform:uppercase;color:var(--gold)}
.section>h2,.title{font-size:28px;font-weight:700;letter-spacing:-.015em;margin:8px 0 10px}
.lead{color:var(--soft);font-size:16px;max-width:720px;margin:0 0 24px}
.strip{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:12px;margin:8px 0 16px}
.strip>div{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:16px 18px;min-width:0}
.k{color:var(--mute);font-size:11.5px;text-transform:uppercase;letter-spacing:.08em}
.v{font-family:"JetBrains Mono",monospace;font-size:24px;font-weight:600;margin-top:4px}
.cols,.cols2{display:grid;gap:14px;margin:14px 0}
.cols{grid-template-columns:minmax(0,1.5fr) minmax(0,1fr) minmax(0,.9fr)}
.cols2{grid-template-columns:minmax(0,1.5fr) minmax(0,1fr)}
.cols>*,.cols2>*,section.panel{background:var(--card);border:1px solid var(--line);border-radius:var(--r);min-width:0;overflow:hidden}
section.panel{margin:14px 0}
.ph{display:flex;justify-content:space-between;align-items:center;gap:10px;padding:14px 18px;border-bottom:1px solid var(--line)}
.pad{padding:14px 18px}
.scroll{overflow-x:auto}
table{border-collapse:collapse;width:100%}
th,td{padding:10px 14px;border-bottom:1px solid var(--line);white-space:nowrap;text-align:left}
tr:last-child td{border-bottom:0}
td.wrap{white-space:normal}
th{font-weight:500;color:var(--mute);font-size:11.5px;text-transform:uppercase;letter-spacing:.07em;background:var(--bg2)}
td.n,th.n{text-align:right}
tbody tr:hover td{background:rgba(255,255,255,.02)}
.up{color:var(--gold)}.warn{color:var(--red)}.ok{color:var(--green)}
.note{border:1px solid var(--line2);background:var(--card);border-radius:var(--r);padding:12px 16px;margin:14px 0;color:var(--soft)}
.note.bad{border-color:rgba(255,138,106,.5);color:#FFC2AF}
form.row{display:flex;flex-wrap:wrap;gap:10px;align-items:flex-end}
form.row label{display:flex;flex-direction:column;gap:6px;font-size:11.5px;color:var(--mute);text-transform:uppercase;letter-spacing:.07em}
.fn{border-bottom:1px solid var(--line);padding:12px 18px}
.fn summary{cursor:pointer;font-family:"JetBrains Mono",monospace;font-size:12.5px}
footer{border-top:1px solid var(--line);margin-top:56px;padding:28px max(16px,calc((100vw - 1200px)/2));display:flex;flex-wrap:wrap;gap:8px 28px;color:var(--mute);font-size:13px}
footer a{color:var(--soft)}
.vh{position:absolute;left:-9999px}
.hero{padding:72px 0 40px;text-align:center}
.hero h1{font-size:54px;line-height:1.05;letter-spacing:-.03em;max-width:900px;margin:0 auto}
.hero h1 em{font-style:normal;background:linear-gradient(90deg,#FF8A7A,var(--gold),#FF4D55);-webkit-background-clip:text;background-clip:text;color:transparent}
.hero p{font-size:18px;color:var(--soft);max-width:720px;margin:20px auto 30px}
.pill{display:inline-flex;align-items:center;gap:8px;border:1px solid var(--line2);background:var(--card);border-radius:999px;padding:6px 14px;font-size:12.5px;color:var(--soft);margin-bottom:22px}
.pill b{color:var(--green);font-weight:600}
.dot{width:7px;height:7px;border-radius:50%;background:var(--green);box-shadow:0 0 10px var(--green)}
.ais{display:flex;flex-wrap:wrap;gap:10px;justify-content:center}
.mcpurl{display:inline-flex;align-items:center;gap:10px;margin-top:18px;background:var(--bg2);border:1px dashed var(--line2);border-radius:10px;padding:8px 8px 8px 14px;font-family:"JetBrains Mono",monospace;font-size:13px;color:var(--soft)}
.mcpurl button{height:30px;font-size:12px}
.steps{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:14px}
.step{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:22px}
.step .n{width:30px;height:30px;border-radius:9px;background:rgba(239,43,51,.12);color:var(--gold);display:grid;place-items:center;font-family:"JetBrains Mono",monospace;font-weight:700;margin-bottom:12px}
.step p{color:var(--soft);margin:8px 0 0}
.qs{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:14px}
.q{background:linear-gradient(180deg,var(--card2),var(--card));border:1px solid var(--line);border-radius:var(--r);padding:18px 20px;display:flex;flex-direction:column;gap:10px;min-width:0}
.q .ask{font-size:16px;font-weight:600}
.q .ask:before{content:"You ask";display:block;font-family:"JetBrains Mono",monospace;font-size:11px;letter-spacing:.1em;text-transform:uppercase;color:var(--mute);font-weight:500;margin-bottom:4px}
.q .ans{background:var(--bg2);border:1px solid var(--line);border-radius:10px;padding:12px 14px;color:var(--soft);font-size:13.5px}
.q .ans:before{content:"Your AI answers, from live data";display:block;font-family:"JetBrains Mono",monospace;font-size:11px;letter-spacing:.1em;text-transform:uppercase;color:var(--green);margin-bottom:6px}
.q .src{font-size:12px;color:var(--mute)}
.cards{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:14px;margin:14px 0}
.cards>div{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:20px;min-width:0;display:flex;flex-direction:column;gap:8px;transition:border-color .15s,transform .15s}
.cards>div:hover{border-color:var(--line2);transform:translateY(-2px)}
.cards h3 a{color:var(--text)}
.ico{width:36px;height:36px;border-radius:10px;display:grid;place-items:center;background:rgba(110,168,255,.12);color:var(--blue);font-family:"JetBrains Mono",monospace;font-weight:700;font-size:13px}
.tag{display:inline-block;font-family:"JetBrains Mono",monospace;font-size:11px;color:var(--soft);background:var(--bg2);border:1px solid var(--line);border-radius:6px;padding:2px 7px;margin:0 4px 4px 0}
pre.code{margin:0;background:#07090D;border:1px solid var(--line);border-radius:10px;padding:14px;overflow-x:auto;font-size:12.5px;color:#C9D1DA;white-space:pre}
.plans{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:14px;margin:14px 0}
.plans>div{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:22px 20px;display:flex;flex-direction:column;gap:12px}
.plans .price{font-family:"JetBrains Mono",monospace;font-size:24px;font-weight:600}
.plans ul{margin:0;padding-left:18px;color:var(--soft)}.plans li{margin:5px 0}
.plans .best{border-color:rgba(239,43,51,.55);box-shadow:0 0 0 1px rgba(239,43,51,.25),0 12px 40px rgba(239,43,51,.08)}
.faq details{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:16px 20px;margin:10px 0}
.faq summary{cursor:pointer;font-weight:600;font-size:15px}
.faq p{color:var(--soft);margin:10px 0 0}
.sumcard{display:grid;grid-template-columns:minmax(0,1fr) auto minmax(0,1fr) minmax(0,.8fr);gap:18px;align-items:center;background:linear-gradient(135deg,var(--card2),var(--card));border:1px solid var(--line2);border-radius:16px;padding:22px 24px;margin:6px 0 14px}
.sumcard .arrow{font-size:28px;color:var(--gold)}
.sumcard .mline{display:flex;flex-direction:column;margin-top:6px}
.sumcard .amt{font-family:"JetBrains Mono",monospace;font-size:22px;font-weight:600}
.sumcard .side{border-left:1px solid var(--line);padding-left:18px}
@media (max-width:900px){.sumcard{grid-template-columns:minmax(0,1fr)}.sumcard .arrow{transform:rotate(90deg);justify-self:start}.sumcard .side{border-left:0;padding-left:0}}
.cta{margin:56px 0 0;padding:40px;border-radius:18px;text-align:center;background:linear-gradient(135deg,rgba(239,43,51,.14),rgba(110,168,255,.10));border:1px solid var(--line2)}
.cta h2{font-size:28px;margin-bottom:10px}
@media (max-width:900px){.hero h1{font-size:36px}.hero{padding:44px 0 24px}.steps,.qs,.cards,.plans,.cols,.cols2{grid-template-columns:minmax(0,1fr)}.strip{grid-template-columns:repeat(2,minmax(0,1fr))}.hide{display:none}}
"#;

/// Copy buttons on code blocks.
const SITE_JS: &str = r#"document.querySelectorAll('[data-copy]').forEach(b=>b.addEventListener('click',()=>{const t=document.getElementById(b.dataset.copy);if(t&&navigator.clipboard){navigator.clipboard.writeText(t.textContent);const o=b.textContent;b.textContent='Copied';setTimeout(()=>b.textContent=o,1200)}}));"#;

struct Page<'a> {
    title: &'a str,
    nav: &'a str,
    wallet: Option<&'a str>,
    tools: Vec<&'a str>,
    started: Instant,
    refresh: Option<u32>,
    extra_js: Option<&'a str>,
}

impl<'a> Page<'a> {
    fn new(title: &'a str, nav: &'a str, wallet: Option<&'a str>) -> Self {
        Page { title, nav, wallet, tools: vec![], started: Instant::now(), refresh: None, extra_js: None }
    }
    fn render(&self, body: &str) -> String {
        let link = |href: &str, label: &str, id: &str| format!(r#"<a href="{href}"{}>{label}</a>"#, if self.nav == id { r#" class="on""# } else { "" });
        let nav = [link("/#how", "How it works", "how"), link("/data", "Data", "data"), link("/try", "Try it", "try"), link("/pricing", "Pricing", "pricing"), link("/docs", "Docs", "docs"), link("/account", "Account", "account")].join("");
        let _ = self.wallet;
        let refresh = self.refresh.map(|s| format!(r#"<meta http-equiv="refresh" content="{s}">"#)).unwrap_or_default();
        let tools = if self.tools.is_empty() { "none".to_string() } else { self.tools.join(", ") };
        let extra = self.extra_js.map(|j| format!("<script>{j}</script>")).unwrap_or_default();
        format!(
            r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">{refresh}<title>{} | BTB Finance</title><meta name="description" content="Add BTB to your AI: live DeFi data across 50+ chains and Solana, wallets, pools, yields, borrowing and tokens, checked and ready to act on."><link rel="preconnect" href="https://fonts.gstatic.com" crossorigin><link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Inter:wght@400;500;600;700;800&family=JetBrains+Mono:wght@400;500;700&display=swap"><link rel="icon" type="image/png" href="/favicon.png"><link rel="apple-touch-icon" href="/logo-512.png"><meta property="og:image" content="/logo-512.png"><meta property="og:title" content="BTB Finance: add BTB to your AI"><style>{CSS}</style></head><body><div class="shell"><header><a class="brand" href="/"><img class="logo" src="/logo.png" alt="BTB" width="32" height="32">BTB Finance</a><nav aria-label="Main">{nav}</nav><span style="flex:1"></span><a class="btn go" href="/#add">Add to your AI</a></header><main>{body}</main><footer><span>BTB Finance: DeFi data for people and their AI.</span><a href="/docs">Docs</a><a href="/pricing">Pricing</a><a href="/status">Status</a><a href="/api/v1">API</a><span class="hide">Tools on this page: {}</span><span style="margin-left:auto">served in {} ms · {}</span></footer></div><script>{SITE_JS}</script>{extra}</body></html>"#,
            esc(self.title),
            esc(&tools),
            self.started.elapsed().as_millis(),
            "MCP and REST",
        )
    }
}

fn ok(body: String, cache: &'static str) -> Response {
    (StatusCode::OK, [("content-type", "text/html; charset=utf-8"), ("cache-control", cache)], body).into_response()
}
fn bad(body: String) -> Response {
    (StatusCode::BAD_REQUEST, [("content-type", "text/html; charset=utf-8"), ("cache-control", "no-store")], body).into_response()
}
fn note(text: &str, warn: bool) -> String {
    format!(r#"<div class="note{}">{}</div>"#, if warn { " bad" } else { "" }, esc(text))
}

// ---- pages ----

/// GET /: an MCP client asking for an event stream gets what /api/mcp answers (no stream); a browser, the home page.
async fn root_get(State(app): State<App>, h: HeaderMap) -> Response {
    let accept = h.get("accept").and_then(|v| v.to_str().ok()).unwrap_or("");
    if accept.contains("text/event-stream") && !accept.contains("text/html") {
        return crate::mcp_get().await;
    }
    home(app, h).await
}

// ---- sign ----

fn sign_redirect() -> String {
    let pg = Page::new("Sign", "", None);
    pg.render(r#"<section class="bar"><h1>Opening...</h1><span class="muted">If nothing happens, this link has nothing to sign in it. Ask whoever sent it for a new one.</span></section><script>if(location.hash.length>1)location.replace('/sign/'+location.hash.slice(1))</script>"#)
}

fn hex_u128(v: &Value) -> u128 {
    let s = v.as_str().unwrap_or("0");
    match s.strip_prefix("0x") {
        Some(h) => u128::from_str_radix(if h.is_empty() { "0" } else { h }, 16).unwrap_or(0),
        None => s.parse().unwrap_or(0),
    }
}

/// EVM signing. In a normal wallet: connect, check account and network, refresh a swap's price, send each step in
/// order and report it. Connected as the Safe itself (WalletConnect): each send queues a Safe transaction, reported as
/// such. Inside the Safe app (Safe App iframe): all steps go to the Safe as one batch. Connected as one of the Safe's
/// owners: one signature proposes the whole link to the Safe's queue.
const SIGN_JS: &str = r#"(()=>{const P=JSON.parse(document.getElementById('plan').textContent),$=id=>document.getElementById(id),m=$('msg');
const say=t=>{m.textContent=t};const hx=v=>{v=String(v||'0');return v.startsWith('0x')?v:'0x'+BigInt(v).toString(16)};const sleep=t=>new Promise(r=>setTimeout(r,t));
const post=(u,b)=>fetch(u,{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify(b)});
const report=(step,hash,safe)=>post('/api/v1/sign-status',{id:P.id,step,hash,safe:!!safe}).catch(()=>{});
const fresh=async s=>{if(!s.swap)return s;say('Refreshing the swap price...');const r=await fetch('/api/v1/sign/fresh/'+P.token+'/'+s.n);const j=await r.json();if(!r.ok)throw new Error(j.error&&j.error.message||'could not refresh the swap');return Object.assign({},s,{to:j.to,data:j.data,value:j.value})};
const todo=()=>P.steps.filter(s=>!s.done);
// Inside the Safe app: the Safe Apps protocol over postMessage.
const inFrame=window.parent!==window;let rid=0;const wait={};
window.addEventListener('message',e=>{const d=e.data;if(d&&d.id&&wait[d.id]){wait[d.id](d);delete wait[d.id]}});
const sapp=(method,params)=>new Promise((res,rej)=>{const id='btb'+(++rid);wait[id]=d=>d.success===false?rej(new Error(d.error||'Safe refused')):res(d.data);window.parent.postMessage({id,method,params,env:{sdkVersion:'9.1.0'}},'*');setTimeout(()=>{if(wait[id]){delete wait[id];rej(new Error('no answer from the Safe app'))}},120000)});
async function viaSafeApp(){const info=await sapp('getSafeInfo',{});if(!info||String(info.safeAddress).toLowerCase()!==P.wallet.toLowerCase()){say('This Safe is '+(info&&info.safeAddress)+', but the link is for '+P.wallet+'. Open it in that Safe.');return}
if(Number(info.chainId)!==Number(P.chainId)){say('Switch the Safe app to the right network for this link.');return}
const txs=[];for(const s of todo()){const f=await fresh(s);txs.push({to:f.to,value:BigInt(hx(f.value)).toString(),data:f.data||'0x'})}
say('Confirm in the Safe: '+txs.length+' step'+(txs.length>1?'s':'')+' as one transaction.');const r=await sapp('sendTransactions',{txs,params:{}});
await report(0,r.safeTxHash,true);say('Queued in the Safe. It runs once enough owners sign and someone executes it.');setTimeout(()=>location.reload(),2500)}
async function propose(a,eth){say('Preparing the Safe transaction...');const r=await fetch('/api/v1/safe/prepare/'+P.token);const j=await r.json();if(!r.ok){say(j.error||'could not prepare');return}
say('Sign the Safe transaction in your wallet (a signature, no gas). Nonce '+j.nonce+'.');const sig=await eth.request({method:'eth_signTypedData_v4',params:[a,JSON.stringify(j.typedData)]});
const p=await post('/api/v1/safe/propose',{token:P.token,sender:a,signature:sig,nonce:j.nonce});const q=await p.json();if(!p.ok){say('The Safe did not take it: '+(q.error||''));return}
await report(0,q.safeTxHash,true);say('Proposed: it is in every owner’s Safe queue now. '+(P.safe.threshold>1?'It needs '+(P.safe.threshold-1)+' more owner signature(s), then anyone executes it.':'Execute it in the Safe app.'));setTimeout(()=>location.reload(),3000)}
async function direct(a,eth){const cid='0x'+Number(P.chainId).toString(16);if((await eth.request({method:'eth_chainId'}))!==cid){say('Switching network in your wallet...');await eth.request({method:'wallet_switchEthereumChain',params:[{chainId:cid}]})}
for(const s0 of todo()){const s=await fresh(s0);say('Step '+s.n+' of '+P.steps.length+': confirm it in your wallet.');
const h=await eth.request({method:'eth_sendTransaction',params:[{from:a,to:s.to,data:s.data||'0x',value:hx(s.value)}]});
if(P.safe){await report(s.n,h,true);say('Step '+s.n+' queued in the Safe.');continue}
await report(s.n,h);say('Step '+s.n+' sent. Waiting for it to confirm...');
for(let i=0;i<150;i++){const r=await eth.request({method:'eth_getTransactionReceipt',params:[h]}).catch(()=>null);if(r){if(r.status==='0x0'){say('Step '+s.n+' failed on chain. Nothing after it was sent.');setTimeout(()=>location.reload(),2500);return}break}await sleep(2000)}}
say(P.safe?'Queued in the Safe. It runs once enough owners sign and someone executes it.':'All signed. Checking on chain...');setTimeout(()=>location.reload(),1500)}
async function go(b){b.disabled=true;try{if(inFrame){await viaSafeApp();b.disabled=false;return}
const eth=window.ethereum;if(!eth){say('No wallet in this browser. Open this page in your wallet app, in a browser with a wallet extension'+(P.safe?', or use Open in Safe.':'.'));b.disabled=false;return}
const[a]=await eth.request({method:'eth_requestAccounts'});const me=(a||'').toLowerCase();
if(me===P.wallet.toLowerCase()){await direct(a,eth)}
else if(P.safe&&P.safe.owners.map(o=>o.toLowerCase()).includes(me)){await propose(a,eth)}
else{say('This is for '+P.wallet+'. Switch to that account'+(P.safe?' (or to one of the Safe’s owners)':'')+' and try again.')}}
catch(e){say(e&&e.code===4001?'Cancelled in your wallet. Nothing was sent.':'Stopped: '+((e&&(e.shortMessage||e.message))||e))}b.disabled=false}
const b=$('sign');if(b)b.addEventListener('click',()=>go(b));if(inFrame&&b){b.textContent='Queue in this Safe'}})();"#;

/// Solana signing (Wallet Standard: Phantom, Solflare, Backpack...): each step is built fresh by the API when signed.
const SOL_JS: &str = r#"(()=>{const P=JSON.parse(document.getElementById('plan').textContent),$=id=>document.getElementById(id),say=t=>{$('msg').textContent=t};
const W=[];const add=(...ws)=>{for(const w of ws){if(w.chains&&w.chains.some(c=>c.startsWith('solana:'))&&w.features&&w.features['solana:signAndSendTransaction']&&w.features['standard:connect']&&!W.some(x=>x.name===w.name))W.push(w)}draw();return()=>{}};
const api={register:add};window.addEventListener('wallet-standard:register-wallet',e=>{try{e.detail(api)}catch(_){}});try{window.dispatchEvent(new CustomEvent('wallet-standard:app-ready',{detail:api}))}catch(_){}
const B58='123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz';const b58=u=>{let n=0n;for(const b of u)n=n*256n+BigInt(b);let s='';while(n>0n){s=B58[Number(n%58n)]+s;n/=58n}for(const b of u){if(b!==0)break;s='1'+s}return s};
const fromB64=b=>Uint8Array.from(atob(b),c=>c.charCodeAt(0));let wallet=null,acct=null;
function draw(){const box=$('wallets');if(!box||acct)return;box.innerHTML='';if(!W.length){box.textContent='No Solana wallet found in this browser. Open Phantom, Solflare or Backpack, then reload.';return}
for(const w of W){const b=document.createElement('button');b.className='btn';b.textContent=w.name;b.onclick=()=>connect(w);box.appendChild(b)}}
async function connect(w){try{const r=await w.features['standard:connect'].connect();acct=r.accounts.find(a=>a.address===P.wallet)||r.accounts[0];wallet=w;
if(!acct||acct.address!==P.wallet){say('Connected '+(acct&&acct.address)+', but this is for '+P.wallet+'. Switch account in '+w.name+'.');acct=null;return}
$('wallets').innerHTML='';$('sign').hidden=false;say('Connected '+w.name+'. Press Sign.')}catch(_){say('Not connected.')}}
$('sign').onclick=async()=>{for(const s of P.steps){if(s.done)continue;try{say('Step '+s.n+': building it fresh and checking it...');
const r=await fetch(P.routes[s.tool],{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify(s.args)});const j=await r.json();
if(!r.ok||!j.transaction){say((j.error&&j.error.message)||'BTB could not build this step.');return}
if(j.simulation&&j.simulation.status==='reverted'){say('The dry run failed on Solana. Nothing was sent.');return}
say('Step '+s.n+': confirm in '+wallet.name+'.');const[o]=await wallet.features['solana:signAndSendTransaction'].signAndSendTransaction({account:acct,chain:'solana:mainnet',transaction:fromB64(j.transaction.data)});
const sig=b58(o.signature);await fetch('/api/v1/sign-status',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({id:P.id,step:s.n,hash:sig})}).catch(()=>{});s.done=true;say('Step '+s.n+' sent.')}
catch(e){say(/reject|cancel|denied/i.test(e&&e.message||'')?'Declined in your wallet. Nothing was sent.':'The wallet could not send it: '+(e&&e.message||''));return}}
say('All sent. Checking on chain...');setTimeout(()=>location.reload(),3000)};draw()})();"#;

async fn sign(State(app): State<App>, h: HeaderMap, Path(token): Path<String>) -> Response {
    let mut pg = Page::new("Review and sign", "", None);
    pg.tools.extend(["sign_status", "explain_tx"]);
    let plan = match signlink::open(&token) {
        signlink::Opened::Ok(p) => p,
        signlink::Opened::Invalid => return bad(pg.render(&note("This link was changed or cut short. Ask whoever sent it for a new one.", true))),
        signlink::Opened::Unavailable => return bad(pg.render(&note("Signing is not set up on this server.", true))),
    };
    let chain_id = plan["chainId"].as_i64().unwrap_or(0);
    let solana = plan["vm"] == "solana";
    let w = s(&plan, "wallet").to_string();
    let steps: Vec<Value> = plan["steps"].as_array().cloned().unwrap_or_default();
    // In parallel: what was signed, the Safe (if the wallet is one), the decoded calls, and a dry run now.
    let sim_steps: Vec<(String, String, u128)> = steps.iter().map(|x| (s(x, "to").to_string(), x["data"].as_str().unwrap_or("0x").to_string(), hex_u128(&x["value"]))).collect();
    let (status, safe, explained, dry_now) = futures::join!(
        api(&app, "sign_status", args(&[("signLink", json!(token))])),
        async { if solana { None } else { crate::safe::info(&app.http, chain_id, &w).await } },
        async { if solana { None } else { api(&app, "explain_tx", args(&[("signLink", json!(token))])).await.ok() } },
        async {
            if solana { return vec![]; }
            let plan_steps: Vec<crate::sim::Step> = sim_steps.iter().map(|(t, d, v)| crate::sim::Step { to: t, data: d, value: *v }).collect();
            crate::sim::steps(&app.http, chain_id, &w, &plan_steps).await
        },
    );
    let status = status.ok();
    // What the wallet pays and gets, from the dry run's traced transfers, priced.
    let money = if solana { vec![] } else {
        let plan_steps: Vec<crate::sim::Step> = sim_steps.iter().map(|(t, d, v)| crate::sim::Step { to: t, data: d, value: *v }).collect();
        let ch = crate::sim::changes(&app.http, chain_id, &w, &plan_steps).await;
        let keys: Vec<(i64, String)> = ch.iter().map(|(t, _)| (chain_id, if t.starts_with("0xeeee") { crate::tokens::wrapped_native(chain_id).unwrap_or("").to_string() } else { t.clone() })).collect();
        let px = crate::portfolio::prices(&app.http, &keys).await;
        let mut rows = vec![];
        for ((t, d), k) in ch.iter().zip(keys) {
            let (sym, dec) = if t.starts_with("0xeeee") { (crate::txstatus::native_symbol(chain_id).unwrap_or("ETH").to_string(), 18) } else { crate::swap::token_meta(&app.http, &crate::swap::Catalog::default(), chain_id, t).await.map(|m| (m.0, m.1)).unwrap_or(("?".into(), 18)) };
            let amt = *d as f64 / 10f64.powi(dec as i32);
            rows.push((sym, amt, px.get(&k).map(|p| p * amt)));
        }
        rows
    };
    let queue = match &safe { Some(i) => crate::safe::queued(&app.http, chain_id, &w, i.nonce).await, None => vec![] };
    let chain = if solana { "Solana".to_string() } else { crate::portfolio::chain_label(chain_id) };
    let native = crate::txstatus::native_symbol(chain_id).unwrap_or("ETH");
    let st: Vec<Value> = status.as_ref().and_then(|s| s["steps"].as_array().cloned()).unwrap_or_default();
    let done = status.as_ref().is_some_and(|s| s["done"] == true);
    let failed = st.iter().any(|x| x["status"] == "failed");
    let queued = st.iter().any(|x| matches!(x["status"].as_str(), Some("queued" | "ready_to_execute")));
    let has_swap = steps.iter().any(|x| !x["swap"].is_null());
    // A Safe signs over hours, not minutes: its link stays usable (every step is dry run again right here).
    let expired = chrono::Utc::now().timestamp_millis() > plan["exp"].as_i64().unwrap_or(0) && (safe.is_none() || has_swap);
    let state = if done { ("Signed", "ok") } else if failed { ("Failed", "warn") } else if queued { ("Queued in the Safe", "up") } else if expired { ("Expired", "muted") } else { ("Waiting for signature", "up") };
    let who = match &safe { Some(i) => format!("the Safe <span class=\"mono\" title=\"{}\">{}</span> ({} of {} owners)", esc(&w), esc(&short(&w)), i.threshold, i.owners.len()), None => format!("<span class=\"mono\" title=\"{}\">{}</span>", esc(&w), esc(&short(&w))) };
    let mut body = format!(
        r#"<section class="bar"><div style="display:flex;flex-wrap:wrap;gap:8px 16px;align-items:baseline"><h1>{}</h1><span class="{}" style="font-weight:600">{}</span></div><span class="muted">For {who} on {}. {}</span></section>"#,
        esc(s(&plan, "title")), state.1, state.0, esc(&chain),
        if safe.is_some() { "A Safe signs over time: this page dry runs every step again each time it opens." } else { "Valid 15 minutes from when it was built." },
    );
    // The summary: what you pay, what you get, fees, network cost.
    if !solana {
        let fmt = |a: f64| crate::pools::num_text((a.abs() * 1e6).round() / 1e6);
        let line = |r: &(String, f64, Option<f64>)| format!(r#"<div class="mline"><span class="amt">{} {}</span><span class="muted">{}</span></div>"#, fmt(r.1), esc(&r.0), r.2.map(|u| format!("${}", crate::pools::num_text((u.abs() * 100.0).round() / 100.0))).unwrap_or_default());
        let pay: String = money.iter().filter(|r| r.1 < 0.0).map(line).collect();
        let get: String = money.iter().filter(|r| r.1 > 0.0).map(line).collect();
        let gas_units: u64 = dry_now.iter().filter_map(|d| d["gasUsed"].as_u64()).sum();
        let gas_usd = if gas_units > 0 {
            let gp = crate::rpcpool::post(&app.http, chain_id, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_gasPrice", "params": [] }), std::time::Duration::from_secs(8)).await.ok().and_then(|v| v["result"].as_str().and_then(|h| u128::from_str_radix(h.trim_start_matches("0x"), 16).ok()));
            let key = (chain_id, crate::tokens::wrapped_native(chain_id).unwrap_or("").to_string());
            let px = crate::portfolio::prices(&app.http, std::slice::from_ref(&key)).await.get(&key).copied();
            gp.zip(px).map(|(g, p)| gas_units as f64 * g as f64 / 1e18 * p)
        } else { None };
        let fee = s(&plan, "fee");
        body.push_str(&format!(
            r#"<section class="sumcard"><div><div class="k">You pay</div>{}</div><div class="arrow">&#8594;</div><div><div class="k">You get</div>{}</div><div class="side"><div class="k">Fees</div><div class="muted">{}</div><div class="k" style="margin-top:10px">Network</div><div class="muted">{}</div></div></section>"#,
            if pay.is_empty() { r#"<div class="muted">No tokens leave your wallet (only gas)</div>"#.to_string() } else { pay },
            if get.is_empty() { r#"<div class="muted">Nothing comes back to the wallet in this step (a deposit, an approval or a position)</div>"#.to_string() } else { get },
            if fee.is_empty() { "None from BTB" } else { fee },
            match gas_usd { Some(u) => format!("about ${} in {native} for gas", if u < 0.01 { "0.01".to_string() } else { crate::pools::num_text((u * 100.0).round() / 100.0) }), None => format!("gas, paid in {native}") },
        ));
    }
    if let Some(i) = &safe {
        let page = format!("{}/sign/{}", crate::base_url(&h), token);
        let open = crate::safe::open_in_safe(chain_id, &w, &page);
        let clash = queue.iter().any(|q| q["nonce"].as_u64() == Some(i.nonce));
        body.push_str(&format!(
            r#"<section class="panel"><div class="ph"><h2>This wallet is a Safe</h2>{}</div><div class="pad"><p style="margin:0 0 8px;color:var(--soft)">Signing here queues one Safe transaction{}. It runs once {} of the {} owners sign and someone executes it. Owners can sign with their own wallet below (one signature, no gas), or open this page inside the Safe app.</p><div class="muted" style="font-size:13px">Safe nonce now: <span class="mono">{}</span>{}{}</div></div></section>"#,
            open.map(|u| format!(r#"<a class="btn go" href="{}" target="_blank" rel="noopener">Open in Safe</a>"#, esc(&u))).unwrap_or_default(),
            if steps.len() > 1 { format!(" with all {} steps bundled, run in order and all or nothing", steps.len()) } else { String::new() },
            i.threshold, i.owners.len(), i.nonce,
            if queue.is_empty() { String::new() } else { format!(" · {} transaction(s) already waiting in its queue", queue.len()) },
            if clash { " · another queued transaction already holds this nonce, so this one takes the next free one" } else { "" },
        ));
    }
    body.push_str(r#"<section class="panel"><div class="ph"><h2>Steps</h2><span class="muted" style="font-size:12px">Decoded from the transaction data itself, and dry run again just now.</span></div><div class="scroll"><table><thead><tr><th>#</th><th>Step</th><th>What it calls</th><th class="n">Sends</th><th>Dry run now</th><th>Status</th></tr></thead><tbody>"#);
    let decoded: Vec<Value> = explained.as_ref().and_then(|e| e["steps"].as_array().cloned()).unwrap_or_default();
    let mut js_steps = vec![];
    for (i, x) in steps.iter().enumerate() {
        let n = i + 1;
        let row = st.iter().find(|r| r["step"].as_u64() == Some(n as u64));
        let state = row.and_then(|r| r["status"].as_str()).unwrap_or("not_signed_yet");
        let value = hex_u128(&x["value"]);
        let dec = decoded.get(i);
        let what = match dec {
            Some(d) => format!("{}{}<div class=\"muted mono\" style=\"font-size:12px\">{}</div>", esc(d["knownAs"].as_str().unwrap_or(&short(s(x, "to")))), d["function"].as_str().map(|f| format!(": <span class=\"mono\">{}</span>", esc(f.split('(').next().unwrap_or(f)))).unwrap_or_default(), esc(&brief_args(&d["args"]))),
            None if solana => "built when you sign".into(),
            None => format!("<span class=\"mono muted\">{}</span>", esc(&short(s(x, "to")))),
        };
        let dry = match dry_now.get(i).and_then(|d| d["status"].as_str()) {
            Some("passed") => r#"<span class="ok">passes</span>"#.to_string(),
            Some("reverted") => format!(r#"<span class="warn">fails: {}</span>"#, esc(dry_now[i]["reason"].as_str().unwrap_or("would revert"))),
            Some("not reached") => r#"<span class="muted">after the step before</span>"#.into(),
            _ if solana => r#"<span class="muted">when you sign</span>"#.into(),
            _ => r#"<span class="muted">n/a</span>"#.into(),
        };
        let status = match state {
            "confirmed" => match row.and_then(|r| r["link"].as_str()).filter(|l| l.starts_with("https://")) {
                Some(l) => format!(r#"<a href="{}">confirmed</a>"#, esc(l)),
                None => r#"<span class="ok">confirmed</span>"#.into(),
            },
            "queued" | "ready_to_execute" => {
                let sf = &row.unwrap()["safe"];
                let label = if state == "queued" { format!("queued: {} of {} signed", sf["signatures"], sf["required"]) } else { "ready to execute".into() };
                match sf["link"].as_str() { Some(l) => format!(r#"<a href="{}" target="_blank" rel="noopener">{label}</a>"#, esc(l)), None => format!(r#"<span class="up">{label}</span>"#) }
            }
            "failed" => r#"<span class="warn">failed</span>"#.into(),
            "pending" | "unknown" => r#"<span class="up">sent</span>"#.into(),
            _ => r#"<span class="muted">to sign</span>"#.into(),
        };
        body.push_str(&format!(r#"<tr><td class="n">{n}</td><td class="wrap">{}</td><td class="wrap">{what}</td><td class="n">{}</td><td class="wrap">{dry}</td><td>{status}</td></tr>"#, esc(s(x, "label")), if value > 0 { format!("{} {native}", amount(&format!("{}", value as f64 / 1e18))) } else { "0".into() }));
        let is_done = matches!(state, "confirmed" | "pending" | "unknown" | "queued" | "ready_to_execute");
        js_steps.push(if solana { json!({ "n": n, "tool": x["solana"]["tool"], "args": x["solana"]["args"], "done": is_done }) } else { json!({ "n": n, "to": x["to"], "data": x["data"], "value": x["value"], "swap": !x["swap"].is_null(), "done": is_done }) });
    }
    body.push_str("</tbody></table></div></section>");
    if let Some(alerts) = explained.as_ref().and_then(|e| e["alerts"].as_array()).filter(|a| !a.is_empty()) {
        body.push_str(&note(&format!("Check before signing: {}", alerts.iter().filter_map(|a| a.as_str()).collect::<Vec<_>>().join(" ")), true));
    }
    if done {
        body.push_str(&note("Every step confirmed on chain. This page stays as the receipt.", false));
    } else if expired {
        body.push_str(&note("This expired: links last 15 minutes so prices and amounts stay fresh. Ask your AI to build it again.", false));
    } else if queued {
        body.push_str(&note("Queued in the Safe. Other owners sign it in the Safe app; this page updates on its own.", false));
        pg.refresh = Some(15);
    } else if solana {
        let routes = json!({ "build_pump_claim": "/api/v1/solana/pump/claim", "build_pump_launch": "/api/v1/solana/pump/launch", "build_swap": "/api/v1/solana/swap" });
        let plan_js = json!({ "id": plan["id"], "wallet": w, "steps": js_steps, "routes": routes }).to_string().replace('<', "\\u003c");
        body.push_str(&format!(r#"<div class="pad" style="display:flex;flex-direction:column;gap:12px"><div id="wallets" style="display:flex;flex-wrap:wrap;gap:8px"></div><div><button id="sign" class="go big" hidden>Sign</button></div><span id="msg" class="muted" role="status" aria-live="polite">Connect the Solana wallet {} to sign. Each step is built fresh and checked when you sign.</span></div><script type="application/json" id="plan">{plan_js}</script>"#, esc(&short(&w))));
        pg.extra_js = Some(SOL_JS);
    } else {
        let safe_js = safe.as_ref().map(|i| json!({ "threshold": i.threshold, "owners": i.owners, "nonce": i.nonce })).unwrap_or(Value::Null);
        let plan_js = json!({ "id": plan["id"], "token": token, "wallet": w, "chainId": chain_id, "steps": js_steps, "safe": safe_js }).to_string().replace('<', "\\u003c");
        let hint = if safe.is_some() { format!("Connect the Safe (WalletConnect) or one of its owners. {}", if has_swap { "The swap price is refreshed when you sign." } else { "" }) } else { format!("Your wallet shows each step before anything is sent. Only {} can sign.{}", short(&w), if has_swap { " The swap price is refreshed when you sign." } else { "" }) };
        body.push_str(&format!(r#"<div class="pad" style="display:flex;flex-wrap:wrap;gap:12px;align-items:center"><button id="sign" class="go big">{}</button><span id="msg" class="muted" role="status" aria-live="polite">{}</span></div><script type="application/json" id="plan">{plan_js}</script>"#, if safe.is_some() { "Sign for the Safe" } else { "Sign in wallet" }, esc(&hint)));
        pg.extra_js = Some(SIGN_JS);
    }
    if !done && !failed && st.iter().any(|x| x["status"] == "pending") {
        pg.refresh = Some(6);
    }
    ok(pg.render(&body), "no-store")
}

// ---- docs: built from the API's own catalog (GET /api/v1) and MCP tools/list ----

async fn docs(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let wallet = cookie_wallet(&h);
    let mut pg = Page::new("Docs", "docs", wallet.as_deref());
    pg.tools.extend(["GET /api/v1", "tools/list"]);
    let base = crate::base_url(&h);
    let cat = crate::rest_catalog(&base);
    let list = crate::handle_rpc(&app, json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} })).await;
    let mut tools_list: Vec<Value> = list.and_then(|v| v["result"]["tools"].as_array().cloned()).unwrap_or_default();
    tools_list.sort_by(|a, b| s(a, "name").cmp(s(b, "name")));
    let mcp = s(&cat, "mcp").to_string();
    let rest = s(&cat, "base").to_string();
    let filter = q(&qm, "q").to_lowercase();
    let route_of: HashMap<String, Vec<String>> = cat["routes"].as_array().into_iter().flatten().fold(HashMap::new(), |mut m, r| {
        m.entry(s(r, "tool").to_string()).or_default().push(s(r, "path").to_string());
        m
    });
    let writes = tools_list.iter().filter(|t| t["annotations"]["readOnlyHint"] != true).count();

    let snippet = |title: &str, how: &str, code: &str| format!(r#"<tr id="{}"><td style="font-weight:600;vertical-align:top">{}</td><td class="wrap muted" style="vertical-align:top;max-width:360px">{}</td><td class="wrap"><pre class="mono" style="margin:0;white-space:pre-wrap;word-break:break-all;font-size:12px">{}</pre></td></tr>"#, title.to_lowercase().split_whitespace().next().unwrap_or("").chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>(), esc(title), esc(how), esc(code));
    let mut body = format!(
        r#"<section class="bar"><h1>Docs</h1><span class="muted">Everything the app does is one of these tools. Connect your AI to the same tools over MCP, or call them over REST. This page is generated from the API itself.</span></section><div class="strip"><div><div class="k">MCP</div><div class="mono" style="font-size:14px;word-break:break-all">{}</div></div><div><div class="k">REST base</div><div class="mono" style="font-size:14px;word-break:break-all">{}</div></div><div><div class="k">Tools</div><div class="v">{}</div><div class="muted" style="font-size:12px">{} build transactions, the rest read</div></div><div><div class="k">Limits</div><div class="v">{} / min</div><div class="muted" style="font-size:12px">{} / min with a free key (POST /api/v1/keys)</div></div></div>"#,
        esc(&mcp), esc(&rest), tools_list.len(), writes,
        cat["limits"]["anonymousPerMinute"].as_u64().unwrap_or(0), cat["limits"]["withFreeKeyPerMinute"].as_u64().unwrap_or(0),
    );
    // One click installs: each app's own link format, carrying this server's MCP address.
    {
        use base64::Engine;
        let enc = |x: &str| x.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>();
        let claude = format!("https://claude.ai/customize/connectors?modal=add-custom-connector&connectorName=BTB%20Finance&connectorUrl={}", enc(&mcp));
        let cursor = format!("cursor://anysphere.cursor-deeplink/mcp/install?name=btb-finance&config={}", enc(&base64::engine::general_purpose::STANDARD.encode(json!({ "url": mcp }).to_string())));
        let vscode = format!("vscode:mcp/install?{}", enc(&json!({ "name": "btb-finance", "type": "http", "url": mcp }).to_string()));
        body.push_str(&format!(
            r#"<div class="pad" style="display:flex;flex-wrap:wrap;gap:8px;align-items:center;border-bottom:1px solid #232A33"><span class="k" style="margin-right:6px">One click</span><a class="btn go" href="{}">Add to Claude</a><a class="btn" href="{}">Add to Grok Build (Cursor)</a><a class="btn" href="{}">Add to VS Code</a><span class="muted" style="font-size:12px">Opens the app with BTB filled in; you confirm there.</span></div>"#,
            esc(&claude), esc(&cursor), esc(&vscode)
        ));
    }
    body.push_str(r#"<div class="ph"><h2>Connect your AI</h2><span class="muted" style="font-size:12px">No sign up. Read tools are open; build tools return transactions for the person to sign, BTB never holds keys.</span></div><div class="scroll"><table><tbody>"#);
    body.push_str(&snippet("Claude", "claude.ai, desktop and mobile: Settings, Connectors, Add custom connector, paste the address.", &mcp));
    body.push_str(&snippet("ChatGPT", "Settings, Apps and Connectors: add a custom connector (developer mode) with this address.", &mcp));
    body.push_str(&snippet("Claude Code", "In a terminal:", &format!("claude mcp add --transport http btb {mcp}")));
    body.push_str(&snippet("Gemini CLI", "In ~/.gemini/settings.json:", &format!(r#"{{ "mcpServers": {{ "btb": {{ "httpUrl": "{mcp}" }} }} }}"#)));
    body.push_str(&snippet("Grok Build (formerly Cursor)", "In ~/.cursor/mcp.json (the config file kept its name):", &format!(r#"{{ "mcpServers": {{ "btb": {{ "url": "{mcp}" }} }} }}"#)));
    body.push_str(&snippet("VS Code", "In .vscode/mcp.json:", &format!(r#"{{ "servers": {{ "btb": {{ "type": "http", "url": "{mcp}" }} }} }}"#)));
    body.push_str(&snippet("Any agent", "JSON-RPC over HTTP: tools/list, then tools/call.", &format!(r#"curl -s {mcp} -H 'content-type: application/json' -d '{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"top_pools","arguments":{{"chain":"base","limit":5}}}}}}'"#)));
    body.push_str(&snippet("REST", s(&cat, "howToCall"), &format!("curl -s '{rest}/pools?chain=base&sortBy=apr&limit=5'")));
    body.push_str("</tbody></table></div>");

    body.push_str(&format!(r#"<div class="ph" style="border-top:1px solid #232A33"><h2>REST routes</h2><span class="muted" style="font-size:12px">{} routes. Machine readable: <a href="/api/v1">GET /api/v1</a></span></div><div class="scroll"><table><thead><tr><th>Path</th><th>Methods</th><th>Tool</th></tr></thead><tbody>"#, cat["routes"].as_array().map(|r| r.len()).unwrap_or(0)));
    for r in cat["routes"].as_array().into_iter().flatten() {
        body.push_str(&format!(r##"<tr><td class="mono">/api/v1{}</td><td class="muted">GET, POST</td><td><a href="#tool-{}" class="mono">{}</a></td></tr>"##, esc(s(r, "path").trim_start_matches("/api/v1")), esc(s(r, "tool")), esc(s(r, "tool"))));
    }
    body.push_str("</tbody></table></div>");

    body.push_str(&format!(r#"<div class="ph" style="border-top:1px solid #232A33"><h2>Tools</h2><form class="row" action="/docs" method="get"><label for="f-q" class="vh">Filter tools</label><input id="f-q" name="q" value="{}" placeholder="filter: swap, pool, wallet"><button>Filter</button></form></div>"#, esc(&filter)));
    for t in &tools_list {
        let name = s(t, "name");
        let desc = s(t, "description");
        if !filter.is_empty() && !name.to_lowercase().contains(&filter) && !desc.to_lowercase().contains(&filter) {
            continue;
        }
        let read = t["annotations"]["readOnlyHint"] == true;
        let schema = &t["inputSchema"];
        let required: Vec<&str> = schema["required"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
        let mut params = String::new();
        for (p, d) in schema["properties"].as_object().into_iter().flatten() {
            let ty = d["type"].as_str().map(String::from).or_else(|| d["enum"].as_array().map(|_| "enum".into())).unwrap_or_else(|| "any".into());
            let choices = d["enum"].as_array().map(|e| format!(" ({})", e.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "))).unwrap_or_default();
            params.push_str(&format!(r#"<tr><td class="mono">{}</td><td class="muted">{}{}</td><td>{}</td><td class="wrap muted">{}</td></tr>"#, esc(p), esc(&ty), esc(&choices), if required.contains(&p.as_str()) { "required" } else { "" }, esc(s(d, "description"))));
        }
        let routes = route_of.get(name).map(|r| r.iter().map(|p| format!(r#"<span class="mono">{}</span>"#, esc(p))).collect::<Vec<_>>().join(", ")).unwrap_or_else(|| "MCP tools/call".into());
        body.push_str(&format!(
            r#"<details class="fn" id="tool-{}"><summary><span class="{}">{}</span> {} <span class="muted" style="font-family:inherit">{}</span></summary><p class="muted" style="margin:8px 0;white-space:pre-wrap">{}</p><div class="muted" style="font-size:12px;margin-bottom:6px">REST: {routes}</div>{}</details>"#,
            esc(name), if read { "ok" } else { "up" }, if read { "read" } else { "build" }, esc(name), esc(s(t, "title")), esc(desc),
            if params.is_empty() { String::new() } else { format!(r#"<div class="scroll"><table><thead><tr><th>Argument</th><th>Type</th><th></th><th>What it is</th></tr></thead><tbody>{params}</tbody></table></div>"#) },
        ));
    }
    ok(pg.render(&body), "public, max-age=60")
}

// ---- the data site ----

fn contact() -> String {
    std::env::var("BTB_CONTACT").ok().filter(|c| !c.trim().is_empty()).unwrap_or_else(|| "https://btb.finance".into())
}
fn contact_link(label: &str) -> String {
    let c = contact();
    let href = if c.contains('@') && !c.starts_with("mailto:") { format!("mailto:{c}") } else { c };
    format!(r#"<a class="btn go" href="{}">{}</a>"#, esc(&href), esc(label))
}
fn code(id: &str, text: &str) -> String {
    format!(r#"<div style="position:relative"><pre class="code" id="{id}">{}</pre><button data-copy="{id}" style="position:absolute;top:6px;right:6px;height:24px;font-size:11px">Copy</button></div>"#, esc(text))
}

/// What is covered right now, from the live data: pools and chains in the snapshot, protocols in the registry, RWA
/// tokens, lending and vault markets, tools.
async fn coverage(app: &App) -> (usize, usize, usize, usize, usize, usize) {
    let snap = crate::snapshot_now(app).await;
    let pools = snap.as_ref().map(|s| s.pools.len()).unwrap_or(0);
    let chains = snap.as_ref().map(|s| s.chains.len()).unwrap_or(0);
    let protocols = crate::registry::protocols().len();
    let rwa = api(app, "rwa_tokens", args(&[("limit", json!(1))])).await.ok().and_then(|v| v["matched"].as_u64()).unwrap_or(0) as usize;
    let markets = app.index.markets.read().await.len();
    let tools = tools::definitions().len();
    (pools, chains, protocols, rwa, markets, tools)
}

struct Dataset {
    id: &'static str,
    name: &'static str,
    what: &'static str,
    tools: &'static [&'static str],
    sample_tool: &'static str,
    sample_args: &'static str,
}

const DATASETS: &[Dataset] = &[
    Dataset { id: "wallets", name: "Wallet portfolios", what: "Any wallet's full DeFi position across 50+ chains and Solana: tokens, LP positions with range and fees, lending and debt with health factor, staking, locks, vaults, claimable rewards, net worth. Illiquid airdrops are not counted. Plus recent activity.", tools: &["wallet_overview", "wallet_portfolio", "wallet_positions", "wallet_tokens", "token_balance", "wallet_activity"], sample_tool: "wallet_tokens", sample_args: r#"{"wallet":"0x4225fc4876c4fcda39c12e237df5437b81dd1869","chain":"base","minUsd":10}"# },
    Dataset { id: "pools", name: "Liquidity pools", what: "Every DEX pool worth knowing on 40+ chains: TVL, volume, fees, measured APR, rewards (Merkl), a risk grade with reasons, wash-trading flags, earnings estimates and range simulations.", tools: &["top_pools", "search_pools", "pool_details", "compare_pools", "best_pools_for", "estimate_lp_earnings", "lp_range_sim", "chain_summary"], sample_tool: "top_pools", sample_args: r#"{"chain":"base","sortBy":"fees","maxRisk":"B","limit":5}"# },
    Dataset { id: "yields", name: "Yields and rates", what: "Every way to earn on a token, ranked on the same terms: lending, vaults, staking (ETH and SOL), savings, LPs, tokenized treasuries, Pendle fixed rates and sponsored incentives, with 1, 7 and 30 day history.", tools: &["compare_yield", "lending_rates", "staking_rates", "pendle_markets", "merkl_incentives"], sample_tool: "compare_yield", sample_args: r#"{"token":"USDC","chain":"base","limit":5}"# },
    Dataset { id: "borrowing", name: "Borrowing", what: "Where any token can be borrowed against, across Aave, Compound, Spark, Euler, Fluid, Kamino, Venus and every Morpho market: max LTV, borrow APY, liquidity left. Loan health and liquidation prices.", tools: &["borrow_options", "loan_health"], sample_tool: "borrow_options", sample_args: r#"{"collateral":"cbBTC","chain":"base","limit":5}"# },
    Dataset { id: "tokens", name: "Tokens and real world assets", what: "Token addresses on every chain, prices, swap quotes, safety checks (honeypots, taxes, mint and freeze authority), and 1,500+ tokenized treasuries, funds, stocks, gold and pre-IPO tokens with issuer, chains, yield and who can buy them.", tools: &["find_token", "quote_swap", "quick_token_check", "token_safety", "rwa_tokens"], sample_tool: "rwa_tokens", sample_args: r#"{"type":"treasury","limit":5}"# },
    Dataset { id: "protocols", name: "Protocol registry", what: "160+ protocols researched for machines: official contract addresses per chain with their source, the functions to call, APIs, risks. Any contract's ABI and live reads.", tools: &["list_protocols", "get_protocol", "get_abi", "read_contract"], sample_tool: "get_protocol", sample_args: r#"{"protocol":"aave-v3","chain":"base"}"# },
    Dataset { id: "transactions", name: "Transactions", what: "Unsigned transactions for swaps, bridges, LP deposits, lending, borrowing and claims, each dry run step by step; decoding of any transaction or sign link before signing; status of any transaction.", tools: &["build_swap", "build_bridge", "build_add_liquidity", "build_lend", "build_borrow", "build_tx", "explain_tx", "tx_status"], sample_tool: "tx_status", sample_args: r#"{"chain":"ethereum","hash":"0x5c504ed432cb51138bcf09aa5e8a410dd4a1e204ef84bfed1be16dfba1b22060"}"# },
];

/// One-click install links for the AI apps, carrying this server's MCP address.
fn install_links(mcp: &str) -> (String, String, String) {
    use base64::Engine;
    let enc = |x: &str| x.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>();
    (
        format!("https://claude.ai/customize/connectors?modal=add-custom-connector&connectorName=BTB%20Finance&connectorUrl={}", enc(mcp)),
        format!("cursor://anysphere.cursor-deeplink/mcp/install?name=btb-finance&config={}", enc(&base64::engine::general_purpose::STANDARD.encode(json!({ "url": mcp }).to_string()))),
        format!("vscode:mcp/install?{}", enc(&json!({ "name": "btb-finance", "type": "http", "url": mcp }).to_string())),
    )
}

/// The first row of a tool's answer, or None when the call failed or took too long (the home page never waits long).
async fn quick(app: &App, tool: &str, a: Map<String, Value>) -> Option<Value> {
    tokio::time::timeout(std::time::Duration::from_secs(20), api(app, tool, a)).await.ok()?.ok()
}

/// The home page answers at once from a copy kept for the address it was asked on; the copy is rebuilt in the
/// background once a minute while people visit, so its live answers stay fresh without making anyone wait.
async fn home(app: App, h: HeaderMap) -> Response {
    static PAGES: std::sync::LazyLock<std::sync::Mutex<HashMap<String, (Instant, String)>>> = std::sync::LazyLock::new(Default::default);
    static BUSY: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::LazyLock::new(Default::default);
    let base = crate::base_url(&h);
    let cached = PAGES.lock().unwrap().get(&base).cloned();
    let stale = cached.as_ref().is_none_or(|(at, _)| at.elapsed() > std::time::Duration::from_secs(60));
    if stale && BUSY.lock().unwrap().insert(base.clone()) {
        let (app2, b2) = (app.clone(), base.clone());
        let job = tokio::spawn(async move {
            let html = build_home(&app2, &b2).await;
            PAGES.lock().unwrap().insert(b2.clone(), (Instant::now(), html));
            BUSY.lock().unwrap().remove(&b2);
        });
        if cached.is_none() {
            let _ = job.await;
        }
    }
    let html = PAGES.lock().unwrap().get(&base).map(|(_, h)| h.clone()).unwrap_or_default();
    ok(html, "public, max-age=30")
}

async fn build_home(app: &App, base: &str) -> String {
    let app = app.clone();
    let base = base.to_string();
    let mut pg = Page::new("Add BTB to your AI", "home", None);
    let (claude, grok, vscode) = install_links(&base);
    let (cov, borrow, yieldq, rwa, pools) = futures::join!(
        coverage(&app),
        quick(&app, "borrow_options", args(&[("collateral", json!("ETH")), ("borrow", json!("USDC")), ("minAvailableUsd", json!(100_000)), ("limit", json!(1))])),
        quick(&app, "compare_yield", args(&[("token", json!("USDC")), ("chain", json!("base")), ("kinds", json!(["lend", "vault"])), ("minTvlUsd", json!(10_000_000)), ("limit", json!(1))])),
        quick(&app, "rwa_tokens", args(&[("query", json!("NVDA")), ("limit", json!(6))])),
        quick(&app, "top_pools", args(&[("sortBy", json!("fees")), ("maxRisk", json!("B")), ("minTvlUsd", json!(5_000_000)), ("limit", json!(1))])),
    );
    pg.tools.extend(["borrow_options", "compare_yield", "rwa_tokens", "top_pools"]);
    let (npools, nchains, nprotos, nrwa, nmarkets, ntools) = cov;
    let f = |v: &Value| v.as_f64().unwrap_or(0.0);
    let ans_borrow = borrow.as_ref().and_then(|b| b["markets"].get(0).cloned()).map(|m| format!("Cheapest right now: {} on {}, {}% a year, up to {}% of your ETH's value, {} available to borrow.", s(&m, "protocol"), m["chain"].as_str().unwrap_or(""), pct_plain(f(&m["borrowApyPct"])), f(&m["maxLtvPct"]), usd(f(&m["availableToBorrowUsd"]))));
    let ans_yield = yieldq.as_ref().and_then(|y| y["markets"].get(0).cloned()).map(|m| format!("{} ({}) pays {}% a year in USDC{} with {} deposited. Want me to build the deposit?", s(&m, "name"), s(&m, "protocol"), pct_plain(f(&m["baseApyPct"])), if f(&m["rewardApyPct"]) > 0.0 { format!(", plus {}% in rewards", pct_plain(f(&m["rewardApyPct"]))) } else { String::new() }, usd(f(&m["tvlUsd"]))));
    let ans_rwa = rwa.as_ref().map(|r| {
        let list: Vec<String> = r["tokens"].as_array().into_iter().flatten().take(5).map(|t| format!("{} ({})", s(t, "symbol"), t["issuer"].as_str().unwrap_or("unknown issuer"))).collect();
        format!("{} versions: {}. Most are not offered to US persons; I can check who may buy each.", r["matched"], list.join(", "))
    });
    let ans_pool = pools.as_ref().and_then(|p| p["pools"].get(0).cloned()).map(|p| format!("{} on {} ({}): {} in fees in the last day on {} deposited, risk grade {}.", s(&p, "pair"), s(&p, "chain"), s(&p, "dex"), usd(f(&p["fees24hUsd"])), usd(f(&p["tvlUsd"])), s(&p, "risk")));
    let q = |ask: &str, ans: Option<String>, tool: &str| format!(r#"<div class="q"><div class="ask">{}</div><div class="ans">{}</div><div class="src">Checked with <a class="mono" href="/try?tool={tool}">{tool}</a>, live, just now.</div></div>"#, esc(ask), esc(&ans.unwrap_or_else(|| "The live answer is loading; ask again in a moment.".into())));

    let mut body = format!(
        r#"<section class="hero"><div class="pill"><span class="dot"></span><b>Live</b> {} pools · {} protocols · {} real world assets · Solana and 50+ chains</div>
<h1>Add BTB to your AI. <em>Ask anything about DeFi.</em></h1>
<p>Your AI assistant gets live data from {} protocols and {} chains. It checks every number before it answers, and builds any transaction for you to review and sign. No sign up.</p>
<div class="ais" id="add"><a class="btn go big" href="{}">Add to Claude</a><a class="btn big" href="/docs#chatgpt">Add to ChatGPT</a><a class="btn big" href="{}">Add to Grok Build</a><a class="btn big" href="{}">Add to VS Code</a></div>
<div class="mcpurl"><span id="mcp">{}</span><button data-copy="mcp">Copy</button></div><div class="muted" style="font-size:12.5px;margin-top:10px">Any AI app that takes an MCP server: paste this address. Gemini, Claude Code and agents too.</div></section>"#,
        npools, nprotos, nrwa, nprotos, nchains.max(50), esc(&claude), esc(&grok), esc(&vscode), esc(&base)
    );
    body.push_str(r#"<section class="section" id="how"><div class="eyebrow">How it works</div><h2 class="title">Three steps, then just talk</h2><div class="steps">
<div class="step"><div class="n">1</div><h3>Add BTB to your AI</h3><p>One click above, or paste the address in your AI app's connectors. Free to start.</p></div>
<div class="step"><div class="n">2</div><h3>Ask in plain words</h3><p>"What is my wallet worth?", "Where do I earn most on USDC?", "Is this token safe?" No dashboards to learn.</p></div>
<div class="step"><div class="n">3</div><h3>It checks, then acts</h3><p>Your AI reads live on-chain and market data, shows its sources, and builds swaps, deposits or loans as a link you sign in your own wallet.</p></div></div></section>"#);
    body.push_str(r#"<section class="section"><div class="eyebrow">Real answers, real data</div><h2 class="title">Ask like you would ask a friend who knows DeFi</h2><p class="lead">These answers were just computed from live data, the same way your AI gets them.</p><div class="qs">"#);
    body.push_str(&q("Where can I borrow USDC against my ETH the cheapest?", ans_borrow, "borrow_options"));
    body.push_str(&q("Where do I earn the most on my USDC on Base, safely?", ans_yield, "compare_yield"));
    body.push_str(&q("Which tokenized NVIDIA stocks exist, and who issues them?", ans_rwa, "rwa_tokens"));
    body.push_str(&q("Which big, low-risk pool earns the most fees today?", ans_pool, "top_pools"));
    body.push_str(r#"</div><div class="muted" style="margin-top:12px;font-size:13px">More to try: "Is my Aave loan safe?", "What changed in my wallet this week?", "Explain this transaction before I sign", "Where should I allocate my sAERO?", "Swap 1 SOL to USDC".</div></section>"#);
    body.push_str(&format!(r#"<section class="section"><div class="eyebrow">What your AI can check</div><h2 class="title">Everything it needs, in one place</h2><div class="cards">
<div><div class="ico">W</div><h3><a href="/data#wallets">Any wallet</a></h3><span class="muted">Net worth, tokens, LP positions and their range, loans and health factor, staking, rewards to claim, recent activity. EVM and Solana.</span></div>
<div><div class="ico">P</div><h3><a href="/data#pools">Pools</a></h3><span class="muted">{npools} pools with fees, real APR, rewards, a risk grade, wash-trading flags and range simulations.</span></div>
<div><div class="ico">Y</div><h3><a href="/data#yields">Yields</a></h3><span class="muted">{nmarkets} lending, vault and staking markets, fixed rates on Pendle, sponsored rewards, treasury token yields.</span></div>
<div><div class="ico">B</div><h3><a href="/data#borrowing">Borrowing</a></h3><span class="muted">Where to borrow against any token, max LTV, rates, liquidity, liquidation price.</span></div>
<div><div class="ico">T</div><h3><a href="/data#tokens">Tokens and RWAs</a></h3><span class="muted">Addresses on every chain, prices, safety checks, {nrwa} tokenized stocks, treasuries and gold with who may buy them.</span></div>
<div><div class="ico">A</div><h3><a href="/data#transactions">Any app, any contract</a></h3><span class="muted">{nprotos} protocols researched, any contract's code and functions, transactions built for any app and explained before signing.</span></div></div></section>"#));
    body.push_str(r#"<section class="section"><div class="eyebrow">Safe by design</div><h2 class="title">Your keys never leave your wallet</h2><div class="cards">
<div><h3>BTB never signs</h3><span class="muted">Every action comes back as a link you open, review step by step and sign in your own wallet. BTB holds no keys and no funds.</span></div>
<div><h3>Dry run before you see it</h3><span class="muted">Each step is simulated in order on the live chain. If anything would fail, no link is made and your AI is told why.</span></div>
<div><h3>Numbers that hold up</h3><span class="muted">Illiquid prices left out, fake volume flagged, APRs capped by real fees, phishing approvals refused, every answer dated.</span></div></div></section>"#);
    body.push_str(&format!(r#"<section class="section"><div class="eyebrow">For builders</div><h2 class="title">The same data over REST</h2><div class="cols2"><div><div class="pad"><p style="margin:0 0 12px;color:var(--soft)">{ntools} tools as JSON. Free to start, then pay per call with USDC (x402, no account) or top up a key with your wallet.</p>{}</div></div><div><div class="pad" style="display:flex;flex-direction:column;gap:10px"><a class="btn" href="/data">Browse the datasets</a><a class="btn" href="/try">Try any tool live</a><a class="btn" href="/pricing">See pricing</a><a class="btn go" href="/account">Get an API key</a></div></div></div></section>"#,
        code("c-home", &format!("curl -s '{base}/api/v1/pools?chain=base&sortBy=fees&limit=5'"))));
    body.push_str(r#"<section class="section faq"><div class="eyebrow">Questions</div><h2 class="title">Good to know</h2>
<details><summary>Do I need an account?</summary><p>No. Add BTB to your AI and ask. An account (sign in with your wallet) only adds an API key, higher limits and a balance for paid calls.</p></details>
<details><summary>Which AI apps work?</summary><p>Any app that supports MCP: Claude (web, desktop, mobile), ChatGPT (connectors), Grok Build, VS Code, Claude Code, Gemini CLI and your own agents. The same data is on REST for code.</p></details>
<details><summary>Can my AI move my money?</summary><p>No. It can only prepare transactions. You open the link, see every step and sign in your wallet, or not.</p></details>
<details><summary>Where does the data come from?</summary><p>Straight from the chains, plus DefiLlama, DEX Screener, Merkl, Morpho, Pendle, Jupiter, CoinGecko and each protocol's own contracts. Every protocol address in the registry links to its official source.</p></details>
<details><summary>Is it financial advice?</summary><p>No. BTB gives your AI accurate, current data and explains risks. Decisions stay yours.</p></details></section>"#);
    body.push_str(&format!(r#"<section class="cta"><h2>Ready? Add BTB to your AI.</h2><p class="muted" style="margin:0 0 20px">It takes one click. Then ask your first question.</p><div class="ais"><a class="btn go big" href="{}">Add to Claude</a><a class="btn big" href="/docs#chatgpt">Add to ChatGPT</a><a class="btn big" href="{}">Add to Grok Build</a><a class="btn big" href="/try">Try it here first</a></div></section>"#, esc(&claude), esc(&grok)));
    pg.render(&body)
}

fn pct_plain(x: f64) -> String {
    crate::pools::num_text((x * 100.0).round() / 100.0)
}

async fn data(State(app): State<App>, h: HeaderMap) -> Response {
    let mut pg = Page::new("Data", "data", None);
    pg.tools.push("GET /api/v1");
    let base = crate::base_url(&h);
    let cat = crate::rest_catalog(&base);
    let (pools, chains, protocols, rwa, markets, _) = coverage(&app).await;
    let route_of: HashMap<String, String> = cat["routes"].as_array().into_iter().flatten().map(|r| (s(r, "tool").to_string(), s(r, "path").to_string())).collect();
    let mut body = format!(r#"<section class="bar"><h1>Datasets</h1><span class="muted">What the API covers today: {pools} pools on {chains} chains, {protocols} protocols, {rwa} real world asset tokens, {markets} lending, vault and staking markets. Each dataset is a set of tools, the same over REST and MCP.</span></section>"#);
    for d in DATASETS {
        let rows: String = d.tools.iter().map(|t| {
            let route = route_of.get(*t).map(|p| format!(r#"<span class="mono">{}</span>"#, esc(p))).unwrap_or_else(|| r#"<span class="muted">MCP tools/call</span>"#.into());
            format!(r#"<tr><td><a class="mono" href="/docs#tool-{t}">{t}</a></td><td>{route}</td><td><a href="/try?tool={t}">Try</a></td></tr>"#)
        }).collect();
        let sample = match route_of.get(d.sample_tool) {
            Some(path) => {
                let qs: Vec<String> = serde_json::from_str::<Map<String, Value>>(d.sample_args).unwrap_or_default().iter().filter(|(k, _)| !path.contains(&format!("{{{k}}}"))).map(|(k, v)| format!("{k}={}", v.as_str().map(String::from).unwrap_or_else(|| v.to_string()))).collect();
                format!("curl -s '{base}{path}{}{}'", if qs.is_empty() { "" } else { "?" }, qs.join("&"))
            }
            None => format!(r#"curl -s {base} -H 'content-type: application/json' -d '{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"{}","arguments":{}}}}}'"#, d.sample_tool, d.sample_args),
        };
        body.push_str(&format!(
            r#"<section id="{}" style="border-bottom:1px solid #232A33"><div class="ph"><h2>{}</h2><a href="/try?tool={}&amp;args={}" style="font-size:12px">Run the example</a></div><div class="cols2"><div><div class="pad muted">{}</div><div class="scroll"><table><thead><tr><th>Tool</th><th>REST</th><th></th></tr></thead><tbody>{rows}</tbody></table></div></div><div class="pad">{}</div></div></section>"#,
            d.id, esc(d.name), d.sample_tool, esc(&urlenc(d.sample_args)), esc(d.what), code(&format!("c-{}", d.id), &sample)
        ));
    }
    ok(pg.render(&body), "public, max-age=300")
}

fn urlenc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// The playground: any read tool with JSON arguments, run on the live API. Build tools are left out here.
async fn try_it(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let mut pg = Page::new("Try it", "try", None);
    let base = crate::base_url(&h);
    let mut list: Vec<Value> = tools::definitions().into_iter().filter(|t| { let n = s(t, "name"); !n.starts_with("build_") }).collect();
    list.sort_by(|a, b| s(a, "name").cmp(s(b, "name")));
    let tool = qm.get("tool").cloned().unwrap_or_else(|| "top_pools".into());
    let def = list.iter().find(|t| s(t, "name") == tool).cloned();
    let example = DATASETS.iter().find(|d| d.sample_tool == tool).map(|d| d.sample_args.to_string()).unwrap_or_else(|| "{}".into());
    let raw = qm.get("args").cloned().unwrap_or(example);
    let options: String = list.iter().map(|t| { let n = s(t, "name"); format!(r#"<option value="{n}"{}>{n}</option>"#, if n == tool { " selected" } else { "" }) }).collect();
    let mut body = format!(
        r#"<section class="bar"><h1>Try it</h1><span class="muted">Run any read tool on the live API. Arguments are JSON; the schema is below. Build tools (unsigned transactions) are in the docs.</span><form class="row" action="/try" method="get"><label>Tool<select name="tool" onchange="this.form.args.value='{{}}';this.form.submit()">{options}</select></label><label style="flex:1 1 420px">Arguments (JSON)<textarea name="args" rows="3" style="width:100%">{}</textarea></label><button class="go">Run</button></form></section>"#,
        esc(&raw)
    );
    if let Some(d) = &def {
        body.push_str(&format!(r#"<div class="pad muted">{}</div>"#, esc(s(d, "description"))));
    }
    if qm.contains_key("args") {
        let parsed: Result<Map<String, Value>, String> = serde_json::from_str(&raw).map_err(|e| format!("Arguments are not valid JSON: {e}"));
        let ip = crate::client_ip(&h);
        let out = match (def.is_some(), parsed) {
            (false, _) => Err(format!("No read tool named {tool}.")),
            (_, Err(e)) => Err(e),
            (true, Ok(a)) => match crate::take_anon(&app, &ip) {
                Err(wait) => Err(format!("Too many runs from this address: wait {wait}s, or use an API key.")),
                Ok(_) => {
                    pg.tools.push(Box::leak(tool.clone().into_boxed_str()));
                    api(&app, &tool, a).await
                }
            },
        };
        match out {
            Ok(v) => {
                let pretty = serde_json::to_string_pretty(&v).unwrap_or_default();
                let curl = format!(r#"curl -s {base} -H 'content-type: application/json' -d '{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"{tool}","arguments":{}}}}}'"#, raw.trim());
                body.push_str(&format!(r#"<div class="cols2"><div class="pad"><div class="k" style="margin-bottom:6px">Response</div>{}</div><div class="pad"><div class="k" style="margin-bottom:6px">Same call from your code</div>{}</div></div>"#, code("c-out", &pretty.chars().take(60_000).collect::<String>()), code("c-curl", &curl)));
            }
            Err(e) => body.push_str(&note(&e, true)),
        }
    }
    if let Some(d) = &def {
        body.push_str(&format!(r#"<div class="ph" style="border-top:1px solid #232A33"><h2>Arguments</h2><a href="/docs#tool-{}" style="font-size:12px">Full reference</a></div><div class="pad">{}</div>"#, esc(&tool), code("c-schema", &serde_json::to_string_pretty(&d["inputSchema"]).unwrap_or_default())));
    }
    ok(pg.render(&body), "no-store")
}

async fn pricing(State(_app): State<App>, h: HeaderMap) -> Response {
    let pg = Page::new("Pricing", "pricing", None);
    let base = crate::base_url(&h);
    let mut body = String::from(r#"<section class="hero" style="padding:36px 16px 28px"><h1>Plans</h1><p>Start free with no sign up. Pay when you need more calls, faster wallet refreshes, or wallets kept fresh for your own users.</p></section><div class="plans">"#);
    body.push_str(r#"<div><h3 style="margin:0">Open</h3><div class="price">$0</div><ul><li>Every read tool, REST and MCP</li><li>No key, no sign up</li><li>Rate limited per IP</li><li>Wallets refreshed hourly</li></ul></div>"#);
    body.push_str(r#"<div><h3 style="margin:0">Free key</h3><div class="price">$0</div><ul><li>Higher rate limit</li><li>Usage per key</li><li>Wallets refreshed hourly</li><li>Community support</li></ul></div>"#);
    body.push_str(&format!(r#"<div class="best"><h3 style="margin:0">Pro</h3><div class="price">Per wallet</div><ul><li>Faster wallet refresh (every 15 minutes, or on demand)</li><li>Higher limits</li><li>Batch reads</li><li>Email support</li></ul>{}</div>"#, contact_link("Talk to us")));
    body.push_str(&format!(r#"<div><h3 style="margin:0">Enterprise</h3><div class="price">Contract</div><ul><li>Tracked wallets: send your users' addresses, we keep them fresh</li><li>Webhooks: balance changes, loans at risk, LPs out of range, rewards to claim</li><li>Refresh every 5 minutes, SLA</li><li>White-label widget, MCP for your own assistant</li></ul>{}</div>"#, contact_link("Contact sales")));
    body.push_str("</div>");
    body.push_str(&format!(r#"<section id="start"><div class="ph"><h2>Start in one minute</h2></div><div class="cols2"><div class="pad"><div class="k" style="margin-bottom:6px">1. No key needed</div>{}<div class="k" style="margin:14px 0 6px">2. A key: higher free limits, and a balance for paid calls</div>{}<div class="k" style="margin:14px 0 6px">3. Send it with every call</div>{}</div><div class="pad muted"><h3 style="color:#E7EBF0;margin-top:0">Good to know</h3><ul style="padding-left:18px"><li>Read data is public chain and market data; you send wallet addresses only, never names or emails.</li><li>Every wallet answer says when it was read.</li><li>Transaction tools return unsigned transactions; BTB never holds keys or funds.</li><li>Pay as you go: top up your balance with USDC at /account, or pay each call with x402 (USDC on Base, Polygon, Arbitrum or Solana), no account needed. Prices per tool: <a href="/api/v1/pricing">/api/v1/pricing</a>.</li><li>Tracked wallets, batch reads and webhooks for Pro and Enterprise are being built now: tell us what you need.</li></ul></div></div></section>"#,
        code("c-p1", &format!("curl -s '{base}/api/v1/pools?chain=base&limit=3'")),
        code("c-p2", "Sign in with your wallet at /account and press Make my API key. No email, no password."),
        code("c-p3", &format!("curl -s '{base}/api/v1/pools?chain=base' -H 'x-api-key: YOUR_KEY'")),
    ));
    ok(pg.render(&body), "public, max-age=300")
}

async fn status(State(app): State<App>) -> Response {
    let mut pg = Page::new("Status", "status", None);
    pg.refresh = Some(60);
    let snap = crate::snapshot_now(&app).await;
    let updated = snap.as_ref().and_then(|s| s.updated_at).and_then(|t| chrono::DateTime::from_timestamp_millis(t as i64));
    let age = updated.map(|u| (chrono::Utc::now() - u).num_minutes());
    let rwa = api(&app, "rwa_tokens", args(&[("limit", json!(1))])).await.ok();
    let st = crate::stats::report();
    let (pools, chains, protocols, rwa_n, markets, ntools) = coverage(&app).await;
    let row = |name: &str, state: &str, detail: String, good: bool| format!(r#"<tr><td>{}</td><td class="{}">{}</td><td class="muted">{}</td></tr>"#, esc(name), if good { "ok" } else { "warn" }, esc(state), esc(&detail));
    let mut body = String::from(r#"<section class="bar"><h1>Status</h1><span class="muted">Data freshness and API usage since this server started. Refreshes every minute.</span></section><div class="scroll"><table><thead><tr><th>Data</th><th>State</th><th>Detail</th></tr></thead><tbody>"#);
    body.push_str(&row("Pools", if age.is_some_and(|a| a < 30) { "fresh" } else { "stale" }, format!("{pools} pools on {chains} chains, updated {} min ago", age.map(|a| a.to_string()).unwrap_or_else(|| "?".into())), age.is_some_and(|a| a < 30)));
    body.push_str(&row("Yield markets", if markets > 0 { "live" } else { "loading" }, format!("{markets} lending, vault and staking markets"), markets > 0));
    body.push_str(&row("Real world assets", if rwa_n > 0 { "live" } else { "loading" }, format!("{rwa_n} tokens, built {}", rwa.as_ref().and_then(|r| r["updatedAt"].as_str()).unwrap_or("?")), rwa_n > 0));
    body.push_str(&row("Protocol registry", "live", format!("{protocols} protocols"), true));
    body.push_str(&row("Wallets", "live", "read in full at most hourly per wallet, kept warm for wallets asked about in the last day".into(), true));
    body.push_str(&row("Tools", "live", format!("{ntools} tools over REST and MCP"), true));
    body.push_str("</tbody></table></div>");
    body.push_str(&format!(r#"<div class="strip"><div><div class="k">Calls</div><div class="v">{}</div></div><div><div class="k">Errors</div><div class="v">{}</div></div><div><div class="k">Average time</div><div class="v">{} ms</div></div><div><div class="k">Since</div><div class="mono" style="font-size:13px">{}</div></div></div>"#,
        st["total"]["calls"], st["total"]["errors"], st["total"]["avgMs"], esc(st["since"].as_str().unwrap_or(""))));
    body.push_str(r#"<div class="ph"><h2>Most used tools</h2><a href="/api/v1/stats" style="font-size:12px">JSON</a></div><div class="scroll"><table><thead><tr><th>Tool</th><th class="n">Calls</th><th class="n">Errors</th><th class="n">Average ms</th></tr></thead><tbody>"#);
    for t in st["byTool"].as_array().into_iter().flatten().take(15) {
        body.push_str(&format!(r#"<tr><td class="mono">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td></tr>"#, esc(s(t, "name")), t["calls"], t["errors"], t["avgMs"]));
    }
    body.push_str("</tbody></table></div>");
    ok(pg.render(&body), "no-store")
}

// ---- account: sign in with a wallet, key, balance, top-up, usage ----

const ACCOUNT_JS: &str = r#"(()=>{const $=id=>document.getElementById(id),say=t=>{$('msg').textContent=t};
const api=async(p,o)=>{const r=await fetch(p,Object.assign({credentials:'same-origin',headers:{'content-type':'application/json'}},o||{}));const j=await r.json().catch(()=>({}));if(!r.ok)throw new Error(j.error||('HTTP '+r.status));return j};
const usd=x=>'$'+Number(x||0).toLocaleString('en-US',{minimumFractionDigits:2,maximumFractionDigits:4});
const eth=window.ethereum;
async function signIn(){if(!eth){say('No wallet in this browser. Open this page in your wallet app or install a wallet extension.');return}
try{const[a]=await eth.request({method:'eth_requestAccounts'});const {message}=await api('/api/v1/auth/message?wallet='+a);
say('Sign the message in your wallet. It is not a transaction and costs nothing.');
const sig=await eth.request({method:'personal_sign',params:[message,a]});await api('/api/v1/auth/verify',{method:'POST',body:JSON.stringify({wallet:a,signature:sig})});location.reload()}catch(e){say(e.code===4001?'Cancelled in your wallet.':'Could not sign in: '+e.message)}}
async function load(){let d;try{d=await api('/api/v1/account')}catch(_){ $('out').hidden=false;$('in').hidden=true;return}
$('in').hidden=false;$('out').hidden=true;const a=d.account;$('wallet').textContent=a.wallet;$('bal').textContent=usd(a.balanceUsd);
$('calls').textContent=d.last24h.calls;$('spent').textContent=usd(d.last24h.spentUsd);
$('key').textContent=a.hasKey?(a.keyPrefix+'... (hidden; make a new one if you lost it)'):'No key yet';$('mk').textContent=a.hasKey?'Make a new key':'Make my API key';
$('use').innerHTML=d.usage.length?d.usage.map(u=>'<tr><td class="mono">'+u.tool+'</td><td class="n">'+(u.costUsd?usd(u.costUsd):'free')+'</td><td class="n muted">'+new Date(u.at*1000).toLocaleString()+'</td></tr>').join(''):'<tr><td colspan="3" class="muted">No calls yet.</td></tr>';
$('tops').innerHTML=d.topups.length?d.topups.map(t=>'<tr><td class="n">'+usd(t.usd)+'</td><td>'+t.chainId+'</td><td class="mono">'+t.tx.slice(0,12)+'...</td><td class="n muted">'+new Date(t.at*1000).toLocaleString()+'</td></tr>').join(''):'<tr><td colspan="4" class="muted">No top-ups yet.</td></tr>';
const c=$('chain');c.innerHTML=d.topup.chains.map(x=>'<option value="'+x.chainId+'" data-usdc="'+x.usdc+'">USDC on '+x.chain+'</option>').join('');$('payto').textContent=d.topup.payTo;window.PAYTO=d.topup.payTo;
if(!d.topup.open){$('topform').hidden=true;$('topclosed').hidden=false}}
async function newKey(){if(!confirm('Make a new key? The old one stops working right away.'))return;try{const r=await api('/api/v1/account/key',{method:'POST'});$('newkey').hidden=false;$('fullkey').textContent=r.key;
const o=location.origin,k=r.key,b64=x=>btoa(JSON.stringify(x)),enc=encodeURIComponent;
$('addc').href='https://claude.ai/customize/connectors?modal=add-custom-connector&connectorName=BTB%20Finance&connectorUrl='+enc(o+'/?key='+k);
$('addg').href='cursor://anysphere.cursor-deeplink/mcp/install?name=btb-finance&config='+enc(b64({url:o,headers:{'x-api-key':k}}));
$('addv').href='vscode:mcp/install?'+enc(JSON.stringify({name:'btb-finance',type:'http',url:o,headers:{'x-api-key':k}}));
$('keyurl').textContent=o+'/?key='+k}catch(e){say(e.message)}}
async function topUp(){const amt=parseFloat($('amt').value);if(!(amt>0)){say('Enter an amount in USDC.');return}if(!eth){say('No wallet in this browser.');return}
const o=$('chain').selectedOptions[0],cid=Number(o.value),usdc=o.dataset.usdc;
try{const[a]=await eth.request({method:'eth_requestAccounts'});const hex='0x'+cid.toString(16);if((await eth.request({method:'eth_chainId'}))!==hex){say('Switching network in your wallet...');await eth.request({method:'wallet_switchEthereumChain',params:[{chainId:hex}]})}
const raw=BigInt(Math.round(amt*1e6));const data='0xa9059cbb'+window.PAYTO.slice(2).toLowerCase().padStart(64,'0')+raw.toString(16).padStart(64,'0');
say('Confirm the USDC transfer in your wallet.');const tx=await eth.request({method:'eth_sendTransaction',params:[{from:a,to:usdc,data}]});
say('Sent. Waiting for it to confirm...');for(let i=0;i<90;i++){try{const r=await api('/api/v1/account/topup',{method:'POST',body:JSON.stringify({chainId:cid,tx})});say('Added '+usd(r.creditedUsd)+' to your balance.');load();return}catch(e){if(!/confirmed yet/.test(e.message)){say(e.message+' Transaction: '+tx);return}}await new Promise(r=>setTimeout(r,3000))}
say('Still not confirmed. Paste the transaction hash below later to credit it: '+tx)}catch(e){say(e.code===4001?'Cancelled in your wallet.':e.message)}}
async function claimTx(){const tx=$('txh').value.trim();try{const r=await api('/api/v1/account/topup',{method:'POST',body:JSON.stringify({chainId:Number($('chain').value),tx})});say('Added '+usd(r.creditedUsd)+'.');load()}catch(e){say(e.message)}}
$('signin').onclick=signIn;$('mk').onclick=newKey;$('top').onclick=topUp;$('claim').onclick=claimTx;
$('logout').onclick=async()=>{await api('/api/v1/auth/logout',{method:'POST'});location.reload()};load()})();"#;

async fn account(h: HeaderMap) -> Response {
    let mut pg = Page::new("Account", "account", None);
    pg.extra_js = Some(ACCOUNT_JS);
    let base = crate::base_url(&h);
    let body = format!(r#"<div id="out" hidden><section class="hero" style="padding:40px 16px"><h1>Your BTB Data account</h1><p>Connect your wallet and sign one message to see your API key, balance and usage. Signing is not a transaction and costs nothing. No email, no password.</p><button id="signin" class="go" style="height:40px">Connect wallet and sign in</button></section></div>
<div id="in" hidden><section class="bar"><div style="display:flex;flex-wrap:wrap;gap:8px 16px;align-items:baseline"><h1>Account</h1><span class="mono muted" id="wallet"></span><span style="flex:1"></span><button id="logout">Sign out</button></div></section>
<div class="strip"><div><div class="k">Balance</div><div class="v" id="bal">$0</div><div class="muted" style="font-size:12px">paid calls draw from it</div></div><div><div class="k">Calls, last 24h</div><div class="v" id="calls">0</div></div><div><div class="k">Spent, last 24h</div><div class="v" id="spent">$0</div></div><div><div class="k">Without balance</div><div class="v">120 / min</div><div class="muted" style="font-size:12px">free with your key</div></div></div>
<div class="cols2"><section><div class="ph"><h2>API key</h2><button id="mk" class="go">Make my API key</button></div><div class="pad"><div class="mono" id="key"></div><div id="newkey" hidden style="margin-top:10px"><div class="note bad" style="margin:0 0 8px">Copy this key now: it is shown only once.</div><pre class="code" id="fullkey"></pre><button data-copy="fullkey" style="margin-top:6px">Copy</button><div class="k" style="margin:16px 0 8px">Add BTB to your AI with this key</div><div style="display:flex;flex-wrap:wrap;gap:8px"><a class="btn go" id="addc">Add to Claude</a><a class="btn" id="addg">Add to Grok Build</a><a class="btn" id="addv">Add to VS Code</a></div><div class="muted" style="font-size:12.5px;margin-top:10px">Any other AI app: use this address (it carries your key, keep it private)</div><pre class="code" id="keyurl"></pre><div class="muted" style="font-size:12.5px;margin-top:8px">Apps with an HTTP headers field: Key <span class="mono">x-api-key</span>, Value: your key.</div></div><div class="k" style="margin:14px 0 6px">Use it</div>{}</div></section>
<section><div class="ph"><h2>Top up</h2></div><div class="pad"><div id="topform"><form class="row" onsubmit="return false"><label>Amount (USDC)<input id="amt" value="10" style="width:110px"></label><label>Pay with<select id="chain"></select></label><button id="top" class="go">Top up</button></form><div class="muted" style="font-size:12px;margin-top:8px">Sends USDC from this wallet to BTB (<span class="mono" id="payto"></span>). Your balance goes up once it confirms. 1 USDC = $1 of calls.</div><div class="k" style="margin:14px 0 6px">Already sent? Paste the transaction</div><form class="row" onsubmit="return false"><input id="txh" placeholder="0x... transaction hash" style="flex:1 1 300px"><button id="claim">Credit it</button></form></div><div id="topclosed" hidden class="muted">Top-ups open once the account database is live. Meanwhile, pay per call with x402 (USDC on Base, Polygon, Arbitrum or Solana), or use the free limits.</div></div></section></div>
<div class="cols2"><section><div class="ph"><h2>Recent calls</h2><a href="/pricing" style="font-size:12px">Prices</a></div><div class="scroll"><table><thead><tr><th>Tool</th><th class="n">Cost</th><th class="n">When</th></tr></thead><tbody id="use"></tbody></table></div></section>
<section><div class="ph"><h2>Top-ups</h2></div><div class="scroll"><table><thead><tr><th class="n">Amount</th><th>Chain</th><th>Transaction</th><th class="n">When</th></tr></thead><tbody id="tops"></tbody></table></div></section></div></div>
<div class="note" id="msg" style="min-height:20px">Loading...</div>"#,
        code("c-key", &format!("curl -s '{base}/api/v1/pools?chain=base' -H 'x-api-key: YOUR_KEY'")));
    ok(pg.render(&body), "no-store")
}

/// A call's arguments in one short line: up to four named values, long hex and addresses shortened.
fn brief_args(v: &Value) -> String {
    let one = |x: &Value| -> String {
        match x {
            Value::String(t) if t.starts_with("0x") && t.len() == 42 => short(t),
            Value::String(t) if t.starts_with("0x") && t.len() > 20 => format!("{}…", &t[..10]),
            Value::String(t) if t.len() > 24 => format!("{}…", &t[..20]),
            Value::String(t) => t.clone(),
            Value::Array(a) => format!("[{} items]", a.len()),
            Value::Object(_) => "{…}".into(),
            other => other.to_string(),
        }
    };
    match v {
        Value::Object(m) => m.iter().take(4).map(|(k, x)| format!("{k}: {}", one(x))).collect::<Vec<_>>().join(", ") + if m.len() > 4 { ", …" } else { "" },
        Value::Array(a) => a.iter().take(4).map(one).collect::<Vec<_>>().join(", "),
        other => one(other),
    }
}
