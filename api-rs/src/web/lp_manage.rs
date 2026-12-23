//! LP management (`/lp/{chain}/{id}`): one open position of the connected wallet with everything that can be done to it:
//! collect, take part of it out, close it, stake, unstake, claim, take it out of auto management.
//!
//! The page holds no logic: `position_details` says what the position is and which actions it takes now,
//! `build_manage_position` builds and dry runs the steps, and the person signs them in their own wallet (`window.btbRun`).

use super::*;
use super::portfolio_page::{dollars, num, sig};

const REMOVE_CHIPS: [u32; 3] = [25, 50, 75];

fn reply(status: StatusCode, v: Value) -> Response {
    (status, [("content-type", "application/json"), ("cache-control", "no-store")], v.to_string()).into_response()
}

fn call_args(h: &HeaderMap, qm: &HashMap<String, String>) -> Result<(String, Map<String, Value>), String> {
    let wallet = cookie_wallet(h).filter(|w| is_evm(w)).ok_or("Connect your wallet first.")?;
    let a = args(&[("chain", json!(q(qm, "chain"))), ("wallet", json!(wallet)), ("tokenId", json!(q(qm, "id"))), ("positionManager", json!(q(qm, "pm")))]);
    Ok((wallet, a))
}

/// `/lp/{chain}/{id}`: the page answers at once and the position fills in.
pub async fn page(Path((chain, id)): Path<(String, String)>, Query(qm): Q) -> Response {
    let mut pg = Page::new("Position", "portfolio", None);
    pg.noindex = true;
    pg.tools.push("position_details");
    pg.tools.push("build_manage_position");
    pg.extra_js = Some(JS);
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) || !chain.chars().all(|c| c.is_ascii_alphanumeric()) {
        return bad(pg.render(&note("That position link is not valid.", true)));
    }
    let u = format!("chain={}&id={}&pm={}", urlenc(&chain), urlenc(&id), urlenc(q(&qm, "pm")));
    let body = format!(
        r#"{}{STYLE}<a class="muted noembed" href="/portfolio">&larr; Portfolio</a><h1 class="sr emh">Manage position</h1><div id="lpm" data-u="{}"><div class="skel" style="height:190px;margin:12px 0"></div><div class="skel" style="height:52px;margin:12px 0"></div></div><div id="lpm-msg" class="swmsg" role="status"></div>"#,
        super::portfolio_page::STYLE,
        esc(&u)
    );
    ok(pg.render(&body), "no-store")
}

