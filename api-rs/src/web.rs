//! The BTB web app: plain HTML pages served by this server, in the "BTB Terminal" style (dense tables, keyboard first).
//!
//! Every page is built only from BTB API tools, the same ones agents call over /api/mcp and /api/v1: tools written in
//! Rust run here, the rest are asked of the TypeScript connector, exactly as /api/mcp does. Pages hold no logic of
//! their own; anything a page needs is a tool first. The footer of each page names the tools it used.
//! JavaScript: one small script for wallet connect and keyboard shortcuts, and the signing script on /sign.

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
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

type Q = Query<HashMap<String, String>>;

pub fn routes(r: Router<App>) -> Router<App> {
    // The root is also the MCP address (mcp.btb.finance): MCP clients POST to it, browsers GET the home page.
    r.route("/", get(root_get).post(crate::mcp))
        .route("/go", get(go))
        .route("/portfolio", get(portfolio_form))
        .route("/portfolio/{wallet}", get(portfolio))
        .route("/pools", get(pools))
        .route("/pool/{chain}/{pool}", get(pool))
        .route("/pool/{chain}/{pool}/add", get(pool_add))
        .route("/protocols", get(protocols))
        .route("/protocol/{slug}", get(protocol))
        .route("/call", get(call))
        .route("/swap", get(swap))
        .route("/lend", get(lend))
        .route("/launch", get(launch))
        .route("/btb", get(btb))
        .route("/docs", get(docs))
        .route("/sign", get(|| async { page_only(sign_redirect()) }))
        .route("/sign/{token}", get(sign))
        // Old addresses from the first version keep working.
        .route("/w", get(|| async { redirect("/portfolio") }))
        .route("/w/{wallet}", get(|Path(w): Path<String>| async move { redirect(&format!("/portfolio/{w}")) }))
        .route("/s", get(|| async { page_only(sign_redirect()) }))
        .route("/s/{token}", get(|Path(t): Path<String>| async move { redirect(&format!("/sign/{t}")) }))
        .route("/p/{chain}/{pool}", get(|Path((c, p)): Path<(String, String)>| async move { redirect(&format!("/pool/{c}/{p}")) }))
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
        let Some(snap) = crate::snapshot_now(app).await else { return Err("BTB is starting up. Try again in a few seconds.".into()) };
        let ctx = tools::Ctx { snap: &snap, http: &app.http, convex: &app.convex, index: &app.index, rates: &app.rates, catalog: &app.catalog, tokens: &app.tokens, signed: &app.signed };
        return tools::call(tool, &args, &ctx).await.map_err(|e| e.0.trim_start_matches("Input validation error: ").to_string());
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
fn qv(qm: &HashMap<String, String>, k: &str) -> Value {
    let s = q(qm, k);
    if s.is_empty() { Value::Null } else { json!(s) }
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

/// A built transaction's sign page here when this server can open its link, else the link itself.
fn sign_target(built: &Value) -> Option<String> {
    let link = built["signLink"].as_str()?;
    Some(match (signlink::open(link), link.split_once('#')) {
        (signlink::Opened::Ok(_), Some((_, t))) => format!("/sign/{t}"),
        _ => link.to_string(),
    })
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
fn num(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0.0)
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
fn pct(v: &Value) -> String {
    match v.as_f64() {
        Some(x) if x.abs() >= 1000.0 => format!("{x:.0}%"),
        Some(x) => format!("{x:.2}%"),
        None => "n/a".into(),
    }
}
fn short(w: &str) -> String {
    if w.len() > 12 { format!("{}...{}", &w[..6], &w[w.len() - 4..]) } else { w.to_string() }
}
fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

// ---- layout ----

const CSS: &str = r#"
*{box-sizing:border-box}
body{margin:0;background:#0D1014;color:#E7EBF0;font-family:"IBM Plex Sans",system-ui,sans-serif;font-size:13px;line-height:1.45}
a{color:#7AB8FF;text-decoration:none}a:hover{color:#B5D6FF;text-decoration:underline}
.mono,td.n,th.n,input,select,textarea{font-family:"JetBrains Mono",ui-monospace,monospace}
header{border-bottom:1px solid #232A33;padding:0 16px;display:flex;flex-wrap:wrap;align-items:center;gap:10px 24px;min-height:48px}
.brand{font-family:"JetBrains Mono",monospace;font-weight:700;font-size:15px;color:#F5B841;letter-spacing:.04em}
nav{display:flex;flex-wrap:wrap;gap:4px 18px;align-items:center}
nav a.on{color:#E7EBF0}
.cmd{flex:1 1 260px;display:flex;min-width:220px}
input,select,textarea{height:32px;background:#141920;border:1px solid #2E3742;border-radius:4px;color:#E7EBF0;padding:0 10px;font-size:12px;min-width:0}
textarea{height:auto;padding:8px 10px}
input:focus,select:focus{outline:1px solid #F5B841;border-color:#F5B841}
button,.btn{height:32px;padding:0 14px;background:#1E252E;color:#E7EBF0;border:1px solid #2E3742;border-radius:4px;font-family:inherit;font-size:13px;cursor:pointer;display:inline-flex;align-items:center;gap:6px;white-space:nowrap}
button.go,.btn.go{background:#F5B841;color:#14110A;border:0;font-weight:600}
.btn:hover{text-decoration:none;color:#E7EBF0;border-color:#F5B841}
kbd{font-family:"JetBrains Mono",monospace;font-size:11px;color:#E7EBF0;background:#1E252E;border:1px solid #2E3742;border-radius:3px;padding:1px 5px}
main{flex:1}
.bar{padding:14px 16px;border-bottom:1px solid #232A33;display:flex;flex-direction:column;gap:10px}
h1{margin:0;font-size:18px;font-weight:600}
h2{margin:0;font-size:13px;font-weight:600}
.muted{color:#98A2AF}
.strip{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:1px;background:#232A33;border-bottom:1px solid #232A33}
.strip>div{background:#0D1014;padding:12px 16px;min-width:0}
.k{color:#98A2AF;font-size:11px;text-transform:uppercase;letter-spacing:.06em}
.v{font-family:"JetBrains Mono",monospace;font-size:22px;font-weight:500}
.cols{display:grid;grid-template-columns:minmax(0,1.5fr) minmax(0,1fr) minmax(0,.9fr);gap:1px;background:#232A33}
.cols2{display:grid;grid-template-columns:minmax(0,1.6fr) minmax(0,1fr);gap:1px;background:#232A33}
.cols>*,.cols2>*{background:#0D1014;min-width:0}
.ph{display:flex;justify-content:space-between;align-items:center;gap:10px;padding:10px 16px;border-bottom:1px solid #232A33}
.pad{padding:10px 16px}
.scroll{overflow-x:auto}
table{border-collapse:collapse;width:100%}
th,td{padding:7px 10px;border-bottom:1px solid #1D232B;white-space:nowrap;text-align:left}
td.wrap{white-space:normal}
th{font-weight:500;color:#98A2AF;font-size:11px;text-transform:uppercase;letter-spacing:.06em}
td.n,th.n{text-align:right}
tr:hover td,tr.sel td{background:#1A2029}
tr.sel td:first-child{box-shadow:inset 2px 0 0 #F5B841}
.up{color:#F5B841}.warn{color:#FF9F5A}.ok{color:#7AB8FF}
.note{border:1px solid #2E3742;border-radius:4px;padding:10px 12px;margin:10px 16px;color:#C9D1DA}
.note.bad{border-color:#FF9F5A;color:#FFC59A}
form.row{display:flex;flex-wrap:wrap;gap:8px;align-items:flex-end}
form.row label{display:flex;flex-direction:column;gap:4px;font-size:11px;color:#98A2AF;text-transform:uppercase;letter-spacing:.06em}
.fn{border-bottom:1px solid #1D232B;padding:10px 16px}
.fn summary{cursor:pointer;font-family:"JetBrains Mono",monospace;font-size:12px}
footer{border-top:1px solid #232A33;padding:6px 16px;display:flex;flex-wrap:wrap;gap:4px 20px;font-family:"JetBrains Mono",monospace;font-size:11px;color:#98A2AF}
.vh{position:absolute;left:-9999px}
@media (max-width:900px){.cols,.cols2{grid-template-columns:minmax(0,1fr)}.strip{grid-template-columns:repeat(2,minmax(0,1fr))}.hide{display:none}}
"#;

/// Wallet connect (sets the btb_wallet cookie the server reads) and keyboard shortcuts: / search, g then a key to go,
/// j and k to move through rows, Enter to open one.
const SITE_JS: &str = r#"(()=>{const b=document.getElementById('connect');if(b)b.addEventListener('click',async()=>{if(b.dataset.w){document.cookie='btb_wallet=;path=/;max-age=0';location.reload();return}const e=window.ethereum;if(!e){location.href='/portfolio';return}try{const[a]=await e.request({method:'eth_requestAccounts'});if(a){document.cookie='btb_wallet='+a.toLowerCase()+';path=/;max-age=2592000;samesite=lax';location.reload()}}catch(_){}});
const go={h:'/',p:'/portfolio',l:'/pools',o:'/protocols',s:'/swap',d:'/lend',n:'/launch',b:'/btb',a:'/docs'};let g=0,i=-1;const rows=()=>[...document.querySelectorAll('tr[data-href]')];
document.addEventListener('keydown',ev=>{const t=ev.target;if(ev.metaKey||ev.ctrlKey||ev.altKey||(t&&/INPUT|TEXTAREA|SELECT/.test(t.tagName)))return;const k=ev.key;
if(g){g=0;if(go[k]){location.href=go[k];ev.preventDefault()}return}
if(k==='g'){g=1;setTimeout(()=>g=0,1200);return}
if(k==='/'){const c=document.getElementById('cmd');if(c){c.focus();ev.preventDefault()}return}
if(k==='j'||k==='k'){const r=rows();if(!r.length)return;if(i>=0&&r[i])r[i].classList.remove('sel');i=Math.max(0,Math.min(r.length-1,i+(k==='j'?1:-1)));r[i].classList.add('sel');r[i].scrollIntoView({block:'nearest'});ev.preventDefault();return}
if(k==='Enter'){const r=rows();if(i>=0&&r[i])location.href=r[i].dataset.href}});
document.querySelectorAll('tr[data-href]').forEach(r=>r.addEventListener('click',e=>{if(!e.target.closest('a,button,input'))location.href=r.dataset.href}))})();"#;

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
        let link = |href: &str, label: &str, key: &str, id: &str| {
            format!(r#"<a href="{href}"{}>{label} <kbd>g {key}</kbd></a>"#, if self.nav == id { r#" class="on""# } else { "" })
        };
        let nav = [
            link("/", "Home", "h", "home"),
            link("/portfolio", "Portfolio", "p", "portfolio"),
            link("/pools", "Pools", "l", "pools"),
            link("/protocols", "Protocols", "o", "protocols"),
            link("/swap", "Swap", "s", "swap"),
            link("/lend", "Lend", "d", "lend"),
            link("/launch", "Launch", "n", "launch"),
            link("/btb", "BTB", "b", "btb"),
            link("/docs", "Docs", "a", "docs"),
        ]
        .join("");
        let connect = match self.wallet {
            Some(w) => format!(r#"<button id="connect" data-w="1" title="Disconnect">{}</button>"#, esc(&short(w))),
            None => r#"<button id="connect" class="go">Connect wallet</button>"#.to_string(),
        };
        let refresh = self.refresh.map(|s| format!(r#"<meta http-equiv="refresh" content="{s}">"#)).unwrap_or_default();
        let tools = if self.tools.is_empty() { "none".to_string() } else { self.tools.join(", ") };
        let extra = self.extra_js.map(|j| format!("<script>{j}</script>")).unwrap_or_default();
        format!(
            r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">{refresh}<title>{} | BTB</title><link rel="preconnect" href="https://fonts.gstatic.com" crossorigin><link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=IBM+Plex+Sans:wght@400;500;600&family=JetBrains+Mono:wght@400;500;700&display=swap"><style>{CSS}</style></head><body><div style="min-height:100vh;display:flex;flex-direction:column"><header><a class="brand" href="/">BTB</a><nav aria-label="Main">{nav}</nav><form class="cmd" action="/go" method="get"><label for="cmd" class="vh">Address, token, pool or command</label><input id="cmd" name="q" placeholder="Address, token, pool or command" style="flex:1"><span style="margin-left:-30px;align-self:center"><kbd>/</kbd></span></form>{connect}</header><main>{body}</main><footer><span>API tools: {}</span><span>served in {} ms</span><span class="hide">same tools at /api/mcp and /api/v1</span><span style="margin-left:auto">{}</span></footer></div><script>{SITE_JS}</script>{extra}</body></html>"#,
            esc(self.title),
            esc(&tools),
            self.started.elapsed().as_millis(),
            self.wallet.map(|w| format!("Wallet {}", esc(&short(w)))).unwrap_or_else(|| "No wallet connected".into()),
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
fn input(name: &str, label: &str, value: &str, attrs: &str) -> String {
    format!(r#"<label for="f-{name}">{label}<input id="f-{name}" name="{name}" value="{}" {attrs}></label>"#, esc(value))
}
fn select(name: &str, label: &str, value: &str, options: &[(&str, &str)]) -> String {
    let opts: String = options.iter().map(|(v, l)| format!(r#"<option value="{}"{}>{}</option>"#, esc(v), if *v == value { " selected" } else { "" }, esc(l))).collect();
    format!(r#"<label for="f-{name}">{label}<select id="f-{name}" name="{name}">{opts}</select></label>"#)
}
const CHAINS: &[(&str, &str)] = &[("", "All chains"), ("ethereum", "Ethereum"), ("base", "Base"), ("bsc", "BNB Chain"), ("arbitrum", "Arbitrum"), ("optimism", "Optimism"), ("polygon", "Polygon"), ("robinhood", "Robinhood Chain"), ("arc", "Arc"), ("unichain", "Unichain"), ("avalanche", "Avalanche"), ("hyperevm", "HyperEVM"), ("solana", "Solana")];

fn pool_rows(pools: &[Value], with_add: bool) -> String {
    let mut t = String::from(r#"<div class="scroll"><table><thead><tr><th>Pool</th><th>DEX</th><th>Chain</th><th class="n">TVL</th><th class="n">Volume 24h</th><th class="n">APR</th><th>Risk</th>"#);
    if with_add {
        t.push_str("<th></th>");
    }
    t.push_str("</tr></thead><tbody>");
    for p in pools {
        let Some((chain, id)) = s(p, "key").split_once(':') else { continue };
        let href = format!("/pool/{}/{}", esc(chain), esc(id));
        t.push_str(&format!(
            r#"<tr data-href="{href}"><td><a href="{href}" style="color:#E7EBF0;font-weight:500">{}</a></td><td>{}</td><td>{}</td><td class="n">{}</td><td class="n">{}</td><td class="n up">{}</td><td>{}</td>"#,
            esc(s(p, "pair")), esc(s(p, "dex")), esc(s(p, "chain")), usd(num(&p["tvlUsd"])), usd(num(&p["volume24hUsd"])), pct(&p["aprPct"]), esc(s(p, "risk"))
        ));
        if with_add {
            t.push_str(&if p["canAddOnBtb"] == true { format!(r##"<td><a href="{href}#add">Add LP</a></td>"##) } else { "<td></td>".into() });
        }
        t.push_str("</tr>");
    }
    t.push_str("</tbody></table></div>");
    t
}

// ---- wallet reads (5 to 25 seconds): read in the background, the page refreshes itself meanwhile ----

enum Read {
    Pending(Instant),
    Done(Instant, Result<Value, String>),
}
static READS: LazyLock<Mutex<HashMap<String, Read>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static READ_SLOTS: LazyLock<tokio::sync::Semaphore> = LazyLock::new(|| tokio::sync::Semaphore::new(8));

/// wallet_overview for `wallet`: the answer when one is fresh (2 minutes), else None after starting a read.
fn overview(app: &App, wallet: &str) -> Option<(Result<Value, String>, Instant)> {
    let key = if is_evm(wallet) { wallet.to_lowercase() } else { wallet.to_string() };
    {
        let mut m = READS.lock().unwrap();
        match m.get(&key) {
            Some(Read::Done(at, Ok(v))) if at.elapsed() < Duration::from_mins(2) => return Some((Ok(v.clone()), *at)),
            Some(Read::Done(at, Err(e))) if at.elapsed() < Duration::from_secs(30) => return Some((Err(e.clone()), *at)),
            Some(Read::Pending(at)) if at.elapsed() < Duration::from_mins(2) => return None,
            _ => {}
        }
        if m.len() > 5_000 {
            m.retain(|_, r| match r { Read::Pending(at) | Read::Done(at, _) => at.elapsed() < Duration::from_mins(2) });
        }
        m.insert(key.clone(), Read::Pending(Instant::now()));
    }
    let (app, w) = (app.clone(), wallet.to_string());
    tokio::spawn(async move {
        let _slot = READ_SLOTS.acquire().await;
        let r = api(&app, "wallet_overview", args(&[("wallet", json!(w))])).await;
        READS.lock().unwrap().insert(key, Read::Done(Instant::now(), r));
    });
    None
}

// ---- pages ----

/// GET /: an MCP client asking for an event stream gets what /api/mcp answers (no stream); a browser, the home page.
async fn root_get(State(app): State<App>, h: HeaderMap) -> Response {
    let accept = h.get("accept").and_then(|v| v.to_str().ok()).unwrap_or("");
    if accept.contains("text/event-stream") && !accept.contains("text/html") {
        return crate::mcp_get().await;
    }
    home(State(app), h).await
}

async fn home(State(app): State<App>, h: HeaderMap) -> Response {
    let wallet = cookie_wallet(&h);
    let mut pg = Page::new("Home", "home", wallet.as_deref());
    let (top, protos) = futures::join!(
        api(&app, "top_pools", args(&[("sortBy", json!("fees")), ("maxRisk", json!("C")), ("minTvlUsd", json!(1_000_000)), ("limit", json!(10))])),
        api(&app, "list_protocols", Map::new()),
    );
    pg.tools.extend(["top_pools", "list_protocols"]);
    let count = protos.as_ref().ok().and_then(|p| p["count"].as_u64()).unwrap_or(0);
    let ov = wallet.as_deref().map(|w| overview(&app, w));
    if wallet.is_some() {
        pg.tools.push("wallet_overview");
    }
    let (net, fees, positions) = match &ov {
        Some(Some((Ok(o), _))) => {
            let lps: Vec<Value> = o["holdings"]["liquidityPools"].as_array().cloned().unwrap_or_default();
            let mut rows: Vec<(String, String, f64, String)> = lps.iter().map(|p| (format!("{} {}", s(p, "pair"), s(p, "dex")), "LP".into(), num(&p["valueUsd"]), match p["inRange"].as_bool() { Some(true) => "In range".into(), Some(false) => "Out".into(), None => "n/a".into() })).collect();
            for g in o["holdings"]["protocols"].as_array().into_iter().flatten() {
                rows.push((s(g, "protocol").to_string(), s(g, "category").to_string(), num(&g["usd"]), "n/a".into()));
            }
            rows.sort_by(|a, b| (a.3 != "Out").cmp(&(b.3 != "Out")).then(b.2.total_cmp(&a.2)));
            (usd(num(&o["netWorthUsd"])), usd(num(&o["breakdown"]["uncollectedFeesUsd"])), Some(rows))
        }
        Some(_) => ("reading...".into(), "reading...".into(), None),
        None => ("connect".into(), "connect".into(), None),
    };
    if matches!(ov, Some(None)) {
        pg.refresh = Some(4);
    }
    let w_link = wallet.as_deref().map(|w| format!("/portfolio/{w}")).unwrap_or_else(|| "/portfolio".into());
    let mut body = format!(
        r#"<section class="bar"><div style="display:flex;flex-wrap:wrap;align-items:baseline;gap:8px 16px"><h1>Everything BTB does, one keystroke away</h1><span class="muted">Every number on this page comes from the public BTB API. Your agent can call the same tools.</span></div><form class="row" action="/go" method="get"><label for="ask" class="vh">Ask or command</label><input id="ask" name="q" placeholder="swap 100 USDC to WETH on base" style="flex:1 1 420px;height:40px;border-color:#F5B841;font-size:13px"><button style="height:40px">Go <kbd>Enter</kbd></button></form><div class="muted" style="display:flex;flex-wrap:wrap;gap:6px 14px;font-size:12px"><span>Try</span><a class="mono" href="/go?q=swap+100+USDC+to+WETH+on+base">swap 100 USDC to WETH on base</a><a class="mono" href="/go?q=pools+weth+usdc">pools weth usdc</a><a class="mono" href="/go?q=lend+usdc">lend usdc</a><a class="mono" href="/launch">launch a coin</a></div></section>
<div class="strip"><div><div class="k">Net worth</div><div class="v">{net}</div><div class="muted mono" style="font-size:12px"><a href="{w_link}">{}</a></div></div><div><div class="k">Pool fees to collect</div><div class="v">{fees}</div><div class="muted" style="font-size:12px">From your open LP positions</div></div><div><div class="k">Friday BTB payout</div><div class="v">Fridays</div><div class="muted" style="font-size:12px"><a href="/btb">BTB holders and pairs</a></div></div><div><div class="k">Coverage</div><div class="v">{count} protocols</div><div class="muted" style="font-size:12px"><a href="/protocols">50+ chains, Solana included</a></div></div></div>"#,
        wallet.as_deref().map(short).unwrap_or_else(|| "Connect or paste a wallet".into()),
    );
    body.push_str(r#"<div class="cols">"#);
    body.push_str(r#"<section><div class="ph"><h2>Busiest pools today</h2><a href="/pools" style="font-size:12px">Open screener <kbd>g l</kbd></a></div>"#);
    match &top {
        Ok(t) => body.push_str(&pool_rows(t["pools"].as_array().map(|v| v.as_slice()).unwrap_or(&[]), true)),
        Err(e) => body.push_str(&note(e, true)),
    }
    body.push_str(r#"<div class="pad muted" style="font-size:12px">Most fees in the last day, risk grade C or better, 1M USD or more liquidity.</div></section>"#);
    body.push_str(&format!(r#"<section><div class="ph"><h2>Your positions</h2><a href="{w_link}" style="font-size:12px">Full portfolio <kbd>g p</kbd></a></div>"#));
    match positions {
        Some(rows) if !rows.is_empty() => {
            body.push_str(r#"<div class="scroll"><table><thead><tr><th>Position</th><th>Type</th><th class="n">Value</th><th class="n">Range</th></tr></thead><tbody>"#);
            for (name, kind, v, range) in rows.iter().take(10) {
                let cls = match range.as_str() { "In range" => "ok", "Out" => "warn", _ => "muted" };
                body.push_str(&format!(r#"<tr data-href="{w_link}"><td>{}</td><td>{}</td><td class="n">{}</td><td class="n {cls}">{}</td></tr>"#, esc(name), esc(kind), usd(*v), esc(range)));
            }
            body.push_str("</tbody></table></div>");
        }
        Some(_) => body.push_str(r#"<div class="pad muted">No positions found for this wallet.</div>"#),
        None if wallet.is_some() => body.push_str(r#"<div class="pad muted">Reading your wallet across every chain...</div>"#),
        None => body.push_str(r#"<div class="pad muted">Connect a wallet, or paste any address in the command bar.</div>"#),
    }
    body.push_str(r#"<div class="pad muted" style="font-size:12px">Out of range rows sort first. Press <kbd>j</kbd> <kbd>k</kbd> to move, <kbd>Enter</kbd> to open.</div></section>"#);
    body.push_str(r#"<aside><div class="ph"><h2>Shortcuts</h2></div><dl style="margin:0;padding:10px 16px;display:grid;grid-template-columns:auto 1fr;gap:7px 14px;font-size:12px"><dt><kbd>/</kbd></dt><dd style="margin:0" class="muted">Search or command</dd><dt><kbd>g</kbd> then key</dt><dd style="margin:0" class="muted">Go to a section</dd><dt><kbd>j</kbd> <kbd>k</kbd></dt><dd style="margin:0" class="muted">Next or previous row</dd><dt><kbd>Enter</kbd></dt><dd style="margin:0" class="muted">Open the row</dd></dl><div class="ph" style="border-top:1px solid #232A33"><h2>Launch a coin for free</h2></div><div class="pad" style="display:flex;flex-wrap:wrap;gap:6px"><a class="btn" href="/launch?launchpad=pump">Pump</a><a class="btn" href="/launch?launchpad=clanker">Clanker</a><a class="btn" href="/launch?launchpad=zora">Zora</a><a class="btn" href="/launch?launchpad=pons">Pons</a><a class="btn" href="/launch?launchpad=flap">Flap</a></div><div class="pad muted" style="font-size:12px">BTB keeps a share of creator fees. Claims are free.</div></aside></div>"#);
    ok(pg.render(&body), "private, max-age=30")
}

/// The command bar: an address opens its portfolio, "swap ..." the swap form, "lend ..." lending, else a pool search.
async fn go(Query(qm): Q) -> Response {
    let text = q(&qm, "q");
    if text.is_empty() {
        return redirect("/");
    }
    if is_wallet(text) {
        return redirect(&format!("/portfolio/{text}"));
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    let enc = |s: &str| s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>();
    match words.first().map(|w| w.to_lowercase()).as_deref() {
        // swap 100 USDC to WETH on base
        Some("swap") => {
            let (mut amount, mut tin, mut tout, mut chain) = ("", "", "", "");
            let mut i = 1;
            while i < words.len() {
                match words[i].to_lowercase().as_str() {
                    "to" | "for" | "into" => { tout = words.get(i + 1).copied().unwrap_or(""); i += 2; }
                    "on" => { chain = words.get(i + 1).copied().unwrap_or(""); i += 2; }
                    w if amount.is_empty() && w.parse::<f64>().is_ok() => { amount = words[i]; i += 1; }
                    _ if tin.is_empty() => { tin = words[i]; i += 1; }
                    _ => i += 1,
                }
            }
            redirect(&format!("/swap?amount={}&tokenIn={}&tokenOut={}&chain={}", enc(amount), enc(tin), enc(tout), enc(chain)))
        }
        Some("lend") | Some("supply") => redirect(&format!("/lend?token={}", enc(words.iter().skip(1).find(|w| w.parse::<f64>().is_err()).copied().unwrap_or("")))),
        Some("launch") => redirect("/launch"),
        Some("protocol") | Some("protocols") => redirect(&format!("/protocols?q={}", enc(&words[1..].join(" ")))),
        Some("pools") | Some("pool") => redirect(&format!("/pools?q={}", enc(&words[1..].join(" ")))),
        _ => redirect(&format!("/pools?q={}", enc(text))),
    }
}

async fn portfolio_form(h: HeaderMap, Query(qm): Q) -> Response {
    let w = q(&qm, "wallet");
    if is_wallet(w) {
        return redirect(&format!("/portfolio/{w}"));
    }
    if let Some(c) = cookie_wallet(&h) && w.is_empty() {
        return redirect(&format!("/portfolio/{c}"));
    }
    let wallet = cookie_wallet(&h);
    let pg = Page::new("Portfolio", "portfolio", wallet.as_deref());
    let err = if w.is_empty() { String::new() } else { note("That is not a wallet address. Paste a 0x address or a Solana address.", true) };
    ok(pg.render(&format!(r#"<section class="bar"><h1>Any wallet, every chain</h1><span class="muted">Tokens, pools, lending, staking and locks across the protocols BTB reads. Public data, nothing to sign.</span><form class="row" action="/portfolio" method="get">{}<button class="go">Read</button></form></section>{err}"#, input("wallet", "Wallet", w, r#"placeholder="0x... or a Solana address" required style="width:440px;max-width:100%""#))), "no-store")
}

async fn portfolio(State(app): State<App>, h: HeaderMap, Path(w): Path<String>) -> Response {
    let me = cookie_wallet(&h);
    let w = w.trim().to_string();
    if !is_wallet(&w) {
        return redirect(&format!("/portfolio?wallet={w}"));
    }
    let title = format!("Portfolio {}", short(&w));
    let mut pg = Page::new(&title, "portfolio", me.as_deref());
    pg.tools.push("wallet_overview");
    let Some((r, at)) = overview(&app, &w) else {
        pg.refresh = Some(3);
        return ok(pg.render(&format!(r#"<section class="bar"><h1 class="mono">{}</h1><span class="muted">Reading tokens, pools and protocols on every chain this wallet uses. 5 to 25 seconds; the page updates by itself.</span></section>"#, esc(&w))), "no-store");
    };
    let o = match r {
        Ok(o) => o,
        Err(e) => return bad(pg.render(&note(&format!("Could not read this wallet: {e}"), true))),
    };
    let b = &o["breakdown"];
    let age = at.elapsed().as_secs();
    let mut body = format!(
        r#"<section class="bar"><div style="display:flex;flex-wrap:wrap;gap:8px 16px;align-items:baseline"><h1 class="mono">{}</h1><span class="muted">read {} ago. <a href="">Refresh</a></span></div><span class="muted">{}</span></section><div class="strip"><div><div class="k">Net worth</div><div class="v">{}</div></div><div><div class="k">In the wallet</div><div class="v">{}</div></div><div><div class="k">In liquidity pools</div><div class="v">{}</div><div class="muted" style="font-size:12px">fees to collect {}</div></div><div><div class="k">In protocols</div><div class="v">{}</div><div class="muted" style="font-size:12px">borrowed {}</div></div></div>"#,
        esc(&w),
        if age < 60 { format!("{age}s") } else { format!("{} min", age / 60) },
        esc(s(&o, "headline")),
        usd(num(&o["netWorthUsd"])), usd(num(&b["walletUsd"])), usd(num(&b["liquidityPoolsUsd"])), usd(num(&b["uncollectedFeesUsd"])), usd(num(&b["protocolsUsd"])), usd(num(&b["debtUsd"])),
    );
    for wv in o["warnings"].as_array().into_iter().flatten() {
        body.push_str(&note(s(wv, "message"), true));
    }
    for op in o["opportunities"].as_array().into_iter().flatten().take(5) {
        body.push_str(&note(s(op, "message"), false));
    }
    body.push_str(r#"<div class="cols2"><section>"#);
    // Protocol positions, grouped.
    body.push_str(r#"<div class="ph"><h2>By protocol</h2></div><div class="scroll"><table><thead><tr><th>Protocol</th><th>Position</th><th>Holding</th><th>Chain</th><th class="n">Value</th></tr></thead><tbody>"#);
    let mut groups: Vec<&Value> = o["holdings"]["protocols"].as_array().into_iter().flatten().filter(|g| num(&g["usd"]) >= 0.01).collect();
    groups.sort_by(|a, b| num(&b["usd"]).total_cmp(&num(&a["usd"])));
    let mut by_chain: HashMap<String, f64> = HashMap::new();
    for g in &groups {
        let slug = s(g, "slug");
        let proto = if slug.is_empty() { esc(s(g, "protocol")) } else { format!(r#"<a href="/protocol/{}">{}</a>"#, esc(slug), esc(s(g, "protocol"))) };
        body.push_str(&format!(r#"<tr><td style="font-weight:600">{proto}</td><td class="muted">{}</td><td></td><td></td><td class="n" style="font-weight:600">{}</td></tr>"#, esc(s(g, "category")), usd(num(&g["usd"]))));
        let mut ps: Vec<&Value> = g["positions"].as_array().into_iter().flatten().filter(|p| num(&p["usd"]) >= 0.01).collect();
        ps.sort_by(|a, b| num(&b["usd"]).total_cmp(&num(&a["usd"])));
        for p in ps {
            let held = if let Some(u) = p["underlying"]["symbol"].as_str() {
                format!("{} {u}", amount(s(&p["underlying"], "amount")))
            } else if let Some(t) = p["tokens"].as_array() {
                t.iter().map(|x| format!("{} {}", amount(s(x, "amount")), s(x, "symbol"))).collect::<Vec<_>>().join(" + ")
            } else {
                format!("{} {}", amount(s(p, "amount")), s(p, "symbol"))
            };
            *by_chain.entry(s(p, "chain").to_string()).or_default() += num(&p["usd"]);
            body.push_str(&format!(r#"<tr><td></td><td>{} <span class="muted">{}</span></td><td class="mono">{}</td><td>{}</td><td class="n">{}</td></tr>"#, esc(s(p, "name")), esc(s(p, "kind")), esc(&held), esc(s(p, "chain")), usd(num(&p["usd"]))));
        }
    }
    body.push_str("</tbody></table></div>");
    // Liquidity pools.
    let lps: Vec<&Value> = o["holdings"]["liquidityPools"].as_array().into_iter().flatten().collect();
    if !lps.is_empty() {
        body.push_str(r#"<div class="ph" style="border-top:1px solid #232A33"><h2>Liquidity pools</h2></div><div class="scroll"><table><thead><tr><th>Pair</th><th>DEX</th><th>Chain</th><th>Range</th><th class="n">Fees to collect</th><th class="n">Value</th></tr></thead><tbody>"#);
        for p in lps {
            *by_chain.entry(s(p, "chain").to_string()).or_default() += num(&p["valueUsd"]);
            let (cls, r) = match p["inRange"].as_bool() { Some(true) => ("ok", "In range"), Some(false) => ("warn", "Out of range"), None => ("muted", "n/a") };
            body.push_str(&format!(r#"<tr><td style="font-weight:500">{}</td><td>{}</td><td>{}</td><td class="{cls}">{r}</td><td class="n">{}</td><td class="n">{}</td></tr>"#, esc(s(p, "pair")), esc(s(p, "dex")), esc(s(p, "chain")), usd(num(&p["uncollectedFeesUsd"])), usd(num(&p["valueUsd"]))));
        }
        body.push_str("</tbody></table></div>");
    }
    body.push_str("</section><aside>");
    // Wallet tokens and by chain.
    let mut toks: Vec<&Value> = o["holdings"]["walletTokens"].as_array().into_iter().flatten().filter(|t| num(&t["usd"]) >= 0.01).collect();
    toks.sort_by(|a, b| num(&b["usd"]).total_cmp(&num(&a["usd"])));
    for t in &toks {
        let c = s(t, "chain");
        let c = c.chars().next().map(|f| f.to_uppercase().collect::<String>() + &c[f.len_utf8()..]).unwrap_or_default();
        *by_chain.entry(c).or_default() += num(&t["usd"]);
    }
    let mut chains: Vec<(String, f64)> = by_chain.into_iter().filter(|(c, v)| !c.is_empty() && *v >= 0.01).collect();
    chains.sort_by(|a, b| b.1.total_cmp(&a.1));
    body.push_str(r#"<div class="ph"><h2>By chain</h2></div><div class="scroll"><table><tbody>"#);
    for (c, v) in &chains {
        body.push_str(&format!(r#"<tr><td>{}</td><td class="n">{}</td></tr>"#, esc(c), usd(*v)));
    }
    body.push_str(r#"</tbody></table></div><div class="ph" style="border-top:1px solid #232A33"><h2>In the wallet</h2></div><div class="scroll"><table><thead><tr><th>Token</th><th class="n">Amount</th><th>Chain</th><th class="n">Value</th></tr></thead><tbody>"#);
    for t in toks.iter().take(25) {
        body.push_str(&format!(r#"<tr><td style="font-weight:500">{}</td><td class="n">{}</td><td>{}</td><td class="n">{}</td></tr>"#, esc(s(t, "symbol")), amount(s(t, "amount")), esc(s(t, "chain")), usd(num(&t["usd"]))));
    }
    body.push_str("</tbody></table></div></aside></div>");
    let missing: Vec<&String> = o["sources"].as_object().into_iter().flatten().filter(|(_, v)| v.as_str().is_some_and(|x| x.starts_with("failed"))).map(|(k, _)| k).collect();
    if !missing.is_empty() {
        body.push_str(&note(&format!("Part of this wallet could not be read just now ({}), so the total may be low. Refresh to try again.", missing.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")), true));
    }
    ok(pg.render(&body), "private, max-age=30")
}

async fn pools(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let wallet = cookie_wallet(&h);
    let mut pg = Page::new("Pools", "pools", wallet.as_deref());
    let text = q(&qm, "q");
    let sort = if q(&qm, "sort").is_empty() { "fees" } else { q(&qm, "sort") };
    let risk = if q(&qm, "risk").is_empty() { "C" } else { q(&qm, "risk") };
    let tvl: f64 = q(&qm, "tvl").parse().unwrap_or(100_000.0);
    let stable = q(&qm, "stable") == "1";
    let r = if text.is_empty() {
        pg.tools.push("top_pools");
        api(&app, "top_pools", args(&[("chain", qv(&qm, "chain")), ("sortBy", json!(sort)), ("maxRisk", if risk == "any" { Value::Null } else { json!(risk) }), ("minTvlUsd", json!(tvl)), ("stableOnly", if stable { json!(true) } else { Value::Null }), ("limit", json!(50))])).await
    } else {
        pg.tools.push("search_pools");
        api(&app, "search_pools", args(&[("query", json!(text)), ("chain", qv(&qm, "chain")), ("limit", json!(50))])).await
    };
    let mut body = format!(
        r#"<section class="bar"><h1>Pools screener</h1><form class="row" action="/pools" method="get">{}{}{}{}{}<label for="f-stable">Stable pairs<select id="f-stable" name="stable"><option value="">Any</option><option value="1"{}>Only stable</option></select></label><button class="go">Filter</button></form><span class="muted" style="font-size:12px">Filters live in the link, so every view is shareable.</span></section>"#,
        input("q", "Search", text, r#"placeholder="weth usdc, aero, pepe""#),
        select("chain", "Chain", q(&qm, "chain"), CHAINS),
        select("sort", "Sort", sort, &[("fees", "Fees 24h"), ("apr", "APR"), ("volume", "Volume"), ("tvl", "TVL")]),
        select("risk", "Max risk", risk, &[("A", "A"), ("B", "B or better"), ("C", "C or better"), ("D", "D or better"), ("any", "Any")]),
        select("tvl", "Min TVL", &format!("{tvl:.0}"), &[("0", "Any"), ("100000", "100K"), ("1000000", "1M"), ("10000000", "10M")]),
        if stable { " selected" } else { "" },
    );
    match r {
        Ok(v) => {
            let list = v["pools"].as_array().cloned().unwrap_or_default();
            if list.is_empty() {
                body.push_str(&note("No pools match. Loosen the filters.", false));
            } else {
                body.push_str(&pool_rows(&list, true));
            }
        }
        Err(e) => body.push_str(&note(&e, true)),
    }
    ok(pg.render(&body), "private, max-age=60")
}

async fn pool_page(app: &App, wallet: Option<&str>, chain: &str, id: &str, error: Option<&str>, form: &HashMap<String, String>) -> Response {
    let mut pg = Page::new("Pool", "pools", wallet);
    pg.tools.push("pool_details");
    let d = match api(app, "pool_details", args(&[("chain", json!(chain)), ("pool", json!(id))])).await {
        Ok(d) => d,
        Err(e) => return bad(pg.render(&note(&format!("Pool not found: {e}"), true))),
    };
    let pair = s(&d, "pair").to_string();
    let key = s(&d, "key").to_string();
    let chain_id = d["chainId"].as_i64().unwrap_or(0);
    let toks: Vec<(String, String)> = d["tokens"].as_array().into_iter().flatten().map(|t| (s(t, "symbol").to_string(), s(t, "address").to_string())).collect();
    let est_amount: f64 = form.get("est").and_then(|x| x.replace(',', "").parse().ok()).filter(|x: &f64| *x > 0.0).unwrap_or(1000.0);
    let est_days: u32 = form.get("days").and_then(|x| x.parse().ok()).filter(|x| (1..=3650).contains(x)).unwrap_or(30);

    // Everything else about the pool, asked of the API at once.
    let checks = futures::future::join_all(toks.iter().map(|(_, a)| api(app, "quick_token_check", args(&[("chain", json!(chain)), ("token", json!(a))]))));
    let balances = futures::future::join_all(toks.iter().map(|(_, a)| async move {
        match wallet.filter(|w| is_evm(w)) {
            Some(w) => api(app, "token_balance", args(&[("wallet", json!(w)), ("chain", json!(chain)), ("token", json!(a))])).await.ok(),
            None => None,
        }
    }));
    let (checks, balances, est, same) = futures::join!(
        checks,
        balances,
        api(app, "estimate_lp_earnings", args(&[("pool", json!(key)), ("amountUsd", json!(est_amount)), ("days", json!(est_days))])),
        api(app, "search_pools", args(&[("query", json!(pair.replace('-', " "))), ("limit", json!(12))])),
    );
    pg.tools.extend(["quick_token_check", "estimate_lp_earnings", "search_pools"]);
    if wallet.is_some_and(is_evm) {
        pg.tools.push("token_balance");
    }

    let base = num(&d["baseAprPct"]);
    let reward = num(&d["rewardAprPct"]);
    let hold = match d["vsHoldPct"].as_f64() {
        Some(v) => (format!("{v:+.2}%"), d["measuredDays"].as_f64().map(|x| format!("over the last {x} days")).unwrap_or_default()),
        None => ("not measured".into(), "BTB has not tracked this pool over time yet".into()),
    };
    let mut body = format!(
        r#"<section class="bar"><div style="display:flex;flex-wrap:wrap;gap:8px 16px;align-items:baseline"><h1>{}</h1><span class="muted">{} on {}, fee {}, risk grade <b>{}</b> ({}/100)</span><span class="mono muted" style="font-size:11px">{}</span></div></section><div class="strip"><div><div class="k">APR</div><div class="v up">{}</div><div class="muted" style="font-size:12px">{} fees + {} rewards, {} confidence</div></div><div><div class="k">TVL</div><div class="v">{}</div><div class="muted" style="font-size:12px">{}</div></div><div><div class="k">Volume 24h</div><div class="v">{}</div><div class="muted" style="font-size:12px">fees paid {}</div></div><div><div class="k">Against just holding</div><div class="v">{}</div><div class="muted" style="font-size:12px">{}</div></div></div>"#,
        esc(&pair), esc(s(&d, "dex")), esc(s(&d, "chain")), d["feePct"].as_f64().map(|f| format!("{f}%")).unwrap_or_else(|| "n/a".into()), esc(s(&d, "risk")), d["riskScore"].as_f64().unwrap_or(0.0),
        esc(&key),
        pct(&d["aprPct"]), pct(&json!(base)), pct(&json!(reward)), esc(s(&d, "aprConfidence")),
        usd(num(&d["tvlUsd"])), if d["stablePair"] == true { "stable pair" } else { "not a stable pair" },
        usd(num(&d["volume24hUsd"])), usd(num(&d["fees24hUsd"])),
        esc(&hold.0), esc(&hold.1),
    );
    if let Some(n) = d["aprNote"].as_str() {
        body.push_str(&note(&n.replace("Check vsHoldPct (the result against just holding)", "Check the result against just holding (above)"), true));
    }
    body.push_str(r#"<div class="cols2"><section>"#);

    // Earnings estimate.
    body.push_str(&format!(
        r#"<div class="ph"><h2>What it could earn</h2><form class="row" action="/pool/{}/{}" method="get"><label for="f-est" class="vh">Amount in USD</label><input id="f-est" name="est" value="{est_amount}" inputmode="decimal" style="width:110px"><label for="f-days" class="vh">Days</label><select id="f-days" name="days">{}</select><button>Estimate</button></form></div>"#,
        esc(chain), esc(id),
        [7u32, 30, 90, 365].iter().map(|x| format!(r#"<option value="{x}"{}>{x} days</option>"#, if *x == est_days { " selected" } else { "" })).collect::<String>(),
    ));
    match est {
        Ok(e) => {
            body.push_str(r#"<div class="scroll"><table><tbody>"#);
            body.push_str(&format!(r#"<tr><td>If the APR holds</td><td class="n up">{}</td></tr>"#, usd(num(&e["earnUsdAtApr"]))));
            body.push_str(&format!(r#"<tr><td>From the last day's fees, full range</td><td class="n">{}</td></tr>"#, usd(num(&e["earnUsdFromLast24hFeesFullRange"]))));
            body.push_str(&format!(r#"<tr><td>Your share of the pool</td><td class="n">{}</td></tr>"#, pct(&e["yourShareOfPoolPct"])));
            if let Some(v) = e["vsHoldPctOverMeasuredWindow"].as_f64() {
                body.push_str(&format!(r#"<tr><td>Against holding, measured</td><td class="n">{v:+.2}%</td></tr>"#));
            }
            body.push_str("</tbody></table></div>");
            let notes: Vec<&str> = e["notes"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
            if !notes.is_empty() {
                body.push_str(r#"<ul class="muted" style="margin:6px 16px 10px;padding-left:16px;font-size:12px">"#);
                for n in notes {
                    body.push_str(&format!("<li>{}</li>", esc(n)));
                }
                body.push_str("</ul>");
            }
        }
        Err(e) => body.push_str(&note(&e, true)),
    }

    // Risk grade, then the tokens with their safety check.
    body.push_str(&format!(r#"<div class="ph" style="border-top:1px solid #232A33"><h2>Risk grade {}</h2><span class="muted" style="font-size:12px">starts at 100, points off for each finding</span></div><div class="scroll"><table><tbody>"#, esc(s(&d, "risk"))));
    for r in d["riskReasons"].as_array().into_iter().flatten().filter_map(|r| r.as_str()) {
        let (pts, why) = r.split_once(": ").unwrap_or(("", r));
        body.push_str(&format!(r#"<tr><td class="wrap">{}</td><td class="n warn">{}</td></tr>"#, esc(why), esc(&pts.replace('\u{2212}', "-"))));
    }
    body.push_str(&format!(r#"<tr><td style="font-weight:600">Score</td><td class="n" style="font-weight:600">{}</td></tr></tbody></table></div>"#, d["riskScore"].as_f64().unwrap_or(0.0)));
    body.push_str(r#"<div class="ph" style="border-top:1px solid #232A33"><h2>Tokens</h2><span class="muted" style="font-size:12px">basic check: honeypot, taxes, holders, contract powers</span></div><div class="scroll"><table><thead><tr><th>Token</th><th>Verdict</th><th class="n">Buy / sell tax</th><th class="n">Holders</th><th>Flags</th><th>Contract</th></tr></thead><tbody>"#);
    let explorer = crate::txstatus::explorer(chain_id);
    for ((sym, addr), c) in toks.iter().zip(checks) {
        let contract = match explorer { Some(x) => format!(r#"<a class="mono" href="{x}/token/{}">{}</a>"#, esc(addr), esc(&short(addr))), None => format!(r#"<span class="mono">{}</span>"#, esc(&short(addr))) };
        match c {
            Ok(c) if c["checked"] == true => {
                let flags: Vec<&str> = c["flags"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
                let verdict_cls = if c["honeypot"] == true { "warn" } else if flags.is_empty() { "ok" } else { "up" };
                let verdict = if c["honeypot"] == true { "honeypot".to_string() } else { s(&c, "verdict").to_string() };
                body.push_str(&format!(r#"<tr><td style="font-weight:500">{}</td><td class="{verdict_cls}">{}</td><td class="n">{} / {}</td><td class="n">{}</td><td class="wrap">{}</td><td>{contract}</td></tr>"#, esc(sym), esc(&verdict), pct(&c["buyTaxPct"]), pct(&c["sellTaxPct"]), c["holders"].as_u64().map(|h| amount(&h.to_string())).unwrap_or_else(|| "n/a".into()), esc(&if flags.is_empty() { "none".to_string() } else { flags.join(", ") })));
            }
            Ok(c) => body.push_str(&format!(r#"<tr><td style="font-weight:500">{}</td><td class="muted" colspan="4">{}</td><td>{contract}</td></tr>"#, esc(sym), esc(s(&c, "note")))),
            Err(e) => body.push_str(&format!(r#"<tr><td style="font-weight:500">{}</td><td class="muted" colspan="4">check unavailable: {}</td><td>{contract}</td></tr>"#, esc(sym), esc(&e))),
        }
    }
    body.push_str("</tbody></table></div></section>");

    // Right: add liquidity, your balances, the same pair elsewhere.
    body.push_str(r#"<aside id="add"><div class="ph"><h2>Add liquidity</h2></div>"#);
    if let Some(e) = error {
        body.push_str(&note(e, true));
    }
    let syms: Vec<&str> = toks.iter().map(|t| t.0.as_str()).collect();
    if d["canAddOnBtb"] == true && syms.len() == 2 {
        let f = |k: &str| form.get(k).map(String::as_str).unwrap_or("");
        let w = if f("wallet").is_empty() { wallet.unwrap_or("") } else { f("wallet") };
        body.push_str(&format!(
            r#"<form class="row pad" action="/pool/{}/{}/add" method="get" style="flex-direction:column;align-items:stretch">{}{}{}{}<button class="go">Build deposit <kbd>Enter</kbd></button></form><div class="pad muted" style="font-size:12px">The API works out the other token's amount, approvals and a dry run. You review and sign next.</div>"#,
            esc(chain), esc(id),
            input("wallet", "Wallet", w, r#"placeholder="0x..." required"#),
            input("amount", "Amount", f("amount"), r#"inputmode="decimal" placeholder="100" required"#),
            select("token", "Token", if f("token").is_empty() { syms[1] } else { f("token") }, &[(syms[0], syms[0]), (syms[1], syms[1])]),
            select("range", "Range", if f("range").is_empty() { "5" } else { f("range") }, &[("2", "Narrow, 2% each way"), ("5", "Normal, 5% each way"), ("10", "Wide, 10% each way"), ("full", "Full range")]),
        ));
    } else {
        body.push_str(&format!(r#"<div class="pad muted">BTB cannot build a deposit into this pool yet ({} on {}). You can still get the tokens here and add on the DEX:</div><div class="pad" style="display:flex;flex-wrap:wrap;gap:6px">"#, esc(s(&d, "dex")), esc(s(&d, "chain"))));
        for (sym, addr) in &toks {
            body.push_str(&format!(r#"<a class="btn" href="/swap?chain={}&tokenOut={}">Get {}</a>"#, esc(&chain.to_lowercase()), esc(addr), esc(sym)));
        }
        if let Some(l) = d["link"].as_str().filter(|l| l.starts_with("https://")) {
            body.push_str(&format!(r#"<a class="btn" href="{}">Pool on btb.finance</a>"#, esc(l)));
        }
        body.push_str("</div>");
    }
    if wallet.is_some_and(is_evm) {
        body.push_str(r#"<div class="ph" style="border-top:1px solid #232A33"><h2>Your balances</h2></div><div class="scroll"><table><tbody>"#);
        for ((sym, _), b) in toks.iter().zip(balances) {
            let (amt, v) = b.map(|b| (amount(s(&b, "balance")), b["usd"].as_f64().map(usd).unwrap_or_default())).unwrap_or(("n/a".into(), String::new()));
            body.push_str(&format!(r#"<tr><td style="font-weight:500">{}</td><td class="n">{amt}</td><td class="n muted">{v}</td></tr>"#, esc(sym)));
        }
        body.push_str("</tbody></table></div>");
    }
    let others: Vec<Value> = same.ok().and_then(|v| v["pools"].as_array().cloned()).unwrap_or_default().into_iter().filter(|p| s(p, "key") != key).take(8).collect();
    if !others.is_empty() {
        body.push_str(r#"<div class="ph" style="border-top:1px solid #232A33"><h2>Same pair elsewhere</h2></div><div class="scroll"><table><thead><tr><th>DEX</th><th>Chain</th><th class="n">TVL</th><th class="n">APR</th><th>Risk</th></tr></thead><tbody>"#);
        for p in &others {
            let Some((c, i)) = s(p, "key").split_once(':') else { continue };
            let href = format!("/pool/{}/{}", esc(c), esc(i));
            body.push_str(&format!(r#"<tr data-href="{href}"><td><a href="{href}">{}</a></td><td>{}</td><td class="n">{}</td><td class="n up">{}</td><td>{}</td></tr>"#, esc(s(p, "dex")), esc(s(p, "chain")), usd(num(&p["tvlUsd"])), pct(&p["aprPct"]), esc(s(p, "risk"))));
        }
        body.push_str("</tbody></table></div>");
    }
    body.push_str("</aside></div>");
    ok(pg.render(&body), if error.is_some() { "no-store" } else { "private, max-age=60" })
}

async fn pool(State(app): State<App>, h: HeaderMap, Path((chain, id)): Path<(String, String)>, Query(qm): Q) -> Response {
    pool_page(&app, cookie_wallet(&h).as_deref(), &chain, &id, None, &qm).await
}

async fn pool_add(State(app): State<App>, h: HeaderMap, Path((chain, id)): Path<(String, String)>, Query(qm): Q) -> Response {
    let w = cookie_wallet(&h);
    let range = match q(&qm, "range") { "full" => Value::Null, r => json!(r.parse::<f64>().ok().filter(|x| *x > 0.0 && *x <= 500.0).unwrap_or(5.0)) };
    let mut a = args(&[("chain", json!(chain)), ("pool", json!(id)), ("wallet", qv(&qm, "wallet")), ("token", qv(&qm, "token")), ("amount", json!(q(&qm, "amount").replace(',', "")))]);
    a.insert("rangePct".into(), range);
    match api(&app, "build_add_liquidity", a).await {
        Ok(b) => match sign_target(&b) {
            Some(to) => redirect(&to),
            None => pool_page(&app, w.as_deref(), &chain, &id, Some("Built, but no sign link came back."), &qm).await,
        },
        Err(e) => pool_page(&app, w.as_deref(), &chain, &id, Some(&e), &qm).await,
    }
}

async fn protocols(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let wallet = cookie_wallet(&h);
    let mut pg = Page::new("Protocols", "protocols", wallet.as_deref());
    pg.tools.push("list_protocols");
    let r = api(&app, "list_protocols", args(&[("search", qv(&qm, "q")), ("category", qv(&qm, "category")), ("chain", qv(&qm, "chain"))])).await;
    let mut body = format!(
        r#"<section class="bar"><h1>Protocols</h1><span class="muted">Every protocol BTB knows, with its contracts and what you can do. Open one to read it or act on it.</span><form class="row" action="/protocols" method="get">{}{}{}<button class="go">Filter</button></form></section>"#,
        input("q", "Search", q(&qm, "q"), r#"placeholder="aave, staking, pendle""#),
        input("category", "Category", q(&qm, "category"), r#"placeholder="Lending""#),
        select("chain", "Chain", q(&qm, "chain"), CHAINS),
    );
    match r {
        Ok(v) => {
            body.push_str(&format!(r#"<div class="pad muted">{} protocols</div><div class="scroll"><table><thead><tr><th>Protocol</th><th>Category</th><th>Chains</th><th class="n">Contracts</th><th>What it is</th></tr></thead><tbody>"#, v["count"].as_u64().unwrap_or(0)));
            for p in v["protocols"].as_array().into_iter().flatten() {
                let href = format!("/protocol/{}", esc(s(p, "slug")));
                let chains: Vec<&str> = p["chains"].as_array().into_iter().flatten().filter_map(|c| c.as_str()).collect();
                let desc = s(p, "description");
                let desc: String = if desc.chars().count() > 110 { format!("{}...", desc.chars().take(110).collect::<String>()) } else { desc.to_string() };
                body.push_str(&format!(r#"<tr data-href="{href}"><td><a href="{href}" style="color:#E7EBF0;font-weight:500">{}</a></td><td>{}</td><td class="muted">{}</td><td class="n">{}</td><td class="muted">{}</td></tr>"#, esc(s(p, "name")), esc(s(p, "category")), esc(&if chains.len() > 4 { format!("{} +{}", chains[..4].join(", "), chains.len() - 4) } else { chains.join(", ") }), p["contracts"].as_u64().unwrap_or(0), esc(&desc)));
            }
            body.push_str("</tbody></table></div>");
        }
        Err(e) => body.push_str(&note(&e, true)),
    }
    ok(pg.render(&body), "private, max-age=300")
}

/// Solidity types in a signature, top level only ("supply(address,uint256,(uint8,bytes))" -> 3 types).
fn param_types(sig: &str) -> Vec<String> {
    let inner = sig.split_once('(').map(|x| x.1).and_then(|x| x.strip_suffix(')')).unwrap_or("");
    let (mut out, mut depth, mut cur) = (vec![], 0, String::new());
    for c in inner.chars() {
        match c {
            '(' => { depth += 1; cur.push(c); }
            ')' => { depth -= 1; cur.push(c); }
            ',' if depth == 0 => { out.push(std::mem::take(&mut cur)); }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

async fn protocol(State(app): State<App>, h: HeaderMap, Path(slug): Path<String>, Query(qm): Q) -> Response {
    let wallet = cookie_wallet(&h);
    let mut pg = Page::new("Protocol", "protocols", wallet.as_deref());
    pg.tools.push("get_protocol");
    let p = match api(&app, "get_protocol", args(&[("protocol", json!(slug)), ("chain", qv(&qm, "chain"))])).await {
        Ok(p) => p,
        Err(e) => return bad(pg.render(&note(&e, true))),
    };
    let mut body = format!(
        r#"<section class="bar"><div style="display:flex;flex-wrap:wrap;gap:8px 16px;align-items:baseline"><h1>{}</h1><span class="muted">{}</span>{}</div><span class="muted">{}</span></section>"#,
        esc(s(&p, "name")), esc(s(&p, "category")),
        p["website"].as_str().filter(|u| u.starts_with("https://")).map(|u| format!(r#"<a href="{}">website</a>"#, esc(u))).unwrap_or_default(),
        esc(s(&p, "description")),
    );
    let actions: Vec<&Value> = p["actions"].as_array().into_iter().flatten().collect();
    if !actions.is_empty() {
        body.push_str(r#"<div class="ph"><h2>What you can do</h2></div><div class="scroll"><table><tbody>"#);
        for a in actions {
            body.push_str(&format!(r#"<tr><td style="font-weight:500">{}</td><td class="wrap muted">{}</td><td class="wrap mono" style="font-size:11px">{}</td></tr>"#, esc(s(a, "name")), esc(s(a, "description")), esc(s(a, "how"))));
        }
        body.push_str("</tbody></table></div>");
    }
    for r in p["risks"].as_array().into_iter().flatten().filter_map(|r| r.as_str()).take(4) {
        body.push_str(&note(r, true));
    }
    // Contracts and their functions: reads answer on the page (read_contract), writes build a transaction (build_tx).
    body.push_str(r#"<div class="ph" style="border-top:1px solid #232A33"><h2>Contracts</h2><span class="muted" style="font-size:12px">Read any function, or build a write and sign it. Amounts are in base units (1 USDC = 1000000).</span></div>"#);
    let w = wallet.as_deref().unwrap_or("");
    for c in p["contracts"].as_array().into_iter().flatten() {
        let fns: Vec<&Value> = c["keyFunctions"].as_array().into_iter().flatten().collect();
        body.push_str(&format!(r#"<div class="fn"><div style="display:flex;flex-wrap:wrap;gap:6px 14px;align-items:baseline"><span style="font-weight:600">{}</span><span class="muted">{} on {}</span><span class="mono muted" style="font-size:11px">{}</span></div>"#, esc(s(c, "name")), esc(s(c, "role")), esc(s(c, "chain")), esc(s(c, "address"))));
        for f in fns {
            let sig = s(f, "signature");
            let write = s(f, "kind") == "write";
            let types = param_types(sig);
            let mut fields = String::new();
            for (i, t) in types.iter().enumerate() {
                let pre = if t == "address" && !w.is_empty() && i == types.len() - 1 { w } else { "" };
                fields.push_str(&input(&format!("a{i}"), &format!("arg {} ({t})", i + 1), pre, r#"style="width:220px""#));
            }
            if write && f["payable"] == true {
                fields.push_str(&input("valueEth", "native coin to send", "", r#"inputmode="decimal" style="width:140px""#));
            }
            if write {
                fields.push_str(&input("wallet", "wallet", w, r#"placeholder="0x..." required style="width:220px""#));
            }
            body.push_str(&format!(
                r#"<details style="margin-top:6px"><summary>{} {}</summary><div class="muted" style="margin:6px 0">{}</div><form class="row" action="/call" method="get"><input type="hidden" name="protocol" value="{}"><input type="hidden" name="chain" value="{}"><input type="hidden" name="address" value="{}"><input type="hidden" name="function" value="{}"><input type="hidden" name="n" value="{}"><input type="hidden" name="mode" value="{}">{fields}<button class="{}">{}</button></form></details>"#,
                if write { r#"<span class="up">write</span>"# } else { r#"<span class="ok">read</span>"# },
                esc(sig), esc(s(f, "description")),
                esc(&slug), esc(s(c, "chain")), esc(s(c, "address")), esc(sig), types.len(), if write { "build" } else { "read" },
                if write { "go" } else { "" }, if write { "Build transaction" } else { "Read" },
            ));
        }
        body.push_str("</div>");
    }
    ok(pg.render(&body), "private, max-age=300")
}

/// A protocol function form: reads answer here (read_contract), writes build a transaction (build_tx) to sign.
async fn call(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let wallet = cookie_wallet(&h);
    let n: usize = q(&qm, "n").parse().unwrap_or(0).min(12);
    let list: Vec<Value> = (0..n).map(|i| {
        let v = q(&qm, &format!("a{i}"));
        // Arrays and tuples may be typed as JSON; everything else goes as text.
        if v.starts_with('[') || v.starts_with('{') { serde_json::from_str(v).unwrap_or(json!(v)) } else { json!(v) }
    }).collect();
    let back = format!("/protocol/{}", q(&qm, "protocol"));
    let mut pg = Page::new("Contract call", "protocols", wallet.as_deref());
    if q(&qm, "mode") == "build" {
        pg.tools.push("build_tx");
        let title = format!("{} on {}", q(&qm, "function").split('(').next().unwrap_or("call"), q(&qm, "protocol"));
        let a = args(&[("chain", qv(&qm, "chain")), ("address", qv(&qm, "address")), ("function", qv(&qm, "function")), ("args", json!(list)), ("wallet", qv(&qm, "wallet")), ("valueEth", qv(&qm, "valueEth")), ("title", json!(title))]);
        return match api(&app, "build_tx", a).await {
            Ok(b) => match sign_target(&b) {
                Some(to) => redirect(&to),
                None => bad(pg.render(&format!("{}<div class=\"pad\"><a href=\"{back}\">Back</a></div>", note("Built, but no sign link came back.", true)))),
            },
            Err(e) => bad(pg.render(&format!("{}<div class=\"pad\"><a href=\"{}\">Back to the protocol</a></div>", note(&e, true), esc(&back)))),
        };
    }
    pg.tools.push("read_contract");
    let a = args(&[("chain", qv(&qm, "chain")), ("address", qv(&qm, "address")), ("function", qv(&qm, "function")), ("args", json!(list))]);
    let body = match api(&app, "read_contract", a).await {
        Ok(v) => format!(r#"<section class="bar"><h1 class="mono">{}</h1><span class="muted mono">{} on {}</span></section><pre class="pad mono" style="white-space:pre-wrap;word-break:break-all;margin:0">{}</pre><div class="pad"><a href="{}">Back to the protocol</a></div>"#, esc(q(&qm, "function")), esc(q(&qm, "address")), esc(q(&qm, "chain")), esc(&serde_json::to_string_pretty(&v).unwrap_or_default()), esc(&back)),
        Err(e) => format!("{}<div class=\"pad\"><a href=\"{}\">Back to the protocol</a></div>", note(&e, true), esc(&back)),
    };
    ok(pg.render(&body), "no-store")
}

async fn swap(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let wallet = cookie_wallet(&h);
    let mut pg = Page::new("Swap", "swap", wallet.as_deref());
    let w = if q(&qm, "wallet").is_empty() { wallet.clone().unwrap_or_default() } else { q(&qm, "wallet").to_string() };
    let chain = if q(&qm, "chain").is_empty() { "base" } else { q(&qm, "chain") };
    let filled = !q(&qm, "tokenIn").is_empty() && !q(&qm, "tokenOut").is_empty() && !q(&qm, "amount").is_empty();
    let mut out = String::new();
    if filled && q(&qm, "do") == "build" {
        pg.tools.push("build_swap");
        match api(&app, "build_swap", args(&[("chain", json!(chain)), ("tokenIn", qv(&qm, "tokenIn")), ("tokenOut", qv(&qm, "tokenOut")), ("amount", qv(&qm, "amount")), ("wallet", json!(w))])).await {
            Ok(b) => if let Some(to) = sign_target(&b) { return redirect(&to) } else { out = note("Built, but no sign link came back.", true) },
            Err(e) => out = note(&e, true),
        }
    } else if filled {
        pg.tools.push("quote_swap");
        match api(&app, "quote_swap", args(&[("chain", json!(chain)), ("tokenIn", qv(&qm, "tokenIn")), ("tokenOut", qv(&qm, "tokenOut")), ("amount", qv(&qm, "amount"))])).await {
            Ok(v) => {
                out.push_str(r#"<div class="ph"><h2>Quote</h2></div><div class="scroll"><table><tbody>"#);
                // Every figure the API returned, as it returned it (its note is written for agents).
                for (k, x) in v.as_object().into_iter().flatten() {
                    if k == "note" || x.is_null() || x.is_array() {
                        continue;
                    }
                    // A token object ({symbol, amount, ...}) reads as "amount symbol".
                    let t = if x.is_object() {
                        match (x["amount"].as_str().or(x["amount"].as_f64().map(|_| "")), x["symbol"].as_str()) {
                            (Some(_), Some(sym)) => format!("{} {sym}{}", x["amount"].as_str().map(String::from).unwrap_or_else(|| x["amount"].to_string()), x["usd"].as_f64().map(|u| format!(" ({})", usd(u))).unwrap_or_default()),
                            _ => continue,
                        }
                    } else {
                        x.as_str().map(String::from).unwrap_or_else(|| x.to_string())
                    };
                    out.push_str(&format!(r#"<tr><td class="muted">{}</td><td class="mono wrap">{}</td></tr>"#, esc(k), esc(&t)));
                }
                out.push_str("</tbody></table></div>");
            }
            Err(e) => out = note(&e, true),
        }
    }
    let body = format!(
        r#"<section class="bar"><h1>Swap</h1><span class="muted">Best route across DEXes and aggregators. 1% BTB fee, shown before you sign.</span><form class="row" action="/swap" method="get">{}{}{}{}{}<button name="do" value="quote">Quote</button><button class="go" name="do" value="build">Build swap</button></form></section>{out}"#,
        select("chain", "Chain", chain, &CHAINS[1..]),
        input("amount", "Amount", q(&qm, "amount"), r#"inputmode="decimal" placeholder="100" style="width:120px""#),
        input("tokenIn", "From", q(&qm, "tokenIn"), r#"placeholder="USDC" style="width:140px""#),
        input("tokenOut", "To", q(&qm, "tokenOut"), r#"placeholder="WETH" style="width:140px""#),
        input("wallet", "Wallet", &w, r#"placeholder="0x..." style="width:300px""#),
    );
    ok(pg.render(&body), "no-store")
}

async fn lend(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let wallet = cookie_wallet(&h);
    let mut pg = Page::new("Lend", "lend", wallet.as_deref());
    let token = if q(&qm, "token").is_empty() { "USDC" } else { q(&qm, "token") };
    let mut out = String::new();
    if q(&qm, "do") == "build" {
        pg.tools.push("build_lend");
        match api(&app, "build_lend", args(&[("chain", qv(&qm, "chain")), ("protocol", qv(&qm, "protocol")), ("token", json!(token)), ("amount", qv(&qm, "amount")), ("wallet", qv(&qm, "wallet"))])).await {
            Ok(b) => if let Some(to) = sign_target(&b) { return redirect(&to) } else { out = note("Built, but no sign link came back.", true) },
            Err(e) => out = note(&e, true),
        }
    }
    pg.tools.push("lending_rates");
    let rates = api(&app, "lending_rates", args(&[("token", json!(token)), ("chain", qv(&qm, "chain")), ("limit", json!(30))])).await;
    let w = if q(&qm, "wallet").is_empty() { wallet.clone().unwrap_or_default() } else { q(&qm, "wallet").to_string() };
    let mut body = format!(
        r#"<section class="bar"><h1>Lend</h1><span class="muted">Supply rates for a token across lending markets. Pick a row to fill the form.</span><form class="row" action="/lend" method="get">{}{}{}{}{}<button>Rates</button><button class="go" name="do" value="build">Build deposit</button></form></section>{out}"#,
        input("token", "Token", token, r#"style="width:110px""#),
        select("chain", "Chain", q(&qm, "chain"), CHAINS),
        select("protocol", "Market", q(&qm, "protocol"), &[("", "Best (Aave V3)"), ("aave-v3", "Aave V3"), ("aave-v4", "Aave V4")]),
        input("amount", "Amount", q(&qm, "amount"), r#"inputmode="decimal" placeholder="100" style="width:120px""#),
        input("wallet", "Wallet", &w, r#"placeholder="0x..." style="width:300px""#),
    );
    match rates {
        Ok(v) => {
            let list = v["markets"].as_array().or(v["rates"].as_array()).cloned().unwrap_or_default();
            body.push_str(r#"<div class="scroll"><table><thead><tr><th>Market</th><th>Protocol</th><th>Chain</th><th class="n">Supply APY</th><th class="n">Base APY</th><th class="n">30 day avg</th><th class="n">TVL</th></tr></thead><tbody>"#);
            for m in &list {
                let chain = s(m, "chain");
                let reg = s(m, "registry");
                // Aave deposits build here (build_lend); other markets open their protocol page to act on.
                let href = if reg.starts_with("aave-v") { format!("/lend?token={}&chain={}&protocol={}", esc(token), esc(&chain.to_lowercase()), esc(reg)) } else if !reg.is_empty() { format!("/protocol/{}", esc(reg)) } else { String::new() };
                let attr = if href.is_empty() { String::new() } else { format!(r#" data-href="{href}""#) };
                body.push_str(&format!(r#"<tr{attr}><td style="font-weight:500">{}</td><td>{}</td><td>{}</td><td class="n up">{}</td><td class="n">{}</td><td class="n muted">{}</td><td class="n">{}</td></tr>"#, esc(s(m, "market")), esc(s(m, "protocol")), esc(chain), pct(&m["supplyApyPct"]), pct(&m["baseApyPct"]), pct(&m["avg30dApyPct"]), usd(num(&m["tvlUsd"]))));
            }
            body.push_str("</tbody></table></div>");
        }
        Err(e) => body.push_str(&note(&e, true)),
    }
    ok(pg.render(&body), "no-store")
}

async fn launch(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let wallet = cookie_wallet(&h);
    let mut pg = Page::new("Launch", "launch", wallet.as_deref());
    let pad = if q(&qm, "launchpad").is_empty() { "clanker" } else { q(&qm, "launchpad") };
    let mut out = String::new();
    if q(&qm, "do") == "build" {
        let tool = if pad == "pump" { "build_pump_launch" } else { "build_token_launch" };
        pg.tools.push(tool);
        let mut a = args(&[("wallet", qv(&qm, "wallet")), ("name", qv(&qm, "name")), ("symbol", json!(q(&qm, "symbol").trim_start_matches('$'))), ("description", qv(&qm, "description")), ("imageUrl", qv(&qm, "imageUrl"))]);
        if pad != "pump" {
            a.insert("launchpad".into(), json!(pad));
        }
        match api(&app, tool, a).await {
            Ok(b) => if let Some(to) = sign_target(&b) { return redirect(&to) } else { out = note("Built, but no sign link came back.", true) },
            Err(e) if e.contains("cannot host coin metadata") => out = note("Coin details cannot be stored right now, so the launch cannot be built. Try again later.", true),
            Err(e) => out = note(&e, true),
        }
    }
    let w = if q(&qm, "wallet").is_empty() { wallet.clone().unwrap_or_default() } else { q(&qm, "wallet").to_string() };
    let body = format!(
        r#"<section class="bar"><h1>Launch a coin for free</h1><span class="muted">BTB charges nothing to launch or to claim. It keeps a share of the creator fees the launchpad pays.</span></section>{out}<form class="row pad" action="/launch" method="get" style="flex-direction:column;align-items:stretch;max-width:640px">{}{}{}{}{}{}<button class="go" name="do" value="build">Build launch</button></form>"#,
        select("launchpad", "Where", pad, &[("clanker", "Clanker, on Base"), ("zora", "Zora, on Base"), ("pons", "Pons, on Robinhood Chain"), ("flap", "Flap, on BNB Chain"), ("pump", "Pump, on Solana")]),
        input("wallet", "Wallet (Solana for Pump)", &w, r#"required"#),
        input("name", "Coin name", q(&qm, "name"), r#"maxlength="32" required"#),
        input("symbol", "Ticker", q(&qm, "symbol"), r#"maxlength="10" required"#),
        input("description", "One line about it", q(&qm, "description"), r#"maxlength="500""#),
        input("imageUrl", "Picture link, https or ipfs (optional)", q(&qm, "imageUrl"), ""),
    );
    ok(pg.render(&body), "no-store")
}

async fn btb(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let wallet = cookie_wallet(&h);
    let mut pg = Page::new("BTB", "btb", wallet.as_deref());
    let w = if q(&qm, "wallet").is_empty() { wallet.clone().unwrap_or_default() } else { q(&qm, "wallet").to_string() };
    let action = q(&qm, "action");
    let mut out = String::new();
    if !action.is_empty() && !w.is_empty() {
        pg.tools.push("build_btb");
        let r = api(&app, "build_btb", args(&[("wallet", json!(w)), ("action", json!(action)), ("count", q(&qm, "count").parse::<u64>().ok().map(|c| json!(c)).unwrap_or(Value::Null)), ("amount", qv(&qm, "amount"))])).await;
        match r {
            Ok(b) if b["signLink"].is_string() => return redirect(&sign_target(&b).unwrap_or_default()),
            Ok(b) => {
                out.push_str(r#"<div class="ph"><h2>Status</h2></div><div class="scroll"><table><tbody>"#);
                for (k, v) in b.as_object().into_iter().flatten() {
                    if v.is_object() || v.is_array() { continue; }
                    out.push_str(&format!(r#"<tr><td class="muted">{}</td><td class="mono wrap">{}</td></tr>"#, esc(k), esc(&v.as_str().map(String::from).unwrap_or_else(|| v.to_string()))));
                }
                out.push_str("</tbody></table></div>");
            }
            Err(e) => out = note(&e, true),
        }
    }
    let row = |act: &str, label: &str, what: &str, extra: &str| format!(r#"<tr><td style="font-weight:500">{label}</td><td class="wrap muted">{what}</td><td><form class="row" action="/btb" method="get"><input type="hidden" name="action" value="{act}"><input type="hidden" name="wallet" value="{}">{extra}<button class="go">Go</button></form></td></tr>"#, esc(&w));
    let count = r#"<input name="count" value="1" inputmode="numeric" aria-label="How many" style="width:70px">"#;
    let amt = r#"<input name="amount" placeholder="amount" inputmode="decimal" aria-label="Amount" style="width:110px">"#;
    let body = format!(
        r#"<section class="bar"><h1>BTB</h1><span class="muted">BTB token, Bear NFTs, BTBB and FLIP. Every action is built by the API (build_btb) and signed in your wallet.</span><form class="row" action="/btb" method="get">{}<input type="hidden" name="action" value="bear_status"><button>My status</button></form></section>{out}<div class="scroll"><table><thead><tr><th>Action</th><th>What it does</th><th></th></tr></thead><tbody>{}{}{}{}{}{}{}{}{}{}</tbody></table></div>{}"#,
        input("wallet", "Wallet", &w, r#"placeholder="0x..." style="width:320px""#),
        row("bear_mint", "Mint Bears", "Mint Bear NFTs.", count),
        row("bear_stake", "Stake Bears", "Stake your Bears to earn BTBB.", ""),
        row("bear_unstake", "Unstake Bears", "Take Bears back out of staking, with rewards.", count),
        row("bear_claim", "Claim BTBB", "Claim the BTBB your staked Bears earned.", ""),
        row("btbb_unwrap", "BTBB to BTB", "Redeem BTBB for BTB 1:1.", amt),
        row("btbb_wrap", "BTB to BTBB", "Wrap BTB into BTBB.", amt),
        row("wrap", "Wrap BTB for pairs", "Wrap BTB into the token BTB's pools trade.", amt),
        row("unwrap", "Unwrap pairs token", "Turn the pairs token back into BTB.", amt),
        row("flip_up", "FLIP up", "FLIP, backed by USDC.", amt),
        row("flip_down", "FLIP down", "Back out of FLIP.", amt),
        if w.is_empty() { note("Connect a wallet or enter one above to build actions.", false) } else { String::new() },
    );
    ok(pg.render(&body), "no-store")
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

/// Connect, check the wallet and network, send each step not yet signed in order, report each hash to the API
/// (POST /api/v1/sign-status; sign_status checks it on chain).
const SIGN_JS: &str = r#"(()=>{const P=JSON.parse(document.getElementById('plan').textContent),b=document.getElementById('sign'),m=document.getElementById('msg');if(!b)return;
const say=t=>{m.textContent=t};const hx=v=>{v=String(v||'0');return v.startsWith('0x')?v:'0x'+BigInt(v).toString(16)};const sleep=t=>new Promise(r=>setTimeout(r,t));
const report=(step,hash)=>fetch('/api/v1/sign-status',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({id:P.id,step,hash})}).catch(()=>{});
b.addEventListener('click',async()=>{const eth=window.ethereum;if(!eth){say('No wallet in this browser. Open this page inside your wallet app, or in a browser with a wallet extension.');return}
b.disabled=true;try{const [a]=await eth.request({method:'eth_requestAccounts'});
if(!a||a.toLowerCase()!==P.wallet.toLowerCase()){say('This is for '+P.wallet+'. Switch to that account in your wallet and press Sign again.');b.disabled=false;return}
const cid='0x'+Number(P.chainId).toString(16);if((await eth.request({method:'eth_chainId'}))!==cid){say('Switching network in your wallet...');await eth.request({method:'wallet_switchEthereumChain',params:[{chainId:cid}]})}
for(const s of P.steps){if(s.done)continue;say('Step '+s.n+' of '+P.steps.length+': confirm it in your wallet.');
const h=await eth.request({method:'eth_sendTransaction',params:[{from:a,to:s.to,data:s.data||'0x',value:hx(s.value)}]});await report(s.n,h);say('Step '+s.n+' sent. Waiting for it to confirm...');
for(let i=0;i<150;i++){const r=await eth.request({method:'eth_getTransactionReceipt',params:[h]}).catch(()=>null);if(r){if(r.status==='0x0'){say('Step '+s.n+' failed on chain. Nothing after it was sent.');setTimeout(()=>location.reload(),2500);return}break}await sleep(2000)}}
say('All signed. Checking on chain...');setTimeout(()=>location.reload(),1500)}catch(e){say(e&&e.code===4001?'Cancelled in your wallet. Nothing was sent.':'Stopped: '+((e&&(e.shortMessage||e.message))||e));b.disabled=false}})})();"#;

async fn sign(State(app): State<App>, h: HeaderMap, Path(token): Path<String>) -> Response {
    let wallet = cookie_wallet(&h);
    let mut pg = Page::new("Review and sign", "", wallet.as_deref());
    pg.tools.push("sign_status");
    let plan = match signlink::open(&token) {
        signlink::Opened::Ok(p) => p,
        signlink::Opened::Invalid => return bad(pg.render(&note("This link was changed or cut short. Ask whoever sent it for a new one.", true))),
        signlink::Opened::Unavailable => return bad(pg.render(&note("Signing is not set up on this server.", true))),
    };
    let status = api(&app, "sign_status", args(&[("signLink", json!(token))])).await.ok();
    let chain_id = plan["chainId"].as_i64().unwrap_or(0);
    let solana = plan["vm"] == "solana";
    let chain = if solana { "Solana".to_string() } else { crate::portfolio::chain_label(chain_id) };
    let native = crate::txstatus::native_symbol(chain_id).unwrap_or("ETH");
    let w = s(&plan, "wallet").to_string();
    let steps: Vec<Value> = plan["steps"].as_array().cloned().unwrap_or_default();
    let st: Vec<Value> = status.as_ref().and_then(|s| s["steps"].as_array().cloned()).unwrap_or_default();
    let done = status.as_ref().is_some_and(|s| s["done"] == true);
    let failed = st.iter().any(|x| x["status"] == "failed");
    let expired = chrono::Utc::now().timestamp_millis() > plan["exp"].as_i64().unwrap_or(0);
    let state = if done { ("Signed", "ok") } else if failed { ("Failed", "warn") } else if expired { ("Expired", "muted") } else { ("Waiting for signature", "up") };
    let mut body = format!(
        r#"<section class="bar"><div style="display:flex;flex-wrap:wrap;gap:8px 16px;align-items:baseline"><h1>{}</h1><span class="{}" style="font-weight:600">{}</span></div><span class="muted">For <a class="mono" href="/portfolio/{}">{}</a> on {}. Valid 15 minutes from when it was built.</span></section><div class="ph"><h2>Steps</h2><span class="muted" style="font-size:12px">Each one was dry run by the API before this page opened.</span></div><div class="scroll"><table><thead><tr><th>#</th><th>Step</th><th>Contract</th><th class="n">Sends</th><th>Dry run</th><th>Status</th></tr></thead><tbody>"#,
        esc(s(&plan, "title")), state.1, state.0, esc(&w), esc(&short(&w)), esc(&chain),
    );
    let mut js_steps = vec![];
    for (i, x) in steps.iter().enumerate() {
        let n = i + 1;
        let row = st.iter().find(|r| r["step"].as_u64() == Some(n as u64));
        let state = row.and_then(|r| r["status"].as_str()).unwrap_or("not_signed_yet");
        let value = hex_u128(&x["value"]);
        let dry = match s(x, "dryRun") {
            "passed" => r#"<span class="ok">passes</span>"#.to_string(),
            "after-previous" => r#"<span class="muted">after the step before</span>"#.to_string(),
            "reverted" => format!(r#"<span class="warn">fails: {}</span>"#, esc(x["dryRunNote"].as_str().unwrap_or("would revert"))),
            _ => r#"<span class="muted">n/a</span>"#.to_string(),
        };
        let status = match state {
            "confirmed" => match row.and_then(|r| r["link"].as_str()).filter(|l| l.starts_with("https://")) {
                Some(l) => format!(r#"<a href="{}">confirmed</a>"#, esc(l)),
                None => r#"<span class="ok">confirmed</span>"#.into(),
            },
            "failed" => r#"<span class="warn">failed</span>"#.into(),
            "pending" | "unknown" => r#"<span class="up">sent</span>"#.into(),
            _ => r#"<span class="muted">to sign</span>"#.into(),
        };
        body.push_str(&format!(
            r#"<tr><td class="n">{n}</td><td class="wrap">{}</td><td class="mono muted">{}</td><td class="n">{}</td><td class="wrap">{dry}</td><td>{status}</td></tr>"#,
            esc(s(x, "label")),
            if solana { String::new() } else { esc(&short(s(x, "to"))) },
            if value > 0 { format!("{} {native}", amount(&format!("{}", value as f64 / 1e18))) } else { "0".into() },
        ));
        js_steps.push(json!({ "n": n, "to": x["to"], "data": x["data"], "value": x["value"], "done": matches!(state, "confirmed" | "pending" | "unknown") }));
    }
    body.push_str("</tbody></table></div>");
    let has_swap = steps.iter().any(|x| !x["swap"].is_null());
    if done {
        body.push_str(&note("Every step confirmed on chain. This page stays as the receipt.", false));
    } else if expired {
        body.push_str(&note("This expired: links last 15 minutes so prices and amounts stay fresh. Build it again.", false));
    } else if solana || has_swap {
        body.push_str(&format!(r#"<div class="pad"><a class="btn go" href="https://btb.finance/sign#{}">Sign on btb.finance</a> <span class="muted">{}</span></div>"#, esc(&token), if solana { "Solana steps are built fresh when you sign there." } else { "The swap price is refreshed when you sign there." }));
    } else {
        let plan_js = json!({ "id": plan["id"], "wallet": w, "chainId": chain_id, "steps": js_steps }).to_string().replace('<', "\\u003c");
        body.push_str(&format!(r#"<div class="pad" style="display:flex;flex-wrap:wrap;gap:12px;align-items:center"><button id="sign" class="go" style="height:40px;padding:0 22px">Sign in wallet</button><span id="msg" class="muted" role="status" aria-live="polite">Your wallet shows each step before anything is sent. Only {} can sign.</span></div><script type="application/json" id="plan">{plan_js}</script>"#, esc(&short(&w))));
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

    let snippet = |title: &str, how: &str, code: &str| format!(r#"<tr><td style="font-weight:600;vertical-align:top">{}</td><td class="wrap muted" style="vertical-align:top;max-width:360px">{}</td><td class="wrap"><pre class="mono" style="margin:0;white-space:pre-wrap;word-break:break-all;font-size:12px">{}</pre></td></tr>"#, esc(title), esc(how), esc(code));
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
            r#"<div class="pad" style="display:flex;flex-wrap:wrap;gap:8px;align-items:center;border-bottom:1px solid #232A33"><span class="k" style="margin-right:6px">One click</span><a class="btn go" href="{}">Add to Claude</a><a class="btn" href="{}">Add to Cursor</a><a class="btn" href="{}">Add to VS Code</a><span class="muted" style="font-size:12px">Opens the app with BTB filled in; you confirm there.</span></div>"#,
            esc(&claude), esc(&cursor), esc(&vscode)
        ));
    }
    body.push_str(r#"<div class="ph"><h2>Connect your AI</h2><span class="muted" style="font-size:12px">No sign up. Read tools are open; build tools return transactions for the person to sign, BTB never holds keys.</span></div><div class="scroll"><table><tbody>"#);
    body.push_str(&snippet("Claude", "claude.ai, desktop and mobile: Settings, Connectors, Add custom connector, paste the address.", &mcp));
    body.push_str(&snippet("ChatGPT", "Settings, Apps and Connectors: add a custom connector (developer mode) with this address.", &mcp));
    body.push_str(&snippet("Claude Code", "In a terminal:", &format!("claude mcp add --transport http btb {mcp}")));
    body.push_str(&snippet("Gemini CLI", "In ~/.gemini/settings.json:", &format!(r#"{{ "mcpServers": {{ "btb": {{ "httpUrl": "{mcp}" }} }} }}"#)));
    body.push_str(&snippet("Cursor", "In ~/.cursor/mcp.json:", &format!(r#"{{ "mcpServers": {{ "btb": {{ "url": "{mcp}" }} }} }}"#)));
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
