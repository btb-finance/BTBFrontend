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
        r#"<h1 class="sr">Portfolio</h1><div class="pfe"><button class="btn go" type="button" id="connect">Connect wallet</button><div class="pfe-or">or look up any address</div>
<form method="get" action="/portfolio"><input name="wallet" aria-label="Wallet address" placeholder="0x... or a Solana address" value="{}" autocomplete="off" autocapitalize="off" spellcheck="false" required><button class="btn" type="submit">Show</button></form>{}</div><p class="pfe-s"><a href="/portfolio/demo">See a sample</a></p>
<style>.pfe{{max-width:440px;margin:clamp(24px,10vh,96px) auto 0;padding:20px;background:var(--card);border:1px solid var(--line);border-radius:20px}}.pfe .btn{{height:48px}}.pfe>.btn{{width:100%}}.pfe-or{{display:flex;align-items:center;gap:12px;margin:16px 0;color:var(--mute);font-size:var(--t-sub)}}.pfe-or:before,.pfe-or:after{{content:"";flex:1;height:1px;background:var(--line)}}.pfe form{{display:flex;gap:8px}}.pfe input{{flex:1;min-width:0;height:48px}}.pfe form .btn{{flex:none;padding:0 18px}}.pfe .note{{margin:12px 0 0}}.pfe-s{{text-align:center;margin:16px 0;font-size:var(--t-sub)}}</style>
"#,
        esc(typed),
        if bad_input { note("That does not look like a wallet address. EVM addresses start with 0x and have 42 characters.", true) } else { String::new() }
    );
    // The same wallet menu as the button on top, so Solana wallets work here too.
    let js = "document.getElementById('connect').onclick=function(){document.getElementById('walletbtn').click()};";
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

