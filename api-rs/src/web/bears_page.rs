//! The Bears page (`/nft`), the second view of Rewards: mint a BTB Bear, stake it, collect what it earned. Every number and every step comes from the
//! API's `build_btb`; the person signs in their own wallet on this page (`window.btbRun`).

use super::*;
use std::sync::OnceLock;

const STYLE: &str = r#"<style>

.bg{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:20px;margin-top:84px}.bc{position:relative;display:flex;flex-direction:column;padding:26px;border-radius:var(--r);background:var(--card)}.bc h2{margin:0;font-size:var(--t-title2);font-weight:600;letter-spacing:-.02em}.bc>p{margin:6px 0 0;color:var(--soft);line-height:1.5}
.crew{position:absolute;left:22px;right:18px;bottom:100%;height:72px;display:flex;align-items:flex-end;overflow:hidden;margin-bottom:-1px}.crew .cub{--w:clamp(48px,13.6vw,64px);flex:none;margin-right:-4px;margin-bottom:-4px;cursor:pointer}.crew small{color:var(--mute);margin:0 0 10px 12px;font-size:var(--t-sub);white-space:nowrap}.crew .off{opacity:.45}
/* The number on the left, one capsule with minus and plus on the right. */
.stp{display:flex;align-items:center;justify-content:space-between;gap:16px;margin:14px 0 6px}.stp label{display:flex;align-items:baseline;gap:8px;min-width:0;color:var(--mute);font-size:var(--t-title3);font-weight:600}#bcount{field-sizing:content;width:.62em;min-width:.62em!important;max-width:2.4em;height:62px!important;padding:0!important;font:inherit;font-size:56px!important;font-weight:600;letter-spacing:-.03em;font-variant-numeric:tabular-nums;color:var(--text);background:none!important;border:0!important;border-radius:0!important;box-shadow:none!important;outline:0}
.stpc{display:flex;flex:none;border-radius:999px;background:var(--fill);overflow:hidden}.stpc button{position:relative;width:54px;height:44px;padding:0;border:0;border-radius:0;background:none;color:var(--text);display:grid;place-items:center;cursor:pointer}.stpc button:active{background:var(--fill2)}.stpc button+button::before{content:"";position:absolute;left:0;top:11px;bottom:11px;border-left:1px solid var(--sep)}.stpc svg{width:20px;height:20px}.stpc button:disabled{opacity:.35}
.bln{display:flex;align-items:center;justify-content:space-between;gap:16px;min-height:50px;border-top:.5px solid var(--sep);font-size:var(--t-body)}.bln b{font-weight:600;font-variant-numeric:tabular-nums}.bln small{margin-left:6px;color:var(--mute);font-size:var(--t-foot);font-weight:400}.bln:has(>:empty){display:none}
.bc .btn{height:var(--ctl-l);font-size:var(--t-head)}.bc>.btn{margin-top:18px;width:100%}.bl{display:flex;align-items:center;gap:8px;min-height:64px;padding:10px 0;box-sizing:border-box;border-top:.5px solid var(--sep);flex-wrap:wrap}h2+#bmine{margin-top:14px}#bmine>.bl:first-child{border-top:0}.bl div{flex:1;min-width:120px}.bl div b{display:block;font-size:var(--t-title3);font-weight:600;font-variant-numeric:tabular-nums}.bl div span{color:var(--mute);font-size:var(--t-foot)}.bl .btn{height:var(--ctl);padding:0 18px;font-size:var(--t-sub)}
.bst{list-style:none;margin:12px 0 0;padding:0}.bst li{display:flex;align-items:center;gap:12px;min-height:50px;border-top:.5px solid var(--sep);font-size:var(--t-body);color:var(--mute)}.bst li:first-child{border-top:0}.bst li::before{content:"";flex:none;width:22px;height:22px;box-sizing:border-box;border:1.5px solid var(--line2);border-radius:50%}.bst li.ok{color:var(--text)}.bst li.ok::before{border:0;background:var(--green) url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 22 22' fill='none' stroke='white' stroke-width='2.2' stroke-linecap='round' stroke-linejoin='round'%3E%3Cpath d='m6.5 11.4 3 3 6-6.6'/%3E%3C/svg%3E") center/100%}.bst li[aria-current]{color:var(--text);font-weight:600}.bst li[aria-current]::before{border-color:var(--blue)}.bst small{margin-left:auto;font-weight:400;font-size:var(--t-foot);color:var(--mute)}.brs{margin:12px 0 0;color:var(--mute);font-size:var(--t-foot);line-height:1.5}.brs b{color:var(--text);font-weight:600}
.bc>.bw1{margin:auto 0 0;padding-top:14px;color:var(--mute);font-size:var(--t-foot)}.bc>.bj{margin:6px 0 0;color:var(--mute);font-size:var(--t-foot)}.bf{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));margin:20px 0 0;padding:20px 0;border-radius:var(--r);background:var(--card);text-align:center}.bf div+div{border-left:.5px solid var(--sep)}.bf b{display:block;font-size:var(--t-title2);letter-spacing:-.02em;font-weight:600;font-variant-numeric:tabular-nums}.bf span{display:block;margin-top:2px;color:var(--mute);font-size:var(--t-foot)}.bn{color:var(--mute);font-size:var(--t-sub);line-height:1.6;max-width:680px;margin:16px 0 0}.ql .un{display:contents}
@media (max-width:760px){.bg{grid-template-columns:minmax(0,1fr);gap:92px}.bc{padding:20px 18px}.bl:has(.btn+.btn) div{min-width:100%}.bl .btn+.btn,.bl .btn:has(+.btn){flex:1}}
@media (prefers-reduced-motion:reduce){.crew .cub{animation:none}}
</style>"#;

