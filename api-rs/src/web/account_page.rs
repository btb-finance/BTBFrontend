//! `/account`: the API key page. Signed out it says what a key gives and how to get one; signed in it shows the keys,
//! what was called, the balance and the alerts. The code to copy stands on both and takes over a new key by itself.
//! Every number comes from `/api/v1/account` and `/api/v1/alerts`.

use super::*;

const STYLE: &str = "<style>.ak [hidden]{display:none!important}
.ak-in{display:grid;grid-template-columns:minmax(0,1fr) minmax(0,1fr);gap:clamp(24px,5vw,72px);align-items:center;padding:clamp(8px,3vh,32px) 0 18px}.ak-in h1{margin:0;font-size:var(--t-large);line-height:1.08;letter-spacing:var(--tight)}.ak-in p{margin:8px 0 16px;color:var(--mute);font-size:var(--t-head);line-height:1.5}.ak-go{display:grid;gap:10px;max-width:340px}.ak-go .btn{height:var(--ctl-l);font-size:var(--t-head);display:flex;align-items:center;justify-content:center;gap:10px}.ak-in .ak-code{margin:0}
.ak-h{display:flex;align-items:center;justify-content:space-between;gap:12px;min-height:var(--ctl);margin:0}.ak-h h2{margin:0;font-size:var(--t-title3);letter-spacing:var(--tight)}.ak-h .btn{height:var(--ctl);padding:0 16px;font-size:var(--t-sub)}
.ak-code{margin:0;border-radius:var(--r);background:var(--card);overflow:hidden}.ak-bar{display:flex;align-items:center;gap:2px;padding:0 8px;border-bottom:.5px solid var(--sep);overflow-x:auto;scrollbar-width:none}.ak-bar::-webkit-scrollbar{display:none}main .ak-bar button{flex:none;height:42px;min-height:0;padding:0 11px;border:0;border-radius:0;background:none;color:var(--mute);font-size:var(--t-sub);font-weight:400;box-shadow:none}main .ak-bar button.on{color:var(--text);font-weight:600;box-shadow:inset 0 -2px var(--text)}main .ak-bar button.cp{position:sticky;right:-8px;margin-left:auto;background:var(--card);color:var(--blue);font-weight:600}
main .ak-code pre.code{margin:0;padding:12px 16px;border:0;border-radius:0;background:none;max-width:none;min-height:0;white-space:pre-wrap;overflow-wrap:anywhere;font-size:var(--t-foot);line-height:1.7}
.ak-f{padding:16px 18px;display:flex;flex-wrap:wrap;gap:10px;align-items:center}.ak-f>:is(input,select,.tbf){flex:1 1 180px;min-width:0}main .ak-f input{height:var(--ctl);box-sizing:border-box;padding:0 16px;border:0;border-radius:999px;background:var(--fill);color:var(--text);font-size:var(--t-body)}main .ak-f .btn{flex:none;height:var(--ctl);padding:0 18px}.ak-f .picks{flex:1 1 300px;margin:0}.ak-f p{flex:1 1 100%;margin:0;color:var(--mute);font-size:var(--t-foot);line-height:1.5;overflow-wrap:anywhere}
.ak-box{border-radius:var(--r);background:var(--card);overflow:hidden}.ak-box .ak-f+.ak-f{border-top:.5px solid var(--sep)}.ak-n{padding:18px}.ak-n b{display:block}.ak-n .mono{display:block;margin:10px 0 14px;font-size:var(--t-body);line-height:1.5;overflow-wrap:anywhere}.ak-n small{color:var(--mute);font-size:var(--t-foot)}.ak-n div{display:flex;flex-wrap:wrap;gap:8px}.ak-n .btn{height:var(--ctl);padding:0 16px;display:inline-flex;align-items:center}
.ak-3{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));border-radius:var(--r);background:var(--card)}.ak-3>div{padding:12px 18px;min-width:0}.ak-3>div+div{border-left:.5px solid var(--sep)}.ak-3 small{display:block;color:var(--mute);font-size:var(--t-foot)}.ak-3 b{display:block;margin-top:4px;font-size:var(--t-title);line-height:1.15;font-weight:600;letter-spacing:var(--tight);font-variant-numeric:tabular-nums}
#in{display:grid;grid-template-columns:minmax(0,1fr) minmax(0,1fr);gap:12px 16px;align-items:start}.ak-c{display:grid;grid-template-columns:minmax(0,1fr);gap:12px}main .ak-t{justify-self:start;display:inline-flex;align-items:center;height:auto;min-height:36px;padding:0;border:0;background:none;color:var(--blue);font-size:var(--t-sub);font-weight:600}.ak .ql .r{font-size:var(--t-sub);color:var(--mute)}.ak .ql .r .btn{height:var(--ctl);padding:0 14px;font-size:var(--t-sub)}.ak .ql .r .tbf{width:auto}
@media (max-width:900px){#in{grid-template-columns:minmax(0,1fr)}.ak-in{grid-template-columns:minmax(0,1fr);gap:18px;padding-top:4px}.ak-go{max-width:none}}@media (max-width:640px){.ak-3>div{padding:10px 12px}.ak-3 b{font-size:var(--t-title3)}.ak-f>:is(input,select,.tbf,.btn,.picks){flex:1 1 100%}main .ak-f .btn{height:var(--ctl-l)}}
</style>";

const GOOGLE: &str = r##"<svg width="18" height="18" viewBox="0 0 48 48" aria-hidden="true"><path fill="#FFC107" d="M43.6 20.1H42V20H24v8h11.3A12 12 0 1 1 24 12c3 0 5.800 1.100 7.900 3l5.700-5.700A20 20 0 1 0 43.600 20.100z"/><path fill="#FF3D00" d="m6.300 14.700 6.600 4.800A12 12 0 0 1 24 12c3 0 5.800 1.100 7.900 3l5.700-5.700A20 20 0 0 0 6.300 14.700z"/><path fill="#4CAF50" d="M24 44c5.200 0 9.900-2 13.400-5.200l-6.200-5.200A12 12 0 0 1 12.700 28l-6.500 5A20 20 0 0 0 24 44z"/><path fill="#1976D2" d="M43.600 20.100H42V20H24v8h11.300a12 12 0 0 1-4.100 5.600l6.200 5.200C37 39.200 44 34 44 24c0-1.300-.1-2.700-.4-3.900z"/></svg>"##;

const JS: &str = r#"(()=>{const $=id=>document.getElementById(id),eth=window.ethereum;
const say=(t,k)=>{t&&window.toast&&window.toast(t,k)};
const h=t=>String(t==null?'':t).replace(/[&<>"']/g,c=>'&#'+c.charCodeAt(0)+';');
const api=async(p,o)=>{const r=await fetch(p,Object.assign({credentials:'same-origin',headers:{'content-type':'application/json'}},o||{}));const j=await r.json().catch(()=>({}));if(!r.ok){const e=new Error((typeof j.error==='string'&&j.error)||'That did not work. Try again.');e.status=r.status;throw e}return j};
const post=(p,b)=>api(p,{method:'POST',body:JSON.stringify(b)});
const usd=x=>'$'+Number(x||0).toLocaleString('en-US',{minimumFractionDigits:2,maximumFractionDigits:4});
const day=s=>new Date(s*1000).toLocaleDateString('en-US',{day:'numeric',month:'short',year:'numeric'}),at=s=>new Date(s*1000).toLocaleString('en-US',{day:'numeric',month:'short',hour:'2-digit',minute:'2-digit',hour12:false});
const row=(b,s,r)=>'<div><span><b>'+b+'</b>'+(s?'<small>'+s+'</small>':'')+'</span>'+(r?'<span class="r">'+r+'</span>':'')+'</div>';
/* The code box: one language at a time; Copy takes the one that shows. */
const box=$('code');box.addEventListener('click',e=>{const b=e.target.closest('[data-l]');if(!b)return;box.querySelectorAll('[data-l]').forEach(x=>{const on=x===b;x.classList.toggle('on',on);x.setAttribute('aria-pressed',on)});box.querySelectorAll('pre').forEach(p=>{p.hidden=p.id!=='c-'+b.dataset.l});box.querySelector('.cp').dataset.copy='c-'+b.dataset.l});
if($('signin')){$('signin').onclick=async()=>{if(!eth){say('No wallet found in this browser. Open this page in your wallet app, or sign in with Google.','err');return}
try{const[a]=await eth.request({method:'eth_requestAccounts'});const{message}=await api('/api/v1/auth/message?wallet='+a);say('Sign the free message in your wallet.');const s=await eth.request({method:'personal_sign',params:[message,a]});await post('/api/v1/auth/verify',{wallet:a,signature:s});location.reload()}catch(e){say(e.code===4001?'Cancelled in your wallet.':e.message,'err')}};return}
let W='',D=null,payTo='',all=false;
const calls=()=>{const u=D.usage;$('useh').hidden=$('use').hidden=!u.length;$('use').innerHTML=u.slice(0,all?u.length:6).map(x=>'<a href="/try?tool='+encodeURIComponent(x.tool)+'"><span><b>'+h(x.tool)+'</b><small>'+at(x.at)+'</small></span><span class="r">'+(x.costUsd?usd(x.costUsd):'Free')+'</span></a>').join('');$('all').hidden=all||u.length<7};
async function load(){try{D=await api('/api/v1/account')}catch(e){if(e.status===401){location.reload();return}say(e.message,'err');return}
W=D.account.wallet;$('bal').textContent=usd(D.account.balanceUsd);$('n').textContent=Number(D.last24h.calls||0).toLocaleString('en-US');$('spent').textContent=usd(D.last24h.spentUsd);
const k=D.keys||[];$('keys').innerHTML=k.length?k.map(x=>'<div><span><b>'+h(x.name)+'</b><small class="mono">'+h(x.prefix)+'••••••••</small><small>Made '+day(x.created||0)+'</small></span><span class="r"><button type="button" class="btn" data-rev="'+h(x.id)+'">Revoke</button></span></div>').join(''):row('No keys yet','A key is free and lifts the limit to 120 calls a minute.');
if(!k.length&&$('newkey').hidden)$('mkf').hidden=false;calls();
$('tops').innerHTML=D.topups.map(t=>row('+'+usd(t.usd),h((D.topup.chains.find(c=>c.chainId===t.chainId)||{}).chain||'')+', '+at(t.at),'<span class="mono">'+h(t.tx.slice(0,10))+'...</span>')).join('');$('tops').hidden=!D.topups.length;
const c=$('chain');if(!c.options.length)c.innerHTML=D.topup.chains.map(x=>'<option value="'+x.chainId+'" data-usdc="'+x.usdc+'">USDC on '+h(x.chain)+'</option>').join('');payTo=D.topup.payTo;$('payto').textContent=payTo;$('add').hidden=!D.topup.open;$('closed').hidden=D.topup.open;
try{$('heard').hidden=!!localStorage.getItem('btb-heard')}catch(_){}
window.__uiInit&&window.__uiInit();alerts()}
const NAMES={lp_range_change:'LP leaves or returns to its range',lp_out_of_range:'LP out of range',lp_back_in_range:'LP back in range',price_above:'Price above',price_below:'Price below',pool_apr_below:'Pool APR below',pool_apr_above:'Pool APR above'};
async function alerts(){try{const r=(await api('/api/v1/alerts?wallet='+encodeURIComponent(W))).alerts||[];$('als').hidden=!r.length;$('als').innerHTML=r.map(x=>row(h(NAMES[x.kind]||x.kind)+(x.threshold!=null?' '+h(x.threshold):''),h(x.token||x.pool||(x.token_id?'LP #'+x.token_id:'All LPs'))+', '+h(x.last_message||(x.positions&&x.positions.length===1?x.positions[0].state:'watching')),'<button type="button" class="btn" data-del="'+h(x.id)+'">Delete</button>')).join('')}catch(_){$('als').hidden=false;$('als').innerHTML=row('Alerts do not load right now','Try again in a minute.')}}
const show=(id,f)=>{const x=$(id);x.hidden=!x.hidden;if(!x.hidden){const i=x.querySelector(f||'input');i&&i.focus()}};
$('new').onclick=()=>show('mkf');$('add').onclick=()=>show('money');$('newal').onclick=()=>show('alf','select');
$('mkf').onsubmit=async e=>{e.preventDefault();const b=e.target.querySelector('button');b.disabled=true;try{const r=await post('/api/v1/account/key',{name:$('keyname').value.trim()}),o=location.origin,k=r.key,q=encodeURIComponent,b64=x=>btoa(JSON.stringify(x));
$('keyname').value='';$('mkf').hidden=true;$('newkey').hidden=false;$('fullkey').textContent=k;$('keyurl').textContent=o+'/?key='+k;
$('addc').href='https://claude.ai/customize/connectors?modal=add-custom-connector&connectorName=BTB%20Finance&connectorUrl='+q(o+'/?key='+k);
$('addg').href='cursor://anysphere.cursor-deeplink/mcp/install?name=btb-finance&config='+q(b64({url:o,headers:{'x-api-key':k}}));
$('addv').href='vscode:mcp/install?'+q(JSON.stringify({name:'btb-finance',type:'http',url:o,headers:{'x-api-key':k}}));
box.querySelectorAll('pre').forEach(p=>{p.textContent=p.textContent.replace(/YOUR_KEY|btb_[A-Za-z0-9_-]{16,}/g,k)});say('Key made. Copy it now.','ok');load()}catch(x){say(x.message,'err')}b.disabled=false};
$('all').onclick=()=>{all=true;calls()};
$('csv').onclick=()=>{const c='tool,cost_usd,time\n'+D.usage.map(x=>x.tool+','+(x.costUsd||0)+','+new Date(x.at*1000).toISOString()).join('\n'),a=document.createElement('a');a.href=URL.createObjectURL(new Blob([c],{type:'text/csv'}));a.download='btb-api-calls.csv';a.click()};
$('amts').onclick=e=>{const b=e.target.closest('[data-amt]');if(b){$('amt').value=b.dataset.amt;mark()}};
const mark=()=>$('amts').querySelectorAll('button').forEach(b=>b.classList.toggle('on',b.dataset.amt===$('amt').value));$('amt').oninput=mark;
$('pay').onsubmit=async e=>{e.preventDefault();const amt=parseFloat($('amt').value);if(!(amt>0)){say('Enter an amount.','err');return}if(!eth){say('No wallet found in this browser.','err');return}
const o=$('chain').selectedOptions[0],cid=Number(o.value),b=e.target.querySelector('[type=submit]');b.disabled=true;let tx='';
try{const[a]=await eth.request({method:'eth_requestAccounts'}),x='0x'+cid.toString(16);if((await eth.request({method:'eth_chainId'}))!==x)await eth.request({method:'wallet_switchEthereumChain',params:[{chainId:x}]});
const data='0xa9059cbb'+payTo.slice(2).toLowerCase().padStart(64,'0')+BigInt(Math.round(amt*1e6)).toString(16).padStart(64,'0');say('Confirm '+amt+' USDC in your wallet.');
tx=await eth.request({method:'eth_sendTransaction',params:[{from:a,to:o.dataset.usdc,data}]});$('txh').value=tx;say('Sent. Waiting for the network...');
for(let i=0;;i++){try{const r=await post('/api/v1/account/topup',{chainId:cid,tx});say(usd(r.creditedUsd)+' added to your balance.','ok');$('txh').value='';load();break}catch(y){if(!/confirmed yet/.test(y.message))throw y;if(i>=90){say('The network is slow. Press Add it in a minute, the transaction is filled in.');break}}await new Promise(r=>setTimeout(r,3000))}}catch(y){say(y.code===4001?'Cancelled in your wallet.':y.message,'err')}b.disabled=false};
$('claim').onsubmit=async e=>{e.preventDefault();const tx=$('txh').value.trim();if(!tx){say('Paste the transaction first.','err');return}try{const r=await post('/api/v1/account/topup',{chainId:Number($('chain').value),tx});say(usd(r.creditedUsd)+' added to your balance.','ok');$('txh').value='';load()}catch(x){say(x.message,'err')}};
const kind=()=>{const k=$('al-kind').value,p=k.startsWith('price'),a=k.startsWith('pool');$('al-target').placeholder=p?'Token on Base, name or address':a?'Pool, like base:0x...':'LP number, empty for all';$('al-n').hidden=k==='lp_back_in_range';$('al-n').placeholder=p?'Price in $':a?'APR in %':'Warn at % (optional)'};$('al-kind').onchange=kind;kind();
$('alf').onsubmit=async e=>{e.preventDefault();const k=$('al-kind').value,t=$('al-target').value.trim(),n=$('al-n').value.trim(),w=$('al-hook').value.trim(),b={kind:k,wallet:W};
if(k.startsWith('price')){b.token=t;b.chain='base';b.threshold=Number(n)}else if(k.startsWith('pool')){b.pool=t;b.threshold=Number(n)}else{if(t)b.tokenId=t;if(n&&k!=='lp_back_in_range')b.warnWithinPct=Number(n)}if(w)b.webhookUrl=w;
try{const r=await post('/api/v1/alerts',b);try{const m=JSON.parse(localStorage.getItem('btb-alert-keys')||'{}');m[r.alert.id]=r.manageKey;localStorage.setItem('btb-alert-keys',JSON.stringify(m))}catch(_){}e.target.reset();kind();$('alf').hidden=true;say('Alert added.','ok');alerts()}catch(x){say(x.message,'err')}};
/* Revoke and Delete ask once more on the button itself. */
$('in').addEventListener('click',async e=>{const b=e.target.closest('[data-rev],[data-del]');if(!b)return;if(!b.dataset.sure){const t=b.textContent;b.dataset.sure='1';b.textContent=b.dataset.rev?'Stop this key?':'Delete it?';setTimeout(()=>{delete b.dataset.sure;b.textContent=t},4000);return}
try{if(b.dataset.rev){await api('/api/v1/account/key/'+encodeURIComponent(b.dataset.rev),{method:'DELETE'});say('Key stopped.','ok');load()}else{let k='';try{k=JSON.parse(localStorage.getItem('btb-alert-keys')||'{}')[b.dataset.del]||''}catch(_){}if(!k){say('This alert was made in another place. Delete it there.','err');return}await api('/api/v1/alerts/'+encodeURIComponent(b.dataset.del),{method:'DELETE',headers:{'x-alert-key':k}});alerts()}}catch(x){say(x.message,'err')}});
$('from').onchange=async e=>{const v=e.target.value;if(!v)return;$('heard').hidden=true;try{localStorage.setItem('btb-heard','1')}catch(_){}try{await post('/api/v1/account/heard',{from:v});say('Thank you.','ok')}catch(_){}};
$('logout').onclick=async()=>{try{await post('/api/v1/auth/logout',{})}catch(_){}location.reload()};load()})();"#;

/// The same call in each language; `YOUR_KEY` becomes a new key as soon as one is made.
fn code_box(base: &str) -> String {
    let url = format!("{base}/api/v1/pools?chain=base&limit=5");
    let all = [
        ("curl", "curl", format!("curl '{url}' \\\n  -H 'x-api-key: YOUR_KEY'")),
        ("js", "JavaScript", format!("const res = await fetch('{url}', {{\n  headers: {{ 'x-api-key': 'YOUR_KEY' }}\n}});\nconst {{ pools }} = await res.json();")),
        ("py", "Python", format!("import requests\n\nurl = '{url}'\nkey = {{'x-api-key': 'YOUR_KEY'}}\npools = requests.get(url, headers=key).json()['pools']")),
        ("mcp", "MCP", format!("{{\n  \"mcpServers\": {{\n    \"btb\": {{\n      \"url\": \"{base}\",\n      \"headers\": {{ \"x-api-key\": \"YOUR_KEY\" }}\n    }}\n  }}\n}}")),
    ];
    let tabs: String = all.iter().enumerate().map(|(i, (id, name, _))| format!(r#"<button type="button" data-l="{id}" aria-pressed="{}"{}>{name}</button>"#, i == 0, if i == 0 { r#" class="on""# } else { "" })).collect();
    let texts: String = all.iter().enumerate().map(|(i, (id, _, t))| format!(r#"<pre class="code" id="c-{id}"{}>{}</pre>"#, if i == 0 { "" } else { " hidden" }, esc(t))).collect();
    format!(r#"<div class="ak-code" id="code"><div class="ak-bar">{tabs}<button type="button" class="cp" data-copy="c-curl">Copy</button></div>{texts}</div>"#)
}

fn links() -> &'static str {
    r#"<div class="ql"><a href="/docs"><span><b>Docs</b><small>What every call does</small></span></a><a href="/try"><span><b>Try it</b><small>Run a call in the browser</small></span></a><a href="/developers"><span><b>Connect an AI</b><small>Claude, ChatGPT, Cursor and others</small></span></a><a href="/pricing"><span><b>Pricing</b><small>What a call costs past the free limit</small></span></a></div>"#
}

fn signed_out(base: &str) -> String {
    format!(
        r#"{STYLE}<div class="ak"><section class="ak-in"><div><h1>Get a free API key</h1><p>120 calls a minute. No card needed.</p><div class="ak-go"><a class="btn go" href="/api/v1/auth/google">{GOOGLE}Continue with Google</a><button type="button" id="signin" class="btn">Connect wallet</button></div></div>{}</section>{}</div>"#,
        code_box(base), links()
    )
}

fn signed_in(base: &str, who: &str) -> String {
    let (name, how) = match who.strip_prefix("email:") {
        Some(mail) => (esc(mail), "Signed in with Google"),
        None => (esc(who), "Signed in with your wallet"),
    };
    let heard: String = crate::stats::HEARD.iter().map(|x| format!(r#"<option value="{0}">{0}</option>"#, esc(x))).collect();
    let amounts: String = [5, 10, 25, 50, 100].map(|a| format!(r#"<button type="button" data-amt="{a}"{}>${a}</button>"#, if a == 10 { r#" class="on""# } else { "" })).concat();
    let wait = r#"<div><span><b>Loading</b><small>One moment</small></span></div>"#;
    format!(
        r#"{STYLE}<h1 class="sr">API keys</h1><div class="ak"><div id="in"><div class="ak-c">
<div class="ak-h"><h2>API keys</h2><button type="button" class="btn go" id="new">New key</button></div>
<div class="ak-box ak-n" id="newkey" hidden><b>Your new key</b><small>Copy it now. We show it only once.</small><span class="mono" id="fullkey"></span><div><button type="button" class="btn go" data-copy="fullkey">Copy key</button><a class="btn" id="addc" target="_blank" rel="noopener noreferrer">Add to Claude</a><a class="btn" id="addg">Add to Cursor</a><a class="btn" id="addv">Add to VS Code</a><button type="button" class="btn" data-copy="keyurl">Copy address for other AI apps</button></div><span id="keyurl" hidden></span></div>
<form class="ak-box ak-f" id="mkf" hidden><input id="keyname" aria-label="Name of the key" placeholder="Name, like My bot" maxlength="40" autocomplete="off"><button type="submit" class="btn go">Create key</button></form>
<div class="ql" id="keys">{wait}</div>
<div class="ak-3"><div><small>Calls, 24 hours</small><b id="n">0</b></div><div><small>Spent, 24 hours</small><b id="spent">$0.00</b></div><div><small>Balance</small><b id="bal">$0.00</b></div></div>
{code}
</div><div class="ak-c">
<div class="ak-h" id="useh" hidden><h2>Recent calls</h2><button type="button" class="ak-t" id="csv">Export CSV</button></div>
<div class="ql" id="use" hidden></div><button type="button" class="ak-t" id="all" hidden>Show all</button>
<div class="ql"><div><span><b>120 calls a minute are free</b><small>Only calls past that use your balance. <a href="/pricing">Prices</a></small></span><span class="r"><button type="button" class="btn" id="add">Add money</button></span></div><div id="closed" hidden><span><b>Adding money is not open right now</b><small>The free limit works as always.</small></span></div></div>
<div class="ak-box" id="money" hidden><form class="ak-f" id="pay"><div class="picks" id="amts" role="group" aria-label="Amount">{amounts}</div><input id="amt" inputmode="decimal" aria-label="Amount in USDC" value="10" autocomplete="off"><select id="chain" aria-label="Network"></select><button type="submit" class="btn go">Send USDC</button><p>1 USDC adds $1.00. It goes from your wallet to <span class="mono" id="payto"></span></p></form>
<form class="ak-f" id="claim"><input id="txh" aria-label="Transaction" placeholder="Sent already? Paste the transaction" autocomplete="off" spellcheck="false"><button type="submit" class="btn">Add it</button></form></div>
<div class="ql" id="tops" hidden></div>
<div class="ql"><div><span><b>Alerts</b><small>We check every 5 minutes and call your webhook.</small></span><span class="r"><button type="button" class="btn" id="newal">New alert</button></span></div></div>
<form class="ak-box ak-f" id="alf" hidden><select id="al-kind" aria-label="Alert me when"><option value="lp_range_change">LP leaves or returns to its range</option><option value="lp_out_of_range">LP goes out of range</option><option value="lp_back_in_range">LP is back in range</option><option value="price_above">Token price goes above</option><option value="price_below">Token price goes below</option><option value="pool_apr_below">Pool APR falls below</option><option value="pool_apr_above">Pool APR rises above</option></select><input id="al-target" aria-label="Token, pool or LP" autocomplete="off"><input id="al-n" inputmode="decimal" aria-label="Limit" autocomplete="off"><input id="al-hook" type="url" aria-label="Webhook address" placeholder="Webhook (optional)" autocomplete="off"><button type="submit" class="btn go">Add alert</button></form>
<div class="ql" id="als" hidden></div>
<div class="ql"><div><span><b>{name}</b><small>{how}</small></span><span class="r"><button type="button" class="btn" id="logout">Sign out</button></span></div><div id="heard" hidden><span><b>How did you find us?</b><small>We only count the answer, without your account.</small></span><span class="r"><select id="from" data-row aria-label="How did you find us"><option value="">Choose</option>{heard}</select></span></div></div>
</div>
</div></div>"#,
        code = code_box(base)
    )
}

pub async fn account(h: HeaderMap) -> Response {
    let mut pg = Page::new("API keys", "account", None);
    pg.noindex = true;
    pg.extra_js = Some(JS);
    let base = crate::base_url(&h);
    let body = match crate::accounts::session_wallet(&h) { Some(w) => signed_in(&base, &w), None => signed_out(&base) };
    ok(pg.render(&body), "no-store")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_and_no_raw_account_name() {
        let c = code_box("https://btb.finance");
        assert_eq!((c.matches("<pre").count(), c.matches("YOUR_KEY").count(), c.matches(" hidden>").count()), (4, 4, 3));
        let h = signed_in("https://btb.finance", "email:a<b>@x.com");
        assert!(h.contains("<b>a&lt;b&gt;@x.com</b>") && !h.contains("email:"));
        // Every element the script takes by its id is on the page it runs on.
        let ids = regex::Regex::new(r"\$\('([a-z-]+)'\)").unwrap();
        for m in ids.captures_iter(JS).filter(|m| &m[1] != "signin") { assert!(h.contains(&format!(r#"id="{}""#, &m[1])), "{}", &m[1]); }
        assert!(signed_out("https://btb.finance").contains(r#"id="signin""#));
    }
}
