//! The Rewards page (`/mine`): what you can collect or do today. First what is yours on Friday and the daily check in,
//! then your XP, your bears (`/nft`) and invites, and the past behind one button. Every number comes from the
//! `btb_rewards` tool; the bears' line comes from `build_btb` through `/nft/data`. Under it the messages auto management
//! wrote to the owner (src/inbox.rs), once they are signed in.

use super::*;

/// 1234567.8 -> "1,234,568".
pub(super) fn big(v: f64) -> String {
    let d = (v.round().max(0.0) as u64).to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A pot of nothing means the chain did not answer: then it is not known, never zero.
fn btb(v: &Value) -> Option<f64> {
    Some(num(v)).filter(|x| *x > 0.0)
}

fn num(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str().and_then(|x| x.parse().ok())).unwrap_or(0.0)
}

/// 53.2 hours -> "2d 5h"; 5.5 -> "5h 30m"; under an hour -> "12m".
pub(super) fn countdown(hours: f64) -> String {
    let m = (hours * 60.0).round().max(0.0) as u64;
    let (d, h, mm) = (m / 1440, (m % 1440) / 60, m % 60);
    if d > 0 { format!("{d}d {h}h") } else if h > 0 { format!("{h}h {mm}m") } else { format!("{mm}m") }
}

/// `/mine`: the page answers at once; the numbers fill in.
pub async fn mine() -> Response {
    let mut pg = Page::new("BTB Rewards: Hold BTB, Earn BTB Every Friday", "mine", None);
    pg.desc = Some("BTB shared every Friday with the people who hold BTB and use the app. See your share, check in daily, and collect what your BTB Bears earned.");
    pg.tools.push("btb_rewards");
    static J: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    pg.extra_js = Some(J.get_or_init(|| format!("{}{JS}", super::auto_page::SIGN_JS)));
    let body = format!(
        r#"<style>{}{MINE_CSS}</style>{CHECKIN_JS}<h1 class="sr">Rewards</h1><div id="qf" data-u="/mine/data"><div class="ld"><div class="skel" style="height:108px"></div></div><div class="skel" style="height:210px"></div></div><div id="rwmsg"></div><div class="rwqa">{}</div>"#,
        home_page::CUB,
        ui::answers("About Rewards", &answers::rewards())
    );
    ok(pg.render(&body), "no-store")
}

/// The answer stands alone in the middle, the way a wallet shows a balance; everything else is a quiet group under it.
const MINE_CSS: &str = "#qf .ld:not(.owed){display:flex;flex-direction:column;gap:0;margin:0;padding:clamp(10px,3vh,24px) 0 16px;border:0;background:none;text-align:center}#qf .ld .k{font-size:var(--t-body);color:var(--mute)}#qf .ld .n{font-size:clamp(44px,8vw,76px);margin:8px 0}#qf .ld .n small{margin-left:.22em;font-size:.42em;font-weight:600;letter-spacing:-.01em;color:var(--mute)}#qf .ld:not(.owed) .do{width:100%;max-width:340px;margin-top:22px}#qf .ld:not(.owed) .do:has(#ckmsg){min-height:80px;align-content:start}#qf .ld .do .btn{border-radius:999px}#qf .ld.owed{border:0;border-radius:var(--r);margin:16px 0 0;padding:16px 18px;grid-template-columns:minmax(0,1fr) auto}#qf .ld.owed .do{min-width:0}#qf .ld.owed .btn{height:var(--ctl);padding:0 20px;font-size:var(--t-sub)}#qf,#rwmsg,.rwqa{max-width:720px;margin-left:auto;margin-right:auto}:is(#qf,#rwmsg) h2{margin:16px 0 6px;padding:0 18px;font-size:var(--t-foot);font-weight:400;color:var(--mute);letter-spacing:0}#qf .ql+.ql{margin-top:14px}#qf .ql .cub{margin:0 -4px 0 -2px}";

