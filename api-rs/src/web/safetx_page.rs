//! `/safe/tx/{chain}/{hash}`: one transaction of a Safe, for the next owner. What it does, who signed, and one button: sign, or
//! sign and execute. The page asks the wallet of this browser who it is and shows the answer of `safequeue::one` for it. A
//! code to scan opens the same page in another owner's phone.

use super::*;

const STYLE: &str = r#"<style>.stx{max-width:560px;margin:clamp(4px,2vh,20px) auto 0;display:grid;grid-template-columns:minmax(0,1fr);gap:16px}.stx h1{margin:0;font-size:var(--t-title)}.stx .sub{margin:4px 0 0;color:var(--mute);font-size:var(--t-sub)}.stx #sx{display:grid;grid-template-columns:minmax(0,1fr);gap:16px;min-height:300px;align-content:start}.stx .btn{width:100%;height:52px}.stx .ok1{color:var(--green)}.stx .am{color:var(--amber);font-size:var(--t-foot);margin:0}.stx .dn{color:var(--red)}.stx .qrc{display:grid;gap:12px;justify-items:center;text-align:center;padding:16px;border-radius:var(--r);background:var(--card)}.stx .qrc img{width:200px;height:200px;border-radius:var(--r-in);background:var(--on)}.stx .qrc p{margin:0;color:var(--mute);font-size:var(--t-foot)}.stx .alt{display:flex;gap:16px;justify-content:center;flex-wrap:wrap}.stx .alt>*{min-height:44px;display:inline-flex;align-items:center;background:none;border:0;padding:0;color:var(--blue);font:inherit;font-size:var(--t-foot);cursor:pointer}.stx .skel{height:120px}@media(max-width:700px){.stx .qrc.own img,.stx .qrc.own p{display:none}.stx .qrc.own{padding:0;background:none}}</style>"#;

fn short(a: &str) -> String { if a.len() > 12 { format!("{}...{}", &a[..6], &a[a.len() - 4..]) } else { a.into() } }

