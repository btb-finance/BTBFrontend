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
    let mut pg = Page::new("BTB Mining: play a free daily game, earn BTB every Friday", "mine", None);
    pg.desc = Some("A free daily game: check in, finish 3 quests, open the chest. The XP you collect is your part of the BTB that is shared every Friday.");
    pg.tools.push("btb_rewards");
    static J: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    pg.extra_js = Some(J.get_or_init(|| format!("{}{JS}", super::auto_page::SIGN_JS)));
    let body = format!(
        r#"<style>{}{MINE_CSS}</style>{CHECKIN_JS}<h1 class="sr">BTB Mining</h1><div id="qf" data-u="/mine/data"><div class="ld"><div class="skel" style="height:108px"></div></div><div class="skel" style="height:210px"></div></div><div id="rwmsg"></div><div class="rwqa">{}</div>"#,
        home_page::CUB,
        ui::answers("How BTB Mining works", &answers::rewards())
    );
    ok(pg.render(&body), "no-store")
}

/// Friday first, then today in three steps, the level with its list, the week, and the past behind one button.
const MINE_CSS: &str = concat!(
    "#qf,#rwmsg,.rwqa{max-width:720px;margin-left:auto;margin-right:auto}",
    ":is(#qf,#rwmsg) h2{display:flex;justify-content:space-between;gap:12px;margin:20px 0 8px;padding:0 18px;font-size:var(--t-title3);font-weight:600;letter-spacing:0}",
    "#qf h2 small{align-self:end;font-size:var(--t-foot);font-weight:400;color:var(--mute)}",
    "#qf .ld.owed{border:0;border-radius:var(--r);margin:0 0 14px;padding:16px 18px;grid-template-columns:minmax(0,1fr) auto}",
    "#qf .ld.owed .do{min-width:0}#qf .ld.owed .btn{height:var(--ctl);padding:0 20px;font-size:var(--t-sub);border-radius:999px}",
    "#qf .ql+.ql{margin-top:14px}#qf .ql .cub{margin:0 -4px 0 -2px}",
    "#qf .mg{background:var(--card);border-radius:var(--r);padding:20px 18px}#qf .mg p{margin:0;color:var(--soft);font-size:var(--t-sub);line-height:1.45}",
    "#qf .mg .k{font-size:var(--t-sub);color:var(--mute)}#qf .mg .n{margin:2px 0 6px;font-size:var(--t-large);font-weight:600;line-height:1.1;letter-spacing:var(--tight);font-variant-numeric:tabular-nums}",
    // Steps: a number that turns into a tick, and the quests in line with the words of their step.
    "#qf .no{flex:none;width:26px;height:26px;border-radius:50%;background:var(--fill);color:var(--text);font-size:var(--t-foot);font-weight:600;font-style:normal;display:grid;place-items:center}",
    "#qf .no.ok{background:var(--green-soft);color:var(--green)}#qf .no svg{width:14px;height:14px}",
    "#qf .ql .btn{min-height:0;height:var(--ctl);padding:0 18px;font-size:var(--t-sub);border-radius:999px;white-space:nowrap}",
    "#qf .ql>.qs{padding-left:60px}#qf .ql>.qs::before{left:60px!important}#qf .ok-t{color:var(--green)}#qf .ql .r{white-space:nowrap}",
    "#qf .mc{flex-wrap:wrap}#qf .mc .pick{flex:0 0 100%;display:flex;gap:10px;padding:4px 0 6px}",
    "#qf .mc .seg3{flex:1;display:flex;background:var(--fill);border-radius:999px;padding:3px}#qf .mc .seg3 button{flex:1;min-height:0;height:calc(var(--ctl) - 6px);padding:0 8px;border:0;border-radius:999px;background:none;color:var(--mute);font-size:var(--t-sub);font-weight:600}",
    "#qf .mc .seg3 [aria-pressed=true]{background:var(--card);color:var(--text);box-shadow:var(--lift)}html:not([data-theme=light]) #qf .mc .seg3 [aria-pressed=true]{background:var(--line2)}",
    // The level: eight parts, filled up to where the player is.
    "#qf .lv{display:flex;gap:4px;margin:14px 0}#qf .lv i{flex:1;height:6px;border-radius:999px;background:var(--fill)}#qf .lv i.on{background:var(--blue)}",
    "#qf .lh{display:flex;justify-content:space-between;align-items:center;gap:12px}#qf .lh b{font-size:var(--t-title2);font-weight:600}#qf .lh .btn{border-radius:999px;white-space:nowrap}",
    "#qf .mg+.ql{margin-top:14px}#qf .ql .now{background:var(--blue-soft)}",
    "#qf .mg-msg{margin:8px 18px 0;font-size:var(--t-foot);color:var(--mute)}#qf .mg-msg:empty{display:none}"
);

