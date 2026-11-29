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
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">{refresh}<title>{}</title><link rel="preconnect" href="https://fonts.gstatic.com" crossorigin><link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=IBM+Plex+Mono:wght@400;500&family=IBM+Plex+Sans:wght@400;600;700&display=swap"><style>{STYLE}</style></head><body><div class="top"><a href="/w">BTB</a><span>Slips</span></div>{body}</body></html>"#,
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

// ---- action slips: /s/{plan}.{sig} ----

/// `/s` with the plan after `#` (how btb.finance sign links carry it): one line of script moves it into the path.
pub fn action_redirect() -> String {
    page(
        "BTB slip",
        None,
        r#"<main class="slip"><div class="head"><span class="label">Slip</span><span class="label">BTB</span></div><div class="big">Opening slip...</div><p class="note">If nothing happens, this link has no slip in it. Ask whoever sent it for a new one.</p><script>if(location.hash.length>1)location.replace('/s/'+location.hash.slice(1))</script></main>"#,
    )
}

pub fn action_error(title: &str, message: &str) -> String {
    page(
        title,
        None,
        &format!(r#"<main class="slip"><div class="head"><span class="label">Slip</span><span class="label">BTB</span></div><div class="box warn"><b>{}</b> {}</div><p class="note"><a href="/w">Read a wallet</a></p></main>"#, esc(title), esc(message)),
    )
}

fn hex_u128(v: &Value) -> u128 {
    let s = v.as_str().unwrap_or("0");
    match s.strip_prefix("0x") {
        Some(h) => u128::from_str_radix(if h.is_empty() { "0" } else { h }, 16).unwrap_or(0),
        None => s.parse().unwrap_or(0),
    }
}

/// The wallet script: connect, check it is the slip's wallet and chain, then send each step not yet signed, in order,
/// reporting each hash (sign_status checks it on chain). The only JavaScript on any slip.
const SIGN_JS: &str = r#"(()=>{const P=JSON.parse(document.getElementById('plan').textContent),b=document.getElementById('sign'),m=document.getElementById('msg');if(!b)return;
const say=t=>{m.textContent=t};const hx=v=>{v=String(v||'0');return v.startsWith('0x')?v:'0x'+BigInt(v).toString(16)};const sleep=t=>new Promise(r=>setTimeout(r,t));
const report=(step,hash)=>fetch('/api/v1/sign-status',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({id:P.id,step,hash})}).catch(()=>{});
b.addEventListener('click',async()=>{const eth=window.ethereum;if(!eth){say('No wallet in this browser. Open this link inside your wallet app, or in a browser with a wallet extension.');return}
b.disabled=true;try{const [a]=await eth.request({method:'eth_requestAccounts'});
if(!a||a.toLowerCase()!==P.wallet.toLowerCase()){say('This slip is for '+P.wallet+'. Switch to that account in your wallet and press Sign again.');b.disabled=false;return}
const cid='0x'+Number(P.chainId).toString(16);if((await eth.request({method:'eth_chainId'}))!==cid){say('Switching network in your wallet...');await eth.request({method:'wallet_switchEthereumChain',params:[{chainId:cid}]})}
for(const s of P.steps){if(s.done)continue;say('Step '+s.n+' of '+P.steps.length+': confirm it in your wallet.');
const h=await eth.request({method:'eth_sendTransaction',params:[{from:a,to:s.to,data:s.data||'0x',value:hx(s.value)}]});await report(s.n,h);say('Step '+s.n+' sent. Waiting for it to confirm...');
for(let i=0;i<150;i++){const r=await eth.request({method:'eth_getTransactionReceipt',params:[h]}).catch(()=>null);if(r){if(r.status==='0x0'){say('Step '+s.n+' failed on chain. Nothing after it was sent.');setTimeout(()=>location.reload(),2500);return}break}await sleep(2000)}}
say('All signed. Checking on chain...');setTimeout(()=>location.reload(),1500)}catch(e){say(e&&e.code===4001?'Cancelled in your wallet. Nothing was sent.':'Stopped: '+((e&&(e.shortMessage||e.message))||e));b.disabled=false}})})();"#;

