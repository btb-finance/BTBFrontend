//! The watch app (`/watch`): its own small app, not the site made smaller. Black screen, one thing at a time: the total
//! first, then a short menu, and each row opens its own screen. Any screen up to 280px wide is sent here (`THEME_JS`).
//!
//! All screens of the portfolio come in one answer and switch with plain links (`:target`), so a tap opens at once.
//! It only reads: a watch browser has no wallet to sign with. Every number comes from an API tool.

use super::portfolio_page::{dollars, num, sig};
use super::*;

const STYLE: &str = r#"<style>
*{box-sizing:border-box;margin:0;-webkit-tap-highlight-color:transparent}
:root{--g:#32d74b;--o:#ff9f0a;--b:#7c9bff;--m:#98989f;--c:#1c1c1e;--x:8px;color-scheme:dark}
html{background:#000;-webkit-text-size-adjust:100%;scrollbar-width:none}html::-webkit-scrollbar{display:none}
body{background:#000;color:#fff;font:400 15px/1.25 -apple-system,"SF Compact Text",system-ui,Roboto,sans-serif;font-variant-numeric:tabular-nums;overflow-x:hidden}
a{color:inherit;text-decoration:none}
.v{display:none;padding:6px var(--x) 28px}.v:target,#home{display:block}body:has(.v:target) #home:not(:target){display:none}body.in #home{display:none}
.hero{min-height:calc(100vh - 6px);min-height:calc(100dvh - 6px);display:flex;flex-direction:column;align-items:center;justify-content:center;text-align:center;gap:3px;padding-bottom:20px}
.hero small{color:var(--m);font-size:13px}.hero .big{font-size:clamp(30px,19vw,44px);font-weight:600;letter-spacing:-.03em;line-height:1.05}.hero .big.l{font-size:clamp(26px,15.5vw,36px)}
.pill{font-size:13px;font-weight:600;border-radius:99px;padding:3px 10px;margin-top:5px;background:#1c1c1e}.g{color:var(--g)}.o{color:var(--o)}.r{color:#ff6961}.m{color:var(--m)}
.top{display:flex;align-items:center;gap:4px;min-height:30px;margin-bottom:4px;color:var(--b);font-size:15px;font-weight:600}
.row{display:flex;align-items:center;justify-content:space-between;gap:8px;min-height:50px;padding:8px 12px;margin-bottom:5px;background:var(--c);border-radius:var(--r)}a.row:active{background:#2c2c2e}
.row>*{min-width:0}.row b{display:block;font-weight:600;font-size:15px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}.row small{display:block;color:var(--m);font-size:12px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}.row small.g{color:var(--g)}.row small.o{color:var(--o)}
.row>:first-child{flex:1}.row>:last-child{flex:none;text-align:right;font-weight:600}
.two{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:1px 8px;align-content:center}.two>:first-child{display:contents}.two b{grid-column:1/-1}.two small{align-self:center}
.note{color:var(--m);font-size:13px;text-align:center;padding:8px 6px}
.dial{position:relative;width:min(62vw,150px);margin:0 auto}.dial svg{display:block;width:100%}.dial div{position:absolute;inset:0;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:1px}.dial b{font-size:22px;font-weight:600;letter-spacing:-.02em}.dial small{font-size:12px;font-weight:600}
h1{font-size:17px;text-align:center;line-height:1.2}.sub{color:var(--m);font-size:12px;text-align:center;margin-bottom:4px}
.kv{display:flex;justify-content:space-between;gap:8px;padding:7px 6px;border-top:1px solid #2c2c2e;font-size:14px}.kv span{color:var(--m)}
form{display:grid;gap:6px;margin-top:8px}input{width:100%;height:42px;border:0;border-radius:var(--r-in);background:var(--c);color:#fff;font:inherit;font-size:16px;text-align:center;outline-offset:-2px}
.btn{display:block;width:100%;min-height:42px;border:0;border-radius:99px;background:var(--b);color:#000;font-family:inherit;font-size:15px;font-weight:600;line-height:1.2;text-align:center;padding:11px 12px}.btn.q{background:var(--c);color:#fff;margin-top:6px}.btn:disabled{opacity:.6}
@keyframes p{50%{opacity:.35}}.wait{animation:p 1.4s infinite}
@media (max-width:170px){.dial b{font-size:18px}.dial small{font-size:10px}.dial{width:66vw}.row{padding:8px 10px;gap:5px}.row b,.row>:last-child{font-size:14px;letter-spacing:-.02em}}
/* Round: as wide as it is high. Rows stay inside the circle, titles sit in the middle, room to scroll the ends past the curve. */
@media (min-aspect-ratio:19/20) and (max-aspect-ratio:20/19){:root{--x:9vw}.v{padding-top:5vw;padding-bottom:26vw}#home{padding-top:0}.top{justify-content:center}.hero{min-height:100vh;min-height:100dvh;padding-bottom:0}.row{border-radius:var(--r);padding:8px 13px;gap:5px}.row b,.row>:last-child{font-size:14px;letter-spacing:-.02em}}
</style>"#;

/// Fills the page in while the wallet is still being read, and again when the watch is raised after a minute or more.
const JS: &str = r#"<script>(function(){
var a=document.getElementById('app'),at=Date.now();
document.addEventListener('btb:checkedin',function(e){var m=document.getElementById('ckmsg'),b=m&&m.closest('[data-load]');if(!b)return;e.preventDefault();fetch(b.dataset.load,{cache:'no-store'}).then(function(r){return r.ok?r.text():''}).then(function(t){if(t)b.innerHTML=t}).catch(function(){})});
function get(){fetch('/watch/data'+(a.dataset.demo?'?demo=1':''),{cache:'no-store'}).then(function(r){if(!r.ok)throw 0;var st=r.headers.get('x-pf');return r.text().then(function(t){at=Date.now();var y=scrollY,h=location.hash;a.innerHTML=t;a.dataset.state=st;if(h){location.replace('#');location.replace(h)}scrollTo(0,y);lazy();if(st!=='ready')setTimeout(get,3000)})}).catch(function(){setTimeout(get,8000)})}
function lazy(){var id=location.hash.slice(1),e=id&&document.getElementById(id);document.body.classList.toggle('in',!!e&&id!=='home');var b=e&&e.querySelector('[data-load]');if(!b||b.dataset.on)return;b.dataset.on=1;
fetch(b.dataset.load,{cache:'no-store'}).then(function(r){if(!r.ok)throw 0;return r.text()}).then(function(t){b.innerHTML=t}).catch(function(){b.dataset.on='';b.innerHTML='<p class="note">Could not load. Go back and try again.</p>'})}
addEventListener('hashchange',function(){lazy();scrollTo(0,0)});
document.addEventListener('visibilitychange',function(){if(!document.hidden&&a.dataset.state==='ready'&&Date.now()-at>60000)get()});
document.addEventListener('submit',function(e){var f=e.target.closest('#wf');if(!f)return;e.preventDefault();var w=f.w.value.trim(),k=/^0x[0-9a-fA-F]{40}$/.test(w)?'btb_wallet':/^[1-9A-HJ-NP-Za-km-z]{32,44}$/.test(w)?'btb_sol':/^0x[0-9a-fA-F]{64}$/.test(w)?'btb_sui':'';
if(!k){document.getElementById('wm').textContent='That is not a wallet address. Check it and try again.';return}
document.cookie='btb_wallet=; path=/; max-age=0';document.cookie='btb_sol=; path=/; max-age=0';document.cookie='btb_sui=; path=/; max-age=0';document.cookie=k+'='+w+'; path=/; max-age=31536000; SameSite=Lax';location.href='/watch'});
lazy();if(a.dataset.state!=='ready')setTimeout(get,1200)})();</script>"#;

fn shell(state: &str, demo: bool, inner: &str) -> String {
    format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover"><meta name="disabled-adaptations" content="watch"><meta name="theme-color" content="rgb(0,0,0)"><meta name="robots" content="noindex"><title>BTB</title>{STYLE}</head><body><div id="app" data-state="{state}"{}>{inner}</div>{}{JS}</body></html>"#,
        if demo { r#" data-demo="1""# } else { "" },
        mine_page::CHECKIN_JS
    )
}

fn top(title: &str, back: &str) -> String {
    format!(r##"<a class="top" href="#{back}"><svg width="9" height="15" viewBox="0 0 9 15" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M7.5 1.5l-6 6 6 6"/></svg>{}</a>"##, esc(title))
}

/// A row: name and a line under it on the left, a value on the right. With `to` it opens that screen. A pair of tokens is
/// long, so it gets the whole first line and the value goes under it.
fn row(to: Option<&str>, name: &str, sub: &str, cls: &str, value: &str) -> String {
    let sub = if sub.is_empty() { String::new() } else { format!(r#"<small class="{cls}">{}</small>"#, esc(sub)) };
    let inner = format!("<div><b>{}</b>{sub}</div><div>{}</div>", esc(name), esc(value));
    let two = if name.contains('-') { " two" } else { "" };
    match to {
        Some(t) => format!(r##"<a class="row{two}" href="#{t}">{inner}</a>"##),
        None => format!(r#"<div class="row{two}">{inner}</div>"#),
    }
}

fn wallet_form() -> String {
    r#"<form id="wf"><input name="w" aria-label="Wallet address" placeholder="Wallet address" autocomplete="off" autocapitalize="off" spellcheck="false"><button class="btn">Show it</button></form><p class="note" id="wm">Easier: text yourself your portfolio link and open it here.</p>"#.into()
}

fn welcome() -> String {
    format!(r#"<div class="v" id="home" style="padding-top:22px"><h1>Your portfolio</h1>{}<a class="btn q" href="/watch?demo=1">See a sample</a></div>"#, wallet_form())
}

/// The range as a dial: the ends of the arc are the ends of the range and the dot is the price now.
fn dial(p: &Value) -> String {
    let inr = p["inRange"].as_bool();
    let (word, cls, col) = match inr { Some(false) => ("Out of range", "o", "#ff9f0a"), Some(true) => ("In range", "g", "#32d74b"), None => ("", "m", "#98989f") };
    let pr = &p["price"];
    let at = match (pr["rangeLow"].as_f64(), pr["rangeHigh"].as_f64(), pr["current"].as_f64()) {
        (Some(lo), Some(hi), Some(c)) if hi > lo => Some(((c - lo) / (hi - lo)).clamp(0.0, 1.0)),
        _ => None,
    };
    // 240 degrees of a circle of radius 44 around (50, 50), open at the bottom.
    let xy = |t: f64| { let a = (150.0 + 240.0 * t).to_radians(); (50.0 + 44.0 * a.cos(), 50.0 + 44.0 * a.sin()) };
    let ((x0, y0), (x1, y1)) = (xy(0.0), xy(1.0));
    let dot = at.map(|t| { let (x, y) = xy(t); format!(r##"<circle cx="{x:.1}" cy="{y:.1}" r="6" fill="#fff" stroke="#000" stroke-width="2.5"/>"##) }).unwrap_or_default();
    format!(
        r#"<div class="dial"><svg viewBox="0 0 100 82" aria-hidden="true"><path d="M{x0:.1} {y0:.1}A44 44 0 1 1 {x1:.1} {y1:.1}" fill="none" stroke="{col}" stroke-width="7" stroke-linecap="round"/>{dot}</svg><div><b>{}</b><small class="{cls}">{word}</small></div></div>"#,
        dollars(num(&p["valueUsd"]))
    )
}

fn position(i: usize, p: &Value) -> String {
    let kv = |k: &str, v: String| format!(r#"<div class="kv"><span>{k}</span><b>{}</b></div>"#, esc(&v));
    let mut h = format!(r#"<div class="v" id="p{i}">{}{}<h1>{}</h1><div class="sub">{} · {}</div>"#, top("Positions", "lps"), dial(p), esc(s(p, "pair")), esc(&shown_dex(s(p, "dex"))), esc(s(p, "chain")));
    h.push_str(&kv("Fees", dollars(num(&p["uncollectedFeesUsd"]))));
    let st = &p["staked"];
    if num(&st["earned"]) > 0.0 {
        h.push_str(&kv("Staking reward", st["earnedUsd"].as_f64().map(dollars).unwrap_or_else(|| format!("{} {}", sig(num(&st["earned"])), s(st, "reward")))));
    }
    let pr = &p["price"];
    if let Some(c) = pr["current"].as_f64() {
        h.push_str(&kv("Price now", sig(c)));
    }
    if let (Some(lo), Some(hi)) = (pr["rangeLow"].as_f64(), pr["rangeHigh"].as_f64()) {
        h.push_str(&kv("Range low", sig(lo)));
        h.push_str(&kv("Range high", sig(hi)));
    } else if pr["range"].as_str() == Some("full range") {
        h.push_str(&kv("Range", "Full".into()));
    }
    for (sym, a) in p["amounts"].as_object().into_iter().flatten() {
        h.push_str(&kv(&esc(sym), sig(num(a))));
    }
    h.push_str(r#"<p class="note">To change it, open BTB on your phone or computer.</p></div>"#);
    h
}

fn app_view(o: &Value, demo: bool) -> String {
    let b = &o["breakdown"];
    let list = |k: &str| -> Vec<Value> {
        let mut v = o["holdings"][k].as_array().cloned().unwrap_or_default();
        let usd = |x: &Value| x["valueUsd"].as_f64().unwrap_or_else(|| num(&x["usd"]));
        v.sort_by(|a, b| usd(b).total_cmp(&usd(a)));
        v
    };
    let (lps, toks, protos) = (list("liquidityPools"), list("walletTokens"), list("protocols"));
    let out = lps.iter().filter(|p| p["inRange"] == false).count();
    let (net, chg) = (dollars(num(&o["netWorthUsd"])), num(&o["change24hUsd"]));
    let today = if chg.abs() < 0.005 {
        r#"<span class="m">No change today</span>"#.to_string()
    } else {
        format!(r#"<span class="{}">{}{} today</span>"#, if chg > 0.0 { "g" } else { "r" }, if chg > 0.0 { "+" } else { "" }, dollars(chg))
    };
    let status = if lps.is_empty() { String::new() } else if out > 0 { format!(r##"<a class="pill o" href="#lps">{out} out of range</a>"##) } else { r##"<a class="pill g" href="#lps">All in range</a>"##.into() };
    let mut h = format!(
        r#"<div class="v" id="home"><div class="hero"><small>{}</small><div class="big{}">{net}</div>{today}{status}</div>"#,
        if demo { "Sample" } else { "Net worth" },
        if net.len() > 7 { " l" } else { "" }
    );
    if !lps.is_empty() {
        h.push_str(&row(Some("lps"), "Positions", &format!("{} open", lps.len()), "", &dollars(num(&b["liquidityPoolsUsd"]))));
    }
    let collect = num(&b["uncollectedFeesUsd"]) + num(&b["stakingRewardsUsd"]);
    if collect >= 0.01 {
        h.push_str(&row(Some("fees"), "To collect", "Fees, rewards", "", &dollars(collect)));
    }
    if !toks.is_empty() {
        h.push_str(&row(Some("toks"), "Wallet", &ui::count(toks.len(), "token"), "", &dollars(num(&b["walletUsd"]))));
    }
    if !protos.is_empty() {
        h.push_str(&row(Some("protos"), "Protocols", &format!("{} in use", protos.len()), "", &dollars(num(&b["protocolsUsd"]))));
    }
    if num(&b["debtUsd"]) > 0.0 {
        h.push_str(&row(None, "Debt", "", "", &dollars(num(&b["debtUsd"]))));
    }
    h.push_str(&row(Some("mine"), "Rewards", "Daily check in", "", ""));
    h.push_str(&row(Some("pools"), "Top pools", "Low risk, most fees", "", ""));
    h.push_str(&row(Some("wallet"), "Change wallet", "", "", ""));
    h.push_str("</div>");

    h.push_str(&format!(r#"<div class="v" id="lps">{}"#, top("Positions", "home")));
    for (i, p) in lps.iter().enumerate() {
        let (word, cls) = match p["inRange"].as_bool() { Some(false) => ("Out of range", "o"), Some(true) => ("In range", "g"), None => ("", "") };
        h.push_str(&row(Some(&format!("p{i}")), s(p, "pair"), word, cls, &dollars(num(&p["valueUsd"]))));
    }
    h.push_str("</div>");
    h.extend(lps.iter().enumerate().map(|(i, p)| position(i, p)));

    h.push_str(&format!(r#"<div class="v" id="fees">{}"#, top("To collect", "home")));
    for (i, p) in lps.iter().enumerate() {
        let x = num(&p["uncollectedFeesUsd"]) + num(&p["staked"]["earnedUsd"]);
        if x >= 0.01 {
            h.push_str(&row(Some(&format!("p{i}")), s(p, "pair"), &shown_dex(s(p, "dex")), "", &dollars(x)));
        }
    }
    h.push_str(r#"<p class="note">Collect it on your phone or computer.</p></div>"#);

    h.push_str(&format!(r#"<div class="v" id="toks">{}"#, top("Wallet", "home")));
    // A wallet can hold hundreds of worthless tokens: the biggest ones are what fits a watch.
    h.extend(toks.iter().take(25).map(|t| row(None, s(t, "symbol"), s(t, "chain"), "", &dollars(num(&t["usd"])))));
    if toks.len() > 25 {
        h.push_str(&format!(r#"<p class="note">The 25 biggest of {}.</p>"#, toks.len()));
    }
    h.push_str("</div>");
    h.push_str(&format!(r#"<div class="v" id="protos">{}"#, top("Protocols", "home")));
    h.extend(protos.iter().map(|p| row(None, s(p, "protocol"), s(p, "category"), "", &dollars(num(&p["usd"])))));
    h.push_str("</div>");
    h + &rest()
}

/// The screens that do not depend on the wallet's portfolio; the first two load when opened.
fn rest() -> String {
    let lazy = |id: &str, title: &str| format!(r#"<div class="v" id="{id}">{}<div data-load="/watch/{id}"><p class="note wait">Loading</p></div></div>"#, top(title, "home"));
    format!(r#"{}{}<div class="v" id="wallet">{}{}</div>"#, lazy("mine", "Rewards"), lazy("pools", "Top pools"), top("Change wallet", "home"), wallet_form())
}

/// What the watch can show right now: the state, and the screens.
fn view(app: &App, h: &HeaderMap, demo: bool) -> (&'static str, String) {
    if demo {
        return ("ready", app_view(&portfolio_page::sample_overview(), true));
    }
    let (state, o) = portfolio_page::connected_overview(app, h);
    match (state, o) {
        ("none", _) => ("ready", welcome()),
        (st, Some(o)) => (st, app_view(&o, false)),
        _ => ("loading", format!(r#"<div class="v" id="home"><div class="hero"><small class="wait">Reading your wallet</small><div class="big wait m">$ ...</div><small>The first time can take a minute</small></div></div>{}"#, rest())),
    }
}

pub async fn page(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let demo = q(&qm, "demo") == "1";
    if !demo {
        portfolio_page::look_first(&app, &h).await;
    }
    let (state, inner) = view(&app, &h, demo);
    ok(shell(state, demo, &inner), "no-store")
}

pub async fn data(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let demo = q(&qm, "demo") == "1";
    if !demo {
        portfolio_page::look_first(&app, &h).await;
    }
    let (state, inner) = view(&app, &h, demo);
    (StatusCode::OK, [("content-type", "text/html; charset=utf-8"), ("cache-control", "no-store"), ("x-pf", state)], inner).into_response()
}

pub async fn mine(State(app): State<App>, h: HeaderMap) -> Response {
    let wallet = cookie_wallet(&h).filter(|w| is_evm(w));
    let a = match &wallet { Some(w) => args(&[("wallet", json!(w))]), None => Map::new() };
    let r = match api(&app, "btb_rewards", a).await {
        Ok(r) => r,
        Err(_) => return StatusCode::BAD_GATEWAY.into_response(),
    };
    let mut out = String::new();
    let w = &r["wallet"];
    if wallet.is_some() && w["checkedInToday"].is_boolean() {
        let done = w["checkedInToday"] == true;
        out.push_str(&format!(
            r#"<h1>{}</h1><p class="note" id="ckmsg">{}</p>{}"#,
            if done { "Checked in".to_string() } else { format!("+{} XP", mine_page::big(num(&w["nextCheckInXp"]))) },
            if done { format!("Day {} streak", mine_page::big(num(&w["streak"]))) } else { "Check in once a day".into() },
            if done { "" } else { r#"<button class="btn" data-checkin style="margin-bottom:8px">Check in</button>"# }
        ));
    }
    if wallet.is_some() && w.is_object() {
        out.push_str(&row(None, "Your XP", "This week", "", &mine_page::big(num(&w["xpThisWeek"]))));
        out.push_str(&row(None, "Your share", &format!("{} BTB", mine_page::big(num(&w["estimatedBtb"]))), "", &dollars(num(&w["estimatedUsd"]))));
    }
    out.push_str(&row(None, "Pot", &format!("{} BTB", mine_page::big(num(&r["potBtb"]))), "", &dollars(num(&r["potUsd"]))));
    out.push_str(&row(None, "Pays in", "Every Friday", "", &mine_page::countdown(num(&r["hoursLeft"]))));
    super::swap_page::fragment(out)
}

pub async fn pools(State(app): State<App>) -> Response {
    let a = args(&[("sortBy", json!("fees")), ("limit", json!(10)), ("minTvlUsd", json!(1_000_000)), ("maxRisk", json!("B"))]);
    match api(&app, "top_pools", a).await {
        Ok(r) => {
            let rows: String = r["pools"].as_array().into_iter().flatten().map(|p| row(None, s(p, "pair"), s(p, "chain"), "", &format!("{:.0}%", num(if shown_real(p).is_object() { &shown_real(p)["aprPct"] } else { &p["aprPct"] })))).collect();
            super::swap_page::fragment(format!(r#"{rows}<p class="note">Yearly rate at today's fees. It changes.</p>"#))
        }
        Err(_) => StatusCode::BAD_GATEWAY.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_link_on_the_watch_opens_a_screen_that_exists() {
        let h = app_view(&portfolio_page::sample_overview(), true);
        for id in h.split("href=\"#").skip(1).filter_map(|x| x.split('"').next()) {
            assert!(h.contains(&format!("id=\"{id}\"")), "no screen {id}");
        }
        for want in ["$97.33", "WETH-USDC", "To collect", "Protocols"] {
            assert!(h.contains(want), "missing {want}");
        }
        assert!(h.contains(&format!("{} out of range", portfolio_page::sample_overview()["holdings"]["liquidityPools"].as_array().unwrap().iter().filter(|p| p["inRange"] == false).count())));
    }

    #[test]
    fn names_from_the_chain_cannot_break_the_page() {
        let mut o = portfolio_page::sample_overview();
        o["holdings"]["walletTokens"][0]["symbol"] = json!("<script>x");
        o["holdings"]["liquidityPools"][0]["amounts"] = json!({ "<img src=x>": 1.0 });
        let h = app_view(&o, false);
        assert!(!h.contains("<script>x") && !h.contains("<img"));
    }
}
