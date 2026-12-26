//! `/earn/fixed?chain=&market=`: lock a fixed rate on Pendle, sell it early or redeem it. Opened in the side panel from the Earn
//! page. Every number comes from `build_pendle`; the page only shows them.

use super::*;

const STYLE: &str = r#"<style>.fxw{max-width:560px;margin:0 auto}.fx{display:grid;grid-template-columns:minmax(0,1fr);gap:16px}.fx .in{display:grid;grid-template-columns:minmax(0,1fr);gap:8px;padding:12px 16px;border-radius:var(--r);background:var(--card2)}.fx .in .l{display:flex;justify-content:space-between;gap:8px;font-size:var(--t-foot);color:var(--mute)}.fx .in .w{display:flex;align-items:center;gap:12px}.fx .in input{flex:1;min-width:0;background:transparent!important;border:0!important;box-shadow:none!important;padding:0!important;font-size:var(--t-title2);font-weight:600;color:var(--text)}.fx .in .w>:not(input){flex:0 1 auto;min-width:0;overflow-wrap:anywhere}.fx .in select{max-width:45%;min-height:44px;font-size:var(--t-body);font-weight:600}
.fx .part{display:flex;gap:8px}.fx .part button{background:none;border:0;padding:0 4px;min-height:44px;color:var(--blue);font:inherit;font-size:var(--t-foot);font-weight:600;cursor:pointer}
.fx [hidden]{display:none!important}.fx .swmsg:empty{display:none}.fxh{font-size:var(--t-head);font-weight:600;padding:16px 0 12px}.embed .fxh{padding:8px 56px 12px 0}.fx .lead b{display:block;font-size:var(--t-title);font-weight:600;font-variant-numeric:tabular-nums;overflow-wrap:anywhere}.fx .lead span{color:var(--mute);font-size:var(--t-foot)}.fx dl{display:grid;gap:8px;margin:12px 0 0;font-size:var(--t-foot)}.fx dl div{display:flex;justify-content:space-between;gap:16px}.fx dt{color:var(--mute)}.fx dd{margin:0;text-align:right}.fx .w1{color:var(--amber);font-size:var(--t-foot);margin:8px 0 0}
.fx .go{height:52px;width:100%}.fx .more{display:flex;gap:16px;justify-content:center;flex-wrap:wrap;font-size:var(--t-foot)}.fx .more>*{min-height:44px;display:inline-flex;align-items:center;background:none;border:0;color:var(--blue);font:inherit;cursor:pointer}</style>"#;

fn chain_id(qm: &HashMap<String, String>) -> Option<i64> {
    q(qm, "chain").parse().ok()
}
fn action(qm: &HashMap<String, String>) -> &'static str {
    match q(qm, "do") { "sell" => "sell", "redeem" => "redeem", _ => "buy" }
}
fn market(qm: &HashMap<String, String>) -> Option<&str> {
    Some(q(qm, "market")).filter(|m| is_evm(m))
}

/// The address of the form for a row of `compare_yield` or `pendle_markets`; None when it cannot be built here.
pub fn href(m: &Value) -> Option<String> {
    let at = m["market"].as_str().filter(|a| is_evm(a))?;
    Some(format!("/earn/fixed?chain={}&market={at}", m["chainId"].as_i64()?))
}