/// The action slip: what the link will do, each step's dry run and, once signed, the stamped receipt.
pub fn action(token: &str, plan: &Value, status: Option<&Value>) -> String {
    let chain_id = plan["chainId"].as_i64().unwrap_or(0);
    let solana = plan["vm"] == "solana";
    let chain = if solana { "Solana".to_string() } else { crate::portfolio::chain_label(chain_id) };
    let native = crate::txstatus::native_symbol(chain_id).unwrap_or("ETH");
    let wallet = plan["wallet"].as_str().unwrap_or("");
    let steps: Vec<Value> = plan["steps"].as_array().cloned().unwrap_or_default();
    let st_steps: Vec<Value> = status.and_then(|s| s["steps"].as_array().cloned()).unwrap_or_default();
    let done = status.is_some_and(|s| s["done"] == true);
    let failed = st_steps.iter().any(|s| s["status"] == "failed");
    let expired = chrono::Utc::now().timestamp_millis() > plan["exp"].as_i64().unwrap_or(0);
    let has_swap = steps.iter().any(|s| !s["swap"].is_null());

    let stamp = if done {
        r#"<div style="align-self:flex-start;border:3px solid var(--stamp);color:var(--stamp);font-family:'IBM Plex Mono',monospace;font-weight:500;font-size:22px;letter-spacing:.12em;padding:6px 14px;transform:rotate(-4deg)">SIGNED</div>"#
    } else if failed {
        r#"<div style="align-self:flex-start;border:3px solid var(--stamp);color:var(--stamp);font-family:'IBM Plex Mono',monospace;font-weight:500;font-size:22px;letter-spacing:.12em;padding:6px 14px;transform:rotate(-4deg)">FAILED</div>"#
    } else if expired {
        r#"<div style="align-self:flex-start;border:3px solid var(--muted);color:var(--muted);font-family:'IBM Plex Mono',monospace;font-weight:500;font-size:22px;letter-spacing:.12em;padding:6px 14px;transform:rotate(-4deg)">EXPIRED</div>"#
    } else {
        ""
    };
    let kind = if done || failed { "Receipt" } else { "Action slip" };
    let mut body = format!(
        r#"<main class="slip"><div class="head"><span class="label">{kind}</span><span class="label">BTB</span></div>{stamp}<div><div class="big" style="font-size:30px">{}</div><p class="note">For wallet <span class="mono">{}</span> on {}.</p></div>"#,
        esc(plan["title"].as_str().unwrap_or("Transaction")),
        esc(&short(wallet)),
        esc(&chain)
    );

    body.push_str(r#"<section><div class="label">Steps</div><div class="rows">"#);
    let mut js_steps = Vec::new();
    for (i, s) in steps.iter().enumerate() {
        let n = i + 1;
        let st = st_steps.iter().find(|x| x["step"].as_u64() == Some(n as u64));
        let state = st.and_then(|x| x["status"].as_str()).unwrap_or("not_signed_yet");
        let value = hex_u128(&s["value"]);
        let mut sub = Vec::new();
        if !solana {
            sub.push(format!("to {}", short(s["to"].as_str().unwrap_or(""))));
        }
        if value > 0 {
            sub.push(format!("sends {} {native}", amount(&format!("{}", value as f64 / 1e18))));
        }
        match s["dryRun"].as_str() {
            Some("passed") => sub.push("checked: it will go through".into()),
            Some("after-previous") => sub.push("runs after the step before".into()),
            Some("reverted") => sub.push(format!("check failed: {}", s["dryRunNote"].as_str().unwrap_or("it would revert"))),
            _ => {}
        }
        let right = match state {
            "confirmed" => match st.and_then(|x| x["link"].as_str()) {
                Some(l) if l.starts_with("https://") => format!(r#"<a href="{}">Done</a>"#, esc(l)),
                _ => "Done".into(),
            },
            "failed" => "Failed".into(),
            "pending" | "unknown" => "Sent".into(),
            _ => "To sign".into(),
        };
        body.push_str(&format!(
            r#"<div class="row"><span>{n}. {} <span class="sub">{}</span></span><span>{right}</span></div>"#,
            esc(s["label"].as_str().unwrap_or("Transaction")),
            esc(&sub.join(", "))
        ));
        js_steps.push(serde_json::json!({ "n": n, "to": s["to"], "data": s["data"], "value": s["value"], "done": matches!(state, "confirmed" | "pending" | "unknown") }));
    }
    body.push_str("</div></section>");

    if done {
        body.push_str(r#"<p class="note">Every step confirmed on chain. This link now stays as the receipt.</p>"#);
    } else if expired {
        body.push_str(r#"<div class="box">This slip expired (slips last 15 minutes, so prices and amounts stay fresh). Ask for a new one.</div>"#);
    } else if solana || has_swap {
        // Solana steps are rebuilt at signing time and swap quotes refreshed: the full sign page does both.
        body.push_str(&format!(
            r#"<a class="box" style="display:block;text-align:center;background:var(--ink);color:var(--paper);text-decoration:none;font-weight:600" href="https://btb.finance/sign#{}">Sign on btb.finance</a><p class="note">{}</p>"#,
            esc(token),
            if solana { "Solana steps are built fresh when you sign there." } else { "The swap price is refreshed when you sign there." }
        ));
    } else {
        let plan_js = serde_json::json!({ "id": plan["id"], "wallet": wallet, "chainId": chain_id, "steps": js_steps }).to_string().replace('<', "\\u003c");
        body.push_str(&format!(
            r#"<button id="sign" type="button" style="background:var(--stamp)">Sign in wallet</button><p id="msg" class="note" role="status" aria-live="polite">Your wallet shows each step before anything is sent. Only {} can sign this slip.</p><script type="application/json" id="plan">{plan_js}</script><script>{SIGN_JS}</script>"#,
            esc(&short(wallet))
        ));
    }
    body.push_str(&format!(
        r#"<p class="note">Anyone with this link sees the same slip. Nothing moves until the wallet owner signs. Not financial advice.</p><p class="note"><a href="/w/{}">See this wallet</a></p></main>"#,
        esc(wallet)
    ));
    page(&format!("{kind}: {}", plan["title"].as_str().unwrap_or("BTB")), if !done && !failed && st_steps.iter().any(|s| s["status"] == "pending") { Some(6) } else { None }, &body)
}

// ---- pool slips: /p/{chain}/{pool} ----

fn pct(v: &Value) -> String {
    v.as_f64().map(|x| if x >= 100.0 { format!("{x:.0}%") } else { format!("{x:.2}%") }).unwrap_or_else(|| "n/a".into())
}

/// A pool from pool_details, and the form that builds an Add LP slip for a wallet.
pub fn pool(chain: &str, id: &str, d: &Value, error: Option<&str>, form: &std::collections::HashMap<String, String>) -> String {
    let pair = d["pair"].as_str().unwrap_or("Pool");
    let tokens: Vec<String> = d["tokens"].as_array().into_iter().flatten().filter_map(|t| t["symbol"].as_str().map(String::from)).collect();
    let mut body = format!(
        r#"<main class="slip"><div class="head"><span class="label">Pool slip</span><span class="label">BTB</span></div><div><div class="big" style="font-size:34px">{}</div><p class="note">{} on {}. Fee {}.</p></div>"#,
        esc(pair),
        esc(d["dex"].as_str().unwrap_or("")),
        esc(d["chain"].as_str().unwrap_or(chain)),
        d["feePct"].as_f64().map(|f| format!("{f}%")).unwrap_or_else(|| "n/a".into())
    );
    let mut facts = vec![
        ("APR".to_string(), d["aprKind"].as_str().unwrap_or("").to_string(), pct(&d["aprPct"])),
        ("Liquidity".to_string(), String::new(), usd(num(&d["tvlUsd"]))),
        ("Traded today".to_string(), String::new(), usd(num(&d["volume24hUsd"]))),
        ("Fees today".to_string(), String::new(), usd(num(&d["fees24hUsd"]))),
    ];
    if let Some(v) = d["vsHoldPct"].as_f64() {
        facts.push(("Against just holding".into(), format!("last {} days", d["measuredDays"].as_f64().unwrap_or(0.0)), format!("{v:+.2}%")));
    }
    facts.push(("Risk grade".into(), d["riskScore"].as_f64().map(|s| format!("score {s}")).unwrap_or_default(), d["risk"].as_str().unwrap_or("?").to_string()));
    body.push_str(&rows(facts));
    if let Some(n) = d["aprNote"].as_str() {
        // The note is written for agents; people read the row above, not a field name.
        let n = n.replace("Check vsHoldPct (the result against just holding)", "Check the result against just holding (above)");
        body.push_str(&format!(r#"<div class="box">{}</div>"#, esc(&n)));
    }
    let reasons: Vec<&str> = d["riskReasons"].as_array().into_iter().flatten().filter_map(|r| r.as_str()).collect();
    if !reasons.is_empty() {
        body.push_str(r#"<section><div class="label">Why this grade</div><div class="rows">"#);
        for r in reasons {
            // "−5: TVL under $10M" reads as points off, then the reason.
            let (pts, why) = r.split_once(": ").unwrap_or(("", r));
            body.push_str(&format!(r#"<div class="row"><span>{}</span><span>{}</span></div>"#, esc(why), esc(&pts.replace('\u{2212}', "minus "))));
        }
        body.push_str("</div></section>");
    }
    if let Some(e) = error {
        body.push_str(&format!(r#"<div class="box warn"><b>{}</b></div>"#, esc(e)));
    }
    if d["canAddOnBtb"] == true && tokens.len() == 2 {
        let v = |k: &str| esc(form.get(k).map(String::as_str).unwrap_or(""));
        let picked = form.get("token").cloned().unwrap_or_else(|| tokens[1].clone());
        let range = form.get("range").cloned().unwrap_or_else(|| "5".into());
        let opt = |val: &str, label: &str, cur: &str| format!(r#"<option value="{}"{}>{}</option>"#, esc(val), if val == cur { " selected" } else { "" }, esc(label));
        body.push_str(&format!(
            r#"<section><div class="label">Add liquidity</div><form action="/p/{}/{}/add" method="get" style="margin-top:8px"><label class="label" for="wallet" style="flex-basis:100%">Your wallet</label><input id="wallet" name="wallet" value="{}" placeholder="0x..." autocomplete="off" spellcheck="false" required><label class="label" for="amount" style="flex-basis:100%">Amount</label><input id="amount" name="amount" value="{}" inputmode="decimal" placeholder="100" required style="flex:1 1 120px"><select name="token" aria-label="Token" style="min-height:44px;border:1px solid var(--ink);background:#fff;font:inherit;padding:0 10px">{}{}</select><label class="label" for="range" style="flex-basis:100%">Price range</label><select id="range" name="range" style="flex:1 1 100%;min-height:44px;border:1px solid var(--ink);background:#fff;font:inherit;padding:0 10px">{}{}{}{}</select><button type="submit" style="flex-basis:100%">Write the slip</button></form><p class="note">BTB works out the other token's amount, any approvals, and a dry run. You review it on the next slip, then sign.</p></section>"#,
            esc(chain), esc(id), v("wallet"), v("amount"),
            opt(&tokens[0], &tokens[0], &picked), opt(&tokens[1], &tokens[1], &picked),
            opt("2", "Narrow, about 2% each way", &range), opt("5", "Normal, about 5% each way", &range), opt("10", "Wide, about 10% each way", &range), opt("full", "Full range", &range),
        ));
    } else if let Some(l) = d["link"].as_str().filter(|l| l.starts_with("https://")) {
        body.push_str(&format!(r#"<div class="box">BTB cannot add to this pool from a slip yet. <a href="{}">Open it on btb.finance</a>.</div>"#, esc(l)));
    }
    body.push_str(r#"<p class="note">Figures from BTB's pool data. Not financial advice.</p></main>"#);
    page(&format!("{pair} pool slip"), None, &body)
}

/// `/`: paste a wallet, or open one of the busiest pools.
pub fn front(pools: &[Value]) -> String {
    let mut body = String::from(r#"<main class="slip"><div class="head"><span class="label">BTB</span><span class="label">Slips</span></div><div><div class="big">Your money, one slip at a time.</div><p class="note">Every page here is one answer from BTB: a wallet, a pool, or an action to sign. Share any of them as a link.</p></div><form action="/w" method="get"><label class="label" for="wallet" style="flex-basis:100%">Read a wallet</label><input id="wallet" name="wallet" placeholder="0x... or a Solana address" autocomplete="off" spellcheck="false" required><button type="submit">Read</button></form>"#);
    if !pools.is_empty() {
        body.push_str(r#"<section><div class="label">Busiest pools today</div><p class="note">Most fees earned in the last day, risk grade C or better, at least $1M of liquidity.</p><div class="rows">"#);
        for p in pools {
            let key = p["key"].as_str().unwrap_or("");
            let Some((chain, id)) = key.split_once(':') else { continue };
            body.push_str(&format!(
                r#"<div class="row"><span><a href="/p/{}/{}">{}</a> <span class="sub">{} on {}, grade {}</span></span><span>{}</span></div>"#,
                esc(chain), esc(id),
                esc(p["pair"].as_str().unwrap_or("?")),
                esc(p["dex"].as_str().unwrap_or("")), esc(p["chain"].as_str().unwrap_or("")), esc(p["risk"].as_str().unwrap_or("?")),
                pct(&p["aprPct"])
            ));
        }
        body.push_str("</div></section>");
    }
    body.push_str(r#"<p class="note"><a href="/launch">Launch a coin</a>, free.</p><p class="note">Read only until you sign. Not financial advice. For AI agents: the same answers are at /api/mcp and /api/v1.</p></main>"#);
    page("BTB", None, &body)
}

/// `/launch`: make a coin. The form builds the launch with build_token_launch (or build_pump_launch) and goes to its
/// action slip, where the creator signs.
pub fn launch(error: Option<&str>, form: &std::collections::HashMap<String, String>) -> String {
    let v = |k: &str| esc(form.get(k).map(String::as_str).unwrap_or(""));
    let cur = form.get("launchpad").cloned().unwrap_or_else(|| "clanker".into());
    let opt = |val: &str, label: &str| format!(r#"<option value="{val}"{}>{}</option>"#, if val == cur { " selected" } else { "" }, esc(label));
    let err = error.map(|e| format!(r#"<div class="box warn"><b>{}</b></div>"#, esc(e))).unwrap_or_default();
    let field = |id: &str, label: &str, extra: &str| format!(r#"<label class="label" for="{id}" style="flex-basis:100%">{label}</label><input id="{id}" name="{id}" value="{}" {extra}>"#, v(id));
    page(
        "Launch a coin",
        None,
        &format!(
            r#"<main class="slip"><div class="head"><span class="label">Launch slip</span><span class="label">BTB</span></div><div><div class="big">Make a coin. Free.</div><p class="note">BTB charges nothing to launch or to claim your fees. It keeps a share of the creator fees the launchpad pays.</p></div>{err}<form action="/launch/build" method="get"><label class="label" for="launchpad" style="flex-basis:100%">Where</label><select id="launchpad" name="launchpad" style="flex:1 1 100%;min-height:44px;border:1px solid var(--ink);background:#fff;font:inherit;padding:0 10px">{}{}{}{}{}</select>{}{}{}{}{}<button type="submit" style="flex-basis:100%">Write the slip</button></form><p class="note">You review the launch on the next slip and sign it in your wallet. The picture is optional.</p></main>"#,
            opt("clanker", "Clanker, on Base"),
            opt("zora", "Zora, on Base"),
            opt("pons", "Pons, on Robinhood Chain"),
            opt("flap", "Flap, on BNB Chain"),
            opt("pump", "Pump, on Solana"),
            field("wallet", "Your wallet (0x..., or Solana for Pump)", r#"autocomplete="off" spellcheck="false" required"#),
            field("name", "Coin name", r#"maxlength="32" required"#),
            field("symbol", "Ticker", r#"maxlength="10" required style="flex:1 1 140px""#),
            field("description", "One line about it", r#"maxlength="500""#),
            field("imageUrl", "Picture link (https or ipfs, optional)", r#"autocomplete="off""#),
        ),
    )
}
