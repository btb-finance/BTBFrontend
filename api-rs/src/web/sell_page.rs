//! Sell several tokens at once (`/sell`, in the side panel from Portfolio).
//!
//! Every number comes from `build_sell_many` (prices first, then the transaction) and `sell_many_status`; the person
//! signs in their own wallet (`window.btbRun`), a Safe on the sign page.

use super::portfolio_page::{dollars, live, live_key, live_parts, num, token_ico};
use super::*;

const MAX: usize = 20;

fn reply(status: StatusCode, v: Value) -> Response {
    (status, [("content-type", "application/json"), ("cache-control", "no-store")], v.to_string()).into_response()
}

/// A token that can be sold here: a real token (not the coin that pays gas) on a chain with swaps.
pub(super) fn sellable(t: &Value) -> bool {
    let chain = t["chainId"].as_i64().unwrap_or(0);
    crate::sellmany::is_token(s(t, "address")) && (crate::sellmany::cow_network(chain).is_some() || crate::swap::kyber_slug(chain).is_some())
}

fn net_name(id: i64) -> String {
    match id {
        56 => "BNB Chain".into(),
        4326 => "MegaETH".into(),
        999 => "HyperEVM".into(),
        _ => {
            let n = crate::tokens::chain_name(id);
            n[..1].to_uppercase() + &n[1..]
        }
    }
}

