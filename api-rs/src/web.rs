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
.hero{padding:48px 16px 36px;border-bottom:1px solid #232A33;background:radial-gradient(1200px 300px at 20% 0,#1B2230 0,#0D1014 70%)}
.hero h1{font-size:34px;line-height:1.15;max-width:860px;letter-spacing:-.01em}
.hero p{font-size:15px;color:#B8C1CC;max-width:760px;margin:14px 0 22px}
.cards{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:1px;background:#232A33}
.cards>div{background:#0D1014;padding:16px;min-width:0;display:flex;flex-direction:column;gap:8px}
.cards h3{margin:0;font-size:14px}
.tag{display:inline-block;font-family:"JetBrains Mono",monospace;font-size:11px;color:#98A2AF;border:1px solid #2E3742;border-radius:3px;padding:1px 6px;margin:0 4px 4px 0}
pre.code{margin:0;background:#0A0D11;border:1px solid #232A33;border-radius:4px;padding:12px;overflow-x:auto;font-family:"JetBrains Mono",monospace;font-size:12px;color:#C9D1DA;white-space:pre}
.plans{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:1px;background:#232A33}
.plans>div{background:#0D1014;padding:18px 16px;display:flex;flex-direction:column;gap:10px}
.plans .price{font-family:"JetBrains Mono",monospace;font-size:20px}
.plans ul{margin:0;padding-left:18px;color:#C9D1DA}.plans li{margin:3px 0}
.plans .best{box-shadow:inset 0 2px 0 #F5B841}
@media (max-width:900px){.cards,.plans{grid-template-columns:minmax(0,1fr)}.hero h1{font-size:26px}.cols,.cols2{grid-template-columns:minmax(0,1fr)}.strip{grid-template-columns:repeat(2,minmax(0,1fr))}.hide{display:none}}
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
        let nav = [link("/data", "Data", "data"), link("/try", "Try it", "try"), link("/pricing", "Pricing", "pricing"), link("/docs", "Docs", "docs"), link("/status", "Status", "status"), link("/account", "Account", "account")].join("");
        let _ = self.wallet;
        let refresh = self.refresh.map(|s| format!(r#"<meta http-equiv="refresh" content="{s}">"#)).unwrap_or_default();
        let tools = if self.tools.is_empty() { "none".to_string() } else { self.tools.join(", ") };
        let extra = self.extra_js.map(|j| format!("<script>{j}</script>")).unwrap_or_default();
        format!(
            r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">{refresh}<title>{} | BTB Data</title><link rel="preconnect" href="https://fonts.gstatic.com" crossorigin><link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=IBM+Plex+Sans:wght@400;500;600&family=JetBrains+Mono:wght@400;500;700&display=swap"><style>{CSS}</style></head><body><div style="min-height:100vh;display:flex;flex-direction:column"><header><a class="brand" href="/">BTB <span style="color:#E7EBF0;font-weight:500">Data</span></a><nav aria-label="Main">{nav}</nav><span style="flex:1"></span><a class="btn go" href="/account">Get an API key</a></header><main>{body}</main><footer><span>Built from API tools: {}</span><span>served in {} ms</span><span style="margin-left:auto">{}</span></footer></div><script>{SITE_JS}</script>{extra}</body></html>"#,
            esc(self.title),
            esc(&tools),
            self.started.elapsed().as_millis(),
            "MCP and REST: same data, one key",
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
        r#"<section class="bar"><div style="display:flex;flex-wrap:wrap;gap:8px 16px;align-items:baseline"><h1>{}</h1><span class="{}" style="font-weight:600">{}</span></div><span class="muted">For <span class="mono" title="{}">{}</span> on {}. Valid 15 minutes from when it was built.</span></section><div class="ph"><h2>Steps</h2><span class="muted" style="font-size:12px">Each one was dry run by the API before this page opened.</span></div><div class="scroll"><table><thead><tr><th>#</th><th>Step</th><th>Contract</th><th class="n">Sends</th><th>Dry run</th><th>Status</th></tr></thead><tbody>"#,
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

async fn home(app: App, h: HeaderMap) -> Response {
    let mut pg = Page::new("DeFi data API", "home", None);
    let base = crate::base_url(&h);
    let ((pools, chains, protocols, rwa, markets, ntools), top) = futures::join!(
        coverage(&app),
        api(&app, "top_pools", args(&[("sortBy", json!("fees")), ("maxRisk", json!("B")), ("minTvlUsd", json!(5_000_000)), ("limit", json!(6))])),
    );
    pg.tools.extend(["top_pools", "rwa_tokens"]);
    let mut body = format!(
        r#"<section class="hero"><h1>DeFi data for apps, funds and AI agents</h1><p>Wallet portfolios, pools, yields, borrowing markets, tokens and real world assets across 50+ chains and Solana, from one API. Fresh, checked and explained, in JSON over REST or as tools over MCP.</p><div style="display:flex;flex-wrap:wrap;gap:10px"><a class="btn go" href="/pricing#start" style="height:40px">Get an API key</a><a class="btn" href="/try" style="height:40px">Try it live</a><a class="btn" href="/docs" style="height:40px">Read the docs</a></div></section>
<div class="strip"><div><div class="k">Pools tracked</div><div class="v">{}</div><div class="muted" style="font-size:12px">on {} chains</div></div><div><div class="k">Protocols</div><div class="v">{}</div><div class="muted" style="font-size:12px">contracts with sources</div></div><div><div class="k">Real world assets</div><div class="v">{}</div><div class="muted" style="font-size:12px">tokens with issuer and chains</div></div><div><div class="k">Yield markets</div><div class="v">{}</div><div class="muted" style="font-size:12px">lending, vaults, staking; {} tools</div></div></div>"#,
        pools, chains, protocols, rwa, markets, ntools
    );
    body.push_str(r#"<div class="ph"><h2>Datasets</h2><a href="/data" style="font-size:12px">All datasets and endpoints</a></div><div class="cards">"#);
    for d in DATASETS.iter().take(6) {
        body.push_str(&format!(r#"<div><h3><a href="/data#{}">{}</a></h3><span class="muted">{}</span><div>{}</div></div>"#, d.id, esc(d.name), esc(d.what), d.tools.iter().take(4).map(|t| format!(r#"<span class="tag">{t}</span>"#)).collect::<String>()));
    }
    body.push_str("</div>");
    body.push_str(r#"<div class="cols2"><section><div class="ph"><h2>Live: highest earning pools right now</h2><a href="/try?tool=top_pools" style="font-size:12px">Run it yourself</a></div>"#);
    match &top {
        Ok(t) => {
            body.push_str(r#"<div class="scroll"><table><thead><tr><th>Pool</th><th>Chain</th><th class="n">TVL</th><th class="n">Fees 24h</th><th class="n">APR</th><th class="n">Risk</th></tr></thead><tbody>"#);
            for p in t["pools"].as_array().into_iter().flatten() {
                body.push_str(&format!(r#"<tr><td>{} <span class="muted">{}</span></td><td>{}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td></tr>"#, esc(s(p, "pair")), esc(s(p, "dex")), esc(s(p, "chain")), usd(num(&p["tvlUsd"])), usd(num(&p["fees24hUsd"])), pct(&p["aprPct"]), esc(s(p, "risk"))));
            }
            body.push_str("</tbody></table></div>");
        }
        Err(e) => body.push_str(&note(e, true)),
    }
    body.push_str(&format!(r#"</section><aside><div class="ph"><h2>One call</h2></div><div class="pad">{}<div class="muted" style="font-size:12px;margin-top:8px">Or connect an AI assistant to <span class="mono">{}</span> and ask in words.</div></div></aside></div>"#, code("c-home", &format!("curl -s '{base}/api/v1/pools?chain=base&sortBy=fees&limit=5'")), esc(&base)));
    body.push_str(r#"<div class="cards"><div><h3>Fresh, not stale</h3><span class="muted">Pools every few minutes, rates hourly, wallets read live and kept warm. Every answer says how old it is.</span></div><div><h3>Checked, not raw</h3><span class="muted">Illiquid prices left out of net worth, wash trading flagged, APRs capped by real fees, transactions dry run before they are returned.</span></div><div><h3>Explained for machines</h3><span class="muted">Every field named in plain words, risks and sources included, so an AI agent can answer a person without guessing.</span></div></div>"#);
    ok(pg.render(&body), "public, max-age=60")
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
async function newKey(){if(!confirm('Make a new key? The old one stops working right away.'))return;try{const r=await api('/api/v1/account/key',{method:'POST'});$('newkey').hidden=false;$('fullkey').textContent=r.key}catch(e){say(e.message)}}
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
<div class="cols2"><section><div class="ph"><h2>API key</h2><button id="mk" class="go">Make my API key</button></div><div class="pad"><div class="mono" id="key"></div><div id="newkey" hidden style="margin-top:10px"><div class="note bad" style="margin:0 0 8px">Copy this key now: it is shown only once.</div><pre class="code" id="fullkey"></pre><button data-copy="fullkey" style="margin-top:6px">Copy</button></div><div class="k" style="margin:14px 0 6px">Use it</div>{}</div></section>
<section><div class="ph"><h2>Top up</h2></div><div class="pad"><div id="topform"><form class="row" onsubmit="return false"><label>Amount (USDC)<input id="amt" value="10" style="width:110px"></label><label>Pay with<select id="chain"></select></label><button id="top" class="go">Top up</button></form><div class="muted" style="font-size:12px;margin-top:8px">Sends USDC from this wallet to BTB (<span class="mono" id="payto"></span>). Your balance goes up once it confirms. 1 USDC = $1 of calls.</div><div class="k" style="margin:14px 0 6px">Already sent? Paste the transaction</div><form class="row" onsubmit="return false"><input id="txh" placeholder="0x... transaction hash" style="flex:1 1 300px"><button id="claim">Credit it</button></form></div><div id="topclosed" hidden class="muted">Top-ups open once the account database is live. Meanwhile, pay per call with x402 (USDC on Base, Polygon, Arbitrum or Solana), or use the free limits.</div></div></section></div>
<div class="cols2"><section><div class="ph"><h2>Recent calls</h2><a href="/pricing" style="font-size:12px">Prices</a></div><div class="scroll"><table><thead><tr><th>Tool</th><th class="n">Cost</th><th class="n">When</th></tr></thead><tbody id="use"></tbody></table></div></section>
<section><div class="ph"><h2>Top-ups</h2></div><div class="scroll"><table><thead><tr><th class="n">Amount</th><th>Chain</th><th>Transaction</th><th class="n">When</th></tr></thead><tbody id="tops"></tbody></table></div></section></div></div>
<div class="note" id="msg" style="min-height:20px">Loading...</div>"#,
        code("c-key", &format!("curl -s '{base}/api/v1/pools?chain=base' -H 'x-api-key: YOUR_KEY'")));
    ok(pg.render(&body), "no-store")
}