/// A part of the page that changes with prices, under a name. The page asks for `live_parts` every few seconds and puts
/// each text where its name is, so nothing else on it moves.
pub(super) fn live(key: &str, html: &str) -> String {
    format!(r#"<span data-l="{}">{html}</span><!--l-->"#, esc(key))
}

/// The width of a bar that changes with prices.
fn live_width(key: &str, pct: f64) -> String {
    format!(r#"data-w="{}" style="width:{pct:.1}%"#, esc(key))
}

/// Every named part of a page, taken from the page itself so both always say the same.
pub(super) fn live_parts(html: &str) -> Value {
    let (mut texts, mut widths) = (Map::new(), Map::new());
    for part in html.split(r#"<span data-l=""#).skip(1) {
        if let Some((key, rest)) = part.split_once(r#"">"#) && let Some((text, _)) = rest.split_once("</span><!--l-->") {
            texts.insert(key.into(), json!(text));
        }
    }
    for part in html.split(r#"data-w=""#).skip(1) {
        if let Some((key, rest)) = part.split_once(r#"" style="width:"#) && let Some((w, _)) = rest.split_once(['"', ';']) {
            widths.insert(key.into(), json!(w));
        }
    }
    json!({ "l": texts, "w": widths })
}

/// A short name for a coin or position in the keys above.
pub(super) fn live_key(kind: &str, chain: &str, address: &str) -> String {
    format!("{kind}{chain}.{}", address.trim_start_matches("0x").chars().take(12).collect::<String>().to_lowercase())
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
    let state = match p["inRange"].as_bool() { Some(true) if p["price"]["marketInRange"] == false => r#"<span class="warn">Market out of range</span>"#, Some(true) => r#"<span class="ok">In range</span>"#, Some(false) => r#"<span class="warn">Out of range</span>"#, None => "" };
    let auto = if p["autoManaged"].as_bool() == Some(true) || p["autoManaged"]["active"] == true { " · auto" } else { "" };
    let fee = p["feePct"].as_f64().map(|f| format!(r#"<span class="fee">{}%</span>"#, sig(f))).unwrap_or_default();
    let sol = s(p, "chain") == "Solana";
    let id = p["tokenId"].as_str().filter(|t| !t.is_empty()).map(|t| if sol && t.len() > 10 { format!(" · {}..{}", esc(&t[..4]), esc(&t[t.len() - 4..])) } else { format!(" · #{}", esc(t)) }).unwrap_or_default();
    // Manage sits on the position's own row and opens the side panel: collect, remove or close it there (also one a BTB
    // smart wallet or a gauge holds).
    let button = match s(p, "tokenId") {
        t if manage && !sol && !t.is_empty() => format!(
            r#"<div class="act"><a class="btn go" href="/lp/{}/{}?pm={}">Manage</a></div>"#,
            esc(&urlenc(&s(p, "chain").split_whitespace().next().unwrap_or("").to_lowercase())), esc(&urlenc(t)), esc(&urlenc(s(p, "positionManager")))
        ),
        _ => String::new(),
    };
    let k = |part: &str| format!("{}{part}", live_key("p", s(p, "chain"), if sol { s(p, "tokenId").to_string() } else { format!("{}{}", s(p, "dex"), s(p, "tokenId")) }.as_str().replace(' ', "").as_str()));
    let mut h = format!(
        r#"<div class="lp{}"><div class="a">{}{fee}</div><div class="v">{}</div><div class="b">{} · {}{id}</div><div class="c">{state}{auto}</div>{button}"#,
        if button.is_empty() { "" } else { " has" }, esc(s(p, "pair")), live(&k("v"), &money_cell(&p["valueUsd"])), esc(&shown_dex(s(p, "dex"))), esc(s(p, "chain")), state = live(&k("s"), state)
    );
    // Price range, with the current price marked on it.
    let pr = &p["price"];
    if pr["range"].as_str() == Some("full range") {
        h.push_str(&format!(r#"<div class="rng full"><div class="lbl"><span>Full range</span><span>now <b>{}</b></span></div></div>"#, live(&k("r"), &sig(num(&pr["current"])))));
    } else if let (Some(lo), Some(hi), Some(cur)) = (pr["rangeLow"].as_f64(), pr["rangeHigh"].as_f64(), pr["current"].as_f64()) {
        if hi > lo {
            // A pool stopped at the edge of its range shows the market price: that is the one that has to come back.
            let (cur, now) = match pr["market"].as_f64() { Some(m) if pr["marketInRange"] == false => (m, "Market"), _ => (cur, "Now") };
            let at = ((cur - lo) / (hi - lo) * 100.0).clamp(0.0, 100.0);
            let out = cur < lo || cur > hi;
            let pct = |k: &str| pr[k].as_f64().map(|x| format!("{}%", sig((x.abs() * 10.0).round() / 10.0)));
            // A range open to the top has an end no price can reach: a sign says it, 20 digits do not fit.
            let top = |x: f64| if x >= 1e12 { "\u{221e}".to_string() } else { sig(x) };
            let far = |k: &str| pr[k].as_f64().is_some_and(|x| x.abs() >= 10_000.0);
            let hint = match (pr["toEnterPct"].as_f64(), pct("toEnterPct"), pct("toLowPct"), pct("toHighPct")) {
                (Some(x), Some(by), ..) => format!("Back in range if the price {} {by}", if x < 0.0 { "falls" } else { "rises" }),
                (None, _, Some(down), Some(_)) if far("toHighPct") => format!("Leaves the range {down} down"),
                (None, _, Some(down), Some(up)) => format!("Leaves the range {down} down or {up} up"),
                _ => String::new(),
            };
            h.push_str(&live(&k("r"), &format!(
                r#"<div class="rng{}"><div class="track"><div class="fill" style="left:0;right:0;--at:{at:.1}%"></div><i style="left:{at:.1}%"></i></div><div class="lbl"><span>Low<b>{}</b></span><span>{now}<b>{}</b></span><span>High<b>{}</b></span></div><div class="hint"><span>{hint}</span><span>{}</span></div></div>"#,
                if out { " out" } else { "" }, top(lo), if cur >= 1e12 { ">1T".to_string() } else { sig(cur) }, top(hi), esc(s(pr, "unit"))
            )));
        }
    }
    // Token 1 and token 2 in the position, and the fees waiting for each.
    let amounts: Vec<String> = p["amounts"].as_object().map(|m| m.iter().enumerate().map(|(i, (sym, a))| format!("<span><b>{}</b> {}</span>", live(&k(&format!("a{i}")), &sig(num(a))), esc(sym))).collect()).unwrap_or_default();
    if !amounts.is_empty() {
        h.push_str(&format!(r#"<div class="tk{}">{}</div>"#, if amounts.len() == 2 && h.contains("class=\"track\"") { " two" } else { "" }, amounts.concat()));
    }
    // Fees in the same order as the amounts, as bare numbers: the token names are already on the line above.
    let fee_nums: Vec<String> = p["amounts"].as_object().map(|m| m.keys().map(|sym| sig(num(&p["uncollectedFees"][sym.as_str()]))).collect()).unwrap_or_default();
    if num(&p["uncollectedFeesUsd"]) >= 0.01 || fee_nums.iter().any(|n| n != "0") {
        h.push_str(&format!(r#"<div class="tk m"><span>Fees</span><span>{}</span><span>{}</span></div>"#, fee_nums.join(" · "), live(&k("f"), &dollars(num(&p["uncollectedFeesUsd"])))));
    }
    if p["staked"].is_object() && num(&p["staked"]["earned"]) > 0.0 {
        h.push_str(&format!(r#"<div class="tk m"><span>Staked · earned {} {}{}</span></div>"#, sig(num(&p["staked"]["earned"])), esc(s(&p["staked"], "reward")), p["staked"]["earnedUsd"].as_f64().map(|u| format!(" ({})", dollars(u))).unwrap_or_default()));
    }
    if manage && sol {
        // Withdrawing and collecting on Solana happen on the DEX for now; adding more opens the same Add page.
        let site = if s(p, "dex") == "Orca" { "https://www.orca.so/portfolio" } else { "https://raydium.io/portfolio/?tab=Concentrated" };
        let pool = s(p, "pool").trim_start_matches("solana:");
        h.push_str(&format!(r#"<div class="tk go" style="justify-content:flex-end;gap:8px"><a class="btn" href="/pools/solana/{}/add">Add more</a><a class="btn" href="{site}" target="_blank" rel="noopener">Manage on {}</a></div>"#, esc(&urlenc(pool)), esc(s(p, "dex"))));
    }
    h.push_str("</div>");
    h
}

/// The withdraw panel of a lent token or a vault share, where BTB builds the withdrawal.
fn withdraw_href(protocol: &str, p: &Value) -> Option<String> {
    let chain = p["chainId"].as_i64()?;
    match s(p, "kind") {
        "aToken" if protocol == "Aave V3" => Some(format!("/earn/withdraw?kind=unlend&chain={chain}&token={}", urlenc(p["underlying"]["address"].as_str().filter(|a| is_evm(a))?))),
        "vault" if p["underlying"].is_object() => Some(format!("/earn/withdraw?kind=unvault&chain={chain}&vault={}", urlenc(p["address"].as_str().filter(|a| is_evm(a))?))),
        _ => None,
    }
}

/// The rows of one protocol: each position that can be withdrawn here with its own button, or one line for all of it.
fn proto_rows(g: &Value, demo: bool) -> String {
    let all = g["positions"].as_array().cloned().unwrap_or_default();
    let worth = |p: &Value| p["usd"].as_f64().or_else(|| p["valueUsd"].as_f64()).unwrap_or(0.0);
    let mine: Vec<(String, &Value)> = all.iter().filter(|p| !demo && worth(p) >= 0.01).filter_map(|p| Some((withdraw_href(s(g, "protocol"), p)?, p))).collect();
    if mine.is_empty() {
        let n = count(&g["positions"]);
        return if num(&g["usd"]) >= 1.0 { prow(s(g, "protocol"), s(g, "category"), &live(&live_key("g", "", &s(g, "protocol").replace(' ', "")), &money_cell(&g["usd"])), &format!("{n} position{}", if n == 1 { "" } else { "s" })) } else { String::new() };
    }
    let mut h: String = mine
        .iter()
        .map(|(href, p)| {
            let u = &p["underlying"];
            let name = if s(p, "kind") == "aToken" { s(u, "symbol") } else { s(p, "name") };
            let held = format!("{} {}", u["amount"].as_f64().map(sig).unwrap_or_else(|| s(u, "amount").to_string()), s(u, "symbol"));
            format!(
                r#"<div class="prow has"><div class="a">{}</div><div class="v">{}</div><div class="b">{} · {}</div><div class="c">{}</div><div class="act"><a class="btn go" href="{}">Withdraw</a></div></div>"#,
                esc(name), live(&live_key("d", &p["chainId"].to_string(), s(p, "address")), &dollars(worth(p))), esc(s(g, "protocol")), esc(s(p, "chain")), esc(&held), esc(href)
            )
        })
        .collect();
    let rest = num(&g["usd"]) - mine.iter().map(|(_, p)| worth(p)).sum::<f64>();
    if rest >= 1.0 {
        h.push_str(&prow(s(g, "protocol"), "Other positions", &live(&live_key("o", "", &s(g, "protocol").replace(' ', "")), &dollars(rest)), ""));
    }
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
        // "partial" keeps the page asking until the read that has the change is in.
        crate::walletcache::Peek::Ready(o) if o["netWorthUsd"].is_number() => (if crate::walletcache::updating(wallet) { "partial" } else { "ready" }, render_overview(wallet, &o, false)),
        crate::walletcache::Peek::Ready(o) => ("loading", render_partial(wallet, &o)),
        crate::walletcache::Peek::Partial(t) => ("partial", render_partial(wallet, &t)),
        crate::walletcache::Peek::Loading => ("loading", render_partial(wallet, &Value::Null)),
    }
}

/// `/portfolio/{wallet}`: answers at once. A wallet already read comes out complete; otherwise the page shows what is in
/// and fills the rest in by itself.
pub async fn wallet_page(State(app): State<App>, h: HeaderMap, Path(wallet): Path<String>) -> Response {
    let mut pg = Page::new("Portfolio", "portfolio", Some(&wallet));
    pg.noindex = true;
    if wallet == "all" && !(cookie_wallet(&h).filter(|w| is_evm(w)).is_some() && cookie_sol(&h).is_some()) {
        return redirect("/portfolio");
    }
    if !is_wallet(&wallet) && wallet != "all" {
        return bad(pg.render(&format!(r#"<section class="bar"><h1>Not a wallet address</h1></section>{}<a class="btn" href="/portfolio?change=1">Try again</a>"#, note("Use an EVM address (0x, 42 characters) or a Solana address.", true))));
    }
    pg.tools.push("wallet_overview");
    pg.tools.push("wallet_approvals");
    pg.tools.push("gas_prices");
    let look = if wallet == "all" { cookie_wallet(&h).unwrap_or_default() } else { wallet.clone() };
    crate::walletcache::look_first(&app, &look).await;
    let (state, inner) = if wallet == "all" { combined_view(&app, &h) } else { current_view(&app, &wallet) };
    let js = r#"(function(){
var el=document.getElementById('pf');if(!el)return;var w=el.dataset.w;
function wireHoldings(){
  var q=document.getElementById('pf-hq'),net=document.querySelector('.pf-htool input[name=net]'),dust=document.getElementById('pf-hdust');
  var rows=document.querySelectorAll('.pf-hrow');
  if(!q||!rows.length||q.dataset.wired)return;q.dataset.wired='1';
  function apply(){
    var s=(q.value||'').toLowerCase().trim(),c=(net&&net.value)||'all',hd=dust&&dust.checked;
    var tb=rows[0].closest('.pf-list'),mb=tb.closest('.pf-tray').querySelector('.pf-more'),on=!!(s||c!=='all'||hd);
    tb.classList.toggle('filt',on);if(mb)mb.parentNode.style.display=on?'none':'';
    rows.forEach(function(r){
      var ok=true;
      if(s&&r.dataset.q.indexOf(s)<0)ok=false;
      if(c!=='all'&&r.dataset.c!==c)ok=false;
      if(hd&&Number(r.dataset.usd)<1)ok=false;
      r.style.display=ok?'':'none';
    });
  }
  q.addEventListener('input',apply);
  if(net)net.addEventListener('change',apply);
  if(dust)dust.addEventListener('change',apply);
}
function safe(x){return String(x==null?'':x).replace(/[&<>"']/g,function(c){return '&#'+c.charCodeAt(0)+';'})}
function more(n,shown){return n>shown?'<button type="button" class="pf-more" data-n="'+n+'" aria-expanded="false">Show all '+n+'</button>':''}
el.addEventListener('click',function(e){var b=e.target.closest('.pf-more');if(!b)return;var l=b.closest('.pf-tray').querySelector('.pf-list'),on=l.classList.toggle('open');l.scrollTop=0;b.setAttribute('aria-expanded',on);b.textContent=on?'Show less':'Show all '+b.dataset.n});
function hydrateExtras(){
  wireHoldings();
  var ap=document.getElementById('pf-approvals');
  if(ap&&!ap.dataset.loaded&&w&&w.indexOf('0x')===0){
    ap.dataset.loaded='1';
    fetch('/api/v1/wallet/approvals?chain=all&wallet='+encodeURIComponent(w))
      .then(function(r){return r.json()}).then(function(d){
        var exp=d.exposedByRisk||{};var list=d.approvals||[];
        var hi=Number(exp.high||0),md=Number(exp.medium||0),lo=Number(exp.low||0),tot=hi+md+lo;
        var flagged=hi+md;
        var pHi=tot>0?(hi/tot*100):0,pMd=tot>0?(md/tot*100):0,pLo=tot>0?(lo/tot*100):0;
        var h='<div class="pf-in"><div class="pf-top pf-aptop"><div class="k">Exposed to flagged spenders</div><div class="pf-big2">$'+flagged.toLocaleString('en-US',{minimumFractionDigits:2,maximumFractionDigits:2})+'</div>';
        if(tot>0){h+='<div class="pf-seg"><span class="hatch-red" style="width:'+pHi.toFixed(1)+'%"></span><span class="hatch-amber" style="width:'+pMd.toFixed(1)+'%"></span><span class="seg-low" style="width:'+pLo.toFixed(1)+'%"></span></div>';}
        h+='<div class="pf-apcols"><div><span class="sq red"></span>High risk<b>$'+hi.toFixed(2)+'</b></div><div><span class="sq amb"></span>Medium risk<b>$'+md.toFixed(2)+'</b></div><div><span class="sq gry"></span>Low risk<b>$'+lo.toFixed(2)+'</b></div></div></div><div class="pf-list ap">';
        if(!list.length){h+='<div class="pad muted">No active approvals found across '+((d.chainsScanned||7))+' chains.</div>';}
        else{
          list.slice(0,100).forEach(function(a){
            var tok=safe(a.token),who=safe(a.spenderName);
            var args=JSON.stringify({chain:String(a.chainId),to:a.revokeTo,data:a.revokeCalldata,value:'0',summary:'Revoke '+a.token+' approval for '+a.spenderName});
            var href='/portfolio/'+encodeURIComponent(w)+'/do?tool=build_tx&args='+encodeURIComponent(args);
            var cls=a.risk==='high'?'bad':(a.risk==='medium'?'warn':'ok');
            var bcls='btn';
            var sub=(a.unlimited?'Unlimited':'Limited')+' · '+a.chain+(a.idleDays?' · Idle '+a.idleDays+'d':'');
            var tUrl=a.tokenAddress?'/logo/token/'+encodeURIComponent(String(a.chainId))+'/'+encodeURIComponent(String(a.tokenAddress).toLowerCase()):'';
            var cSlug=String(a.chain||'').toLowerCase().split(' ')[0];
            var cUrl=cSlug?'/logo/chain/'+encodeURIComponent(cSlug):'';
            var ico='<span class="pf-ico"><em>'+safe(String(a.token||'?').slice(0,2))+'</em>'+(tUrl?'<img src="'+tUrl+'" alt="" loading="lazy" onerror="this.remove()">':'')+(cUrl?'<img class="pf-chb" src="'+cUrl+'" alt="" loading="lazy" onerror="this.remove()">':'')+'</span>';
            h+='<div class="pf-aprow"><div class="pf-apleft">'+ico+'<div><div class="pf-aptit" title="'+tok+' to '+who+'"><b>'+tok+'</b> &rarr; <span>'+who+'</span></div><div class="pf-apsub"><span class="pfbadge '+cls+'">'+a.risk+' risk</span> <span>'+sub+'</span></div></div></div><div class="pf-apright"><span class="mono muted">$'+Number(a.exposedUsd||0).toFixed(2)+'</span><a class="'+bcls+'" href="'+href+'">Revoke</a></div></div>';
          });
        }
        h+='</div></div><div class="pf-trayfoot"><span>'+(d.activeCount||0)+' approvals on '+(d.chainsScanned||7)+' chains</span>'+more(Math.min(list.length,100),4)+'</div>';
        ap.innerHTML=h;
      }).catch(function(){ap.innerHTML='<div class="pf-in pad muted">Could not load approvals right now.</div>';});
  }
  var gs=document.getElementById('pf-gas');
  if(gs&&!gs.dataset.loaded){
    gs.dataset.loaded='1';
    fetch('/api/v1/market/gas').then(function(r){return r.json()}).then(function(d){
      var chains=d.chains||[];var hist=d.ethBaseFeeHistoryGwei||[];
      var bt={Ethereum:'~12s',Base:'~2s',Arbitrum:'~1s',Optimism:'~2s',Polygon:'~2s','BNB Chain':'~3s',Gnosis:'~5s','Robinhood Chain':'~2s',Solana:'~1s'};
      var h='<div class="pf-in"><div class="pf-top">';
      if(hist.length){
        var last=hist[hist.length-1],avg=hist.reduce(function(a,b){return a+b},0)/hist.length;
        var mx=Math.max.apply(null,hist.concat([0.0001]));
        h+='<div class="pf-ghead"><div><div class="k">Ethereum base fee</div><div class="pf-gbig">'+last.toFixed(2)+' <span>gwei</span></div></div><div class="pf-gright"><div>Last '+hist.length+' blocks</div><div>avg '+avg.toFixed(2)+'</div></div></div><div class="gaschart">';
        hist.forEach(function(v,idx){var pct=Math.max(14,Math.round(v/mx*100));var cls=idx===hist.length-1?' class="hatch-orange"':'';h+='<span'+cls+' style="height:'+pct+'%" title="'+v.toFixed(2)+' gwei"></span>';});
        h+='</div>';
      }
      h+='</div><div class="pf-list gs">';
      chains.forEach(function(c){
        var swap=(c.estCostUsd&&c.estCostUsd.swap!=null)?'$'+Number(c.estCostUsd.swap).toFixed(c.estCostUsd.swap<0.01?4:2):'n/a';
        var unit=c.gasPriceGwei!=null?(Number(c.gasPriceGwei).toFixed(c.gasPriceGwei<1?4:2)+' gwei'):(c.priorityFeeMicroLamports!=null?(c.priorityFeeMicroLamports+' uL'):'');
        var sec=bt[c.chain]||'~2s';
        var cSlug=String(c.chain||'').toLowerCase().split(' ')[0];
        var cUrl='/logo/chain/'+encodeURIComponent(cSlug==='bnb'?'bsc':cSlug);
        h+='<div class="pf-grow"><div class="pf-gname"><span class="pf-ico sm"><em>'+String(c.chain||'?').slice(0,2)+'</em><img src="'+cUrl+'" alt="" loading="lazy" onerror="this.remove()"></span><b>'+c.chain+'</b></div><div class="pf-gmeta"><span class="mono muted">'+unit+'</span><span class="muted">'+sec+'</span><b class="mono pf-gcost">'+swap+'</b></div></div>';
      });
      h+='</div></div><div class="pf-trayfoot"><span>'+chains.length+' networks</span>'+more(chains.length,6)+'</div>';
      gs.innerHTML=h;
    }).catch(function(){gs.innerHTML='<div class="pf-in pad muted">Could not load gas prices right now.</div>';});
  }
}
hydrateExtras();
window.__pfPoll=poll;var asked=0;
/* A new coin or position (or one gone) needs the whole page again, but never while the person is typing or filtering. */
function busy(){var a=document.activeElement,q=document.getElementById('pf-hq');return (a&&el.contains(a)&&/INPUT|SELECT|TEXTAREA/.test(a.tagName))||(q&&q.value)||String(getSelection())}
function newest(d){if(el.dataset.state!=='ready')return;var row=/^[tpd].*v$/,l=d.l||{},have={},other=d.state!=='ready';el.querySelectorAll('[data-l]').forEach(function(x){have[x.dataset.l]=1;if(row.test(x.dataset.l)&&!(x.dataset.l in l))other=true});for(var k in l)if(row.test(k)&&!have[k])other=true;
 if(other){if(!busy()&&Date.now()-asked>60000){asked=Date.now();poll()}return}
 window.btbPut(el,d)}
window.btbLive(el,function(){return '/portfolio/'+w+'/data?live=1'},newest);
if(el.dataset.state==='ready')return;
function poll(){fetch('/portfolio/'+w+'/data',{cache:'no-store'}).then(function(r){var st=r.headers.get('x-pf');return r.text().then(function(h){el.innerHTML=h;el.dataset.state=st;hydrateExtras();if(st!=='ready')setTimeout(poll,3000)})}).catch(function(){setTimeout(poll,5000)})}
setTimeout(poll,300);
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
        r#"<style>.wsw{{display:flex;gap:8px;margin:12px 0 4px;flex-wrap:wrap}}.wtab{{display:flex;align-items:baseline;gap:8px;padding:8px 16px;border:1px solid var(--line2);border-radius:999px;color:var(--soft)}}.wtab b{{font-weight:600}}.wtab span{{font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-foot);color:var(--mute)}}.wtab.on{{background:var(--card2);color:var(--text)}}</style><div class="wsw">{}{}{}</div>"#,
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

/// Asks for a read of the wallet this browser connected, if there is none yet.
pub(super) async fn look_first(app: &App, h: &HeaderMap) {
    for w in [cookie_wallet(h).filter(|w| is_evm(w)), cookie_sol(h)].into_iter().flatten() {
        crate::walletcache::look_first(app, &w).await;
    }
}

/// The overview of whatever this browser connected, two wallets as one, and how far the read is: "none" without a wallet.
pub(super) fn connected_overview(app: &App, h: &HeaderMap) -> (&'static str, Option<Value>) {
    let wallets: Vec<String> = [cookie_wallet(h).filter(|w| is_evm(w)), cookie_sol(h)].into_iter().flatten().collect();
    if wallets.is_empty() {
        return ("none", None);
    }
    let read: Vec<Option<Value>> = wallets.iter().map(|w| match crate::walletcache::peek(app, "wallet_overview", &args(&[("wallet", json!(w))])) {
        crate::walletcache::Peek::Ready(o) if o["netWorthUsd"].is_number() => Some(o),
        _ => None,
    }).collect();
    let state = if wallets.iter().any(|w| crate::walletcache::updating(w)) { "partial" } else { "ready" };
    match read.as_slice() {
        [Some(a)] => (state, Some(a.clone())),
        [Some(a), Some(b)] => (state, Some(merge_overviews(a, b))),
        _ => ("loading", None),
    }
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
        (Some(a), Some(b)) => (if crate::walletcache::updating(&e) { "partial" } else { "ready" }, render_overview(&e, &merge_overviews(&a, &b), false)),
        _ => ("loading", render_partial("all", &Value::Null)),
    }
}

/// `/portfolio/{wallet}/data`: the same body as an HTML fragment, for the page to poll while it is still filling in. With
/// `live=1` only the parts that change with prices (`live_parts`), and the chain is not asked about the wallet.
pub async fn wallet_data(State(app): State<App>, h: HeaderMap, Path(wallet): Path<String>, Query(qm): Q) -> Response {
    if !is_wallet(&wallet) && wallet != "all" {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if !q(&qm, "live").is_empty() {
        let (state, inner) = if wallet == "all" { combined_view(&app, &h) } else { current_view(&app, &wallet) };
        let mut parts = live_parts(&inner);
        parts["state"] = json!(state);
        return (StatusCode::OK, [("content-type", "application/json"), ("cache-control", "no-store")], parts.to_string()).into_response();
    }
    let look = if wallet == "all" { cookie_wallet(&h).unwrap_or_default() } else { wallet.clone() };
    crate::walletcache::look_first(&app, &look).await;
    let (state, inner) = if wallet == "all" { combined_view(&app, &h) } else { current_view(&app, &wallet) };
    (StatusCode::OK, [("content-type", "text/html; charset=utf-8"), ("cache-control", "no-store"), ("x-pf", state)], inner).into_response()
}

/// Shown while the full read is running: the balances if they are in, placeholders for the rest.
fn render_partial(_wallet: &str, t: &Value) -> String {
    let mut body = String::from(STYLE);
    body.push_str(r#"<style>@keyframes pfp{0%,100%{opacity:.35}50%{opacity:.75}}.skel{background:var(--card2);border-radius:8px;animation:pfp 1.2s ease-in-out infinite}.pfload{color:var(--mute);font-size:var(--t-sub);margin:16px 2px 4px;display:flex;align-items:center;gap:8px}.pfload i{width:8px;height:8px;border-radius:50%;background:var(--blue);animation:pfp 1s ease-in-out infinite}</style>"#);
    body.push_str(r#"<h1 class="sr pf-h1">Portfolio</h1>"#);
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
    // `x-ready`: every connected wallet has been read, so the portfolio page would open complete.
    let ready = matches!(connected_overview(&app, &h), ("ready", Some(_)));
    let respond = |count: i64, html: String, worth: Option<f64>| {
        let mut hm = HeaderMap::new();
        hm.insert("x-ready", HeaderValue::from_static(if ready { "1" } else { "0" }));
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

/// The notification list for an overview: styled like the clean Swiss-grid notification popover.
fn notifications_html(o: &Value, demo: bool) -> (usize, String) {
    let warns = o["warnings"].as_array().cloned().unwrap_or_default();
    let mut html = String::from(r#"<div class="nf-head"><b>Notifications</b><button type="button" data-nf-read="1">Mark all as read</button></div>"#);
    if warns.is_empty() {
        let gaps = o["notRead"].as_array().is_some_and(|a| !a.is_empty());
        html.push_str(if gaps { r#"<div class="empty">Part of your wallet could not be read. It is tried again in a few minutes.</div>"# } else { r#"<div class="empty">Nothing needs attention</div>"# });
    } else {
        html.push_str(r#"<div style="display:none">Needs attention</div>"#);
        for w in &warns {
            let sev = match s(w, "severity") { "danger" => "bad", "warning" => "warn", _ => "warn" };
            let ico = if sev == "bad" {
                r#"<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/></svg>"#
            } else {
                r#"<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><polygon points="12 2 2 7 12 12 22 7 12 2"/><polyline points="2 17 12 22 22 17"/><polyline points="2 12 12 17 22 12"/></svg>"#
            };
            let (title, sub, href) = match s(w, "type") {
                "lp_out_of_range" => (
                    format!("<b>{}</b> is out of range", esc(s(w, "pair"))),
                    format!("{} on {} · {} not earning fees", esc(&shown_dex(s(w, "dex"))), esc(s(w, "chain")), dollars(num(&w["valueUsd"]))),
                    if demo { "/portfolio".to_string() } else { w["manageLink"].as_str().unwrap_or("/portfolio").to_string() },
                ),
                "aave_health" => (
                    format!("<b>{} on {}</b> health factor {:.2}", esc(w["protocol"].as_str().unwrap_or("Aave")), esc(s(w, "chain")), num(&w["healthFactor"])),
                    format!("Below 1 the loan can be liquidated. {} borrowed.", dollars(num(&w["borrowedUsd"]))),
                    "/portfolio".to_string(),
                ),
                _ => (format!("<b>{}</b>", esc(s(w, "message"))), String::new(), "/portfolio".to_string()),
            };
            html.push_str(&format!(
                r#"<a class="nf-item" href="{}"><span class="nf-ico {sev}">{ico}</span><div class="nf-body">{title}<p>{sub}</p></div><span class="nf-meta"><span>Now</span><i class="nf-dot"></i></span></a>"#,
                esc(&href)
            ));
        }
    }
    let earn = count(&o["opportunities"]);
    if earn > 0 {
        html.push_str(&format!(
            r#"<a class="nf-item" href="/portfolio#earnmore"><span class="nf-ico ok"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M12 5v14M5 12l7 7 7-7"/></svg></span><div class="nf-body"><b>{earn} way{} to earn more</b><p>Idle stablecoins or higher yield vaults available.</p></div><span class="nf-meta"><i class="nf-dot"></i></span></a>"#,
            if earn == 1 { "" } else { "s" }
        ));
    }
    html.push_str(r#"<a class="nf-foot" href="/portfolio">View portfolio</a>"#);
    (warns.len(), html)
}

/// `/portfolio/demo`: a made-up wallet, so the page can be seen without connecting anything.
pub async fn demo() -> Response {
    let mut pg = Page::new("Portfolio sample", "portfolio", None);
    pg.canonical = Some("/portfolio/demo");
    pg.tools.push("wallet_overview");
    ok(pg.render(&render_overview("0x8a5a0000000000000000000000000000b723", &sample_overview(), true)), "public, max-age=300")
}

pub(super) const STYLE: &str = r#"<style>
body:has(.pf-h1) header .hd{visibility:hidden}@media (max-width:430px){body:has(h1.sr.pf-h1) header:has(.hd b) #themebtn{display:inline-grid!important}}
/* Every button on this page looks the same: quiet, dark words. */
:is(.pf-tray,.opp) .btn:is(.orange,.go){background:var(--card2);color:var(--text);border:1px solid var(--line2);font-weight:400}
.pf-live{display:inline-flex;align-items:center;gap:6px;color:var(--green);font-size:var(--t-foot);font-weight:400}.pf-live i{width:7px;height:7px;border-radius:50%;background:var(--green);display:inline-block}
.pf-tray{background:var(--card);border:1px solid var(--line);border-radius:16px;margin:14px 0}
.pf-trayhead{display:flex;align-items:center;justify-content:space-between;gap:12px;min-height:52px;padding:8px 16px;box-sizing:border-box}
.pf-trayhead h2{margin:0;font-size:var(--t-head);font-weight:600;display:flex;flex-wrap:wrap;align-items:center;gap:0 8px}
.pf-trayhead .sub{font-size:var(--t-sub);color:var(--mute);font-weight:400}
.pf-trayfoot{display:flex;align-items:center;justify-content:space-between;gap:12px;min-height:44px;padding:4px 16px;box-sizing:border-box;border-top:1px solid var(--line);margin-top:-1px;position:relative;font-size:var(--t-foot);color:var(--mute)}.pf-trayfoot:has(>.pf-more:only-child){justify-content:center}.pf-trayhead>a{white-space:nowrap}
.pf-in{border-top:1px solid var(--line)}
.pf-nwgrid{display:grid;grid-template-columns:minmax(0,1.4fr) minmax(0,1fr)}
.pf-nwleft{padding:20px 16px}
.pf-nwright{padding:20px 16px;display:flex;flex-direction:column;gap:14px}
.pf-big{font-family:var(--font);font-size:var(--t-hero);font-weight:600;letter-spacing:var(--tight);line-height:1.05;font-variant-numeric:tabular-nums}
.pf-big .cents{color:inherit;font-weight:600;letter-spacing:var(--tight)}
.pf-big2{font-family:var(--font);font-size:var(--t-large);font-weight:600;letter-spacing:var(--tight);margin:4px 0 12px;font-variant-numeric:tabular-nums}
.pf-lbl{font-size:var(--t-foot);font-weight:400;color:var(--mute);margin:0 0 8px}
.pf-delta{display:inline-flex;align-items:center;gap:6px;padding:4px 10px;border-radius:8px;font-size:var(--t-sub);font-weight:600;font-variant-numeric:tabular-nums}
.pf-delta.up{background:var(--green-soft);color:var(--green)}.pf-delta.dn{background:var(--red-soft);color:var(--red)}.pf-delta.flat{background:var(--card2);color:var(--mute)}
.pf-mgrid{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:12px;margin-top:24px}
.pf-mcell .mk{font-size:var(--t-foot);color:var(--mute);white-space:nowrap}
.pf-mcell .mv{font-family:var(--font);font-size:var(--t-title3);font-weight:600;margin-top:3px;font-variant-numeric:tabular-nums;color:var(--text)}
.pf-seg{display:flex;gap:3px;height:10px;border-radius:5px;overflow:hidden;margin:8px 0 12px;background:var(--card2)}
.pf-seg span{display:block;height:100%;border-radius:3px;min-width:3px}
.seg-wal{background:var(--text)}.seg-defi{background:var(--blue)}.seg-low{background:var(--mute)}
.pf-crows{display:flex;flex-direction:column;gap:7px;font-size:var(--t-sub)}
.pf-crow{display:grid;grid-template-columns:auto 1fr auto auto;align-items:center;gap:8px}
.pf-crow b{font-family:var(--font);font-variant-numeric:tabular-nums;font-weight:600}
.sq{width:10px;height:10px;border-radius:3px;display:inline-block;margin-right:6px;vertical-align:-1px}
.sq.wal{background:var(--text)}.sq.defi{background:var(--blue)}.sq.red{background:var(--red)}.sq.amb{background:var(--amber)}.sq.gry{background:var(--mute)}
.pf-alloc{display:grid;grid-template-columns:repeat(auto-fit,minmax(145px,1fr))}
.pf-aslice{padding:4px 16px 14px}
.pf-aslice .nm{font-size:var(--t-foot);color:var(--soft);display:flex;align-items:center;gap:6px}
.pf-aslice .nums{display:flex;align-items:baseline;justify-content:space-between;margin-top:6px;font-family:var(--font);font-variant-numeric:tabular-nums}
.pf-aslice .nums b{font-size:var(--t-head)}.pf-aslice .nums span{font-size:var(--t-foot);color:var(--mute)}
.pf-htool{padding:10px 16px;border-bottom:1px solid var(--line)}
.pf-dust{display:inline-flex;align-items:center;gap:6px;font-size:var(--t-foot);color:var(--soft);cursor:pointer;margin-left:auto}
.pf-htbl{width:100%;border-collapse:collapse;font-size:var(--t-sub)}
.pf-htbl th{font-size:var(--t-cap);color:var(--mute);font-weight:400;padding:9px 14px;border-bottom:1px solid var(--line);background:transparent;text-transform:none;letter-spacing:0}
.pf-htbl td{padding:11px 14px;border-bottom:1px dashed var(--line)}
.pf-htbl tr:last-child td{border-bottom:0}@media (min-width:641px){.pf-htbl :is(th,td):first-child{padding-left:16px}.pf-htbl :is(th,td):last-child{padding-right:16px}}
.pf-barmini{white-space:nowrap;display:inline-flex;align-items:center;gap:8px;min-width:96px}
.pf-barmini i{display:block;width:54px;height:6px;border-radius:3px;background:var(--card2);overflow:hidden;position:relative}
.pf-barmini b{display:block;height:100%;background:var(--soft);border-radius:3px}
.pf-ico{position:relative;width:30px;height:30px;border-radius:50%;background:var(--card2);border:1px solid var(--line2);display:inline-grid;place-items:center;font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-cap);font-weight:600;color:var(--text);flex:none}
.pf-ico em{font-style:normal}
.pf-ico>img:not(.pf-chb){position:absolute;inset:0;width:100%;height:100%;border-radius:50%;object-fit:cover}
.pf-ico .pf-chb{position:absolute;right:-3px;bottom:-3px;width:14px;height:14px;border-radius:50%;border:1.5px solid var(--card);background:var(--card);object-fit:cover}
.pf-ico.sm{width:24px;height:24px;font-size:var(--t-cap2)}.pf-ico.sm .pf-chb{width:12px;height:12px}
.pf-2col{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:14px;margin:14px 0}
.pf-posrow{display:grid;grid-template-columns:minmax(150px,.9fr) minmax(180px,1.5fr) auto;gap:14px;align-items:center;padding:14px 16px;border-bottom:1px dashed var(--line)}
.pf-posrow:last-child{border-bottom:0}
.pf-apy{display:inline-block;padding:2px 8px;border-radius:6px;background:var(--green-soft);color:var(--green);font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-foot);font-weight:600;margin-top:4px}
.pf-top{border-top:1px solid var(--line);border-bottom:1px solid var(--line)}.pf-aptop{padding:16px 16px 12px}
.pf-apcols{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:8px;font-size:var(--t-foot);color:var(--mute)}
.pf-apcols b{display:block;color:var(--text);font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-sub);margin-top:2px}
.pf-aprow{box-sizing:border-box;min-height:72px;display:flex;align-items:center;justify-content:space-between;gap:12px;padding:8px 16px;border-bottom:1px dashed var(--line)}
.pf-aprow:last-child{border-bottom:0}
.pf-apleft{display:flex;align-items:center;gap:10px;min-width:0}.pf-apleft>div{min-width:0}
.pf-aptit{font-size:var(--t-sub)}.pf-apsub{font-size:var(--t-foot);color:var(--mute);margin-top:3px;display:flex;align-items:center;gap:6px;flex-wrap:wrap}
.pf-apright{display:flex;align-items:center;gap:10px;flex:none}
.pf-ghead{display:flex;justify-content:space-between;align-items:flex-end;padding:16px 16px 6px}
.pf-gbig{font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-large);font-weight:600;line-height:1.1}.pf-gbig span{font-size:var(--t-sub);color:var(--mute);font-weight:400}
.pf-gright{text-align:right;font-size:var(--t-foot);color:var(--mute);font-family:var(--font);font-variant-numeric:tabular-nums}
.gaschart{display:flex;align-items:flex-end;gap:3px;height:54px;padding:8px 16px 14px}
.gaschart span{flex:1;background:var(--line2);border-radius:3px 3px 0 0;min-height:6px}
.pf-grow{box-sizing:border-box;min-height:48px;display:flex;align-items:center;justify-content:space-between;gap:10px;padding:8px 16px;border-bottom:1px dashed var(--line);font-size:var(--t-sub)}
.pf-grow:last-child{border-bottom:0}
.pf-gname{display:flex;align-items:center;gap:10px}
.pf-gmeta{display:flex;align-items:center;gap:14px;font-size:var(--t-foot)}
.pf-gcost{color:var(--blue);min-width:58px;text-align:right}
.pf-tray .rng.full span+span{display:none}.pf-tray .lp>span:has(>.rng){grid-column:1/-1;min-width:0}
/* Approvals and Gas: 4 rows of 72 and 6 rows of 48 are the same height. The rest opens with "Show all". */
.pf-list.op:not(.open)>:nth-child(n+4),.pf-list.tks:not(.open):not(.filt)>:nth-child(n+9),.pf-list.po:not(.open)>:nth-child(n+6),.pf-list.ap:not(.open)>:nth-child(n+5),.pf-list.gs:not(.open)>:nth-child(n+7){display:none}
.pf-tray .opp{margin:0!important;border:0;border-bottom:1px dashed var(--line);border-radius:0;background:none;padding:10px 16px}.pf-tray .opp:last-child{border-bottom:0}.pf-tray .opp>div:last-child{display:flex;align-items:center;gap:16px}.pf-tray .opp .gain{margin:0;white-space:nowrap}.pf-tray .opp .btn{width:auto;flex:1 0 auto}
button.pf-more{height:36px;min-height:36px;padding:0;background:none;border:0;color:var(--blue);font-size:var(--t-foot)}
@media (min-width:1101px){.pf-2col>.pf-tray{margin:0;display:grid;grid-row:span 4;grid-template-rows:subgrid;row-gap:0}#pf-approvals,#pf-gas,.pf-2col .pf-in:not(.pad){display:contents}
.pf-top{display:flex;flex-direction:column;justify-content:space-between}.pf-2col .pf-list{height:288px;overflow:hidden}.pf-2col .pf-list.open{overflow-y:auto}.pf-aptit,.pf-apsub{white-space:nowrap;overflow:hidden;text-overflow:ellipsis}.pf-apsub{flex-wrap:nowrap}
/* A position is one row on a computer: name, range, tokens, value, button. */
.pf-tray .lp,.pf-tray .lp.has{grid-template-columns:minmax(0,1fr) minmax(0,1.7fr) minmax(0,1.1fr) 100px 92px;gap:3px 24px;align-items:center;padding:12px 16px}
.pf-tray .lp>.a{grid-area:1/1}.pf-tray .lp>.b{grid-area:2/1}.pf-tray .lp>.rng,.pf-tray .lp>span:has(>.rng){grid-area:1/2/3/3;margin:0;max-width:none}.pf-tray .lp>.v{grid-area:1/4}.pf-tray .lp>.c{grid-area:2/4}.pf-tray .lp>.act{grid-area:1/5/3/6;justify-self:end}
.pf-tray .lp .rng{margin:0;max-width:none}.pf-tray .lp>.tk{grid-column:3;margin:0}.pf-tray .lp>.tk.go{grid-column:1/-1}.pf-tray .rng .lbl b{display:inline;margin-left:5px;font-size:inherit}}
.pfh{display:flex;align-items:baseline;justify-content:space-between;gap:12px;margin:22px 0 8px}.pfh h2{margin:0;font-size:var(--t-head)}
.alert,.opp{display:flex;gap:16px;align-items:center;justify-content:space-between;background:var(--card);border:1px solid var(--line);border-left:3px solid var(--line2);border-radius:12px;padding:12px 16px;margin:8px 0}
.alert.danger{border-left-color:var(--red)}.alert.warn{border-left-color:var(--amber)}.alert.info{border-left-color:var(--blue)}.opp{border-left-color:var(--green)}
.alert .t,.opp .t{min-width:0}.alert .t b,.opp .t b{color:var(--text);font-weight:600}.alert .t div,.opp .t div{color:var(--mute);font-size:var(--t-sub);margin-top:2px}.opp .t p{margin:0;color:var(--soft);font-size:var(--t-sub);line-height:1.45}
.alert .btn,.opp .btn{flex:none}.gain{color:var(--green);font-weight:600;font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-sub);margin-bottom:8px;text-align:right}
.rows{background:var(--card);border:1px solid var(--line);border-radius:12px;overflow:hidden}
.prow{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:2px 16px;padding:12px 16px;border-bottom:1px dashed var(--line);align-items:baseline}.prow:last-child{border-bottom:0}
.prow .a{font-weight:600;color:var(--text);overflow-wrap:anywhere}.prow .v{text-align:right;font-family:var(--font);font-variant-numeric:tabular-nums;font-weight:600}
.prow .b{color:var(--mute);font-size:var(--t-foot);min-width:0;overflow-wrap:anywhere}.prow .c{text-align:right;font-size:var(--t-foot);color:var(--mute);white-space:nowrap}.prow .c .ok{color:var(--green)}.prow .c .warn{color:var(--amber)}
.lp.has,.prow.has{grid-template-columns:minmax(0,1fr) auto auto}.has>.act{grid-column:3;grid-row:1/3;align-self:center}.has>.act .btn{height:36px;min-height:36px}
.lp{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:3px 16px;padding:14px 16px;border-bottom:1px dashed var(--line);align-items:baseline}.lp:last-child{border-bottom:0}
.lp .a{font-weight:600;color:var(--text);overflow-wrap:anywhere}.lp .fee{white-space:nowrap;color:var(--mute);font-weight:400;font-size:var(--t-foot);margin-left:8px}
.lp .v{text-align:right;font-family:var(--font);font-variant-numeric:tabular-nums;font-weight:600}.lp .b{color:var(--mute);font-size:var(--t-foot);overflow-wrap:anywhere}.lp .c{text-align:right;font-size:var(--t-foot);color:var(--mute)}.lp .c .ok{color:var(--green)}.lp .c .warn{color:var(--amber)}
.rng{grid-column:1/-1;margin-top:8px;max-width:580px}.rng .track{position:relative;height:8px;border-radius:4px;background:var(--card2)}.rng .fill{position:absolute;top:0;bottom:0;border-radius:4px;background:linear-gradient(90deg,var(--blue) var(--at,50%),var(--green) var(--at,50%))}
.rng.out .fill{background:var(--amber)}
/* The first token is green (held above the price), the second blue (below it), as on the Add page. */
.tk.two>span::before{content:"";display:inline-block;width:8px;height:8px;border-radius:50%;margin-right:6px;background:var(--green)}.tk.two>span+span::before{background:var(--blue)}
.rng i{position:absolute;top:-4px;width:3px;height:16px;border-radius:2px;background:var(--text);transform:translateX(-50%)}.rng.out i{background:var(--amber)}
.rng .lbl{display:flex;justify-content:space-between;gap:8px;font-size:var(--t-foot);color:var(--mute);margin-top:7px;font-family:var(--font);font-variant-numeric:tabular-nums}.rng .lbl b{color:var(--text);font-weight:600}.rng .lbl b{display:block;font-size:var(--t-sub)}.rng .lbl{flex-wrap:wrap}.rng .lbl b{white-space:nowrap}.rng .lbl:has(+.hint) span{flex:1}.rng .lbl:has(+.hint) span:nth-child(2){text-align:center}.rng .lbl:has(+.hint) span:nth-child(3){text-align:right}.rng .hint{display:flex;flex-wrap:wrap;justify-content:space-between;gap:2px 12px;margin-top:6px;font-size:var(--t-foot);color:var(--mute)}.rng.out .hint span:first-child{color:var(--amber)}
.tk{grid-column:1/-1;display:flex;flex-wrap:wrap;gap:3px 16px;font-size:var(--t-foot);color:var(--soft);margin-top:6px;font-family:var(--font);font-variant-numeric:tabular-nums}.tk b{color:var(--text);font-weight:400}.tk.m{color:var(--mute);font-size:var(--t-foot);margin-top:2px}
.pfbadge{display:inline-block;padding:2px 8px;border-radius:6px;font-size:var(--t-cap);font-weight:600}
.pfbadge.bad{background:var(--red-soft);color:var(--red)}.pfbadge.warn{background:var(--amber-soft);color:var(--amber)}.pfbadge.ok{background:var(--card2);color:var(--soft)}
.hfbar{height:8px;border-radius:4px;background:var(--card2);overflow:hidden;margin:6px 0}.hfbar i{display:block;height:100%;border-radius:4px;background:var(--green)}.hfbar.warn i{background:var(--amber)}.hfbar.bad i{background:var(--red)}
.sample{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:10px 14px;margin:10px 0;color:var(--soft);font-size:var(--t-sub);display:flex;justify-content:space-between;align-items:center}
@media (max-width:1100px){.pf-2col{grid-template-columns:minmax(0,1fr);gap:0;margin:0}}
@media (max-width:900px){.pf-nwgrid{grid-template-columns:minmax(0,1fr)}.pf-nwright{padding-top:0}.pf-posrow{grid-template-columns:1fr}}
@media (max-width:640px){.pf-big{font-size:var(--t-large)}.alert,.opp{flex-direction:column;align-items:stretch;gap:12px}.alert .btn,.opp .btn{width:100%}.gain{text-align:left}}
</style>"#;

/// Shared compressed token icon (`/logo/token/{chain}/{address}`) + optional corner chain icon (`/logo/chain/{chain}`),
/// with crisp 2-letter monogram fallback if no logo exists.
pub(super) fn token_ico(chain_id: i64, chain_name: &str, addr: &str, sym: &str, small: bool) -> String {
    let mono: String = sym.chars().take(2).collect();
    let cls = if small { "pf-ico sm" } else { "pf-ico" };
    let tok_img = if !addr.is_empty() && addr != "native" && chain_id > 0 {
        format!(r#"<img src="{}" alt="" width="28" height="28" loading="lazy" decoding="async" onerror="this.remove()">"#, esc(&crate::logos::token_logo_path(chain_id, addr)))
    } else if !chain_name.is_empty() && (addr == "native" || addr.is_empty()) {
        format!(r#"<img src="{}" alt="" width="28" height="28" loading="lazy" decoding="async" onerror="this.remove()">"#, esc(&crate::logos::chain_logo_path(chain_name)))
    } else {
        String::new()
    };
    let ch_badge = if !chain_name.is_empty() && !addr.is_empty() && addr != "native" {
        format!(r#"<img class="pf-chb" src="{}" alt="" width="14" height="14" loading="lazy" decoding="async" onerror="this.remove()">"#, esc(&crate::logos::chain_logo_path(chain_name)))
    } else {
        String::new()
    };
    format!(r#"<span class="{cls}"><em>{}</em>{tok_img}{ch_badge}</span>"#, esc(&mono))
}

fn chain_ico(chain_name: &str, small: bool) -> String {
    let mono: String = chain_name.chars().take(2).collect();
    let cls = if small { "pf-ico sm" } else { "pf-ico" };
    let img = if !chain_name.is_empty() {
        format!(r#"<img src="{}" alt="" width="22" height="22" loading="lazy" decoding="async" onerror="this.remove()">"#, esc(&crate::logos::chain_logo_path(chain_name)))
    } else {
        String::new()
    };
    format!(r#"<span class="{cls}"><em>{}</em>{img}</span>"#, esc(&mono))
}

/// Format `$109,280.96` with muted `.96` fractional cents like the Swiss-grid portfolio hero.
fn hero_dollars(x: f64) -> String {
    let sign = if x < 0.0 { "-" } else { "" };
    let abs = x.abs();
    let whole = abs.floor() as u64;
    let cents = ((abs - abs.floor()) * 100.0).round() as u64;
    let (whole, cents) = if cents >= 100 { (whole + 1, 0) } else { (whole, cents) };
    format!(r#"{sign}${}<span class="cents">.{cents:02}</span>"#, thousands(whole))
}

/// The button under a list that shows only its first rows, so one long list never pushes the rest of the page away.
fn show_all(n: usize, shown: usize) -> String {
    if n <= shown { return String::new(); }
    format!(r#"<div class="pf-trayfoot"><button type="button" class="pf-more" data-n="{n}" aria-expanded="false">Show all {n}</button></div>"#)
}

/// The whole wallet page. `demo` renders a sample: its buttons lead back to the entry page and nothing is built.
fn render_overview(wallet: &str, o: &Value, demo: bool) -> String {
    let b = &o["breakdown"];
    let mut body = String::from(STYLE);
    if demo {
        body.push_str(r#"<div class="sample"><span>Sample data</span><a class="btn" href="/portfolio?change=1">Use your wallet</a></div>"#);
    }

    let net_worth = num(&o["netWorthUsd"]);
    let chg_usd = num(&o["change24hUsd"]);
    let chg_pct = num(&o["change24hPct"]);
    let blended_apy = num(&o["blendedApyPct"]);
    let wal_usd = num(&b["walletUsd"]);
    let proto_usd = num(&b["protocolsUsd"]);
    let lp_usd = num(&b["liquidityPoolsUsd"]);
    let defi_usd = proto_usd + lp_usd;
    let debt_usd = num(&b["debtUsd"]);
    let collect = num(&b["uncollectedFeesUsd"]) + num(&b["stakingRewardsUsd"]);
    let toks = o["holdings"]["walletTokens"].as_array().cloned().unwrap_or_default();
    let lps = o["holdings"]["liquidityPools"].as_array().cloned().unwrap_or_default();
    let protos = o["holdings"]["protocols"].as_array().cloned().unwrap_or_default();

    let mut net_set: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for t in &toks {
        let c = s(t, "chain");
        if !c.is_empty() { net_set.insert(c.to_string()); }
    }
    for p in &lps {
        let c = s(p, "chain");
        if !c.is_empty() { net_set.insert(c.to_string()); }
    }

    // No title block: the page starts with the money. The name stays for screen readers only.
    body.push_str(r#"<h1 class="sr pf-h1">Portfolio</h1>"#);

    // Card 1: Net worth & Composition (Screenshot 1)
    let delta_cls = if chg_pct > 0.01 { "up" } else if chg_pct < -0.01 { "dn" } else { "flat" };
    let delta_arrow = if chg_pct > 0.01 { "&#8599;" } else if chg_pct < -0.01 { "&#8600;" } else { "" };
    let gross = (wal_usd + defi_usd + debt_usd).max(0.01);
    let w_pct = (wal_usd / gross * 100.0).clamp(0.0, 100.0);
    let d_pct = (defi_usd / gross * 100.0).clamp(0.0, 100.0);
    let b_pct = (debt_usd / gross * 100.0).clamp(0.0, 100.0);

    let mut cells = vec![("In protocols", dollars(proto_usd)), ("Liquidity pools", dollars(lp_usd))];
    if collect >= 0.01 {
        cells.push(("To collect", dollars(collect)));
    }
    let strip_html: String = cells.iter().map(|(k, v)| format!(r#"<div class="pf-mcell"><div class="mk">{k}</div><div class="mv">{}</div></div>"#, live(&format!("c{k}"), v))).collect();

    let moved_html = if o["movedMostToday"].is_object() {
        let m = &o["movedMostToday"];
        let mp = num(&m["change24hPct"]);
        let mc = if mp >= 0.0 { "var(--green)" } else { "var(--red)" };
        let sym_m = s(m, "symbol");
        let ch_m = s(m, "chain");
        let ico_m = toks
            .iter()
            .find(|t| s(t, "symbol").eq_ignore_ascii_case(sym_m))
            .map(|t| token_ico(t["chainId"].as_i64().unwrap_or(0), s(t, "chain"), s(t, "address"), sym_m, true))
            .unwrap_or_else(|| chain_ico(ch_m, true));
        format!(
            r#"<div><div class="pf-lbl">Moved most today</div><div class="pf-crow">{}<b>{}</b>{}<span class="muted" style="font-variant-numeric:tabular-nums">{}</span></div></div>"#,
            live("moveico", &ico_m),
            live("movesym", &esc(sym_m)),
            live("movepct", &format!(r#"<i style="color:{mc};font-style:normal;font-weight:600;font-variant-numeric:tabular-nums">{mp:+.2}%</i>"#)),
            live("moveusd", &dollars(num(&m["usd"]))),
        )
    } else {
        String::new()
    };

    let earns = if blended_apy >= 0.05 { format!(r#"<span class="muted" style="font-size:var(--t-foot)">Earns <b style="color:var(--text)">{blended_apy:.1}% a year</b></span>"#) } else { String::new() };
    body.push_str(&format!(
        r#"<div class="pf-tray"><div class="pf-trayhead"><h2>Net worth</h2>{earns}</div>
<div class="pf-in pf-nwgrid">
  <div class="pf-nwleft">
    <div class="pf-big">{}</div>
    <div style="display:flex;align-items:center;gap:10px;flex-wrap:wrap;margin-top:10px">{}<span class="muted" style="font-size:var(--t-sub);font-variant-numeric:tabular-nums">{} past 24h</span></div>
    <div class="pf-mgrid">{strip_html}</div>
  </div>
  <div class="pf-nwright">
    <div>
      <div class="pf-lbl">Composition</div>
      <div class="pf-seg"><span class="seg-wal" {}"></span><span class="seg-defi" {}"></span>{}</div>
      <div class="pf-crows">
        <div class="pf-crow"><span class="sq wal"></span><span>In wallets</span><b>{}</b><span class="muted">{}</span></div>
        <div class="pf-crow"><span class="sq defi"></span><span>In DeFi</span><b>{}</b><span class="muted">{}</span></div>
        {}
      </div>
    </div>
    {moved_html}
  </div>
</div></div>"#,
        live("net", &hero_dollars(net_worth)),
        live("day", &format!(r#"<i class="pf-delta {delta_cls}" style="font-style:normal">{delta_arrow} {chg_pct:+.2}%</i>"#)),
        live("dayusd", &dollars(chg_usd)),
        live_width("wal", w_pct),
        live_width("defi", d_pct),
        if debt_usd > 0.0 { format!(r#"<span class="hatch-red" {}"></span>"#, live_width("debt", b_pct)) } else { String::new() },
        live("wal", &dollars(wal_usd)),
        live("walp", &format!("{w_pct:.0}%")),
        live("defi", &dollars(defi_usd)),
        live("defip", &format!("{d_pct:.0}%")),
        if debt_usd > 0.0 { format!(r#"<div class="pf-crow"><span class="sq red"></span><span>Borrowed</span><b style="color:var(--red)">-{}</b><span class="muted">{b_pct:.0}%</span></div>"#, dollars(debt_usd)) } else { String::new() },
    ));

    // Where idle money could earn more, with the action one tap away.
    let opps = o["opportunities"].as_array().cloned().unwrap_or_default();
    if !opps.is_empty() {
        body.push_str(r#"<div class="pf-tray" id="earnmore"><div class="pf-trayhead"><h2>Could earn more</h2></div><div class="pf-in pf-list op">"#);
        for p in opps.iter().take(8) {
            let go = if demo { Some("/portfolio".to_string()) } else { do_link(wallet, &p["act"]) };
            let btn = go.map(|l| format!(r#"<a class="btn orange" href="{}">Do this</a>"#, esc(&l))).unwrap_or_default();
            let more = if count(&p["act"]) > 1 { " Then a second step follows." } else { "" };
            let gain = p["extraPerYearUsd"].as_f64().map(|x| format!(r#"<div class="gain">+{}/yr</div>"#, dollars(x))).unwrap_or_default();
            body.push_str(&format!(r#"<div class="opp"><div class="t"><p>{}{more}</p></div><div>{gain}{btn}</div></div>"#, esc(s(p, "message"))));
        }
        body.push_str(&format!("</div>{}</div>", show_all(opps.len().min(8), 3)));
    }

    // Card 2: Assets — Allocation bar + Holdings table with Search/Network/Hide dust (Screenshots 2 & 3)
    let alloc_total = (defi_usd + wal_usd).max(0.01);
    let mut slices: Vec<(String, f64, &str)> = Vec::new();
    if defi_usd > 0.0 {
        slices.push(("DeFi positions".into(), defi_usd, "var(--blue)"));
    }
    let shades = ["var(--text)", "var(--soft)", "var(--mute)", "var(--line2)"];
    let mut top_sum = defi_usd;
    // A slice under one percent cannot be seen in the bar: it goes with the rest.
    for (i, t) in toks.iter().take(4).filter(|t| num(&t["usd"]) >= alloc_total / 100.0).enumerate() {
        let u = num(&t["usd"]);
        slices.push((s(t, "symbol").to_string(), u, shades[i % shades.len()]));
        top_sum += u;
    }
    if alloc_total - top_sum >= alloc_total / 1000.0 && alloc_total - top_sum > 0.5 {
        slices.push(("Everything else".into(), alloc_total - top_sum, "var(--line)"));
    }
    // The card above already splits wallet from DeFi: this one shows only when it adds the tokens.
    if slices.len() > 2 {
        let bar_segs: String = slices.iter().enumerate().map(|(i, (_, u, col))| format!(r#"<span {};background:{col}"></span>"#, live_width(&format!("a{i}"), (u / alloc_total * 100.0).max(1.5)))).collect();
        let legend: String = slices.iter().enumerate().map(|(i, (nm, u, col))| {
            format!(r#"<div class="pf-aslice"><div class="nm"><span class="sq" style="background:{col}"></span>{}</div><div class="nums"><b>{}</b><span>{}</span></div></div>"#, live(&format!("an{i}"), &esc(nm)), live(&format!("ap{i}"), &format!("{:.1}%", u / alloc_total * 100.0)), live(&format!("av{i}"), &dollars(*u)))
        }).collect();
        body.push_str(&format!(
            r#"<div class="pf-tray"><div class="pf-trayhead"><h2>Allocation</h2></div><div class="pf-in"><div style="padding:14px 16px"><div class="pf-seg" style="height:12px;margin:0">{bar_segs}</div></div><div class="pf-alloc">{legend}</div></div></div>"#,
        ));
    }

    if !toks.is_empty() {
        let tok_total: f64 = toks.iter().map(|t| num(&t["usd"])).sum::<f64>().max(0.01);
        let opts: Vec<(String, String)> = std::iter::once(("all".to_string(), "All networks".to_string())).chain(net_set.iter().map(|c| (c.to_lowercase(), crate::overview::chain_name(c)))).collect();
        let nets = ui::Pick { name: "net", title: "Network", cur: "all", none: "all", opts: &opts, logos: &[] }.filter();
        let (find, dust) = (ui::search("hq", "pf-hq", "", "Search tokens"), ui::toggle("", "pf-hdust", "Hide dust", false));
        let mut hrows = String::new();
        for t in &toks {
            let sym = s(t, "symbol");
            let ch = s(t, "chain");
            let usd_v = num(&t["usd"]);
            let share = (usd_v / tok_total * 100.0).clamp(0.0, 100.0);
            let px = t["priceUsd"].as_f64().map(dollars).unwrap_or_else(|| "n/a".into());
            let chg_cell = match t["change24hPct"].as_f64() {
                Some(c) if c > 0.01 => format!(r#"<span style="color:var(--green)">&#8599; +{c:.1}%</span>"#),
                Some(c) if c < -0.01 => format!(r#"<span style="color:var(--red)">&#8600; {c:.1}%</span>"#),
                Some(_) => r#"<span class="muted">0.0%</span>"#.into(),
                None => r#"<span class="muted">-</span>"#.into(),
            };
            let cid = t["chainId"].as_i64().unwrap_or(0);
            let addr = s(t, "address");
            let ico = token_ico(cid, ch, addr, sym, false);
            let k = |part: &str| format!("{}{part}", live_key("t", &cid.to_string(), addr));
            hrows.push_str(&format!(
                r#"<tr class="pf-hrow" data-q="{} {}" data-c="{}" data-usd="{usd_v:.2}"><td><div style="display:flex;align-items:center;gap:10px">{ico}<div><b>{}</b><div class="muted" style="font-size:var(--t-foot)">{}</div></div></div></td><td class="n">{}</td><td class="n">{}</td><td class="n">{} {}</td><td class="n"><span class="pf-barmini"><i><b {}"></b></i><span class="muted">{}</span></span></td><td class="n"><b>{}</b></td></tr>"#,
                esc(&sym.to_lowercase()),
                esc(&ch.to_lowercase()),
                esc(&ch.to_lowercase()),
                esc(sym),
                esc(&crate::overview::chain_name(ch)),
                live(&k("p"), &px),
                live(&k("c"), &chg_cell),
                esc(&amount(s(t, "amount"))),
                esc(sym),
                live_width(&k("s"), share),
                live(&k("s"), &format!("{share:.0}%")),
                live(&k("v"), &dollars(usd_v)),
            ));
        }
        body.push_str(&format!(
            r#"<div class="pf-tray"><div class="pf-trayhead"><h2>Holdings <span class="sub">{} across {}</span></h2>{}</div>
<div class="pf-in"><div class="tb pf-htool"><div class="tb-l">{find}{nets}{dust}</div></div>
<div class="scroll"><table class="pf-htbl" data-sort><thead><tr><th>Asset</th><th class="n">Price</th><th class="n">24h</th><th class="n">Balance</th><th class="n">Of tokens</th><th class="n">Value</th></tr></thead><tbody class="pf-list tks" data-folded="1">{hrows}</tbody></table></div></div>{}</div>"#,
            ui::count(toks.len(), "token"),
            ui::count(net_set.len().max(1), "network"),
            if !demo && toks.iter().filter(|t| super::sell_page::sellable(t)).count() > 1 { r#"<a class="btn" href="/sell">Sell several</a>"# } else { "" },
            show_all(toks.len(), 8),
        ));
    }

    // Card 3: Yield & risk — DeFi positions (Screenshot 4)
    let mut defi_rows = String::new();
    for g in &protos {
        let proto = s(g, "protocol");
        for p in g["positions"].as_array().into_iter().flatten() {
            if let Some(hf) = p["healthFactor"].as_f64() {
                let pct = ((hf / 3.0) * 100.0).clamp(10.0, 100.0);
                let cls = if hf < 1.25 { " bad" } else if hf < 1.6 { " warn" } else { "" };
                let drop = p["liquidationDropPct"].as_f64().map(|d| format!("Buffer {d:.1}% &middot; safe above 1.5")).unwrap_or_else(|| "Safe above 1.5".into());
                let apy_pill = p["apyPct"].as_f64().map(|a| format!(r#"<div class="pf-apy">{a:.1}% APY</div>"#)).unwrap_or_default();
                defi_rows.push_str(&format!(
                    r#"<div class="pf-posrow"><div style="display:flex;align-items:center;gap:10px">{}<div><b>{}</b><div class="muted" style="font-size:var(--t-foot)">{} &middot; Lending</div></div></div><div><div style="display:flex;justify-content:space-between;font-size:var(--t-foot)"><span class="muted">Health factor</span><b class="mono" style="color:var(--green)">{hf:.2}</b></div><div class="hfbar{cls}"><i style="width:{pct:.0}%"></i></div><div class="muted" style="font-size:var(--t-foot)">{drop}</div></div><div style="text-align:right"><div class="mono" style="font-weight:600">{}</div>{apy_pill}</div></div>"#,
                    chain_ico(s(p, "chain"), false),
                    esc(proto),
                    esc(s(p, "chain")),
                    dollars(num(&p["suppliedUsd"]) - num(&p["borrowedUsd"])),
                ));
            } else if let Some(mat) = p["maturity"].as_str() {
                let apy_pill = p["apyPct"].as_f64().map(|a| format!(r#"<div class="pf-apy">{a:.1}% APY</div>"#)).unwrap_or_default();
                defi_rows.push_str(&format!(
                    r#"<div class="pf-posrow"><div style="display:flex;align-items:center;gap:10px"><span class="pf-ico">PE</span><div><b>{proto}</b><div class="muted" style="font-size:var(--t-foot)">{} &middot; Fixed yield</div></div></div><div><div style="display:flex;justify-content:space-between;font-size:var(--t-foot)"><span class="muted">Matures {mat}</span></div><div class="hfbar"><i class="hatch-gray" style="width:45%"></i></div><div class="muted" style="font-size:var(--t-foot)">{}</div></div><div style="text-align:right"><div class="mono" style="font-weight:600">{}</div>{apy_pill}</div></div>"#,
                    esc(s(p, "chain")),
                    esc(s(p, "symbol")),
                    dollars(num(&p["usd"])),
                ));
            }
        }
    }

    // Liquidity positions: only the pools, so the total above them is theirs.
    body.push_str(&format!(
        r#"<div class="pf-tray" id="lps"><div class="pf-trayhead"><h2>Liquidity positions <span class="sub">{} open &middot; {} in pools</span></h2><a href="/pools" style="font-size:var(--t-foot)">All pools</a></div><div class="pf-in pf-list po">{}</div>{}</div>"#,
        lps.len(),
        live("work", &dollars(lp_usd)),
        if lps.is_empty() {
            r#"<div class="pad muted">No liquidity positions</div>"#.to_string()
        } else {
            lps.iter().map(|p| lp_card(p, !demo)).collect::<String>()
        },
        show_all(lps.len(), 5),
    ));

    // Protocol positions summary
    let proto_rows: String = defi_rows
        + &protos
            .iter()
            .take(40)
            // Every position of this protocol already has its own row above: no second line for the same money.
            .filter(|g| !g["positions"].as_array().is_some_and(|l| !l.is_empty() && l.iter().all(|p| p["healthFactor"].is_number() || p["maturity"].is_string())))
            .map(|p| proto_rows(p, demo))
            .collect::<String>();
    if !proto_rows.is_empty() {
        let rows = proto_rows.matches(r#"class="prow"#).count() + proto_rows.matches(r#"class="pf-posrow"#).count();
        body.push_str(&format!(r#"<div class="pf-tray"><div class="pf-trayhead"><h2>In protocols</h2></div><div class="pf-in pf-list po">{proto_rows}</div>{}</div>"#, show_all(rows, 5)));
    }

    // Cards 4 & 5: Approvals & Gas side-by-side (Screenshots 5 & 6)
    let card_approvals = if demo {
        r#"<div class="pf-tray"><div class="pf-trayhead"><h2>Approvals <span class="sub">Sample</span></h2></div><div class="pf-in"><div class="pf-top pf-aptop"><div class="k">Exposed to flagged spenders</div><div class="pf-big2">$1.54</div><div class="pf-seg"><span class="hatch-amber" style="width:100%"></span></div><div class="pf-apcols"><div><span class="sq red"></span>High risk<b>$0.00</b></div><div><span class="sq amb"></span>Medium risk<b>$1.54</b></div><div><span class="sq gry"></span>Low risk<b>$0.00</b></div></div></div><div class="pf-list ap"><div class="pf-aprow"><div class="pf-apleft"><span class="pf-ico">US</span><div><div class="pf-aptit"><b>USDC</b> &rarr; <span>Uniswap Universal Router</span></div><div class="pf-apsub"><span class="pfbadge warn">Medium risk</span> <span>Unlimited &middot; Base</span></div></div></div><div class="pf-apright"><a class="btn" href="/portfolio?change=1">Revoke</a></div></div></div></div><div class="pf-trayfoot"><span>Connect your wallet to see your own approvals</span></div></div>"#.to_string()
    } else {
        r#"<div class="pf-tray"><div class="pf-trayhead"><h2>Approvals <span class="sub">All chains</span></h2></div><div id="pf-approvals"><div class="pf-in pad muted">Scanning ERC-20 approvals...</div></div></div>"#.to_string()
    };
    let card_gas = if demo {
        format!(
            r#"<div class="pf-tray"><div class="pf-trayhead"><h2>Gas <span class="sub">Cost of a swap</span></h2><span class="pf-live"><i></i>Live</span></div><div class="pf-in"><div class="pf-top"><div class="pf-ghead"><div><div class="k">Ethereum base fee</div><div class="pf-gbig">10.1 <span>gwei</span></div></div><div class="pf-gright"><div>Last 24 blocks</div><div>avg 9.91</div></div></div><div class="gaschart"><span style="height:68%"></span><span style="height:72%"></span><span style="height:70%"></span><span style="height:74%"></span><span style="height:78%"></span><span style="height:82%"></span><span style="height:76%"></span><span style="height:80%"></span><span style="height:84%"></span><span style="height:79%"></span><span style="height:75%"></span><span class="hatch-orange" style="height:81%"></span></div></div><div class="pf-list gs"><div class="pf-grow"><div class="pf-gname">{}<b>Ethereum</b></div><div class="pf-gmeta"><span class="mono muted">10.1 gwei</span><span class="muted">~12s</span><b class="mono pf-gcost">$2.31</b></div></div><div class="pf-grow"><div class="pf-gname">{}<b>Base</b></div><div class="pf-gmeta"><span class="mono muted">0.0133 gwei</span><span class="muted">~2s</span><b class="mono pf-gcost">$0.03</b></div></div><div class="pf-grow"><div class="pf-gname">{}<b>Solana</b></div><div class="pf-gmeta"><span class="mono muted">6,250 uL</span><span class="muted">~1s</span><b class="mono pf-gcost">$0.0025</b></div></div></div></div><div class="pf-trayfoot"><span>Sample prices</span></div></div>"#,
            chain_ico("ethereum", true),
            chain_ico("base", true),
            chain_ico("solana", true),
        )
    } else {
        r#"<div class="pf-tray"><div class="pf-trayhead"><h2>Gas <span class="sub">Cost of a swap</span></h2><span class="pf-live"><i></i>Live</span></div><div id="pf-gas"><div class="pf-in pad muted">Loading live gas prices...</div></div></div>"#.to_string()
    };
    body.push_str(&format!(r#"<div class="pf-2col">{card_approvals}{card_gas}</div>"#));

    let age = o["dataAge"]["ageMinutes"].as_u64().map(|m| {
        let read = if m == 0 { "Balances read just now".to_string() } else { format!("Balances read {m} min ago") };
        match o["dataAge"]["prices"]["poolPriceSeconds"].as_u64() {
            Some(sec) => format!("{read}, pool prices {}", if sec < 60 { format!("{sec} seconds ago") } else { format!("{} min ago", sec / 60) }),
            None => read,
        }
    }).unwrap_or_default();
    body.push_str(&format!(r#"<div class="pad muted" style="font-size:var(--t-foot)">{}<a href="/try?tool=wallet&amp;args={}">JSON</a></div>"#, if age.is_empty() { String::new() } else { format!("{} · ", live("age", &age)) }, esc(&urlenc(&json!({ "action": "overview", "wallet": wallet }).to_string()))));
    body
}

/// A made-up overview shaped like the real one, for the sample page and the tests.
pub(super) fn sample_overview() -> Value {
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
                  "price": { "current": 3125.4, "rangeLow": 3300.0, "rangeHigh": 3650.0, "unit": "USDC per WETH", "toLowPct": 5.59, "toHighPct": 16.78, "toEnterPct": 5.59 }, "amounts": { "WETH": 0.0028, "USDC": 0.4 }, "uncollectedFees": { "WETH": 0.00002, "USDC": 0.05 }, "staked": { "reward": "AERO", "earned": 0.41, "earnedUsd": 0.31 } },
                { "chain": "Base", "dex": "Aero", "pair": "SOL-cbBTC", "valueUsd": 7.13, "inRange": false, "uncollectedFeesUsd": 0.08, "autoManaged": false, "tokenId": "4733120", "feePct": 0.3,
                  "price": { "current": 0.00212, "rangeLow": 0.00185, "rangeHigh": 0.00198, "unit": "cbBTC per SOL" }, "amounts": { "SOL": 0.0, "cbBTC": 0.0000761 }, "uncollectedFees": { "SOL": 0.0004, "cbBTC": 0.0 } },
                { "chain": "Base", "dex": "Uniswap V3", "pair": "ETH-USDC", "valueUsd": 62.0, "inRange": true, "uncollectedFeesUsd": 0.73, "autoManaged": true, "tokenId": "2210455", "feePct": 0.05,
                  "price": { "current": 3125.4, "rangeLow": 2980.0, "rangeHigh": 3290.0, "unit": "USDC per ETH", "toLowPct": -4.65, "toHighPct": 5.27 }, "amounts": { "ETH": 0.0103, "USDC": 29.8 }, "uncollectedFees": { "ETH": 0.00012, "USDC": 0.35 } },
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
    pg.noindex = true;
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
    fn the_small_answer_names_every_changing_part_of_the_page() {
        let o = sample_overview();
        let h = render_overview("0x8a5a0000000000000000000000000000b723", &o, true);
        let v = live_parts(&h);
        let (texts, widths) = (v["l"].as_object().unwrap(), v["w"].as_object().unwrap());
        assert!(texts["net"].as_str().unwrap().contains("$97") && texts["wal"] == "$1.54" && widths["wal"].as_str().unwrap().ends_with('%'), "{v}");
        // Each name once on the page, with nothing named inside another part, and each found again.
        assert_eq!((h.matches("data-l=\"").count(), h.matches("data-w=\"").count()), (texts.len(), widths.len()), "{v}");
        assert!(texts.values().chain(widths.values()).all(|t| !t.as_str().unwrap().contains("data-")));
        assert!(v.to_string().len() * 4 < h.len());
    }

    #[test]
    fn deposits_get_a_withdraw_button() {
        let a = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";
        let g = json!({ "protocol": "Aave V3", "category": "Lending", "usd": 45.0, "positions": [
            { "chainId": 8453, "chain": "Base", "kind": "lent", "name": "Aave V3 account", "usd": 45.0 },
            { "chainId": 8453, "chain": "Base", "kind": "aToken", "name": "aBasUSDC (supplied)", "valueUsd": 45.0, "usd": null, "underlying": { "symbol": "USDC", "amount": 45.0, "address": a } }] });
        let h = proto_rows(&g, false);
        assert!(h.contains(&format!("kind=unlend&amp;chain=8453&amp;token={a}")) && h.contains(">USDC<") && h.contains("45 USDC") && !h.contains("aBas") && !h.contains("Other positions"), "{h}");
        assert!(!proto_rows(&g, true).contains("Withdraw"), "the sample page has nothing to withdraw");
        let other = json!({ "protocol": "SparkLend", "category": "Lending", "usd": 9.0, "positions": [{ "chainId": 1, "kind": "aToken", "valueUsd": 9.0, "underlying": { "symbol": "DAI", "address": a } }] });
        let h = proto_rows(&other, false);
        assert!(h.contains("1 position") && !h.contains("Withdraw"));
    }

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
        for want in ["$5.77", "Could earn more", "+$0.06/yr", "To collect", "$1.96", "Liquidity positions", "In protocols", "Sample data", "4821907", "Full range", "<span>Fees</span>", "Staked · earned 0.41 AERO ($0.31)", "Low<b>3,300</b>", "Now<b>3,125</b>", "High<b>3,650</b>", "Back in range if the price rises 5.6%", "Leaves the range 4.7% down or 5.3% up", "USDC per WETH"] {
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
        assert!(!notifications_html(&json!({ "warnings": [], "notRead": ["Ethereum Uniswap V4"] }), false).1.contains("Nothing needs attention"));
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
