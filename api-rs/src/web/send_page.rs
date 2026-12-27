//! `/send?chain=&token=`: a token to another address, opened in the side panel from Portfolio. Every check and warning comes
//! from `build_send`; the page only shows them, with the whole address, because a transfer cannot be undone.

use super::*;

const STYLE: &str = r#"<style>.fx .in input#sd-to{font-size:var(--t-body);font-weight:400;min-height:44px;text-overflow:ellipsis}.fx .who{padding:12px 16px;border-radius:var(--r);background:var(--card2);overflow-wrap:anywhere}.fx .who b{display:block;font-weight:600;font-size:var(--t-body);line-height:1.4}.fx .who span{color:var(--mute);font-size:var(--t-foot)}</style>"#;

/// The chain and the token a link names: a known chain, and a token address or the chain's own coin.
fn asked(qm: &HashMap<String, String>) -> Option<(i64, String)> {
    let chain = q(qm, "chain").parse::<i64>().ok().filter(|c| crate::lite::rpc_chain_id(&c.to_string()).is_some())?;
    let t = q(qm, "token").to_lowercase();
    Some((chain, if is_evm(&t) && !t.starts_with("0xeeeeeeeeeeeeeeeeeeee") && t.trim_start_matches(['0', 'x']) != "" { t } else { "native".into() }))
}

