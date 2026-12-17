//! The Portfolio pages of the Rust site: `/portfolio` (enter or connect a wallet), `/portfolio/{wallet}` (where it stands and
//! what to do) and `/portfolio/{wallet}/do` (turn one suggested action into a sign link).
//!
//! Like every page here it only calls API tools and formats their answers: `wallet_overview` for the numbers, the build tools
//! for actions. Nothing is signed or sent by this server; the person signs in their own wallet on the sign page.

use super::*;
use axum::http::{HeaderValue, header};

/// Build tools a suggestion may call from this page, each returning a sign link for the wallet.
const BUILDERS: &[&str] = &["build_lend", "build_withdraw", "build_vault_deposit", "build_vault_withdraw", "build_add_liquidity", "build_zap_liquidity", "build_swap", "build_tx"];

fn count(v: &Value) -> usize {
    v.as_array().map(|a| a.len()).unwrap_or(0)
}

/// `/portfolio`: type or connect a wallet.
pub async fn entry(h: HeaderMap, Query(qm): Q) -> Response {
    let typed = q(&qm, "wallet");
    if is_wallet(typed) {
        return redirect(&format!("/portfolio/{typed}"));
    }
    // A wallet this browser connected before goes straight to its page, unless the person asked to change it.
    if q(&qm, "change").is_empty() {
        if cookie_wallet(&h).filter(|w| is_evm(w)).is_some() && cookie_sol(&h).is_some() {
            return redirect("/portfolio/all");
        }
        if let Some(w) = cookie_wallet(&h).filter(|w| is_evm(w)).or_else(|| cookie_sol(&h)) {
            return redirect(&format!("/portfolio/{w}"));
        }
    }
    let pg = Page::new("Portfolio", "portfolio", None);
    let bad_input = !typed.is_empty();
    let body = format!(
        r#"<section class="hero" style="padding:40px 16px"><h1>Your portfolio</h1>
<form class="walletform" method="get" action="/portfolio"><input name="wallet" placeholder="0x... or a Solana address" value="{}" autocomplete="off" spellcheck="false"><button class="btn go" type="submit">Show portfolio</button><button class="btn" type="button" id="connect">Connect wallet</button></form>{}<div id="msg" class="muted" style="margin-top:12px"></div></section>
<style>.walletform{{display:flex;flex-wrap:wrap;gap:8px;justify-content:center;margin-top:16px}}.walletform input{{flex:1 1 320px;max-width:520px;height:46px}}.walletform .btn,.walletform button{{height:46px;padding:0 16px}}.wp{{max-width:640px;margin:12px auto 0}}@media (max-width:640px){{.wp{{font-size:15px;line-height:1.55;text-align:left}}.walletform{{flex-direction:column;align-items:stretch}}.walletform input,.walletform button{{width:100%;max-width:none;height:48px;flex:0 0 auto}}.hero h1{{text-align:left}}}}</style>
"#,
        esc(typed),
        if bad_input { note("That does not look like a wallet address. EVM addresses start with 0x and have 42 characters.", true) } else { String::new() }
    );
    let js = r#"document.getElementById('connect').onclick=async function(){var m=document.getElementById('msg');try{var e=window.ethereum;if(!e){m.textContent='No wallet found in this browser. Paste your address instead, or open this page in your wallet app.';return}var a=(await e.request({method:'eth_requestAccounts'}))[0];document.cookie='btb_wallet='+a+'; path=/; max-age=31536000; SameSite=Lax';location.href='/portfolio/'+a}catch(x){m.textContent='Not connected.'}};"#;
    let mut pg = pg;
    pg.extra_js = Some(js);
    ok(pg.render(&body), "no-store")
}

/// Dollars for a portfolio: cents below $1 ("$0.06"), the shared format above.
pub(super) fn dollars(x: f64) -> String {
    if x.abs() >= 1.0 { usd(x) } else { format!("{}${:.2}", if x < 0.0 { "-" } else { "" }, x.abs()) }
}

fn money_cell(v: &Value) -> String {
    dollars(num(v))
}

/// The first build call of a suggestion, as a link that turns it into a sign link.
fn do_link(wallet: &str, act: &Value) -> Option<String> {
    let step = act.as_array()?.first()?;
    let tool = step["tool"].as_str().filter(|t| BUILDERS.contains(t))?;
    Some(format!("/portfolio/{wallet}/do?tool={tool}&args={}", urlenc(&step["arguments"].to_string())))
}

