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

fn on_solana(qm: &HashMap<String, String>) -> bool {
    q(qm, "chain") == "solana"
}

fn call_args(h: &HeaderMap, qm: &HashMap<String, String>) -> Result<(String, Map<String, Value>), String> {
    let wallet = if on_solana(qm) {
        cookie_sol(h).ok_or("Connect a Solana wallet first.")?
    } else if crate::sui::is_sui(q(qm, "chain")) {
        cookie_sui(h).ok_or("Connect your Sui wallet first.")?
    } else {
        cookie_wallet(h).filter(|w| is_evm(w)).ok_or("Connect your wallet first.")?
    };
    let a = args(&[("chain", json!(q(qm, "chain"))), ("wallet", json!(wallet)), ("tokenId", json!(q(qm, "id"))), ("positionManager", json!(q(qm, "pm")))]);
    Ok((wallet, a))
}

/// `/lp/{chain}/{id}`: the page answers at once and the position fills in.
pub async fn page(Path((chain, id)): Path<(String, String)>, Query(qm): Q) -> Response {
    let mut pg = Page::new("Position", "portfolio", None);
    pg.noindex = true;
    pg.tools.push("position_details");
    pg.tools.push("build_manage_position");
    static J: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    pg.extra_js = Some(J.get_or_init(|| format!("{}{}{JS}", super::auto_page::SIGN_JS, super::auto_page::NAMES_JS)));
    let digits = !id.is_empty() && id.chars().all(|c| c.is_ascii_digit());
    let known = if chain == "solana" { crate::solana::is_address(&id) } else { digits || crate::sui::is_sui(&chain) && crate::sui::is_address(&id) };
    if !known || !chain.chars().all(|c| c.is_ascii_alphanumeric()) {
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

/// One line of a group: what it is and what it is worth, and a small button that sends `query` to `/lp/build`.
fn line(title: &str, sub: &str, label: &str, spoken: &str, query: &str) -> String {
    format!(r#"<div class="lxr"><span><b>{}</b><small>{}</small></span><button type="button" class="btn" aria-label="{}" data-q="{}">{label}</button></div>"#, esc(title), esc(sub), esc(spoken), esc(query))
}

/// One line that opens something else.
fn link(href: &str, title: &str, sub: &str) -> String {
    format!(r#"<a class="lxr" href="{href}"><b>{title}</b><i>{sub}</i><svg width="8" height="14" viewBox="0 0 8 14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m1 1 6 6-6 6"/></svg></a>"#)
}

fn group(rows: &str) -> String {
    if rows.is_empty() { String::new() } else { format!(r#"<div class="pf-tray lxg">{rows}</div>"#) }
}

/// The actions the tool says this position takes now, in three groups: what it earned, taking money out, and what else there is.
fn actions(p: &Value) -> String {
    let has = |a: &str| p["actions"].as_array().is_some_and(|l| l.iter().any(|x| x == a));
    let chain = p["chainId"].as_i64().unwrap_or(0);
    let net = p["chainId"].as_str().map_or_else(|| chain.to_string(), str::to_string);
    let qs = |action: &str, pct: u32| format!("chain={net}&id={}&pm={}&action={action}&pct={pct}", urlenc(s(p, "tokenId")), urlenc(s(p, "positionManager")));
    let (value, fees) = (num(&p["valueUsd"]), num(&p["uncollectedFeesUsd"]));
    let staked = &p["staked"];
    let receive = match p["payout"]["native"].as_str() {
        Some(coin) if has("collect") || has("remove") || has("close") => format!(r#"<div class="lxr"><b>Receive</b><div class="seg2" role="group" aria-label="Receive as"><button type="button" data-as="native">{0}</button><button type="button" data-as="wrapped">W{0}</button></div></div>"#, esc(coin)),
        _ => String::new(),
    };
    let mut earned = String::new();
    if has("claim") {
        let coin = s(staked, "reward");
        earned.push_str(&line(&format!("{coin} rewards"), &staked["earnedUsd"].as_f64().map_or_else(|| sig(num(&staked["earned"])), dollars), "Claim", &format!("Claim {coin}"), &qs("claim", 0)));
    }
    if has("collect") {
        earned.push_str(&line("Fees", &dollars(fees), "Collect", "Collect fees", &qs("collect", 0)));
    }
    if has("stake") {
        earned.push_str(&line("Staking", &format!("Earn {}", s(&p["stakeable"], "reward")), "Stake", "Stake", &qs("stake", 0)));
    }
    if has("unstake") {
        earned.push_str(&line("Staked", "The position stays open", "Unstake", "Unstake", &qs("unstake", 0)));
    }
    let mut out = String::new();
    if let Some(e) = staked["earlyExit"].as_object() {
        let min = e.get("minutesLeft").and_then(Value::as_i64).unwrap_or(0);
        out.push_str(&format!(r#"<div class="lpwarn">Staked recently. Leaving or claiming in the next {} cuts up to {}% of the rewards.</div>"#, if min > 90 { format!("{} hours", (min + 30) / 60) } else { format!("{min} minutes") }, sig(e.get("rewardCutPct").map_or(0.0, num))));
    }
    if has("remove") {
        out.push_str(&group(&earned));
        // The share is picked first and one button does it, so a slip of the finger never takes everything out.
        let share = |label: &str, q: String, usd: f64, all: bool| format!(r#"<button type="button" data-rq="{}" data-l="Remove {}{}">{label}</button>"#, esc(&q), if all { "all " } else { "" }, dollars(usd));
        let shares: String = REMOVE_CHIPS.iter().map(|c| share(&format!("{c}%"), qs("remove", *c), value * f64::from(*c) / 100.0, false)).chain([share("All", qs("close", 100), value, true)]).collect();
        let kept = if staked.is_object() || s(p, "heldBy") != "wallet" { r#"<p class="lxn">Unstaked for you. What you leave in goes back where it was.</p>"# } else { "" };
        out.push_str(&group(&format!(r#"<div class="lxh">Remove liquidity</div><div class="lxp"><div class="seg2 wide" role="group" aria-label="How much to remove">{shares}</div></div>{receive}<div class="lxp"><button type="button" class="btn go" id="lprm" data-q=""></button>{kept}</div>"#)));
    } else {
        if has("close") {
            earned.push_str(&line("Close position", "Nothing left in it", "Close", "Close position", &qs("close", 100)));
        }
        out.push_str(&group(&format!("{earned}{receive}")));
    }
    let mut more = String::new();
    let place = esc(&s(p, "chain").split_whitespace().next().unwrap_or("").to_lowercase()).to_string();
    // DAMM v2 pools have no page here yet.
    if let Some(pool) = p["pool"].as_str().filter(|_| p["poolKind"].is_null()) {
        more.push_str(&link(&format!("/pools/{place}/{}/add", esc(pool.trim_start_matches("solana:"))), "Add liquidity", ""));
    }
    // Moving the range by itself: in the same panel, with what it costs or its settings.
    let on = p["autoManaged"].is_object();
    if on || has("remove") && crate::autolp::plan::adapter_for(chain, s(p, "positionManager")).is_some() {
        more.push_str(&link(&format!("/portfolio/auto/start?chain={place}&id={}&pm={}", esc(&urlenc(s(p, "tokenId"))), esc(&urlenc(s(p, "positionManager")))), "Auto rebalance", if on { "On" } else { "Off" }));
    }
    if has("withdraw") {
        more.push_str(&line("Take out of auto management", "Back to your wallet", "Take out", "Take out of auto management", &qs("withdraw", 0)));
    }
    out.push_str(&group(&more));
    format!(r#"<div class="lpacts">{out}</div>"#)
}

/// The owner's own name for the position; shown once the server says names can be kept.
const NAME: &str = r#"<form class="lpnm" hidden><input name="label" maxlength="24" autocomplete="off" placeholder="Name this position" aria-label="Your name for this position"><button type="submit" class="btn">Save</button></form>"#;

const STYLE: &str = r#"<style>.lpnm{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:8px;margin-top:14px}.lpnm[hidden]{display:none}.lpnm input{min-width:0;height:44px;box-sizing:border-box}.lpnm .btn{height:44px}.seg2{display:inline-flex;gap:2px;padding:3px;border-radius:999px;background:var(--fill)}.seg2 button{height:36px!important;min-width:68px;padding:0 14px!important;border:0!important;border-radius:999px!important;background:none!important;color:var(--mute);font:inherit;font-size:var(--t-sub);font-weight:600;cursor:pointer}.seg2 button.on{background:var(--seg)!important;color:var(--text);box-shadow:0 1px 3px rgba(0,0,0,.25)}.lpdone{display:grid;gap:4px;justify-items:center;padding:48px 16px;text-align:center}.lpdone b{font-size:var(--t-title3)}.lpdone span{color:var(--mute)}.lpacts .pf-tray{margin:14px 0 0}.lxr{display:flex;align-items:center;gap:12px;min-height:56px;padding:8px 16px;box-sizing:border-box;border-bottom:1px solid var(--line);color:var(--text)}.lxr:last-child{border-bottom:0}.lxr>span,.lxr>b{flex:1;min-width:0}.lxr b{font-weight:400;font-size:var(--t-body)}.lxr small{display:block;color:var(--mute);font-size:var(--t-foot);margin-top:1px}.lxr i{font-style:normal;color:var(--mute);font-size:var(--t-sub)}.lxr svg{color:var(--mute);flex:none}a.lxr:hover{background:var(--card2)}.lxr .btn{flex:none;height:34px;min-height:34px;padding:0 16px;font-size:var(--t-sub)}.lxh{padding:14px 16px 0;font-weight:600;font-size:var(--t-body)}.lxp{padding:12px 16px}.lxp .btn{width:100%;height:var(--ctl-l);min-height:var(--ctl-l);font-size:var(--t-body)}.lxp+.lxr{border-top:1px solid var(--line)}.lxn{margin:10px 0 0;text-align:center;color:var(--mute);font-size:var(--t-foot)}.seg2.wide{display:grid;grid-template-columns:repeat(4,minmax(0,1fr))}.seg2.wide button{min-width:0;padding:0!important}#lprm{background:var(--text);color:var(--bg);border:0;font-weight:600}.lpwarn{font-size:var(--t-foot);margin-top:14px;padding:10px 12px;border-radius:var(--r-in);background:var(--amber-soft);color:var(--text)}.lpacts .btn:disabled{opacity:.5}#lpm.old .v,#lpm.old .tk{opacity:.7}</style>"#;

/// `/lp/view`: the position card with its buttons, as a fragment, read live.
pub async fn view(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let r = match call_args(&h, &qm) {
        Ok((wallet, a)) => {
            // What the first button press needs to know about the wallet is looked up while the person reads.
            if !on_solana(&qm) {
                let chain = crate::lite::token_chain_id(q(&qm, "chain")).unwrap_or(0);
                let (http, w) = (app.http.clone(), wallet);
                tokio::spawn(async move { crate::safe::is_safe(&http, chain, &w).await });
            }
            api_uncounted(&app, "position_details", a).await
        }
        Err(e) => Err(e),
    };
    match r {
        Ok(p) => super::swap_page::fragment(format!(r#"<div class="rows">{}</div>{}{NAME}"#, super::portfolio_page::lp_card(&p, false), actions(&p))),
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
    if !on_solana(&qm) && ["collect", "remove", "close"].contains(&q(&qm, "action")) {
        a.insert("receiveAs".into(), json!(if q(&qm, "as") == "wrapped" { "wrapped" } else { "native" }));
    }
    match api_uncounted(&app, "build_manage_position", a).await {
        // Solana is signed on the sign page, which builds each step fresh when the wallet signs.
        Ok(r) if on_solana(&qm) => match r["signLink"].as_str() {
            Some(link) => reply(StatusCode::OK, json!({ "fallback": link })),
            None => fail(r["signLinkWithheld"].as_str().unwrap_or("The transaction could not be prepared.")),
        },
        Ok(r) => super::swap_page::plan_response(&app, &wallet, &r).await,
        Err(e) => fail(&e),
    }
}

/// Shows the last copy at once and the live one when it is in; builds as soon as a button is touched.
const JS: &str = r##"(function(){var r=document.getElementById('lpm');if(!r||r.dataset.init)return;r.dataset.init='1';
var $=function(i){return document.getElementById(i)},busy=false,U=r.dataset.u,K='btb-lp:'+document.cookie.replace(/.*btb_wallet=(\w+).*/,'$1')+':'+U,pre={};
function say(t,c){var m=$('lpm-msg');m.textContent=t||'';m.className='swmsg'+(c?' '+c:'')}
var as='native';try{as=localStorage.getItem('btb-as')==='wrapped'?'wrapped':'native'}catch(e){}
function seg(){var l=r.querySelectorAll('[data-as]');for(var i=0;i<l.length;i++){var o=l[i].dataset.as===as;l[i].classList.toggle('on',o);l[i].setAttribute('aria-pressed',o)}pick()}
/* The share picked for removing: it names the one button and what it sends. */
var rm=1;function pick(){var m=$('lprm');if(!m||busy)return;var l=r.querySelectorAll('[data-rq]');for(var i=0;i<l.length;i++){var o=i===rm;l[i].classList.toggle('on',o);l[i].setAttribute('aria-pressed',o);if(o){m.dataset.q=l[i].dataset.rq;m.textContent=l[i].dataset.l}}}
r.addEventListener('click',function(e){var b=e.target.closest('[data-rq]');if(!b||busy)return;rm=[].indexOf.call(r.querySelectorAll('[data-rq]'),b);pick()});
r.addEventListener('click',function(e){var b=e.target.closest('[data-as]');if(!b||busy)return;as=b.dataset.as;try{localStorage.setItem('btb-as',as)}catch(_){}seg()});
function put(h){if(r._h!==h){r._h=h;r.innerHTML=h;seg()}names()}
function names(fresh){return window.btbNames(r,fresh).then(function(s){var f=r.querySelector('.lpnm'),n=r.querySelector('.nm');if(!f||!n)return;f.hidden=!(s===200||s===401);if(document.activeElement!==f.label)f.label.value=n.dataset.v||''})}
r.addEventListener('submit',async function(e){e.preventDefault();if(busy)return;busy=true;var f=e.target,b=f.querySelector('button'),k=r.querySelector('[data-nm]').dataset.nm.split(':'),save=function(){return fetch('/api/v1/positions/labels',{method:'POST',credentials:'same-origin',headers:{'content-type':'application/json'},body:JSON.stringify({chainId:+k[0],tokenId:k[1],positionManager:k[2],label:f.label.value.trim()})})};
 b.disabled=true;say('');try{var x=await save();if(x.status===401){await window.btbSignIn(say);x=await save()}if(!x.ok)throw new Error('Could not save the name. Try again.');f.label.blur();await names(true);say('Saved.','ok')}catch(err){say(err&&err.code===4001?'Cancelled in your wallet.':((err&&err.message)||'Stopped'),'err')}finally{busy=false;b.disabled=false}});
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
  if(P.fallback){window.__leave(P.fallback);return}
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
        for want in ["Collect fees", "Remove all $200.00", "$1.50", "Earn AERO", "$50.00", "action=remove&amp;pct=75", "action=close", "/pools/base/0xcd/add"] {
            assert!(h.contains(want), "missing {want}: {h}");
        }
        assert!(!h.contains("Unstake") && !h.contains("auto management") && !h.contains("data-as"));
        let h = with(json!({ "actions": ["collect", "remove", "close"], "payout": { "native": "ETH" } }));
        assert!(h.contains(">ETH</button>") && h.contains(">WETH</button>"));
        let h = with(json!({ "heldBy": "BTB smart wallet", "actions": ["claim", "unstake", "remove", "close", "withdraw"], "staked": { "reward": "AERO", "earned": 2.5, "earlyExit": { "minutesLeft": 30, "rewardCutPct": 100.0 } } }));
        assert!(h.contains("Claim AERO") && h.contains("Unstake") && h.contains("30 minutes") && h.contains("Take out of auto management") && !h.contains("Collect fees"));
        // A DEX it works with, and one that is looked after already.
        let h = with(json!({ "actions": ["remove", "close"], "positionManager": crate::autolp::plan::AERO_PM }));
        assert!(h.contains("/portfolio/auto/start?chain=base&id=42"));
        let h = with(json!({ "actions": ["remove", "close"], "autoManaged": { "active": true } }));
        assert!(h.contains("<i>On</i>"));
        let h = with(json!({ "actions": ["close"] }));
        assert!(h.contains("Close position") && !h.contains("Remove liquidity"));
    }
}
