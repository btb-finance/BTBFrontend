//! `/alerts`: make an alert in a few presses, see the ones made in this browser with their last messages, and delete them.
//! No account: the key of every alert (and of the Telegram connection) stays in this browser. Everything shown comes from
//! `/api/v1/alerts`, `/api/v1/alerts/telegram` and the token and pool search of the API.

use super::*;

const STYLE: &str = "<style>.al [hidden]{display:none!important}.al{display:grid;grid-template-columns:minmax(0,1fr) minmax(0,1fr);gap:16px;align-items:start;padding-top:12px}.al>section{display:grid;grid-template-columns:minmax(0,1fr);gap:12px}
main .al .picks{width:100%;margin:0}main .al .picks>button{flex:1 1 0;padding:0 8px}.al h2{margin:0;font-size:var(--t-title3);letter-spacing:var(--tight);line-height:var(--ctl)}
main .al .ql input{flex:1;min-width:0;width:100%;height:var(--ctl);padding:0;border:0;border-radius:0;background:none;box-shadow:none;color:var(--text);font-size:var(--t-body)}main .al .ql input:focus{outline:0;box-shadow:none}.al .ql>div:has(input:focus){background:var(--card2)}main .al .ql .r input{width:9.5em;text-align:right}.al .ql .r{display:inline-flex;align-items:center;justify-content:flex-end;gap:6px;color:var(--soft)}main .al .ql .r .btn{height:var(--ctl);padding:0 14px;display:inline-flex;align-items:center;font-size:var(--t-sub);white-space:nowrap}.al .ql label{flex:none}.al .ql .r .tbf{width:auto}
.al .ql.hits>button{position:relative;display:flex;align-items:center;gap:12px;width:100%;min-height:54px;height:auto;padding:8px 18px;border:0;border-radius:0;background:none;color:var(--text);font:inherit;text-align:left;cursor:pointer}.al .ql.hits>button+button::before{content:\"\";position:absolute;top:0;left:18px;right:0;border-top:.5px solid var(--sep)}@media (hover:hover){main .al .ql.hits>button:hover{background:var(--card2)}}
.al #al-got::before{display:none}.al .say{margin:0;padding:0 18px;color:var(--mute);font-size:var(--t-foot);line-height:1.5}.al .say.err{color:var(--red)}.al .say a{color:var(--blue)}.al .say:empty{display:none}main #al-go{width:100%;height:var(--ctl-l);font-size:var(--t-head)}
.al .almsg{white-space:pre-line;overflow-wrap:anywhere}.al .almsg a{color:var(--blue);font-weight:600}.al #al-list>div{align-items:flex-start}.al .ql .old{margin-top:8px}main .al .lk{height:auto;min-height:32px;padding:0;border:0;background:none;color:var(--blue);font-size:var(--t-foot);font-weight:600}
@media (max-width:1000px){.al{grid-template-columns:minmax(0,1fr)}}@media (max-width:640px){main .al .ql .r input{width:7.5em}.al .ql>div{gap:4px 10px}main .al .picks>button{padding:0 4px;font-size:var(--t-sub)}}@media (max-width:350px){.al .ql>div{padding-left:14px;padding-right:14px}main .al .picks>button{font-size:var(--t-foot)}main .al .ql .r .btn{padding:0 11px}}</style>";

const JS: &str = r##"(()=>{const R=document.getElementById('al');if(!R||R.dataset.init)return;R.dataset.init='1';
const $=i=>document.getElementById(i),h=t=>String(t==null?'':t).replace(/[&<>"']/g,c=>'&#'+c.charCodeAt(0)+';'),live=()=>R.isConnected;
const get=(k,d)=>{try{return JSON.parse(localStorage.getItem(k))||d}catch(_){return d}},put=(k,v)=>{try{v==null?localStorage.removeItem(k):localStorage.setItem(k,JSON.stringify(v));return true}catch(_){return false}};
const KEYS='btb-alert-keys',TG='btb-alert-telegram',keys=()=>get(KEYS,{});
const api=async(m,p,b,x)=>{let r;try{r=await fetch(p,{method:m,credentials:'same-origin',cache:'no-store',headers:Object.assign(b?{'content-type':'application/json'}:{},x||{}),body:b?JSON.stringify(b):undefined})}catch(_){throw new Error('No connection. Try again.')}const j=await r.json().catch(()=>({}));if(!r.ok)throw new Error(String((typeof j.error==='string'?j.error:j.error&&j.error.message)||'That did not work. Try again.').replace(/^Input validation error: /,''));return j};
const say=(t,bad)=>{const s=$('al-say');s.textContent=t||'';s.className='say'+(bad?' err':'')};
const when=s=>new Date(s*1000).toLocaleString('en-US',{day:'numeric',month:'short',hour:'numeric',minute:'2-digit'});
const HINT={price:'Told once, and again only after the price went back.',range:'All open positions of the wallet are watched. A message comes 5 to 10 minutes after the price left the range.',pool:'Told once, and again only after the APR went back.',spike:'Each pool is told once until its APR falls back. A high APR rarely lasts.'};
let kind='price',token=null,pool=null,timer=0,ask=0,busy=false;
/* What the alert is about: one of four, each with only the lines it needs. */
const show=k=>{kind=k;R.querySelectorAll('[data-kind]').forEach(b=>{const on=b.dataset.kind===k;b.classList.toggle('on',on);b.setAttribute('aria-pressed',on)});R.querySelectorAll('[data-for]').forEach(x=>{x.hidden=!x.dataset.for.split(' ').includes(k)});$('al-hint').textContent=HINT[k];clear();say('');pick()};
const clear=()=>{$('al-hits').hidden=true;$('al-hits').innerHTML='';ask++};
const pick=()=>{const t=kind==='price'?token:kind==='pool'?pool:null,a=kind==='price'||kind==='pool';$('al-search').hidden=!a||!!t;$('al-got').hidden=!t;if(t){$('al-got-n').textContent=t.name;$('al-got-s').textContent=t.sub}
$('al-q').placeholder=kind==='price'?'Token name or address':'Pool, like ETH USDC';$('al-chain').closest('.r').hidden=kind!=='price'};
R.addEventListener('click',e=>{const k=e.target.closest('[data-kind]');if(k&&!busy)show(k.dataset.kind);const o=e.target.closest('[data-hit]');if(o){const x=hits[+o.dataset.hit];if(kind==='price')token=x;else pool=x;$('al-q').value='';clear();pick();const n=$(kind==='price'?'al-price':'al-apr');n.focus()}});
$('al-again').onclick=()=>{if(kind==='price')token=null;else pool=null;pick();$('al-q').focus()};
let hits=[];const find=()=>{clearTimeout(timer);const v=$('al-q').value.trim(),n=++ask;if(v.length<2){clear();return}timer=setTimeout(async()=>{try{const j=await api('GET','/alerts/find?kind='+kind+'&chain='+encodeURIComponent($('al-chain').value)+'&q='+encodeURIComponent(v));if(n!==ask)return;hits=j.found;$('al-hits').innerHTML=hits.length?hits.map((x,i)=>'<button type="button" data-hit="'+i+'"><span><b>'+h(x.name)+'</b><small>'+h(x.sub)+'</small></span></button>').join(''):'<div><span><small>Nothing found. '+(kind==='price'?'Try another network or paste the address.':'Try the two token names.')+'</small></span></div>';$('al-hits').hidden=false}catch(x){if(n===ask)say(x.message,true)}},250)};
$('al-q').oninput=()=>{say('');find()};$('al-chain').onchange=()=>{token=null;pick();find()};
const number=(i,what)=>{const v=parseFloat($(i).value.replace(/,/g,''));if(!(v>0)){$(i).setAttribute('aria-invalid','true');$(i).focus();throw new Error(what)}return v};
const wanted=()=>{if(kind==='price'){if(!token){$('al-q').focus();throw new Error('Pick a token first.')}return{kind:$('al-side').value,chain:token.chain,token:token.id,threshold:number('al-price','Enter a price in dollars.'),repeat:'on_change'}}
if(kind==='pool'){if(!pool){$('al-q').focus();throw new Error('Pick a pool first.')}return{kind:$('al-way').value,pool:pool.id,threshold:number('al-apr','Enter an APR in %.'),repeat:'on_change'}}
if(kind==='range'){const w=$('al-wallet').value.trim();if(!/^0x[0-9a-fA-F]{40}$/.test(w)){$('al-wallet').setAttribute('aria-invalid','true');$('al-wallet').focus();throw new Error('Enter a wallet address that starts with 0x.')}const b={kind:$('al-when').value,wallet:w},n=Number($('al-warn').value);if(n&&b.kind!=='lp_back_in_range')b.warnWithinPct=n;return b}
const b={kind:'apr_spike',threshold:number('al-over','Enter an APR in %.'),minTvlUsd:Number($('al-size').value),maxRisk:$('al-risk').value,maxMessagesPerDay:Number($('al-day').value)};if($('al-net').value)b.chain=$('al-net').value;return b};
$('al-form').onsubmit=async e=>{e.preventDefault();if(busy)return;const g=$('al-go');let b;try{b=wanted()}catch(x){say(x.message,true);return}
busy=true;g.disabled=true;g.textContent=kind==='range'?'Reading the wallet...':'Creating...';say('');const t=get(TG,null);if(t)b.telegramKey=t;
try{const r=await api('POST','/api/v1/alerts',b),m=keys();m[r.alert.id]=r.manageKey;const kept=put(KEYS,m);say(kept?r.summary.replace('No webhook was given, so read its messages with list_alerts.','Its messages come on this page.'):'The alert works, but this browser keeps nothing, so you cannot delete it here later.',!kept);window.toast&&window.toast('Alert created','ok');['al-price','al-apr'].forEach(i=>{$(i).value=''});token=pool=null;pick();$('al-list').innerHTML=last='';load()}
catch(x){say(x.message,true);if(t&&/Telegram connection has ended/.test(x.message)){put(TG,null);tg('off')}}busy=false;g.disabled=false;g.textContent='Create alert'};
/* The alerts of this browser. */
const row=a=>{const m=a.messages||[],txt=x=>h(when(x.at))+': '+h(x.text).replace(/\nhttps:\/\/btb\.finance\/(pools\/[\w\/.-]+)/g,' <a href="/$1">Open</a>'),one=x=>'<small class="almsg">'+txt(x)+'</small>';const bad=a.hasTelegram&&a.delivery.telegram&&a.delivery.telegram.lastError;
return'<div><span><b>'+h(a.title)+'</b>'+(a.status==='ended'?'<small>Ended</small>':'')+(m.length?one(m[0]):a.status==='ended'?'':'<small>Watching. No message yet.</small>')+(m.length>1?'<small class="almsg old" hidden>'+m.slice(1).map(txt).join('<br><br>')+'</small><button type="button" class="lk" data-old>Older messages</button>':'')+(bad?'<small>'+h(bad)+'</small>':'')+'</span><span class="r"><button type="button" class="btn" data-del="'+h(a.id)+'">Delete</button></span></div>'};
let seen=[],last='';
async function load(){clearTimeout(load.t);if(!live())return;const m=keys(),ids=Object.keys(m).slice(-100);const paint=x=>{if(x!==last){last=x;$('al-list').innerHTML=x}};
if(!ids.length){seen=[];$('al-none').hidden=false;$('al-list').hidden=$('al-kept').hidden=true;last='';$('al-list').innerHTML='';return}
try{const j=await api('GET','/api/v1/alerts?ids='+ids.map(encodeURIComponent).join(',')),l=j.alerts.sort((a,b)=>b.created_at-a.created_at);seen=l;
/* Gone from the server: its key opens nothing any more. */
const now=keys();ids.forEach(i=>{if(!l.some(a=>a.id===i))delete now[i]});put(KEYS,now);
if(!R.querySelector('[data-sure],.old:not([hidden])'))paint(l.map(row).join(''));$('al-none').hidden=l.length>0;$('al-list').hidden=$('al-kept').hidden=!l.length;$('al-err').textContent=''}catch(x){$('al-err').textContent='Your alerts do not load right now. '+x.message}
load.t=setTimeout(()=>document.hidden?load.t=setTimeout(load,60000):load(),60000)}
$('al-list').addEventListener('click',async e=>{const o=e.target.closest('[data-old]');if(o){o.previousElementSibling.hidden=false;o.remove();return}const b=e.target.closest('[data-del]');if(!b)return;
if(!b.dataset.sure){b.dataset.sure='1';b.textContent='Delete it?';setTimeout(()=>{if(b.isConnected&&!b.disabled){delete b.dataset.sure;b.textContent='Delete'}},4000);return}
b.disabled=true;b.textContent='Deleting...';try{const m=keys();await api('DELETE','/api/v1/alerts/'+encodeURIComponent(b.dataset.del),null,{'x-alert-key':m[b.dataset.del]});const n=keys();delete n[b.dataset.del];put(KEYS,n);last='';b.removeAttribute('data-sure');await load();tgLook()}catch(x){b.disabled=false;delete b.dataset.sure;b.textContent='Delete';window.toast&&window.toast(x.message,'err')}});
/* Telegram: a link that works once; the page looks every few seconds whether Start was pressed. */
let tt=0;const T=$('al-tg');
const tg=(st,j)=>{if(!T)return;clearTimeout(tt);const w=st==='waiting',on=st==='connected';$('al-tg-s').textContent=on?'Connected. Messages go to your chat.':w?'Open Telegram and press Start. The link works for 15 minutes.':'Get the messages on your phone. Free.';$('al-tg-open').hidden=!w;if(w)$('al-tg-open').href=j.link;$('al-tg-go').hidden=on||w;$('al-tg-off').hidden=!on;
if(w)tt=setTimeout(()=>live()&&tgLook(),3000)};
async function tgLook(){if(!T)return;const k=get(TG,null);if(!k){tg('off');return}try{const j=await api('POST','/api/v1/alerts/telegram',{telegramKey:k});if(j.state==='ended')put(TG,null);const was=$('al-tg-open').hidden;tg(j.state,j);if(j.connected&&!was){window.toast&&window.toast('Telegram is connected','ok');load()}}catch(_){clearTimeout(tt);tt=setTimeout(()=>live()&&tgLook(),15000)}}
if(T){$('al-tg-go').onclick=async e=>{const b=e.currentTarget,x=b.textContent;b.disabled=true;b.textContent='Connecting...';try{const j=await api('POST','/api/v1/alerts/telegram',{});if(!put(TG,j.telegramKey))throw new Error('This browser keeps nothing, so Telegram cannot be connected here.');
/* The alerts that go nowhere yet go to this chat too. */
const m=keys();for(const a of seen)if(!a.hasTelegram&&!a.hasWebhook&&a.status==='active'&&m[a.id])try{await api('POST','/api/v1/alerts/telegram',{telegramKey:j.telegramKey,id:a.id,manageKey:m[a.id]})}catch(_){}
tg(j.state,j)}catch(y){window.toast&&window.toast(y.message,'err')}b.disabled=false;b.textContent=x};
$('al-tg-off').onclick=async e=>{const b=e.currentTarget;b.disabled=true;try{await api('DELETE','/api/v1/alerts/telegram',{telegramKey:get(TG,'')});put(TG,null);tg('off');window.toast&&window.toast('Telegram is disconnected','ok');load()}catch(y){window.toast&&window.toast(y.message,'err')}b.disabled=false};
document.addEventListener('visibilitychange',()=>{if(live()&&!document.hidden&&get(TG,null))tgLook()});tgLook()}
/* A link can bring the pool or the token along: /alerts?pool=base:0x... */
const G=R.dataset;show(G.start||'price');if(G.found){try{const f=JSON.parse(G.found);if(kind==='price')token=f;else pool=f;pick()}catch(_){}}load()})();"##;

/// Networks with a price list, the usual ones first.
const CHAINS: [(&str, &str); 9] = [("base", "Base"), ("ethereum", "Ethereum"), ("bnb", "BNB Chain"), ("arbitrum", "Arbitrum"), ("robinhood", "Robinhood Chain"), ("optimism", "Optimism"), ("polygon", "Polygon"), ("unichain", "Unichain"), ("arc", "Arc")];

fn select(id: &str, label: &str, opts: &[(&str, &str)], on: &str) -> String {
    let o: String = opts.iter().map(|(v, n)| format!(r#"<option value="{v}"{}>{n}</option>"#, if *v == on { " selected" } else { "" })).collect();
    format!(r#"<select id="{id}" data-row aria-label="{label}">{o}</select>"#)
}

fn line(id: &str, name: &str, right: &str) -> String {
    format!(r#"<div><label for="{id}">{name}</label><span></span><span class="r">{right}</span></div>"#)
}

fn body(wallet: &str, telegram: bool, start: &str, found: Option<&Value>) -> String {
    let kinds: String = [("range", "My LPs"), ("price", "Price"), ("pool", "Pool APR"), ("spike", "High APRs")].map(|(k, n)| format!(r#"<button type="button" data-kind="{k}" aria-pressed="false">{n}</button>"#)).concat();
    let price = [line("al-side", "Tell me when it is", &select("al-side", "Above or below", &[("price_above", "Above"), ("price_below", "Below")], "price_above")), line("al-price", "Price in dollars", r#"<input id="al-price" inputmode="decimal" autocomplete="off" placeholder="0.00">"#)].concat();
    let apr = [line("al-way", "Tell me when it is", &select("al-way", "Above or below", &[("pool_apr_below", "Below"), ("pool_apr_above", "Above")], "pool_apr_below")), line("al-apr", "APR", r#"<input id="al-apr" inputmode="decimal" autocomplete="off" placeholder="20">%"#)].concat();
    let range = [
        format!(r#"<div><label for="al-wallet">Wallet</label><input id="al-wallet" autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false" placeholder="0x address" value="{}" style="text-align:right;text-overflow:ellipsis"></div>"#, esc(wallet)),
        line("al-when", "Tell me when", &select("al-when", "Tell me when", &[("lp_range_change", "Out or back in"), ("lp_out_of_range", "Out of range"), ("lp_back_in_range", "Back in range")], "lp_range_change")),
        line("al-warn", "Warn me at the edge", &select("al-warn", "Warn me before", &[("0", "Off"), ("1", "1% away"), ("2", "2% away"), ("5", "5% away")], "2")),
    ].concat();
    let mut nets = vec![("", "All networks")];
    nets.extend(CHAINS);
    nets.push(("solana", "Solana"));
    let spike = [
        line("al-over", "APR above", r#"<input id="al-over" inputmode="decimal" autocomplete="off" value="50">%"#),
        line("al-net", "Network", &select("al-net", "Network", &nets, "")),
        line("al-size", "Pool size", &select("al-size", "Pool size", &[("100000", "$100K or more"), ("1000000", "$1M or more"), ("10000000", "$10M or more")], "1000000")),
        line("al-risk", "Risk", &select("al-risk", "Risk", &[("A", "Only A, the lowest"), ("B", "A and B"), ("C", "A to C"), ("E", "Any")], "B")),
        line("al-day", "Messages a day", &select("al-day", "Messages a day", &[("1", "1"), ("3", "Up to 3"), ("5", "Up to 5"), ("10", "Up to 10")], "3")),
    ].concat();
    let tg = if telegram {
        r#"<div class="ql" id="al-tg"><div><span><b>Telegram</b><small id="al-tg-s">Get the messages on your phone. Free.</small></span><span class="r"><button type="button" class="btn" id="al-tg-go">Connect Telegram</button><a class="btn" id="al-tg-open" target="_blank" rel="noopener noreferrer" hidden>Open Telegram</a><button type="button" class="btn" id="al-tg-off" hidden>Disconnect</button></span></div></div>"#
    } else {
        ""
    };
    let found = found.map(|f| format!(r#" data-found="{}""#, esc(&f.to_string()))).unwrap_or_default();
    format!(
        r#"{STYLE}<h1 class="sr">LP out of range, price and APR alerts</h1><div class="al" id="al" data-start="{start}"{found}><section><form id="al-form" novalidate style="display:contents"><div class="picks" role="group" aria-label="What to watch">{kinds}</div>
<div class="ql" data-for="price pool"><div id="al-search"><input id="al-q" type="text" aria-label="Search" autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false"><span class="r">{}</span></div><div id="al-got" hidden><span><b id="al-got-n"></b><small id="al-got-s"></small></span><span class="r"><button type="button" class="btn" id="al-again">Change</button></span></div></div>
<div class="ql hits" id="al-hits" hidden></div>
<div class="ql" data-for="price">{price}</div><div class="ql" data-for="pool">{apr}</div><div class="ql" data-for="range">{range}</div><div class="ql" data-for="spike">{spike}</div>
<button type="submit" class="btn go" id="al-go">Create alert</button><p class="say" id="al-say" role="status" aria-live="polite"></p><p class="say" id="al-hint"></p></form></section>
<section>{tg}<div class="ql" id="al-none" hidden><div><span><b>No alerts yet</b><small>The ones you make here show up in this list with their messages.</small></span></div></div><div class="ql" id="al-list" hidden></div><p class="say err" id="al-err"></p><p class="say" id="al-kept" hidden>Only this browser can show and delete them.</p></section></div>{}"#,
        select("al-chain", "Network", &CHAINS, "base"),
        ui::answers("About alerts", &answers::alerts(telegram))
    )
}

/// What a pool or a token is called in the form, from a row of the API.
fn pool_row(p: &Value) -> Option<Value> {
    let apr = p["aprPct"].as_f64().map(|a| format!("{}% APR", crate::pools::num_text((a * 10.0).round() / 10.0))).unwrap_or_else(|| "APR not known".into());
    Some(json!({ "id": p["key"].as_str()?, "name": s(p, "pair").replace('-', "/"), "sub": format!("{} on {}, {}, {apr}", shown_dex(s(p, "dex")), s(p, "chain"), p["tvlUsd"].as_f64().map(|t| format!("{} in it", usd(t))).unwrap_or_else(|| "size not known".into())) }))
}

fn token_row(t: &Value, chain: &str, net: &str, price: Option<f64>) -> Option<Value> {
    let price = price.map(|p| format!("${} now", amount(&p.to_string())))?;
    let name = if s(t, "source") == "native" { net.to_string() } else { format!("{} on {net}", s(t, "name")) };
    Some(json!({ "id": t["address"].as_str()?, "chain": chain, "name": s(t, "symbol"), "sub": format!("{name}, {price}{}", if t["verified"] == false { ", not verified" } else { "" }) }))
}

async fn tokens(app: &App, query: &str, chain: &str) -> Vec<Value> {
    let Some((c, net)) = CHAINS.iter().find(|c| c.0 == chain) else { return vec![] };
    let r = api_uncounted(app, "find_token", args(&[("query", json!(query)), ("chain", json!(c))])).await.unwrap_or(Value::Null);
    let mut l = vec![];
    for t in r["tokens"].as_array().into_iter().flatten().take(12) {
        // The price the alert itself goes by; without one it could never be told.
        let Some(id) = crate::lite::token_chain_id(c) else { break };
        l.extend(token_row(t, c, net, crate::alerts::price_now(&app.http, id, s(t, "address")).await));
        if l.len() == 6 { break; }
    }
    l
}

async fn pools(app: &App, query: &str) -> Vec<Value> {
    let r = api_uncounted(app, "search_pools", args(&[("query", json!(query)), ("limit", json!(6))])).await.unwrap_or(Value::Null);
    r["pools"].as_array().into_iter().flatten().filter_map(pool_row).collect()
}

/// `/alerts/find?kind=price|pool&q=&chain=`: the search under the first field.
pub async fn find(State(app): State<App>, Query(qm): Q) -> Response {
    let query = q(&qm, "q");
    let found = if query.len() < 2 || query.len() > 100 { vec![] } else if q(&qm, "kind") == "pool" { pools(&app, query).await } else { tokens(&app, query, q(&qm, "chain")).await };
    (StatusCode::OK, [("content-type", "application/json"), ("cache-control", "no-store")], json!({ "found": found }).to_string()).into_response()
}

/// `/alerts`, or with `?pool=base:0x...`, `?token=0x...&chain=base` or `?kind=range&wallet=0x...` already filled in.
pub async fn page(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let wallet = Some(q(&qm, "wallet").to_string()).filter(|w| is_evm(w)).or_else(|| cookie_wallet(&h).filter(|w| is_evm(w))).unwrap_or_default();
    let (mut start, mut found) = ("range", None);
    if !q(&qm, "pool").is_empty() {
        start = "pool";
        found = api_uncounted(&app, "pool_details", args(&[("pool", json!(q(&qm, "pool")))])).await.ok().and_then(|p| pool_row(&p));
    } else if !q(&qm, "token").is_empty() {
        start = "price";
        let chain = Some(q(&qm, "chain")).filter(|c| !c.is_empty()).unwrap_or("base");
        found = tokens(&app, q(&qm, "token"), chain).await.into_iter().next();
    } else if let Some(k) = ["price", "pool", "spike"].iter().find(|k| **k == q(&qm, "kind")) {
        start = k;
    }
    let mut pg = Page::new("LP Out of Range Alerts, Price and APR Alerts", "alerts", None);
    pg.canonical = Some("/alerts");
    pg.desc = Some("Get a free message when your LP goes out of range: Uniswap, Pancake, Aerodrome and more. Also alerts for token prices and pool APR. No account needed.");
    pg.tools.extend(["create_alert", "list_alerts", "delete_alert"]);
    pg.extra_js = Some(JS);
    ok(pg.render(&body(&wallet, crate::telegram::offered(), start, found.as_ref())), "no-store")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_element_of_the_script_is_on_the_page() {
        let h = body("", true, "price", None);
        for m in regex::Regex::new(r"\$\('([a-z-]+)'\)").unwrap().captures_iter(JS) {
            assert!(h.contains(&format!(r#"id="{}""#, &m[1])), "{}", &m[1]);
        }
        assert_eq!(h.matches("btn go").count(), 1);
        let off = body("", false, "price", None);
        assert!(!off.contains("Telegram") && off.contains("Create alert"));
    }

    #[test]
    fn what_comes_from_outside_is_escaped() {
        let f = pool_row(&json!({ "key": "base:0x1", "pair": "<b>-ETH", "dex": "PancakeSwap V3", "chain": "Base", "tvlUsd": null, "aprPct": null })).unwrap();
        assert_eq!(f["sub"], "Pancake V3 on Base, size not known, APR not known");
        let h = body("0x\"><script>", true, "pool", Some(&f));
        assert!(!h.contains("<script>") && !h.contains("<b>/ETH"));
        // A token without a price cannot be waited for.
        assert!(token_row(&json!({ "address": "0x1", "symbol": "A", "name": "Aa" }), "base", "Base", None).is_none());
        assert!(token_row(&json!({ "address": "0x1", "symbol": "A", "name": "Aa", "verified": false }), "base", "Base", Some(2.5)).unwrap()["sub"] == "Aa on Base, $2.5 now, not verified");
    }
}