/// Fills the page, the messages, then the line about the visitor's bears, which reads Ethereum and may take a moment.
const JS: &str = r#"(function(){var el=document.getElementById('qf');if(!el)return;var get=function(u){return fetch(u,{credentials:'same-origin',cache:'no-store'})};
var ms=document.getElementById('rwmsg'),post=function(u,b){return fetch(u,{method:'POST',credentials:'same-origin',headers:{'content-type':'application/json'},body:JSON.stringify(b)}).then(function(r){return r.json().catch(function(){return{}}).then(function(j){if(!r.ok)throw new Error((j.error&&j.error.message)||j.error||'Request failed. Try again.');return j})})};
var refresh=function(fresh){return get(el.dataset.u+(fresh?'?fresh=1':'')).then(function(r){return r.ok?r.text():''}).then(function(h){var t=document.createElement('template');t.innerHTML=h;var n=t.content;if(!n.querySelector('.mg'))return;var a=el.querySelector('#rwbears'),b=n.querySelector('#rwbears'),d=n.querySelector('details');if(a&&b)b.replaceWith(a);if(d&&el.querySelector('details[open]'))d.open=true;el.replaceChildren(n)}).catch(function(){})};
var msgs=function(){return get('/mine/messages').then(function(r){return r.ok?r.text():''}).then(function(h){ms.innerHTML=h;var n=ms.querySelector('[data-new]');if(n)post('/api/v1/inbox/read',{upTo:+n.dataset.new}).catch(function(){})}).catch(function(){})};msgs();
ms.onclick=function(e){var b=e.target.closest('[data-signin]');if(!b||b.disabled)return;var was=b.textContent;b.disabled=true;b.textContent='Sign in wallet';window.btbSignIn(function(x,c,l){if(x&&window.toast)window.toast(x)}).then(msgs).catch(function(x){b.disabled=false;b.textContent=was;window.toast&&window.toast(x.code===4001?'Sign in cancelled.':(x.message||'Could not sign in. Try again.'),'err')})};
el.addEventListener('click',function(e){var a=e.target.closest('[data-coin]');if(a){a.parentNode.querySelectorAll('button').forEach(function(x){x.setAttribute('aria-pressed',x===a)});return}var b=e.target.closest('[data-upgrade],[data-chest],[data-predict]');if(!b||b.disabled)return;var was=b.textContent,out=document.getElementById('mgmsg'),url,body={};
if(b.hasAttribute('data-upgrade')){url='/api/v1/rewards/upgrade';b.textContent='Leveling up...'}
else if(b.hasAttribute('data-chest')){url='/api/v1/rewards/chest';b.textContent='Opening...'}
else{url='/api/v1/rewards/predict';var c=el.querySelector('[data-coin][aria-pressed=true]');body={asset:c?c.dataset.coin:'BTC',direction:b.dataset.predict};b.textContent='Saving...'}
b.disabled=true;post(url,body).then(function(j){var m=j.message||(b.hasAttribute('data-upgrade')?'You are at level '+j.level+' now.':b.hasAttribute('data-chest')?'Chest opened: +'+j.xp+' XP'+(j.shieldEarned?' and a shield.':'.'):'Your call is saved: +'+j.xp+' XP. The result comes in 24 hours.');if(out)out.textContent=m;window.toast&&window.toast(m);setTimeout(function(){refresh(true)},400)}).catch(function(x){b.disabled=false;b.textContent=was;var m=x.message||'Try again.';if(out)out.textContent=m;window.toast&&window.toast(m,'err')})});
addEventListener('pageshow',function(e){if(e.persisted)refresh(true)});document.addEventListener('btb:checkedin',function(e){e.preventDefault();refresh(true)});
var tries=0,load=function(){return get(el.dataset.u).then(function(r){return r.text()}).then(function(h){if(/still loading/.test(h)&&++tries<40){return new Promise(function(r){setTimeout(r,3000)}).then(load)}return h})};load().then(function(h){el.innerHTML=h;if(!document.getElementById('rwbears')||!/(?:^|; )btb_wallet=0x/.test(document.cookie))return;return get('/nft/data').then(function(r){return r.ok?r.json():null}).then(function(d){var a=document.getElementById('rwbears');if(!a||!d||!d.have)return;a.querySelector('small').textContent=d.have;if(d.collect){a.querySelector('.r').innerHTML='<b></b><small>Ready to collect</small>';a.querySelector('.r b').textContent=d.collect}})}).catch(function(){if(el.querySelector('.skel'))el.innerHTML='<p>Could not read the rewards. Try again.</p>'})})();"#;