/// What the page says and offers for this wallet. `me` is the wallet that would sign.
fn view(v: &Value, me: Option<&str>, qr: &str) -> String {
    let act = s(v, "action");
    let need = v["required"].as_u64().unwrap_or(0);
    let have = v["signedBy"].as_array().map(|x| x.len() as u64).unwrap_or(0);
    let left = need.saturating_sub(have);
    let mut h = String::new();
    let moves: String = v["moves"].as_array().into_iter().flatten().map(|m| {
        let out = m["way"] == "out";
        format!(r#"<div><span>{}</span><span class="r"><b>{} {}</b></span></div>"#, if out { "Goes out" } else { "Comes in" }, esc(m["amount"].as_str().map(|a| match a.parse::<f64>() { Ok(n) if n < 1e12 => super::portfolio_page::sig(n), _ => "Unread amount of".into() }).unwrap_or_else(|| "Unread amount of".into()).as_str()), esc(s(m, "symbol")))
    }).collect();
    if !moves.is_empty() { h.push_str(&format!(r#"<div class="ql">{moves}</div>"#)); }
    for w in v["warnings"].as_array().into_iter().flatten().filter_map(|w| w.as_str()) { h.push_str(&format!(r#"<p class="am">{}</p>"#, esc(w))); }
    let owners: String = v["owners"].as_array().into_iter().flatten().filter_map(|o| o.as_str()).map(|o| {
        let signed = v["signedBy"].as_array().is_some_and(|x| x.iter().any(|y| y.as_str().is_some_and(|y| y.eq_ignore_ascii_case(o))));
        let you = me.is_some_and(|m| m.eq_ignore_ascii_case(o));
        format!(r#"<div><span><b class="mono">{}</b>{}</span><span class="r{}">{}</span></div>"#, esc(&short(o)), if you { "<small>This wallet</small>" } else { "" }, if signed { " ok1" } else { "" }, if signed { "Signed" } else { "Not signed" })
    }).collect();
    let steps: String = v["steps"].as_array().into_iter().flatten().map(|x| format!(r#"<div><span><b>{}</b><small>{}</small></span></div>"#, esc(x["action"].as_str().unwrap_or("Contract call")), esc(&x["knownAs"].as_str().map(str::to_string).unwrap_or_else(|| short(s(x, "to")))))).collect();
    let (word, say) = match act {
        "sign" => ("Sign", if left > 1 { format!("A signature, no gas. After it {} more {} needed.", left - 1, if left == 2 { "is" } else { "are" }) } else { format!("A signature, no gas. Transaction {} of this Safe has to run before it.", v["nextNonce"]) }),
        "sign_and_execute" => ("Sign and execute", "Yours is the last signature: one transaction signs it and runs it. This wallet pays the gas.".into()),
        "execute" => ("Execute", "Enough owners signed. This wallet pays the gas.".into()),
        "connect" => ("Connect wallet", format!("{have} of {need} signed.")),
        "not_owner" => ("", format!("{} is not an owner of this Safe. Switch to an owner's account in your wallet, or scan the code with a phone that has one.", me.map(short).unwrap_or_default())),
        "wait_others" => ("", format!("You signed. {left} more {} needed.", if left == 1 { "is" } else { "are" })),
        "wait_turn" => ("", format!("Enough owners signed. Transaction {} of this Safe has to run first.", v["nextNonce"])),
        "done" => ("", "This transaction is done.".into()),
        "failed" => ("", "This transaction ran and failed. Nothing moved.".into()),
        "replaced" => ("", "Another transaction with the same number ran instead. This one can never run.".into()),
        "would_fail" => ("", format!("It would fail now, so it cannot be signed here: {}. The price may have moved. Make it again.", s(v, "dryRunReason").trim_end_matches('.'))),
        "unknown" => ("", "The safety test got no answer from the network. Try again in a moment.".into()),
        _ => ("", s(v, "why").to_string()),
    };
    let bad = matches!(act, "would_fail" | "failed" | "replaced");
    if !word.is_empty() { h.push_str(&format!(r#"<button type="button" class="btn go" id="sx-go">{word}</button>"#)); }
    h.push_str(&format!(r#"<div class="swmsg{}" id="sx-msg" role="status" aria-live="polite">{}</div>"#, if act == "done" { " ok" } else if bad { " err" } else { "" }, esc(&say)));
    if act == "sign_and_execute" { h.push_str(r#"<div class="alt"><button type="button" id="sx-only">Only sign, no gas</button></div>"#); }
    let mut alt = String::new();
    if let Some(t) = v["transactionHash"].as_str().and_then(|t| crate::txstatus::tx_link(v["chainId"].as_i64().unwrap_or(0), t)) { alt.push_str(&format!(r#"<a href="{}" target="_blank" rel="noopener">See it on the chain</a>"#, esc(&t))); }
    if !matches!(act, "done" | "failed" | "replaced") {
        // With something to press here the code is only for a computer; a phone keeps the link.
        h.push_str(&format!(r#"<div class="qrc{}"><img src="{}" width="200" height="200" alt="Code to scan"><p>Another owner on a phone? Scan it with the wallet app.</p><div class="alt"><button type="button" id="sx-copy">Copy link</button></div></div>"#, if matches!(act, "not_owner" | "connect") { "" } else { " own" }, esc(qr)));
    }
    h.push_str(&format!(r#"<div class="ql">{owners}</div>"#));
    if !steps.is_empty() { h.push_str(&format!(r#"<details class="folds"><summary><span>What it calls</span></summary><div class="ql">{steps}</div></details>"#)); }
    if let Some(l) = v["safeAppLink"].as_str() { alt.push_str(&format!(r#"<a href="{}" target="_blank" rel="noopener">See it in the Safe app</a>"#, esc(l))); }
    h.push_str(&format!(r#"<div class="alt">{alt}</div>"#));
    h
}

pub async fn page(Path((chain, hash)): Path<(i64, String)>) -> Response {
    let mut pg = Page::new("Safe transaction", "portfolio", None);
    pg.noindex = true;
    pg.tools.push("safe_queue");
    if crate::safe::network(chain).is_none() || hash.len() != 66 || !hash.starts_with("0x") || !hash[2..].chars().all(|c| c.is_ascii_hexdigit()) {
        return ok(pg.render(&note("This is not a Safe transaction BTB can read.", true)), "no-store");
    }
    pg.extra_js = Some(JS);
    ok(pg.render(&format!(r#"{}{STYLE}<section class="stx"><div><h1 id="sx-t">Safe transaction</h1><p class="sub" id="sx-s">{}</p></div><div id="sx" data-c="{chain}" data-h="{hash}"><div class="skel"></div></div></section>"#, super::swap_page::STYLE, esc(&crate::portfolio::chain_label(chain)))), "no-store")
}

/// `/safe/tx/{chain}/{hash}/view?owner=`: the page's inside for the wallet of the browser.
pub async fn part(State(app): State<App>, Path((chain, hash)): Path<(i64, String)>, Query(qm): Q) -> Response {
    let me = Some(q(&qm, "owner")).filter(|w| is_evm(w));
    let (code, v) = match crate::safequeue::one(&app.http, chain, &hash, me).await {
        Ok(v) => (StatusCode::OK, json!({ "html": view(&v, me, &format!("/safe/tx/{chain}/{hash}/qr.svg")), "action": v["action"], "title": v["title"], "sub": format!("Safe {} on {}, transaction {}", short(s(&v, "safe")), s(&v, "chain"), v["nonce"]) })),
        Err(e) => (StatusCode::BAD_REQUEST, json!({ "error": e })),
    };
    (code, [("content-type", "application/json"), ("cache-control", "no-store")], v.to_string()).into_response()
}

pub async fn qr(Path((chain, hash)): Path<(i64, String)>, h: HeaderMap) -> Response {
    if crate::safe::network(chain).is_none() || hash.len() != 66 || !hash[2..].chars().all(|c| c.is_ascii_hexdigit()) { return StatusCode::NOT_FOUND.into_response(); }
    qr_of(&format!("{}/safe/tx/{chain}/{hash}", crate::base_url(&h)))
}

/// `/safe/waiting`: for every page, whether the chosen wallet is a Safe, and what waits for signatures.
pub async fn waiting(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let out = |v: Value| ([("content-type", "application/json"), ("cache-control", "no-store")], v.to_string()).into_response();
    let Some(w) = cookie_wallet(&h).filter(|w| is_evm(w)) else { return out(json!({ "count": 0 })) };
    // The page for Safes looks in the Safe service too; every other page knows what was made or signed on BTB.
    let r = if q(&qm, "all") == "1" { crate::safequeue::safe_queue(&args(&[("wallet", json!(w))]), &app.http).await.ok() } else { Some(crate::safequeue::notices(&app.http, &w).await) };
    out(r.map(|r| notices(&r)).unwrap_or_else(|| json!({ "count": 0, "retry": true })))
}

fn notices(r: &Value) -> Value {
    let list: Vec<&Value> = r["transactions"].as_array().into_iter().flatten().filter(|t| t["url"].is_string()).filter(|t| r["isSafe"] == true || t["yourTurn"] == true).take(12).collect();
    let row = |t: &Value| {
        let (have, need) = (t["signatures"].as_u64().unwrap_or(0), t["required"].as_u64().unwrap_or(0));
        let state = if have >= need { "Ready to execute".to_string() } else { format!("{have} of {need} signed") };
        (format!("/safe/tx/{}/{}", t["chainId"], s(t, "safeTxHash")), state)
    };
    let bell: String = list.iter().map(|t| { let (u, st) = row(t); format!(r#"<a class="nf-item" href="{}"><span class="nf-ico warn"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M12 3 4 6v6c0 5 3.4 8 8 9 4.6-1 8-4 8-9V6z"/></svg></span><div class="nf-body"><b>{}: {st}</b><p>Safe {} on {}</p></div><span class="nf-meta"><i class="nf-dot"></i></span></a>"#, esc(&u), esc(s(t, "title")), esc(&short(s(t, "safe"))), esc(s(t, "chain"))) }).collect();
    let rows: String = list.iter().map(|t| { let (u, st) = row(t); format!(r#"<a href="{}"><span><b>{}</b><small>Safe {} on {}</small></span><span class="r">{st}</span></a>"#, esc(&u), esc(s(t, "title")), esc(&short(s(t, "safe"))), esc(s(t, "chain"))) }).collect();
    json!({ "safe": r["isSafe"], "count": list.len(), "bell": bell, "list": if rows.is_empty() { String::new() } else { format!(r#"<h2>Waiting for signatures</h2><div class="ql">{rows}</div>"#) } })
}

const JS: &str = r##"(function(){var r=document.getElementById('sx');if(!r||r.dataset.init)return;r.dataset.init='1';
var $=function(i){return document.getElementById(i)},base='/safe/tx/'+r.dataset.c+'/'+r.dataset.h,api='/api/v1/safe/tx/'+r.dataset.c+'/'+r.dataset.h,me='',act='',busy=false,t=0,n=0,left=60;
function say(x,c){var m=$('sx-msg');if(m){m.textContent=x||'';m.className='swmsg'+(c?' '+c:'')}}
function get(u){return fetch(u,{cache:'no-store'}).then(function(x){return x.json().then(function(j){if(!x.ok)throw new Error(j.error||'Try again in a moment.');return j})})}
async function who(ask){var e=window.__eth();if(!e)return'';try{return ((await e.request({method:ask?'eth_requestAccounts':'eth_accounts'}))||[])[0]||''}catch(x){if(ask)throw x;return''}}
async function draw(){clearTimeout(t);var k=++n;try{var j=await get(base+'/view?owner='+me);if(k!==n||busy||!document.contains(r))return;act=j.action;if(r.__h!==j.html){r.innerHTML=j.html;r.__h=j.html}$('sx-t').textContent=j.title;$('sx-s').textContent=j.sub}catch(e){if(k===n&&!r.__h){r.innerHTML='<div class="swmsg err" id="sx-msg"></div>';say(e.message,'err')}}
 if(k===n&&!/^(done|failed|replaced|safe_app)$/.test(act))t=setTimeout(again,12000)}
/* The other owner may sign on their phone meanwhile: it is looked at again while the page is seen. */
function again(){if(!document.contains(r))return;if(document.hidden||busy){t=setTimeout(again,4000);return}if(left-->0)draw()}
async function sign(only){var e=window.__eth(),b=$('sx-go');if(!e){say('No wallet found in this browser. Open this page in your wallet app: scan the code or copy the link.','err');return}
 busy=true;clearTimeout(t);n++;b.disabled=true;var o=b.textContent,after='';try{
 if(act==='connect'){me=await who(true);return}
 var a=await who(true);if(a.toLowerCase()!==me.toLowerCase()){me=a;return}
 b.textContent='Checking...';var j=await get(api+'?owner='+me);if(j.action!==act&&!(only&&j.typedData)){return}
 if(j.execute&&!only){var cid='0x'+Number(j.chainId).toString(16);if((await e.request({method:'eth_chainId'}))!==cid){b.textContent='Switch network in wallet';await e.request({method:'wallet_switchEthereumChain',params:[{chainId:cid}]})}
  b.textContent='Confirm in wallet';var h=await e.request({method:'eth_sendTransaction',params:[{from:me,to:j.execute.to,data:j.execute.data,value:j.execute.value}]});b.textContent='Confirming on chain...';say('Sent. Waiting for it to confirm.');
  var rc=null;for(var i=0;i<150&&!rc;i++){await new Promise(function(z){setTimeout(z,i<60?800:2500)});rc=await e.request({method:'eth_getTransactionReceipt',params:[h]}).catch(function(){return null})}
  if(!rc)throw new Error('Not confirmed yet. Look at your wallet before you press again.');if(rc.status==='0x0')throw new Error('It failed on the chain. Nothing moved.');
  b.remove();var y=$('sx-only');if(y)y.remove();var qc=r.querySelector('.qrc');if(qc)qc.remove();after='Done. It ran on the chain.';window.__drop&&window.__drop()}
 else{b.textContent='Sign in wallet';var g=await e.request({method:'eth_signTypedData_v4',params:[me,JSON.stringify(j.typedData)]});var x=await fetch('/api/v1/safe/confirm',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({chain:j.chainId,safeTxHash:j.safeTxHash,signature:g})}),q=await x.json();if(!x.ok)throw new Error(q.error||'The Safe did not take the signature.');window.toast&&window.toast('Signed','ok')}
 }catch(x){after='!'+(x&&x.code===4001?'Cancelled in your wallet. Nothing was sent.':((x&&(x.shortMessage||x.message))||'Stopped'))}
 finally{busy=false;if(after){if(document.contains(b)){b.disabled=false;b.textContent=o}if(after[0]==='!')say(after.slice(1),'err');else say(after,'ok');window.__waiting&&window.__waiting();t=setTimeout(again,after[0]==='!'?12000:20000)}else{r.__h='';window.__waiting&&window.__waiting();draw()}}}
r.addEventListener('click',function(e){var b=e.target.closest('button');if(!b||busy)return;if(b.id==='sx-go')sign(false);else if(b.id==='sx-only')sign(true);else if(b.id==='sx-copy')navigator.clipboard.writeText(location.origin+base).then(function(){window.toast('Copied','ok')},function(){window.toast('Could not copy','err')})});
var e=window.__eth();if(e&&e.on)try{e.on('accountsChanged',function(a){if(document.contains(r)&&!busy){me=(a||[])[0]||'';draw()}})}catch(_){}
who().then(function(a){me=a;draw()})})();
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_button_for_whose_turn_it_is() {
        let (a, b) = ("0xA6a1f137D07bE21A0BF4d15B11D295A09DF04d22", "0x8B2411bF30Df42B09e22448c1fBE657EE6c6d39C");
        let mut v = json!({ "action": "sign_and_execute", "required": 2, "signedBy": [b], "owners": [a, b], "chainId": 8453, "nonce": 9, "nextNonce": 9, "moves": [{ "way": "out", "symbol": "<QNT>", "amount": "1.5" }], "warnings": ["This changes the Safe itself"], "steps": [{ "action": "Swap", "to": a }] });
        let h = view(&v, Some(a), "/q.svg");
        for want in ["Sign and execute", "Only sign, no gas", "This wallet", "Goes out", "1.5 &lt;QNT&gt;", "This changes the Safe itself", "/q.svg"] { assert!(h.contains(want), "{want}: {h}"); }
        for (act, says) in [("wait_others", "You signed. 1 more is needed."), ("not_owner", "is not an owner"), ("would_fail", "cannot be signed here"), ("replaced", "can never run"), ("done", "done")] {
            v["action"] = json!(act);
            let h = view(&v, Some(a), "/q.svg");
            assert!(h.contains(says) && !h.contains("sx-go"), "{act}: {h}");
        }
    }

    #[test]
    fn an_owner_hears_only_of_their_own_turn() {
        let t = |mine: bool| json!({ "url": "x", "chainId": 1, "safeTxHash": "0x1", "title": "Swap", "safe": "0x98834162FE037a3d213A908162dB5e2dED8cba77", "chain": "Ethereum", "signatures": 1, "required": 2, "yourTurn": mine });
        let r = notices(&json!({ "isSafe": false, "transactions": [t(true), t(false)] }));
        assert_eq!(r["count"], 1);
        assert!(r["list"].as_str().unwrap().contains("1 of 2 signed") && r["bell"].as_str().unwrap().contains("/safe/tx/1/0x1"));
        assert_eq!(notices(&json!({ "isSafe": true, "transactions": [t(true), t(false)] }))["count"], 2);
        assert_eq!(notices(&json!({ "transactions": [] }))["list"], "");
    }
}
