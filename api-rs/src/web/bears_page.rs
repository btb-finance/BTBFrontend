//! The Bears page (`/nft`): mint a BTB Bear, stake it, collect what it earned. Every number and every step comes from the
//! API's `build_btb`; the person signs in their own wallet on this page (`window.btbRun`).

use super::*;
use std::sync::OnceLock;

const STYLE: &str = r#"<style>
.bh{text-align:center;padding:clamp(16px,4vh,48px) 0 0}.bh h1{font-size:clamp(42px,7vw,88px);line-height:1;letter-spacing:-.04em;font-weight:600;margin:0;text-wrap:balance}.bh p{font-size:var(--t-title3);line-height:1.45;color:var(--soft);margin:18px auto 0;max-width:520px;text-wrap:balance}
.bg{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:20px;margin-top:clamp(84px,12vh,120px)}.bc{position:relative;background:var(--card);border:1px solid var(--line);border-radius:28px;padding:clamp(22px,3vw,36px);display:flex;flex-direction:column}.bc h2{font-size:var(--t-title2);letter-spacing:-.02em;font-weight:600;margin:0}.bc>p{margin:6px 0 0;color:var(--soft);line-height:1.5}
.crew{position:absolute;left:clamp(18px,3vw,32px);right:18px;bottom:100%;height:72px;display:flex;align-items:flex-end;overflow:hidden;margin-bottom:-1px}.crew .cub{--w:64px;flex:none;margin-right:-4px;margin-bottom:-4px;animation:pop .4s cubic-bezier(.34,1.56,.64,1) backwards;cursor:pointer}.crew small{color:var(--mute);margin:0 0 10px 12px;font-size:var(--t-sub)}.crew .off{opacity:.45}
.stp{display:flex;align-items:center;gap:14px;margin:24px 0 0}.stp button{width:48px;height:48px;border-radius:50%;border:1px solid var(--line2);background:var(--card);color:var(--text);font-size:24px;line-height:1;cursor:pointer}.stp button:active{transform:scale(.94)}#bcount{font:inherit;font-size:52px!important;letter-spacing:-.03em;font-weight:600;width:2.2em;height:64px!important;padding:0!important;text-align:center;font-variant-numeric:tabular-nums;color:var(--text);background:transparent!important;border:0!important;border-bottom:2px solid var(--line2)!important;border-radius:0!important;box-shadow:none!important}#bcount:focus{outline:0;border-bottom-color:var(--blue)!important}@media (max-width:420px){.stp{gap:8px}#bcount{font-size:40px!important}}.stp span{margin-left:auto;text-align:right;color:var(--mute);font-size:var(--t-sub)}.stp span em{display:block;font-style:normal;font-weight:600;font-size:var(--t-title3);color:var(--text)}
.bc .btn{height:50px;font-size:var(--t-head)}.bc>.btn{margin-top:24px;width:100%}.bl{display:flex;align-items:center;gap:10px;padding:14px 0;border-top:1px solid var(--line);flex-wrap:wrap}.bl:first-of-type{margin-top:16px}.bl div{flex:1;min-width:110px}.bl div b{display:block;font-size:var(--t-title3);font-weight:600;font-variant-numeric:tabular-nums}.bl div span{color:var(--mute);font-size:var(--t-sub)}.bl .btn{height:44px;padding:0 18px}
.bst{list-style:none;display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:8px;margin:20px 0 0;padding:0}.bst li{border-top:4px solid var(--line2);border-radius:2px;padding-top:8px;font-size:var(--t-sub);color:var(--mute)}.bst li.ok{border-color:var(--green)}.bst li[aria-current]{border-color:var(--blue);color:var(--text);font-weight:600}.bst small{display:block;font-weight:400;font-size:var(--t-foot);color:var(--mute)}.brs{margin:0 0 14px;color:var(--soft);font-size:var(--t-sub);line-height:1.5}.brs b{color:var(--text);font-weight:600}
.bc>.bw1{margin:auto 0 0;padding-top:16px;border-top:1px solid var(--line);font-size:var(--t-sub)}.bw1 b{font-weight:600;color:var(--text)}.bc>.bj{margin:18px 0 0;min-height:1.5em;font-size:var(--t-sub)}.bj b{color:var(--text);font-weight:600}.bj+.btn{margin-top:14px!important}.be{display:grid;grid-template-columns:minmax(0,5fr) minmax(0,6fr);gap:clamp(20px,4vw,56px);align-items:center;margin-top:clamp(44px,8vh,80px)}.be[hidden]{display:none}.ea b{display:block;font-size:clamp(64px,10vw,124px);line-height:.95;letter-spacing:-.045em;font-weight:600;font-variant-numeric:tabular-nums}.ea span{display:block;margin-top:12px;font-size:var(--t-title3);line-height:1.4;color:var(--soft)}.ex{display:grid;grid-template-columns:1fr auto;padding:14px 0;border-top:1px solid var(--line);align-items:baseline;column-gap:16px}.ex:first-child{border-top:0}.ex span{color:var(--soft)}.ex b{font-size:var(--t-title3);font-weight:600;text-align:right;font-variant-numeric:tabular-nums}.ex small{grid-column:1/-1;text-align:right;color:var(--mute);font-size:var(--t-sub)}.bf{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:20px;margin:clamp(40px,7vh,72px) 0 0;text-align:center}.bf b{display:block;font-size:clamp(28px,4vw,48px);letter-spacing:-.03em;font-weight:600;font-variant-numeric:tabular-nums}.bf span{color:var(--soft);line-height:1.45;display:block;margin:4px auto 0;max-width:240px}.bn{text-align:center;color:var(--mute);font-size:var(--t-sub);line-height:1.6;max-width:620px;margin:40px auto 0}
@media (max-width:760px){.be{grid-template-columns:minmax(0,1fr)}.bg{grid-template-columns:minmax(0,1fr);gap:96px}.bf{grid-template-columns:minmax(0,1fr);gap:28px}.bl .btn{flex:1}.bl div{min-width:100%}}
@media (prefers-reduced-motion:reduce){.crew .cub{animation:none}}
</style>"#;