/// A whole number people can read, from the API's decimal text.
fn whole(v: &Value) -> String {
    let x = v.as_str().and_then(|s| s.parse::<f64>().ok()).or(v.as_f64()).unwrap_or(0.0);
    if x > 0.0 && x < 1.0 { "under 1".into() } else { group(x.floor() as u64) }
}

fn some(v: &Value) -> bool {
    v.as_str().and_then(|s| s.parse::<f64>().ok()).is_some_and(|x| x > 0.0)
}

/// "3 staked, 1 resting", or nothing for a wallet without bears.
fn have(held: u64, staked: u64) -> Option<String> {
    let part = |n: u64, what: &str| (n > 0).then(|| format!("{} {what}", group(n)));
    let list: Vec<String> = [part(staked, "staked"), part(held, "resting")].into_iter().flatten().collect();
    (!list.is_empty()).then(|| list.join(", "))
}

fn group(n: u64) -> String {
    let s = n.to_string();
    s.chars().enumerate().flat_map(|(i, c)| (i > 0 && (s.len() - i) % 3 == 0).then_some(',').into_iter().chain([c])).collect()
}

fn crew(n: u64, note: &str) -> String {
    // Six stand side by side on a phone; with "and more" beside them, five.
    let show = if n > 6 { 5 } else { n };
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

/// The yearly rate, and behind "Show more" what it is made of: earned in the last 24 hours against today's mint price.
fn earn(e: &Value) -> Option<String> {
    let n = |a: &str, b: &str| e[a][b].as_f64();
    let line = |k: &str, small: &str, v: String, sub: String| format!(r#"<div><span><b>{k}</b><small>{small}</small></span><span class="r"><b>{v}</b><small>{sub}</small></span></div>"#);
    Some(format!(
        "{}{}{}{}",
        line("APR this week", "", format!("{}%", n("last7dPerDay", "aprPct")?), String::new()),
        line("One bear, last 24 hours", "", cents(n("last24h", "usdPerBear")?), format!("{} BTBB", whole(&e["last24h"]["btbbPerBear"]))),
        line("One bear, since the start", "If staked all along", cents(n("waitingPerStakedBear", "usd")?), format!("{} BTBB", whole(&e["waitingPerStakedBear"]["btbb"]))),
        line("Mint price in dollars", "", format!("${:.2}", e["bearCostUsd"].as_f64()?), format!("{} ETH", esc(e["bearCostEth"].as_str()?))),
    ))
}

/// What the chosen number of bears earns a day once staked, at this week's real rate per bear. The rate stays the same for any number.
fn daily(e: &Value, count: u64) -> Option<String> {
    let usd = e["last7dPerDay"]["usdPerBear"].as_f64()? * count as f64;
    Some(format!("<b>about {} a day</b>", cents(usd)))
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
    let btn = |action: &str, count: u64, label: &str, solid: bool| format!(r#"<button type="button" class="btn{}" data-a="{action}" data-n="{count}">{label}</button>"#, if solid { " go" } else { "" });
    let pair = |action: &str, n: u64, verb: &str, solid: bool| match n {
        0 => String::new(),
        1 => btn(action, 1, verb, solid),
        _ => format!("{}{}", btn(action, 1, &format!("{verb} 1"), false), btn(action, n.min(200), &if n > 200 { format!("{verb} 200") } else { format!("{verb} all") }, solid)),
    };
    let row = |value: String, name: &str, buttons: String| format!(r#"<div class="bl"><div><b>{value}</b><span>{name}</span></div>{buttons}</div>"#);
    let claimable = some(&st["claimableBtbb"]);
    let mut out = path(true, held, staked);
    if held > 0 { out.push_str(&row(group(held), "resting in your wallet", pair("bear_stake", held, "Stake", true))); }
    if let Some(usd) = st["earnings"]["last7dPerDay"]["usdPerBear"].as_f64().filter(|x| held > 0 && *x > 0.0) {
        out.push_str(&format!(r#"<p class="brs">Resting bears earn nothing. Staked: about <b>{}</b> a day.</p>"#, cents(usd * held as f64)));
    }
    if staked > 0 { out.push_str(&row(group(staked), "staked, earning", pair("bear_unstake", staked, "Unstake", false))); }
    if staked > 0 || claimable { out.push_str(&row(format!("{} BTBB", whole(&st["claimableBtbb"])), "ready to claim", if claimable { btn("bear_claim", 0, "Claim", held == 0) } else { String::new() })); }
    if some(&st["btbbInWallet"]) {
        out.push_str(&row(format!("{} BTBB", whole(&st["btbbInWallet"])), "in your wallet, worth 1 BTB each", btn("btbb_unwrap", 0, "Change to BTB", false)));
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
        None => format!("{}{}", path(false, 0, 0), super::swap_page::connect_button("Connect wallet")),
    };
    let body = format!(
        r#"{STYLE}<style>{}</style><div id="bears"><h1 class="sr">Bears</h1>
<section class="bg"><div class="bc"><div class="crew" id="bnew" aria-hidden="true">{}</div><h2>Mint</h2><div class="stp"><label><input id="bcount" inputmode="numeric" autocomplete="off" maxlength="3" value="1" aria-label="How many bears, up to 200"><span id="bword">bear</span></label><div class="stpc"><button type="button" data-d="-1" id="bless" aria-label="One less" disabled><svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M4.5 10h11"/></svg></button><button type="button" data-d="1" aria-label="One more"><svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M4.5 10h11M10 4.5v11"/></svg></button></div></div><div class="bln"><span>Price</span><b><span id="bcost">...</span><small>and the network fee</small></b></div><div class="bln"><span>Staked, it earns</span><span id="bdaily"></span></div><p class="bj" id="bnote" hidden>Over 100 bears takes two confirmations in your wallet.</p><button type="button" class="btn go" id="bmint" data-a="bear_mint" data-n="1">Mint 1 bear</button><p class="brs" style="text-align:center">You pay with ETH on Ethereum. <a href="/swap?chain=ethereum&amp;to=ETH" style="color:var(--blue)">Get ETH</a></p><div class="swmsg" data-msg role="status"></div></div>
<div class="bc"><div class="crew" id="bcrew" aria-hidden="true">{}</div><h2>Your bears</h2>{yours}<p class="bw1">Unstaking can give you a different bear. Keep a favorite in your wallet.</p><div class="swmsg" data-msg role="status"></div></div></section>
<section class="bf"><div><b id="bapr">...</b><span>APR, 24 hours</span></div><div><b id="bstaked">...</b><span>bears staked</span></div><div><b id="bleft">...</b><span>bears left</span></div></section>
<details class="more"><summary>Show more</summary><div class="ql"><div id="bearn" class="un"></div><div><span><b>Paid to staked bears</b><small>Since the start</small></span><span class="r"><b id="bpaid">...</b><small>BTBB</small></span></div></div><p class="bn">Each BTBB transfer pays 1% to staked bears. APR compares what a bear earned with the mint price today, at the BTB price of now. It changes every day, and more staked bears means less for each. Nothing is promised. No lock: unstake any time. 1 BTBB is 1 BTB.</p></details></div>"#,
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
        "apr": st["earnings"]["last24h"]["aprPct"].as_f64().map(|x| format!("{x}%")), "earn": earn(&st["earnings"]), "daily": daily(&st["earnings"], n),
        "mine": wallet.as_ref().map(|_| mine(&st)),
        // Two short lines for the Rewards page: the bears of this wallet, and what they have ready.
        "have": wallet.as_ref().and_then(|_| have(count("bearsInWallet"), count("bearsStaked"))),
        "collect": wallet.as_ref().filter(|_| some(&st["claimableBtbb"])).map(|_| format!("{} BTBB", whole(&st["claimableBtbb"]))),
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
function load(){var my=++seq;return fetch('/nft/data?n='+n,{credentials:'same-origin',cache:'no-store'}).then(function(x){return x.json().then(function(j){if(!x.ok)throw new Error(j.error);return j})}).then(function(d){if(my!==seq||busy)return;put('bcost',d.cost);put('bpaid',d.paid);put('bdaily',d.daily||'');put('bapr',d.apr);if(d.earn)put('bearn',d.earn);else if(tries++<15)setTimeout(load,6000);else if(!$('bapr')._h)$('bapr').textContent='Not known';put('bstaked',d.staked);put('bleft',d.left);put('bmine',d.mine);put('bcrew',d.crew);put('bnew',d['new'])}).catch(function(e){if(my!==seq)return;put('bcost','Try again');['bapr','bpaid','bstaked','bleft'].forEach(function(i){if(!$(i)._h)$(i).textContent='Not known'});if($('bmine')&&!$('bmine')._h)$('bmine').innerHTML='<p>'+(e&&e.message?String(e.message).replace(/[<&]/g,''):'Could not read your bears.')+'</p>'})}
load();
/* A number typed or stepped: 1 to 200. While the box is empty nothing can be minted. */
function set(v,typed){n=Math.min(200,Math.max(0,v||0));if(!typed)n=Math.max(1,n);if(!typed||v>200)$('bcount').value=n||'';var m=$('bmint');m.dataset.n=n;m.disabled=!n;m.textContent=n?'Mint '+n+(n===1?' bear':' bears'):'Enter a number';$('bnote').hidden=n<=100;$('bword').textContent=n===1?'bear':'bears';$('bless').disabled=n<2;clearTimeout(wait);if(n){put('bcost','...');wait=setTimeout(load,220)}}
$('bcount').addEventListener('input',function(){if(busy)return;var v=this.value.replace(/\D/g,'');if(v!==this.value)this.value=v;set(parseInt(v,10),true)});
$('bcount').addEventListener('focus',function(){this.select()});$('bcount').addEventListener('blur',function(){if(!busy&&!n)set(1)});
r.addEventListener('click',async function(e){var c=e.target.closest('.cub');if(c){c.classList.remove('hop');void c.offsetWidth;c.classList.add('hop');return}
 var s=e.target.closest('[data-d]');if(s){if(busy)return;set(n+Number(s.dataset.d));return}
 var b=e.target.closest('button[data-a]');if(!b||busy)return;
 if(!/(?:^|; )btb_wallet=0x/.test(document.cookie)){$('walletbtn').click();return}
 busy=true;var orig=b.innerHTML,done=false,msg=b.closest('.bc').querySelector('[data-msg]');
 var say=function(t,k){msg.textContent=t||'';msg.className='swmsg'+(k?' '+k:'')},lock=function(d){r.querySelectorAll('button,#bcount').forEach(function(x){x.disabled=d||x.id==='bless'&&n<2})},go=function(t){b.textContent=t;lock(true)};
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
        assert!(rest.contains("Staked: about <b>$0.080</b> a day"), "{rest}");
        let week = json!({ "last7dPerDay": { "usdPerBear": 0.04 } });
        assert_eq!(daily(&week, 1).unwrap(), "<b>about $0.040 a day</b>");
        assert_eq!(daily(&week, 5).unwrap(), "<b>about $0.20 a day</b>");
        assert!(daily(&Value::Null, 1).is_none() && earn(&Value::Null).is_none());
        assert_eq!([cents(0.0053), cents(0.3), cents(0.0002), cents(12.0)], ["$0.005", "$0.30", "under $0.001", "$12.00"]);
        assert_eq!([have(0, 0), have(1, 0), have(1, 3)], [None, Some("1 resting".into()), Some("3 staked, 1 resting".into())]);
        assert!(crew(9, "").contains("and 4 more") && group(99_989) == "99,989" && group(100) == "100");
    }
}