/// 1234.5 -> "1,235"; 12.34567 -> "12.3457"; 0.000123456 -> "0.000123"; trailing zeros dropped.
pub(super) fn sig(x: f64) -> String {
    let a = x.abs();
    if a == 0.0 {
        return "0".into();
    }
    if a >= 1000.0 {
        return format!("{}{}", if x < 0.0 { "-" } else { "" }, thousands(a.round() as u64));
    }
    let decimals = if a >= 1.0 { 4 } else { ((-a.log10()).ceil() as usize + 3).min(10) };
    let t = format!("{x:.decimals$}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// One liquidity position: value, venue and status, the price range with where the price sits, both token amounts, fees and rewards.
pub(super) fn lp_card(p: &Value, manage: bool) -> String {
    let state = match p["inRange"].as_bool() { Some(true) => r#"<span class="ok">In range</span>"#, Some(false) => r#"<span class="warn">Out of range</span>"#, None => "" };
    let auto = if p["autoManaged"].as_bool() == Some(true) { " · auto" } else { "" };
    let fee = p["feePct"].as_f64().map(|f| format!(r#"<span class="fee">{}%</span>"#, sig(f))).unwrap_or_default();
    let sol = s(p, "chain") == "Solana";
    let id = p["tokenId"].as_str().filter(|t| !t.is_empty()).map(|t| if sol && t.len() > 10 { format!(" · {}..{}", esc(&t[..4]), esc(&t[t.len() - 4..])) } else { format!(" · #{}", esc(t)) }).unwrap_or_default();
    let mut h = format!(
        r#"<div class="lp"><div class="a">{}{fee}</div><div class="v">{}</div><div class="b">{} · {}{id}</div><div class="c">{state}{auto}</div>"#,
        esc(s(p, "pair")), money_cell(&p["valueUsd"]), esc(&shown_dex(s(p, "dex"))), esc(s(p, "chain"))
    );
    // Price range, with the current price marked on it.
    let pr = &p["price"];
    if pr["range"].as_str() == Some("full range") {
        h.push_str(&format!(r#"<div class="rng"><div class="lbl"><span>Full range</span><span>now <b>{}</b></span></div></div>"#, sig(num(&pr["current"]))));
    } else if let (Some(lo), Some(hi), Some(cur)) = (pr["rangeLow"].as_f64(), pr["rangeHigh"].as_f64(), pr["current"].as_f64()) {
        if hi > lo {
            let at = ((cur - lo) / (hi - lo) * 100.0).clamp(0.0, 100.0);
            let out = cur < lo || cur > hi;
            h.push_str(&format!(
                r#"<div class="rng{}"><div class="track"><div class="fill" style="left:0;right:0"></div><i style="left:{at:.1}%"></i></div><div class="lbl"><span>{}</span><span>now <b>{}</b>{}</span><span>{}</span></div></div>"#,
                if out { " out" } else { "" }, sig(lo), sig(cur), if cur < lo { " (below)" } else if cur > hi { " (above)" } else { "" }, sig(hi)
            ));
        }
    }
    // Token 1 and token 2 in the position, and the fees waiting for each.
    let amounts: Vec<String> = p["amounts"].as_object().map(|m| m.iter().map(|(sym, a)| format!("<span><b>{}</b> {}</span>", sig(num(a)), esc(sym))).collect()).unwrap_or_default();
    if !amounts.is_empty() {
        h.push_str(&format!(r#"<div class="tk">{}</div>"#, amounts.concat()));
    }
    // Fees in the same order as the amounts, as bare numbers: the token names are already on the line above.
    let fee_nums: Vec<String> = p["amounts"].as_object().map(|m| m.keys().map(|sym| sig(num(&p["uncollectedFees"][sym.as_str()]))).collect()).unwrap_or_default();
    if num(&p["uncollectedFeesUsd"]) >= 0.01 || fee_nums.iter().any(|n| n != "0") {
        h.push_str(&format!(r#"<div class="tk m"><span>Fees</span><span>{}</span><span>{}</span></div>"#, fee_nums.join(" · "), dollars(num(&p["uncollectedFeesUsd"]))));
    }
    if p["staked"].is_object() && num(&p["staked"]["earned"]) > 0.0 {
        h.push_str(&format!(r#"<div class="tk m"><span>Staked · earned {} {}{}</span></div>"#, sig(num(&p["staked"]["earned"])), esc(s(&p["staked"], "reward")), p["staked"]["earnedUsd"].as_f64().map(|u| format!(" ({})", dollars(u))).unwrap_or_default()));
    }
    // Open the position to collect, remove or close it (only the wallet's own, not a BTB smart wallet's).
    let id = s(p, "tokenId");
    if manage && sol {
        // Withdrawing and collecting on Solana happen on the DEX for now; adding more opens the same Add page.
        let site = if s(p, "dex") == "Orca" { "https://www.orca.so/portfolio" } else { "https://raydium.io/portfolio/?tab=Concentrated" };
        let pool = s(p, "pool").trim_start_matches("solana:");
        h.push_str(&format!(r#"<div class="tk" style="justify-content:flex-end;gap:8px"><a class="btn" href="/pools/solana/{}/add">Add more</a><a class="btn" href="{site}" target="_blank" rel="noopener">Manage on {}</a></div>"#, esc(&urlenc(pool)), esc(s(p, "dex"))));
    } else if manage && !id.is_empty() && s(p, "heldBy") != "BTB smart wallet" {
        let slug = s(p, "chain").split_whitespace().next().unwrap_or("").to_lowercase();
        h.push_str(&format!(r#"<div class="tk" style="justify-content:flex-end"><a class="btn" href="/lp/{}/{}?dex={}">Manage</a></div>"#, esc(&urlenc(&slug)), esc(&urlenc(id)), esc(&urlenc(s(p, "dex")))));
    }
    h.push_str("</div>");
    h
}

/// One compact two-line row: name and value on top, venue and status below.
fn prow(name: &str, sub: &str, value: &str, status: &str) -> String {
    format!(r#"<div class="prow"><div class="a">{}</div><div class="v">{}</div><div class="b">{}</div><div class="c">{}</div></div>"#, esc(name), value, esc(sub), status)
}

pub(super) fn num(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str().and_then(|x| x.parse().ok())).unwrap_or(0.0)
}

/// What the page can show right now for a wallet, without waiting: the state and the HTML.
fn current_view(app: &App, wallet: &str) -> (&'static str, String) {
    match crate::walletcache::peek(app, "wallet_overview", &args(&[("wallet", json!(wallet))])) {
        crate::walletcache::Peek::Ready(o) if o["netWorthUsd"].is_number() => ("ready", render_overview(wallet, &o, false)),
        crate::walletcache::Peek::Ready(o) => ("loading", render_partial(wallet, &o)),
        crate::walletcache::Peek::Partial(t) => ("partial", render_partial(wallet, &t)),
        crate::walletcache::Peek::Loading => ("loading", render_partial(wallet, &Value::Null)),
    }
}

/// `/portfolio/{wallet}`: answers at once. A wallet already read comes out complete; otherwise the page shows what is in
/// and fills the rest in by itself.
pub async fn wallet_page(State(app): State<App>, h: HeaderMap, Path(wallet): Path<String>) -> Response {
    let mut pg = Page::new("Portfolio", "portfolio", Some(&wallet));
    if wallet == "all" && !(cookie_wallet(&h).filter(|w| is_evm(w)).is_some() && cookie_sol(&h).is_some()) {
        return redirect("/portfolio");
    }
    if !is_wallet(&wallet) && wallet != "all" {
        return bad(pg.render(&format!(r#"<section class="bar"><h1>Not a wallet address</h1></section>{}<a class="btn" href="/portfolio?change=1">Try again</a>"#, note("Use an EVM address (0x, 42 characters) or a Solana address.", true))));
    }
    pg.tools.push("wallet_overview");
    pg.tools.push("wallet_approvals");
    pg.tools.push("gas_prices");
    let (state, inner) = if wallet == "all" { combined_view(&app, &h) } else { current_view(&app, &wallet) };
    let js = r#"(function(){
var el=document.getElementById('pf');if(!el)return;var w=el.dataset.w;
function hydrateExtras(){
  var ap=document.getElementById('pf-approvals');
  if(ap&&!ap.dataset.loaded&&w&&w.indexOf('0x')===0){
    ap.dataset.loaded='1';
    fetch('/api/v1/tools/wallet_approvals?chain=all&wallet='+encodeURIComponent(w))
      .then(function(r){return r.json()}).then(function(d){
        var exp=d.exposedByRisk||{};var list=d.approvals||[];
        var h='<div class="pfmeta"><span>High: <b>$'+((exp.high||0).toFixed(2))+'</b></span><span>Medium: <b>$'+((exp.medium||0).toFixed(2))+'</b></span><span>Low: <b>$'+((exp.low||0).toFixed(2))+'</b></span><span>Active: <b>'+(d.activeCount||0)+'</b></span></div>';
        if(!list.length){h+='<div class="pad muted">No active approvals found across '+((d.chainsScanned||7))+' chains.</div>';}
        else{
          h+='<div class="rows">';
          list.slice(0,12).forEach(function(a){
            var args=JSON.stringify({chain:String(a.chainId),to:a.revokeTo,data:a.revokeCalldata,value:'0',summary:'Revoke '+a.token+' approval for '+a.spenderName});
            var href='/portfolio/'+encodeURIComponent(w)+'/do?tool=build_tx&args='+encodeURIComponent(args);
            var cls=a.risk==='high'?'bad':(a.risk==='medium'?'warn':'ok');
            h+='<div class="prow"><div class="a">'+a.token+' <span class="badge '+cls+'">'+a.risk+'</span></div><div class="v">$'+(a.exposedUsd||0).toFixed(2)+'</div><div class="b">'+a.spenderName+' on '+a.chain+(a.unlimited?' (unlimited)':'')+'</div><div class="c"><a class="btn" href="'+href+'">Revoke</a></div></div>';
          });
          h+='</div>';
        }
        ap.innerHTML=h;
      }).catch(function(){ap.innerHTML='<div class="pad muted">Could not load approvals right now.</div>';});
  }
  var gs=document.getElementById('pf-gas');
  if(gs&&!gs.dataset.loaded){
    gs.dataset.loaded='1';
    fetch('/api/v1/tools/gas_prices').then(function(r){return r.json()}).then(function(d){
      var chains=d.chains||[];var hist=d.ethBaseFeeHistoryGwei||[];
      var h='';
      if(hist.length){
        var mx=Math.max.apply(null,hist.concat([0.0001]));
        h+='<div class="gaschart" title="Last 24 Ethereum base fees (gwei)">';
        hist.forEach(function(v){var pct=Math.max(8,Math.round(v/mx*100));h+='<span style="height:'+pct+'%" title="'+v.toFixed(2)+' gwei"></span>';});
        h+='</div><div class="muted" style="font-size:12px;margin:4px 0 10px">Ethereum last '+hist.length+' base fees (max '+mx.toFixed(2)+' gwei)</div>';
      }
      h+='<div class="rows">';
      chains.forEach(function(c){
        var swap=(c.estCostUsd&&c.estCostUsd.swap!=null)?'$'+Number(c.estCostUsd.swap).toFixed(4):'n/a';
        var sub=c.gasPriceGwei!=null?(c.gasPriceGwei+' gwei'):(c.baseFeeLamports!=null?(c.baseFeeLamports+' lamports'):'');
        h+='<div class="prow"><div class="a">'+c.chain+'</div><div class="v">'+swap+'</div><div class="b">'+sub+'</div><div class="c">est. swap</div></div>';
      });
      h+='</div>';
      gs.innerHTML=h;
    }).catch(function(){gs.innerHTML='<div class="pad muted">Could not load gas prices right now.</div>';});
  }
}
hydrateExtras();
if(el.dataset.state==='ready')return;
function poll(){fetch('/portfolio/'+w+'/data',{cache:'no-store'}).then(function(r){var st=r.headers.get('x-pf');return r.text().then(function(h){el.innerHTML=h;el.dataset.state=st;hydrateExtras();if(st!=='ready')setTimeout(poll,3000)})}).catch(function(){setTimeout(poll,5000)})}
setTimeout(poll,1200);
})();"#;
    pg.extra_js = Some(js);
    ok(pg.render(&format!(r#"{}<div id="pf" data-w="{}" data-state="{state}">{inner}</div>"#, wallet_switcher(&h, &wallet), esc(&wallet))), "no-store")
}

/// With an Ethereum and a Solana wallet both connected: tabs for All (the two together), Ethereum and Solana.
fn wallet_switcher(h: &HeaderMap, current: &str) -> String {
    let (Some(e), Some(sol)) = (cookie_wallet(h).filter(|w| is_evm(w)), cookie_sol(h)) else { return String::new() };
    let short = |w: &str| format!("{}...{}", &w[..6.min(w.len())], &w[w.len().saturating_sub(4)..]);
    let tab = |label: &str, href: &str, sub: &str, on: bool| format!(r#"<a class="wtab{}" href="{href}"><b>{label}</b><span>{}</span></a>"#, if on { " on" } else { "" }, esc(sub));
    format!(
        r#"<style>.wsw{{display:flex;gap:8px;margin:12px 0 4px;flex-wrap:wrap}}.wtab{{display:flex;align-items:baseline;gap:8px;padding:8px 16px;border:1px solid var(--line2);border-radius:999px;color:var(--soft)}}.wtab b{{font-weight:600}}.wtab span{{font-family:"JetBrains Mono",ui-monospace,monospace;font-size:12.5px;color:var(--mute)}}.wtab.on{{background:var(--card2);color:var(--text)}}</style><div class="wsw">{}{}{}</div>"#,
        tab("All", "/portfolio/all", "2 wallets", current == "all"),
        tab("Ethereum", &format!("/portfolio/{e}"), &short(&e), current.eq_ignore_ascii_case(&e)),
        tab("Solana", &format!("/portfolio/{sol}"), &short(&sol), current == sol)
    )
}

/// Both wallets as one: the totals added together and the positions, protocols and tokens of both in one list, best first.
fn merge_overviews(evm: &Value, sol: &Value) -> Value {
    let mut m = evm.clone();
    m["netWorthUsd"] = json!(num(&evm["netWorthUsd"]) + num(&sol["netWorthUsd"]));
    for k in ["protocolsUsd", "liquidityPoolsUsd", "walletUsd", "uncollectedFeesUsd", "stakingRewardsUsd", "debtUsd"] {
        m["breakdown"][k] = json!(num(&evm["breakdown"][k]) + num(&sol["breakdown"][k]));
    }
    for k in ["liquidityPools", "protocols", "walletTokens"] {
        let mut v: Vec<Value> = evm["holdings"][k].as_array().cloned().unwrap_or_default();
        v.extend(sol["holdings"][k].as_array().cloned().unwrap_or_default());
        v.sort_by(|a, b| num(&b["usd"]).total_cmp(&num(&a["usd"])));
        m["holdings"][k] = json!(v);
    }
    m
}

/// The "All" tab: both wallets read from the wallet cache; a skeleton until both are in.
fn combined_view(app: &App, h: &HeaderMap) -> (&'static str, String) {
    let (Some(e), Some(sol)) = (cookie_wallet(h).filter(|w| is_evm(w)), cookie_sol(h)) else { return ("loading", render_partial("all", &Value::Null)) };
    let ready = |w: &str| match crate::walletcache::peek(app, "wallet_overview", &args(&[("wallet", json!(w))])) {
        crate::walletcache::Peek::Ready(o) if o["netWorthUsd"].is_number() => Some(o),
        _ => None,
    };
    match (ready(&e), ready(&sol)) {
        // The links on "Could earn more" are for the Ethereum wallet; the Solana overview adds only its totals and holdings.
        (Some(a), Some(b)) => ("ready", render_overview(&e, &merge_overviews(&a, &b), false)),
        _ => ("loading", render_partial("all", &Value::Null)),
    }
}

/// `/portfolio/{wallet}/data`: the same body as an HTML fragment, for the page to poll while it is still filling in.
pub async fn wallet_data(State(app): State<App>, h: HeaderMap, Path(wallet): Path<String>) -> Response {
    if !is_wallet(&wallet) && wallet != "all" {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let (state, inner) = if wallet == "all" { combined_view(&app, &h) } else { current_view(&app, &wallet) };
    (StatusCode::OK, [("content-type", "text/html; charset=utf-8"), ("cache-control", "no-store"), ("x-pf", state)], inner).into_response()
}

/// Shown while the full read is running: the balances if they are in, placeholders for the rest.
fn render_partial(_wallet: &str, t: &Value) -> String {
    let mut body = String::from(STYLE);
    body.push_str(r#"<style>@keyframes pfp{0%,100%{opacity:.35}50%{opacity:.75}}.skel{background:var(--card2);border-radius:8px;animation:pfp 1.2s ease-in-out infinite}.pfload{color:var(--mute);font-size:13px;margin:16px 2px 4px;display:flex;align-items:center;gap:8px}.pfload i{width:8px;height:8px;border-radius:50%;background:var(--gold);animation:pfp 1s ease-in-out infinite}</style>"#);
    body.push_str(r#"<h1 class="sr">Portfolio</h1>"#);
    let toks = t["tokens"].as_array().cloned().unwrap_or_default();
    body.push_str(r#"<div class="strip"><div><div class="skel" style="height:44px"></div></div><div><div class="skel" style="height:44px"></div></div><div><div class="skel" style="height:44px"></div></div><div><div class="skel" style="height:44px"></div></div></div>"#);
    body.push_str(r#"<div class="pfload"><i></i>Reading positions on every chain</div>"#);
    if !toks.is_empty() {
        let mut sorted = toks;
        sorted.sort_by(|a, b| num(&b["usd"]).total_cmp(&num(&a["usd"])));
        let rows: String = sorted.iter().take(15).map(|x| prow(s(x, "symbol"), s(x, "chain"), &money_cell(&x["usd"]), &esc(&amount(s(x, "balance"))))).collect();
        body.push_str(&format!(r#"<div class="pfh"><h2>In the wallet</h2></div><div class="rows">{rows}</div>"#));
    }
    body
}

/// The bell: what needs attention for the wallet this browser connected. The count is the number of warnings; -1 while the wallet is still being read.
pub async fn notifications(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let respond = |count: i64, html: String, worth: Option<f64>| {
        let mut hm = HeaderMap::new();
        if let Some(Ok(v)) = worth.map(|w| HeaderValue::from_str(&dollars(w))) {
            hm.insert("x-networth", v);
        }
        hm.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
        hm.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        if let Ok(v) = HeaderValue::from_str(&count.to_string()) {
            hm.insert("x-count", v);
        }
        (StatusCode::OK, hm, html).into_response()
    };
    if q(&qm, "demo") == "1" {
        let (n, html) = notifications_html(&sample_overview(), true);
        return respond(n as i64, html, Some(num(&sample_overview()["netWorthUsd"])));
    }
    let Some(wallet) = cookie_wallet(&h).filter(|w| is_evm(w)).or_else(|| cookie_sol(&h)) else { return respond(0, r#"<div class="empty">Connect a wallet to get alerts about your positions.</div>"#.into(), None) };
    // With an Ethereum wallet as the main one, a connected Solana wallet adds its worth to the total.
    let sol_worth = if is_evm(&wallet) {
        cookie_sol(&h).and_then(|sw| match crate::walletcache::peek(&app, "wallet_overview", &args(&[("wallet", json!(sw))])) {
            crate::walletcache::Peek::Ready(o) if o["netWorthUsd"].is_number() => Some(num(&o["netWorthUsd"])),
            _ => None,
        })
    } else {
        None
    };
    match crate::walletcache::peek(&app, "wallet_overview", &args(&[("wallet", json!(wallet))])) {
        crate::walletcache::Peek::Ready(o) if o["netWorthUsd"].is_number() => {
            let (n, html) = notifications_html(&o, false);
            respond(n as i64, html, Some(num(&o["netWorthUsd"]) + sol_worth.unwrap_or(0.0)))
        }
        _ => respond(-1, r#"<div class="empty">Reading your wallet...</div>"#.into(), None),
    }
}

/// The notification list for an overview: every warning with its action, then a pointer to the earning suggestions.
fn notifications_html(o: &Value, demo: bool) -> (usize, String) {
    let warns = o["warnings"].as_array().cloned().unwrap_or_default();
    let mut html = String::from(STYLE);
    if warns.is_empty() {
        html.push_str(r#"<div class="empty">Nothing needs attention</div>"#);
    } else {
        html.push_str(r#"<h3>Needs attention</h3>"#);
        html.push_str(&warns.iter().map(|w| alert_html(w, demo)).collect::<String>());
    }
    let earn = count(&o["opportunities"]);
    if earn > 0 {
        html.push_str(&format!(r#"<h3>Earn more</h3><a class="opp" style="display:block;color:var(--text)" href="/portfolio">{earn} way{} to earn more on idle money</a>"#, if earn == 1 { "" } else { "s" }));
    }
    (warns.len(), html)
}

/// `/portfolio/demo`: a made-up wallet, so the page can be seen without connecting anything.
pub async fn demo() -> Response {
    let mut pg = Page::new("Portfolio sample", "portfolio", None);
    pg.tools.push("wallet_overview");
    ok(pg.render(&render_overview("0x8a5a0000000000000000000000000000b723", &sample_overview(), true)), "public, max-age=300")
}

pub(super) const STYLE: &str = r#"<style>
.pfbar{display:flex!important;flex-direction:row!important;align-items:center!important;justify-content:space-between;gap:12px;flex-wrap:nowrap;text-align:left!important}.pfbar>div{text-align:left!important}.pfbar h1{margin:0}
.pfhero{padding:16px 4px 8px}.pfhero .big{font-family:"JetBrains Mono",ui-monospace,monospace;font-size:44px;font-weight:600;letter-spacing:-.02em;line-height:1.1}
.pfhero p{margin:8px 0 0;color:var(--soft);max-width:760px}
.pfh{display:flex;align-items:baseline;justify-content:space-between;gap:12px;margin:24px 0 8px}.pfh h2{margin:0;font-size:17px}
.alert,.opp{display:flex;gap:16px;align-items:center;justify-content:space-between;background:var(--card);border:1px solid var(--line);border-left:3px solid var(--line2);border-radius:12px;padding:12px 16px;margin:8px 0}
.alert.danger{border-left-color:var(--red)}.alert.warn{border-left-color:var(--gold)}.alert.info{border-left-color:var(--blue)}.opp{border-left-color:var(--green)}
.alert .t,.opp .t{min-width:0}.alert .t b,.opp .t b{color:var(--text);font-weight:600}.alert .t div,.opp .t div{color:var(--mute);font-size:13px;margin-top:2px}.opp .t p{margin:0;color:var(--soft);font-size:14px;line-height:1.45}
.alert .btn,.opp .btn{flex:none}.gain{color:var(--green);font-weight:600;font-family:"JetBrains Mono",ui-monospace,monospace;font-size:13px;margin-bottom:8px;text-align:right}
.rows{background:var(--card);border:1px solid var(--line);border-radius:12px;overflow:hidden}
.prow{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:2px 16px;padding:12px 16px;border-bottom:1px solid var(--line);align-items:baseline}.prow:last-child{border-bottom:0}
.prow .a{font-weight:600;color:var(--text);overflow-wrap:anywhere}.prow .v{text-align:right;font-family:"JetBrains Mono",ui-monospace,monospace;font-weight:600}
.prow .b{color:var(--mute);font-size:12.5px;min-width:0;overflow-wrap:anywhere}.prow .c{text-align:right;font-size:12.5px;color:var(--mute);white-space:nowrap}.prow .c .ok{color:var(--green)}.prow .c .warn{color:var(--gold)}
@media (max-width:640px){.rows{border-radius:0;border-left:0;border-right:0;margin-left:-6px;margin-right:-6px}}
.lp{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:3px 16px;padding:12px 16px;border-bottom:1px solid var(--line);align-items:baseline}.lp:last-child{border-bottom:0}
.lp .a{font-weight:600;color:var(--text);overflow-wrap:anywhere}.lp .fee{color:var(--mute);font-weight:400;font-size:12.5px;margin-left:8px}
.lp .v{text-align:right;font-family:"JetBrains Mono",ui-monospace,monospace;font-weight:600}.lp .b{color:var(--mute);font-size:12.5px;overflow-wrap:anywhere}.lp .c{text-align:right;font-size:12.5px;color:var(--mute)}.lp .c .ok{color:var(--green)}.lp .c .warn{color:var(--gold)}
.rng{grid-column:1/-1;margin-top:8px}.rng .track{position:relative;height:6px;border-radius:3px;background:var(--line2)}.rng .fill{position:absolute;top:0;bottom:0;border-radius:3px;background:rgba(79,209,165,.4)}
.rng{max-width:560px}.rng.out .fill{background:rgba(124,155,255,.28)}
.rng i{position:absolute;top:-4px;width:3px;height:14px;border-radius:2px;background:var(--text);transform:translateX(-50%)}.rng.out i{background:var(--gold)}
.rng .lbl{display:flex;justify-content:space-between;gap:8px;font-size:12px;color:var(--mute);margin-top:8px;font-family:"JetBrains Mono",ui-monospace,monospace}.rng .lbl b{color:var(--text);font-weight:500}
.tk{grid-column:1/-1;display:flex;flex-wrap:wrap;gap:3px 16px;font-size:13px;color:var(--soft);margin-top:8px;font-family:"JetBrains Mono",ui-monospace,monospace}.tk b{color:var(--text);font-weight:500}.tk.m{color:var(--mute);font-size:12px;margin-top:2px}
details.more>summary{cursor:pointer;color:var(--blue);padding:8px 2px;list-style:none}details.more>summary::-webkit-details-marker{display:none}
.sample{background:var(--card2);border:1px solid var(--line2);border-radius:12px;padding:12px 16px;margin:12px 0;color:var(--soft);font-size:13.5px}
.pfgrid{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:16px;margin:14px 0}
.pfcard{background:var(--card);border:1px solid var(--line);border-radius:14px;padding:16px}
.pfcard h2{margin:0 0 10px;font-size:16px;display:flex;align-items:center;justify-content:space-between;gap:8px}
.pfmeta{display:flex;flex-wrap:wrap;gap:8px 16px;font-size:12.5px;color:var(--mute);margin:6px 0 10px;font-family:"JetBrains Mono",ui-monospace,monospace}
.pfmeta b{color:var(--text)}
.badge{display:inline-block;padding:1px 7px;border-radius:999px;font-size:11px;font-weight:600;text-transform:uppercase;margin-left:6px}
.badge.bad{background:rgba(255,107,107,.18);color:var(--red)}.badge.warn{background:rgba(246,196,83,.18);color:var(--gold)}.badge.ok{background:rgba(79,209,165,.18);color:var(--green)}
.hfbar{height:6px;border-radius:3px;background:var(--line2);overflow:hidden;margin-top:6px}.hfbar i{display:block;height:100%;border-radius:3px;background:var(--green)}.hfbar.warn i{background:var(--gold)}.hfbar.bad i{background:var(--red)}
.gaschart{display:flex;align-items:flex-end;gap:3px;height:44px;padding:6px 0}.gaschart span{flex:1;background:var(--blue);border-radius:2px 2px 0 0;min-height:4px;opacity:.85}
@media (max-width:860px){.pfgrid{grid-template-columns:1fr}}
@media (max-width:640px){.pfhero .big{font-size:38px}.alert,.opp{flex-direction:column;align-items:stretch;gap:12px;border-radius:0;border-left-width:3px;border-right:0;margin-left:-6px;margin-right:-6px;padding:12px 12px}.alert .btn,.opp .btn{width:100%}.gain{text-align:left;margin-bottom:8px}.pfbar .btn{min-height:36px}}
</style>"#;

/// One warning from `wallet_overview`, said in plain words with its action.
fn alert_html(w: &Value, demo: bool) -> String {
    let sev = match s(w, "severity") { "danger" => "danger", "warning" => "warn", _ => "info" };
    let action = |label: &str, href: Option<&str>| -> String { href.map(|h| format!(r#"<a class="btn" href="{}">{}</a>"#, esc(if demo { "/portfolio" } else { h }), label)).unwrap_or_default() };
    let (title, sub, btn) = match s(w, "type") {
        "lp_out_of_range" => (
            format!("<b>{}</b> is out of range", esc(s(w, "pair"))),
            format!("{} on {} · {} not earning fees{}", esc(&shown_dex(s(w, "dex"))), esc(s(w, "chain")), dollars(num(&w["valueUsd"])), if w["autoManaged"].as_bool() == Some(true) { " · auto-management will move it" } else { "" }),
            action(if w["autoManaged"].as_bool() == Some(true) { "View" } else { "Manage" }, w["manageLink"].as_str()),
        ),
        "aave_health" => (
            format!("<b>Aave on {}</b>: health factor {:.2}", esc(s(w, "chain")), num(&w["healthFactor"])),
            format!("Below 1 the loan can be liquidated. Repay some of the {} borrowed or add collateral.", dollars(num(&w["borrowedUsd"]))),
            String::new(),
        ),
        _ => (esc(s(w, "message")), String::new(), String::new()),
    };
    format!(r#"<div class="alert {sev}"><div class="t">{title}{}</div>{btn}</div>"#, if sub.is_empty() { String::new() } else { format!("<div>{sub}</div>") })
}

/// The whole wallet page. `demo` renders a sample: its buttons lead back to the entry page and nothing is built.
fn render_overview(wallet: &str, o: &Value, demo: bool) -> String {
    let b = &o["breakdown"];
    let mut body = String::from(STYLE);
    body.push_str(r#"<h1 class="sr">Portfolio</h1>"#);
    if demo {
        body.push_str(r#"<div class="sample">Sample data. <a href="/portfolio?change=1">Use your wallet</a></div>"#);
    }


    let net_worth = num(&o["netWorthUsd"]);
    let chg_pct = num(&o["change24hPct"]);
    let blended_apy = num(&o["blendedApyPct"]);
    let collect = num(&b["uncollectedFeesUsd"]) + num(&b["stakingRewardsUsd"]);
    let mut cells = vec![("In protocols", dollars(num(&b["protocolsUsd"]))), ("Liquidity pools", dollars(num(&b["liquidityPoolsUsd"]))), ("In the wallet", dollars(num(&b["walletUsd"])))];
    if collect >= 0.01 {
        cells.push(("To collect", dollars(collect)));
    }
    if num(&b["debtUsd"]) > 0.0 {
        cells.push(("Debt", dollars(num(&b["debtUsd"]))));
    }
    body.push_str(&format!(r#"<div class="strip">{}</div>"#, cells.iter().map(|(k, v)| format!(r#"<div><div class="k">{k}</div><div class="v">{v}</div></div>"#)).collect::<String>()));

    // Four-card overview grid: Net worth, DeFi positions summary, Approvals, Gas.
    let moved_html = if o["movedMostToday"].is_object() {
        let m = &o["movedMostToday"];
        format!(r#"<span>Moved most today: <b>{} ({:+.2}%)</b></span>"#, esc(s(m, "symbol")), num(&m["change24hPct"]))
    } else {
        String::new()
    };
    let card_net = format!(
        r#"<div class="pfcard"><h2><span>Net worth</span><span style="font-family:'JetBrains Mono',monospace">{}</span></h2><div class="pfmeta"><span>24h: <b>{:+.2}%</b></span><span>Blended APY: <b>{:.2}%</b></span>{moved_html}</div><div class="pfmeta"><span>Wallet: <b>{:.1}%</b></span><span>DeFi: <b>{:.1}%</b></span><span>Borrowed: <b>{:.1}%</b></span></div></div>"#,
        dollars(net_worth),
        chg_pct,
        blended_apy,
        num(&b["walletSharePct"]),
        num(&b["defiSharePct"]),
        num(&b["borrowedSharePct"]),
    );

    // Card 2: DeFi positions (Aave health bar, staking, Pendle, LPs summary).
    let mut defi_rows = String::new();
    for g in o["holdings"]["protocols"].as_array().into_iter().flatten() {
        let proto = s(g, "protocol");
        for p in g["positions"].as_array().into_iter().flatten() {
            if let Some(hf) = p["healthFactor"].as_f64() {
                let pct = ((hf / 3.0) * 100.0).clamp(8.0, 100.0);
                let cls = if hf < 1.25 { " bad" } else if hf < 1.6 { " warn" } else { "" };
                let drop = p["liquidationDropPct"].as_f64().map(|d| format!(" · {:.1}% buffer", d)).unwrap_or_default();
                defi_rows.push_str(&format!(
                    r#"<div class="prow"><div class="a">{} ({})</div><div class="v">HF {:.2}</div><div class="b">Supplied {} · Borrowed {}{drop}<div class="hfbar{cls}"><i style="width:{pct:.0}%"></i></div></div><div class="c">{}</div></div>"#,
                    esc(proto), esc(s(p, "chain")), hf, dollars(num(&p["suppliedUsd"])), dollars(num(&p["borrowedUsd"])),
                    p["apyPct"].as_f64().map(|a| format!("{a:.2}% APY")).unwrap_or_default()
                ));
            } else if let Some(mat) = p["maturity"].as_str() {
                defi_rows.push_str(&prow(
                    &format!("{proto} {}", s(p, "symbol")),
                    &format!("Maturity {mat}"),
                    &dollars(num(&p["usd"])),
                    &p["apyPct"].as_f64().map(|a| format!("{a:.2}% APY")).unwrap_or_else(|| "Pendle".into()),
                ));
            }
        }
    }
    if defi_rows.is_empty() {
        defi_rows = format!(
            r#"<div class="pad muted">{} liquidity position{}, {} protocol group{}.</div>"#,
            count(&o["holdings"]["liquidityPools"]),
            if count(&o["holdings"]["liquidityPools"]) == 1 { "" } else { "s" },
            count(&o["holdings"]["protocols"]),
            if count(&o["holdings"]["protocols"]) == 1 { "" } else { "s" },
        );
    } else {
        defi_rows = format!(r#"<div class="rows">{defi_rows}</div>"#);
    }
    let card_defi = format!(r#"<div class="pfcard"><h2><span>DeFi positions</span><span class="muted" style="font-size:12.5px">Blended {:.2}% APY</span></h2>{defi_rows}</div>"#, blended_apy);
    let card_approvals = if demo {
        r#"<div class="pfcard"><h2><span>Approvals</span><span class="muted" style="font-size:12.5px">Sample</span></h2><div class="pfmeta"><span>High: <b>$0.00</b></span><span>Medium: <b>$1.54</b></span><span>Low: <b>$0.00</b></span></div><div class="pad muted">Connect your wallet to scan live ERC-20 approvals across all chains.</div></div>"#.to_string()
    } else {
        r#"<div class="pfcard"><h2><span>Approvals</span><span class="muted" style="font-size:12.5px">All chains</span></h2><div id="pf-approvals" class="pad muted">Scanning ERC-20 approvals...</div></div>"#.to_string()
    };
    let card_gas = if demo {
        r#"<div class="pfcard"><h2><span>Gas</span><span class="muted" style="font-size:12.5px">EVM + Solana</span></h2><div class="pad muted">Live swap costs and 24-block Ethereum base fee chart load on live wallet pages.</div></div>"#.to_string()
    } else {
        r#"<div class="pfcard"><h2><span>Gas</span><span class="muted" style="font-size:12.5px">EVM + Solana</span></h2><div id="pf-gas" class="pad muted">Loading live gas prices...</div></div>"#.to_string()
    };
    body.push_str(&format!(r#"<div class="pfgrid">{card_net}{card_defi}{card_approvals}{card_gas}</div>"#));

    // Where idle money could earn more, with the action one tap away.
    let opps = o["opportunities"].as_array().cloned().unwrap_or_default();
    if !opps.is_empty() {
        body.push_str(r#"<div class="pfh" id="earnmore"><h2>Could earn more</h2></div>"#);
        for p in opps.iter().take(8) {
            let go = if demo { Some("/portfolio".to_string()) } else { do_link(wallet, &p["act"]) };
            let btn = go.map(|l| format!(r#"<a class="btn go" href="{}">Do this</a>"#, esc(&l))).unwrap_or_default();
            let more = if count(&p["act"]) > 1 { " Then a second step follows." } else { "" };
            let gain = p["extraPerYearUsd"].as_f64().map(|x| format!(r#"<div class="gain">+{}/yr</div>"#, dollars(x))).unwrap_or_default();
            body.push_str(&format!(r#"<div class="opp"><div class="t"><p>{}{more}</p></div><div>{gain}{btn}</div></div>"#, esc(s(p, "message"))));
        }
    }

    // Liquidity positions.
    let lps = o["holdings"]["liquidityPools"].as_array().cloned().unwrap_or_default();
    body.push_str(r#"<div class="pfh" id="lps"><h2>Liquidity positions</h2><a class="btn go" href="/pools">Add liquidity</a></div>"#);
    if lps.is_empty() {
        body.push_str(r#"<div class="pad muted">No liquidity positions</div>"#);
    } else {
        let rows: String = lps.iter().map(|p| lp_card(p, !demo)).collect();
        body.push_str(&format!(r#"<div class="rows">{rows}</div>"#));
    }

    // Protocol positions.
    let rows: String = o["holdings"]["protocols"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter(|p| num(&p["usd"]) >= 1.0)
        .take(40)
        .map(|p| prow(s(p, "protocol"), s(p, "category"), &money_cell(&p["usd"]), &format!("{} position{}", count(&p["positions"]), if count(&p["positions"]) == 1 { "" } else { "s" })))
        .collect();
    if !rows.is_empty() {
        body.push_str(&format!(r#"<div class="pfh"><h2>In protocols</h2></div><div class="rows">{rows}</div>"#));
    }

    // Tokens in the wallet.
    let toks = o["holdings"]["walletTokens"].as_array().cloned().unwrap_or_default();
    if !toks.is_empty() {
        let rows: String = toks.iter().map(|t| prow(s(t, "symbol"), s(t, "chain"), &money_cell(&t["usd"]), &esc(&amount(s(t, "amount"))))).collect();
        body.push_str(&format!(r#"<div class="pfh"><h2>In the wallet</h2></div><div class="rows">{rows}</div>"#));
    }

    let age = o["dataAge"]["ageMinutes"].as_u64().map(|m| if m == 0 { "just now".to_string() } else { format!("{m} min ago") }).unwrap_or_default();
    body.push_str(&format!(r#"<div class="pad muted" style="font-size:12px">{}<a href="/try?tool=wallet_overview&amp;args={}">JSON</a></div>"#, if age.is_empty() { String::new() } else { format!("Updated {age} · ") }, esc(&urlenc(&json!({ "wallet": wallet }).to_string()))));
    body
}

/// A made-up overview shaped like the real one, for the sample page and the tests.
fn sample_overview() -> Value {
    json!({
        "headline": "Net worth $97.33. 6 things to look at. Moving idle stablecoins could add about $0.07 a year.",
        "netWorthUsd": 97.33,
        "breakdown": { "protocolsUsd": 5.77, "debtUsd": 0, "liquidityPoolsUsd": 90.02, "walletUsd": 1.54, "uncollectedFeesUsd": 0.93, "stakingRewardsUsd": 1.03 },
        "warnings": [
            { "severity": "info", "type": "lp_out_of_range", "pair": "WETH-USDC", "dex": "Aero", "chain": "Base", "valueUsd": 9.23, "autoManaged": false, "manageLink": "/portfolio" },
            { "severity": "info", "type": "lp_out_of_range", "pair": "SOL-cbBTC", "dex": "Aero", "chain": "Base", "valueUsd": 7.13, "autoManaged": false, "manageLink": "/portfolio" },
            { "severity": "info", "type": "lp_out_of_range", "pair": "AERO-USDC", "dex": "Aero", "chain": "Base", "valueUsd": 5.4, "autoManaged": true, "manageLink": "/portfolio" },
            { "severity": "info", "type": "lp_out_of_range", "pair": "cbBTC-USDC", "dex": "Uniswap V3", "chain": "Base", "valueUsd": 3.2, "autoManaged": false, "manageLink": "/portfolio" }
        ],
        "opportunities": [
            { "type": "idle_stablecoin", "message": "1.54 USDC on Base earns nothing. Spark Savings (Spark) pays 4.2%: about $0.06 a year.", "extraPerYearUsd": 0.06, "act": [{ "tool": "build_lend", "arguments": { "chain": "base", "token": "USDC", "amount": "max" } }] }
        ],
        "holdings": {
            "protocols": [ { "protocol": "Aerodrome", "category": "Dexes", "usd": 4.1, "positions": [1] }, { "protocol": "Aave V3", "category": "Lending", "usd": 1.67, "positions": [1, 2] } ],
            "liquidityPools": [
                { "chain": "Base", "dex": "Aero", "pair": "WETH-USDC", "valueUsd": 9.23, "inRange": false, "uncollectedFeesUsd": 0.12, "autoManaged": false, "tokenId": "4821907", "feePct": 0.05,
                  "price": { "current": 3125.4, "rangeLow": 3300.0, "rangeHigh": 3650.0, "unit": "USDC per WETH" }, "amounts": { "WETH": 0.0028, "USDC": 0.4 }, "uncollectedFees": { "WETH": 0.00002, "USDC": 0.05 }, "staked": { "reward": "AERO", "earned": 0.41, "earnedUsd": 0.31 } },
                { "chain": "Base", "dex": "Aero", "pair": "SOL-cbBTC", "valueUsd": 7.13, "inRange": false, "uncollectedFeesUsd": 0.08, "autoManaged": false, "tokenId": "4733120", "feePct": 0.3,
                  "price": { "current": 0.00212, "rangeLow": 0.00185, "rangeHigh": 0.00198, "unit": "cbBTC per SOL" }, "amounts": { "SOL": 0.0, "cbBTC": 0.0000761 }, "uncollectedFees": { "SOL": 0.0004, "cbBTC": 0.0 } },
                { "chain": "Base", "dex": "Uniswap V3", "pair": "ETH-USDC", "valueUsd": 62.0, "inRange": true, "uncollectedFeesUsd": 0.73, "autoManaged": true, "tokenId": "2210455", "feePct": 0.05,
                  "price": { "current": 3125.4, "rangeLow": 2980.0, "rangeHigh": 3290.0, "unit": "USDC per ETH" }, "amounts": { "ETH": 0.0103, "USDC": 29.8 }, "uncollectedFees": { "ETH": 0.00012, "USDC": 0.35 } },
                { "chain": "Base", "dex": "Aero", "pair": "USDC-AMZNc", "valueUsd": 9.79, "inRange": true, "uncollectedFeesUsd": 0.0, "autoManaged": false, "tokenId": "5100022", "feePct": 0.3,
                  "price": { "range": "full range", "current": 0.0043, "unit": "AMZNc per USDC" }, "amounts": { "USDC": 4.9, "AMZNc": 0.0215 }, "uncollectedFees": { "USDC": 0.0, "AMZNc": 0.0 } }
            ],
            "walletTokens": [ { "chain": "Base", "symbol": "USDC", "amount": "1.54", "usd": 1.54 } ]
        },
        "howToAct": "Each button builds the transaction for you to sign. Nothing here signs or sends. Not financial advice."
    })
}

/// `/portfolio/{wallet}/do?tool=...&args={json}`: build one suggested action and send the person to its sign link.
pub async fn do_action(State(app): State<App>, Path(wallet): Path<String>, Query(qm): Q) -> Response {
    let mut pg = Page::new("Portfolio", "portfolio", Some(&wallet));
    let back = format!("/portfolio/{wallet}");
    let tool = q(&qm, "tool");
    let fail = |pg: &Page, msg: &str| bad(pg.render(&format!(r#"<section class="bar"><h1>That action could not be built</h1></section>{}<a class="btn" href="{}">Back to portfolio</a>"#, note(msg, true), esc(&back))));
    if !is_wallet(&wallet) || !BUILDERS.contains(&tool) {
        return fail(&pg, "Unknown action.");
    }
    let Ok(Value::Object(mut a)) = serde_json::from_str::<Value>(q(&qm, "args")) else { return fail(&pg, "The action details are not valid.") };
    // An action is only ever built for the wallet of this page.
    a.insert("wallet".into(), json!(wallet));
    pg.tools.push(BUILDERS.iter().find(|t| **t == tool).copied().unwrap_or("build_tx"));
    match api_uncounted(&app, tool, a).await {
        Ok(r) => match r["signLink"].as_str().or(r["link"].as_str()) {
            Some(l) if l.starts_with("https://") || l.starts_with("http://") || l.starts_with('/') => redirect(l),
            _ => fail(&pg, r["signLinkWithheld"].as_str().unwrap_or("No sign link can be made here: this server has no signing secret set (SIGN_LINK_SECRET).")),
        },
        Err(e) => fail(&pg, &e),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn two_wallets_become_one_overview() {
        let evm = json!({ "netWorthUsd": 7.0, "breakdown": { "protocolsUsd": 3.0, "liquidityPoolsUsd": 0.0, "walletUsd": 4.0 }, "holdings": { "liquidityPools": [], "protocols": [{ "protocol": "Circle", "usd": 2.5 }], "walletTokens": [{ "symbol": "ETH", "usd": 4.0 }] } });
        let sol = json!({ "netWorthUsd": 10.0, "breakdown": { "protocolsUsd": 6.0, "liquidityPoolsUsd": 1.0, "walletUsd": 3.0 }, "holdings": { "liquidityPools": [], "protocols": [{ "protocol": "Kamino", "usd": 6.0 }], "walletTokens": [{ "symbol": "SOL", "usd": 3.0 }] } });
        let m = super::merge_overviews(&evm, &sol);
        assert_eq!(num(&m["netWorthUsd"]), 17.0);
        assert_eq!(num(&m["breakdown"]["protocolsUsd"]), 9.0);
        assert_eq!(num(&m["breakdown"]["walletUsd"]), 7.0);
        assert_eq!(s(&m["holdings"]["protocols"][0], "protocol"), "Kamino", "best first across both wallets");
        assert_eq!(m["holdings"]["walletTokens"].as_array().unwrap().len(), 2);
    }

    use super::*;

    #[test]
    fn sample_page_renders_every_section() {
        let h = render_overview("0x8a5a0000000000000000000000000000b723", &sample_overview(), true);
        for want in ["$5.77", "Could earn more", "+$0.06/yr", "To collect", "$1.96", "Liquidity positions", "In protocols", "Sample data", "4821907", "Full range", "<span>Fees</span>", "Staked · earned 0.41 AERO ($0.31)", "now <b>3,125</b> (below)"] {
            assert!(h.contains(want), "missing {want}");
        }
        assert!(!h.contains("auto_manage_setup"));
        assert!(!h.contains("Needs attention") && !h.contains("class=\"alert "));
        let (n, bell) = notifications_html(&sample_overview(), true);
        assert_eq!(n, 4);
        assert!(bell.contains("Needs attention") && bell.contains("WETH-USDC</b> is out of range") && bell.contains("1 way to earn more"));
        let empty = render_overview("0x8a5a0000000000000000000000000000b723", &json!({ "netWorthUsd": 0, "breakdown": {}, "warnings": [], "opportunities": [], "holdings": {} }), false);
        assert!(empty.contains("No liquidity positions"));
        assert!(notifications_html(&json!({ "warnings": [], "opportunities": [] }), false).1.contains("Nothing needs attention"));
    }

    #[test]
    fn partial_and_loading_views_render_without_positions() {
        let w = "0x8a5a0000000000000000000000000000b723";
        let loading = render_partial(w, &Value::Null);
        assert!(loading.contains("Reading positions") && loading.contains("skel"));
        let part = render_partial(w, &json!({ "tokens": [{ "chain": "Base", "symbol": "USDC", "balance": "5.2", "usd": 5.2 }, { "chain": "Base", "symbol": "ETH", "balance": "0.01", "usd": 31.0 }] }));
        assert!(part.contains("$31.00") && part.contains("In the wallet") && part.find("ETH").unwrap() < part.find("USDC").unwrap());
    }

    #[test]
    fn only_allowed_builders_become_links() {
        let w = "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045";
        let ok = json!([{ "tool": "build_lend", "arguments": { "chain": "base", "token": "USDC", "amount": "max" } }]);
        let l = do_link(w, &ok).unwrap();
        assert!(l.starts_with(&format!("/portfolio/{w}/do?tool=build_lend&args=")) && l.contains("%22chain%22"));
        assert!(do_link(w, &json!([{ "tool": "read_contract", "arguments": {} }])).is_none());
        assert!(do_link(w, &json!([])).is_none());
        assert!(do_link(w, &Value::Null).is_none());
    }
}