/// Fills the page, the messages, then the line about the visitor's bears, which reads Ethereum and may take a moment.
const JS: &str = r#"(function(){var el=document.getElementById('qf');if(!el)return;var get=function(u){return fetch(u,{credentials:'same-origin',cache:'no-store'})};
var ms=document.getElementById('rwmsg'),post=function(u,b){return fetch(u,{method:'POST',credentials:'same-origin',headers:{'content-type':'application/json'},body:JSON.stringify(b)}).then(function(r){if(!r.ok)throw new Error('Could not sign in. Try again.');return r.json()})};
var msgs=function(){return get('/mine/messages').then(function(r){return r.ok?r.text():''}).then(function(h){ms.innerHTML=h;var n=ms.querySelector('[data-new]');if(n)post('/api/v1/inbox/read',{upTo:+n.dataset.new}).catch(function(){})}).catch(function(){})};msgs();
ms.onclick=function(e){var b=e.target.closest('[data-signin]');if(!b||b.disabled)return;var was=b.textContent;b.disabled=true;b.textContent='Sign in wallet';window.btbSignIn(function(x,c,l){if(x&&window.toast)window.toast(x)}).then(msgs).catch(function(x){b.disabled=false;b.textContent=was;window.toast&&window.toast(x.code===4001?'Sign in cancelled.':(x.message||'Could not sign in. Try again.'),'err')})};
document.addEventListener('btb:checkedin',function(e){e.preventDefault();get(el.dataset.u).then(function(r){return r.ok?r.text():''}).then(function(h){var t=document.createElement('template');t.innerHTML=h;var n=t.content;if(!n.querySelector('.ld'))return;var a=el.querySelector('#rwbears'),b=n.querySelector('#rwbears'),d=n.querySelector('details');if(a&&b)b.replaceWith(a);if(d&&el.querySelector('details[open]'))d.open=true;el.replaceChildren(n)}).catch(function(){})});
get(el.dataset.u).then(function(r){return r.text()}).then(function(h){el.innerHTML=h;if(!document.getElementById('rwbears')||!/(?:^|; )btb_wallet=0x/.test(document.cookie))return;return get('/nft/data').then(function(r){return r.ok?r.json():null}).then(function(d){var a=document.getElementById('rwbears');if(!a||!d||!d.have)return;a.querySelector('small').textContent=d.have;if(d.collect){a.querySelector('.r').innerHTML='<b></b><small>Ready to collect</small>';a.querySelector('.r b').textContent=d.collect}})}).catch(function(){if(el.querySelector('.skel'))el.innerHTML='<p>Could not read the rewards. Try again.</p>'})})();"#;

static CACHE: std::sync::LazyLock<std::sync::RwLock<HashMap<String, (std::time::Instant, String)>>> =
    std::sync::LazyLock::new(|| std::sync::RwLock::new(HashMap::new()));

