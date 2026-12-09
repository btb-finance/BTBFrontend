//! BTB Data: the website for BTB's DeFi data API, served by this server as plain HTML. It sells the data: what is
//! covered (Home, Data), a live playground (Try it), plans (Pricing), health (Status) and the reference (Docs).
//! Pages are built only from the API's own tools. /sign stays: the API's build tools hand out links to it.

use crate::{signlink, tools, App};
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::time::Instant;

type Q = Query<HashMap<String, String>>;

mod portfolio_page;
pub(crate) mod ask;
mod docs_page;
mod picker;
mod pool_lp;
mod swap_page;
mod mine_page;
mod lp_manage;
mod earn_page;
mod allocate_page;
mod scan_page;
mod overview_page;
mod smartlps_page;
mod legal;

pub fn routes(r: Router<App>) -> Router<App> {
    // The root is also the MCP address (mcp.btb.finance): MCP clients POST to it, browsers GET the home page.
    r.route("/", get(root_get).post(crate::mcp))
        .route("/manifest.webmanifest", get(manifest))
        .route("/sw.js", get(service_worker))
        .route("/offline", get(offline))
        .route("/logo.png", get(|| async { png(LOGO_192) }))
        .route("/favicon.png", get(|| async { png(LOGO_192) }))
        .route("/favicon.ico", get(|| async { png(LOGO_192) }))
        .route("/logo-512.png", get(|| async { png(LOGO_512) }))
        .route("/data", get(data))
        .route("/try", get(try_it))
        .route("/pricing", get(pricing))
        .route("/status", get(status))
        .route("/account", get(account))
        .route("/docs", get(docs_page::docs))
        .route("/sign", get(|| async { page_only(sign_redirect()) }))
        .route("/sign/{token}", get(sign))
        // Links from the first version: sign links keep working, the old app pages go to the data pages.
        .route("/s", get(|| async { page_only(sign_redirect()) }))
        .route("/s/{token}", get(|Path(t): Path<String>| async move { redirect(&format!("/sign/{t}")) }))
        .route("/portfolio", get(portfolio_page::entry))
        .route("/notifications", get(portfolio_page::notifications))
        .route("/portfolio/demo", get(portfolio_page::demo))
        .route("/portfolio/{w}", get(portfolio_page::wallet_page))
        .route("/portfolio/{w}/data", get(portfolio_page::wallet_data))
        .route("/portfolio/{w}/do", get(portfolio_page::do_action))
        .route("/search/live", get(search_live))
        .route("/pools", get(pools_page))
        .route("/pools/lp/plan", get(pool_lp::lp_plan))
        .route("/pools/lp/build", get(pool_lp::lp_build))
        .route("/pools/lp/bridge", get(pool_lp::lp_bridge))
        .route("/pools/{chain}/{id}/add", get(pool_lp::add_page))
        .route("/pools/{chain}/{id}", get(pool_page))
        .route("/terms", get(legal::terms))
        .route("/risk", get(legal::risk))
        .route("/privacy", get(legal::privacy))
        .route("/llms.txt", get(legal::llms))
        .route("/robots.txt", get(legal::robots))
        .route("/sitemap.xml", get(legal::sitemap))
        .route("/ask", get(ask::page))
        .route("/ask/models", get(ask::models))
        .route("/ask/send", post(ask::send))
        .route("/ask/chats", get(ask::chats))
        .route("/ask/chat", get(ask::chat))
        .route("/ask/chat/delete", post(ask::chat_delete))
        .route("/ask/sign", get(ask::sign_steps))
        .route("/ask/share", get(ask::share_state).post(ask::share))
        .route("/ask/s/{id}", get(ask::shared_page))
        .route("/ask/s/{id}/data", get(ask::shared_data))
        .route("/overview", get(overview_page::overview))
        .route("/overview/data", get(overview_page::data))
        .route("/smart-lps", get(smartlps_page::smart_lps))
        .route("/smart-lps/data", get(smartlps_page::data))
        .route("/scan", get(scan_page::scan))
        .route("/scan/data", get(scan_page::data))
        .route("/allocate", get(allocate_page::allocate))
        .route("/allocate/data", get(allocate_page::data))
        .route("/earn", get(earn_page::earn))
        .route("/earn/data", get(earn_page::data))
        .route("/earn/build", get(earn_page::build))
        .route("/simulate", get(|| async { redirect("/pools") }))
        .route("/stake", get(|| async { redirect("/earn") }))
        .route("/lp/data", get(lp_manage::data))
        .route("/lp/build", get(lp_manage::build))
        .route("/lp/{chain}/{id}", get(lp_manage::page))
        .route("/mine", get(mine_page::mine))
        .route("/mine/data", get(mine_page::mine_data))
        .route("/swap", get(swap_page::swap_page))
        .route("/swap/bridge", get(swap_page::bridge_page))
        .route("/swap/go", get(swap_page::swap_go))
        .route("/swap/quote", get(swap_page::swap_quote))
        .route("/swap/build", get(swap_page::swap_build))
        .route("/swap/done", get(swap_page::swap_done))
        .route("/swap/tokens", get(swap_page::swap_tokens))
        .route("/swap/find", get(swap_page::swap_find))
        .route("/swap/catalog", get(swap_page::swap_catalog))
        .route("/swap/bridge/quote", get(swap_page::bridge_quote))
        .route("/dexes", get(dexes_page))
        .route("/dexes/apr", get(|| async { redirect("/dexes") }))
        .route("/dexes/bridge", get(|| async { redirect("/swap/bridge") }))
        .route("/rwa", get(rwa_page))
        .route("/protocols", get(|| async { redirect("/data#protocols") }))
        .route("/call", get(|| async { redirect("/try") }))
        // Old app paths: the pages that moved or were folded into others, so no old link or search result dead ends.
        .route("/agents", get(|| async { redirect("/docs") }))
        .route("/agents/docs", get(|| async { redirect("/docs") }))
        .route("/agents/protocols", get(|| async { redirect("/data#protocols") }))
        .route("/agents/protocols/{slug}", get(|| async { redirect("/data#protocols") }))
        .route("/agents/playground", get(|| async { redirect("/try") }))
        .route("/vs", get(|| async { redirect("/") }))
        .route("/vs/{slug}", get(|| async { redirect("/") }))
        .route("/bridge", get(|| async { redirect("/swap/bridge") }))
        .route("/home", get(|| async { redirect("/overview") }))
        .route("/discover/{chain}", get(|Path(c): Path<String>| async move { redirect(&format!("/pools?chain={}", urlenc(&c))) }))
        .route("/discover/{chain}/{pair}", get(|Path((c, _)): Path<(String, String)>| async move { redirect(&format!("/pools?chain={}", urlenc(&c))) }))
        .route("/icon.png", get(|| async { png(LOGO_192) }))
        .route("/apple-icon.png", get(|| async { png(LOGO_192) }))
        .route("/opengraph-image", get(|| async { png(LOGO_512) }))
}

// ---- calling the API ----

/// One API tool call, the way /api/mcp answers it.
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
    Err(format!("unknown tool {tool}"))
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
/// The Solana wallet this browser connected (cookie `btb_sol`), or a Solana address saved in the single wallet cookie from
/// before two wallets could be connected.
fn cookie_sol(h: &HeaderMap) -> Option<String> {
    let c = h.get("cookie")?.to_str().ok()?;
    let get = |name: &str| c.split(';').filter_map(|p| p.trim().strip_prefix(name)).next().map(str::to_string);
    get("btb_sol=").filter(|w| crate::solana::is_address(w)).or_else(|| get("btb_wallet=").filter(|w| crate::solana::is_address(w)))
}
fn is_evm(w: &str) -> bool {
    w.len() == 42 && w.starts_with("0x") && w[2..].chars().all(|c| c.is_ascii_hexdigit())
}
fn is_wallet(w: &str) -> bool {
    is_evm(w) || crate::solana::is_address(w)
}

/// Aerodrome is called Aero now: what people see says Aero. Names used to match or filter (the stored `dex`) stay as they are.
pub(crate) fn shown_dex(name: &str) -> String {
    match name.strip_prefix("Aerodrome") {
        Some(rest) => format!("Aero{rest}"),
        None => name.to_string(),
    }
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
/// The web app manifest: lets phones install the site to the home screen and open it full-screen.
async fn manifest() -> Response {
    let m = json!({
        "name": "BTB Finance", "short_name": "BTB", "description": "DeFi data, pools and your portfolio, in one place.",
        "start_url": "/", "scope": "/", "display": "standalone", "orientation": "any",
        "background_color": "#0B0B0D", "theme_color": "#0B0B0D",
        "icons": [
            { "src": "/logo.png", "sizes": "192x192", "type": "image/png", "purpose": "any" },
            { "src": "/logo-512.png", "sizes": "512x512", "type": "image/png", "purpose": "any" },
            { "src": "/logo-512.png", "sizes": "512x512", "type": "image/png", "purpose": "maskable" }
        ],
        "shortcuts": [{ "name": "Portfolio", "url": "/portfolio" }, { "name": "Pools", "url": "/pools" }]
    });
    (StatusCode::OK, [("content-type", "application/manifest+json"), ("cache-control", "public, max-age=3600")], m.to_string()).into_response()
}

/// A small service worker: pages always come from the network, and when there is none the person sees the offline page.
/// It never stores prices, wallets or sign pages.
/// A short id of the styles and scripts this build serves. A page open from an older build compares it on each soft
/// navigation and does a full load when it differs, so old styles never mix with new pages.
fn build_id() -> &'static str {
    use std::hash::{Hash, Hasher};
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        CSS.hash(&mut h);
        SITE_JS.hash(&mut h);
        format!("{:x}", h.finish())
    })
}