fn form(chain: i64, net: &str, token: &str, sym: &str, held: &str, max: &str, wallet: bool) -> String {
    let parts = if wallet { r#"<div class="part"><button type="button" data-pct="25">25%</button><button type="button" data-pct="50">50%</button><button type="button" data-pct="100">Max</button></div>"# } else { "" };
    format!(
        r#"<div class="fx" id="sd" data-chain="{chain}" data-token="{}" data-sym="{}" data-held="{}" data-max="{}"><div class="in"><div class="l"><label for="sd-amt">You send on {}</label><span id="sd-bal"></span></div><div class="w"><input id="sd-amt" inputmode="decimal" autocomplete="off" placeholder="0"><b>{}</b></div>{parts}</div>
<div class="in"><div class="l"><label for="sd-to">To</label></div><div class="w"><input id="sd-to" autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false" placeholder="0x address or name.eth"></div></div>
<div id="sd-out" aria-live="polite"></div><button type="button" id="sd-go" class="btn go"{}>{}</button><div id="sd-msg" class="swmsg" role="status" aria-live="polite"></div></div>"#,
        esc(token), esc(sym), esc(held), esc(max), esc(net), esc(sym), if wallet { " disabled" } else { "" }, if wallet { "Enter an amount" } else { "Connect wallet" }
    )
}

/// Who gets it, whole, and what the tool warns about.
fn answer(r: &Value) -> String {
    let to = s(r, "recipient");
    let name = r["recipientName"].as_str().map(|n| format!("{}: the", esc(n))).unwrap_or_else(|| "The".into());
    let known = match r["sentBefore"].as_u64() { Some(0) => "You have never sent to this address.", Some(_) => "You have sent to this address before.", None => "Check every character." };
    let warn: String = r["warnings"].as_array().into_iter().flatten().filter_map(|w| w.as_str()).filter(|w| !w.starts_with("The money goes to")).map(|w| format!(r#"<p class="w1">{}</p>"#, esc(w))).collect();
    format!(r#"<div class="who"><span>{name} money goes to</span><b class="mono">{}</b><span>{known} A transfer cannot be undone.</span></div>{warn}"#, esc(to))
}

pub async fn page(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let mut pg = Page::new("Send", "portfolio", None);
    pg.noindex = true;
    pg.tools.push("build_send");
    let Some((chain, token)) = asked(&qm) else { return ok(pg.render(&note("Pick a token on the Portfolio page to send it.", true)), "no-store") };
    let wallet = cookie_wallet(&h).filter(|w| is_evm(w));
    let (sym, held, max) = match crate::send::balance(&app.http, chain, &token, wallet.as_deref()).await {
        Ok(b) => b,
        Err(e) => return ok(pg.render(&note(&e.0, true)), "no-store"),
    };
    let net = crate::portfolio::chain_label(chain);
    let body = format!(r#"{}{}{STYLE}<div class="fxw"><div class="fxh">Send {}</div>{}</div>"#, super::swap_page::STYLE, super::fixed_page::STYLE, esc(&sym), form(chain, &net, &token, &sym, &held, &max, wallet.is_some()));
    pg.extra_js = Some(JS);
    ok(pg.render(&format!(r#"<h1 class="sr">Send {}</h1>{body}"#, esc(&sym))), "no-store")
}

fn reply(status: StatusCode, v: Value) -> Response {
    (status, [("content-type", "application/json"), ("cache-control", "no-store")], v.to_string()).into_response()
}

/// `/send/build`: the steps for the connected wallet. With `look=1` only who gets it and the warnings, to read before the press.
pub async fn build(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let no = |m: &str| reply(StatusCode::BAD_REQUEST, json!({ "error": m }));
    let Some(wallet) = cookie_wallet(&h).filter(|w| is_evm(w)) else { return no("Connect a wallet first.") };
    let Some((chain, token)) = asked(&qm) else { return no("This token cannot be sent from here.") };
    let (amount, to) = (q(&qm, "amount"), q(&qm, "to").trim());
    if !super::swap_page::valid_amount(amount) && amount != "max" { return no("Enter an amount.") }
    if to.is_empty() { return no("Enter the address that gets it.") }
    let token = if token == "native" { crate::swap::native_symbol(chain).to_string() } else { token };
    let a = args(&[("chain", json!(chain.to_string())), ("token", json!(token)), ("amount", json!(amount)), ("to", json!(to)), ("wallet", json!(wallet))]);
    match api_uncounted(&app, "build_send", a).await {
        Ok(r) if !q(&qm, "look").is_empty() => match r["signLinkWithheld"].as_str() {
            Some(why) => reply(StatusCode::OK, json!({ "html": answer(&r), "stop": why })),
            None => reply(StatusCode::OK, json!({ "html": answer(&r) })),
        },
        Ok(r) => super::swap_page::plan_response(&app, &wallet, &r).await,
        Err(e) => no(&e),
    }
}

const JS: &str = r##"(function(){var r=document.getElementById('sd');if(!r||r.dataset.init)return;r.dataset.init='1';
var $=function(i){return document.getElementById(i)},inp=$('sd-amt'),to=$('sd-to'),btn=$('sd-go'),out=$('sd-out'),D=r.dataset,on=!!r.querySelector('.part'),busy=false,all=false,good=false,t=0,n=0;
function say(x,c){var m=$('sd-msg');m.textContent=x||'';m.className='swmsg'+(c?' '+c:'')}
function go(x,d){btn.textContent=x;btn.disabled=!!d}
function whole(){var v=to.value.trim();return /^0x[0-9a-fA-F]{40}$/.test(v)||/^[^\s]+\.eth$/i.test(v)}
function ready(){if(!on){go('Connect wallet',false);return}$('sd-bal').textContent='Balance '+Number(D.held||0).toLocaleString('en-US',{maximumSignificantDigits:6});var v=parseFloat(inp.value);
 if(!(v>0))go('Enter an amount',true);else if(v>parseFloat(D.max||'0'))go('Not enough '+D.sym,true);else if(!to.value.trim())go('Enter an address',true);else if(!whole())go('The address is not complete',true);else go('Send '+D.sym,!good)}
function url(){return'/send/build?chain='+D.chain+'&token='+D.token+'&amount='+(all?'max':encodeURIComponent(inp.value))+'&to='+encodeURIComponent(to.value.trim())}
function look(){clearTimeout(t);good=false;var k=++n;say('');out.innerHTML='';ready();var v=parseFloat(inp.value);if(!on||!(v>0)||v>parseFloat(D.max||'0')||!whole())return;go('Checking the address...',true);
 t=setTimeout(async function(){try{var x=await fetch(url()+'&look=1',{credentials:'same-origin',cache:'no-store'}),j=await x.json();if(k!==n)return;if(!x.ok)say(j.error||'Could not check it. Try again.','err');else{out.innerHTML=j.html;if(j.stop)say(j.stop,'err');else{good=true;if(window.__eth())window.btbReady(url())}}}catch(e){if(k===n)say('Could not check it. Try again.','err')}
  if(k!==n)return;if(good)ready();else go('Cannot send',true)},400)}
inp.addEventListener('input',function(){var v=inp.value.replace(/,/g,'.').replace(/[^0-9.]/g,'');if(v!==inp.value)inp.value=v;all=false;look()});to.addEventListener('input',look);
r.addEventListener('click',function(e){var p=e.target.closest('[data-pct]');if(!p||busy)return;var m=D.max||'0',k=+p.dataset.pct;all=k===100;inp.value=all?m:String(+(parseFloat(m)*k/100).toFixed(8));look()});
btn.addEventListener('click',async function(){if(busy)return;if(!on){var w=$('walletbtn');if(w)w.click();return}if(!good)return;busy=true;var done=false;inp.disabled=to.disabled=true;say('');
 try{if(!window.__eth())throw new Error('No wallet found in this browser. Open this page in your wallet app.');go('Preparing...',true);var P=await window.btbPlan(url());
  if(P.fallback){window.__leave(P.fallback);return}
  await window.btbRun(P,{go:go,say:say});done=true;try{window.parent.__drDirty=1}catch(_){}go('Sent',true);say('Sent. It is in the other wallet now.','ok');fetch('/swap/done',{credentials:'same-origin'})
 }catch(err){say(err&&err.code===4001?'Cancelled in your wallet. Nothing was sent.':((err&&(err.shortMessage||err.message))||'Stopped'),'err')}
 finally{busy=false;if(!done){inp.disabled=to.disabled=false;ready()}}});ready()})();
"##;

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(c: &str, t: &str) -> Option<(i64, String)> {
        asked(&HashMap::from([("chain".to_string(), c.to_string()), ("token".to_string(), t.to_string())]))
    }

    #[test]
    fn only_a_known_chain_and_a_real_token() {
        let usdc = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913";
        assert_eq!(ask("8453", usdc), Some((8453, usdc.to_lowercase())));
        for own in ["native", "0x0000000000000000000000000000000000000000", "0xEeeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE"] {
            assert_eq!(ask("1", own), Some((1, "native".into())), "{own}");
        }
        assert!(ask("999999999", usdc).is_none() && ask("", usdc).is_none());
    }

    #[test]
    fn the_whole_address_is_shown() {
        let to = "0x00000000000000000000000000000000000012Ab";
        let h = answer(&json!({ "recipient": to, "sentBefore": 0, "warnings": [format!("The money goes to {to}. x"), "The recipient is a <contract>."] }));
        assert!(h.contains(to) && h.contains("never sent") && h.contains("cannot be undone") && h.contains("&lt;contract&gt;"), "{h}");
        assert_eq!(h.matches(to).count(), 1);
        let f = form(8453, "Base", "native", "ETH", "1.5", "1.4", true);
        assert!(f.contains(">Max<") && f.contains(r#"data-max="1.4""#) && f.matches("btn go").count() == 1);
        assert!(!form(8453, "Base", "native", "ETH", "0", "0", false).contains("Max"));
    }
}