/// The check-in button: a random id this browser keeps and a hash of a few browser traits go with it (the same as the
/// old site sent, so one person's wallets still match up); the server adds a salted hash of the IP. Nothing to sign.
pub(super) const CHECKIN_JS: &str = r#"<script>(function(){
var q=new URLSearchParams(location.search).get('ref');if(q&&/^[0-9a-fA-F]{8}$/.test(q)){try{localStorage.setItem('btb:ref',q)}catch(_){}}
function dev(){try{var d=localStorage.getItem('btb:device');if(d&&/^[A-Za-z0-9-]{8,64}$/.test(d))return d;d=crypto.randomUUID();localStorage.setItem('btb:device',d);return d}catch(_){return crypto.randomUUID()}}
async function fp(){var n=navigator;var t=[n.userAgent,n.language,(n.languages||[]).join(','),Intl.DateTimeFormat().resolvedOptions().timeZone,screen.width+'x'+screen.height+'x'+screen.colorDepth,String(window.devicePixelRatio),String(n.hardwareConcurrency??''),String(n.deviceMemory??''),n.platform].join('|');var h=await crypto.subtle.digest('SHA-256',new TextEncoder().encode(t));return Array.from(new Uint8Array(h)).map(function(b){return b.toString(16).padStart(2,'0')}).join('').slice(0,32)}
document.addEventListener('click',async function(e){var b=e.target.closest('[data-checkin]');if(!b||b.disabled)return;b.disabled=true;var out=document.getElementById('ckmsg');b.textContent='Checking in...';
var f;try{f=await fp()}catch(_){}var ref;try{ref=localStorage.getItem('btb:ref')||undefined}catch(_){}
try{var r=await fetch('/mine/checkin',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({deviceId:dev(),fpHash:f,ref:ref})});var j=await r.json().catch(function(){return{}});
if(!r.ok){b.disabled=false;b.textContent='Check in';if(out)out.textContent=j.error||'Could not check in. Try again.';return}
var m=j.alreadyCheckedIn?'Already checked in today.':('Day '+j.newStreak+' in a row.'+(j.holdBonus>0?' Your BTB counted today.':'')+(j.needsLp?' With $1 or more in a pool, the check in adds to your share too.':''));
b.textContent='Checked in';if(out)out.textContent=m;// The page redraws its own part in place; one that does not know how is loaded again.
setTimeout(function(){if(document.dispatchEvent(new CustomEvent('btb:checkedin',{cancelable:true})))location.reload()},1600)}catch(_){b.disabled=false;b.textContent='Check in';if(out)out.textContent='Could not check in. Try again.'}})})();</script>"#;

/// `POST /mine/checkin`: the connected wallet (cookie) checks in. Convex, while the old site still runs, forwards its
/// check-ins here with the shared secret and the visitor's IP.
pub async fn checkin(State(app): State<App>, h: HeaderMap, body: axum::body::Bytes) -> Response {
    let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let hv = |k: &str| h.get(k).and_then(|x| x.to_str().ok()).map(|s| s.split(',').next().unwrap_or("").trim().to_string()).filter(|s| !s.is_empty());
    let forwarded = crate::rewards::secret_ok(hv("x-btb-forward").as_deref());
    let (wallet, ip) = if forwarded {
        (v["walletAddress"].as_str().map(str::to_lowercase), hv("x-client-ip").unwrap_or_default())
    } else {
        (cookie_wallet(&h), hv("cf-connecting-ip").or_else(|| hv("x-forwarded-for")).or_else(|| hv("x-real-ip")).unwrap_or_default())
    };
    let Some(wallet) = wallet.filter(|w| is_evm(w)) else {
        return (StatusCode::BAD_REQUEST, axum::Json(json!({ "error": "Connect an EVM wallet first." }))).into_response();
    };
    let signal = crate::rewards::Signal { ip, device_id: crate::rewards::clean_id(v["deviceId"].as_str()), fp_hash: crate::rewards::clean_id(v["fpHash"].as_str()) };
    match crate::rewards::check_in(&app, &wallet, signal, v["ref"].as_str()).await {
        Ok(r) => {
            if let Ok(mut g) = CACHE.write() {
                g.remove(&wallet.to_lowercase());
                g.remove(&wallet);
            }
            axum::Json(r).into_response()
        }
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, axum::Json(json!({ "error": e }))).into_response(),
    }
}

/// `/mine/data`: the page body as a fragment.
pub async fn mine_data(State(app): State<App>, h: HeaderMap) -> Response {
    let wallet = cookie_wallet(&h).filter(|w| is_evm(w));
    let ck = wallet.clone().unwrap_or_else(|| "anon".into());
    if let Some(hit) = CACHE.read().ok().and_then(|g| g.get(&ck).filter(|(t, _)| t.elapsed().as_secs() < 60).map(|(_, h)| h.clone())) {
        return super::swap_page::fragment(hit);
    }
    let a = match &wallet { Some(w) => args(&[("wallet", json!(w))]), None => Map::new() };
    match api(&app, "btb_rewards", a).await {
        Ok(r) => {
            let html = render(&r, wallet.is_some());
            if let Ok(mut g) = CACHE.write() {
                if g.len() > 256 {
                    g.retain(|_, (t, _)| t.elapsed().as_secs() < 60);
                }
                g.insert(ck, (std::time::Instant::now(), html.clone()));
            }
            super::swap_page::fragment(html)
        }
        Err(e) => super::swap_page::fragment(note(&e, true)),
    }
}