/// A whole number people can read, from the API's decimal text.
fn whole(v: &Value) -> String {
    let x = v.as_str().and_then(|s| s.parse::<f64>().ok()).or(v.as_f64()).unwrap_or(0.0);
    if x > 0.0 && x < 1.0 { "under 1".into() } else { group(x.floor() as u64) }
}

fn group(n: u64) -> String {
    let s = n.to_string();
    s.chars().enumerate().flat_map(|(i, c)| (i > 0 && (s.len() - i) % 3 == 0).then_some(',').into_iter().chain([c])).collect()
}

fn crew(n: u64, note: &str) -> String {
    let show = n.min(6);
    let cubs: String = (0..show).map(|i| format!(r#"<b class="cub" style="--n:{};animation-delay:{}ms"></b>"#, (i * 3 + 1) % 8, i * 60)).collect();
    let more = if n > show { format!("and {} more", group(n - show)) } else { note.to_string() };
    format!(r#"{cubs}{}"#, if more.is_empty() { String::new() } else { format!("<small>{}</small>", esc(&more)) })
}

/// Dollars that can be fractions of a cent.
fn cents(x: f64) -> String {
    match x {
        x if x >= 0.0995 => format!("${x:.2}"),
        x if x >= 0.001 => format!("${x:.3}"),
        x if x > 0.0 => "under $0.001".into(),
        _ => "$0".into(),
    }
}

/// The yearly rate and how it comes about: earned in the last 24 hours, against what a bear costs today.
fn earn(e: &Value) -> Option<String> {
    let n = |a: &str, b: &str| e[a][b].as_f64();
    let line = |k: &str, v: String, sub: String| format!(r#"<div class="ex"><span>{k}</span><b>{v}</b><small>{sub}</small></div>"#);
    Some(format!(
        r#"<div class="ea"><b>{}%</b><span>APR from the last 24 hours<br>{}% from the last 7 days</span></div><div class="eb">{}{}{}{}</div>"#,
        n("last24h", "aprPct")?,
        n("last7dPerDay", "aprPct")?,
        line("One bear earned in 24 hours", cents(n("last24h", "usdPerBear")?), format!("{} BTBB", whole(&e["last24h"]["btbbPerBear"]))),
        line("A day, on average this week", cents(n("last7dPerDay", "usdPerBear")?), format!("{} BTBB", whole(&e["last7dPerDay"]["btbbPerBear"]))),
        line("Built up for each staked bear so far", cents(n("waitingPerStakedBear", "usd")?), format!("{} BTBB, for bears staked all along", whole(&e["waitingPerStakedBear"]["btbb"]))),
        line("One bear costs today", format!("{} ETH", esc(e["bearCostEth"].as_str()?)), format!("${:.2}, plus the network fee", e["bearCostUsd"].as_f64()?)),
    ))
}

/// What the chosen number of bears earns a day at this week's real rate per bear. The rate stays the same for any number.
fn daily(e: &Value, count: u64) -> Option<String> {
    let usd = e["last7dPerDay"]["usdPerBear"].as_f64()? * count as f64;
    let who = if count == 1 { "one staked bear earns".to_string() } else { format!("{count} staked bears earn") };
    Some(format!("Based on this week, {who} about <b>{}</b> a day.", cents(usd)))
}

/// The way to a staked bear, with what is really done already. Gone once a bear is staked.
fn path(connected: bool, held: u64, staked: u64) -> String {
    if staked > 0 { return String::new() }
    let done = [connected, connected && held > 0, false];
    let now = done.iter().position(|d| !d).unwrap_or(2);
    let steps: String = ["Connect wallet", "Get a bear", "Stake it"].iter().enumerate().map(|(i, name)| {
        format!(r#"<li class="{}"{}>{name}{}</li>"#, if done[i] { "ok" } else { "" }, if i == now { r#" aria-current="step""# } else { "" }, if done[i] { "<small>Done</small>" } else if i == now { "<small>Next</small>" } else { "" })
    }).collect();
    format!(r#"<ol class="bst">{steps}</ol>"#)
}

/// What the connected wallet has, as rows with their buttons. A row only shows a button that can work now.
fn mine(st: &Value) -> String {
    let n = |k: &str| st[k].as_u64().unwrap_or(0);
    let (held, staked) = (n("bearsInWallet"), n("bearsStaked"));
    let some = |k: &str| st[k].as_str().and_then(|s| s.parse::<f64>().ok()).is_some_and(|x| x > 0.0);
    let btn = |action: &str, count: u64, label: &str, solid: bool| format!(r#"<button type="button" class="btn{}" data-a="{action}" data-n="{count}">{label}</button>"#, if solid { " go" } else { "" });
    let pair = |action: &str, n: u64, verb: &str, solid: bool| match n {
        0 => String::new(),
        1 => btn(action, 1, verb, solid),
        _ => format!("{}{}", btn(action, 1, &format!("{verb} 1"), false), btn(action, n.min(200), &if n > 200 { format!("{verb} 200") } else { format!("{verb} all") }, solid)),
    };
    let row = |value: String, name: &str, buttons: String| format!(r#"<div class="bl"><div><b>{value}</b><span>{name}</span></div>{buttons}</div>"#);
    let claimable = some("claimableBtbb");
    let mut out = path(true, held, staked);
    out.push_str(&row(group(held), "in your wallet, resting", pair("bear_stake", held, "Stake", true)));
    if let Some(usd) = st["earnings"]["last7dPerDay"]["usdPerBear"].as_f64().filter(|x| held > 0 && *x > 0.0) {
        out.push_str(&format!(r#"<p class="brs">Resting bears earn nothing. Staked, {} about <b>{}</b> a day, based on this week.</p>"#, if held == 1 { "this one would earn" } else { "these would earn" }, cents(usd * held as f64)));
    }
    out.push_str(&row(group(staked), "staked, earning", pair("bear_unstake", staked, "Unstake", false)));
    out.push_str(&row(format!("{} BTBB", whole(&st["claimableBtbb"])), "earned, ready to claim", if claimable { btn("bear_claim", 0, "Claim", held == 0) } else { String::new() }));
    if some("btbbInWallet") {
        out.push_str(&row(format!("{} BTBB", whole(&st["btbbInWallet"])), "in your wallet, 1 BTBB is 1 BTB", btn("btbb_unwrap", 0, "Change to BTB", false)));
    }
    out
}

/// `GET /nft`: the page answers at once; numbers and the wallet's bears fill in from `/nft/data`.
pub async fn page(h: HeaderMap) -> Response {
    let mut pg = Page::new("BTB Bears: mint and stake", "bears", None);
    pg.desc = Some("Mint a BTB Bear on Ethereum, stake it and earn a share of every BTBB transfer. Live price, live rewards, signed in your own wallet.");
    pg.canonical = Some("/nft");
    static J: OnceLock<String> = OnceLock::new();
    pg.extra_js = Some(J.get_or_init(|| format!("{}{JS}", super::swap_page::RUN_JS)));
    let wallet = cookie_wallet(&h).filter(|w| is_evm(w));
    let yours = match wallet {
        Some(_) => r#"<div id="bmine"><div class="bl"><div class="skel" style="height:46px"></div></div><div class="bl"><div class="skel" style="height:46px"></div></div><div class="bl"><div class="skel" style="height:46px"></div></div></div>"#.to_string(),
        None => format!(r#"<p>Connect an Ethereum wallet to see your bears and what they earned.</p>{}{}"#, path(false, 0, 0), super::swap_page::connect_button("Connect wallet")),
    };
    let body = format!(
        r#"{STYLE}<style>{}</style><div id="bears"><section class="bh"><h1>Get a bear. Put it to work.</h1><p>Mint a BTB Bear, stake it, and it earns a share of every BTBB transfer.</p></section>
<section class="bg"><div class="bc"><div class="crew" id="bnew" aria-hidden="true">{}</div><h2>Mint</h2><p>Your bear lands in your wallet on Ethereum.</p><div class="stp"><button type="button" data-d="-1" aria-label="One less">&minus;</button><input id="bcount" inputmode="numeric" autocomplete="off" maxlength="3" value="1" aria-label="How many bears, up to 200"><button type="button" data-d="1" aria-label="One more">+</button><span><em id="bcost">...</em>plus the network fee</span></div><p class="bj" id="bnote" hidden>Over 100 bears takes two confirmations in your wallet.</p><p class="bj" id="bdaily"></p><button type="button" class="btn go" id="bmint" data-a="bear_mint" data-n="1">Mint 1 bear</button><p class="brs" style="margin:12px 0 0">You pay in ETH on Ethereum. <a href="/swap?chain=ethereum&amp;to=ETH" style="color:var(--blue)">Get ETH</a></p><div class="swmsg" data-msg role="status"></div></div>
<div class="bc"><div class="crew" id="bcrew" aria-hidden="true">{}</div><h2>Your bears</h2>{yours}<p class="bw1"><b>Love one bear? Keep it in your wallet.</b> Staked bears share one pool, so unstaking can give you a different bear back.</p><div class="swmsg" data-msg role="status"></div></div></section>
<section class="be" id="bearn" hidden></section>
<section class="bf"><div><b id="bpaid">...</b><span>BTBB paid to staked bears so far</span></div><div><b id="bstaked">...</b><span>bears staked now, sharing the rewards</span></div><div><b id="bleft">...</b><span>bears left to mint</span></div></section>
<p class="bn">Every BTBB transfer pays 1%, and all of it goes to staked bears. APR is what one bear earned, at today's BTB price, against today's mint price. It changes every day, and each bear earns less when more are staked. Nothing is promised. Unstake any time, there is no lock. 1 BTBB changes back to 1 BTB.</p></div>"#,
        home_page::CUB,
        crew(1, ""),
        r#"<b class="cub off" style="--n:6"></b>"#,
    );
    ok(pg.render(&body), "no-store")
}

/// `GET /nft/data?n=`: the live numbers as text ready to show, and the connected wallet's rows.
pub async fn data(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let reply = |status: StatusCode, v: Value| (status, [("content-type", "application/json"), ("cache-control", "no-store")], v.to_string()).into_response();
    let wallet = cookie_wallet(&h).filter(|w| is_evm(w));
    let n = q(&qm, "n").parse::<u64>().unwrap_or(1).clamp(1, 200);
    // The numbers of the collection do not depend on the wallet, so any address will do when none is connected.
    let ask = wallet.clone().unwrap_or_else(|| "0x000000000000000000000000000000000000dEaD".into());
    let st = match api_uncounted(&app, "build_btb", args(&[("action", json!("bear_status")), ("wallet", json!(ask)), ("count", json!(n))])).await {
        Ok(v) => v,
        Err(e) => return reply(StatusCode::SERVICE_UNAVAILABLE, json!({ "error": e })),
    };
    // A price of zero means the chain did not answer: say nothing rather than "0 left".
    if matches!(st["mint"]["priceEth"].as_str(), None | Some("0")) {
        return reply(StatusCode::SERVICE_UNAVAILABLE, json!({ "error": "Ethereum did not answer just now. Try again in a moment." }));
    }
    let count = |k: &str| st[k].as_u64().unwrap_or(0);
    reply(StatusCode::OK, json!({
        "n": n, "cost": format!("{} ETH", st["mint"]["costEth"].as_str().unwrap_or("?")), "new": crew(n, ""),
        "left": group(st["mint"]["remaining"].as_u64().unwrap_or(0)), "staked": group(st["pool"]["totalStaked"].as_u64().unwrap_or(0)), "paid": whole(&st["pool"]["btbbPaidTotal"]),
        "earn": earn(&st["earnings"]), "daily": daily(&st["earnings"], n),
        "mine": wallet.as_ref().map(|_| mine(&st)),
        "crew": wallet.as_ref().filter(|_| count("bearsInWallet") + count("bearsStaked") > 0).map(|_| crew(count("bearsInWallet") + count("bearsStaked"), "")),
    }))
}

/// `GET /nft/build`: one action's steps for the connected wallet, dry run by the API, for the page to send to the wallet.
pub async fn build(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let fail = |m: &str| (StatusCode::BAD_REQUEST, [("content-type", "application/json"), ("cache-control", "no-store")], json!({ "error": m }).to_string()).into_response();
    let Some(wallet) = cookie_wallet(&h).filter(|w| is_evm(w)) else { return fail("Connect an Ethereum wallet first.") };
    let action = q(&qm, "action");
    let mut a = args(&[("action", json!(action)), ("wallet", json!(wallet))]);
    match action {
        "bear_mint" | "bear_stake" | "bear_unstake" => {
            let Some(n) = q(&qm, "n").parse::<u64>().ok().filter(|n| (1..=200).contains(n)) else { return fail("Choose how many bears.") };
            a.insert("count".into(), json!(n));
        }
        "bear_claim" => {}
        "btbb_unwrap" => {
            // All of it, read now, so the amount is never an old one.
            let st = api_uncounted(&app, "build_btb", args(&[("action", json!("bear_status")), ("wallet", json!(wallet))])).await.unwrap_or(Value::Null);
            let Some(x) = st["btbbInWallet"].as_str().filter(|x| *x != "0") else { return fail("No BTBB in this wallet right now.") };
            a.insert("amount".into(), json!(x));
        }
        _ => return fail("Unknown action."),
    }
    match api_uncounted(&app, "build_btb", a).await {
        Ok(r) => super::swap_page::plan_response(&app, &wallet, &r).await,
        Err(e) => fail(&e),
    }
}

const JS: &str = r##"(function(){var r=document.getElementById('bears');if(!r||r.dataset.init)return;r.dataset.init='1';
var $=function(i){return document.getElementById(i)},n=1,busy=false,seq=0,wait=0,tries=0;
var put=function(i,h){var e=$(i);if(e&&h!=null&&e._h!==h){e._h=h;e.innerHTML=h}};
function load(){var my=++seq;return fetch('/nft/data?n='+n,{credentials:'same-origin',cache:'no-store'}).then(function(x){return x.json().then(function(j){if(!x.ok)throw new Error(j.error);return j})}).then(function(d){if(my!==seq||busy)return;put('bcost',d.cost);put('bpaid',d.paid);put('bdaily',d.daily||'');if(d.earn){put('bearn',d.earn);$('bearn').hidden=false}else if(tries++<15)setTimeout(load,6000);put('bstaked',d.staked);put('bleft',d.left);put('bmine',d.mine);put('bcrew',d.crew);put('bnew',d['new'])}).catch(function(e){if(my!==seq)return;put('bcost','Try again');['bpaid','bstaked','bleft'].forEach(function(i){if(!$(i)._h)$(i).textContent='n/a'});if($('bmine')&&!$('bmine')._h)$('bmine').innerHTML='<p>'+(e&&e.message?String(e.message).replace(/[<&]/g,''):'Could not read your bears.')+'</p>'})}
load();
/* A number typed or stepped: 1 to 200. While the box is empty nothing can be minted. */
function set(v,typed){n=Math.min(200,Math.max(0,v||0));if(!typed)n=Math.max(1,n);if(!typed||v>200)$('bcount').value=n||'';var m=$('bmint');m.dataset.n=n;m.disabled=!n;m.textContent=n?'Mint '+n+(n===1?' bear':' bears'):'Enter a number';$('bnote').hidden=n<=100;clearTimeout(wait);if(n){put('bcost','...');wait=setTimeout(load,220)}}
$('bcount').addEventListener('input',function(){if(busy)return;var v=this.value.replace(/\D/g,'');if(v!==this.value)this.value=v;set(parseInt(v,10),true)});
$('bcount').addEventListener('focus',function(){this.select()});$('bcount').addEventListener('blur',function(){if(!busy&&!n)set(1)});
r.addEventListener('click',async function(e){var c=e.target.closest('.cub');if(c){c.classList.remove('hop');void c.offsetWidth;c.classList.add('hop');return}
 var s=e.target.closest('[data-d]');if(s){if(busy)return;set(n+Number(s.dataset.d));return}
 var b=e.target.closest('button[data-a]');if(!b||busy)return;
 if(!/(?:^|; )btb_wallet=0x/.test(document.cookie)){$('walletbtn').click();return}
 busy=true;var orig=b.innerHTML,done=false,msg=b.closest('.bc').querySelector('[data-msg]');
 var say=function(t,k){msg.textContent=t||'';msg.className='swmsg'+(k?' '+k:'')},lock=function(d){r.querySelectorAll('button,#bcount').forEach(function(x){x.disabled=d})},go=function(t){b.textContent=t;lock(true)};
 try{say('');go('Preparing...');var x=await fetch('/nft/build?action='+b.dataset.a+'&n='+b.dataset.n,{credentials:'same-origin',cache:'no-store'}),P=await x.json();if(!x.ok)throw new Error(P.error||'Could not build it');
  if(P.fallback){location.href=P.fallback;return}
  if(P.warnings&&P.warnings.length)say(P.warnings.join(' '));
  await window.btbRun(P,{go:go,say:say});done=true;say(b.dataset.a==='bear_mint'?'Welcome home, bear. Stake it to start earning.':'Done.','ok');fetch('/swap/done',{credentials:'same-origin'})
 }catch(err){say(err&&err.code===4001?'Cancelled in your wallet. Nothing was sent.':((err&&(err.shortMessage||err.message))||'Stopped'),'err')}
 finally{busy=false;b.innerHTML=orig;lock(false);if(done){load();setTimeout(load,4000)}}})})();"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_only_for_what_can_work() {
        let none = mine(&json!({ "bearsInWallet": 0, "bearsStaked": 0, "claimableBtbb": "0", "btbbInWallet": "0" }));
        assert!(!none.contains("<button"), "{none}");
        let one = mine(&json!({ "bearsInWallet": 1, "bearsStaked": 0, "claimableBtbb": "0", "btbbInWallet": "0" }));
        assert!(one.contains(">Stake<") && !one.contains("Unstake") && !one.contains("Claim<"));
        let all = mine(&json!({ "bearsInWallet": 3, "bearsStaked": 250, "claimableBtbb": "1234.5", "btbbInWallet": "0.5" }));
        for want in ["Stake 1", "Stake all", "Unstake 200", "1,234 BTBB", ">Claim<", "under 1 BTBB", "Change to BTB"] {
            assert!(all.contains(want), "missing {want}: {all}");
        }
        assert!(one.matches("Done").count() == 2 && one.contains(r#"aria-current="step">Stake it"#) && !all.contains("class=\"bst\""), "{one}");
        assert!(none.matches("Done").count() == 1 && !path(false, 0, 0).contains("Done"));
        let rest = mine(&json!({ "bearsInWallet": 2, "bearsStaked": 0, "earnings": { "last7dPerDay": { "usdPerBear": 0.04 } } }));
        assert!(rest.contains("these would earn about <b>$0.080</b> a day"), "{rest}");
        let week = json!({ "last7dPerDay": { "usdPerBear": 0.04 } });
        assert_eq!(daily(&week, 1).unwrap(), "Based on this week, one staked bear earns about <b>$0.040</b> a day.");
        assert_eq!(daily(&week, 5).unwrap(), "Based on this week, 5 staked bears earn about <b>$0.20</b> a day.");
        assert!(daily(&Value::Null, 1).is_none() && earn(&Value::Null).is_none());
        assert_eq!([cents(0.0053), cents(0.3), cents(0.0002), cents(12.0)], ["$0.005", "$0.30", "under $0.001", "$12.00"]);
        assert!(crew(9, "").contains("and 3 more") && group(99_989) == "99,989" && group(100) == "100");
    }
}