async fn service_worker() -> Response {
    const JS: &str = r#"const V='btb-v2',I='btb-img';
self.addEventListener('install',e=>{e.waitUntil(caches.open(V).then(c=>c.add('/offline')));self.skipWaiting()});
self.addEventListener('activate',e=>{e.waitUntil(caches.keys().then(k=>Promise.all(k.filter(x=>x!==V&&x!==I).map(x=>caches.delete(x)))).then(()=>self.clients.claim()))});
async function trim(){const c=await caches.open(I),k=await c.keys();if(k.length>1500)for(const r of k.slice(0,k.length-1200))await c.delete(r)}
self.addEventListener('fetch',e=>{const r=e.request;if(r.method!=='GET')return;const u=new URL(r.url);
if(r.destination==='image'&&u.origin!==location.origin||/^\/(logo|favicon)/.test(u.pathname)||/^\/logo\//.test(u.pathname)){e.respondWith(caches.open(I).then(async c=>{const m=await c.match(r);const f=fetch(r).then(x=>{if(x&&(x.ok||x.type==='opaque')){c.put(r,x.clone());if(Math.random()<.02)trim()}return x}).catch(()=>m);return m||f}));return}
if(u.origin!==location.origin)return;
if(r.mode==='navigate'){e.respondWith(fetch(r).catch(()=>caches.match('/offline')))}});"#;
    (StatusCode::OK, [("content-type", "application/javascript"), ("cache-control", "no-cache"), ("service-worker-allowed", "/")], JS).into_response()
}

async fn offline() -> Response {
    let pg = Page::new("Offline", "", None);
    ok(pg.render(r#"<section class="hero" style="padding:60px 16px"><h1>You are offline</h1><p>BTB needs a connection for live prices and your wallet. Reconnect and try again.</p><a class="btn go" href="/">Try again</a></section>"#), "public, max-age=3600")
}

fn png(b: &'static [u8]) -> Response {
    (StatusCode::OK, [("content-type", "image/png"), ("cache-control", "public, max-age=604800")], b).into_response()
}

const CSS: &str = r#"
:root{--bg:#0B0C0F;--bg2:#101216;--card:#131519;--card2:#1A1D22;--line:#22262C;--line2:#2D3239;--text:#ECEFF4;--soft:#B3BAC6;--mute:#8791A0;--gold:#7C9BFF;--gold2:#8FA9FF;--blue:#7C9BFF;--green:#5BC79E;--red:#E5826A;--r:12px}
*{box-sizing:border-box}
html{scroll-behavior:smooth;background:#0B0B0D;color-scheme:dark}
html,body{max-width:100%;overflow-x:clip}
img,svg,video,select,input,textarea,pre,table{max-width:100%}
main,section,.bar,.cols>*,.cols2>*,.cards>div,.step,.topic,.stats>div,.strip>div{min-width:0}
td.wrap,.fake,.mcpurl span,.msg,.qchip{overflow-wrap:anywhere}
body{margin:0;background:var(--bg);color:var(--text);font-family:"Inter","IBM Plex Sans",system-ui,sans-serif;font-size:14px;line-height:1.55;-webkit-font-smoothing:antialiased}
body{background:radial-gradient(900px 500px at 85% -10%,rgba(110,168,255,.08),transparent 60%) no-repeat,radial-gradient(800px 420px at 0% 0%,rgba(124,155,255,.06),transparent 60%) no-repeat,var(--bg)}
a{color:var(--blue);text-decoration:none}a:hover{color:#A9C9FF}
.mono,td.n,th.n,input,select,textarea,code,kbd,pre{font-family:"JetBrains Mono",ui-monospace,monospace}
.shell{position:relative;z-index:1;min-height:100vh;display:flex;flex-direction:column}
header{position:sticky;top:0;z-index:5;background:rgba(10,12,16,.96);border-bottom:1px solid var(--line);padding:0 max(clamp(16px,3vw,56px),calc((100vw - 2200px)/2));display:flex;flex-wrap:wrap;align-items:center;gap:12px 12px;min-height:60px}
.brand{display:flex;align-items:center;gap:12px;font-weight:700;font-size:16px;color:var(--text);letter-spacing:.01em}.brand:hover{color:var(--text)}
.logo{width:32px;height:32px;border-radius:50%;box-shadow:0 4px 18px rgba(124,155,255,.35)}
nav{display:flex;flex-wrap:wrap;gap:4px 4px;align-items:center}
nav a{color:var(--soft);padding:8px 12px;border-radius:8px;font-size:13.5px}nav a:hover{color:var(--text);background:var(--card)}nav a.on{color:var(--text);background:var(--card2)}
main{flex:1;width:100%;max-width:2200px;margin:0 auto;padding:0 clamp(16px,3vw,56px)}
input,select,textarea{height:38px;background:var(--bg2);border:1px solid var(--line2);border-radius:10px;color:var(--text);padding:0 12px;font-size:13px;min-width:0}
textarea{height:auto;padding:12px 12px}
input:focus,select:focus,textarea:focus{outline:2px solid rgba(124,155,255,.45);border-color:var(--gold)}
button,.btn{height:38px;padding:0 16px;background:var(--card2);color:var(--text);border:1px solid var(--line2);border-radius:10px;font-family:inherit;font-size:13.5px;font-weight:500;cursor:pointer;display:inline-flex;align-items:center;justify-content:center;gap:8px;white-space:nowrap;transition:transform .12s,border-color .12s,background .12s}
button:hover,.btn:hover{border-color:var(--gold);color:var(--text);transform:translateY(-1px)}
button.go,.btn.go{background:var(--text);color:var(--bg);border:0;font-weight:600;box-shadow:none}
.btn.big,button.big{height:46px;padding:0 24px;font-size:15px;border-radius:12px}
kbd{font-size:11px;color:var(--text);background:var(--card2);border:1px solid var(--line2);border-radius:5px;padding:1px 8px}
h1{margin:0;font-size:24px;font-weight:700;letter-spacing:-.01em}
h2{margin:0;font-size:15px;font-weight:600}
h3{margin:0;font-size:15px;font-weight:600}
.muted{color:var(--mute)}
.bar{padding:24px 0 16px;display:flex;flex-direction:column;gap:12px}
.section{padding:56px 0 8px}
.eyebrow{font-family:"JetBrains Mono",monospace;font-size:12px;letter-spacing:.12em;text-transform:uppercase;color:var(--gold)}
.section>h2,.title{font-size:28px;font-weight:700;letter-spacing:-.015em;margin:8px 0 12px}
.lead{color:var(--soft);font-size:16px;max-width:720px;margin:0 0 24px}
.strip{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:12px;margin:8px 0 16px}
.strip>div{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:16px 16px;min-width:0}
.k{color:var(--mute);font-size:11.5px;text-transform:uppercase;letter-spacing:.08em}
.v{font-family:"JetBrains Mono",monospace;font-size:24px;font-weight:600;margin-top:4px}
.cols,.cols2{display:grid;gap:16px;margin:16px 0}
.cols{grid-template-columns:minmax(0,1.5fr) minmax(0,1fr) minmax(0,.9fr)}
.cols2{grid-template-columns:minmax(0,1.5fr) minmax(0,1fr)}
.cols>*,.cols2>*,section.panel{background:var(--card);border:1px solid var(--line);border-radius:var(--r);min-width:0;overflow:hidden}
section.panel{margin:16px 0}
.ph{display:flex;justify-content:space-between;align-items:center;gap:12px;padding:16px 16px;border-bottom:1px solid var(--line)}
.pad{padding:16px 16px}
.scroll{overflow-x:auto}
table{border-collapse:collapse;width:100%}
th,td{padding:12px 16px;border-bottom:1px solid var(--line);white-space:nowrap;text-align:left}
tr:last-child td{border-bottom:0}
td.wrap{white-space:normal}
th{font-weight:500;color:var(--mute);font-size:11.5px;text-transform:uppercase;letter-spacing:.07em;background:var(--bg2)}
td.n,th.n{text-align:right}
tbody tr:hover td{background:rgba(255,255,255,.02)}
.up{color:var(--gold)}.warn{color:var(--red)}.ok{color:var(--green)}
.note{border:1px solid var(--line2);background:var(--card);border-radius:var(--r);padding:12px 16px;margin:16px 0;color:var(--soft)}
.note.bad{border-color:rgba(255,138,106,.5);color:#FFC2AF}
form.row{display:flex;flex-wrap:wrap;gap:12px;align-items:flex-end}
form.row label{display:flex;flex-direction:column;gap:8px;font-size:11.5px;color:var(--mute);text-transform:uppercase;letter-spacing:.07em}
.fn{border-bottom:1px solid var(--line);padding:12px 16px}
.fn summary{cursor:pointer;font-family:"JetBrains Mono",monospace;font-size:12.5px}
footer{border-top:1px solid var(--line);margin-top:56px;padding:24px max(clamp(16px,3vw,56px),calc((100vw - 2200px)/2));display:flex;flex-wrap:wrap;gap:8px 24px;color:var(--mute);font-size:13px}
footer a{color:var(--soft)}
.vh{position:absolute;left:-9999px}
.hero{padding:72px 0 40px;text-align:center}
.hero h1{font-size:54px;line-height:1.05;letter-spacing:-.03em;max-width:900px;margin:0 auto}
.hero h1 em{font-style:normal;background:linear-gradient(90deg,#FF8A7A,var(--gold),#FF4D55);-webkit-background-clip:text;background-clip:text;color:transparent}
.hero p{font-size:18px;color:var(--soft);max-width:720px;margin:20px auto 32px}
.pill{display:inline-flex;align-items:center;gap:8px;border:1px solid var(--line2);background:var(--card);border-radius:999px;padding:8px 16px;font-size:12.5px;color:var(--soft);margin-bottom:24px}
.pill b{color:var(--green);font-weight:600}
.dot{width:7px;height:7px;border-radius:50%;background:var(--green);box-shadow:0 0 10px var(--green)}
.ais{display:flex;flex-wrap:wrap;gap:12px;justify-content:center}
.mcpurl{max-width:100%;display:inline-flex;align-items:center;gap:12px;margin-top:16px;background:var(--bg2);border:1px dashed var(--line2);border-radius:10px;padding:8px 8px 8px 16px;font-family:"JetBrains Mono",monospace;font-size:13px;color:var(--soft)}
.mcpurl button{height:30px;font-size:12px}
.steps{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:16px}
.step{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:24px}
.step .n{width:30px;height:30px;border-radius:9px;background:rgba(124,155,255,.12);color:var(--gold);display:grid;place-items:center;font-family:"JetBrains Mono",monospace;font-weight:700;margin-bottom:12px}
.step p{color:var(--soft);margin:8px 0 0}
.qs{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:16px}
.q{background:linear-gradient(180deg,var(--card2),var(--card));border:1px solid var(--line);border-radius:var(--r);padding:16px 20px;display:flex;flex-direction:column;gap:12px;min-width:0}
.q .ask{font-size:16px;font-weight:600}
.q .ask:before{content:"You ask";display:block;font-family:"JetBrains Mono",monospace;font-size:11px;letter-spacing:.1em;text-transform:uppercase;color:var(--mute);font-weight:500;margin-bottom:4px}
.q .ans{background:var(--bg2);border:1px solid var(--line);border-radius:10px;padding:12px 16px;color:var(--soft);font-size:13.5px}
.q .ans:before{content:"Your AI answers, from live data";display:block;font-family:"JetBrains Mono",monospace;font-size:11px;letter-spacing:.1em;text-transform:uppercase;color:var(--green);margin-bottom:8px}
.q .src{font-size:12px;color:var(--mute)}
.cards{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:16px;margin:16px 0}
.cards>div{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:20px;min-width:0;display:flex;flex-direction:column;gap:8px;transition:border-color .15s,transform .15s}
.cards>div:hover{border-color:var(--line2);transform:translateY(-2px)}
.cards h3 a{color:var(--text)}
.ico{width:36px;height:36px;border-radius:10px;display:grid;place-items:center;background:rgba(110,168,255,.12);color:var(--blue);font-family:"JetBrains Mono",monospace;font-weight:700;font-size:13px}
.tag{display:inline-block;font-family:"JetBrains Mono",monospace;font-size:11px;color:var(--soft);background:var(--bg2);border:1px solid var(--line);border-radius:6px;padding:2px 8px;margin:0 4px 4px 0}
pre.code{margin:0;background:#07090D;border:1px solid var(--line);border-radius:10px;padding:16px;overflow-x:auto;font-size:12.5px;color:#C9D1DA;white-space:pre}
.plans{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:16px;margin:16px 0}
.plans>div{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:24px 20px;display:flex;flex-direction:column;gap:12px}
.plans .price{font-family:"JetBrains Mono",monospace;font-size:24px;font-weight:600}
.plans ul{margin:0;padding-left:16px;color:var(--soft)}.plans li{margin:4px 0}
.plans .best{border-color:rgba(124,155,255,.55);box-shadow:0 0 0 1px rgba(124,155,255,.25),0 12px 40px rgba(124,155,255,.08)}
.faq details{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:16px 20px;margin:12px 0}
.faq summary{cursor:pointer;font-weight:600;font-size:15px}
.faq p{color:var(--soft);margin:12px 0 0}
.hero2{display:grid;grid-template-columns:minmax(0,1.05fr) minmax(0,1fr);gap:44px;align-items:center;padding:64px 0 32px}
.hero2 h1{font-size:58px;line-height:1.02;letter-spacing:-.035em;margin:0}
.hero2 h1 em{font-style:normal;background:linear-gradient(90deg,#FF8A7A,var(--gold),#FF4D55);-webkit-background-clip:text;background-clip:text;color:transparent}
.hero2 .sub{font-size:18px;color:var(--soft);margin:20px 0 24px;max-width:560px}
.ais.left{justify-content:flex-start}
.hero-r{position:relative}
.hero-r .glow{position:absolute;inset:-30px 0;background:radial-gradient(closest-side,rgba(124,155,255,.22),transparent 70%),radial-gradient(closest-side at 70% 80%,rgba(110,168,255,.16),transparent 70%);z-index:0}
.hero-r .chat{position:relative;z-index:1}.hero-r .msgs{height:clamp(280px,calc(100vh - 350px),400px);min-height:0;overflow-y:auto;scrollbar-width:none;justify-content:flex-start}.hero-r .msgs::-webkit-scrollbar{display:none}
.trust{display:flex;flex-wrap:wrap;gap:8px 16px;margin-top:16px;color:var(--soft);font-size:13.5px}.trust span{color:var(--soft)}
.stats{display:grid;grid-template-columns:repeat(auto-fit,minmax(170px,1fr));gap:12px;margin:16px 0 0}
.stats>div{background:var(--card);border:1px solid var(--line);border-radius:14px;padding:16px 16px;display:flex;flex-direction:column;gap:4px}
.stats b{font-family:"JetBrains Mono",monospace;font-size:26px}.stats span{color:var(--mute);font-size:13px}
.how{display:grid;grid-template-columns:minmax(0,1.2fr) minmax(0,1fr) minmax(0,1fr);gap:16px}
.addcard.mini{margin-top:16px;padding:16px;background:var(--bg2)}
.topics{display:grid;grid-template-columns:repeat(5,minmax(0,1fr));gap:12px}
.topic{background:var(--card);border:1px solid var(--line);border-radius:14px;padding:16px;display:flex;flex-direction:column;gap:8px}
.topic h3{font-size:13px;color:var(--gold);text-transform:uppercase;letter-spacing:.08em;margin-bottom:4px}
.qchip{background:var(--bg2);border:1px solid var(--line);border-radius:10px;padding:8px 12px;font-size:13px;color:var(--text)}
@media (max-width:1000px){.hero2{grid-template-columns:minmax(0,1fr);padding:40px 0 20px}.hero2 h1{font-size:38px}.hero2 .sub{font-size:16px}.stats{grid-template-columns:repeat(2,minmax(0,1fr))}.how,.topics{grid-template-columns:minmax(0,1fr)}}
.demo{display:grid;grid-template-columns:minmax(0,.8fr) minmax(0,1.6fr);gap:16px;align-items:start}
.addcard{background:var(--card);border:1px solid var(--line);border-radius:16px;padding:20px;display:flex;flex-direction:column;gap:12px}
.addcard label{display:flex;flex-direction:column;gap:8px;font-size:12px;color:var(--mute)}
.fake{background:var(--bg2);border:1px solid var(--line2);border-radius:10px;padding:8px 12px;color:var(--text);font-size:13.5px;word-break:break-all}
.fakebtn{align-self:flex-start;background:var(--text);color:var(--bg);border-radius:10px;padding:8px 16px;font-weight:600;font-size:13.5px}
.chat{background:var(--card);border:1px solid var(--line2);border-radius:18px;overflow:hidden;box-shadow:0 20px 60px rgba(0,0,0,.28)}
.chatbar{display:flex;align-items:center;gap:12px;padding:12px 16px;border-bottom:1px solid var(--line);font-size:13px;color:var(--soft)}
.chatbar .dots{display:flex;gap:8px}.chatbar .dots i{width:10px;height:10px;border-radius:50%;background:var(--line2);display:block}
.chatbar .conn{margin-left:auto;display:flex;align-items:center;gap:8px;font-size:12px;color:var(--green)}
.msgs{padding:24px 20px;min-height:300px;display:flex;flex-direction:column;gap:12px}
.msg{max-width:85%;padding:12px 16px;border-radius:16px;font-size:14.5px;line-height:1.55}
.msg.me{align-self:flex-end;background:var(--card2);color:var(--text);border-bottom-right-radius:6px}
.msg.ai{align-self:flex-start;background:transparent;color:var(--text);padding-left:0;max-width:95%;white-space:pre-line}
.toolchip{align-self:flex-start;display:inline-flex;align-items:center;gap:8px;font-size:12.5px;color:var(--soft);background:var(--card);border:1px solid var(--line);border-radius:999px;padding:4px 12px}
.spin{width:10px;height:10px;border-radius:50%;background:var(--green)}
.spin.on{background:transparent;border:2px solid var(--line2);border-top-color:var(--gold);animation:sp .8s linear infinite}
@keyframes sp{to{transform:rotate(360deg)}}
.composer{display:flex;align-items:center;gap:12px;margin:0 16px 16px;border:1px solid var(--line2);border-radius:14px;padding:12px 16px;background:var(--bg2);font-size:14px}
.composer .send{margin-left:auto;width:30px;height:30px;border-radius:9px;display:grid;place-items:center;background:var(--text);color:var(--bg);font-weight:700}
@media (max-width:900px){.demo{grid-template-columns:minmax(0,1fr)}.msgs{min-height:340px}}
.filters{display:flex;flex-wrap:wrap;gap:12px;align-items:center;margin-top:8px}
.chk{display:inline-flex;align-items:center;gap:8px;color:var(--soft);font-size:13px;cursor:pointer}.chk input{height:auto;width:16px;height:16px;accent-color:var(--gold)}
.grade{display:inline-grid;place-items:center;min-width:26px;height:22px;padding:0 8px;border-radius:6px;font-family:"JetBrains Mono",monospace;font-weight:700;font-size:12px;background:var(--bg2);border:1px solid var(--line2)}
.pager{display:flex;align-items:center;gap:16px;justify-content:center;margin:12px 0}
h1,.title,.hero2 h1,.bcard h3,.cta h2{font-family:"Inter Tight","Inter",system-ui,sans-serif}
.section>h2,.title{font-size:40px;line-height:1.08;letter-spacing:-.025em}
.bento{display:grid;grid-template-columns:minmax(0,1.3fr) minmax(0,1fr);gap:16px;margin-top:20px}
.bcard{background:var(--card);border:1px solid var(--line);border-radius:22px;padding:32px;min-width:0;overflow:hidden;display:flex;flex-direction:column;gap:16px}
.bcard.flat{padding:24px;margin:8px 0 16px}
.bcard.wide{grid-column:1/-1;display:grid;grid-template-columns:minmax(0,.75fr) minmax(0,1.7fr);align-items:center;gap:24px}
.bcard.wide>div:first-child{display:flex;flex-direction:column;gap:16px}
.bcard h3{font-size:34px;line-height:1.08;letter-spacing:-.025em;font-weight:700}
.bcard p{color:var(--mute);font-size:16px;line-height:1.6;margin:0}
.chip{display:inline-flex;align-items:center;gap:8px;align-self:flex-start;background:var(--bg2);border:1px solid var(--line2);border-radius:12px;padding:8px 12px;font-weight:600;font-size:14px;color:var(--text)}
.iso{width:100%;height:auto;display:block;margin-top:auto}
.isoscroll{overflow-x:auto;scrollbar-width:none}.isoscroll svg{min-width:640px}.isoscroll.narrow svg{min-width:0;max-width:560px}
.flow{stroke-dasharray:34 900;stroke-dashoffset:934;animation:flow 3.2s linear infinite}
@keyframes flow{to{stroke-dashoffset:0}}
.grow{transform-box:fill-box;transform-origin:50% 100%;animation:grow 1s cubic-bezier(.2,.8,.2,1) both}
@keyframes grow{from{transform:scaleY(.04);opacity:.2}}
@media (prefers-reduced-motion:reduce){.flow,.grow,.spin.on{animation:none}}
@media (max-width:900px){.bento,.bcard.wide{grid-template-columns:minmax(0,1fr)}.bcard{padding:24px}.bcard h3{font-size:26px}.section>h2,.title{font-size:28px}}
.faq details{background:none;border:0;border-bottom:1px solid var(--line);border-radius:0;padding:20px 4px;margin:0}
.faq details:first-of-type{border-top:1px solid var(--line)}
.faq summary{list-style:none;display:flex;justify-content:space-between;align-items:center;font-size:17px;font-weight:500}
.faq summary::-webkit-details-marker{display:none}
.faq summary:after{content:"+";font-family:"JetBrains Mono",monospace;font-size:20px;color:var(--mute);transition:transform .2s}
.faq details[open] summary:after{transform:rotate(45deg);color:var(--gold)}
.faq p{max-width:760px;font-size:15.5px}
pre.code{padding-right:78px}
.btbnow{display:flex;flex-wrap:wrap;gap:12px}.btbnow>div{background:var(--bg2);border:1px solid var(--line);border-radius:12px;padding:12px 16px;min-width:0}
.goal{border-left:3px solid var(--gold);padding:4px 0 4px 16px}.goal p{margin:8px 0 0;color:var(--soft)}
.steps2{margin:4px 0 8px;padding-left:24px;color:var(--soft);font-size:16px;line-height:1.9}
.asks{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:0 24px;border-top:1px solid var(--line)}
.askrow{display:flex;justify-content:space-between;align-items:center;gap:16px;padding:16px 4px;border-bottom:1px solid var(--line);color:var(--text);font-size:17px;transition:color .15s,padding .15s}
.askrow .mono{color:var(--mute);font-size:12.5px;white-space:nowrap}
.askrow:hover{color:#fff;padding-left:12px}.askrow:hover .mono{color:var(--gold)}
.cta .iso{width:180px;margin:0 auto 8px}
.hero2 .mcpurl{margin-top:24px}
@media (max-width:900px){.asks{grid-template-columns:minmax(0,1fr)}.askrow{font-size:15.5px}.askrow .mono{display:none}}
.sumcard2{background:var(--card);border:1px solid var(--line);border-radius:14px;padding:4px 16px;margin:12px 0}.sumcard2 .sr1{display:flex;justify-content:space-between;align-items:flex-start;gap:16px;padding:12px 0;border-bottom:1px solid var(--line)}.sumcard2 .sr1 .vals{text-align:right;min-width:0}.sumcard2 .mline{display:flex;flex-direction:column;align-items:flex-end;margin-top:0}.sumcard2 .amt{font-family:"JetBrains Mono",ui-monospace,monospace;font-size:20px;font-weight:600;overflow-wrap:anywhere}.sumcard2 .mline .muted{font-size:12.5px}
.qdet{border:0}.sumcard2 .qdet{padding:0;margin:0;background:none;border:0}.sumcard2 .qdet summary,.qdet summary{display:flex;justify-content:space-between;align-items:center;gap:12px;padding:12px 0;cursor:pointer;list-style:none;color:var(--soft);font-size:13.5px}.qdet summary::-webkit-details-marker{display:none}.qdet[open] summary .chev{transform:rotate(-135deg)}
.qr{display:flex;justify-content:space-between;align-items:baseline;gap:12px;padding:8px 0;border-bottom:1px solid var(--line)}.qr:last-of-type{border-bottom:0}.qr span{color:var(--mute);font-size:13px}.qr b{font-weight:500;text-align:right;overflow-wrap:anywhere}
.stepsd{background:var(--card);border:1px solid var(--line);border-radius:14px;margin:12px 0;overflow:hidden}.stepsd>summary{display:flex;justify-content:space-between;align-items:center;gap:12px;padding:16px 16px;cursor:pointer;list-style:none;font-weight:600}.stepsd>summary::-webkit-details-marker{display:none}.stepsd>summary>span:nth-child(2){font-weight:500;font-size:13px;margin-left:auto}.stepsd[open]>summary .chev{transform:rotate(-135deg)}.cnt{color:var(--mute);font-weight:400;margin-left:4px}
.chev{width:7px;height:7px;border-right:2px solid var(--mute);border-bottom:2px solid var(--mute);transform:rotate(45deg) translateY(-2px);display:inline-block;flex:none}
.signbar{display:flex;flex-wrap:wrap;gap:12px 16px;align-items:center;margin:16px 0}.signbar button#sign{min-width:220px}.signbar .muted{font-size:13px}
.signtop h1{font-size:24px;margin:0}
@media (max-width:1000px){.signbar{position:fixed;left:0;right:0;bottom:calc(66px + env(safe-area-inset-bottom));z-index:55;margin:0;padding:12px 12px;background:var(--card2);border-top:1px solid var(--line2);flex-direction:column;align-items:stretch;gap:8px;box-shadow:0 -10px 30px rgba(0,0,0,.25)}.signbar button#sign{width:100%;height:50px;min-width:0}.signbar .muted{text-align:center;font-size:12.5px}main:has(.signbar){padding-bottom:170px}.signtop h1{font-size:21px}.sumcard2,.stepsd{border-radius:0;border-left:0;border-right:0;margin-left:-6px;margin-right:-6px}.sumcard2{padding:2px 12px}}
.sumcard{display:grid;grid-template-columns:minmax(0,1fr) auto minmax(0,1fr) minmax(0,.8fr);gap:16px;align-items:center;background:linear-gradient(135deg,var(--card2),var(--card));border:1px solid var(--line2);border-radius:16px;padding:24px 24px;margin:8px 0 16px}
.sumcard .arrow{font-size:28px;color:var(--gold)}
.sumcard .mline{display:flex;flex-direction:column;margin-top:8px}
.sumcard .amt{font-family:"JetBrains Mono",monospace;font-size:22px;font-weight:600}
.sumcard .side{border-left:1px solid var(--line);padding-left:16px}
@media (max-width:900px){.sumcard{grid-template-columns:minmax(0,1fr)}.sumcard .arrow{transform:rotate(90deg);justify-self:start}.sumcard .side{border-left:0;padding-left:0}}
.cta{margin:56px 0 0;padding:40px;border-radius:18px;text-align:center;background:linear-gradient(135deg,rgba(124,155,255,.14),rgba(110,168,255,.10));border:1px solid var(--line2)}
.cta h2{font-size:28px;margin-bottom:12px}
@media (max-width:640px){header{padding:8px 16px;gap:8px 12px}nav{order:3;width:100%;overflow-x:auto;flex-wrap:nowrap;scrollbar-width:none}nav a{flex:0 0 auto}header .btn.go{height:34px;padding:0 12px;font-size:12.5px}.strip,.stats{grid-template-columns:minmax(0,1fr) minmax(0,1fr)}.v{font-size:18px}.stats b{font-size:20px}.filters select,.filters input{flex:1 1 140px}.filters input[name=q]{flex-basis:100%}.cta{padding:24px 16px}.section>h2,.title{font-size:23px}th,td{padding:8px 12px}.mcpurl{display:flex}.msgs{padding:16px 16px}}
html{-webkit-text-size-adjust:100%;text-size-adjust:100%}
body{padding-left:env(safe-area-inset-left);padding-right:env(safe-area-inset-right);padding-bottom:env(safe-area-inset-bottom)}
@media (max-width:900px){input,select,textarea{font-size:16px!important}}
@media (max-width:1000px){html,body,*{scrollbar-width:none;-ms-overflow-style:none}*::-webkit-scrollbar,html::-webkit-scrollbar{display:none;width:0;height:0}}
@media (pointer:coarse){.btn,button,select,nav a,header a{min-height:40px}.btn,button{display:inline-flex;align-items:center;justify-content:center}td a,th a{display:inline-block;padding:12px 0}.chk{min-height:40px}.chk input{width:22px;height:22px}input[type=text],input:not([type]),input[type=search],input[type=number]{min-height:42px}}
.tabbar{display:none}
nav.tabbar{overflow:visible!important;order:0!important;width:auto!important;flex-wrap:nowrap}
@media (min-width:821px) and (max-width:1500px){th.vol,td.vol{display:none}}
header .hlogo{order:-2;display:inline-flex;flex:none;width:36px;height:36px;border-radius:50%;overflow:hidden;margin-right:4px}header .hlogo img{width:100%;height:100%;object-fit:cover;display:block}
@media (min-width:1001px){header .hlogo{position:fixed;left:16px;top:14px;z-index:8;margin:0}header nav{padding-top:68px!important}html[data-rail] header .hlogo{left:18px}}
header .wal{order:7!important;height:44px;padding:4px 12px 4px 4px;border-radius:999px;gap:10px;background:var(--card)}header .wal.off{padding:0 20px}header .wal .av{width:36px;height:36px;border-radius:50%;display:inline-flex;align-items:center;justify-content:center;color:#1a1a1f;font-weight:700;font-size:15px;font-family:"JetBrains Mono",ui-monospace,monospace}header .wal .wt{color:var(--text);font-size:14px;font-family:"JetBrains Mono",ui-monospace,monospace}header .wal svg{color:var(--mute)}
header .nw{display:inline-flex;align-items:center;gap:10px;height:44px;padding:0 20px 0 4px;border:1px solid var(--line2);border-radius:999px;background:var(--card);font-size:17px;font-weight:700}header .nw::before{content:"$";width:36px;height:36px;border-radius:50%;background:#2d7ad6;color:#fff;display:inline-flex;align-items:center;justify-content:center;font-size:18px;font-weight:700}header .nw[hidden]{display:none}header .nw{order:7!important}
header .hbar{order:6;display:inline-flex;align-items:center;gap:2px;height:44px;padding:2px;border:1px solid var(--line2);border-radius:999px;background:var(--card);flex:none}
header .hbar .hb{order:0!important;height:38px;border:0;background:none;border-radius:999px;box-shadow:none}
header .nw{height:44px;padding:0 16px 0 3px;font-size:15px;gap:8px}header .nw::before{width:36px;height:36px;font-size:16px}
header .hbar .hb{min-width:38px;padding:0 8px}header .hbar .hb:hover{background:var(--card2)}
header .wal{order:8!important;height:44px;padding:3px 10px 3px 3px;gap:6px;border:1px solid var(--line2);border-radius:999px;background:var(--card)}header .wal .av{width:36px;height:36px}header .wal.off{padding:0 18px}
header .hbar .nw+.hb{margin-left:0}
.hsp{position:fixed;top:64px;right:max(8px,calc((100vw - 2200px)/2));z-index:85;width:min(460px,calc(100vw - 16px));background:var(--card2);border:1px solid var(--line2);border-radius:18px;box-shadow:0 18px 48px rgba(0,0,0,.45);padding:8px}.hsp[hidden]{display:none}
.hsp input{width:100%;height:46px;padding:0 16px;border-radius:12px;background:var(--card);border:1px solid var(--line2);color:var(--text);font:inherit;font-size:15px;-webkit-appearance:none;appearance:none}.hsp input::placeholder{color:var(--mute)}.hsp input:focus{outline:0;border-color:var(--text)}.hsp input::-webkit-search-cancel-button{display:none}
.hsr{margin-top:6px;max-height:min(60vh,520px);overflow:auto}.hsr[hidden]{display:none}
.hsr a{display:flex;align-items:center;gap:12px;padding:10px 12px;border-radius:12px;color:var(--text)}.hsr a:hover,.hsr a.on{background:var(--card)}.hsr .hl{min-width:0;flex:1}.hsr .hl b{display:block;font-size:14.5px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.hsr .hl i{display:block;font-style:normal;color:var(--mute);font-size:12.5px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.hsr .hr{text-align:right;flex:none}.hsr .hr b{display:block;font-size:14px}.hsr .hr i{display:block;font-style:normal;color:var(--mute);font-size:12px}.hsr .hm{padding:12px;color:var(--mute);font-size:14px}.hsr .hmore{justify-content:center;color:var(--soft);font-weight:600}
.hsr .tl2{position:relative;width:26px;height:26px;border-radius:50%;background:var(--card);overflow:hidden;display:inline-flex;align-items:center;justify-content:center;border:2px solid var(--card2)}.hsr .tl2+.tl2{margin-left:-10px}.hsr .tl2 em{font-style:normal;font-size:10px;font-weight:700;color:var(--mute)}.hsr .tl2 img{position:absolute;inset:0;width:100%;height:100%;object-fit:cover;background:#fff}.hsr .pl2{display:inline-flex;flex:none}
@media (max-width:640px){.hsp{top:58px;right:8px}}
/* No dead space under the content: a slim footer, one line of links. */
footer{margin-top:24px!important;padding-top:12px!important;padding-bottom:12px!important;gap:4px 20px!important;font-size:12.5px}
@media (max-width:1000px){footer{margin-top:16px!important;padding-top:8px!important;padding-bottom:8px!important;gap:2px 16px!important}footer>span{display:none}footer a{display:inline-flex;align-items:center;min-height:28px}}
/* Add LP opens on top of the page: a panel from the right with a dimmed page behind it. */
.drw{position:fixed;inset:0;z-index:95}.drw[hidden]{display:none}
.drb{position:absolute;inset:0;background:rgba(0,0,0,.5);animation:drfade .2s ease both}
.drp{position:absolute;top:12px;right:12px;bottom:12px;width:min(760px,calc(100vw - 24px));background:var(--bg);border:1px solid var(--line2);border-radius:22px;box-shadow:0 24px 80px rgba(0,0,0,.5);overflow:hidden;animation:drin .26s cubic-bezier(.2,.8,.2,1) both}
.drp iframe{display:block;width:100%;height:100%;border:0;background:var(--bg)}
.drx{position:absolute;top:14px;right:14px;z-index:2;width:40px;height:40px;border-radius:50%;border:0;background:var(--card2);color:var(--text);display:inline-flex;align-items:center;justify-content:center;cursor:pointer}.drx:hover{background:var(--line2)}
@keyframes drin{from{transform:translateX(40px);opacity:0}to{transform:none;opacity:1}}@keyframes drfade{from{opacity:0}to{opacity:1}}
@media (max-width:640px){.drp{inset:0;width:100%;border-radius:0;border:0}}
html.embed header,html.embed nav.tabbar,html.embed footer{display:none!important}html.embed .shell{padding-left:0!important;min-height:0}html.embed body{padding-bottom:0!important}html.embed main{padding-top:24px;padding-bottom:24px;max-width:none}
@media (max-width:640px){header{flex-wrap:nowrap!important;gap:8px!important;padding-left:12px!important;padding-right:12px!important}header .sp{flex:1 1 0!important;min-width:0}header .hbar{height:38px!important}header .hbar .hb{min-width:34px!important;width:34px;height:34px!important;padding:0!important}header .nw{height:38px!important;padding:0 12px!important;font-size:14px!important;gap:0!important}header .nw::before{display:none!important}header .wal{height:38px!important;padding:3px!important;gap:0!important}header .wal svg{display:none}header .wal .av{width:30px!important;height:30px!important}header .wal.off{padding:0 14px!important}}
/* Sidebar: brand row with the collapse button, collapsible groups with chevrons, a profile card at the bottom. */
@media (min-width:1001px){
header .hlogo{display:none!important}header nav{padding-top:16px!important;gap:0;scrollbar-width:thin}
header nav .nbrand{display:flex;align-items:center;justify-content:space-between;gap:8px;padding:2px 4px 16px 6px}
header nav .nbl{display:flex;align-items:center;gap:10px;padding:0!important;background:none!important;border-radius:0!important;min-width:0}header nav .nbl img{width:34px;height:34px;border-radius:50%;flex:none}header nav .nbl b{font-size:18px;font-weight:700;letter-spacing:-.02em;color:var(--text);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
header nav .nbrand .nrail{width:34px;height:34px!important;min-width:34px;padding:0!important;justify-content:center;border:1px solid var(--line2);border-radius:10px;background:var(--card);color:var(--soft);flex:none}
header nav .nbrand .nrail:hover{background:var(--card2)}header nav .nbrand .nrail span{display:none}
header nav a{padding:11px 14px;font-size:15px;font-weight:500;gap:14px}header nav a svg{width:20px;height:20px}
header nav .ng{gap:2px;margin-bottom:8px}header nav .ng:first-of-type{margin-top:0}
header nav .nt{display:flex;align-items:center;justify-content:flex-start!important;gap:8px;width:100%;padding:10px 14px 6px;background:none;border:0;color:var(--mute);font:inherit;font-size:13.5px;font-weight:500;cursor:pointer;text-align:left}header nav .nt:hover{color:var(--text)}header nav .nt svg{transition:transform .18s;flex:none}
header nav .ng.shut .nt svg{transform:rotate(-90deg)}header nav .ng.shut>a{display:none}
header nav .nbot{margin-top:auto;border-top:0;padding-top:8px}header nav .nbot .nt{display:none}
header nav .nprof{display:flex;align-items:center;gap:12px;width:100%;margin-top:8px;padding:10px;border:1px solid var(--line2);border-radius:14px;background:var(--card);color:var(--text);font:inherit;text-align:left;cursor:pointer;height:auto!important}
header nav .nprof:hover{background:var(--card2)}header nav .nprof .av{width:38px;height:38px;border-radius:50%;display:inline-flex;align-items:center;justify-content:center;flex:none;background:var(--card2);color:#1a1a1f;font-weight:700;font-family:"JetBrains Mono",ui-monospace,monospace}
header nav .nprof .npt{min-width:0;display:block}header nav .nprof .npt b{display:block;font-size:14.5px;font-weight:600;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}header nav .nprof .npt i{display:block;font-style:normal;color:var(--mute);font-size:13px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
html[data-rail] header nav .nbrand{flex-direction:column;gap:10px;padding:2px 0 12px;align-items:center}html[data-rail] header nav .nbl b{display:none}html[data-rail] header nav .nbrand .nrail svg{transform:rotate(180deg)}
html[data-rail] header nav .nt{display:none}html[data-rail] header nav .ng.shut>a{display:flex}html[data-rail] header nav a{padding:11px 0}
html[data-rail] header nav .nprof{padding:6px;justify-content:center}html[data-rail] header nav .nprof .npt{display:none}
}
#walletmenu{width:min(340px,calc(100vw - 16px))}#walletmenu .wrow{display:flex;align-items:center;gap:8px;padding:8px 12px;border-radius:10px}#walletmenu .wrow>span{flex:1 1 auto;min-width:0}#walletmenu .wrow b{display:block;font-size:14px;font-weight:600}#walletmenu .wrow i{display:block;font-style:normal;color:var(--mute);font-size:12.5px;font-family:"JetBrains Mono",ui-monospace,monospace;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}#walletmenu .wrow button{display:inline-flex;width:auto;flex:none;height:30px;padding:0 12px;font-size:12.5px;border:1px solid var(--line2);border-radius:999px;align-items:center;justify-content:center}#walletmenu .wnote{padding:12px;color:var(--mute);font-size:13.5px}
/* No dead gaps: the space between neighbouring links and buttons belongs to them, so a click there still lands. */
header nav a,header nav .nrail,.dtabs a,.chips2 button,.slc a,.dnav a,td.acts .btn,.sheetbox a,nav.tabbar a,nav.tabbar button{position:relative}
header nav a:not(:first-child)::before,header nav .nrail::before{content:"";position:absolute;left:0;right:0;bottom:100%;height:2px}
.dtabs a::before,.chips2 button::before,.slc a::before,td.acts .btn::before{content:"";position:absolute;inset:-4px}
.sheetbox a::before,nav.tabbar a::before,nav.tabbar button::before{content:"";position:absolute;inset:-2px}
.tabbar .sheet a{position:relative}.tabbar .sheet a::before{content:"";position:absolute;inset:-4px}
.sub2{display:flex;align-items:center;gap:4px;flex-wrap:wrap}.sub2 .sep{margin:0 2px}.mi{width:14px;height:14px;border-radius:50%;object-fit:cover;vertical-align:middle}.pc{display:flex;align-items:center;gap:12px;min-width:0}.pl{display:inline-flex;flex:none}.tli{position:relative;width:28px;height:28px;border-radius:50%;background:var(--card2);border:2px solid var(--card);overflow:hidden;display:inline-flex;align-items:center;justify-content:center}.tli+.tli{margin-left:-10px}.tli em{font-style:normal;font-size:11px;font-weight:700;color:var(--mute)}.tli img{position:absolute;inset:0;width:100%;height:100%;object-fit:cover;background:#fff}
@media (min-width:821px){
td.acts{white-space:nowrap}td.acts .btn{height:32px;padding:0 12px;font-size:13px;border-radius:10px;margin-right:8px}td.acts .btn:last-child{margin-right:0}}
@media (min-width:1001px){.shell{padding-left:232px}.tabbar{display:none!important}
header nav{scrollbar-width:none;position:fixed;left:0;top:0;bottom:0;width:232px;flex-direction:column;flex-wrap:nowrap;align-items:stretch;justify-content:flex-start;gap:2px;padding:16px 12px;overflow-y:auto;background:var(--bg);border-right:1px solid var(--line);z-index:7;order:0!important}
header nav a{display:flex;align-items:center;gap:12px;padding:10px 16px;border-radius:12px;font-size:14.5px;font-weight:600;color:var(--soft)}header nav .ng{display:flex;flex-direction:column;gap:2px}header nav .nt{font-size:12px;font-weight:600;color:var(--mute);padding:12px 16px 4px}header nav .ng:first-child .nt{padding-top:4px}
header nav .nbot{margin-top:auto;border-top:1px solid var(--line);padding-top:8px}header nav .nbot .nt{display:none}
header nav .nrail{display:flex;align-items:center;gap:12px;padding:10px 16px;height:auto!important;border-radius:12px;background:none;border:0;color:var(--mute);font:inherit;font-size:14.5px;font-weight:600;cursor:pointer}header nav .nrail:hover{background:var(--card);color:var(--text)}header nav .nrail svg{flex:none;transition:transform .2s}
html[data-rail] .shell{padding-left:72px}html[data-rail] header nav{width:72px;padding:14px 8px;overflow-x:hidden}html[data-rail] header nav .nt{display:none}html[data-rail] header nav a,html[data-rail] header nav .nrail{justify-content:center;padding:10px 0}html[data-rail] header nav a span,html[data-rail] header nav .nrail span{display:none}html[data-rail] header nav .nrail svg{transform:rotate(180deg)}html[data-rail] header nav .ng+.ng{margin-top:8px;border-top:1px solid var(--line);padding-top:8px}
header nav a svg{flex:none;color:var(--mute)}header nav a:hover{background:var(--card);color:var(--text)}header nav a.on{background:var(--card2);color:var(--text)}header nav a.on svg{color:var(--gold2)}
header{padding-left:max(clamp(16px,3vw,56px),calc((100vw - 232px - 2200px)/2))}}
@media (max-width:1000px){header nav{display:none}body{padding-bottom:calc(72px + env(safe-area-inset-bottom))}
.tabbar{display:flex;position:fixed;left:0;right:0;bottom:0;z-index:60;background:rgba(17,17,20,.96);-webkit-backdrop-filter:blur(14px);backdrop-filter:blur(14px);border-top:1px solid var(--line2);padding:4px 8px calc(4px + env(safe-area-inset-bottom))}
.tabbar>a,.tabbar summary{flex:1 1 0;min-width:0;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:3px;min-height:52px;padding:8px 2px;border-radius:12px;font-size:11px;font-weight:600;color:var(--mute);list-style:none;cursor:pointer;-webkit-tap-highlight-color:transparent}
.tabbar summary::-webkit-details-marker{display:none}
.tabbar .on{color:var(--text)}.tabbar>a.on svg,.tabbar summary.on svg{color:var(--gold2)}
.tabbar details{flex:1 1 0;min-width:0;position:static}
.tabbar .sheet{position:absolute;left:8px;right:8px;bottom:calc(100% + 10px);display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:8px;padding:12px;background:var(--card2);border:1px solid var(--line2);border-radius:20px;box-shadow:0 18px 50px rgba(0,0,0,.45)}
.tabbar .sheet a{display:flex;flex-direction:column;align-items:center;justify-content:center;gap:8px;min-height:78px;padding:12px 4px;border-radius:14px;font-size:12px;font-weight:600;color:var(--soft);text-align:center}.tabbar .sheet a:hover{background:var(--card)}.tabbar .sheet a.on{background:var(--card);color:var(--text)}.tabbar .sheet a.on svg{color:var(--gold2)}.tabbar .sheet svg{width:24px;height:24px}}
@media (max-width:820px){th,td{white-space:normal;overflow-wrap:break-word;padding:8px 12px}td:first-child>a,td:last-child>a{white-space:nowrap}.scroll{overflow-x:visible}
table.stack,table.stack tbody{display:block;width:100%}table.stack thead{display:none}
table.stack tr{display:grid;grid-template-columns:minmax(0,1fr) minmax(0,1fr);gap:12px 16px;padding:16px 16px;border-bottom:1px solid var(--line)}
table.stack td{display:block;padding:0;border:0;text-align:left!important;min-width:0}table.stack td:first-child{grid-column:1/-1}
table.stack td[data-label]:not(:first-child)::before{content:attr(data-label);display:block;color:var(--mute);font-size:11px;text-transform:uppercase;letter-spacing:.06em;margin-bottom:2px;font-family:Inter,system-ui,sans-serif}
table.stack td.hide{display:block}table.stack td{overflow-wrap:anywhere}table.s3 tr{grid-template-columns:minmax(0,1fr)}table.s3 td:first-child{font-weight:600}
table.pools td.acts,table.stack td.acts{display:flex;gap:12px;grid-column:1/-1;margin-top:4px}table.stack td.acts:empty{display:none}table.stack td.acts .btn{flex:1 1 0;height:44px;border-radius:12px;font-size:14.5px;font-weight:700;justify-content:center;box-shadow:none}table.stack td.acts .btn:not(.go){background:var(--card2);border:1px solid var(--line2);color:var(--text)}table.pools tr{grid-template-columns:repeat(3,minmax(0,1fr));gap:8px 12px;padding:16px 16px}
table.pools td:first-child{grid-column:1/3;font-size:15px}
table.pools td[data-label=Risk]{grid-column:3;grid-row:1;justify-self:end;align-self:start}
table.pools td[data-label=Asset]{grid-column:1/-1}
table.pools td[data-label="Volume 24h"],table.pools td[data-label="vs hold"]{display:none}
table.pools td.up{color:var(--green);font-size:17px;font-weight:700}
table.pools td[data-label=Risk]::before{display:none}
table.pools td[data-label]:not(:first-child)::before{margin-bottom:1px}}
@media (max-width:640px){
header{padding-left:12px!important;padding-right:12px!important}footer{padding-left:12px!important;padding-right:12px!important}
main{padding:0 8px}
section.panel{margin-left:-6px;margin-right:-6px;border-radius:0;border-left:0;border-right:0}
.ph{padding:12px 12px!important}
table.stack tr{padding:12px 12px!important}.pad{padding-left:12px;padding-right:12px}
.filters{display:grid;grid-template-columns:minmax(0,1fr) minmax(0,1fr);gap:12px;margin-top:16px}
.filters>input[name=q]{grid-column:1/-1;width:100%;flex:none}.filters select[name=min]{grid-column:1/-1}
.filters input,.filters select{width:100%;height:46px;font-family:Inter,system-ui,sans-serif;border-radius:12px}
.filters .chk{justify-content:center;gap:8px;min-height:46px;padding:0 12px;background:var(--card);border:1px solid var(--line2);border-radius:12px;font-size:14px;line-height:1.2;text-align:center;white-space:nowrap}
.filters .chk input{width:20px!important;height:20px!important;flex:none}
.filters button{grid-column:1/-1;width:100%;height:48px;font-size:15px}
.ph{flex-wrap:wrap;gap:2px 12px;padding:16px 16px}.ph h2{white-space:nowrap}
}
section.bar:has(>.sr),section.bar:has(h1.sr){padding-top:12px;padding-bottom:4px;margin-top:0}
html.nav::before{content:"";position:fixed;top:0;left:0;height:2px;width:100%;background:var(--gold);transform-origin:left;animation:navp .9s ease-out forwards;z-index:99}@keyframes navp{from{transform:scaleX(.05)}to{transform:scaleX(.9)}}
header .sp{flex:1}header nav{order:1}header .sp{order:2}header .nw{order:3}header .wal{order:4}header #themebtn{order:5}header #bellbtn{order:6}.nw{font-family:"JetBrains Mono",ui-monospace,monospace;font-weight:600;font-size:15px;color:var(--text);white-space:nowrap;padding:0 4px}.nw[hidden]{display:none}
.hb{position:relative;display:inline-flex;align-items:center;justify-content:center;gap:8px;min-width:40px;height:40px;padding:0 12px;background:transparent;border:1px solid var(--line2);border-radius:12px;color:var(--soft);font-size:13px;font-weight:600;cursor:pointer;font-family:inherit}.hb:hover{color:var(--text);border-color:var(--mute)}
.hb.wal{padding:0 16px;font-family:"JetBrains Mono",ui-monospace,monospace;font-weight:500;color:var(--text)}.hb.wal.off{background:var(--text);border-color:transparent;color:var(--bg);font-family:inherit;font-weight:600}
.badge{position:absolute;top:-6px;right:-6px;min-width:18px;height:18px;padding:0 4px;border-radius:9px;background:var(--gold);color:#fff;font-size:11px;font-weight:700;line-height:18px;text-align:center}
.i-sun{display:none}html[data-theme=light] .i-sun{display:block}html[data-theme=light] .i-moon{display:none}
.sheetbox{position:fixed;top:64px;right:max(8px,calc((100vw - 2200px)/2));z-index:80;width:min(400px,calc(100vw - 16px));max-height:72vh;overflow:auto;background:var(--card2);border:1px solid var(--line2);border-radius:14px;box-shadow:0 18px 48px rgba(0,0,0,.5);padding:8px}.sheetbox[hidden]{display:none}
#walletmenu{width:min(260px,calc(100vw - 16px))}#walletmenu a,#walletmenu button{display:block;width:100%;text-align:left;padding:12px 12px;border:0;background:none;color:var(--text);font:inherit;font-size:15px;border-radius:10px;cursor:pointer}#walletmenu a:hover,#walletmenu button:hover{background:var(--card)}
.sheetbox .alert{margin:8px 0!important;border-radius:12px!important;border-right:1px solid var(--line)!important}.sheetbox h3{margin:8px 8px 4px;font-size:13px;color:var(--mute);font-weight:600;text-transform:uppercase;letter-spacing:.06em}.sheetbox .empty{padding:16px 12px;color:var(--mute)}
html[data-theme=light]{--bg:#F7F8FA;--bg2:#EEF0F4;--card:#FFFFFF;--card2:#F2F4F7;--line:#E6E9EE;--line2:#D6DBE3;--text:#14171C;--soft:#434B58;--mute:#6A7585;--gold:#3358D6;--gold2:#3358D6;--blue:#3358D6;--green:#0E8F66;--red:#C4452A;color-scheme:light;background:#F7F8FA}
html[data-theme=light] header{background:rgba(255,255,255,.94)}html[data-theme=light] .tabbar{background:rgba(255,255,255,.96)}html[data-theme=light] body{background:var(--bg)}
html[data-theme=light] .sheetbox{box-shadow:0 18px 48px rgba(20,23,28,.18)}
@media (max-width:640px){header .hbar{height:40px}header .hbar .hb{height:34px}header .nw{height:40px}header .nw::before{width:32px;height:32px}header .wal{height:40px}header .wal .av{width:32px;height:32px}header nav{display:none}.sheetbox{top:58px;right:8px}}
.sr{position:absolute!important;width:1px;height:1px;margin:-1px;padding:0;overflow:hidden;clip:rect(0 0 0 0);white-space:nowrap;border:0}
@media (max-width:900px){.hero h1{font-size:36px}.hero{padding:44px 0 24px}.steps,.qs,.cards,.plans,.cols,.cols2{grid-template-columns:minmax(0,1fr)}.strip{grid-template-columns:repeat(2,minmax(0,1fr))}.hide{display:none}}
/* calm theme: neutral surfaces, one accent, no red brand */
.up,table.pools td.up{color:var(--text)}
.grade,.grade.ok,.grade.up,.grade.warn{color:var(--text);background:var(--card2);border-color:transparent}
button.go,.btn.go{box-shadow:none;border-radius:10px}
.hero h1 em,.hero2 h1 em{background:none;-webkit-background-clip:border-box;background-clip:border-box;color:var(--gold)}
.cta{background:var(--card2)}
h1,h2{letter-spacing:-.015em}table td.n,.mono,.v,.stats b{font-variant-numeric:tabular-nums}

/* unslop: sentence case labels, no shouting caps, calm muted secondary text */
th,.k,.fld>label,.fh label,.bh,.mtile .k,.e3 span,.ph2,.cl,.hrow .o i{text-transform:none!important;letter-spacing:0!important}
th{font-size:12.5px;font-weight:500;color:var(--mute)}
.k,.fld>label,.fh label,.mtile .k,.ph2{font-size:13px;font-weight:500;color:var(--mute)}
.bh{font-size:12.5px;font-weight:500}.e3 span{font-size:12.5px;font-weight:500}

@media (min-width:1001px){.filters{display:flex;flex-wrap:nowrap;gap:8px;align-items:center;margin-top:8px}
.filters>input[name=q]{flex:1 1 150px;min-width:110px;width:auto;height:42px}
.filters .pf{flex:0 1 auto;min-width:80px}.filters .pfb{height:42px;padding:0 12px;width:auto;min-width:104px;gap:8px}
.filters select{flex:0 1 auto;min-width:80px;width:auto;height:42px;padding:0 8px}
.filters .chk{flex:none;width:auto;justify-content:flex-start;height:42px;min-height:42px;padding:0 4px;gap:6px;font-size:14px;white-space:nowrap;background:none;border:0}.filters .chk input{margin:0}
.filters button.go{flex:none;width:auto;height:42px;padding:0 16px;font-size:14px}}
/* Filters: every control the same height, font and chevron; the two checkboxes are toggle chips. */
.filters input[name=q],.filters .pfb,.filters select{height:44px!important;min-height:44px;font-family:Inter,system-ui,sans-serif!important;font-size:14.5px!important;font-weight:500;color:var(--text);background-color:var(--card);border:1px solid var(--line2);border-radius:12px;padding:0 14px;letter-spacing:0}
.filters input[name=q]::placeholder{color:var(--mute);font-family:Inter,system-ui,sans-serif;font-weight:400}
.filters select{-webkit-appearance:none;appearance:none;padding-right:38px;background-image:url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='16' height='16' viewBox='0 0 24 24' fill='none' stroke='%238b93a1' stroke-width='2' stroke-linecap='round' stroke-linejoin='round'%3E%3Cpath d='m6 9 6 6 6-6'/%3E%3C/svg%3E");background-repeat:no-repeat;background-position:right 12px center;cursor:pointer;text-overflow:ellipsis}
.filters .pfb{gap:10px}.filters .pfb svg{color:var(--mute);flex:none}
.filters input[name=q]:hover,.filters .pfb:hover,.filters select:hover{border-color:var(--mute)}
.filters input[name=q]:focus,.filters select:focus,.filters .pfb:focus-visible{outline:0;border-color:var(--text)}
.filters .chk{position:relative;display:inline-flex;align-items:center;justify-content:center;height:44px!important;min-height:44px;padding:0 16px!important;border:1px solid var(--line2)!important;border-radius:12px!important;background:var(--card)!important;color:var(--soft);font-size:14.5px;font-weight:500;gap:0!important;cursor:pointer;user-select:none;white-space:nowrap}
.filters .chk input{position:absolute;opacity:0;width:0!important;height:0!important;margin:0;pointer-events:none}
.filters .chk:hover{border-color:var(--mute)!important}
.filters .chk:has(input:checked){background:var(--text)!important;color:var(--bg);border-color:transparent!important;font-weight:600}
.filters button.go{height:44px!important;border-radius:12px;padding:0 22px;font-size:14.5px;font-weight:600}
@media (min-width:1001px){.filters{gap:8px;flex-wrap:wrap!important}.filters>input[name=q]{height:44px;flex:1 1 120px;min-width:110px}.filters button.go{width:44px;padding:0;font-size:0!important;flex:none;background-image:url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='20' height='20' viewBox='0 0 24 24' fill='none' stroke='white' stroke-width='2.2' stroke-linecap='round'%3E%3Ccircle cx='11' cy='11' r='7'/%3E%3Cpath d='m20 20-4-4'/%3E%3C/svg%3E");background-repeat:no-repeat;background-position:center}.filters select,.filters .pf{flex:none!important}.filters .pfb{width:auto;min-width:0}.filters .pfb{padding:0 12px 0 14px}.filters select{height:44px;padding:0 36px 0 14px}.filters .chk{padding:0 14px!important}}


"#;

/// Copy buttons on code blocks.
const THEME_JS: &str = r#"<script>try{if(window.top!==window&&/[?&]embed=1/.test(location.search))document.documentElement.classList.add("embed")}catch(e){}try{if(localStorage.getItem("btb-theme")==="light")document.documentElement.setAttribute("data-theme","light");if(localStorage.getItem("btb-rail")==="1")document.documentElement.setAttribute("data-rail","")}catch(e){}</script>"#;

const SITE_JS: &str = r#"window.__ng=()=>{let st={};try{st=JSON.parse(localStorage.getItem('btb-ng')||'{}')}catch(_){}document.querySelectorAll('header nav .ng[data-g]').forEach(g=>g.classList.toggle('shut',!!st[g.dataset.g]))};window.__ng();
document.addEventListener('click',e=>{const t=e.target.closest&&e.target.closest('header nav .nt');if(!t)return;const g=t.parentElement;g.classList.toggle('shut');let st={};try{st=JSON.parse(localStorage.getItem('btb-ng')||'{}')}catch(_){}st[g.dataset.g]=g.classList.contains('shut');try{localStorage.setItem('btb-ng',JSON.stringify(st))}catch(_){}});
document.addEventListener('click',e=>{if(e.target.closest&&e.target.closest('#nprof')){const w=document.getElementById('walletbtn');if(w)w.click()}});(()=>{const w=document.getElementById('drw'),f=document.getElementById('drf');if(!w||!f||window.top!==window)return;const close=()=>{w.hidden=true;f.removeAttribute('src');document.documentElement.style.overflow=''};
document.addEventListener('click',e=>{if(e.defaultPrevented||e.button||e.metaKey||e.ctrlKey||e.shiftKey||e.altKey)return;const a=e.target.closest&&e.target.closest('a[href]');if(!a)return;let u;try{u=new URL(a.href,location.href)}catch(_){return}if(u.origin!==location.origin||!/^\/pools\/[^\/]+\/[^\/]+\/add\/?$/.test(u.pathname))return;e.preventDefault();e.stopPropagation();u.searchParams.set('embed','1');f.src=u.pathname+u.search+u.hash;w.hidden=false;document.documentElement.style.overflow='hidden'},true);
document.getElementById('drx').addEventListener('click',close);document.getElementById('drb').addEventListener('click',close);addEventListener('keydown',e=>{if(e.key==='Escape'&&!w.hidden)close()})})();(()=>{const of=window.fetch.bind(window),fc=new Map(),FTTL=30000,FRAG=/^\/(swap\/(catalog|tokens)|[a-z-]+\/data|notifications)$/;window.fetch=function(i,o){try{const u=new URL(typeof i==='string'?i:i.url,location.href),m=((o&&o.method)||(i&&i.method)||'GET').toUpperCase();if(m==='GET'&&u.origin===location.origin&&FRAG.test(u.pathname)&&u.pathname!=='/notifications'){const k=u.pathname+u.search,c=fc.get(k);if(c&&Date.now()-c.at<FTTL)return Promise.resolve(new Response(c.body,{status:200,headers:c.h}));return of(i,o).then(r=>{if(r.ok){const h={'content-type':r.headers.get('content-type')||'text/plain'};r.clone().text().then(b=>fc.set(k,{body:b,at:Date.now(),h}))}return r})}}catch(_){}return of(i,o)}})();
(()=>{const i=document.getElementById('hsq'),r=document.getElementById('hsr'),P=document.getElementById('hs'),B=document.getElementById('hsbtn');if(!i||!r||!P||!B)return;const openP=()=>{for(const id of ['walletmenu','notifs']){const e=document.getElementById(id);if(e)e.hidden=true}P.hidden=false;i.focus();i.select();if(i.value.trim())run()},closeP=()=>{P.hidden=true;r.hidden=true};B.addEventListener('click',e=>{e.stopPropagation();P.hidden?openP():closeP()});addEventListener('keydown',e=>{if(e.key==='/'&&!/INPUT|TEXTAREA|SELECT/.test(document.activeElement.tagName)&&!document.activeElement.isContentEditable){e.preventDefault();openP()}});let t=0,c=null,cur=-1;const esc=x=>String(x==null?'':x).replace(/[&<>"]/g,m=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}[m]));
const lg=(l,sym)=>{const u=l&&String(l).indexOf('https://')===0?'<img src="'+esc(l)+'" alt="" loading="lazy" onerror="this.remove()">':'';return '<span class="tl2"><em>'+esc(String(sym||'?').charAt(0).toUpperCase())+'</em>'+u+'</span>'};
function paint(d,q){const ps=d.pools||[];if(!ps.length){r.innerHTML='<div class="hm">'+(d.error?esc(d.error):'No pools match "'+esc(q)+'"')+'</div>';r.hidden=false;return}
 r.innerHTML=ps.map(p=>{const s=String(p.pair||'').split(/[-/]/),L=p.logos||[];return '<a href="'+esc(p.href)+'"><span class="pl2">'+lg(L[0],s[0])+lg(L[1],s[1])+'</span><span class="hl"><b>'+esc(p.pair)+'</b><i>'+esc(p.chain)+' · '+esc(p.dex)+'</i></span><span class="hr"><b>'+esc(p.apr)+' APR</b><i>'+esc(p.tvl)+' TVL</i></span></a>'}).join('')+(d.total>ps.length?'<a class="hmore" href="/pools?q='+encodeURIComponent(q)+'">See all '+d.total+' results</a>':'');r.hidden=false;cur=-1}
function run(){const q=i.value.trim();if(!q){r.hidden=true;r.innerHTML='';return}if(c)c.abort();c=new AbortController();fetch('/search/live?q='+encodeURIComponent(q),{signal:c.signal,cache:'no-store'}).then(x=>x.json()).then(d=>{if(i.value.trim()===q)paint(d,q)}).catch(()=>{})}
i.addEventListener('input',()=>{clearTimeout(t);t=setTimeout(run,90)});

i.addEventListener('keydown',e=>{const a=[...r.querySelectorAll('a')];if(e.key==='Escape'){closeP();B.focus();return}if(e.key==='ArrowDown'||e.key==='ArrowUp'){if(!a.length)return;e.preventDefault();cur=(cur+(e.key==='ArrowDown'?1:-1)+a.length)%a.length;a.forEach((x,k)=>x.classList.toggle('on',k===cur));a[cur].scrollIntoView({block:'nearest'});return}
 if(e.key==='Enter'){e.preventDefault();if(cur>=0&&a[cur]){a[cur].click();return}const q=i.value.trim();r.hidden=true;location.href=q?'/pools?q='+encodeURIComponent(q):'/pools'}});
document.addEventListener('click',e=>{if(!e.target.closest('#hs,#hsbtn'))closeP()});
r.addEventListener('click',e=>{if(e.target.closest('a'))setTimeout(()=>{closeP();i.value=''},50)});})();(()=>{const seen=new Set();const go=e=>{const a=e.target.closest&&e.target.closest('a[href^="/"]');if(!a||a.target||seen.has(a.href)||a.href.includes('/sign/')||a.href.includes('/api/'))return;seen.add(a.href);const l=document.createElement('link');l.rel='prefetch';l.href=a.href;document.head.appendChild(l)};document.addEventListener('mouseover',go,{passive:true});document.addEventListener('touchstart',go,{passive:true})})();document.addEventListener('click',e=>{const rb=e.target.closest&&e.target.closest('.nrail');if(rb){const on=document.documentElement.toggleAttribute('data-rail');try{localStorage.setItem('btb-rail',on?'1':'0')}catch(_){}return}const b=e.target.closest&&e.target.closest('[data-copy]');if(!b)return;const t=document.getElementById(b.dataset.copy);if(t&&navigator.clipboard){navigator.clipboard.writeText(t.textContent);const o=b.textContent;b.textContent='Copied';setTimeout(()=>b.textContent=o,1200)}});const __label=()=>{document.querySelectorAll('table').forEach(t=>{const hs=[...t.querySelectorAll('thead th')];const f=t.querySelector('tbody tr');const cols=hs.length||(f?f.children.length:0);if(cols<3)return;const h=hs.map(x=>x.textContent.trim());t.classList.add('stack');if(cols===3)t.classList.add('s3');t.querySelectorAll('tbody tr').forEach(r=>[...r.children].forEach((c,i)=>{if(h[i])c.setAttribute('data-label',h[i])}))});};__label();window.__label=__label;(()=>{const cache=new Map(),TTL=20000,MAXAGE=600000;const skip=u=>u.origin!==location.origin||/^\/(sign|s\/|s$|api|account|try|status|offline|logo|favicon|manifest|sw\.js|swap\/go|portfolio\/[^\/]+\/do)/.test(u.pathname);const key=u=>u.pathname+u.search;
async function pull(u){const k=key(u);const r=await fetch(u.href,{credentials:'same-origin'});if(!r.ok||!/text\/html/.test(r.headers.get('content-type')||''))throw 0;const e={html:await r.text(),at:Date.now(),url:new URL(r.url)};cache.set(k,e);warm(e);return e}
async function load(u,force){const k=key(u),c=cache.get(k),age=c?Date.now()-c.at:0;if(c&&!force&&age<MAXAGE){if(age>TTL&&!c.busy){c.busy=1;pull(u).catch(()=>{c.busy=0})}return c}return pull(u)}
function warm(e){try{const d=new DOMParser().parseFromString(e.html,'text/html');d.querySelectorAll('[data-u]').forEach(n=>{const x=n.getAttribute('data-u');if(x&&x[0]==='/')fetch(x,{credentials:'same-origin'}).catch(()=>{})});let n=0;d.querySelectorAll('img[src^="https://"]').forEach(i=>{if(n++<80){const m=new Image();m.src=i.getAttribute('src')}})}catch(_){}}
function run(code){const s=document.createElement('script');s.textContent=code;document.body.appendChild(s);s.remove()}
function swap(e){const d=new DOMParser().parseFromString(e.html,'text/html'),m=d.querySelector('main');if(!m)throw 0;{const bm=d.querySelector('meta[name=btb-build]'),cm=document.querySelector('meta[name=btb-build]');if(bm&&cm&&bm.content!==cm.content)throw 0}document.title=d.title;for(const sel of ['header nav','nav.tabbar','footer']){const a=document.querySelector(sel),b=d.querySelector(sel);if(a&&b)a.innerHTML=b.innerHTML}const cur=document.querySelector('main');cur.innerHTML=m.innerHTML;cur.querySelectorAll('script').forEach(o=>run(o.textContent));window.__label&&window.__label();window.__ng&&window.__ng();window.__np&&window.__np();d.querySelectorAll('script[data-page]').forEach(o=>run(o.textContent));scrollTo(0,0)}
async function go(u,push){document.documentElement.classList.add('nav');try{const e=await load(u,false);swap(e);if(push)history.pushState({},'',e.url.pathname+e.url.search+u.hash)}catch(_){location.href=u.href;return}document.documentElement.classList.remove('nav')}
const pre=a=>{try{const u=new URL(a.href,location.href);if(!skip(u)&&!cache.has(key(u)))load(u).catch(()=>{})}catch(_){}};
addEventListener('click',ev=>{if(ev.defaultPrevented||ev.button||ev.metaKey||ev.ctrlKey||ev.shiftKey||ev.altKey)return;const a=ev.target.closest&&ev.target.closest('a[href]');if(!a||a.target||a.hasAttribute('download'))return;const u=new URL(a.href,location.href);if(skip(u)||(u.pathname===location.pathname&&u.search===location.search&&u.hash))return;ev.preventDefault();go(u,true)});
addEventListener('submit',ev=>{const f=ev.target;if(ev.defaultPrevented||(f.method||'get').toLowerCase()!=='get')return;const u=new URL(f.getAttribute('action')||location.pathname,location.href);if(skip(u))return;const q=new URLSearchParams(new FormData(f));q.forEach((v,k)=>{if(v==='')q.delete(k)});u.search=q.toString();ev.preventDefault();go(u,true)});
addEventListener('popstate',()=>go(new URL(location.href),false));
['pointerdown','touchstart','mouseover','focusin'].forEach(t=>addEventListener(t,e=>{const a=e.target.closest&&e.target.closest('a[href]');if(a)pre(a)},{passive:true}));
const warmAll=()=>{const ps=[...new Set([...document.querySelectorAll('header nav a[href^="/"],nav.tabbar a[href^="/"]')].map(a=>a.getAttribute('href').split('#')[0]).concat(['/portfolio','/pools','/swap','/earn','/mine','/ask','/smart-lps','/dexes','/rwa','/data']))];ps.forEach((p,i)=>setTimeout(()=>{try{const u=new URL(p,location.href);if(skip(u))return;const c=cache.get(key(u));if(!c||Date.now()-c.at>TTL)pull(u).catch(()=>{})}catch(_){}},i*150))};
addEventListener('load',()=>{const idle=window.requestIdleCallback||(f=>setTimeout(f,300));idle(()=>{warmAll();setInterval(()=>{if(!document.hidden)warmAll()},240000)})});
window.__go=p=>go(new URL(p,location.href),true);history.replaceState({},'',location.href)})();(()=>{const $=i=>document.getElementById(i);const wb=$('walletbtn'),tb=$('themebtn'),bb=$('bellbtn'),bg=$('bellbadge'),nf=$('notifs'),wm=$('walletmenu');if(!wb)return;
const ck=n=>{const m=document.cookie.match(new RegExp('(?:^|; )'+n+'=([^;]+)'));return m?decodeURIComponent(m[1]):''};
const isSol=a=>/^[1-9A-HJ-NP-Za-km-z]{32,44}$/.test(a);
{const l=ck('btb_wallet');if(isSol(l)){document.cookie='btb_sol='+l+'; path=/; max-age=31536000; SameSite=Lax';document.cookie='btb_wallet=; path=/; max-age=0'}}
const cw=()=>{const m=ck('btb_wallet');return /^0x[0-9a-fA-F]{40}$/.test(m)?m:''};
const cs=()=>{const m=ck('btb_sol');return isSol(m)?m:''};
const sh=a=>a.length>12?a.slice(0,6)+'...'+a.slice(-4):a;
const hue=a=>{let x=0;for(let i=0;i<a.length;i++)x=(x*31+a.charCodeAt(i))%360;return x};
const avs=a=>'linear-gradient(135deg,hsl('+hue(a)+' 78% 62%),hsl('+((hue(a)+70)%360)+' 85% 62%))';
const prim=()=>cw()||cs();
const letter=a=>cw()===a?a.slice(2,3).toUpperCase():'S';
function np(){const w=prim(),n=$('npn'),i=$('npi'),a=$('npav');if(!n)return;if(w){a.textContent=letter(w);a.style.background=avs(w);n.textContent=sh(w);const nw=$('networth');i.textContent=(nw&&nw.textContent?nw.textContent+' net worth':'Connected')+(cw()&&cs()?' · 2 wallets':'')}else{a.textContent='?';a.style.background='';n.textContent='Connect wallet';i.textContent='Not connected'}}window.__np=np;
function paintW(){np();const w=prim();if(w){wb.title=(cw()?'Ethereum '+cw():'')+(cw()&&cs()?' · ':'')+(cs()?'Solana '+cs():'');wb.innerHTML='<span class="av" style="background:'+avs(w)+'">'+letter(w)+'</span><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m6 9 6 6 6-6"/></svg>'}else{wb.title='';wb.textContent='Connect'}wb.classList.toggle('off',!w)}
const go=p=>window.__go?window.__go(p):(location.href=p);
async function connectEth(){try{const e=window.ethereum;if(!e){wm.innerHTML='<div class="wnote">No Ethereum wallet found in this browser. Open BTB in your wallet app, or paste an address on the Portfolio page.</div><a href="/portfolio?change=1">Paste an address</a>';wm.hidden=false;return}const a=(await e.request({method:'eth_requestAccounts'}))[0];if(!a)return;document.cookie='btb_wallet='+a+'; path=/; max-age=31536000; SameSite=Lax';paintW();bell();go('/portfolio/'+a)}catch(_){}}
function solProvider(){return (window.phantom&&window.phantom.solana)||window.solflare||(window.backpack&&window.backpack.solana)||window.solana||null}
async function connectSol(){try{const p=solProvider();if(!p){wm.innerHTML='<div class="wnote">No Solana wallet found in this browser. Install Phantom, Solflare or Backpack, then try again.</div><a href="https://phantom.app/download" target="_blank" rel="noopener noreferrer">Get Phantom</a>';wm.hidden=false;return}const r=await p.connect();const pk=String((r&&r.publicKey)||p.publicKey||'');if(!isSol(pk))return;document.cookie='btb_sol='+pk+'; path=/; max-age=31536000; SameSite=Lax';paintW();bell();go('/portfolio/'+pk)}catch(_){}}
function menu(){const e=cw(),s=cs();wm.innerHTML='<a href="/portfolio">Portfolio</a>'
 +(e?'<div class="wrow"><span><b>Ethereum</b><i>'+sh(e)+'</i></span><button type="button" data-a="eth-change">Change</button><button type="button" data-a="eth-off">Disconnect</button></div>':'<button type="button" data-a="eth-connect">Connect Ethereum wallet</button>')
 +(s?'<div class="wrow"><span><b>Solana</b><i>'+sh(s)+'</i></span><button type="button" data-a="sol-change">Change</button><button type="button" data-a="sol-off">Disconnect</button></div>':'<button type="button" data-a="sol-connect">Connect Solana wallet</button>');wm.hidden=!wm.hidden;nf.hidden=true}
wb.onclick=()=>menu();
wm.onclick=e=>{const a=e.target.closest('[data-a]');if(a){const k=a.dataset.a;wm.hidden=true;if(k==='eth-connect'||k==='eth-change')connectEth();else if(k==='sol-connect'||k==='sol-change')connectSol();else if(k==='eth-off'||k==='sol-off'){document.cookie=(k==='eth-off'?'btb_wallet':'btb_sol')+'=; path=/; max-age=0';if(k==='sol-off'){try{const p=solProvider();p&&p.disconnect&&p.disconnect()}catch(_){}}paintW();bell();go(cw()||cs()?'/portfolio':'/portfolio?change=1')}}else if(e.target.closest('a'))wm.hidden=true};
tb.onclick=()=>{const de=document.documentElement,l=de.getAttribute('data-theme')==='light';if(l)de.removeAttribute('data-theme');else de.setAttribute('data-theme','light');try{localStorage.setItem('btb-theme',l?'dark':'light')}catch(_){}};
async function bell(){try{const r=await fetch('/notifications',{credentials:'same-origin',cache:'no-store'});const c=parseInt(r.headers.get('x-count')||'0',10);const n=r.headers.get('x-networth')||'';const nw=$('networth');if(nw){nw.textContent=n;nw.hidden=!n}np();nf.innerHTML=await r.text();if(c>0){bg.textContent=c>99?'99+':String(c);bg.hidden=false}else bg.hidden=true;if(c<0)setTimeout(bell,6000)}catch(_){}}
bb.onclick=()=>{nf.hidden=!nf.hidden;wm.hidden=true};nf.onclick=e=>{if(e.target.closest('a'))nf.hidden=true};
addEventListener('click',e=>{if(!e.target.closest('#notifs,#bellbtn'))nf.hidden=true;if(!e.target.closest('#walletmenu,#walletbtn'))wm.hidden=true},true);
paintW();bell();setInterval(bell,60000)})();"#;

struct Page<'a> {
    title: &'a str,
    nav: &'a str,
    wallet: Option<&'a str>,
    tools: Vec<&'a str>,
    refresh: Option<u32>,
    extra_js: Option<&'a str>,
}

/// The icon shown beside a menu item in the desktop sidebar.
fn nav_svg(id: &str) -> String {
    let d = match id {
        "overview" => r#"<rect x="3" y="3" width="7" height="9" rx="1.5"/><rect x="14" y="3" width="7" height="5" rx="1.5"/><rect x="14" y="12" width="7" height="9" rx="1.5"/><rect x="3" y="16" width="7" height="5" rx="1.5"/>"#,
        "portfolio" => r#"<path d="M3 7a2 2 0 0 1 2-2h13v4"/><path d="M3 7v11a2 2 0 0 0 2 2h14a1 1 0 0 0 1-1v-9a1 1 0 0 0-1-1H5a2 2 0 0 1-2-2"/><circle cx="16" cy="14" r="1"/>"#,
        "pools" => r#"<path d="M12 3s6 6.2 6 10.5a6 6 0 0 1-12 0C6 9.2 12 3 12 3z"/>"#,
        "swap" => r#"<path d="M7 4 3 8l4 4"/><path d="M3 8h14"/><path d="m17 20 4-4-4-4"/><path d="M21 16H7"/>"#,
        "mine" => r#"<path d="M14 10 4 20"/><path d="M7 4c6-1 11 2 13 9"/><path d="M7 4l3 3"/><path d="m20 13-3-3"/>"#,
        "earn" => r#"<path d="M12 21v-8"/><path d="M12 13c0-4 3-7 8-7 0 5-3 8-8 8z"/><path d="M12 15c0-3-2-5-6-5 0 4 2 6 6 6z"/>"#,
        "ask" => r#"<path d="M21 12a8 8 0 0 1-11.6 7.1L4 20l1-4.6A8 8 0 1 1 21 12z"/><path d="M9 11h6M9 14h4"/>"#,
        "dexes" => r#"<path d="M4 20V11"/><path d="M10 20V4"/><path d="M16 20v-7"/><path d="M22 20H2"/>"#,
        "rwa" => r#"<path d="M3 21h18"/><path d="M5 21V10"/><path d="M9.5 21V10"/><path d="M14.5 21V10"/><path d="M19 21V10"/><path d="M2 10 12 4l10 6z"/>"#,
        "data" => r#"<ellipse cx="12" cy="5" rx="8" ry="3"/><path d="M4 5v6c0 1.7 3.6 3 8 3s8-1.3 8-3V5"/><path d="M4 11v6c0 1.7 3.6 3 8 3s8-1.3 8-3v-6"/>"#,
        "scan" => r#"<circle cx="11" cy="11" r="7"/><path d="m20 20-4-4"/>"#,
        "allocate" => r#"<circle cx="12" cy="12" r="9"/><path d="M12 3v9l6 3"/>"#,
        "smart-lps" => r#"<path d="M12 2l2.4 5.2 5.6.7-4.1 3.9 1.1 5.6L12 14.8 7 17.4l1.1-5.6L4 7.9l5.6-.7z"/>"#,
        "try" => r#"<path d="m4 17 6-6-6-6"/><path d="M12 19h8"/>"#,
        "pricing" => r#"<path d="M20.6 13.4 13.4 20.6a2 2 0 0 1-2.8 0L3 13V3h10l7.6 7.6a2 2 0 0 1 0 2.8z"/><circle cx="7.5" cy="7.5" r="1.2"/>"#,
        "docs" => r#"<path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z"/><path d="M14 3v6h6"/><path d="M8 13h8"/><path d="M8 17h5"/>"#,
        "account" => r#"<path d="M20 21a8 8 0 0 0-16 0"/><circle cx="12" cy="8" r="4"/>"#,
        _ => r#"<circle cx="12" cy="12" r="3"/>"#,
    };
    format!(r#"<svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">{d}</svg>"#)
}

impl<'a> Page<'a> {
    fn new(title: &'a str, nav: &'a str, wallet: Option<&'a str>) -> Self {
        Page { title, nav, wallet, tools: vec![], refresh: None, extra_js: None }
    }
    fn render(&self, body: &str) -> String {
        let link = |href: &str, label: &str, id: &str| format!(r#"<a href="{href}" title="{label}"{}>{}<span>{label}</span></a>"#, if self.nav == id { r#" class="on" aria-current="page""# } else { "" }, nav_svg(id));
        let group = |title: &str, items: &[String], bottom: bool| format!(r#"<div class="ng{}" data-g="{title}"><button type="button" class="nt"><span>{title}</span><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 9 6 6 6-6"/></svg></button>{}</div>"#, if bottom { " nbot" } else { "" }, items.join(""));
        let brand = r#"<div class="nbrand"><a class="nbl" href="/" aria-label="BTB Finance"><img src="/logo.png" width="36" height="36" alt=""><b>BTB Finance</b></a><button type="button" class="nrail" aria-label="Collapse the menu" title="Collapse the menu"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m11 17-5-5 5-5"/><path d="m18 17-5-5 5-5"/></svg></button></div>"#;
        let nav = [
            brand.to_string(),
            group("Use", &[link("/overview", "Overview", "overview"), link("/portfolio", "Portfolio", "portfolio"), link("/pools", "Pools", "pools"), link("/swap", "Swap", "swap"), link("/earn", "Earn", "earn"), link("/mine", "Mine", "mine"), link("/ask", "Ask", "ask")], false),
            group("Explore", &[link("/scan", "Scan", "scan"), link("/allocate", "Allocate", "allocate"), link("/smart-lps", "Smart LPs", "smart-lps"), link("/dexes", "DEXes", "dexes"), link("/rwa", "RWA", "rwa"), link("/data", "Data", "data")], false),
            group("Build", &[link("/try", "Try it", "try"), link("/docs", "Docs", "docs"), link("/pricing", "Pricing", "pricing")], false),
            format!(r#"<div class="ng nbot">{}<button type="button" class="nprof" id="nprof" title="Wallet"><span class="av" id="npav">?</span><span class="npt"><b id="npn">Connect wallet</b><i id="npi">Not connected</i></span></button></div>"#, link("/account", "Account", "account")),
        ].join("");
        let _ = self.wallet;
        let theme_js = THEME_JS;
        let ic = |d: &str| format!(r#"<svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">{d}</svg>"#);
        let tab = |href: &str, label: &str, id: &str, icon: String| format!(r#"<a href="{href}"{}>{icon}<span>{label}</span></a>"#, if self.nav == id { r#" class="on" aria-current="page""# } else { "" });
        let more_on = ["overview", "earn", "allocate", "scan", "dexes", "data", "rwa", "try", "pricing", "docs", "account"].contains(&self.nav);
        let sheet = |href: &str, label: &str, id: &str, icon: String| format!(r#"<a href="{href}"{}>{icon}<span>{label}</span></a>"#, if self.nav == id { r#" class="on""# } else { "" });
        let tabbar = format!(
            r#"<nav class="tabbar" aria-label="Menu">{}{}{}{}<details class="more"><summary{}>{}<span>More</span></summary><div class="sheet">{}{}{}{}{}{}{}{}{}{}{}{}{}</div></details></nav><script>document.addEventListener("click",function(e){{var d=document.querySelector(".tabbar details");if(d&&d.open&&!d.contains(e.target))d.open=false}})</script>"#,
            tab("/portfolio", "Portfolio", "portfolio", ic(r#"<path d="M3 7a2 2 0 0 1 2-2h13v4"/><path d="M3 7v11a2 2 0 0 0 2 2h14a1 1 0 0 0 1-1v-9a1 1 0 0 0-1-1H5a2 2 0 0 1-2-2"/><circle cx="16" cy="14" r="1"/>"#)),
            tab("/pools", "Pools", "pools", ic(r#"<path d="M12 3s6 6.2 6 10.5a6 6 0 0 1-12 0C6 9.2 12 3 12 3z"/>"#)),
            tab("/swap", "Swap", "swap", ic(r#"<path d="M7 4 3 8l4 4"/><path d="M3 8h14"/><path d="m17 20 4-4-4-4"/><path d="M21 16H7"/>"#)),
            tab("/mine", "Mine", "mine", ic(r#"<path d="M14 10 4 20"/><path d="M7 4c6-1 11 2 13 9"/><path d="M7 4l3 3"/><path d="m20 13-3-3"/>"#)),
            if more_on { r#" class="on""# } else { "" },
            ic(r#"<circle cx="5" cy="12" r="1.4"/><circle cx="12" cy="12" r="1.4"/><circle cx="19" cy="12" r="1.4"/>"#),
            sheet("/earn", "Earn", "earn", ic(r#"<path d="M12 21v-8"/><path d="M12 13c0-4 3-7 8-7 0 5-3 8-8 8z"/><path d="M12 15c0-3-2-5-6-5 0 4 2 6 6 6z"/>"#)),
            sheet("/ask", "Ask", "ask", ic(r#"<path d="M21 12a8 8 0 0 1-11.6 7.1L4 20l1-4.6A8 8 0 1 1 21 12z"/><path d="M9 11h6M9 14h4"/>"#)),
            sheet("/allocate", "Allocate", "allocate", ic(r#"<circle cx="12" cy="12" r="9"/><path d="M12 3v9l6 3"/>"#)),
            sheet("/scan", "Scan", "scan", ic(r#"<circle cx="11" cy="11" r="7"/><path d="m20 20-4-4"/>"#)),
            sheet("/dexes", "DEXes", "dexes", ic(r#"<path d="M4 20V11"/><path d="M10 20V4"/><path d="M16 20v-7"/><path d="M22 20H2"/>"#)),
            sheet("/data", "Data", "data", ic(r#"<ellipse cx="12" cy="5" rx="8" ry="3"/><path d="M4 5v6c0 1.7 3.6 3 8 3s8-1.3 8-3V5"/><path d="M4 11v6c0 1.7 3.6 3 8 3s8-1.3 8-3v-6"/>"#)),
            sheet("/rwa", "RWA", "rwa", ic(r#"<path d="M3 21h18"/><path d="M5 21V10"/><path d="M9.5 21V10"/><path d="M14.5 21V10"/><path d="M19 21V10"/><path d="M2 10 12 4l10 6z"/>"#)),
            sheet("/overview", "Overview", "overview", ic(r#"<rect x="3" y="3" width="7" height="9" rx="1.5"/><rect x="14" y="3" width="7" height="5" rx="1.5"/><rect x="14" y="12" width="7" height="9" rx="1.5"/><rect x="3" y="16" width="7" height="5" rx="1.5"/>"#)),
            sheet("/try", "Try it", "try", ic(r#"<path d="m4 17 6-6-6-6"/><path d="M12 19h8"/>"#)),
            sheet("/pricing", "Pricing", "pricing", ic(r#"<path d="M20.6 13.4 13.4 20.6a2 2 0 0 1-2.8 0L3 13V3h10l7.6 7.6a2 2 0 0 1 0 2.8z"/><circle cx="7.5" cy="7.5" r="1.2"/>"#)),
            sheet("/docs", "Docs", "docs", ic(r#"<path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z"/><path d="M14 3v6h6"/><path d="M8 13h8"/><path d="M8 17h5"/>"#)),
            sheet("/account", "Account", "account", ic(r#"<path d="M20 21a8 8 0 0 0-16 0"/><circle cx="12" cy="8" r="4"/>"#)),
            sheet("/#add", "Add AI", "", ic(r#"<path d="m12 3 1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9z"/><path d="M19 17v4M17 19h4"/>"#)),
        );
        let refresh = self.refresh.map(|s| format!(r#"<meta http-equiv="refresh" content="{s}">"#)).unwrap_or_default();
        let build = build_id();
        let extra = self.extra_js.map(|j| format!("<script data-page>{}{j}</script>", swap_page::RUN_JS)).unwrap_or_default();
        format!(
            r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover"><meta name="theme-color" content="rgb(11,11,13)">{theme_js}<link rel="manifest" href="/manifest.webmanifest"><meta name="mobile-web-app-capable" content="yes"><meta name="apple-mobile-web-app-capable" content="yes"><meta name="apple-mobile-web-app-title" content="BTB"><meta name="apple-mobile-web-app-status-bar-style" content="black-translucent"><script>if("serviceWorker" in navigator){{addEventListener("load",function(){{navigator.serviceWorker.register("/sw.js").catch(function(){{}})}})}}</script>{refresh}<title>{} | BTB Finance</title><meta name="description" content="Add BTB to your AI: live DeFi data across 50+ chains and Solana, wallets, pools, yields, borrowing and tokens, checked and ready to act on."><link rel="preconnect" href="https://fonts.googleapis.com"><link rel="preconnect" href="https://fonts.gstatic.com" crossorigin><link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Inter:wght@400;500;600;700;800&family=Inter+Tight:wght@600;700;800&family=JetBrains+Mono:wght@400;500;700&display=swap"><link rel="icon" type="image/png" href="/favicon.png"><link rel="apple-touch-icon" href="/logo-512.png"><meta property="og:image" content="/logo-512.png"><meta property="og:title" content="BTB Finance: add BTB to your AI"><meta name="view-transition" content="same-origin"><meta name="btb-build" content="{build}"><style>@view-transition{{navigation:auto}}header{{view-transition-name:topbar}}.tabbar{{view-transition-name:tabbar}}::view-transition-group(topbar),::view-transition-group(tabbar){{animation-duration:0s}}::view-transition-old(root),::view-transition-new(root){{animation-duration:.1s}}{CSS}</style></head><body><div class="shell"><header><nav aria-label="Main">{nav}</nav><span class="sp"></span><div class="hbar"><button class="hb" id="hsbtn" type="button" aria-label="Search" title="Search"><svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="7"/><path d="m20 20-4-4"/></svg></button><button class="hb" id="themebtn" type="button" aria-label="Switch theme"><svg class="i-moon" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M21 12.8A9 9 0 1 1 11.2 3a7 7 0 0 0 9.8 9.8z"/></svg><svg class="i-sun" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4"/></svg></button><button class="hb" id="bellbtn" type="button" aria-label="Notifications"><svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M18 8a6 6 0 0 0-12 0c0 7-3 9-3 9h18s-3-2-3-9"/><path d="M13.7 21a2 2 0 0 1-3.4 0"/></svg><span class="badge" id="bellbadge" hidden></span></button></div><span class="nw" id="networth" title="Net worth" hidden></span><button class="hb wal" id="walletbtn" type="button" aria-label="Wallet">Connect</button><div class="hsp" id="hs" role="search" hidden><input id="hsq" type="search" placeholder="Search pools and tokens" autocomplete="off" autocapitalize="off" spellcheck="false" aria-label="Search"><div class="hsr" id="hsr" hidden></div></div><div class="sheetbox" id="walletmenu" hidden></div><div class="sheetbox" id="notifs" hidden></div><a class="hlogo" href="/" aria-label="BTB Finance"><img src="/logo.png" width="36" height="36" alt="BTB"></a></header><main>{body}</main><footer><a href="/docs">Docs</a><a href="/pricing">Pricing</a><a href="/status">Status</a><a href="/terms">Terms</a><a href="/risk">Risks</a><a href="/privacy">Privacy</a><a href="/api/v1">API</a></footer></div><div class="drw" id="drw" hidden><div class="drb" id="drb"></div><aside class="drp" role="dialog" aria-label="Add liquidity"><button type="button" class="drx" id="drx" aria-label="Close"><svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M18 6 6 18M6 6l12 12"/></svg></button><iframe id="drf" title="Add liquidity"></iframe></aside></div>{tabbar}<script>{SITE_JS}</script>{extra}</body></html>"#,
            esc(self.title),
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
    let (status, safe, explained) = futures::join!(
        api(&app, "sign_status", args(&[("signLink", json!(token))])),
        async { if solana { None } else { crate::safe::info(&app.http, chain_id, &w).await } },
        async { if solana { None } else { api(&app, "explain_tx", args(&[("signLink", json!(token))])).await.ok() } },
    );
    let status = status.ok();
    // Steps already sent are never dry run again (their tokens have moved): only the ones still to sign are.
    let sent_state = |n: usize| status.as_ref().and_then(|s| s["steps"].as_array()).and_then(|a| a.iter().find(|r| r["step"].as_u64() == Some(n as u64))).and_then(|r| r["status"].as_str()).is_some_and(|x| matches!(x, "confirmed" | "pending" | "unknown" | "failed" | "queued" | "ready_to_execute"));
    let todo: Vec<usize> = (0..sim_steps.len()).filter(|i| !sent_state(i + 1)).collect();
    let all_sent = todo.is_empty() && !sim_steps.is_empty();
    let todo_steps: Vec<crate::sim::Step> = todo.iter().map(|i| { let (t, d, v) = &sim_steps[*i]; crate::sim::Step { to: t, data: d, value: *v } }).collect();
    let dry_todo = if solana || todo_steps.is_empty() { vec![] } else { crate::sim::steps(&app.http, chain_id, &w, &todo_steps).await };
    let mut dry_now: Vec<Value> = vec![Value::Null; sim_steps.len()];
    for (k, i) in todo.iter().enumerate() {
        if let Some(d) = dry_todo.get(k) { dry_now[*i] = d.clone(); }
    }
    // What the wallet pays and gets: from the receipts once every step is sent, else from the dry run of what is left.
    let receipt_rows: Vec<(String, f64, String)> = status.as_ref().and_then(|s| s["walletChanges"].as_array()).into_iter().flatten()
        .map(|c| (s(c, "token").to_string(), c["amount"].as_f64().unwrap_or(0.0), s(c, "symbol").to_string())).collect();
    let money = if solana { vec![] } else if all_sent {
        let keys: Vec<(i64, String)> = receipt_rows.iter().map(|(t, _, _)| (chain_id, if t == "native" { crate::tokens::wrapped_native(chain_id).unwrap_or("").to_string() } else { t.clone() })).collect();
        let px = crate::portfolio::prices(&app.http, &keys).await;
        receipt_rows.iter().zip(keys).map(|((_, a, sym), k)| (sym.clone(), *a, px.get(&k).map(|p| p * a))).collect()
    } else {
        let ch = crate::sim::changes(&app.http, chain_id, &w, &todo_steps).await;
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
        r#"<section class="bar signtop"><div style="display:flex;flex-wrap:wrap;gap:4px 12px;align-items:baseline"><h1>{}</h1><span class="{}" style="font-weight:600">{}</span></div><span class="muted">{who} on {}</span></section>"#,
        esc(s(&plan, "title")), state.1, state.0, esc(&chain),
    );
    // The summary: what you pay, what you get, fees, network cost.
    if !solana {
        let fmt = |a: f64| crate::pools::num_text((a.abs() * 1e6).round() / 1e6);
        let line = |r: &(String, f64, Option<f64>)| format!(r#"<div class="mline"><span class="amt">{} {}</span><span class="muted">{}</span></div>"#, fmt(r.1), esc(&r.0), r.2.map(|u| format!("${}", crate::pools::num_text((u.abs() * 100.0).round() / 100.0))).unwrap_or_default());
        let pay: String = money.iter().filter(|r| r.1 < 0.0).map(line).collect();
        let get: String = money.iter().filter(|r| r.1 > 0.0).map(line).collect();
        let gas_units: u64 = dry_now.iter().filter_map(|d| d["gasUsed"].as_u64()).sum();
        let paid_gas = status.as_ref().and_then(|s| s["gasPaid"].as_str()).and_then(|g| g.split_whitespace().next()).and_then(|g| g.parse::<f64>().ok());
        let gas_usd = if all_sent {
            let key = (chain_id, crate::tokens::wrapped_native(chain_id).unwrap_or("").to_string());
            let px = crate::portfolio::prices(&app.http, std::slice::from_ref(&key)).await.get(&key).copied();
            paid_gas.zip(px).map(|(g, p)| g * p)
        } else if gas_units > 0 {
            let gp = crate::rpcpool::post(&app.http, chain_id, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_gasPrice", "params": [] }), std::time::Duration::from_secs(8)).await.ok().and_then(|v| v["result"].as_str().and_then(|h| u128::from_str_radix(h.trim_start_matches("0x"), 16).ok()));
            let key = (chain_id, crate::tokens::wrapped_native(chain_id).unwrap_or("").to_string());
            let px = crate::portfolio::prices(&app.http, std::slice::from_ref(&key)).await.get(&key).copied();
            gp.zip(px).map(|(g, p)| gas_units as f64 * g as f64 / 1e18 * p)
        } else { None };
        let fee = s(&plan, "fee");
        body.push_str(&format!(
            r#"<section class="sumcard2"><div class="sr1"><div class="k">{}</div><div class="vals">{}</div></div><div class="sr1"><div class="k">{}</div><div class="vals">{}</div></div><details class="qdet"><summary><span>Fees and network</span><span class="chev"></span></summary><div class="qr"><span>Fees</span><b>{}</b></div><div class="qr"><span>Network</span><b>{}</b></div></details></section>"#,
            if all_sent { "You paid" } else { "You pay" },
            if pay.is_empty() { r#"<div class="muted">No tokens leave your wallet (only gas)</div>"#.to_string() } else { pay },
            if all_sent { "You got" } else { "You get" },
            if get.is_empty() { r#"<div class="muted">Nothing comes back to the wallet in this step (a deposit, an approval or a position)</div>"#.to_string() } else { get },
            if fee.is_empty() { "None from BTB" } else { fee },
            match gas_usd { Some(u) if all_sent => format!("${} in {native} for gas, paid", if u < 0.01 { "under 0.01".to_string() } else { crate::pools::num_text((u * 100.0).round() / 100.0) }), Some(u) => format!("about ${} in {native} for gas", if u < 0.01 { "0.01".to_string() } else { crate::pools::num_text((u * 100.0).round() / 100.0) }), None => format!("gas, paid in {native}") },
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
    let dry_label = {
        let verdicts: Vec<&str> = todo.iter().filter_map(|i| dry_now[*i]["status"].as_str()).collect();
        if all_sent { ("sent", "muted") } else if verdicts.iter().any(|x| *x == "reverted") { ("dry run fails", "warn") } else if !verdicts.is_empty() && verdicts.iter().all(|x| matches!(*x, "passed" | "not reached")) { ("dry run passes", "ok") } else { ("", "muted") }
    };
    body.push_str(&format!(r#"<details class="panel stepsd"><summary><span>Steps <span class="cnt">{}</span></span><span class="{}">{}</span><span class="chev"></span></summary><div class="scroll"><table><thead>"#, steps.len(), dry_label.1, dry_label.0));
    body.push_str(r#"<tr><th>#</th><th>Step</th><th>What it calls</th><th class="n">Sends</th><th>Dry run now</th><th>Status</th></tr></thead><tbody>"#);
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
        let dry = if sent_state(n) { r#"<span class="muted">sent, see status</span>"#.to_string() } else { match dry_now.get(i).and_then(|d| d["status"].as_str()) {
            Some("passed") => r#"<span class="ok">passes</span>"#.to_string(),
            Some("reverted") => format!(r#"<span class="warn">fails: {}</span>"#, esc(dry_now[i]["reason"].as_str().unwrap_or("would revert"))),
            Some("not reached") => r#"<span class="muted">after the step before</span>"#.into(),
            _ if solana => r#"<span class="muted">when you sign</span>"#.into(),
            _ => r#"<span class="muted">n/a</span>"#.into(),
        } };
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
    body.push_str("</tbody></table></div></details>");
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
        body.push_str(&format!(r#"<div class="signbar"><div id="wallets" style="display:flex;flex-wrap:wrap;gap:8px"></div><div><button id="sign" class="go big" hidden>Sign</button></div><span id="msg" class="muted" role="status" aria-live="polite">Connect the Solana wallet {} to sign. Each step is built fresh and checked when you sign.</span></div><script type="application/json" id="plan">{plan_js}</script>"#, esc(&short(&w))));
        pg.extra_js = Some(SOL_JS);
    } else {
        let safe_js = safe.as_ref().map(|i| json!({ "threshold": i.threshold, "owners": i.owners, "nonce": i.nonce })).unwrap_or(Value::Null);
        let plan_js = json!({ "id": plan["id"], "token": token, "wallet": w, "chainId": chain_id, "steps": js_steps, "safe": safe_js }).to_string().replace('<', "\\u003c");
        let hint = if safe.is_some() { "Connect the Safe or one of its owners.".to_string() } else { format!("Signing as {}", short(&w)) };
        body.push_str(&format!(r#"<div class="signbar"><button id="sign" class="go big">{}</button><span id="msg" class="muted" role="status" aria-live="polite">{}</span></div><script type="application/json" id="plan">{plan_js}</script>"#, if safe.is_some() { "Sign for the Safe" } else { "Sign in wallet" }, esc(&hint)));
        pg.extra_js = Some(SIGN_JS);
    }
    if !done && !failed && st.iter().any(|x| x["status"] == "pending") {
        pg.refresh = Some(6);
    }
    ok(pg.render(&body), "no-store")
}

// ---- docs: built from the API's own catalog (GET /api/v1) and MCP tools/list ----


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
    Dataset { id: "pools", name: "Liquidity pools", what: "Every DEX pool worth knowing on 40+ chains: TVL, volume, fees, measured APR, rewards (Merkl), a risk grade with reasons, wash-trading flags, earnings estimates and range simulations.", tools: &["top_pools", "search_pools", "pool_details", "compare_pools", "best_pools_for", "estimate_lp_earnings", "lp_range_sim", "chain_summary", "dex_summary"], sample_tool: "top_pools", sample_args: r#"{"chain":"base","sortBy":"fees","maxRisk":"B","limit":5}"# },
    Dataset { id: "yields", name: "Yields and rates", what: "Every way to earn on a token, ranked on the same terms: lending, vaults, staking (ETH and SOL), savings, LPs, tokenized treasuries, Pendle fixed rates and sponsored incentives, with 1, 7 and 30 day history.", tools: &["compare_yield", "lending_rates", "staking_rates", "pendle_markets", "merkl_incentives"], sample_tool: "compare_yield", sample_args: r#"{"token":"USDC","chain":"base","limit":5}"# },
    Dataset { id: "borrowing", name: "Borrowing", what: "Where any token can be borrowed against, across Aave, Compound, Spark, Euler, Fluid, Kamino, Venus and every Morpho market: max LTV, borrow APY, liquidity left. Loan health and liquidation prices.", tools: &["borrow_options", "loan_health"], sample_tool: "borrow_options", sample_args: r#"{"collateral":"cbBTC","chain":"base","limit":5}"# },
    Dataset { id: "tokens", name: "Tokens and real world assets", what: "Token addresses on every chain, prices, swap quotes, safety checks (honeypots, taxes, mint and freeze authority), and 1,500+ tokenized treasuries, funds, stocks, gold and pre-IPO tokens with issuer, chains, yield and who can buy them.", tools: &["find_token", "quote_swap", "quick_token_check", "token_safety", "rwa_tokens"], sample_tool: "rwa_tokens", sample_args: r#"{"type":"treasury","limit":5}"# },
    Dataset { id: "protocols", name: "Protocol registry", what: "160+ protocols researched for machines: official contract addresses per chain with their source, the functions to call, APIs, risks. Any contract's ABI and live reads.", tools: &["list_protocols", "get_protocol", "get_abi", "read_contract"], sample_tool: "get_protocol", sample_args: r#"{"protocol":"aave-v3","chain":"base"}"# },
    Dataset { id: "transactions", name: "Transactions", what: "Unsigned transactions for swaps, bridges, LP deposits, lending, borrowing and claims, each dry run step by step; decoding of any transaction or sign link before signing; status of any transaction.", tools: &["build_swap", "build_bridge", "build_add_liquidity", "build_lend", "build_borrow", "build_tx", "explain_tx", "tx_status"], sample_tool: "tx_status", sample_args: r#"{"chain":"ethereum","hash":"0x5c504ed432cb51138bcf09aa5e8a410dd4a1e204ef84bfed1be16dfba1b22060"}"# },
];

/// Plays the home page conversation: types each question, shows the BTB tool being used, then the live answer.
const HOME_JS: &str = r#"(()=>{const box=document.getElementById('msgs'),typing=document.getElementById('typing'),data=document.getElementById('convo');if(!box||!data)return;
const C=JSON.parse(data.textContent);if(!C.length||matchMedia('(prefers-reduced-motion: reduce)').matches)return;
const sleep=t=>new Promise(r=>setTimeout(r,t));const el=(c,t)=>{const d=document.createElement('div');d.className=c;if(t!=null)d.textContent=t;return d};
let i=0;const down=()=>box.scrollTo({top:box.scrollHeight,behavior:'smooth'});(async function loop(){for(;;){const c=C[i%C.length];if(i%C.length===0)box.innerHTML='';i++;
typing.textContent='';for(const ch of c.q){typing.textContent+=ch;await sleep(28)}await sleep(350);typing.textContent='Ask anything about DeFi…';
box.appendChild(el('msg me',c.q));down();await sleep(450);
const chip=el('toolchip');chip.innerHTML='<span class="spin on"></span>Using BTB Finance · <span class="mono"></span>';chip.querySelector('.mono').textContent=c.tool;box.appendChild(chip);down();await sleep(1300);
chip.firstChild.className='spin';chip.childNodes[1].textContent='Used BTB Finance · ';
const ai=el('msg ai','');box.appendChild(ai);const words=c.a.split(' ');for(const w of words){ai.textContent+=(ai.textContent?' ':'')+w;down();await sleep(45)}
await sleep(i%C.length===0?6000:3200)}})()})();"#;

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
    let (cov, borrow, yieldq, rwa, pools, dexes, btb) = futures::join!(
        coverage(&app),
        quick(&app, "borrow_options", args(&[("collateral", json!("ETH")), ("borrow", json!("USDC")), ("minAvailableUsd", json!(100_000)), ("limit", json!(1))])),
        quick(&app, "compare_yield", args(&[("token", json!("USDC")), ("chain", json!("base")), ("kinds", json!(["lend", "vault"])), ("minTvlUsd", json!(10_000_000)), ("limit", json!(1))])),
        quick(&app, "rwa_tokens", args(&[("query", json!("NVDA")), ("limit", json!(6))])),
        quick(&app, "top_pools", args(&[("sortBy", json!("fees")), ("maxRisk", json!("B")), ("minTvlUsd", json!(5_000_000)), ("limit", json!(1))])),
        quick(&app, "dex_summary", args(&[("minTvlUsd", json!(1_000_000))])),
        quick(&app, "btb_rewards", Map::new()),
    );
    pg.tools.extend(["borrow_options", "compare_yield", "rwa_tokens", "top_pools"]);
    let (npools, _, nprotos, nrwa, _, ntools) = cov;
    let f = |v: &Value| v.as_f64().unwrap_or(0.0);
    let ans_borrow = borrow.as_ref().and_then(|b| b["markets"].get(0).cloned()).map(|m| format!("Cheapest right now: {} on {}, {}% a year, up to {}% of your ETH's value, {} available to borrow.", s(&m, "protocol"), m["chain"].as_str().unwrap_or(""), pct_plain(f(&m["borrowApyPct"])), f(&m["maxLtvPct"]), usd(f(&m["availableToBorrowUsd"]))));
    let ans_yield = yieldq.as_ref().and_then(|y| y["markets"].get(0).cloned()).map(|m| format!("{} pays {}% a year in USDC{} with {} deposited. Want me to build the deposit?", if s(&m, "name").contains(s(&m, "protocol")) { s(&m, "name").to_string() } else { format!("{} ({})", s(&m, "name"), s(&m, "protocol")) }, pct_plain(f(&m["baseApyPct"])), if f(&m["rewardApyPct"]) > 0.0 { format!(", plus {}% in rewards", pct_plain(f(&m["rewardApyPct"]))) } else { String::new() }, usd(f(&m["tvlUsd"]))));
    let ans_rwa = rwa.as_ref().map(|r| {
        let list: Vec<String> = r["tokens"].as_array().into_iter().flatten().take(5).map(|t| format!("{} ({})", s(t, "symbol"), t["issuer"].as_str().unwrap_or("unknown issuer"))).collect();
        format!("{} versions: {}. Most are not offered to US persons; I can check who may buy each.", r["matched"], list.join(", "))
    });
    let ans_pool = pools.as_ref().and_then(|p| p["pools"].get(0).cloned()).map(|p| format!("{} on {} ({}): {} in fees in the last day on {} deposited, risk grade {}.", s(&p, "pair"), s(&p, "chain"), s(&p, "dex"), usd(f(&p["fees24hUsd"])), usd(f(&p["tvlUsd"])), s(&p, "risk")));

    // The conversation the hero plays (HOME_JS), with live answers; static without JavaScript.
    let convo: Vec<Value> = [
        ("BTB's market cap is $30K today. What does my $100 become at $1M, $10M, $100M and $1B?", "token_price", Some(cap_scenario(30_000.0, 100.0, &[(1e6, "$1 million"), (1e7, "$10 million"), (1e8, "$100 million"), (1e9, "$1 billion")]))),
        ("Where can I borrow USDC against my ETH the cheapest?", "borrow_options", ans_borrow),
        ("Where do I earn the most on my USDC on Base, safely?", "compare_yield", ans_yield),
        ("Which tokenized NVIDIA stocks exist, and who issues them?", "rwa_tokens", ans_rwa),
        ("Which big, low-risk pool earns the most fees today?", "top_pools", ans_pool),
    ]
    .into_iter()
    .filter_map(|(q, t, a)| a.map(|a| json!({ "q": q, "tool": t, "a": a })))
    .collect();
    let first = convo.first().cloned().unwrap_or(json!({ "q": "What is my wallet worth?", "tool": "wallet_overview", "a": "Send me your wallet address and I will read it across every chain." }));
    let chat = format!(
        r#"<div class="chat" aria-label="Example conversation"><div class="chatbar"><span class="dots"><i></i><i></i><i></i></span><span>Your AI</span><span class="conn"><span class="dot"></span>BTB Finance connected</span></div><div class="msgs" id="msgs"><div class="msg me">{}</div><div class="toolchip"><span class="spin"></span>Used BTB Finance · <span class="mono">{}</span></div><div class="msg ai">{}</div></div><div class="composer"><span id="typing" class="muted">Ask anything about DeFi…</span><span class="send">&#8593;</span></div></div><script type="application/json" id="convo">{}</script>"#,
        esc(first["q"].as_str().unwrap_or("")), esc(first["tool"].as_str().unwrap_or("")), esc(first["a"].as_str().unwrap_or("")),
        Value::Array(convo).to_string().replace('<', "\\u003c")
    );
    pg.extra_js = Some(HOME_JS);

    // Hero: the pitch and one clear action on the left, the live conversation on the right.
    let mut body = format!(
        r#"<section class="hero2"><div class="hero-l"><h1>Your AI, now fluent in <em>DeFi</em>.</h1>
<p class="sub">BTB gives Claude, ChatGPT and any AI app live data from {nprotos} protocols on 50+ chains and Solana. Ask in plain words. Get numbers you can check, and transactions you sign yourself.</p>
<div class="ais left" id="add"><a class="btn go big" href="{}">Add to Claude</a><a class="btn big" href="/#setup">Other AI apps</a></div>
<div class="mcpurl"><span id="mcp">{}</span><button data-copy="mcp">Copy</button></div></div>
<div class="hero-r"><div class="glow"></div>{chat}</div></section>"#,
        esc(&claude), esc(&base)
    );
    // The bento: what BTB connects, how signing stays safe, and live numbers drawn as towers.
    let dex_towers = dex_tower_items(dexes.as_ref(), 10);
    body.push_str(&format!(r#"<section class="bento">
<div class="bcard">{}<h3>One connection.<br>Everything on chain.</h3><p>Your AI talks to BTB. BTB reads {npools} pools, {nrwa} real world assets, lending markets, wallets and contracts, and hands back answers with their sources.</p>{}</div>
<div class="bcard">{}<h3>Nothing signs blind.</h3><p>Every transaction is dry run on the live chain, decoded step by step and summed up as what you pay and what you get. Only then does your wallet see it.</p>{}</div>
<div class="bcard wide"><div>{}<h3>Live numbers,<br>not guesses.</h3><p>What LPs earned on each DEX in the last day, as a yearly rate. Fake volume left out. Drawn from the same API your AI calls.</p><a class="btn" href="/dexes" style="align-self:flex-start">All DEXes</a></div><div class="isoscroll">{}</div></div></section>"#,
        chip("Connected", crate::iso::BLUE), crate::iso::hub(),
        chip("Checked", crate::iso::GREEN), crate::iso::layers(),
        chip("Live", crate::iso::ORANGE), crate::iso::towers("hometowers", &dex_towers)));
    // BTB: what it pays today (live from btb_rewards) and where it is going.
    if let Some(b) = &btb {
        let num_of = |v: &Value| v.as_str().and_then(|x| x.parse::<f64>().ok()).or_else(|| v.as_f64()).unwrap_or(0.0);
        let mut weeks: Vec<(String, f64, String)> = b["pastWeeks"].as_array().into_iter().flatten().map(|w| {
            let v = num_of(&w["potBtb"]);
            (s(w, "weekEnded").get(5..).unwrap_or("").replace('-', "/"), v, format!("{}K", (v / 1000.0).round()))
        }).collect();
        weeks.reverse();
        let pot = num_of(&b["potBtb"]);
        weeks.push(("this week".into(), pot, format!("{}K", (pot / 1000.0).round())));
        let hours = b["hoursLeft"].as_f64().unwrap_or(0.0);
        let left = if hours >= 24.0 { format!("{} days {} hours", (hours / 24.0).floor(), (hours % 24.0).floor()) } else { format!("{} hours", hours.floor()) };
        body.push_str(&format!(r#"<section class="bento" id="btb"><div class="bcard wide"><div>{}<h3>BTB pays.<br>Every week.</h3><p>Every trade in the BTB pools pays 1% into a pot. Each Friday the whole pot is shared in BTB with the wallets that earned XP that week. Nothing is minted: the pot is what trading paid.</p>
<div class="btbnow"><div><div class="k">In the pot now</div><div class="v">{} BTB</div></div><div><div class="k">Next payout</div><div class="v" style="font-size:18px">in {}</div></div></div>
<div class="goal"><div class="k" style="color:var(--gold)">Where BTB is going</div><p>BTB is built to always pay its community. As the data API grows, what it earns, data sales included, is meant to flow back to BTB.</p></div></div><div class="isoscroll">{}</div></div></section>"#,
            chip("BTB", crate::iso::RED), crate::pools::num_text((pot).round()).chars().rev().collect::<Vec<_>>().chunks(3).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join(",").chars().rev().collect::<String>(), left,
            crate::iso::towers("btbtowers", &weeks)));
    }
    // Setup: the steps on the left, the connector form on the right.
    body.push_str(&format!(r#"<section class="bento" id="setup"><div class="bcard wide"><div>{}<h3>Set up in a minute.</h3><ol class="steps2"><li>Open your AI app's connectors.</li><li>Add a custom connector named BTB Finance with this address.</li><li>Ask your first question.</li></ol><div class="ais left"><a class="btn go" href="{}">Claude</a><a class="btn" href="/docs#chatgpt">ChatGPT</a><a class="btn" href="{}">Grok Build</a><a class="btn" href="{}">VS Code</a><a class="btn" href="/docs">Others</a></div></div>
<div class="addcard"><div class="k">Settings › Connectors › Add custom connector</div><label>Name<div class="fake">BTB Finance</div></label><label>Remote MCP server URL<div class="fake mono">{}</div></label><div class="fakebtn">Add</div></div></div></section>"#,
        chip("Setup", crate::iso::MAGENTA), esc(&claude), esc(&grok), esc(&vscode), esc(&base)));
    // What people ask, each with the tool that answers it.
    let asks: &[(&str, &str)] = &[
        ("What is my wallet worth, on every chain?", "wallet_overview"),
        ("Are my LP positions still in range?", "wallet_positions"),
        ("Where do I earn the most on USDC?", "compare_yield"),
        ("Which pool earns the most fees today?", "top_pools"),
        ("Should I use a 2% or a 20% range?", "lp_range_sim"),
        ("Where can I borrow against my ETH the cheapest?", "borrow_options"),
        ("Is my Aave loan safe?", "loan_health"),
        ("Who issues BUIDL, and can I buy it?", "rwa_tokens"),
        ("Is this token a honeypot?", "token_safety"),
        ("Explain this transaction before I sign.", "explain_tx"),
        ("Swap 1 SOL to USDC.", "build_swap"),
        ("Where should I allocate my sAERO?", "aero_allocate"),
    ];
    let rows: String = asks.iter().map(|(q, t)| format!(r#"<a class="askrow" href="/try?tool={t}"><span>{}</span><span class="mono">{t}</span></a>"#, esc(q))).collect();
    body.push_str(&format!(r#"<section class="section"><h2 class="title">Ask it anything on chain.</h2><p class="lead">A few of the questions people ask. Each answer comes from one of {ntools} tools, and you can run any of them yourself.</p><div class="asks">{rows}</div></section>"#));
    // Builders.
    body.push_str(&format!(r#"<section class="bento"><div class="bcard wide"><div>{}<h3>Same data,<br>over REST.</h3><p>Every tool as JSON. Free to start. Pay per call in USDC with no account, or top up a key from your wallet.</p><div class="ais left"><a class="btn go" href="/account">Get an API key</a><a class="btn" href="/data">Datasets</a><a class="btn" href="/pricing">Pricing</a></div></div><div>{}</div></div></section>"#,
        chip("Builders", crate::iso::CYAN), code("c-home", &format!("curl -s '{base}/api/v1/pools?chain=base&sortBy=fees&limit=5'\n\ncurl -s '{base}/api/v1/dexes'"))));
    body.push_str(r#"<section class="section faq"><h2 class="title">Questions</h2>
<details><summary>Do I need an account?</summary><p>No. Add BTB to your AI and ask. Signing in with your wallet only adds an API key, higher limits and a balance for paid calls.</p></details>
<details><summary>Which AI apps work?</summary><p>Any app that supports MCP: Claude on web, desktop and mobile, ChatGPT connectors, Grok Build, VS Code, Claude Code, Gemini CLI and your own agents.</p></details>
<details><summary>Can my AI move my money?</summary><p>No. It can only prepare transactions. You open the link, see every step and what you pay and get, and sign in your own wallet, or not.</p></details>
<details><summary>Where does the data come from?</summary><p>The chains themselves, plus DefiLlama, DEX Screener, Merkl, Morpho, Pendle, Jupiter, CoinGecko and each protocol's own contracts.</p></details>
<details><summary>Is it financial advice?</summary><p>No. BTB gives your AI accurate, current data and explains the risks. Decisions stay yours.</p></details></section>"#);
    body.push_str(&format!(r#"<section class="cta">{}<h2>Add BTB to your AI.</h2><div class="ais"><a class="btn go big" href="{}">Add to Claude</a><a class="btn big" href="/try">Try it here first</a></div></section>"#, crate::iso::mark(), esc(&claude)));
    pg.render(&body)
}

/// 2807 -> "2,807".
fn thousands(n: u64) -> String {
    let d = n.to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "2026-12-06T07:28:41.584Z" -> "6 Dec, 07:28 UTC"; anything else is returned unchanged.
fn nice_time(iso: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(iso).map(|t| t.with_timezone(&chrono::Utc).format("%-d %b, %H:%M UTC").to_string()).unwrap_or_else(|_| iso.to_string())
}

/// What an investment becomes if a token's market cap grows from `cap` to each target: the plain multiple math, one line per target.
fn cap_scenario(cap: f64, invest: f64, targets: &[(f64, &str)]) -> String {
    let money = |x: f64| format!("${}", thousands(x.round().max(0.0) as u64));
    let mut lines = vec![format!("If the market cap grows from {} to:", money(cap))];
    for (t, label) in targets {
        let x = t / cap;
        lines.push(format!("{label}: {}x, so {} becomes {}", thousands(x.round() as u64), money(invest), money(invest * x)));
    }
    if let Some((t, _)) = targets.last() {
        let x = t / cap;
        lines.push(format!("At the top that is {} of profit on {}.", money(invest * x - invest), money(invest)));
    }
    lines.push("Plain math, not a prediction: it assumes your share of the supply stays the same.".to_string());
    lines.join("\n")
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
                body.push_str(&format!(r#"<div class="cols2"><div class="pad"><div class="k" style="margin-bottom:8px">Response</div>{}</div><div class="pad"><div class="k" style="margin-bottom:8px">Same call from your code</div>{}</div></div>"#, code("c-out", &pretty.chars().take(60_000).collect::<String>()), code("c-curl", &curl)));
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
    let mut body = String::from(r#"<section class="hero" style="padding:32px 16px 24px"><h1>Plans</h1><p>Start free with no sign up. Pay when you need more calls, faster wallet refreshes, or wallets kept fresh for your own users.</p></section><div class="plans">"#);
    body.push_str(r#"<div><h3 style="margin:0">Open</h3><div class="price">$0</div><ul><li>Every read tool, REST and MCP</li><li>No key, no sign up</li><li>Rate limited per IP</li><li>Wallets refreshed hourly</li></ul></div>"#);
    body.push_str(r#"<div><h3 style="margin:0">Free key</h3><div class="price">$0</div><ul><li>Higher rate limit</li><li>Usage per key</li><li>Wallets refreshed hourly</li><li>Community support</li></ul></div>"#);
    body.push_str(&format!(r#"<div class="best"><h3 style="margin:0">Pro</h3><div class="price">Per wallet</div><ul><li>Faster wallet refresh (every 15 minutes, or on demand)</li><li>Higher limits</li><li>Batch reads</li><li>Email support</li></ul>{}</div>"#, contact_link("Talk to us")));
    body.push_str(&format!(r#"<div><h3 style="margin:0">Enterprise</h3><div class="price">Contract</div><ul><li>Tracked wallets: send your users' addresses, we keep them fresh</li><li>Webhooks: balance changes, loans at risk, LPs out of range, rewards to claim</li><li>Refresh every 5 minutes, SLA</li><li>White-label widget, MCP for your own assistant</li></ul>{}</div>"#, contact_link("Contact sales")));
    body.push_str("</div>");
    body.push_str(&format!(r#"<section id="start"><div class="ph"><h2>Start in one minute</h2></div><div class="cols2"><div class="pad"><div class="k" style="margin-bottom:8px">1. No key needed</div>{}<div class="k" style="margin:16px 0 8px">2. A key: higher free limits, and a balance for paid calls</div>{}<div class="k" style="margin:16px 0 8px">3. Send it with every call</div>{}</div><div class="pad muted"><h3 style="color:#E7EBF0;margin-top:0">Good to know</h3><ul style="padding-left:16px"><li>Read data is public chain and market data; you send wallet addresses only, never names or emails.</li><li>Every wallet answer says when it was read.</li><li>Transaction tools return unsigned transactions; BTB never holds keys or funds.</li><li>Pay as you go: top up your balance with USDC at /account, or pay each call with x402 (USDC on Base, Polygon, Arbitrum or Solana), no account needed. Prices per tool: <a href="/api/v1/pricing">/api/v1/pricing</a>.</li><li>Tracked wallets, batch reads and webhooks for Pro and Enterprise are being built now: tell us what you need.</li></ul></div></div></section>"#,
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
    let mut body = String::from(r#"<section class="bar"><h1 class="sr">Status</h1></section><div class="scroll"><table><thead><tr><th>Data</th><th>State</th><th>Detail</th></tr></thead><tbody>"#);
    body.push_str(&row("Pools", if age.is_some_and(|a| a < 30) { "fresh" } else { "stale" }, format!("{pools} pools on {chains} chains, updated {} min ago", age.map(|a| a.to_string()).unwrap_or_else(|| "?".into())), age.is_some_and(|a| a < 30)));
    body.push_str(&row("Yield markets", if markets > 0 { "live" } else { "loading" }, format!("{markets} lending, vault and staking markets"), markets > 0));
    body.push_str(&row("Real world assets", if rwa_n > 0 { "live" } else { "loading" }, format!("{rwa_n} tokens, built {}", rwa.as_ref().and_then(|r| r["updatedAt"].as_str()).unwrap_or("?")), rwa_n > 0));
    body.push_str(&row("Protocol registry", "live", format!("{protocols} protocols"), true));
    body.push_str(&row("Wallets", "live", "read in full at most hourly per wallet, kept warm for wallets asked about in the last week".into(), true));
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
<div class="cols2"><section><div class="ph"><h2>API key</h2><button id="mk" class="go">Make my API key</button></div><div class="pad"><div class="mono" id="key"></div><div id="newkey" hidden style="margin-top:12px"><div class="note bad" style="margin:0 0 8px">Copy this key now: it is shown only once.</div><pre class="code" id="fullkey"></pre><button data-copy="fullkey" style="margin-top:8px">Copy</button><div class="k" style="margin:16px 0 8px">Add BTB to your AI with this key</div><div style="display:flex;flex-wrap:wrap;gap:8px"><a class="btn go" id="addc">Add to Claude</a><a class="btn" id="addg">Add to Grok Build</a><a class="btn" id="addv">Add to VS Code</a></div><div class="muted" style="font-size:12.5px;margin-top:12px">Any other AI app: use this address (it carries your key, keep it private)</div><pre class="code" id="keyurl"></pre><div class="muted" style="font-size:12.5px;margin-top:8px">Apps with an HTTP headers field: Key <span class="mono">x-api-key</span>, Value: your key.</div></div><div class="k" style="margin:16px 0 8px">Use it</div>{}</div></section>
<section><div class="ph"><h2>Top up</h2></div><div class="pad"><div id="topform"><form class="row" onsubmit="return false"><label>Amount (USDC)<input id="amt" value="10" style="width:110px"></label><label>Pay with<select id="chain"></select></label><button id="top" class="go">Top up</button></form><div class="muted" style="font-size:12px;margin-top:8px">Sends USDC from this wallet to BTB (<span class="mono" id="payto"></span>). Your balance goes up once it confirms. 1 USDC = $1 of calls.</div><div class="k" style="margin:16px 0 8px">Already sent? Paste the transaction</div><form class="row" onsubmit="return false"><input id="txh" placeholder="0x... transaction hash" style="flex:1 1 300px"><button id="claim">Credit it</button></form></div><div id="topclosed" hidden class="muted">Top-ups open once the account database is live. Meanwhile, pay per call with x402 (USDC on Base, Polygon, Arbitrum or Solana), or use the free limits.</div></div></section></div>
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

// ---- app pages: pools, DEXes, RWA. Every filter, sort, page and number comes from an API tool. ----

const PER_PAGE: usize = 50;

/// A short percent for chart labels: 1004%, 98.5%, 0.42%.
fn pct_short(x: f64) -> String {
    if x >= 100.0 { format!("{x:.0}%") } else if x >= 10.0 { format!("{x:.1}%") } else { format!("{x:.2}%") }
}

/// A small labelled pill with an isometric cube icon in the given color.
fn chip(label: &str, color: &str) -> String {
    format!(r#"<span class="chip"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="{color}" stroke-width="1.8" stroke-linejoin="round"><path d="M12 2.8 20 7.4v9.2L12 21.2 4 16.6V7.4z"/><path d="M4 7.4 12 12l8-4.6M12 12v9.2"/></svg>{}</span>"#, esc(label))
}

/// Towers for the DEX fee APR chart: the biggest DEXes by TVL with a fee APR.
fn dex_tower_items(v: Option<&Value>, n: usize) -> Vec<(String, f64, String)> {
    v.and_then(|v| v["dexes"].as_array()).into_iter().flatten()
        .filter_map(|d| d["feeAprPct"].as_f64().filter(|x| *x > 0.0).map(|x| (s(d, "dex").to_string(), x, pct_short(x))))
        .take(n).collect()
}

fn pct(v: &Value) -> String {
    match v.as_f64() {
        Some(x) if x.is_finite() => pct_short(x),
        _ => "n/a".into(),
    }
}
fn usd_v(v: &Value) -> String {
    v.as_f64().map(usd).unwrap_or_else(|| "n/a".into())
}
fn risk_badge(r: &str) -> String {
    let c = match r { "A" => "ok", "B" => "ok", "C" => "up", _ => "warn" };
    format!(r#"<span class="grade {c}">{}</span>"#, esc(r))
}
/// /pools/{chain}/{id} from a pool key "chain:id".
fn pool_href(key: &str) -> String {
    match key.split_once(':') {
        Some((c, id)) => format!("/pools/{}/{}", urlenc(c), urlenc(id)),
        None => format!("/pools/x/{}", urlenc(key)),
    }
}
fn qs(m: &[(&str, String)]) -> String {
    m.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{k}={}", urlenc(v))).collect::<Vec<_>>().join("&")
}
fn select(name: &str, cur: &str, opts: &[(String, String)]) -> String {
    let o: String = opts.iter().map(|(v, l)| format!(r#"<option value="{}"{}>{}</option>"#, esc(v), if v == cur { " selected" } else { "" }, esc(l))).collect();
    format!(r#"<select name="{name}" onchange="this.form.submit()">{o}</select>"#)
}

/// Two overlapping round token logos for a pool row (a grey circle with the first letter where a logo is unknown).
fn pair_logos(p: &Value) -> String {
    let names: Vec<&str> = s(p, "pair").split(['-', '/']).collect();
    let logos = p["tokenLogos"].as_array();
    let one = |i: usize| -> String {
        let letter = names.get(i).and_then(|n| n.chars().next()).map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into());
        let img = logos.and_then(|l| l.get(i)).and_then(|u| u.as_str()).filter(|u| u.starts_with("https://")).map(|u| format!(r#"<img src="{}" alt="" loading="lazy" onerror="this.remove()">"#, esc(u))).unwrap_or_default();
        format!(r#"<span class="tli"><em>{}</em>{img}</span>"#, esc(&letter))
    };
    format!(r#"<span class="pl">{}{}</span>"#, one(0), one(1))
}

/// A 14px logo for the chain or DEX line (nothing when unknown or it fails to load).
fn mini(url: Option<&str>) -> String {
    match url.filter(|u| u.starts_with("https://")) {
        Some(u) => format!(r#"<img class="mi" src="{}" alt="" loading="lazy" onerror="this.remove()">"#, esc(u)),
        None => String::new(),
    }
}

fn pool_rows(pools: &[Value], show_rwa: bool) -> String {
    pools.iter().map(|p| {
        let rwa = if show_rwa {
            let r = &p["rwa"];
            format!(r#"<td>{} <span class="muted">{}</span></td>"#, esc(s(r, "symbol")), esc(&[s(r, "type"), r["issuer"].as_str().unwrap_or("")].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(" · ")))
        } else { String::new() };
        let href = pool_href(s(p, "key"));
        let acts = if p["canAddOnBtb"] == true { format!(r#"<a class="btn go" href="{href}/add">Add LP</a><a class="btn" href="{href}/add#sim">Simulate</a>"#) } else { String::new() };
        let conf = match s(p, "aprConfidence") { "low" => r#" <span class="muted" title="Few days measured">*</span>"#, _ => "" };
        format!(
            r#"<tr><td><div class="pc">{}<div><a href="{}"><b>{}</b></a><div class="muted sub2" style="font-size:12px">{} {} <span class="sep">·</span> {} {}{}</div></div></div></td>{rwa}<td class="n up">{}{conf}</td><td class="n">{}</td><td class="n">{}</td><td class="n vol">{}</td><td class="n hide">{}</td><td class="n">{}</td><td class="acts">{}</td></tr>"#,
            pair_logos(p), pool_href(s(p, "key")), esc(s(p, "pair")), mini(p["chainLogo"].as_str()), esc(s(p, "chain")), mini(p["dexLogo"].as_str()), esc(&shown_dex(s(p, "dex"))),
            p["feePct"].as_f64().map(|f| format!(" · {}% fee", pct_plain(f))).unwrap_or_default(),
            pct(&p["aprPct"]), usd_v(&p["tvlUsd"]), usd_v(&p["fees24hUsd"]), usd_v(&p["volume24hUsd"]),
            p["vsHoldPct"].as_f64().map(|x| format!("{}{}%", if x > 0.0 { "+" } else { "" }, pct_plain(x))).unwrap_or_else(|| "n/a".into()),
            risk_badge(s(p, "risk")), acts
        )
    }).collect()
}

/// `/search/live?q=`: the best pools matching what is typed so far, for the header search box. Answers from the warm pool
/// snapshot, so every keystroke is a few milliseconds.
async fn search_live(State(app): State<App>, Query(qm): Q) -> Response {
    let q = q(&qm, "q").to_string();
    let reply = |v: Value| (StatusCode::OK, [("content-type", "application/json"), ("cache-control", "no-store")], v.to_string()).into_response();
    if q.is_empty() || q.len() > 60 {
        return reply(json!({ "pools": [], "total": 0 }));
    }
    let r = api_uncounted(&app, "search_pools", args(&[("query", json!(q)), ("limit", json!(50))])).await;
    match r {
        Ok(v) => {
            // Names that start with what was typed come first, then names that contain it, then the rest; biggest pools first within each.
            let ql = q.to_lowercase();
            let mut all: Vec<Value> = v["pools"].as_array().cloned().unwrap_or_default();
            let rank = |p: &Value| -> u8 {
                let pair = s(p, "pair").to_lowercase();
                if pair.split(['-', '/']).any(|t| t.trim_start_matches(|c: char| !c.is_alphanumeric()).starts_with(&ql)) { 0 } else if pair.contains(&ql) { 1 } else { 2 }
            };
            all.sort_by_key(|p| rank(p));
            let pools: Vec<Value> = all.iter().take(8).map(|p| json!({
                "pair": p["pair"], "chain": p["chain"], "dex": p["dex"], "tvl": usd_v(&p["tvlUsd"]), "apr": pct(&p["aprPct"]), "href": pool_href(s(p, "key")), "logos": p["tokenLogos"], "risk": p["risk"],
            })).collect();
            reply(json!({ "pools": pools, "total": v["matches"] }))
        }
        Err(e) => reply(json!({ "pools": [], "total": 0, "error": e })),
    }
}

async fn pools_page(State(app): State<App>, Query(qm): Q) -> Response {
    let mut pg = Page::new("Pools", "pools", None);
    let g = |k: &str| qm.get(k).map(|v| v.trim().to_string()).unwrap_or_default();
    let (chain, dex, query, sort, risk, stable, rwa, min) = (g("chain"), g("dex"), g("q"), g("sort"), g("risk"), g("stable") == "1", g("rwa") == "1", g("min"));
    let sort = if sort.is_empty() { "fees".to_string() } else { sort };
    let page: usize = g("page").parse().unwrap_or(1).max(1);
    let min_tvl: f64 = min.parse().unwrap_or(100_000.0);
    let mut a = args(&[("sortBy", json!(sort)), ("limit", json!(PER_PAGE)), ("offset", json!((page - 1) * PER_PAGE)), ("minTvlUsd", json!(min_tvl))]);
    for (k, v) in [("chain", &chain), ("dex", &dex), ("query", &query), ("maxRisk", &risk)] {
        if !v.is_empty() { a.insert(k.into(), json!(v)); }
    }
    if stable { a.insert("stableOnly".into(), json!(true)); }
    if rwa { a.insert("rwaOnly".into(), json!(true)); }
    let (list, chains, dexes) = futures::join!(
        api(&app, "top_pools", a),
        api_uncounted(&app, "chain_summary", Map::new()),
        api_uncounted(&app, "dex_summary", args(&[("minTvlUsd", json!(100_000))])),
    );
    pg.tools.extend(["top_pools", "chain_summary", "dex_summary"]);
    let mut chain_opts = vec![(String::new(), "All chains".to_string())];
    chain_opts.extend(chains.as_ref().ok().and_then(|c| c["chains"].as_array().cloned()).unwrap_or_default().iter().map(|c| (s(c, "chain").to_string(), format!("{} ({})", s(c, "chain"), c["all"]["pools"]))));
    let mut dex_opts = vec![(String::new(), "All DEXes".to_string())];
    dex_opts.extend(dexes.as_ref().ok().and_then(|d| d["dexes"].as_array().cloned()).unwrap_or_default().iter().take(40).map(|d| (s(d, "dex").to_string(), format!("{} ({})", shown_dex(s(d, "dex")), d["pools"]))));
    let sorts: Vec<(String, String)> = [("fees", "Fees, 24h"), ("apr", "APR"), ("tvl", "TVL"), ("volume", "Volume, 24h")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    let risks: Vec<(String, String)> = [("", "Any risk"), ("A", "A only"), ("B", "B or better"), ("C", "C or better"), ("D", "D or better")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    let mins: Vec<(String, String)> = [("100000", "TVL $100K+"), ("1000000", "TVL $1M+"), ("10000000", "TVL $10M+"), ("10000", "TVL $10K+"), ("0", "Any TVL")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    let min_cur = if min.is_empty() { "100000".to_string() } else { min.clone() };
    let mut body = format!(
        r#"<section class="bar"><h1 class="sr">{}</h1>
<form class="filters" action="/pools" method="get"><input type="hidden" name="q" value="{}">{}{}{}{}{}<label class="chk" title="Stable pairs only"><input type="checkbox" name="stable" value="1"{} onchange="this.form.submit()">Stable</label><label class="chk" title="Real world assets only"><input type="checkbox" name="rwa" value="1"{} onchange="this.form.submit()">RWA</label></form></section>"#,
        if rwa { "Real world asset pools" } else { "Pools" },
        esc(&query), picker::field("chain", &chain, &chain_opts, "Chain"), picker::field("dex", &dex, &dex_opts, "DEX"), select("sort", &sort, &sorts), select("risk", &risk, &risks), select("min", &min_cur, &mins),
        if stable { " checked" } else { "" }, if rwa { " checked" } else { "" }
    );
    body.insert_str(0, picker::STYLE);
    body.push_str(picker::sheet());
    pg.extra_js = Some(picker::JS);
    match list {
        Err(e) => body.push_str(&note(&e, true)),
        Ok(v) => {
            let total = v["total"].as_u64().unwrap_or(0) as usize;
            let pools = v["pools"].as_array().cloned().unwrap_or_default();
            let from = (page - 1) * PER_PAGE;
            body.push_str(&format!(
                r#"<section class="panel"><div class="ph"><h2>{} pools</h2><span class="muted" style="font-size:12px">{} to {} · updated {}</span></div><div class="scroll"><table class="pools"><thead><tr><th>Pool</th>{}<th class="n">APR</th><th class="n">TVL</th><th class="n">Fees 24h</th><th class="n vol">Volume 24h</th><th class="n hide">vs hold</th><th class="n">Risk</th><th></th></tr></thead><tbody>{}</tbody></table></div></section>"#,
                thousands(total as u64), if total == 0 { 0 } else { from + 1 }, from + pools.len(), esc(&nice_time(s(&v, "updatedAt"))),
                if rwa { "<th>Asset</th>" } else { "" },
                if pools.is_empty() { r#"<tr><td colspan="8" class="muted">No pools match. Try fewer filters.</td></tr>"#.to_string() } else { pool_rows(&pools, rwa) }
            ));
            let base = [("q", query.clone()), ("chain", chain.clone()), ("dex", dex.clone()), ("sort", sort.clone()), ("risk", risk.clone()), ("min", min.clone()), ("stable", if stable { "1".into() } else { String::new() }), ("rwa", if rwa { "1".into() } else { String::new() })];
            let link = |p: usize, label: &str| { let mut m = base.to_vec(); m.push(("page", p.to_string())); format!(r#"<a class="btn" href="/pools?{}">{label}</a>"#, qs(&m)) };
            let pages = total.div_ceil(PER_PAGE);
            if pages > 1 {
                body.push_str(&format!(r#"<div class="pager">{}<span class="muted">Page {page} of {pages}</span>{}</div>"#, if page > 1 { link(page - 1, "Previous") } else { String::new() }, if page < pages { link(page + 1, "Next") } else { String::new() }));
            }
            if let Some(n) = v["note"].as_str() { body.push_str(&note(n, false)); }
            body.push_str(r#"<p class="muted" style="font-size:12.5px">APR is the measured return of a ±5% range where available, else base plus rewards. * marks APRs from few days of data. "vs hold" is what a ±5% range made against just holding both tokens.</p>"#);
        }
    }
    ok(pg.render(&body), "public, max-age=60")
}

async fn pool_page(State(app): State<App>, Path((chain, id)): Path<(String, String)>, Query(qm): Q) -> Response {
    let title: String;
    let mut pg = Page::new("Pool", "pools", None);
    let key = format!("{chain}:{id}");
    let amt: f64 = qm.get("amount").and_then(|a| a.parse().ok()).filter(|a: &f64| *a > 0.0).unwrap_or(1000.0);
    let (d, sim, link) = futures::join!(
        api(&app, "pool_details", args(&[("pool", json!(key))])),
        api_uncounted(&app, "lp_range_sim", args(&[("pool", json!(key)), ("amountUsd", json!(amt))])),
        api_uncounted(&app, "add_liquidity_link", args(&[("pool", json!(key)), ("amountUsd", json!(amt))])),
    );
    pg.tools.extend(["pool_details", "lp_range_sim", "add_liquidity_link"]);
    let d = match d {
        Ok(d) => d,
        Err(e) => return ok(pg.render(&format!(r#"<section class="bar"><h1>Pool not found</h1></section>{}<a class="btn" href="/pools">All pools</a>"#, note(&e, true))), "no-store"),
    };
    title = format!("{} on {}", s(&d, "pair"), s(&d, "chain"));
    let add = if link.as_ref().ok().map(|l| l["canAddOnBtb"] == true).unwrap_or(false) { format!("/pools/{}/{}/add", urlenc(&chain), urlenc(&id)) } else { link.as_ref().ok().and_then(|l| l["link"].as_str().map(String::from)).unwrap_or_else(|| s(&d, "link").to_string()) };
    let mut body = format!(
        r#"<section class="bar"><a class="muted" href="/pools">&larr; All pools</a><h1>{} {}</h1><span class="muted">{} · {} fee · pool <span class="mono">{}</span></span><div class="ais left" style="margin-top:8px"><a class="btn go" href="{}">Add liquidity</a><a class="btn" href="/try?tool=pool_details&amp;args={}">Same data as JSON</a></div></section>
<div class="strip"><div><div class="k">APR</div><div class="v up">{}</div><div class="muted" style="font-size:12px">{}</div></div><div><div class="k">TVL</div><div class="v">{}</div></div><div><div class="k">Fees, 24h</div><div class="v">{}</div><div class="muted" style="font-size:12px">on {} volume</div></div><div><div class="k">Risk grade</div><div class="v">{}</div><div class="muted" style="font-size:12px">score {}</div></div></div>"#,
        esc(&title), risk_badge(s(&d, "risk")), esc(&shown_dex(s(&d, "dex"))), d["feePct"].as_f64().map(|f| format!("{}%", pct_plain(f))).unwrap_or_else(|| "n/a".into()), esc(&short(s(&d, "poolAddressOrId"))),
        esc(&add), esc(&urlenc(&json!({ "pool": key }).to_string())),
        pct(&d["aprPct"]), esc(s(&d, "aprKind")), usd_v(&d["tvlUsd"]), usd_v(&d["fees24hUsd"]), usd_v(&d["volume24hUsd"]), esc(s(&d, "risk")), d["riskScore"]
    );
    pg.title = &title;
    let mut facts = vec![
        ("Base APR (fees)", pct(&d["baseAprPct"])), ("Reward APR", pct(&d["rewardAprPct"])),
        ("Days measured", d["measuredDays"].as_f64().map(|x| format!("{x}")).unwrap_or_else(|| "n/a".into())),
        ("Time in a ±5% range", pct(&d["inRangePct"])), ("Result against holding", pct(&d["vsHoldPct"])),
        ("APR confidence", s(&d, "aprConfidence").to_string()), ("Stable pair", if d["stablePair"] == true { "yes".into() } else { "no".into() }),
    ];
    if let Some(c) = d["apyChange1dPct"].as_f64() { facts.push(("APR change, 1 day", format!("{}%", pct_plain(c)))); }
    let facts: String = facts.iter().map(|(k, v)| format!(r#"<tr><td class="muted">{k}</td><td class="n">{}</td></tr>"#, esc(v))).collect();
    let reasons: String = d["riskReasons"].as_array().into_iter().flatten().filter_map(|r| r.as_str()).map(|r| format!("<li>{}</li>", esc(r))).collect();
    let tokens: String = d["tokens"].as_array().into_iter().flatten().map(|t| format!(r#"<tr><td><b>{}</b><div class="mono muted" style="font-size:11.5px;white-space:normal;overflow-wrap:anywhere">{}</div></td><td class="wrap muted">{}</td></tr>"#, esc(s(t, "symbol")), esc(s(t, "address")), esc(&t["safety"]["score"].as_f64().map(|x| format!("Safety score {x}")).unwrap_or_else(|| s(&t["safety"], "note").to_string())))).collect();
    body.push_str(&format!(r#"<div class="cols2"><div><div class="ph"><h2>Numbers</h2></div><div class="scroll"><table><tbody>{facts}</tbody></table></div>{}</div><div><div class="ph"><h2>Why this risk grade</h2></div><div class="pad"><ul style="margin:0;padding-left:16px;color:var(--soft)">{}</ul></div><div class="ph"><h2>Tokens</h2></div><div class="scroll"><table><tbody>{tokens}</tbody></table></div></div></div>"#,
        d["aprNote"].as_str().map(|n| format!(r#"<div class="pad">{}</div>"#, note(n, true))).unwrap_or_default(),
        if reasons.is_empty() { "<li>No deductions.</li>".into() } else { reasons }));
    // Range simulation from lp_range_sim.
    if let Ok(sv) = &sim {
        let rows: String = sv["ranges"].as_array().into_iter().flatten().map(|r| format!(
            r#"<tr><td><b>{}</b></td><td class="n up">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n {}">{}</td></tr>"#,
            esc(s(r, "range")), pct(&r["feeAprPct"]), pct(&r["timeInRangePct"]), usd_v(&r["feesUsd"]), r["expectedRebalances"].as_f64().map(|x| format!("{x}")).unwrap_or_default(), pct(&r["impermanentLossAtTypicalMovePct"]),
            if r["netVsHoldUsd"].as_f64().unwrap_or(0.0) >= 0.0 { "ok" } else { "warn" }, usd_v(&r["netVsHoldUsd"])
        )).collect();
        let items: Vec<(String, f64, String)> = sv["ranges"].as_array().into_iter().flatten().filter_map(|r| r["feeAprPct"].as_f64().map(|x| (s(r, "range").to_string(), x, pct_short(x)))).collect();
        let t = crate::iso::towers("rangetowers", &items);
        if !t.is_empty() {
            body.push_str(&format!(r#"<div class="bcard flat">{}<div class="isoscroll narrow">{t}</div></div>"#, chip("Fee APR by range width", crate::iso::CYAN)));
        }
        body.push_str(&format!(
            r#"<section class="panel"><div class="ph"><h2>Which range? {} for {} days</h2><form action="" method="get" class="row"><input name="amount" value="{amt}" style="width:110px" inputmode="decimal"><button>Simulate</button></form></div><div class="scroll"><table><thead><tr><th>Range</th><th class="n">Fee APR</th><th class="n">Time in range</th><th class="n">Fees</th><th class="n">Rebalances</th><th class="n">Loss at a typical move</th><th class="n">Net vs hold</th></tr></thead><tbody>{rows}</tbody></table></div><div class="pad muted" style="font-size:12.5px">Volatility {}% a day ({}). APR anchored on {}.</div></section>"#,
            usd(amt), sv["days"], sv["dailyVolatilityPct"], esc(s(sv, "volatilitySource")), esc(s(sv, "aprAnchor"))
        ));
    }
    body.push_str(&format!(r#"<div class="note">Ask your AI: <span class="mono">"Is {} on {} a good place for $1,000?"</span> It reads the same data.</div>"#, esc(s(&d, "pair")), esc(s(&d, "chain"))));
    ok(pg.render(&body), "public, max-age=60")
}

async fn dexes_page(State(app): State<App>, Query(qm): Q) -> Response {
    let mut pg = Page::new("APR per DEX", "dexes", None);
    let chain = qm.get("chain").cloned().unwrap_or_default();
    let mut a = args(&[("minTvlUsd", json!(10_000))]);
    if !chain.is_empty() { a.insert("chain".into(), json!(chain)); }
    let (v, chains) = futures::join!(api(&app, "dex_summary", a), api_uncounted(&app, "chain_summary", Map::new()));
    pg.tools.extend(["dex_summary", "chain_summary"]);
    let mut chain_opts = vec![(String::new(), "All chains".to_string())];
    chain_opts.extend(chains.as_ref().ok().and_then(|c| c["chains"].as_array().cloned()).unwrap_or_default().iter().map(|c| (s(c, "chain").to_string(), s(c, "chain").to_string())));
    let mut body = format!(r#"<section class="bar"><h1 class="sr">APR per DEX</h1><form class="filters" action="/dexes" method="get">{}</form></section>"#, select("chain", &chain, &chain_opts));
    match v {
        Err(e) => body.push_str(&note(&e, true)),
        Ok(v) => {
            let t = crate::iso::towers("dextowers", &dex_tower_items(Some(&v), 12));
            if !t.is_empty() {
                body.push_str(&format!(r#"<div class="bcard flat">{}<div class="isoscroll">{t}</div></div>"#, chip("Fee APR, biggest DEXes by TVL", crate::iso::ORANGE)));
            }
            let rows: String = v["dexes"].as_array().into_iter().flatten().map(|d| {
                let top = &d["topPool"];
                let dexq = format!("/pools?{}", qs(&[("dex", s(d, "dex").to_string()), ("chain", chain.clone())]));
                format!(r#"<tr><td><a href="{}"><b>{}</b></a><div class="muted" style="font-size:12px">{}</div></td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n up">{}</td><td class="n">{}</td><td class="hide">{}</td></tr>"#,
                    esc(&dexq), esc(&shown_dex(s(d, "dex"))), esc(&d["chains"].as_array().into_iter().flatten().filter_map(|c| c.as_str()).collect::<Vec<_>>().join(", ")),
                    d["pools"], usd_v(&d["tvlUsd"]), usd_v(&d["fees24hUsd"]), pct(&d["feeAprPct"]), pct(&d["medianAprPct"]),
                    if top.is_object() { format!(r#"<a href="{}">{}</a> <span class="muted">{}</span>"#, pool_href(s(top, "key")), esc(s(top, "pair")), usd_v(&top["fees24hUsd"])) } else { String::new() })
            }).collect();
            body.push_str(&format!(r#"<section class="panel"><div class="ph"><h2>{} DEXes</h2><span class="muted" style="font-size:12px">updated {}</span></div><div class="scroll"><table><thead><tr><th>DEX</th><th class="n">Pools</th><th class="n">TVL</th><th class="n">Fees 24h</th><th class="n">Fee APR</th><th class="n">Median APR</th><th class="hide">Top pool by fees</th></tr></thead><tbody>{rows}</tbody></table></div></section>"#, v["count"], esc(&nice_time(s(&v, "updatedAt")))));
            for n in v["notes"].as_array().into_iter().flatten().filter_map(|n| n.as_str()) {
                body.push_str(&format!(r#"<p class="muted" style="font-size:12.5px">{}</p>"#, esc(n)));
            }
        }
    }
    ok(pg.render(&body), "public, max-age=120")
}

async fn rwa_page(State(app): State<App>, Query(qm): Q) -> Response {
    let mut pg = Page::new("Real world assets", "rwa", None);
    let g = |k: &str| qm.get(k).map(|v| v.trim().to_string()).unwrap_or_default();
    let (kind, chain, query) = (g("type"), g("chain"), g("q"));
    let mut a = args(&[("limit", json!(100))]);
    for (k, v) in [("type", &kind), ("chain", &chain), ("query", &query)] {
        if !v.is_empty() { a.insert(k.into(), json!(v)); }
    }
    let (v, pools) = futures::join!(
        api(&app, "rwa_tokens", a),
        api_uncounted(&app, "top_pools", args(&[("rwaOnly", json!(true)), ("sortBy", json!("tvl")), ("minTvlUsd", json!(50_000)), ("limit", json!(10))])),
    );
    pg.tools.extend(["rwa_tokens", "top_pools"]);
    let types: Vec<(String, String)> = std::iter::once((String::new(), "All types".to_string())).chain(v.as_ref().ok().and_then(|v| v["byType"].as_array().cloned()).unwrap_or_default().iter().map(|t| (s(t, "type").to_string(), format!("{} ({})", s(t, "type"), t["tokens"])))).collect();
    let mut body = format!(r#"<section class="bar"><h1 class="sr">Real world assets</h1><form class="filters" action="/rwa" method="get"><input name="q" value="{}" placeholder="NVDA, BUIDL, PAXG" style="flex:1 1 220px">{}<input name="chain" value="{}" placeholder="Chain, e.g. ethereum" style="width:180px"><button class="go">Search</button><a class="btn" href="/pools?rwa=1">RWA pools</a></form></section>"#, esc(&query), select("type", &kind, &types), esc(&chain));
    match v {
        Err(e) => body.push_str(&note(&e, true)),
        Ok(v) => {
            let by: String = v["byType"].as_array().into_iter().flatten().take(8).map(|t| format!(r#"<div><div class="k">{}</div><div class="v" style="font-size:18px">{}</div><div class="muted" style="font-size:12px">{} tokens</div></div>"#, esc(s(t, "type")), usd_v(&t["marketCapUsd"]), t["tokens"])).collect();
            let items: Vec<(String, f64, String)> = v["byType"].as_array().into_iter().flatten().filter_map(|t| t["marketCapUsd"].as_f64().filter(|x| *x > 0.0).map(|x| (s(t, "type").replace('-', " "), x, usd(x)))).collect();
            let t = crate::iso::towers("rwatowers", &items);
            if !t.is_empty() {
                body.push_str(&format!(r#"<div class="bcard flat">{}<div class="isoscroll">{t}</div></div>"#, chip("Market cap by type", crate::iso::VIOLET)));
            }
            body.push_str(&format!(r#"<div class="strip">{by}</div>"#));
            let rows: String = v["tokens"].as_array().into_iter().flatten().map(|t| format!(
                r#"<tr><td><b>{}</b><div class="muted" style="font-size:12px">{}</div></td><td>{}</td><td>{}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td><td class="wrap muted hide" style="max-width:260px;font-size:12.5px">{}</td></tr>"#,
                esc(s(t, "symbol")), esc(s(t, "name")), esc(&t["types"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")), esc(t["issuer"].as_str().unwrap_or("unknown")),
                usd_v(&t["priceUsd"]), usd_v(&t["marketCapUsdAllChains"]), pct(&t["yieldFromPrice30dPct"]), esc(s(&t["access"], "usPersons"))
            )).collect();
            body.push_str(&format!(r#"<section class="panel"><div class="ph"><h2>{} tokens</h2><span class="muted" style="font-size:12px">showing the largest {} · {} total market cap</span></div><div class="scroll"><table><thead><tr><th>Token</th><th>Type</th><th>Issuer</th><th class="n">Price</th><th class="n">Market cap</th><th class="n">Yield, 30d</th><th class="hide">US persons</th></tr></thead><tbody>{rows}</tbody></table></div></section>"#, v["matched"], v["returned"], usd_v(&v["totalMarketCapUsd"])));
        }
    }
    if let Ok(p) = pools {
        let list = p["pools"].as_array().cloned().unwrap_or_default();
        if !list.is_empty() {
            body.push_str(&format!(r#"<section class="panel"><div class="ph"><h2>Biggest RWA pools</h2><a href="/pools?rwa=1" style="font-size:12px">All {} RWA pools</a></div><div class="scroll"><table class="pools"><thead><tr><th>Pool</th><th>Asset</th><th class="n">APR</th><th class="n">TVL</th><th class="n">Fees 24h</th><th class="n vol">Volume 24h</th><th class="n hide">vs hold</th><th class="n">Risk</th><th></th></tr></thead><tbody>{}</tbody></table></div></section>"#, p["total"], pool_rows(&list, true)));
        }
    }
    ok(pg.render(&body), "public, max-age=300")
}

#[cfg(test)]
mod scenario_tests {
    #[test]
    fn market_cap_scenario_math() {
        let t = super::cap_scenario(30_000.0, 100.0, &[(1e6, "$1 million"), (1e9, "$1 billion")]);
        assert!(t.contains("$1 million: 33x, so $100 becomes $3,333"), "{t}");
        assert!(t.contains("$1 billion: 33,333x, so $100 becomes $3,333,333"), "{t}");
        assert!(t.contains("$3,333,233 of profit"), "{t}");
    }
}