/// `/mine/messages`: what auto management wrote to the connected wallet, as a fragment. Only its signed in owner reads
/// them; a wallet that has some is asked to sign in, every other one sees nothing here.
pub async fn mine_messages(h: HeaderMap) -> Response {
    let Some(w) = cookie_wallet(&h).filter(|w| is_evm(w)).map(|w| w.to_lowercase()) else { return super::swap_page::fragment(String::new()) };
    super::swap_page::fragment(if crate::accounts::session_wallet(&h).is_some_and(|s| s.eq_ignore_ascii_case(&w)) {
        crate::inbox::messages_of(&w).await.map(|v| messages(&v)).unwrap_or_default()
    } else if crate::inbox::has_messages(&w).await {
        format!(r#"<h2>Messages</h2><div class="ql"><div><span><b>About your managed positions</b><small>Sign in to read them. It is free</small></span><span class="r"><button type="button" class="btn" data-signin="{w}">Sign in</button></span></div></div>"#)
    } else {
        String::new()
    })
}

/// The newest five, the rest behind one button. `data-new` is the time up to which they are marked as read.
fn messages(v: &Value) -> String {
    let all: Vec<&Value> = v["messages"].as_array().into_iter().flatten().collect();
    let Some(newest) = all.first() else { return String::new() };
    let rows = |l: &[&Value]| l.iter().map(|m| row(&esc(m["title"].as_str().unwrap_or(s(m, "label"))), &esc(s(m, "message")), if m["read"] == true { "" } else { "New" }, &nice_day(s(m, "at")))).collect::<String>();
    let (top, more) = all.split_at(all.len().min(5));
    let mark = if v["unread"].as_i64() > Some(0) { format!(r#" data-new="{}""#, newest["atMs"]) } else { String::new() };
    let more = if more.is_empty() { String::new() } else { format!(r#"<details class="more"><summary>Show more messages</summary><div class="ql">{}</div></details>"#, rows(more)) };
    format!(r#"<h2>Messages</h2><div class="ql"{mark}>{}</div>{more}"#, rows(top))
}

/// One line of a quiet list: a name with a small line under it, a value with a small line under it.
fn row(name: &str, under: &str, value: &str, sub: &str) -> String {
    let small = |t: &str| if t.is_empty() { String::new() } else { format!("<small>{t}</small>") };
    format!(r#"<div><span><b>{name}</b>{}</span><span class="r"><b>{value}</b>{}</span></div>"#, small(under), small(sub))
}

fn render(r: &Value, has_wallet: bool) -> String {
    let w = Some(&r["wallet"]).filter(|w| has_wallet && w.is_object());
    let known = |v: &Value| btb(v).map_or("Not known now".to_string(), |x| format!("{} BTB", big(x)));
    let when = r["hoursLeft"].as_f64().map(|h| format!("in {}", countdown(h))).unwrap_or_default();
    let go = |first: &mut bool| if std::mem::take(first) { "btn go" } else { "btn" };
    let mut first = true;
    let mut h = String::new();

    // What is waiting comes before everything else.
    if let Some(claim) = w.and_then(|w| btb(&w["toClaimBtb"])) {
        h.push_str(&format!(r#"<section class="ld owed"><div><div class="k">Yours from past weeks</div><div class="v">{} BTB</div></div><div class="do"><a class="{}" href="https://btb.finance/dashboard" target="_blank" rel="noopener">Claim</a></div></section>"#, big(claim), go(&mut first)));
    }
    let (title, amount, under, action) = match w {
        Some(w) => {
            let check = if w.get("checkedInToday").is_none() {
                String::new()
            } else if w["checkedInToday"] == true {
                format!(r#"<b>Checked in today</b><p id="ckmsg">Day {} in a row. Come back tomorrow.</p>"#, big(num(&w["streak"])))
            } else {
                let streak = num(&w["streak"]);
                format!(r#"<button class="{}" data-checkin>Check in</button><p id="ckmsg">{}</p>"#, go(&mut first), if streak > 0.0 { format!("Day {} in a row", big(streak + 1.0)) } else { "Raises your share, more every day".into() })
            };
            // Without XP the share is a real zero; without a pot it is not known.
            let mine = if btb(&r["potBtb"]).is_none() { "Not known now".into() } else { format!("{} BTB", big(num(&w["estimatedBtb"]))) };
            ("Yours this Friday, so far", mine, when.clone(), check)
        }
        None if has_wallet => ("Shared this Friday", known(&r["potBtb"]), when.clone(), "<p>Could not read your share. Try again.</p>".into()),
        None => ("Shared this Friday", known(&r["potBtb"]), when.clone(), super::swap_page::connect_button("Connect wallet")),
    };
    h.push_str(&format!(r#"<section class="ld"><div><div class="k">{title}</div><div class="n">{}</div><p>{under}</p></div>{}</section>"#, amount.strip_suffix(" BTB").map_or(amount.clone(), |n| format!("{n}<small>BTB</small>")), if action.is_empty() { String::new() } else { format!(r#"<div class="do">{action}</div>"#) }));

    let most = |v: &Value| v.as_f64().unwrap_or(crate::rewards::HOLD_COUNTS_TO);
    h.push_str(r#"<div class="ql">"#);
    if let Some(w) = w {
        let held = w["holding"]["btb"].as_f64();
        let most = most(&w["holding"]["countsUpToBtb"]);
        let more = if held.is_some_and(|b| b >= most) { format!("The most that counts is {}", big(most)) } else { "Hold more, get more".into() };
        h.push_str(&row("BTB you hold", "On Ethereum. Counts each day you check in, from your second day in a row", &held.map_or("Not known now".to_string(), |b| format!("{} BTB", big(b.floor()))), &more));
        if let Some(x) = w["holding"]["xpPerDay"].as_f64() {
            let week = num(&w["holding"]["xpThisWeek"]);
            h.push_str(&row("XP from holding", "1 XP a day for each 100 BTB", &format!("{} XP a day", big(x)), &if week > 0.0 { format!("{} earned this week", big(week)) } else { "none earned yet this week".into() }));
        }
        h.push_str(&row("Your share", "Swaps, bridges and check ins raise it too", &format!("{}%", plain_pct(num(&w["sharePct"]))), "of this Friday"));
        if let Some(b) = w["balance"]["btb"].as_f64() {
            let keep = if b <= 0.0 { "Small shares add up here" } else if w["balance"]["activeThisWeek"] == true { "Kept, you were active this week" } else { "Check in this week to keep it" };
            h.push_str(&row("Your balance", keep, &format!("{} BTB", big(b.floor())), &format!("sent at {}", big(num(&w["balance"]["sentAtBtb"])))));
        }
        h.push_str(&row("Shared this Friday", "", &known(&r["potBtb"]), ""));
    } else {
        h.push_str(&row("Hold BTB", "On Ethereum. Counts each day you check in, from your second day in a row", "1 XP per 100 BTB", &format!("a day, up to {} XP", big(most(&Value::Null) / 100.0))));
        h.push_str(&row("Check in daily", "With $1 or more in a pool", "Raises your share", "more each day"));
        h.push_str(&row("Swap or bridge", "", "Raises your share", &format!("up to {} a day", crate::rewards::TX_XP_DAILY_CAP)));
    }
    h.push_str(r#"</div><div class="ql"><a href="/nft" id="rwbears"><b class="cub" style="--n:1;--w:40px" aria-hidden="true"></b><span><b>Bears</b><small>Mint one, stake it, earn BTB</small></span><span class="r"></span></a>"#);
    if let Some(link) = w.and_then(|w| w["inviteLink"].as_str()) {
        h.push_str(&format!(r#"<div><span><b>Invite friends</b><small>When they earn, your share grows too</small><small class="mono" id="rwlink">{}</small></span><span class="r"><button type="button" class="btn" data-copy="rwlink">Copy link</button></span></div>"#, esc(link)));
    }
    h.push_str("</div>");

    // The past, behind one button.
    let mut past = String::new();
    let mut list = |title: &str, rows: String| if !rows.is_empty() { past.push_str(&format!(r#"<h2>{title}</h2><div class="ql">{rows}</div>"#)) };
    let rows = |v: &Value, f: &dyn Fn(&Value) -> String| v.as_array().into_iter().flatten().map(f).collect::<String>();
    if let Some(w) = w {
        list("Sent to you", rows(&w["payouts"], &|p| {
            let state = match p["tx"].as_str() {
                Some(tx) => format!(r#"<a href="{}" target="_blank" rel="noopener">{}</a>"#, esc(tx), esc(s(p, "state"))),
                None => esc(s(p, "state")),
            };
            row(&nice_day(s(p, "weekEnded")), &state, &known(&p["btb"]), "")
        }));
        // The reason carries its points in brackets; what stays is what was done, and whether the BTB counted.
        list("What raised your share", rows(&w["recentXp"], &|x| {
            let (did, extra) = s(x, "reason").split_once(" (").unwrap_or((s(x, "reason"), ""));
            row(&esc(did), &nice_day(s(x, "at")), if extra.contains("holding BTB") { "Your BTB counted" } else { "" }, "")
        }));
    }
    list("Past weeks", rows(&r["pastWeeks"], &|w| {
        let n = |k: &str, what: &str| w[k].as_f64().map(|x| format!("{} {what}", big(x))).unwrap_or_default();
        row(&nice_day(s(w, "weekEnded")), &n("wallets", "wallets"), &known(&w["potBtb"]), "")
    }));
    if !past.is_empty() {
        h.push_str(&format!(r#"<details class="more"><summary>Show more</summary>{past}</details>"#));
    }
    h
}

/// "2026-12-25" or a full time -> "25 Dec"; anything else as it is.
fn nice_day(iso: &str) -> String {
    iso.get(..10).and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()).map(|d| d.format("%-d %b").to_string()).unwrap_or_else(|| esc(iso))
}

/// 0.27 -> "0.27", 12 -> "12".
fn plain_pct(x: f64) -> String {
    let t = format!("{x:.2}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_short_and_safe() {
        let m = |i: i64, read: bool, title: Value| json!({ "title": title, "label": "A / B", "message": format!("<b>{i}</b>"), "at": "2026-12-25T10:00:00Z", "atMs": i, "read": read });
        let v = json!({ "unread": 1, "messages": (0..7).map(|i| m(100 - i, i > 0, if i == 0 { json!("Rebalanced") } else { Value::Null })).collect::<Vec<_>>() });
        let h = messages(&v);
        assert!(h.contains(r#"data-new="100""#) && h.contains("<b>Rebalanced</b>") && h.contains("<b>A / B</b>") && h.contains("25 Dec") && h.contains("&lt;b&gt;100"), "{h}");
        assert_eq!((h.matches(">New<").count(), h.split("<details").next().unwrap().matches("25 Dec").count(), h.matches("25 Dec").count()), (1, 5, 7));
        assert!(!messages(&json!({ "unread": 0, "messages": [m(1, true, Value::Null)] })).contains("data-new"));
        assert_eq!(messages(&json!({ "messages": [] })), "");
    }

    #[test]
    fn numbers_and_page() {
        assert_eq!(big(1234567.8), "1,234,568");
        assert_eq!(countdown(53.2), "2d 5h");
        assert_eq!(countdown(5.5), "5h 30m");
        assert_eq!(countdown(0.2), "12m");
        assert_eq!(plain_pct(0.27), "0.27");
        assert_eq!(plain_pct(12.0), "12");
        let r = json!({ "potBtb": "250000.5", "potUsd": 123.45, "hoursLeft": 30.0, "pastWeeks": [{ "weekEnded": "2026-11-25", "potBtb": "100000", "wallets": 24, "totalXp": 5000 }],
            "wallet": { "holding": { "btb": 120000.7, "xpPerDay": 1200, "xpThisWeek": 3600, "countsUpToBtb": 1000000 }, "recentXp": [{ "reason": "Daily check-in, day 3 (+1200 for holding BTB)", "at": "2026-12-24T09:00:00Z", "xp": 1214 }], "referralXp": 40, "inviteLink": "https://btb.finance/mine?ref=ab12cd34", "xpThisWeek": 800, "allXpThisWeek": 5000, "sharePct": 16, "estimatedBtb": 40000, "estimatedUsd": 19.2, "toClaimBtb": null, "claimable": [] } });
        let with = render(&r, true);
        for want in ["in 1d 6h", "250,001 BTB", "BTB you hold", "120,000 BTB", "Hold more, get more", ">16%<", "40,000<small>BTB</small>", "Past weeks", "25 Nov", "24 wallets", r#"href="/nft""#] {
            assert!(with.contains(want), "missing {want}: {with}");
        }
        // Without the check in facts there is no button; with them there is, once, until the day is done.
        assert!(!with.contains("Claim") && !with.contains("data-checkin"));
        let mut day = r.clone();
        day["wallet"]["checkedInToday"] = json!(false);
        day["wallet"]["streak"] = json!(3);
        day["wallet"]["nextCheckInXp"] = json!(16);
        let open = render(&day, true);
        assert!(open.contains(r#"class="btn go" data-checkin"#) && open.contains(r#"id="ckmsg">Day 4 in a row"#), "{open}");
        day["wallet"]["checkedInToday"] = json!(true);
        let done = render(&day, true);
        assert!(done.contains("Checked in today") && done.contains("Day 3 in a row. Come back tomorrow.") && !done.contains("data-checkin"));
        let mut owed = r.clone();
        owed["wallet"]["claimable"] = json!([{ "amountRaw": "664941101206355450569159", "epochId": 1 }]);
        owed["wallet"]["toClaimBtb"] = json!("664941.101206355450569159");
        let owed = render(&owed, true);
        assert!(owed.contains("664,941 BTB") && owed.contains(">Claim<") && !owed.contains("amountRaw"), "{owed}");
        assert_eq!(owed.matches("btn go").count(), 1);
        let without = render(&r, false);
        assert!(without.contains("Connect wallet") && !without.contains("BTB you hold"));
        assert!(with.contains("1,200 XP a day") && with.contains("3,600 earned this week") && without.contains("1 XP per 100 BTB"));
        // The user wants no dollars of BTB on this page, and only the XP that holding earns (2027-01-01).
        for page in [&with, &open, &done, &owed, &without] {
            assert!(!page.contains("XP this week") && !page.contains("of all XP") && !page.contains("5,000 XP") && !page.contains("$123") && !page.contains("$19") && !page.contains("1200"), "{page}");
        }
        assert!(with.contains("Your BTB counted") && with.contains("Daily check-in, day 3<"));
        let mut unread = r.clone();
        unread["wallet"]["holding"]["btb"] = Value::Null;
        assert!(render(&unread, true).contains("Not known now"));
        // Nothing read is said, not shown as zero.
        let dark = render(&json!({ "potBtb": "0", "wallet": null }), true);
        assert!(dark.contains("Not known now") && dark.contains("Could not read your share") && !dark.contains(">0 BTB") && !dark.contains(">0<small>"), "{dark}");
        if let Ok(to) = std::env::var("BTB_PREVIEW") {
            day["wallet"]["checkedInToday"] = json!(false);
            day["wallet"]["inviteLink"] = json!("https://btb.finance/mine?ref=ab12cd34");
            day["wallet"]["recentXp"] = json!([{ "reason": "Daily check in", "at": "2026-12-24T09:00:00Z", "xp": 14 }]);
            std::fs::write(to, render(&day, true)).unwrap();
        }
    }
}