/// One button; its click sends `query` to `/lp/build`.
fn button(label: &str, sub: &str, query: &str, cls: &str) -> String {
    format!(r#"<button type="button" class="btn {cls}" data-q="{}"><b>{}</b>{}</button>"#, esc(query), esc(label), if sub.is_empty() { String::new() } else { format!("<i>{}</i>", esc(sub)) })
}

/// The buttons for the actions the tool says this position takes now.
fn actions(p: &Value) -> String {
    let has = |a: &str| p["actions"].as_array().is_some_and(|l| l.iter().any(|x| x == a));
    let chain = p["chainId"].as_i64().unwrap_or(0);
    let qs = |action: &str, pct: u32| format!("chain={chain}&id={}&pm={}&action={action}&pct={pct}", urlenc(s(p, "tokenId")), urlenc(s(p, "positionManager")));
    let (value, fees) = (num(&p["valueUsd"]), num(&p["uncollectedFeesUsd"]));
    let staked = &p["staked"];
    let mut out = String::new();
    if let (Some(coin), true) = (p["payout"]["native"].as_str(), has("collect") || has("remove") || has("close")) {
        out.push_str(&format!(r#"<div class="lpas"><span>Receive</span><div class="seg2" role="group" aria-label="Receive as"><button type="button" data-as="native">{0}</button><button type="button" data-as="wrapped">W{0}</button></div></div>"#, esc(coin)));
    }
    let mut row = String::new();
    if has("claim") {
        row.push_str(&button(&format!("Claim {}", s(staked, "reward")), &staked["earnedUsd"].as_f64().map_or_else(|| sig(num(&staked["earned"])), dollars), &qs("claim", 0), if num(&staked["earned"]) > 0.0 { "go" } else { "" }));
    }
    if has("collect") {
        row.push_str(&button("Collect fees", &dollars(fees), &qs("collect", 0), "go"));
    }
    if has("stake") {
        row.push_str(&button("Stake", &format!("Earn {}", s(&p["stakeable"], "reward")), &qs("stake", 0), if has("collect") { "" } else { "go" }));
    }
    if has("unstake") {
        row.push_str(&button("Unstake", "Keeps the position", &qs("unstake", 0), ""));
    }
    if !row.is_empty() {
        out.push_str(&format!(r#"<div class="lpact2">{row}</div>"#));
    }
    if let Some(e) = staked["earlyExit"].as_object() {
        let min = e.get("minutesLeft").and_then(Value::as_i64).unwrap_or(0);
        out.push_str(&format!(r#"<div class="lpwarn">Staked recently. Leaving or claiming in the next {} cuts up to {}% of the rewards.</div>"#, if min > 90 { format!("{} hours", (min + 30) / 60) } else { format!("{min} minutes") }, sig(e.get("rewardCutPct").map_or(0.0, num))));
    }
    if has("remove") {
        let chips: String = REMOVE_CHIPS.iter().map(|c| button(&format!("{c}%"), &dollars(value * *c as f64 / 100.0), &qs("remove", *c), "")).chain([button("All", &dollars(value), &qs("close", 100), "")]).collect();
        out.push_str(&format!(r#"<div class="lph">Remove liquidity</div><div class="lpchips">{chips}</div>"#));
        if staked.is_object() || s(p, "heldBy") != "wallet" {
            out.push_str(r#"<div class="muted lpn">Unstaking is included. After taking out a part, the rest goes back where it was.</div>"#);
        }
    } else if has("close") {
        out.push_str(&button("Close position", "Nothing left in it", &qs("close", 100), ""));
    }
    if let Some(pool) = p["pool"].as_str() {
        out.push_str(&format!(r#"<a class="btn" href="/pools/{}/{}/add"><b>Add liquidity</b><i>Same pool</i></a>"#, esc(&s(p, "chain").split_whitespace().next().unwrap_or("").to_lowercase()), esc(pool)));
    }
    if has("withdraw") {
        out.push_str(&button("Take out of auto management", "Back to your wallet", &qs("withdraw", 0), "ghost"));
    }
    format!(r#"<div class="lpacts">{out}</div>"#)
}

const STYLE: &str = r#"<style>.lpas{display:flex;justify-content:space-between;align-items:center;font-weight:600}.seg2{display:inline-flex;gap:2px;padding:3px;border-radius:999px;background:var(--card2)}.seg2 button{height:36px!important;min-width:68px;padding:0 14px!important;border:0!important;border-radius:999px!important;background:none!important;color:var(--mute);font:inherit;font-size:var(--t-sub);font-weight:600;cursor:pointer}.seg2 button.on{background:var(--card)!important;color:var(--text);box-shadow:0 1px 3px rgba(0,0,0,.25)}.lpdone{display:grid;gap:4px;justify-items:center;padding:48px 16px;text-align:center}.lpdone b{font-size:var(--t-title3)}.lpdone span{color:var(--mute)}.lpacts{display:grid;gap:10px;margin:14px 0}.lpacts .btn{display:flex;justify-content:space-between;align-items:center;gap:8px;min-height:52px;width:100%;text-align:left}.lpacts .btn i{font-style:normal;color:var(--mute);font-weight:400;font-size:var(--t-foot)}.lpacts .btn.go i{color:inherit;opacity:.8}.lpact2{display:grid;grid-template-columns:repeat(auto-fit,minmax(150px,1fr));gap:8px}.lpchips{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:8px}.lpchips .btn{flex-direction:column;align-items:center;justify-content:center;gap:2px;padding:8px 4px;min-height:60px}.lph{font-weight:600;margin-top:8px}.lpn{font-size:var(--t-foot);margin-top:-2px}.lpwarn{font-size:var(--t-foot);padding:10px 12px;border-radius:10px;background:rgba(245,184,65,.12);color:var(--text)}.lpacts .btn.ghost{background:transparent}.lpacts .btn:disabled{opacity:.5}.lpacts .btn{border-radius:14px;min-width:0;overflow:hidden}.lpacts .btn b{flex:none}.lpacts .btn i{min-width:0;overflow:hidden;text-overflow:ellipsis}#lpm .rng{max-width:none}@media (max-width:600px){.lpact2 .btn{flex-direction:column;align-items:flex-start;justify-content:center;gap:1px;min-height:60px}}#lpm.old .v,#lpm.old .tk{opacity:.7}</style>"#;

/// `/lp/view`: the position card with its buttons, as a fragment, read live.
pub async fn view(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let r = match call_args(&h, &qm) {
        Ok((wallet, a)) => {
            // What the first button press needs to know about the wallet is looked up while the person reads.
            let chain = crate::lite::token_chain_id(q(&qm, "chain")).unwrap_or(0);
            let (http, w) = (app.http.clone(), wallet);
            tokio::spawn(async move { crate::safe::is_safe(&http, chain, &w).await });
            api_uncounted(&app, "position_details", a).await
        }
        Err(e) => Err(e),
    };
    match r {
        Ok(p) => super::swap_page::fragment(format!(r#"<div class="rows">{}</div>{}"#, super::portfolio_page::lp_card(&p, false), actions(&p))),
        Err(e) => super::swap_page::fragment(format!(r#"<div data-err>{}</div><a class="btn" href="/portfolio">Portfolio</a>"#, note(&e, true))),
    }
}

/// `/lp/build`: the steps for one action, ready for the page to send to the wallet.
pub async fn build(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let fail = |m: &str| reply(StatusCode::BAD_REQUEST, json!({ "error": m }));
    let (wallet, mut a) = match call_args(&h, &qm) {
        Ok(x) => x,
        Err(e) => return fail(&e),
    };
    a.insert("action".into(), json!(q(&qm, "action")));
    if q(&qm, "action") == "remove" {
        a.insert("percent".into(), json!(q(&qm, "pct").parse::<f64>().unwrap_or(0.0)));
    }
    if ["collect", "remove", "close"].contains(&q(&qm, "action")) {
        a.insert("receiveAs".into(), json!(if q(&qm, "as") == "wrapped" { "wrapped" } else { "native" }));
    }
    match api_uncounted(&app, "build_manage_position", a).await {
        Ok(r) => super::swap_page::plan_response(&app, &wallet, &r).await,
        Err(e) => fail(&e),
    }
}

/// Shows the last copy at once and the live one when it is in; builds as soon as a button is touched.
const JS: &str = r##"(function(){var r=document.getElementById('lpm');if(!r||r.dataset.init)return;r.dataset.init='1';
var $=function(i){return document.getElementById(i)},busy=false,U=r.dataset.u,K='btb-lp:'+document.cookie.replace(/.*btb_wallet=(\w+).*/,'$1')+':'+U,pre={};
function say(t,c){var m=$('lpm-msg');m.textContent=t||'';m.className='swmsg'+(c?' '+c:'')}
var as='native';try{as=localStorage.getItem('btb-as')==='wrapped'?'wrapped':'native'}catch(e){}
function seg(){var l=r.querySelectorAll('[data-as]');for(var i=0;i<l.length;i++){var o=l[i].dataset.as===as;l[i].classList.toggle('on',o);l[i].setAttribute('aria-pressed',o)}}
r.addEventListener('click',function(e){var b=e.target.closest('[data-as]');if(!b||busy)return;as=b.dataset.as;try{localStorage.setItem('btb-as',as)}catch(_){}seg()});
function put(h){if(r._h!==h){r._h=h;r.innerHTML=h;seg()}}
function fill(){return fetch('/lp/view?'+U,{credentials:'same-origin',cache:'no-store'}).then(function(x){if(!x.ok)throw 0;return x.text()}).then(function(h){if(busy)return;r.classList.remove('old');pre={};put(h);try{if(h.indexOf('data-err')<0)sessionStorage.setItem(K,h);else sessionStorage.removeItem(K)}catch(e){}}).catch(function(){if(!r._h)r.innerHTML='<div class="pad muted">Could not load this position. Check your connection and reload.</div>'})}
try{var c=sessionStorage.getItem(K);if(c){put(c);r.classList.add('old')}}catch(e){}
fill();
function get(q){var p=pre[q];if(p&&Date.now()-p.at<20000)return p.p;p={at:Date.now(),p:fetch('/lp/build?'+q,{credentials:'same-origin',cache:'no-store'}).then(function(x){return x.json().then(function(j){if(!x.ok)throw new Error(j.error||'Could not build it');return j})})};p.p.catch(function(){delete pre[q]});pre[q]=p;return p.p}
var touch=function(e){var b=e.target.closest&&e.target.closest('button[data-q]');if(b&&!busy&&!b.disabled)get(b.dataset.q+'&as='+as).catch(function(){})};
r.addEventListener('pointerdown',touch,{passive:true});r.addEventListener('focusin',function(e){if(e.target.matches&&e.target.matches(':focus-visible'))touch(e)});
var ht=0;r.addEventListener('mouseover',function(e){clearTimeout(ht);ht=setTimeout(function(){touch(e)},120)},{passive:true});
r.addEventListener('click',async function(e){var b=e.target.closest('button[data-q]');if(!b||busy)return;busy=true;var orig=b.innerHTML,done=false;say('');
 var lock=function(d){var all=r.querySelectorAll('button');for(var i=0;i<all.length;i++)all[i].disabled=d};
 var go=function(t){b.textContent=t;lock(true)};
 try{go('Preparing...');var P=await get(b.dataset.q+'&as='+as);
  if(P.fallback){location.href=P.fallback;return}
  if(P.warnings&&P.warnings.length)say(P.warnings.join(' '));
  await window.btbRun(P,{go:go,say:say});done=true;try{window.parent.__drDirty=1}catch(_){}say('Done.','ok');fetch('/swap/done',{credentials:'same-origin'})
 }catch(err){say(err&&err.code===4001?'Cancelled in your wallet. Nothing was sent.':((err&&(err.shortMessage||err.message))||'Stopped'),'err')}
 finally{busy=false;pre={};b.innerHTML=orig;lock(false);if(done&&/action=close/.test(b.dataset.q)){try{sessionStorage.removeItem(K)}catch(e){}say('');r.innerHTML='<div class="lpdone"><b>Position closed</b><span>The tokens are in your wallet.</span></div>'}else if(done){r.classList.add('old');fill();setTimeout(fill,4000)}}})})();
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_follow_the_tool() {
        let base = json!({ "tokenId": "42", "chainId": 8453, "chain": "Base", "positionManager": "0xab", "pool": "0xcd", "heldBy": "wallet", "valueUsd": 200.0, "uncollectedFeesUsd": 1.5, "staked": null });
        let with = |x: Value| { let mut b = base.clone(); b.as_object_mut().unwrap().extend(x.as_object().unwrap().clone()); actions(&b) };
        let h = with(json!({ "actions": ["collect", "stake", "remove", "close"], "stakeable": { "reward": "AERO" } }));
        for want in ["Collect fees", "$1.50", "Earn AERO", "$50.00", "action=remove&amp;pct=75", "action=close", "/pools/base/0xcd/add"] {
            assert!(h.contains(want), "missing {want}: {h}");
        }
        assert!(!h.contains("Unstake") && !h.contains("auto management") && !h.contains("data-as"));
        let h = with(json!({ "actions": ["collect", "remove", "close"], "payout": { "native": "ETH" } }));
        assert!(h.contains(">ETH</button>") && h.contains(">WETH</button>"));
        let h = with(json!({ "heldBy": "BTB smart wallet", "actions": ["claim", "unstake", "remove", "close", "withdraw"], "staked": { "reward": "AERO", "earned": 2.5, "earlyExit": { "minutesLeft": 30, "rewardCutPct": 100.0 } } }));
        assert!(h.contains("Claim AERO") && h.contains("Unstake") && h.contains("30 minutes") && h.contains("Take out of auto management") && !h.contains("Collect fees"));
        let h = with(json!({ "actions": ["close"] }));
        assert!(h.contains("Close position") && !h.contains("Remove liquidity"));
    }
}