/// The form on its own, without the page around it.
pub fn form(chain: i64, at: &str, act: &str, f: &crate::pendle_build::Form, wallet: bool) -> String {
    let buy = act == "buy";
    let held = f.held.clone().unwrap_or_default();
    let has = held.parse::<f64>().unwrap_or(0.0) > 0.0;
    let picks: String = f.pay.iter().map(|(sym, t, bal, max)| format!(r#"<option value="{}" data-bal="{}" data-max="{}">{}</option>"#, esc(t), esc(bal), esc(max), esc(sym))).collect();
    let token = if buy { format!(r#"<select id="fx-tok" aria-label="Pay with">{picks}</select>"#) } else { format!("<b>{}</b>", esc(&f.pt)) };
    let parts = if wallet { r#"<div class="part"><button type="button" data-pct="25">25%</button><button type="button" data-pct="50">50%</button><button type="button" data-pct="100">Max</button></div>"# } else { "" };
    let other = if buy && has { let go = if f.matured { "redeem" } else { "sell" }; format!(r#"<a href="/earn/fixed?chain={chain}&amp;market={at}&amp;do={go}">{} what you hold</a>"#, if f.matured { "Redeem" } else { "Sell" }) } else { String::new() };
    let (label, word) = match act { "sell" => ("You sell", "Sell"), "redeem" => ("You redeem", "Redeem"), _ => ("You pay", "Lock the rate") };
    format!(
        r#"<div class="fx" id="fx" data-chain="{chain}" data-market="{}" data-do="{act}" data-word="{word}" data-pt="{}" data-day="{}" data-held="{}"><div class="in"><div class="l"><label for="fx-amt">{label}</label><span id="fx-bal"></span></div><div class="w"><input id="fx-amt" inputmode="decimal" autocomplete="off" placeholder="0">{token}</div>{parts}</div>
<div id="fx-out" aria-live="polite"></div><button type="button" id="fx-go" class="btn go"{}>{}</button><div id="fx-msg" class="swmsg" role="status" aria-live="polite"></div><div class="more">{other}</div></div>"#,
        esc(at), esc(&f.pt), esc(&f.day), esc(&held), if wallet { " disabled" } else { "" }, if wallet { "Enter an amount" } else { "Connect wallet" }
    )
}

/// What the amount comes to: one figure leads, the rest are the tool's own rows.
fn answer(r: &Value) -> String {
    let f = &r["fixed"];
    let num = |v: &Value| v.as_f64().or_else(|| v.as_str().and_then(|x| x.parse().ok())).map(crate::pendle_build::exact).unwrap_or_else(|| "not known".into());
    let lead = if f["action"] == "buy" {
        (format!("{} {}", num(&f["atMaturity"]["amount"]), s(&f["atMaturity"], "unit")), format!("on {}", s(f, "maturityText")))
    } else {
        (format!("{} {}", num(&f["get"]["amount"]), s(&f["get"], "symbol")), "now".into())
    };
    let rows: String = r["rows"].as_array().into_iter().flatten().filter(|x| !matches!(x["label"].as_str(), Some("You get at maturity" | "Date"))).map(|x| format!("<div><dt>{}</dt><dd>{}</dd></div>", esc(s(x, "label")), esc(s(x, "value")))).collect();
    let paid = if f["action"] == "buy" && !s(&f["atMaturity"], "paidOutAs").split(", ").any(|t| t == s(&f["atMaturity"], "unit")) { format!("<div><dt>Paid out in</dt><dd>{}</dd></div>", esc(&s(&f["atMaturity"], "paidOutAs").replace(", ", " or "))) } else { String::new() };
    let fee = if f["btbFeePct"].as_f64().unwrap_or(0.0) > 0.0 { format!("<div><dt>BTB swap fee</dt><dd>{}%{}</dd></div>", f["btbFeePct"], f["swap"]["btbFeeUsd"].as_f64().map(|u| format!(", {}", crate::preview::usd(u))).unwrap_or_default()) } else { String::new() };
    let warn: String = r["warnings"].as_array().into_iter().flatten().filter_map(|w| w.as_str()).map(|w| format!(r#"<p class="w1">{}</p>"#, esc(w))).collect();
    format!(r#"<div class="lead"><span>You get</span><b>{}</b><span>{}</span></div><dl>{paid}{rows}{fee}</dl>{warn}"#, esc(&lead.0), esc(&lead.1))
}

pub async fn page(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let mut pg = Page::new("Fixed rate", "earn", None);
    pg.noindex = true;
    pg.tools.extend(["pendle_markets", "build_pendle"]);
    let wallet = cookie_wallet(&h).filter(|w| is_evm(w));
    let (Some(chain), Some(at)) = (chain_id(&qm), market(&qm)) else { return ok(pg.render(&note("This market is not in the live list right now.", true)), "no-store") };
    let f = match crate::pendle_build::form(&app.http, &app.tokens, chain, at, wallet.as_deref()).await {
        Ok(f) => f,
        Err(e) => return ok(pg.render(&note(&e.0, true)), "no-store"),
    };
    let act = action(&qm);
    let head = match act { "sell" => format!("Sell {} early", f.unit), "redeem" => format!("Redeem {}", f.unit), _ => format!("Fixed rate on {} until {}", f.unit, f.day) };
    let body = format!(r#"{}{STYLE}<div class="fxw"><div class="fxh">{}</div>{}</div>"#, super::swap_page::STYLE, esc(&head), form(chain, at, act, &f, wallet.is_some()));
    pg.extra_js = Some(JS);
    ok(pg.render(&format!(r#"<h1 class="sr">{}</h1>{body}"#, esc(&head))), "no-store")
}

fn tool_args(qm: &HashMap<String, String>) -> Option<Map<String, Value>> {
    let amount = q(qm, "amount");
    if !super::swap_page::valid_amount(amount) && amount != "max" { return None; }
    let mut a = args(&[("chain", json!(chain_id(qm)?.to_string())), ("market", json!(market(qm)?)), ("action", json!(action(qm))), ("amount", json!(amount))]);
    if !q(qm, "token").is_empty() { a.insert("token".into(), json!(q(qm, "token"))); }
    Some(a)
}

fn reply(status: StatusCode, v: Value) -> Response {
    (status, [("content-type", "application/json"), ("cache-control", "no-store")], v.to_string()).into_response()
}

/// `/earn/fixed/quote`: the numbers for an amount, for no wallet in particular.
pub async fn quote(State(app): State<App>, Query(qm): Q) -> Response {
    let Some(a) = tool_args(&qm) else { return reply(StatusCode::BAD_REQUEST, json!({ "error": "Enter an amount." })) };
    match api_uncounted(&app, "build_pendle", a).await {
        Ok(r) => reply(StatusCode::OK, json!({ "html": answer(&r) })),
        Err(e) => reply(StatusCode::BAD_REQUEST, json!({ "error": e })),
    }
}

/// `/earn/fixed/build`: the steps for the connected wallet.
pub async fn build(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let Some(wallet) = cookie_wallet(&h).filter(|w| is_evm(w)) else { return reply(StatusCode::BAD_REQUEST, json!({ "error": "Connect a wallet first." })) };
    let Some(mut a) = tool_args(&qm) else { return reply(StatusCode::BAD_REQUEST, json!({ "error": "Enter an amount." })) };
    a.insert("wallet".into(), json!(wallet));
    match api_uncounted(&app, "build_pendle", a).await {
        Ok(r) => super::swap_page::plan_response(&app, &wallet, &r).await,
        Err(e) => reply(StatusCode::BAD_REQUEST, json!({ "error": e })),
    }
}

const JS: &str = r##"(function(){var r=document.getElementById('fx');if(!r||r.dataset.init)return;r.dataset.init='1';
var $=function(i){return document.getElementById(i)},inp=$('fx-amt'),sel=$('fx-tok'),btn=$('fx-go'),out=$('fx-out'),D=r.dataset,on=!!r.querySelector('.part'),busy=false,all=false,good=false,t=0,n=0;
function bal(){var o=sel&&sel.selectedOptions[0];return o?{b:o.dataset.bal,m:o.dataset.max,s:o.textContent}:{b:D.held,m:D.held,s:D.pt}}
function say(x,c){var m=$('fx-msg');m.textContent=x||'';m.className='swmsg'+(c?' '+c:'')}
function go(x,d){btn.textContent=x;btn.disabled=!!d}
function short(x){return Number(x||0).toLocaleString('en-US',{maximumSignificantDigits:6})}
function ready(){var b=bal();if(on)$('fx-bal').textContent='Balance '+short(b.b);if(!on){go('Connect wallet',false);return}var v=parseFloat(inp.value);if(!(v>0))go('Enter an amount',true);else if(v>parseFloat(b.m||'0'))go('Not enough '+b.s,true);else go(D.word,!good)}
function qs(){return'chain='+D.chain+'&market='+D.market+'&do='+D.do+(sel?'&token='+encodeURIComponent(sel.value):'')}
function ask(){clearTimeout(t);good=false;var k=++n;say('');if(!(parseFloat(inp.value)>0)){out.innerHTML='';ready();return}ready();t=setTimeout(async function(){try{var x=await fetch('/earn/fixed/quote?'+qs()+'&amount='+encodeURIComponent(inp.value),{credentials:'same-origin',cache:'no-store'}),j=await x.json();if(k!==n)return;if(!x.ok){out.innerHTML='';say(j.error||'No price right now','err')}else{out.innerHTML=j.html;good=true}}catch(e){if(k===n)say('No price right now','err')}if(k===n)ready()},450)}
inp.addEventListener('input',function(){var v=inp.value.replace(/[^0-9.]/g,'');if(v!==inp.value)inp.value=v;all=false;ask()});
if(sel)sel.addEventListener('change',function(){all=false;ask()});
r.addEventListener('click',function(e){var p=e.target.closest('[data-pct]');if(!p||busy)return;var m=bal().m||'0',k=+p.dataset.pct;all=k===100;inp.value=all?m:String(+(parseFloat(m)*k/100).toFixed(8));ask()});
btn.addEventListener('click',async function(){if(busy)return;if(!on){var w=$('walletbtn');if(w)w.click();return}busy=true;var done=false;say('');
 try{go('Preparing...',true);var x=await fetch('/earn/fixed/build?'+qs()+'&amount='+(all?'max':encodeURIComponent(inp.value)),{credentials:'same-origin',cache:'no-store'}),P=await x.json();if(!x.ok)throw new Error(P.error||'Could not build it');
  if(P.fallback){window.parent.location.href=P.fallback;return}
  await window.btbRun(P,{go:go,say:say});done=true;try{window.parent.__drDirty=1}catch(_){}go('Done',true);say('Done. It is in your wallet.','ok');fetch('/swap/done',{credentials:'same-origin'})
 }catch(err){say(err&&err.code===4001?'Cancelled in your wallet. Nothing more was sent.':((err&&(err.shortMessage||err.message))||'Stopped'),'err')}
 finally{busy=false;if(!done)ready()}});ready()})();
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_form_says_what_comes_when() {
        let f = crate::pendle_build::Form { pt: "PT-sUSDE-25FEB2027".into(), unit: "USDe".into(), day: "25 February 2027".into(), matured: false, pay: vec![("USDe".into(), "0x1".into(), "5".into(), "5".into())], held: Some("3".into()) };
        let h = form(1, "0x643c3a3ba7af0151ad7e1ab5873a32aa197fd0a2", "buy", &f, true);
        assert!(h.contains("You pay") && h.contains("do=sell") && h.contains(">Max<") && h.matches("btn go").count() == 1);
        assert!(!form(1, "0x0", "buy", &f, false).contains("Max"));
        let r = json!({ "fixed": { "action": "buy", "maturityText": "25 February 2027", "btbFeePct": 1, "atMaturity": { "amount": 1007.376, "unit": "USDe", "paidOutAs": "sUSDe" }, "swap": { "btbFeeUsd": null } }, "rows": [{ "label": "Date", "value": "x" }, { "label": "Fixed rate", "value": "not known" }], "warnings": ["<b>"] });
        let h = answer(&r);
        assert!(h.contains("1,007.38") && h.contains("on 25 February 2027") && h.contains("Paid out in") && h.contains("&lt;b&gt;") && !h.contains("<dt>Date"));
    }

    #[test]
    fn only_a_market_of_a_known_chain_gets_the_form() {
        assert_eq!(href(&json!({ "chainId": 1, "market": "0x643c3a3ba7af0151ad7e1ab5873a32aa197fd0a2" })).unwrap(), "/earn/fixed?chain=1&market=0x643c3a3ba7af0151ad7e1ab5873a32aa197fd0a2");
        assert!(href(&json!({ "chain": "Ethereum" })).is_none());
    }
}