/// The wallet's tokens by chain, the richest chain first.
fn rows(o: &Value) -> String {
    let mut toks: Vec<&Value> = o["holdings"]["walletTokens"].as_array().into_iter().flatten().filter(|t| sellable(t)).collect();
    if toks.is_empty() {
        return r#"<div class="pad muted">No tokens to sell in this wallet.</div>"#.into();
    }
    toks.sort_by(|a, b| num(&b["usd"]).total_cmp(&num(&a["usd"])));
    let mut chains: Vec<(i64, f64)> = Vec::new();
    for t in &toks {
        let id = t["chainId"].as_i64().unwrap_or(0);
        match chains.iter_mut().find(|c| c.0 == id) {
            Some(c) => c.1 += num(&t["usd"]),
            None => chains.push((id, num(&t["usd"]))),
        }
    }
    chains.sort_by(|a, b| b.1.total_cmp(&a.1));
    let first = chains[0].0;
    let nets: String = chains.iter().map(|c| format!(r#"<button type="button" data-net="{}" data-coin="{}" aria-pressed="{}"{}>{}</button>"#, c.0, esc(crate::swap::native_symbol(c.0)), c.0 == first, if c.0 == first { r#" class="on""# } else { "" }, esc(&net_name(c.0)))).collect();
    let list: String = toks
        .iter()
        .map(|t| {
            let id = t["chainId"].as_i64().unwrap_or(0);
            let sym = s(t, "symbol");
            format!(
                r#"<label class="slr" data-c="{id}" data-a="{}"{}><input type="checkbox" aria-label="Sell {}">{}<span class="nm"><b>{}</b><i>{}</i></span><span class="vl"><b>{}</b><i></i></span></label>"#,
                esc(&s(t, "address").to_lowercase()),
                if id == first { "" } else { " hidden" },
                esc(sym),
                token_ico(id, s(t, "chain"), s(t, "address"), sym, true),
                esc(sym),
                esc(&super::portfolio_page::sig(t["amount"].as_f64().or_else(|| s(t, "amount").parse().ok()).unwrap_or(0.0))),
                live(&live_key("t", &id.to_string(), s(t, "address")), &dollars(num(&t["usd"]))),
            )
        })
        .collect();
    format!(r#"<div class="slnets"{}>{nets}</div><div class="slh"><button type="button" id="sl-all">Select all</button><div class="seg2" role="group" aria-label="Receive"><button type="button" data-out="ETH"></button><button type="button" data-out="USDC">USDC</button></div></div><div class="sll">{list}</div>"#, if chains.len() < 2 { " hidden" } else { "" })
}

fn wallet(h: &HeaderMap) -> Option<String> {
    cookie_wallet(h).filter(|w| is_evm(w))
}

pub async fn page() -> Response {
    let mut pg = Page::new("Sell several tokens", "portfolio", None);
    pg.noindex = true;
    pg.tools.push("build_sell_many");
    pg.tools.push("sell_many_status");
    pg.extra_js = Some(JS);
    let body = format!(
        r#"{}{STYLE}<a class="muted noembed" href="/portfolio">&larr; Portfolio</a><h1 class="slt">Sell several</h1><div id="sl"><div class="skel" style="height:44px;margin:12px 0"></div><div class="skel" style="height:220px;margin:12px 0"></div></div><div class="slf"><div id="sl-sum"></div><button type="button" class="btn go" id="sl-go" disabled>Select tokens</button><div id="sl-msg" class="swmsg" role="status"></div></div>"#,
        super::portfolio_page::STYLE
    );
    ok(pg.render(&body), "no-store")
}

/// `/sell/list`: the wallet's tokens. 202 while the wallet is still being read. With `live=1` only what each is worth now,
/// for a page that has the list.
pub async fn list(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let Some(w) = wallet(&h) else {
        return super::swap_page::fragment(format!(r#"<div class="pad" data-err>{}</div>"#, super::swap_page::connect_button("Connect wallet")));
    };
    if !q(&qm, "live").is_empty() {
        return match crate::walletcache::peek(&app, "wallet_overview", &args(&[("wallet", json!(w))])) {
            crate::walletcache::Peek::Ready(o) => reply(StatusCode::OK, live_parts(&rows(&o))),
            _ => reply(StatusCode::OK, json!({})),
        };
    }
    crate::walletcache::look_first(&app, &w).await;
    match crate::walletcache::peek(&app, "wallet_overview", &args(&[("wallet", json!(w))])) {
        // A read still going may miss a network: the page asks again for a few seconds before it settles for this one.
        crate::walletcache::Peek::Ready(_) if crate::walletcache::updating(&w) && q(&qm, "n").parse::<u32>().unwrap_or(0) < 12 => (StatusCode::ACCEPTED, "").into_response(),
        crate::walletcache::Peek::Ready(o) => super::swap_page::fragment(rows(&o)),
        _ => (StatusCode::ACCEPTED, "").into_response(),
    }
}

async fn ask(app: &App, w: &str, qm: &HashMap<String, String>, place: bool) -> Result<Value, String> {
    let n = q(qm, "tokens").split(',').filter(|t| !t.is_empty()).count();
    if n == 0 || n > MAX || !q(qm, "tokens").split(',').all(is_evm) {
        return Err(format!("Pick 1 to {MAX} tokens."));
    }
    let out = if q(qm, "out") == "USDC" { "USDC" } else { "ETH" };
    api_uncounted(app, "build_sell_many", args(&[("chain", json!(q(qm, "chain"))), ("wallet", json!(w)), ("tokens", json!(q(qm, "tokens"))), ("tokenOut", json!(out)), ("place", json!(place))])).await
}

/// `/sell/plan`: what each picked token gets now. Nothing is handed over.
pub async fn plan(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let Some(w) = wallet(&h) else { return reply(StatusCode::BAD_REQUEST, json!({ "error": "Connect your wallet first." })) };
    match ask(&app, &w, &qm, false).await {
        Ok(r) => reply(StatusCode::OK, json!({ "sells": r["sells"], "leftOut": r["leftOut"], "total": r["total"], "coin": r["tokenOut"]["symbol"], "method": r["method"], "isSafe": r["isSafe"], "warnings": r["warnings"] })),
        Err(e) => reply(StatusCode::BAD_REQUEST, json!({ "error": e })),
    }
}

/// `/sell/build`: hands the orders over and returns the wallet's steps. The order ids come in `x-orders`.
pub async fn build(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let Some(w) = wallet(&h) else { return reply(StatusCode::BAD_REQUEST, json!({ "error": "Connect your wallet first." })) };
    // Only this site's own page may start it: a link elsewhere must not hand over orders.
    if h.get("sec-fetch-site").and_then(|v| v.to_str().ok()).is_some_and(|v| v != "same-origin") {
        return reply(StatusCode::FORBIDDEN, json!({ "error": "Open this from the Sell page." }));
    }
    let r = match ask(&app, &w, &qm, true).await {
        Ok(r) => r,
        Err(e) => return reply(StatusCode::BAD_REQUEST, json!({ "error": e })),
    };
    let sells = r["sells"].as_array().cloned().unwrap_or_default();
    // What the person agreed to must still be what they sign: every token they picked, or a new look.
    if sells.len() != q(&qm, "tokens").split(',').count() {
        let gone = r["leftOut"][0].clone();
        return reply(StatusCode::CONFLICT, json!({ "error": format!("{} cannot be sold now: {}", s(&gone, "symbol"), s(&gone, "reason")) }));
    }
    let ids: Vec<&str> = sells.iter().filter_map(|x| x["orderId"].as_str()).collect();
    let mut resp = super::swap_page::plan_response(&app, &w, &r).await;
    if let Ok(v) = axum::http::HeaderValue::from_str(&ids.join(",")) {
        resp.headers_mut().insert("x-orders", v);
    }
    resp
}

pub async fn status(State(app): State<App>, Query(qm): Q) -> Response {
    match api_uncounted(&app, "sell_many_status", args(&[("chain", json!(q(&qm, "chain"))), ("orders", json!(q(&qm, "orders")))])).await {
        Ok(r) => reply(StatusCode::OK, r),
        Err(e) => reply(StatusCode::BAD_REQUEST, json!({ "error": e })),
    }
}

const STYLE: &str = r#"<style>.slt{font-size:var(--t-title3);font-weight:600;margin:4px 0 12px}.slnets{display:flex;gap:6px;overflow-x:auto;padding-bottom:10px;scrollbar-width:none}.slnets[hidden]{display:none}.slnets button,#sl-all{height:36px;padding:0 14px;border:0;border-radius:999px;background:var(--card2);color:var(--mute);font:inherit;font-size:var(--t-sub);white-space:nowrap;cursor:pointer}.slnets button.on{background:var(--blue);color:#fff;font-weight:600}#sl-all{background:none;color:var(--blue);padding:0}.slh{display:flex;justify-content:space-between;align-items:center;margin-bottom:8px}.seg2{display:inline-flex;gap:2px;padding:3px;border-radius:999px;background:var(--card2)}.seg2 button{height:34px;min-width:64px;padding:0 14px;border:0;border-radius:999px;background:none;color:var(--mute);font:inherit;font-size:var(--t-sub);cursor:pointer}.seg2 button.on{background:var(--card);color:var(--text);font-weight:600}.slr{display:flex;align-items:center;gap:10px;min-height:56px;padding:6px 2px;border-bottom:1px solid var(--line);cursor:pointer}.slr[hidden]{display:none}.slr input{width:20px;height:20px;flex:none;accent-color:var(--blue)}.slr b{font-weight:600}.slr i{display:block;font-style:normal;font-size:var(--t-foot);color:var(--mute)}.slr .nm{flex:1;min-width:0}.slr .vl{text-align:right;max-width:55%}.slr .vl i.no{color:var(--amber)}.slr .vl i.ok{color:var(--green)}.slf{position:sticky;bottom:0;background:var(--bg);padding:12px 0;margin-top:8px}.slf .btn{width:100%;min-height:50px;justify-content:center}#sl-sum{font-size:var(--t-foot);color:var(--mute);min-height:20px;margin-bottom:8px}</style>"#;

const JS: &str = r##"(function(){var r=document.getElementById('sl');if(!r||r.dataset.init)return;r.dataset.init='1';
var $=function(i){return document.getElementById(i)},go=$('sl-go'),net='',coin='ETH',out='ETH',busy=false,plan=null,seq=0,tm=0,MAX=20;
try{out=localStorage.getItem('btb-sell-out')==='USDC'?'USDC':'ETH'}catch(e){}
function all(q){return Array.prototype.slice.call(r.querySelectorAll(q))}
function say(t,c){var m=$('sl-msg');m.textContent=t||'';m.className='swmsg'+(c?' '+c:'')}
function usd(x){return '$'+Number(x||0).toLocaleString('en-US',{minimumFractionDigits:2,maximumFractionDigits:2})}
function rows(){return all('.slr').filter(function(x){return x.dataset.c===net})}
function picked(){return rows().filter(function(x){return x.querySelector('input').checked})}
function under(x,t,c){var i=x.querySelector('.vl i');i.textContent=t||'';i.className=c||''}
function qs(l){return 'chain='+net+'&out='+out+'&tokens='+l.map(function(x){return x.dataset.a}).join(',')}
function paint(){all('[data-net]').forEach(function(b){var o=b.dataset.net===net;b.classList.toggle('on',o);b.setAttribute('aria-pressed',o);if(o)coin=b.dataset.coin});
 all('.slr').forEach(function(x){x.hidden=x.dataset.c!==net});all('[data-out]').forEach(function(b){if(b.dataset.out==='ETH')b.textContent=coin;var o=b.dataset.out===out;b.classList.toggle('on',o);b.setAttribute('aria-pressed',o)});
 var l=rows();$('sl-all').textContent=picked().length&&picked().length>=Math.min(MAX,l.length)?'Clear':'Select all'}
function price(now){clearTimeout(tm);plan=null;var my=++seq,l=picked();rows().forEach(function(x){under(x,'')});$('sl-sum').textContent='';say('');paint();
 if(!l.length){go.disabled=true;go.textContent='Select tokens';return}
 if(l.length>MAX){go.disabled=true;go.textContent='Pick up to '+MAX;return}
 go.disabled=true;go.textContent='Getting prices...';
 tm=setTimeout(function(){fetch('/sell/plan?'+qs(l),{credentials:'same-origin',cache:'no-store'}).then(function(x){return x.json().then(function(j){if(!x.ok)throw new Error(j.error);return j})}).then(function(j){if(my!==seq)return;show(l,j)}).catch(function(e){if(my!==seq)return;go.textContent='Try again';go.disabled=false;say(e.message||'Could not get prices','err')})},now?0:350)}
function show(l,j){var by={};(j.sells||[]).forEach(function(s){by[s.token.toLowerCase()]=s});var no={};(j.leftOut||[]).forEach(function(s){no[s.token.toLowerCase()]=s.reason});
 var ok=[];l.forEach(function(x){var s=by[x.dataset.a];if(s){ok.push(x);under(x,'Get '+(s.getUsd!=null?usd(s.getUsd):Number(s.get).toPrecision(4)+' '+j.coin),'ok')}else under(x,no[x.dataset.a]||'Cannot be sold now','no')});
 if(!ok.length){go.textContent='Nothing to sell';return}
 plan={l:ok,at:Date.now()};var t=j.total||{};
 $('sl-sum').textContent=(ok.length<l.length?(l.length-ok.length)+' left out. ':'')+'You get about '+Number(t.get).toPrecision(6).replace(/\.?0+$/,'')+' '+j.coin+', at least '+Number(t.getAtLeast).toPrecision(6).replace(/\.?0+$/,'')+(j.method==='orders'?'. Each token sells on its own.':'.');
 go.textContent='Sell '+ok.length+(ok.length>1?' tokens':' token')+(t.getUsd!=null?' for '+usd(t.getUsd):'');go.disabled=false;if(j.warnings&&j.warnings.length)say(j.warnings.join(' '))}
r.addEventListener('click',function(e){if(busy)return;var b=e.target.closest('button');if(!b)return;
 if(b.dataset.net){net=b.dataset.net;price(true)}
 else if(b.dataset.out){if(out===b.dataset.out)return;out=b.dataset.out;try{localStorage.setItem('btb-sell-out',out)}catch(_){}price(true)}
 else if(b.id==='sl-all'){var l=rows(),on=!(picked().length&&picked().length>=Math.min(MAX,l.length));l.forEach(function(x,i){x.querySelector('input').checked=on&&i<MAX});price(true)}});
r.addEventListener('change',function(e){if(e.target.type==='checkbox')price()});
function lock(d){all('input,button').forEach(function(x){x.disabled=d})}
function watch(ids,n){var stop=Date.now()+600000;(function look(){fetch('/sell/status?chain='+net+'&orders='+ids,{cache:'no-store'}).then(function(x){return x.json()}).then(function(j){var o=j.orders||[],sold=0,open=0;
  o.forEach(function(x){if(x.state==='sold')sold++;else if(x.state==='selling'||x.state==='waiting for the wallet'||x.state==='unknown')open++;var row=x.token&&rows().filter(function(y){return y.dataset.a===x.token.toLowerCase()})[0];if(row)under(row,x.state==='sold'?'Sold':x.state==='selling'?'Selling...':x.state,x.state==='sold'?'ok':'')});
  $('sl-sum').textContent=sold+' of '+n+' sold';if(!open||Date.now()>stop){say(sold===n?'All sold.':open?'Still selling. The rest sells or ends by itself; unsold tokens stay in your wallet.':'Done. Unsold tokens are still in your wallet.',sold===n?'ok':'');fetch('/swap/done',{credentials:'same-origin'});return}setTimeout(look,5000)}).catch(function(){if(Date.now()<stop)setTimeout(look,8000)})})()}
go.addEventListener('click',async function(){if(busy)return;if(!plan){price(true);return}if(Date.now()-plan.at>60000){say('Prices were old, so they are being checked again.');price(true);return}
 var l=plan.l,label=go.textContent;busy=true;lock(true);go.disabled=true;say('');
 try{go.textContent='Preparing...';var x=await fetch('/sell/build?'+qs(l),{credentials:'same-origin',cache:'no-store'}),P=await x.json();if(!x.ok)throw new Error(P.error||'Could not build it');
  var ids=x.headers.get('x-orders')||'';if(P.fallback){window.parent.location.href=P.fallback;return}
  if(P.warnings&&P.warnings.length)say(P.warnings.join(' '));
  await window.btbRun(P,{go:function(t){go.textContent=t},say:say});try{window.parent.__drDirty=1}catch(_){}fetch('/swap/done',{credentials:'same-origin'});
  go.textContent='Signed';if(ids){say('Your orders are on. Each token sells on its own now.','ok');watch(ids,l.length)}else say('Done.','ok')}
 catch(e){say(e&&e.code===4001?'Cancelled in your wallet. Anything you already confirmed still counts.':((e&&(e.shortMessage||e.message))||'Stopped'),'err');busy=false;lock(false);go.textContent=label;go.disabled=false}});
(function load(n){fetch('/sell/list?n='+n,{credentials:'same-origin',cache:'no-store'}).then(function(x){if(x.status===202){if(n<60)setTimeout(function(){load(n+1)},1000);else throw 0;return null}if(!x.ok)throw 0;return x.text()}).then(function(h){if(h==null)return;r.innerHTML=h;var b=r.querySelector('[data-net].on');if(!b){go.hidden=true;return}net=b.dataset.net;paint();window.btbLive(r,function(){return busy?'':'/sell/list?live=1'},function(d){window.btbPut(r,d)})}).catch(function(){r.innerHTML='<div class="pad muted">Could not read this wallet. Reload to try again.</div>'})})(0)})();
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn richest_chain_first_and_no_gas_coin() {
        let t = |c: i64, ch: &str, a: &str, sym: &str, usd: f64| json!({ "chainId": c, "chain": ch, "address": a, "symbol": sym, "amount": "2", "usd": usd });
        let (x, y) = ("0x1111111111111111111111111111111111111111", "0x2222222222222222222222222222222222222222");
        let h = rows(&json!({ "holdings": { "walletTokens": [t(1, "Ethereum", x, "AAA", 5.0), t(8453, "Base", y, "<b>", 9.0), t(8453, "Base", "native", "ETH", 99.0), t(8453, "Base", "0x0000000000000000000000000000000000000000", "ETH", 99.0)] } }));
        assert!(h.find(r#"data-net="8453""#).unwrap() < h.find(r#"data-net="1""#).unwrap());
        assert_eq!(h.matches("class=\"slr\"").count(), 2);
        assert!(h.contains("&lt;b&gt;") && !h.contains("<b><b>"));
        assert!(rows(&json!({})).contains("No tokens to sell"));
    }
}