static CACHE: std::sync::LazyLock<std::sync::RwLock<HashMap<String, (std::time::Instant, String)>>> =
    std::sync::LazyLock::new(|| std::sync::RwLock::new(HashMap::new()));

/// The next visit reads anew: this wallet just did something in the game.
pub(crate) fn forget(wallet: &str) {
    if let Ok(mut g) = CACHE.write() {
        g.retain(|k, _| !k.eq_ignore_ascii_case(wallet));
    }
}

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
b.textContent='Done';if(out)out.textContent=m;// The page redraws its own part in place; one that does not know how is loaded again.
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
            forget(&wallet);
            axum::Json(r).into_response()
        }
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, axum::Json(json!({ "error": e }))).into_response(),
    }
}

/// `/mine/data`: the page body as a fragment.
pub async fn mine_data(State(app): State<App>, h: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    let wallet = cookie_wallet(&h).filter(|w| is_evm(w));
    let ck = wallet.clone().unwrap_or_else(|| "anon".into());
    let fresh = q.get("fresh").is_some_and(|v| v == "1" || v == "true");
    if !fresh {
        if let Some(hit) = CACHE.read().ok().and_then(|g| g.get(&ck).filter(|(t, _)| t.elapsed().as_secs() < 60).map(|(_, h)| h.clone())) {
            return super::swap_page::fragment(hit);
        }
    }
    let a = match &wallet { Some(w) => args(&[("wallet", json!(w))]), None => Map::new() };
    match api(&app, "btb_rewards", a).await {
        Ok(mut r) => {
            if let (Some(w), true) = (&wallet, r["wallet"].is_object()) {
                r["wallet"]["address"] = json!(w);
            }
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

/// `GET /embed/mine.js`: self-contained drop-in BTB Mining widget for external partner sites.
pub async fn embed_mine_js() -> Response {
    (
        StatusCode::OK,
        [
            ("content-type", "application/javascript; charset=utf-8"),
            ("access-control-allow-origin", "*"),
            ("cache-control", "public, max-age=300"),
        ],
        EMBED_MINE_JS,
    )
        .into_response()
}

const EMBED_MINE_JS: &str = r#"(function(){
  var s=document.currentScript,base='https://btb.finance';
  try{if(s&&s.src){base=new URL(s.src).origin}}catch(_){}
  var esc=function(v){return String(v==null?'':v).replace(/[&<>"']/g,function(c){return{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]})};
  var mult=function(m){var t=Number(m||0.25).toFixed(2).replace(/0$/,'');return (t.endsWith('.')?t+'0':t)+'x'};
  function mount(el){
    if(!el||el.__btbMounted)return;el.__btbMounted=true;
    var partner=(el.getAttribute('data-partner')||'').trim();
    var wallet=(el.getAttribute('data-wallet')||'').trim();
    if(!wallet){try{wallet=localStorage.getItem('btb:wallet')||''}catch(_){}}
    var root=el.attachShadow?el.attachShadow({mode:'open'}):el;
    var css='<style>:host{display:block;--r:16px;font-family:-apple-system,BlinkMacSystemFont,"Inter",Segoe UI,Roboto,sans-serif;color:#e6ecf5}'+
      '.c{background:#0f141d;border:1px solid rgba(255,255,255,.1);border-radius:var(--r);padding:16px;display:flex;flex-direction:column;gap:10px;max-width:420px}'+
      '.t{display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap}'+
      '.b{background:rgba(59,130,246,.18);color:#7cc4ff;font-weight:700;font-size:13px;padding:4px 10px;border-radius:999px}'+
      '.m{display:flex;gap:8px;flex-wrap:wrap;font-size:12px;color:#9aa7bd}'+
      '.q{display:flex;flex-direction:column;gap:6px;font-size:13px;border-top:1px solid rgba(255,255,255,.08);padding-top:10px}'+
      '.r{display:flex;align-items:center;justify-content:space-between;gap:8px}'+
      '.ok{color:#4ade80;font-weight:600}.bt{display:inline-flex;align-items:center;justify-content:center;padding:8px 14px;border-radius:999px;background:#3b82f6;color:#fff;text-decoration:none;border:0;font-weight:600;font-size:13px;cursor:pointer}'+
      '.bt:disabled{opacity:.5;cursor:default}.ft{display:flex;align-items:center;justify-content:space-between;gap:8px;margin-top:4px}</style>';
    var headers={};if(partner)headers['X-BTB-Partner']=partner;
    var mineUrl=base+'/mine'+(partner?'?partner='+encodeURIComponent(partner):'');
    function draw(d){
      var lvl=d&&d.level||1,rank=d&&d.rank||'Cub',mx=mult(d&&d.multiplier);
      var sh=d&&d.shields!=null?d.shields:0,msh=d&&d.maxShields!=null?d.maxShields:2;
      var qs=Array.isArray(d&&d.quests)?d.quests:[];
      var done=qs.filter(function(x){return x&&x.done}).length;
      var ch=d&&d.chest||{};
      var chTxt=ch.opened?'Chest opened':(ch.ready?'Chest ready':'Chest at 3 quests');
      var rows=qs.slice(0,5).map(function(x){return '<div class="r"><span>'+esc(x.title||x.id)+'</span><span class="'+(x.done?'ok':'')+'">'+(x.done?'Done':'+'+(x.xp||15)+' XP')+'</span></div>'}).join('');
      root.innerHTML=css+'<div class="c"><div class="t"><strong>BTB Mining</strong><span class="b">Level '+esc(lvl)+' &bull; '+esc(rank)+' &bull; '+esc(mx)+'</span></div>'+
        '<div class="m">'+(msh>0?'<span>Shields '+esc(sh)+' of '+esc(msh)+'</span>':'')+'<span>'+done+' of 5 quests</span><span>'+esc(chTxt)+'</span></div>'+
        (rows?'<div class="q">'+rows+'</div>':'')+
        '<div class="ft"><a class="bt" href="'+esc(mineUrl)+'" target="_blank" rel="noopener">Play</a>'+
        (d&&d.canUpgrade?'<a class="bt" href="'+esc(mineUrl)+'" target="_blank" rel="noopener">Level Up</a>':'')+
        '</div></div>';
    }
    var qs=wallet?('?wallet='+encodeURIComponent(wallet)):'';
    fetch(base+'/api/v1/rewards/status'+qs,{headers:headers})
      .then(function(r){return r.ok?r.json():null})
      .then(function(d){draw(d||{})})
      .catch(function(){draw({})});
  }
  function boot(){
    var one=document.getElementById('btb-mine');if(one)mount(one);
    document.querySelectorAll('[data-btb-mine]').forEach(mount);
  }
  if(document.readyState==='loading')document.addEventListener('DOMContentLoaded',boot);else boot();
})();"#;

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

    // Friday: what it is about, in one big number.
    let soon = if when.is_empty() { String::new() } else { format!(", shared {when}") };
    h.push_str(&match w {
        Some(w) => {
            let mine = if btb(&r["potBtb"]).is_none() { "Not known now".into() } else { format!("{} BTB", big(num(&w["estimatedBtb"]))) };
            format!(r#"<section class="mg"><div class="k">Your part this Friday, so far</div><div class="n">{mine}</div><p>The pot is {}{soon}. Every XP you collect makes your part bigger.</p></section>"#, known(&r["potBtb"]))
        }
        None => format!(r#"<section class="mg"><div class="k">This Friday's pot</div><div class="n">{}</div><p>BTB Mining is a free daily game. A few easy steps a day give you XP, and on Friday{} the pot is split: the more XP you have, the bigger your part. Connect your wallet at the top to start.</p></section>"#, known(&r["potBtb"]), if when.is_empty() { String::new() } else { format!(", {when},") }),
    });

    let start = json!({ "level": 1, "rank": "Cub", "multiplier": 0.25 });
    let mining = w.and_then(|w| w.get("mining")).filter(|m| m.is_object()).unwrap_or(&start);
    h.push_str(&today(w, mining, &mut first));
    h.push_str(&level_part(mining, w.is_some(), &mut first));

    let most = |v: &Value| v.as_f64().unwrap_or(crate::rewards::HOLD_COUNTS_TO);
    if let Some(w) = w {
        h.push_str(r#"<h2>Your week</h2><div class="ql">"#);
        let held = w["holding"]["btb"].as_f64();
        let most = most(&w["holding"]["countsUpToBtb"]);
        let more = if held.is_some_and(|b| b >= most) { format!("The most that counts is {}", big(most)) } else { "Hold more, get more".into() };
        h.push_str(&row("BTB you hold", "In your wallet on Ethereum", &held.map_or("Not known now".to_string(), |b| format!("{} BTB", big(b.floor()))), &more));
        if let Some(x) = w["holding"]["xpPerDay"].as_f64() {
            let week = num(&w["holding"]["xpThisWeek"]);
            h.push_str(&row("XP from holding", "1 XP for each 100 BTB, every day you check in, from the second day in a row", &format!("{} XP a day", big(x)), &if week > 0.0 { format!("{} earned this week", big(week)) } else { "none earned yet this week".into() }));
        }
        h.push_str(&row("Your part of the pot", "Your XP compared with the XP of all players", &format!("{}%", plain_pct(num(&w["sharePct"]))), "so far this week"));
        if let Some(b) = w["balance"]["btb"].as_f64() {
            let at = big(num(&w["balance"]["sentAtBtb"]));
            let keep = if b > 0.0 && w["balance"]["activeThisWeek"] != true { "Check in this week to keep it".to_string() } else { format!("Sent to you on a Friday, once it is {at} BTB") };
            h.push_str(&row("Saved for you", &keep, &format!("{} BTB", big(b.floor())), ""));
        }
        h.push_str("</div>");
    }

    h.push_str(r#"<h2>More ways to earn</h2><div class="ql"><a href="/nft" id="rwbears"><b class="cub" style="--n:1;--w:40px" aria-hidden="true"></b><span><b>Bears</b><small>With Bears you reach the high levels without holding BTB</small></span><span class="r"></span></a>"#);
    if let Some(link) = w.and_then(|w| w["inviteLink"].as_str()) {
        h.push_str(&format!(r#"<div><span><b>Invite friends</b><small>When they earn, your share grows too</small><small class="mono" id="rwlink">{}</small></span><span class="r"><button type="button" class="btn" data-copy="rwlink">Copy link</button></span></div>"#, esc(link)));
    }
    let to = w.and_then(|w| w["address"].as_str().or_else(|| w["wallet"].as_str())).map(|a| format!("?wallet={}", esc(a))).unwrap_or_default();
    h.push_str(&format!(r#"<div><span><b>Play with your AI app</b><small>Add this address to Claude, Claude Code or another AI app, then say: play BTB Mining for me and tell me what is new today</small><small class="mono" id="rwmcp">https://btb.finance/api/mcp{to}</small></span><span class="r"><button type="button" class="btn" data-copy="rwmcp">Copy</button></span></div>"#));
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

/// 0.25 -> "0.25", 1.0 -> "1", 2.5 -> "2.5".
fn times(m: f64) -> String {
    plain_pct(m)
}

const TICK: &str = r#"<i class="no ok" aria-label="Done"><svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3.5 8.5l3 3 6-7"/></svg></i>"#;

/// Today in three steps: check in, any three quests, the chest.
fn today(w: Option<&Value>, m: &Value, first: &mut bool) -> String {
    let no = |n: u8, done: bool| if done { TICK.to_string() } else { format!(r#"<i class="no">{n}</i>"#) };
    let mut btn = |label: &str, what: &str| format!(r#"<button type="button" class="{}" {what}>{label}</button>"#, if std::mem::take(first) { "btn go" } else { "btn" });
    let mult = m["multiplier"].as_f64().unwrap_or(0.25);
    let mut out = String::from(r#"<h2>Today in 3 steps<small>New day at 00:00 UTC</small></h2><div class="ql">"#);

    let checked = w.and_then(|w| w["checkedInToday"].as_bool());
    let streak = w.map_or(0.0, |w| num(&w["streak"]));
    let words = match checked {
        Some(true) => format!("Day {} in a row. Come back tomorrow.", big(streak)),
        Some(false) if streak > 0.0 => format!("Day {} in a row", big(streak + 1.0)),
        _ if m["activeDays"].as_i64().unwrap_or(0) > 0 => "Starts a new row of days. Your quests count already".into(),
        _ => "Do this first, then your quests count".into(),
    };
    let right = match checked {
        Some(true) => r#"<b class="ok-t">Done</b>"#.to_string(),
        Some(false) => btn("Check in", "data-checkin"),
        None => String::new(),
    };
    out.push_str(&format!(r#"<div>{}<span><b>Check in</b><small id="ckmsg">{words}</small></span><span class="r">{right}</span></div>"#, no(1, checked == Some(true))));

    let chest = &m["chest"];
    let need = chest["required"].as_u64().unwrap_or(3);
    let listed: Vec<Value> = match m["quests"].as_array() {
        Some(q) if !q.is_empty() => q.clone(),
        _ => crate::rewards::quest_list(mult, &[], None),
    };
    let done = listed.iter().filter(|q| q["done"] == true).count() as u64;
    out.push_str(&format!(r#"<div>{}<span><b>Finish any {need} quests</b><small>Just use BTB, they tick by themselves</small></span><span class="r"><b>{} of {need}</b></span></div>"#, no(2, done >= need), done.min(need)));
    for q in &listed {
        let xp = format!("+{} XP", q["xp"].as_u64().unwrap_or(0));
        let right = if q["done"] == true { format!(r#"<b class="ok-t">Done</b><small>{xp}</small>"#) } else { format!("<b>{xp}</b>") };
        let (title, desc) = (esc(s(q, "title")), esc(s(q, "description")));
        if q["id"] != "market_call" {
            out.push_str(&format!(r#"<a class="qs" href="{}"><span><b>{title}</b><small>{desc}</small></span><span class="r">{right}</span></a>"#, esc(s(q, "href"))));
            continue;
        }
        let p = &m["prediction"];
        let (desc, pick) = match p["direction"].as_str() {
            Some(dir) => (format!("You said {} goes {}. The result comes after 24 hours", esc(s(p, "asset")), esc(dir)), String::new()),
            // Only somebody with a wallet can answer.
            None if w.is_some() && q["done"] != true => (desc, r#"<div class="pick"><div class="seg3" role="group" aria-label="Coin"><button type="button" data-coin="BTC" aria-pressed="true">BTC</button><button type="button" data-coin="ETH" aria-pressed="false">ETH</button><button type="button" data-coin="BTB" aria-pressed="false">BTB</button></div><button type="button" class="btn" data-predict="up">Up</button><button type="button" class="btn" data-predict="down">Down</button></div>"#.into()),
            None => (desc, String::new()),
        };
        out.push_str(&format!(r#"<div class="qs mc" id="market-call"><span><b>{title}</b><small>{desc}</small></span><span class="r">{right}</span>{pick}</div>"#));
    }

    let (opened, ready) = (chest["opened"] == true, chest["ready"] == true);
    let xp = (crate::rewards::CHEST_XP * mult).round();
    let words = if opened { "Come back tomorrow for the next one".to_string() } else if ready { format!("It is ready: +{xp} XP") } else { format!("+{xp} XP when {need} quests are done") };
    let right = if opened { r#"<b class="ok-t">Done</b>"#.to_string() } else if ready { btn("Open", "data-chest") } else { String::new() };
    out.push_str(&format!(r#"<div>{}<span><b>Open the chest</b><small>{words}</small></span><span class="r">{right}</span></div></div><p class="mg-msg" id="mgmsg" role="status"></p>"#, no(3, opened)));
    out
}

/// The level: what it does in an example, what the next one takes as a list to tick off, and all of them.
fn level_part(m: &Value, mine: bool, first: &mut bool) -> String {
    let level = m["level"].as_i64().unwrap_or(1).clamp(1, 8) as i32;
    let table = crate::rewards::level_table();
    let (_, name, mult, _) = &table[level as usize - 1];
    let next = table.get(level as usize);
    let quest = |m: f64| (20.0 * m).round();
    let example = match next {
        Some((_, _, n, _)) => format!("Your level decides how much your quests give. A 20 XP quest gives you {} XP now, and {} XP at level {}. A transaction gives the same XP at every level.", quest(*mult), quest(*n), level + 1),
        None => format!("The highest level. A 20 XP quest gives you {} XP.", quest(*mult)),
    };
    let up = if m["canUpgrade"] == true { format!(r#"<button type="button" class="{}" data-upgrade>Level up</button>"#, if std::mem::take(first) { "btn go" } else { "btn" }) } else { String::new() };
    let bar: String = (1..=8).map(|l| if l <= level { r#"<i class="on"></i>"# } else { "<i></i>" }).collect();
    let mut out = format!(r#"<h2>{}</h2><section class="mg"><div class="lh"><b>{}evel {level}, {name}</b>{up}</div><div class="lv" role="img" aria-label="Level {level} of 8">{bar}</div><p>{example}</p></section>"#, if mine { "Your level" } else { "Levels" }, if mine { "L" } else { "You start at l" });

    let needs: Vec<&Value> = m["nextLevel"]["needs"].as_array().into_iter().flatten().collect();
    if !needs.is_empty() {
        out.push_str(&format!(r#"<h2>To reach level {}<small>{}</small></h2><div class="ql">"#, level + 1, if m["nextLevel"]["comeback"] == true { "Half, you had it before" } else { "" }));
        for n in needs {
            let count = n["of"].as_i64().map(|of| format!("<b>{} of {of}</b>", n["have"].as_i64().unwrap_or(0))).unwrap_or_default();
            let detail = n["detail"].as_str().map(|d| format!("<small>{}</small>", esc(d))).unwrap_or_default();
            out.push_str(&format!(r#"<div>{}<span><b>{}</b>{detail}</span><span class="r">{count}</span></div>"#, if n["done"] == true { TICK } else { r#"<i class="no"></i>"# }, esc(s(n, "text"))));
        }
        out.push_str("</div>");
    }

    let mut rows = String::new();
    for (l, name, mult, takes) in &table {
        rows.push_str(&format!(r#"<div{}><span><b>{l}. {name}</b><small>{}</small></span><span class="r"><b>{}x</b></span></div>"#, if *l == level && mine { r#" class="now""# } else { "" }, esc(takes), times(*mult)));
    }
    let shields = m["shields"].as_i64().unwrap_or(0);
    let room = m["maxShields"].as_i64().unwrap_or(0);
    let keep = if room > 0 { format!("{shields} of {room}") } else { "From level 4".into() };
    let extra = format!(
        "{}{}",
        row("Shields", "Saves your level when you miss a week. Every 7 chests give you one", &keep, ""),
        row("Holding streak", "Each week you keep your BTB adds 10% to the XP of your daily check in, up to 50%", &format!("+{}%", plain_pct(num(&m["holdBonusPct"]))), "")
    );
    out.push_str(&format!(r#"<details class="more"><summary>See all 8 levels</summary><div class="ql">{rows}</div><div class="ql">{extra}</div></details>"#));
    out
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
        for want in ["in 1d 6h", "250,001 BTB", "BTB you hold", "120,000 BTB", "Hold more, get more", ">16%<", "40,000 BTB", "Past weeks", "25 Nov", "24 wallets", r#"href="/nft""#, "See all 8 levels"] {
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
        assert!(done.contains("Day 3 in a row. Come back tomorrow.") && !done.contains("data-checkin"));
        let mut owed = r.clone();
        owed["wallet"]["claimable"] = json!([{ "amountRaw": "664941101206355450569159", "epochId": 1 }]);
        owed["wallet"]["toClaimBtb"] = json!("664941.101206355450569159");
        let owed = render(&owed, true);
        assert!(owed.contains("664,941 BTB") && owed.contains(">Claim<") && !owed.contains("amountRaw"), "{owed}");
        assert_eq!(owed.matches("btn go").count(), 1);
        let without = render(&r, false);
        assert!(without.contains("BTB Mining") && without.contains("Finish any 3 quests") && !without.contains("data-predict") && !without.contains("BTB you hold") && !without.contains("Connect wallet"));
        assert!(with.contains("1,200 XP a day") && with.contains("3,600 earned this week") && without.contains("See all 8 levels"));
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
        assert!(dark.contains("Not known now") && dark.contains("Today in 3 steps") && !dark.contains(">0 BTB") && !dark.contains(">0<small>"), "{dark}");
        if let Ok(to) = std::env::var("BTB_PREVIEW") {
            day["wallet"]["checkedInToday"] = json!(false);
            day["wallet"]["inviteLink"] = json!("https://btb.finance/mine?ref=ab12cd34");
            day["wallet"]["recentXp"] = json!([{ "reason": "Daily check in", "at": "2026-12-24T09:00:00Z", "xp": 14 }]);
            std::fs::write(to, render(&day, true)).unwrap();
        }
    }

    #[test]
    fn btb_mining_renders_level_quests_chest_and_upgrade() {
        let base = json!({
            "potBtb": "250000",
            "hoursLeft": 24.0,
            "wallet": {
                "checkedInToday": true,
                "streak": 7,
                "holding": { "btb": 50000.0, "xpPerDay": 500, "xpThisWeek": 1500, "countsUpToBtb": 1000000 },
                "sharePct": 5,
                "estimatedBtb": 12500,
                "mining": {
                    "level": 3,
                    "rank": "Forager",
                    "multiplier": 1.0,
                    "shields": 1,
                    "maxShields": 2,
                    "holdStreakWeeks": 2,
                    "holdBonusPct": 20,
                    "activeDays": 14,
                    "qualifyingActions": 15,
                    "canUpgrade": true,
                    "nextLevel": { "level": 4, "needs": [{ "text": "Check in on 14 days", "have": 14, "of": 14, "done": true }, { "text": "Hold $10 in BTB, or 1 Bear", "done": false }] },
                    "quests": crate::rewards::quest_list(1.0, &["market_scout", "portfolio_check", "yield_lab"].map(String::from), None),
                    "chest": { "ready": true, "opened": false, "completed": 3, "required": 3 },
                    "prediction": null
                }
            }
        });
        let html = render(&base, true);
        for want in [
            "Level 3, Forager", ">1 of 2<", ">+20%<", "data-upgrade", "Level up", "3 of 3", "Look at the market", "Check a wallet or a coin", "Make a transaction",
            r#"data-predict="up""#, r#"data-coin="BTB""#, "data-chest", "It is ready: +30 XP", "14 of 14", "Hold $10 in BTB, or 1 Bear", "To reach level 4",
            "A 20 XP quest gives you 20 XP now, and 25 XP at level 4",
        ] {
            assert!(html.contains(want), "missing {want}: {html}");
        }

        let mut opened = base.clone();
        opened["wallet"]["mining"]["canUpgrade"] = json!(false);
        opened["wallet"]["mining"]["chest"] = json!({ "ready": false, "opened": true, "completed": 4, "required": 3 });
        opened["wallet"]["mining"]["prediction"] = json!({ "asset": "ETH", "direction": "up" });
        let html2 = render(&opened, true);
        assert!(!html2.contains("data-upgrade"));
        assert!(!html2.contains("data-chest") && html2.contains("Come back tomorrow for the next one"));
        assert!(html2.contains("You said ETH goes up") && !html2.contains(r#"data-predict="up""#));
    }

    #[tokio::test]
    async fn embed_mine_js_headers_and_body() {
        let resp = embed_mine_js().await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get("content-type").and_then(|v| v.to_str().ok()),
            Some("application/javascript; charset=utf-8")
        );
        assert_eq!(
            resp.headers().get("access-control-allow-origin").and_then(|v| v.to_str().ok()),
            Some("*")
        );
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 64).await.unwrap();
        let body = String::from_utf8(bytes.to_vec()).unwrap();
        for want in ["btb-mine", "/api/v1/rewards/status", "X-BTB-Partner", "BTB Mining"] {
            assert!(body.contains(want), "embed js missing {want}");
        }
    }
}
