//! The Swap pages: Swap (`/swap`) and Bridge (`/swap/bridge`).
//!
//! Every number comes from an API tool: `quote_swap` and `build_swap` for swaps, `build_bridge` and `bridge_status` for
//! bridges. Nothing is signed or sent here: a button builds the transaction and sends the person to its sign link.

use super::*;

pub(super) const STYLE: &str = r#"<style>
.dtabs{display:flex;gap:8px;margin:16px 0 4px}.dtabs a{padding:8px 16px;border-radius:999px;border:1px solid var(--line2);color:var(--soft);font-weight:600}.dtabs a.on{background:var(--card2);color:var(--text);border-color:var(--mute)}
.swapbox{display:grid;grid-template-columns:minmax(0,1fr);gap:12px;max-width:520px;margin:12px 0}
.fld{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:12px 16px}.fld>label{display:block;color:var(--mute);font-size:var(--t-foot);text-transform:none;letter-spacing:0;margin-bottom:8px}
.fld .rw{display:flex;gap:12px;align-items:center}.fld input,.fld select{background:transparent!important;border:0!important;box-shadow:none!important;color:var(--text);padding:0!important;height:auto!important;min-height:0!important;outline:none;border-radius:0!important;width:100%}
.fld input.big{font-size:var(--t-title2);font-weight:600;font-family:var(--font);font-variant-numeric:tabular-nums}.fld input.tk{max-width:44%;text-align:right;font-size:var(--t-title3);font-weight:600;text-transform:none}.fld select{font-size:var(--t-title3);font-weight:600;font-family:inherit}
.chips{display:flex;gap:8px;flex-wrap:wrap;margin-top:12px}.chips a{padding:3px 12px;border:1px solid var(--line2);border-radius:999px;font-size:var(--t-foot);color:var(--soft)}.chips a.on{background:var(--card2);color:var(--text)}
.fh{display:flex;justify-content:space-between;align-items:center;gap:8px;margin-bottom:8px}.fh label{margin:0!important;white-space:nowrap}.swapbox .fh{flex-wrap:wrap}#br-box .fh{justify-content:flex-start}.fh a{color:var(--blue);font-weight:600;margin-left:8px}
.bcs{width:auto!important;max-width:65%;font-size:var(--t-sub)!important;font-weight:600!important;padding:4px 10px!important;border:1px solid var(--line2)!important;border-radius:999px!important;background:var(--card2)!important;color:var(--text)!important;cursor:pointer}
.fld .big{font-size:var(--t-title);font-weight:600;font-family:var(--font);font-variant-numeric:tabular-nums;flex:1;min-width:0;overflow-wrap:anywhere}.fld .big.dim{color:var(--mute)}@media (max-width:360px){.fld .big,.fld input.big{font-size:var(--t-title3)}}
.tkb{flex:none;display:inline-flex;align-items:center;gap:8px;height:40px;padding:0 12px 0 8px;border-radius:999px;border:0;background:var(--fill);color:var(--text);font-weight:600;font-size:var(--t-head);cursor:pointer;font-family:inherit}.tkb:hover{background:var(--fill2)}
.cl{color:var(--mute);font-weight:400;text-transform:none;letter-spacing:0;margin-left:4px}
.qdet{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:0 16px;margin:8px 0}.qdet summary{display:flex;justify-content:space-between;align-items:center;gap:12px;padding:12px 0;cursor:pointer;list-style:none;color:var(--soft);font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-sub)}.qdet summary::-webkit-details-marker{display:none}.qdet[open] summary .chev{transform:rotate(-135deg)}.qdet .qr:last-of-type{border-bottom:0}
.cnt{color:var(--mute);font-weight:400;margin-left:4px}
.swmsg{min-height:18px;text-align:center;color:var(--soft);font-size:var(--t-sub);margin-top:-2px;overflow-wrap:anywhere}.swmsg.ok{color:var(--green)}.swmsg.err{color:var(--red)}
.chips2{display:flex;flex:none;gap:8px;overflow-x:auto;scrollbar-width:none;padding:12px 12px 2px}.chips2::-webkit-scrollbar{display:none}.chips2 button{flex:none;white-space:nowrap;padding:8px 12px;border:0;border-radius:999px;background:var(--fill);color:var(--soft);font:inherit;font-size:var(--t-sub);font-weight:600;cursor:pointer;height:auto!important;min-height:0!important}.chips2 button.on{background:var(--blue-soft);color:var(--blue)}.chips2 i{font-style:normal;color:var(--mute);margin-left:8px;font-weight:400}
.pktabs{display:flex;flex:none;gap:2px;margin:10px 12px 4px;padding:3px;border-radius:999px;background:var(--fill)}.pktabs button{flex:1;padding:7px 12px;border:0;border-radius:999px;background:none;color:var(--soft);font:inherit;font-size:var(--t-sub);font-weight:600;cursor:pointer;height:auto!important;min-height:0!important}.pktabs button.on{background:var(--seg);color:var(--text)}
.chev{width:7px;height:7px;border-right:2px solid var(--mute);border-bottom:2px solid var(--mute);transform:rotate(45deg) translateY(-2px);display:inline-block}
.pick{position:fixed;inset:0;z-index:90;background:rgba(0,0,0,.55);display:flex;align-items:flex-end;justify-content:center}.pick[hidden]{display:none}
.pk{width:min(520px,100%);max-height:82vh;background:var(--card2);border:1px solid var(--line2);border-radius:var(--r) var(--r) 0 0;display:flex;flex-direction:column;overflow:hidden}
.pkh{display:flex;gap:8px;padding:12px;border-bottom:1px solid var(--line)}.pkh input{flex:1;min-width:0;height:44px!important;padding:0 16px!important;background:var(--fill)!important;border:0!important;border-radius:999px!important;color:var(--text);font-size:var(--t-head)}.pkh .btn{height:44px}
#sw-list{overflow:auto;padding:4px 8px 16px}.ph2{padding:12px 12px 4px;color:var(--mute);font-size:var(--t-foot);text-transform:none;letter-spacing:0}
.trow{display:flex;justify-content:space-between;align-items:center;gap:12px;width:100%;height:auto!important;min-height:58px;padding:12px 12px;line-height:1.3;border:0;background:none;color:var(--text);border-radius:var(--r-in);cursor:pointer;font:inherit;text-align:left}.trow:hover{background:var(--card)}
.trow .ti{position:relative;flex:none;width:36px;height:36px;border-radius:50%;background:var(--card2);overflow:hidden;display:inline-flex;align-items:center;justify-content:center}.trow .ti em{font-style:normal;font-size:var(--t-foot);font-weight:600;color:var(--mute)}.trow .ti img{position:absolute;inset:0;width:100%;height:100%;object-fit:cover;background:#fff}.trow .tl{flex:1;min-width:0}.trow .tl,.trow .tr{display:block}.trow b{display:block;font-size:var(--t-head);font-weight:600}.trow i{display:block;margin-top:1px;font-style:normal;color:var(--mute);font-size:var(--t-foot)}.trow .tr{text-align:right;font-family:var(--font);font-variant-numeric:tabular-nums}.trow .tr b{font-weight:400}
.flip{justify-self:center;margin:-4px 0;padding:4px 16px;border:0;border-radius:999px;background:var(--fill);color:var(--soft);font-weight:600}
.qcard{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:8px 16px;max-width:520px;margin:8px 0}
.qr{display:flex;justify-content:space-between;align-items:baseline;gap:12px;padding:12px 0;border-bottom:1px solid var(--line)}.qr:last-of-type{border-bottom:0}.qr span{color:var(--mute);font-size:var(--t-sub)}.qr b{font-family:var(--font);font-variant-numeric:tabular-nums;font-weight:600;text-align:right;overflow-wrap:anywhere}.qr i{font-style:normal;color:var(--mute);font-size:var(--t-foot);margin-left:8px;font-family:var(--font);font-variant-numeric:tabular-nums}
.qbig b{font-size:var(--t-title3)}.qcard .btn{width:100%;margin:12px 0 8px;height:var(--ctl-l);font-size:var(--t-head)}
.warnbox{max-width:520px;margin:8px 0}
.trk{display:flex;gap:8px;max-width:520px;margin-top:12px}.trk input{flex:1;min-width:0}
@keyframes pfp{0%,100%{opacity:.35}50%{opacity:.75}}.skel{background:var(--card2);border-radius:var(--r-in);animation:pfp 1.2s ease-in-out infinite}
/* The token sheet keeps one size, so the search box stays put whatever the list holds; on desktop it sits in the middle. */
#sw-sheet .pk{height:min(640px,82vh)}#sw-sheet #sw-list{flex:1;min-height:0}
@media (min-width:1001px){#sw-sheet{align-items:center}#sw-sheet .pk{border-radius:var(--r)}.swapbox{margin-top:12px}.dtabs{margin-top:12px}}
@media (min-width:641px){.swapbox,.qcard,.trk,.warnbox,.dtabs{margin-left:auto;margin-right:auto}.dtabs{max-width:520px}}
.tkb .ti{width:24px;height:24px;margin-right:0;vertical-align:middle;position:relative;display:inline-flex;align-items:center;justify-content:center;border-radius:50%;background:var(--card2);overflow:hidden}.tkb .ti em{font-style:normal;font-size:var(--t-cap2);font-weight:600;color:var(--mute)}.tkb .ti img{position:absolute;inset:0;width:100%;height:100%;object-fit:cover;background:#fff}
@media (max-width:640px){.swapbox,.qcard,.trk,.warnbox{max-width:none}.dtabs{margin-top:12px}}
/* Swap and Bridge are one design: a label, the amount with its token, then a quiet line with quick parts and the balance. */
.swapbox .fld{padding:14px 16px 12px}.swapbox .fh{min-height:22px;margin-bottom:6px}#br-box .fh{min-height:36px}#br-box .fh .tbp{height:34px}.swapbox .rw{min-height:44px}.swapbox .btn.go{height:50px}.swapbox .fld :is(input.big,.big){font-size:var(--t-title);line-height:1.2}.swapbox .fld .big{white-space:nowrap;overflow:hidden;overflow-wrap:normal}
.fb{display:flex;align-items:center;justify-content:space-between;gap:12px;min-height:30px;margin-top:8px;color:var(--mute);font-size:var(--t-foot);font-variant-numeric:tabular-nums;white-space:nowrap}.fb:empty,.fb:has(>span:only-child:empty){display:none}.bl{flex:0 1 auto;min-width:0;margin-left:auto;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;color:var(--soft);font-size:var(--t-sub);font-variant-numeric:tabular-nums}.swapbox .fh{flex-wrap:nowrap!important}
.fq{display:flex;gap:6px;flex:none}.fq button{position:relative;display:inline-flex;align-items:center;height:28px!important;min-height:0!important;padding:0 11px;border:0;border-radius:999px;background:var(--fill);color:var(--blue);font:600 var(--t-foot)/1 var(--font);cursor:pointer}.fq button::before{content:"";position:absolute;inset:-7px -3px}.fq button:hover{background:var(--fill2)}
.cl{margin-left:0!important}#sw .swapbox{margin-top:16px}
#sw-sheet{background:rgba(0,0,0,.4)}#sw-sheet .pk{background:var(--sh);border:0}#sw-sheet .pkh{display:grid;grid-template-columns:32px 1fr 32px;align-items:center;gap:12px 0;padding:14px 16px 4px;border:0}.pkh>b{grid-column:2;text-align:center;font-size:var(--t-head);font-weight:600}
.pkh .pkx{display:inline-flex;align-items:center;justify-content:center;width:32px;height:32px!important;min-height:0!important;padding:0;border:0;border-radius:50%;background:var(--fill);color:var(--soft);cursor:pointer}.pkx svg{width:15px;height:15px}#sw-sheet .pkh input{grid-column:1/-1;width:100%;height:40px!important;min-height:0!important}
#sw-sheet .chips2{padding:10px 16px 2px}#sw-sheet .pktabs{margin:10px 0 0}#sw-sheet #sw-list{padding:0 16px 20px}#sw-sheet .ph2{padding:16px 16px 6px}
.tg{border-radius:var(--r);background:var(--cell);overflow:hidden}.tg .trow{position:relative;min-height:60px;padding:9px 16px;border-radius:0}.tg .trow:hover{background:var(--fill)}.tg .trow+.trow::before{content:"";position:absolute;top:0;left:64px;right:0;height:.5px;background:var(--sep)}
.tg .tl b,.tg .tl i{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.tg .tr{flex:none;white-space:nowrap}.tg .trow .tl b{font-weight:400}.tg [data-k=more] b{color:var(--blue)}
</style>"#;

/// Sends a built plan's steps to the person's own wallet: one batched confirmation (EIP-5792) when the wallet can, otherwise
/// each step in turn. Shared by Swap and the pool Add liquidity panel. Throws on any failure; code 4001 is a cancel.
pub(super) const RUN_JS: &str = r##"/* Can this wallet send several steps in one confirmation? No answer in 3 seconds counts as no. Asked once per wallet and network. */
if(!window.btbCan)(function(){var known={};window.btbCan=async function(chain){var eth=window.__eth();if(!eth)return false;var cid='0x'+Number(chain).toString(16);
try{var a=(await eth.request({method:'eth_accounts'}))[0];if(!a)return false;var k=a+cid,o=known[k];if(!o||Date.now()-o.at>300000)o=known[k]={at:Date.now(),p:look(eth,a,cid)};return await o.p}catch(_){return false}};
var look=async function(eth,a,cid){try{
var caps=await Promise.race([eth.request({method:'wallet_getCapabilities',params:[a]}),new Promise(function(r){setTimeout(function(){r(null)},3000)})]);
var c=caps&&(caps[cid]||caps[parseInt(cid,16)]||caps['0x0']);return !!(c&&((c.atomic&&(c.atomic.status==='supported'||c.atomic.status==='ready'))||(c.atomicBatch&&c.atomicBatch.supported)))}catch(_){return false}}})();
/* The steps for a press, built and dry run a moment before it: btbReady while the person still looks at the numbers, btbPlan
   on the press. Kept for 20 seconds, for the wallet they were built for, and used once; anything older is built again. */
if(!window.btbPlan)(function(){var kept={},id=function(u){return u+(document.cookie.match(/btb_(?:wallet|sol)=[^;]*/g)||[]).join()};
var ask=function(u){return fetch(u,{credentials:'same-origin',cache:'no-store'}).then(function(x){return x.json().then(function(P){if(!x.ok)throw new Error(P.error||'Could not prepare it. Try again.');return P})})};
window.btbReady=function(u){var k=id(u),o=kept[k];if(o&&Date.now()-o.at<15000)return;kept={};o=kept[k]={at:Date.now(),p:ask(u)};o.p.catch(function(){if(kept[k]===o)delete kept[k]})};
window.btbPlan=async function(u){var o=kept[id(u)];kept={};if(o&&Date.now()-o.at<20000){try{var P=await o.p;P.born=o.at;return P}catch(_){}}var at=Date.now(),N=await ask(u);N.born=at;return N}})();
if(!window.btbRun)window.btbRun=async function(P,ui){
var hx=function(v){v=String(v||'0');return v.indexOf('0x')===0?v:'0x'+BigInt(v).toString(16)},sleep=function(t){return new Promise(function(r){setTimeout(r,t)})};
var short=function(v){return v.slice(0,6)+'...'+v.slice(-4)};
var post=function(u,b){return fetch(u,{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify(b)}).catch(function(){})};
var eth=window.__eth();if(!eth)throw new Error('No wallet found in this browser. Open this page in your wallet app.');
/* A wallet that has not answered yet is often locked, or its window is behind this one. */
var ask=async function(q){var t=setTimeout(function(){ui.say('Open your wallet to go on. It may be locked or behind this window.')},7000);try{return await eth.request(q)}finally{clearTimeout(t)}};
var a=(await ask({method:'eth_requestAccounts'}))[0];if(!a||a.toLowerCase()!==P.wallet.toLowerCase())throw new Error('Switch your wallet to '+short(P.wallet)+' and try again.');
var cid='0x'+Number(P.chainId).toString(16);if((await eth.request({method:'eth_chainId'}))!==cid){ui.go('Switch network in wallet',true);await ask({method:'wallet_switchEthereumChain',params:[{chainId:cid}]})}
/* The route was just built for this press: only one that has waited (a slow approval) is fetched again. */
var born=P.born||Date.now(),early={},renew=async function(st){var fr=await fetch('/api/v1/sign/fresh/'+P.token+'/'+st.n);var fj=await fr.json();if(!fr.ok)throw new Error((fj.error&&fj.error.message)||'Could not refresh the swap');if(fj.changed)throw new Error(fj.changed+' Nothing was sent for this step. Press again for the new price.');return Object.assign({},st,{to:fj.to,data:fj.data,value:fj.value})};
var fresh=async function(st){if(!st.swap||Date.now()-born<45000)return st;var o=early[st.n];if(o&&Date.now()-o.at<30000){try{return await o.p}catch(_){}}ui.go('Refreshing price...',true);return renew(st)};
/* Waits for a transaction. The swap after it is priced again meanwhile, so its confirmation opens at once. */
var mined=async function(h,next){var t0=Date.now(),main=Number(P.chainId)===1,told=false;while(Date.now()-t0<300000){var rc=await eth.request({method:'eth_getTransactionReceipt',params:[h]}).catch(function(){return null});if(rc)return rc;
 if(!told&&Date.now()-t0>2500){told=true;ui.say('Sent. Waiting for the network'+(main?': Ethereum makes a block every 12 seconds.':'.')+(next?' The next step opens by itself.':''))}
 if(next&&next.swap&&Date.now()-born>30000&&(!early[next.n]||Date.now()-early[next.n].at>25000)){early[next.n]={at:Date.now(),p:renew(next)};early[next.n].p.catch(function(){})}
 await sleep(Date.now()-t0<60000?600:2000)}return null};
var batched=false;
if(P.steps.length>1&&!P.oneByOne){var can=await window.btbCan(P.chainId);
 if(can){try{var calls=[];for(var j=0;j<P.steps.length;j++){var sj=await fresh(P.steps[j]);calls.push({to:sj.to,data:sj.data||'0x',value:hx(sj.value)})}
  ui.go('Confirm in wallet',true);ui.say(P.steps.length+' steps, one confirmation');
  var sent=await ask({method:'wallet_sendCalls',params:[{version:'2.0.0',from:a,chainId:cid,atomicRequired:true,calls:calls}]});var bid=sent&&sent.id?sent.id:sent;
  ui.go('Confirming on chain...',true);ui.say('Sent. Waiting for it to confirm.');var fin=null;
  for(var k=0;k<190;k++){var stt=await eth.request({method:'wallet_getCallsStatus',params:[bid]}).catch(function(){return null});if(stt&&stt.status>=200){fin=stt;break}await sleep(k<60?600:2000)}
  if(!fin)throw new Error('Still pending in your wallet. Check your wallet for the result.');if(fin.status!==200)throw new Error('The transaction failed on chain.');
  var rc2=fin.receipts||[],th=(rc2[rc2.length-1]||{}).transactionHash;if(th&&ui.sent)ui.sent(th);if(th)P.steps.forEach(function(x){post('/api/v1/sign-status',{id:P.id,step:x.n,hash:th,batch:true})});
  batched=true}catch(e){if((e&&e.code===4001)||!/not support|unsupported|unknown method|4200|5710|5740|5750|-32601/i.test(((e&&e.message)||'')+' '+((e&&e.code)||'')))throw e}}}
if(!batched)for(var i=0;i<P.steps.length;i++){var st=await fresh(P.steps[i]);
 ui.go(P.steps.length>1?('Confirm '+(i+1)+' of '+P.steps.length+' in wallet'):'Confirm in wallet',true);ui.say(P.steps[i].label||'');
 var h=await ask({method:'eth_sendTransaction',params:[{from:a,to:st.to,data:st.data||'0x',value:hx(st.value)}]});
 if(ui.sent)ui.sent(h);post('/api/v1/sign-status',{id:P.id,step:st.n,hash:h,safe:false});ui.go('Confirming on chain...',true);ui.say('Sent. Waiting for it to confirm.');
 var rc=await mined(h,P.steps[i+1]);if(!rc)throw new Error('Still not confirmed. Check your wallet for the result before you press again.');if(rc.status==='0x0')throw new Error('The transaction failed on chain. Nothing after it was sent.')}
if(window.toast)window.toast('Confirmed on chain','ok');return true};
/* Amounts and balances, the same on Swap and Bridge: what you get and long amounts are cut, never rounded up; a long one gets
   smaller letters; the balance stands at the top right with quick parts of it under the amount. */
if(!window.btbBal)window.btbBal=(function(){var $=function(i){return document.getElementById(i)};
var fmt=function(x){var n=parseFloat(x);if(!(n>0))return '0';if(n>=1)return (Math.floor(n*100+1e-6)/100).toLocaleString('en-US',{maximumFractionDigits:2});if(n<1e-8)return '<0.00000001';return n.toLocaleString('en-US',{maximumSignificantDigits:4,maximumFractionDigits:12})};
var money=function(x){var n=parseFloat(x)||0;return n>0&&n<.01?'<$0.01':'$'+n.toLocaleString('en-US',{minimumFractionDigits:2,maximumFractionDigits:2})};
var got=function(x){var n=parseFloat(String(x).replace(/,/g,''));if(!(n>0))return '0';var d=n>=1000?2:n>=1?4:Math.min(18,5-Math.floor(Math.log10(n))),k=Math.pow(10,d);return (Math.floor(n*k+1e-6)/k).toLocaleString('en-US',{maximumFractionDigits:d})};
var fit=function(id){var e=$(id);if(!e)return;e.style.fontSize='';var z=parseFloat(getComputedStyle(e).fontSize);while(e.scrollWidth>e.clientWidth+1&&z>15){z-=1;e.style.setProperty('font-size',z+'px','important')}};
var bal=function(t,known){return t?'Balance '+fmt(t.balance):known?'Balance 0':''};
var foot=function(t){if(!t)return '';return '<span class="fq">'+(t.parts?'<button type="button" data-part="0">25%</button><button type="button" data-part="1">50%</button>':'')+'<button type="button" data-part="max">Max</button></span>'};
var part=function(t,k){return String(k!=='max'&&t.parts?t.parts[k]:t.max!=null?t.max:t.balance)};
var view=function(x){var m=String(x).match(/^(\d+)\.(\d+)$/);if(!m||String(x).length<10)return x;var k=/^0+$/.test(m[1])?m[2].match(/^0*/)[0].length+6:Math.max(2,8-m[1].length);return (m[1]+'.'+m[2].slice(0,k)).replace(/\.?0+$/,'')};
return {fmt:fmt,money:money,got:got,fit:fit,bal:bal,foot:foot,part:part,view:view}})();
/* The coins of the connected wallet. A wallet that is still being read is asked for again, every 1.5 seconds and then every 4, for a minute, until
   every network answered. `use` gets the coins and whether that is all of them. A new call ends the one before it. */
if(!window.btbTokens)(function(){var turn=0;window.btbTokens=function(el,url,use){var me=++turn,tries=0;
var again=function(){if(tries++<20)setTimeout(look,tries<9?1500:4000)},look=function(){if(me!==turn||!document.contains(el))return;
 fetch(url,{credentials:'same-origin',cache:'no-store'}).then(function(r){return r.json()}).then(function(d){if(me!==turn||!document.contains(el))return;var part=d.state==='loading'||d.state==='partial',t=d.tokens||[];use(t,t.length>0&&!part);if(part)again()}).catch(again)};look()}})();
/* Newest prices while a page is open and seen: one small answer every 12 seconds, none while the tab is hidden, and the end
   when the page is left. A server that does not answer is asked half as often. */
if(!window.btbLive)window.btbLive=function(el,url,use){var t=0,busy=false;
function off(){clearTimeout(t);document.removeEventListener('visibilitychange',seen)}
function next(ms){clearTimeout(t);if(!document.hidden)t=setTimeout(look,ms)}
function look(){if(!document.contains(el)){off();return}if(document.hidden||busy)return;var u=url();if(!u){next(3000);return}busy=true;var wait=12000;
 fetch(u,{credentials:'same-origin',cache:'no-store'}).then(function(r){if(!r.ok)throw 0;return /json/.test(r.headers.get('content-type')||'')?r.json():r.text()}).then(function(d){if(document.contains(el))use(d,u)}).catch(function(){wait=24000}).then(function(){busy=false;next(wait)})}
function seen(){if(!document.contains(el))off();else if(document.hidden)clearTimeout(t);else next(300)}
document.addEventListener('visibilitychange',seen);next(1500)};
/* Puts an answer's texts and bar widths where their names are; what did not change is not touched. */
if(!window.btbPut)window.btbPut=function(el,d){var l=d.l||{},w=d.w||{};
el.querySelectorAll('[data-l]').forEach(function(x){var v=l[x.dataset.l];if(v!=null&&x.__v!==v){if(x.innerHTML!==v)x.innerHTML=v;x.__v=v}});
el.querySelectorAll('[data-w]').forEach(function(x){var v=w[x.dataset.w];if(v!=null)x.style.width=v})};"##;

pub(super) fn tabs(active: &str) -> String {
    let t = |href: &str, label: &str, id: &str| format!(r#"<a href="{href}"{}>{label}</a>"#, if active == id { r#" class="on""# } else { "" });
    format!(r#"<div class="dtabs">{}{}</div>"#, t("/swap", "Swap", "swap"), t("/swap/bridge", "Bridge", "bridge"))
}

fn chain_select(id: &str, name: &str, cur: &str, list: &[(String, String)]) -> String {
    let opts: String = list.iter().map(|(v, l)| format!(r#"<option value="{}"{}>{}</option>"#, esc(v), if v == cur { " selected" } else { "" }, esc(l))).collect();
    format!(r#"<select id="{id}" class="bcs" name="{name}" aria-label="{}">{opts}</select>"#, if name == "fromChain" { "From chain" } else { "To chain" })
}

pub(super) fn valid_amount(a: &str) -> bool {
    let mut parts = a.split('.');
    let (i, f) = (parts.next().unwrap_or(""), parts.next());
    !i.is_empty() && i.chars().all(|c| c.is_ascii_digit()) && f.map(|f| !f.is_empty() && f.chars().all(|c| c.is_ascii_digit())).unwrap_or(true) && parts.next().is_none() && a.parse::<f64>().map(|x| x > 0.0).unwrap_or(false)
}

/// A number from a tool answer, as plain text (10, 0.00704).
fn plain(v: &Value) -> String {
    match v {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        _ => String::new(),
    }
}

fn usd_small(v: &Value) -> String {
    v.as_f64().map(|x| if x.abs() >= 1.0 { usd(x) } else { format!("${:.2}", x.abs()) }).unwrap_or_default()
}

pub(super) fn connect_button(label: &str) -> String {
    format!(r#"<button class="btn go" type="button" onclick="document.getElementById('walletbtn').click()">{label}</button>"#)
}


/// `/swap`: a live swap form. The page answers at once; tokens and quotes load by themselves as you type.
pub async fn swap_page(h: HeaderMap, Query(qm): Q) -> Response {
    let mut pg = Page::new("Swap", "swap", None);
    pg.tools.push("quote_swap");
    // Only a Solana wallet connected: start on Solana.
    let sol_only = cookie_sol(&h).is_some() && cookie_wallet(&h).filter(|w| is_evm(w)).is_none();
    let chain = if !q(&qm, "chain").is_empty() { q(&qm, "chain") } else if sol_only { "solana" } else { "base" };
    let on_sol = chain.eq_ignore_ascii_case("solana");
    // Older links and the bridge say tokenIn and tokenOut.
    let named = |a: &str, b: &str| if q(&qm, a).is_empty() { q(&qm, b).to_string() } else { q(&qm, a).to_string() };
    let (from, to) = (named("from", "tokenIn"), named("to", "tokenOut"));
    let from = if from.is_empty() { if on_sol { "SOL" } else { "USDC" } } else { &from };
    let to = if to.is_empty() { if on_sol { "USDC" } else { "ETH" } } else { &to };
    // The page opens empty: a price is asked only for an amount the person typed.
    let amount = q(&qm, "amount");
    let body = format!(
        r#"{STYLE}<section class="bar"><h1 class="sr">Swap</h1></section>{}<div id="sw" data-chain="{}" data-from="{}" data-to="{}" data-amount="{}">
<select id="sw-chain" aria-label="Select network" hidden></select>
<div class="swapbox">
<div class="fld"><div class="fh"><label for="sw-amount">You pay <span id="sw-cl" class="cl"></span></label><span class="bl" id="sw-tbal"></span></div><div class="rw"><input id="sw-amount" class="big" inputmode="decimal" placeholder="0" autocomplete="off" aria-label="Amount to pay"><button type="button" id="sw-from" class="tkb" aria-label="Select token to pay"></button></div><div class="fb" id="sw-bal"></div></div>
<button type="button" class="flip" id="sw-flip" aria-label="Swap sides"><svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M8 5v14m0 0-4-4m4 4 4-4M16 19V5m0 0-4 4m4-4 4 4"/></svg></button>
<div class="fld"><div class="fh"><label>You get</label><span class="bl" id="sw-gbal"></span></div><div class="rw"><div id="sw-get" class="big dim">0</div><button type="button" id="sw-to" class="tkb" aria-label="Select token to receive"></button></div><div class="fb"><span id="sw-getusd"></span></div></div>
<div id="sw-q"></div>
<button type="button" id="sw-go" class="btn go" disabled>Enter an amount</button>
<div id="sw-msg" class="swmsg" role="status" aria-live="polite"></div>
</div>
<div id="sw-sheet" class="pick" hidden><div class="pk"><div class="pkh"><b>Choose a token</b><button type="button" id="sw-close" class="pkx" aria-label="Close"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" aria-hidden="true"><path d="M6 6l12 12M18 6 6 18"/></svg></button><input id="sw-search" type="search" aria-label="Search tokens" placeholder="Token or address" autocomplete="off" spellcheck="false"></div><div id="sw-chips"></div><div id="sw-list"></div></div></div></div>"#,
        tabs("swap"), esc(chain), esc(from), esc(to), esc(amount)
    );
    pg.extra_js = Some(SWAP_JS);
    ok(pg.render(&body), "no-store")
}

/// `/swap/tokens`: what the connected wallet holds, from the same cached read the portfolio uses.
pub async fn swap_tokens(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    // `otherThan=base&minUsd=0.05`: only tokens on other chains worth at least that much (the bring funds list).
    let other = q(&qm, "otherThan").to_lowercase();
    let min_usd: f64 = q(&qm, "minUsd").parse().unwrap_or(0.0);
    // `live=1`: only what each coin is worth now, for a page that has the list; the chain is not asked about the wallet.
    let live = !q(&qm, "live").is_empty();
    let json_resp = |state: &str, tokens: Vec<Value>| (StatusCode::OK, [("content-type", "application/json"), ("cache-control", "no-store")], json!({ "state": state, "tokens": tokens }).to_string()).into_response();
    let vm = q(&qm, "vm");
    let evm_w = if vm == "solana" { None } else { cookie_wallet(&h).filter(|w| is_evm(w)) };
    let sol_w = if vm == "evm" { None } else { cookie_sol(&h) };
    let sui_w = if vm == "all" { cookie_sui(&h) } else { None };
    if evm_w.is_none() && sol_w.is_none() && sui_w.is_none() {
        return json_resp("none", vec![]);
    }
    let pick = |v: &Value, bal: &str| -> Vec<Value> {
        let mut out: Vec<Value> = v.as_array().cloned().unwrap_or_default().iter().filter(|t| t["usd"].as_f64().unwrap_or(0.0) > 0.0 || t[bal].as_str().is_some()).filter(|t| other.is_empty() || (s(t, "chain").to_lowercase() != other && t["usd"].as_f64().unwrap_or(0.0) >= min_usd)).map(|t| {
            if live {
                return json!({ "chainId": t["chainId"], "address": t["address"], "usd": t["usd"] });
            }
            let max = crate::builders::spend_max(s(t, "chain"), s(t, "address"), s(t, bal));
            json!({ "chain": t["chain"], "chainId": t["chainId"], "symbol": t["symbol"], "name": t["name"], "address": t["address"], "balance": t[bal], "parts": crate::builders::spend_parts(&max), "max": max, "usd": t["usd"] })
        }).collect();
        out.sort_by(|a, b| b["usd"].as_f64().unwrap_or(0.0).total_cmp(&a["usd"].as_f64().unwrap_or(0.0)));
        out
    };
    // Each connected wallet from the same cached read the portfolio uses; the list is ready when every one is.
    let mut all: Vec<Value> = Vec::new();
    let mut state = "ready";
    for (w, sol) in [(evm_w, false), (sol_w, true), (sui_w, true)] {
        let Some(w) = w else { continue };
        if !live {
            crate::walletcache::look_first(&app, &w).await;
        }
        let (st, mut rows) = match crate::walletcache::peek(&app, "wallet_overview", &args(&[("wallet", json!(w))])) {
            crate::walletcache::Peek::Ready(o) if sol && o["netWorthUsd"].is_number() => ("ready", pick(&o["holdings"]["walletTokens"], "amount")),
            crate::walletcache::Peek::Ready(o) if o["netWorthUsd"].is_number() => (if crate::walletcache::updating(&w) { "partial" } else { "ready" }, pick(&o["swappable"], "balance")),
            crate::walletcache::Peek::Ready(_) | crate::walletcache::Peek::Loading => ("loading", vec![]),
            crate::walletcache::Peek::Partial(t) => ("partial", pick(&t["tokens"], "balance")),
        };
        if st != "ready" {
            state = if state == "loading" || st == "loading" { "loading" } else { "partial" };
        }
        all.append(&mut rows);
    }
    all.sort_by(|a, b| b["usd"].as_f64().unwrap_or(0.0).total_cmp(&a["usd"].as_f64().unwrap_or(0.0)));
    json_resp(state, all)
}

/// From a build tool's answer to what the page needs to send the steps to the wallet itself. A Safe wallet gets a
/// `fallback` link to the sign page instead (it signs differently).
pub(super) async fn plan_response(app: &App, wallet: &str, r: &Value) -> Response {
    let reply = |status: StatusCode, v: Value| (status, [("content-type", "application/json"), ("cache-control", "no-store")], v.to_string()).into_response();
    let Some(link) = r["signLink"].as_str() else {
        let why = r["signLinkWithheld"].as_str().unwrap_or("No transaction could be made here: this server has no signing secret set (SIGN_LINK_SECRET).");
        return reply(StatusCode::BAD_REQUEST, json!({ "error": why }));
    };
    // Solana and Sui are signed on the sign page, which builds the transaction fresh.
    if r["chainId"] == crate::sui::CHAIN_ID || r["chainId"] == "solana" {
        return reply(StatusCode::OK, json!({ "fallback": link }));
    }
    // Only when no node answered: a dry run that failed never gets this far, it has no link.
    if r["simulation"]["status"] == "unknown" && r["simulation"]["reason"].is_string() {
        return reply(StatusCode::BAD_GATEWAY, json!({ "error": "The safety test got no answer from the network, so nothing was sent to your wallet. Try again in a moment." }));
    }
    let token = crate::signlink::token_of(link).to_string();
    let crate::signlink::Opened::Ok(plan) = crate::signlink::open(&token) else { return reply(StatusCode::BAD_REQUEST, json!({ "error": "The transaction could not be prepared." })) };
    let chain_id = plan["chainId"].as_i64().unwrap_or(0);
    if crate::safe::is_safe(&app.http, chain_id, wallet).await {
        return reply(StatusCode::OK, json!({ "fallback": link }));
    }
    let steps: Vec<Value> = plan["steps"].as_array().cloned().unwrap_or_default().iter().enumerate().map(|(i, x)| json!({ "n": i + 1, "label": x["label"], "to": x["to"], "data": x["data"], "value": x["value"], "swap": !x["swap"].is_null() })).collect();
    reply(StatusCode::OK, json!({ "id": plan["id"], "token": token, "wallet": wallet, "chainId": chain_id, "steps": steps, "warnings": r["warnings"], "balanceOk": r["balanceOk"], "oneByOne": r["oneByOne"] == json!(true) }))
}

/// `/swap/build`: builds the swap for the connected wallet and returns the steps for the page to send to the wallet itself.
/// A Safe wallet gets a `fallback` link to the sign page instead (it signs differently).
pub async fn swap_build(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let reply = |status: StatusCode, v: Value| (status, [("content-type", "application/json"), ("cache-control", "no-store")], v.to_string()).into_response();
    if q(&qm, "chain").eq_ignore_ascii_case("solana") {
        // Solana: Jupiter builds it; the sign page sends it with the Solana wallet.
        let Some(wallet) = cookie_sol(&h) else { return reply(StatusCode::BAD_REQUEST, json!({ "error": "Connect a Solana wallet first." })) };
        if !valid_amount(q(&qm, "amount")) {
            return reply(StatusCode::BAD_REQUEST, json!({ "error": "Enter an amount." }));
        }
        let a = args(&[("chain", json!("solana")), ("tokenIn", json!(q(&qm, "from"))), ("tokenOut", json!(q(&qm, "to"))), ("amount", json!(q(&qm, "amount"))), ("wallet", json!(wallet))]);
        return match api_uncounted(&app, "build_swap", a).await {
            Ok(r) => match r["signLink"].as_str() {
                Some(l) => reply(StatusCode::OK, json!({ "fallback": l })),
                None => reply(StatusCode::BAD_REQUEST, json!({ "error": r["signLinkWithheld"].as_str().unwrap_or("The swap failed its dry run, so nothing was made to sign.") })),
            },
            Err(e) => reply(StatusCode::BAD_REQUEST, json!({ "error": e })),
        };
    }
    let Some(wallet) = cookie_wallet(&h).filter(|w| is_evm(w)) else { return reply(StatusCode::BAD_REQUEST, json!({ "error": "Connect a wallet first." })) };
    if !valid_amount(q(&qm, "amount")) {
        return reply(StatusCode::BAD_REQUEST, json!({ "error": "Enter an amount." }));
    }
    let a = args(&[("chain", json!(q(&qm, "chain"))), ("tokenIn", json!(q(&qm, "from"))), ("tokenOut", json!(q(&qm, "to"))), ("amount", json!(q(&qm, "amount"))), ("wallet", json!(wallet))]);
    let r = match api_uncounted(&app, "build_swap", a).await {
        Ok(r) => r,
        Err(e) => return reply(StatusCode::BAD_REQUEST, json!({ "error": e })),
    };
    plan_response(&app, &wallet, &r).await
}

/// `/swap/done`: the wallet just transacted, so its cached balances are refreshed next time they are looked at.
pub async fn swap_done(h: HeaderMap) -> Response {
    for w in [cookie_wallet(&h), cookie_sol(&h)].into_iter().flatten() {
        crate::walletcache::mark_stale(&w);
    }
    StatusCode::NO_CONTENT.into_response()
}

/// `/swap/find`: tokens matching a search on one chain, from the `find_token` tool.
pub async fn swap_find(State(app): State<App>, Query(qm): Q) -> Response {
    let query = q(&qm, "q");
    let mut out: Vec<Value> = Vec::new();
    if query.len() >= 2 {
        let mut a = args(&[("query", json!(query))]);
        if !q(&qm, "chain").is_empty() {
            a.insert("chain".into(), json!(q(&qm, "chain")));
        }
        if let Ok(r) = api_uncounted(&app, "find_token", a).await {
            out = r["tokens"].as_array().cloned().unwrap_or_default().iter().take(12).map(|t| json!({ "symbol": t["symbol"], "name": t["name"], "address": t["address"], "priceUsd": t["priceUsd"], "verified": t["verified"] })).collect();
        }
    }
    (StatusCode::OK, [("content-type", "application/json"), ("cache-control", "no-store")], json!({ "tokens": out }).to_string()).into_response()
}

/// `/swap/catalog`: every swappable token on a chain (the exchange catalog) and its real world assets, for the picker.
pub async fn swap_catalog(State(app): State<App>, Query(qm): Q) -> Response {
    let chain = q(&qm, "chain");
    let reply = |v: Value| (StatusCode::OK, [("content-type", "application/json"), ("cache-control", "public, max-age=300")], v.to_string()).into_response();
    if chain.eq_ignore_ascii_case("solana") {
        // The most traded Solana tokens; search finds any other through Jupiter (find_token).
        const POPULAR: [(&str, &str, &str); 14] = [
            ("SOL", "Solana", "So11111111111111111111111111111111111111112"),
            ("USDC", "USD Coin", "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"),
            ("USDT", "Tether USD", "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB"),
            ("JUP", "Jupiter", "JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN"),
            ("JitoSOL", "Jito Staked SOL", "J1toso1uCk3RLmjorhTtrVwY9HJ7X8V9yYac6Y7kGCPn"),
            ("mSOL", "Marinade Staked SOL", "mSoLzYCxHdYgdzU16g5QSh3i5K3z3KZK7ytfqcJm7So"),
            ("BONK", "Bonk", "DezXAZ8z7PnrnRJjz3wXBoRgixCa6xjnB7YaB1pPB263"),
            ("WIF", "dogwifhat", "EKpQGSJtjMFqKZ9KQanSqYXRcF8fBopzLHYxdM65zcjm"),
            ("RAY", "Raydium", "4k3Dyjzvzp8eMZWUXbBCjEvwSkkk59S5iCNLY3QrkX6R"),
            ("ORCA", "Orca", "orcaEKTdK7LKz57vaAYr9QeNsVEPfiu6QeMU1kektZE"),
            ("JTO", "Jito", "jtojtomepa8beP8AuQc6eXt5FriJwfFMwQx2v2f9mCL"),
            ("PYTH", "Pyth Network", "HZ1JovNiVvGrGNiiYvEozEVgZ58xaU3RKwX8eACQBCt3"),
            ("WETH", "Wrapped Ether (Wormhole)", "7vfCXTUXx5WJV5JADk17DUJ4ksgau7utNKj4b963voxs"),
            ("cbBTC", "Coinbase Wrapped BTC", "cbbtcf3aa214zXHbiAZQwf4122FBYbraNdFqgw4iMij"),
        ];
        let mints: Vec<String> = POPULAR.iter().map(|x| x.2.to_string()).collect();
        let px = crate::solana::prices(&app.http, &mints).await;
        let rows: Vec<Value> = POPULAR.iter().map(|(sym, name, m)| json!({
            "symbol": sym, "name": name, "address": if *sym == "SOL" { "SOL" } else { m }, "priceUsd": px.get(*m), "logo": format!("/logo/token/solana/{m}"),
        })).collect();
        return reply(json!({ "popular": rows.iter().take(6).cloned().collect::<Vec<_>>(), "tokens": rows, "rwa": [] }));
    }
    if crate::sui::is_sui(chain) {
        let rows = crate::crosschain::sui_coins(&app.http).await;
        return reply(json!({ "popular": rows.iter().take(6).cloned().collect::<Vec<_>>(), "tokens": rows, "rwa": [] }));
    }
    let id = match crate::lite::token_chain_id(chain) {
        Some(id) => id,
        None => match crate::builders::resolve_lifi_chain(&app.http, chain).await {
            Some(c) => c.id,
            None => return reply(json!({ "tokens": [], "rwa": [] })),
        },
    };
    let snap = app.snap.read().await.clone();
    let ((popular, tokens), rwa) = tokio::join!(
        crate::tokens::catalog_for_chain(&app.http, snap.as_deref(), id, 8),
        api_uncounted(&app, "rwa_tokens", args(&[("chain", json!(chain)), ("limit", json!(300))]))
    );
    let want = chain.to_lowercase();
    let liq_by_addr: HashMap<String, f64> = tokens
        .iter()
        .filter_map(|t| Some((t["address"].as_str()?.to_lowercase(), t["liquidityUsd"].as_f64().filter(|x| *x > 0.0)?)))
        .collect();
    let mut rwa_scored: Vec<(f64, Value)> = rwa
        .ok()
        .and_then(|r| r["tokens"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|t| {
            let a = t["chains"].as_array()?.iter().find(|c| c["chain"].as_str().map(|n| n.to_lowercase() == want).unwrap_or(false))?;
            let addr = a["address"].as_str().unwrap_or("");
            let tvl = liq_by_addr.get(&addr.to_lowercase()).copied()?;
            let logo = crate::tokens::logo(id, addr).map(|_| crate::logos::token_logo_path(id, addr));
            Some((tvl, json!({ "symbol": t["symbol"], "name": t["name"], "address": addr, "priceUsd": t["priceUsd"], "liquidityUsd": tvl, "type": t["types"][0], "issuer": t["issuer"], "logo": logo })))
        })
        .collect();
    rwa_scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let rwa_rows: Vec<Value> = rwa_scored.into_iter().map(|(_, v)| v).collect();
    reply(json!({ "popular": popular, "tokens": tokens, "rwa": rwa_rows }))
}

/// A tool's error in words for the person at the form: the tools write theirs for programs and agents.
fn for_people(e: &str) -> (String, bool) {
    let between = |a: &str, b: &str| e.split_once(a).and_then(|x| x.1.split_once(b)).map(|x| x.0.to_string()).unwrap_or_default();
    if e.contains(" use the symbol ") {
        return (format!("More than one coin on {} is called {}. Tap the coin and choose the right one.", between("Different tokens on ", " use the symbol"), between("symbol \"", "\"")), false);
    }
    if e.starts_with("No token \"") {
        return (format!("{} is not on this network. Tap the coin and choose another one.", between("No token \"", "\"")), false);
    }
    if e.starts_with("Swaps are not available on") {
        return ("Swaps do not work on this network yet.".into(), false);
    }
    if e.contains(" 429") {
        return ("Many people ask for prices right now. Trying again...".into(), true);
    }
    if e.starts_with("KyberSwap ") {
        return ("No price for this amount right now. Try a smaller amount or another coin.".into(), false);
    }
    (e.to_string(), false)
}

/// The error under the form; one that passes by itself is asked again by the page.
fn trouble(e: &str) -> String {
    let (text, again) = for_people(e);
    format!(r#"<div class="warnbox"{}>{}</div>"#, if again { r#" data-again="1""# } else { "" }, note(&text, true))
}

#[test]
fn errors_speak_to_people() {
    let (t, again) = for_people("Different tokens on Robinhood Chain use the symbol \"USDG\": Paxos USDG (0x0a3b), USDG (0x5fc5). Ask which one is meant, then pass its address.");
    assert_eq!((t.as_str(), again), ("More than one coin on Robinhood Chain is called USDG. Tap the coin and choose the right one.", false));
    assert!(for_people("No token \"USDC\" on this chain. Close names: USDe").0.starts_with("USDC is not on this network."));
    assert!(for_people("KyberSwap 429").1 && for_people("Enter an amount.") == ("Enter an amount.".to_string(), false));
}

/// `/swap/quote`: the live quote as an HTML fragment (the page puts it under the form and reads the amount from it).
pub async fn swap_quote(State(app): State<App>, Query(qm): Q) -> Response {
    let chain = q(&qm, "chain");
    let (from, to, amount) = (q(&qm, "from"), q(&qm, "to"), q(&qm, "amount"));
    if !valid_amount(amount) {
        return fragment(String::new());
    }
    match api(&app, "quote_swap", args(&[("chain", json!(chain)), ("tokenIn", json!(from)), ("tokenOut", json!(to)), ("amount", json!(amount))])).await {
        Ok(r) => fragment(format!(
            r#"<div class="qwrap" data-ok="1" data-getamt="{}" data-getusd="{}" data-getsym="{}">{}</div>"#,
            esc(&plain(&r["get"]["amount"])), esc(&usd_small(&r["get"]["usd"])), esc(s(&r["get"], "symbol")), swap_details(&r).replacen("</details>", &format!("{}</details>", token_links(chain, to, s(&r["get"], "symbol"), "swap")), 1)
        )),
        Err(e) => fragment(trouble(&e)),
    }
}

pub(super) fn fragment(html: String) -> Response {
    (StatusCode::OK, [("content-type", "text/html; charset=utf-8"), ("cache-control", "no-store")], html).into_response()
}

/// A placeholder that fills itself from `url`.
pub(super) fn pending(url: &str) -> String {
    format!(r#"<div id="qf" data-u="{}"><div class="qcard"><div class="skel" style="height:150px;margin:8px 0"></div></div></div>"#, esc(url))
}

pub(super) const FILL_JS: &str = r#"(function(){var el=document.getElementById('qf');if(!el)return;fetch(el.dataset.u,{credentials:'same-origin',cache:'no-store'}).then(function(r){return r.text()}).then(function(h){el.innerHTML=h}).catch(function(){el.innerHTML=''})})();"#;

/// The live swap form: tokens from the wallet, a quote as you type, one button.
const SWAP_JS: &str = r##"(function(){var root=document.getElementById('sw');if(!root||root.dataset.init)return;root.dataset.init='1';
var U=window.btbBal,fmt=U.fmt,money=U.money,got=U.got,fit=U.fit,bal=U.bal,foot=U.foot,part=U.part,view=U.view;
var $=function(i){return document.getElementById(i)};var QUICK=['ETH','USDC','USDT','WBTC','DAI'];
var short=function(v){return /^0x[0-9a-fA-F]{40}$/.test(v)?v.slice(0,6)+'...'+v.slice(-4):v};
var isNative=function(a){return !a||a==='native'||a==='SOL'||/^0x0{40}$/i.test(a)||/^0xe{40}$/i.test(a)};
var onSol=function(){return String(s.chain).toLowerCase()==='solana'};var defTo=function(sym,ch){return String(ch).toLowerCase()==='solana'?(sym==='USDC'?'SOL':'USDC'):(sym==='USDC'?'ETH':'USDC')};
var s={chain:root.dataset.chain,from:root.dataset.from,to:root.dataset.to,amount:root.dataset.amount||''};s.fromSym=short(s.from);s.toSym=short(s.to);
var tokens=[],seen=false,ctl=null,timer=null,side='from',pkChain='all';var DEF=['base','ethereum','solana','arbitrum','optimism','polygon','bnb','avalanche','robinhood'];
var cw=function(){var ck=function(n){var m=document.cookie.match(new RegExp('(?:^|; )'+n+'=([^;]+)'));return m?decodeURIComponent(m[1]):''};var w=ck('btb_wallet');if(onSol()){var sw=ck('btb_sol');return sw||(/^[1-9A-HJ-NP-Za-km-z]{32,44}$/.test(w)?w:'')}return /^0x/i.test(w)?w:''};
var esc=function(x){return String(x==null?'':x).replace(/[&<>"']/g,function(c){return {'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]})};
var sameChain=function(t){var c=String(s.chain).toLowerCase();return String(t.chainId)===c||String(t.chain).toLowerCase()===c||String(t.chain).toLowerCase().replace(/ chain$/,'')===c};
var qs=function(){return 'chain='+encodeURIComponent(s.chain)+'&from='+encodeURIComponent(s.from)+'&to='+encodeURIComponent(s.to)+'&amount='+encodeURIComponent(s.amount)};
/* "ETH" means the network's own coin; where that is another coin, the page says its name. */
var NAT={polygon:'POL',137:'POL',bnb:'BNB',bsc:'BNB',56:'BNB',avalanche:'AVAX',43114:'AVAX',berachain:'BERA',80094:'BERA',monad:'MON',143:'MON',hyperevm:'HYPE',999:'HYPE',plasma:'XPL',9745:'XPL',ronin:'RON',2020:'RON'};
var own=function(){return NAT[String(s.chain).toLowerCase().replace(/ chain$/,'')]||'ETH'},nm=function(v,sym){return /^(eth|native)$/i.test(v)?own():sym};
function mine(){return held(s.from)}
function held(a){var f=String(a).toLowerCase();if(/^(eth|native)$/.test(f)){for(var j=0;j<tokens.length;j++)if(sameChain(tokens[j])&&isNative(tokens[j].address))return tokens[j];if(own()!=='ETH')return null}for(var i=0;i<tokens.length;i++){var t=tokens[i];if(!sameChain(t))continue;if((t.address&&String(t.address).toLowerCase()===f)||(isNative(f)||isNative(t.address))&&String(t.symbol).toLowerCase()===f||String(t.symbol).toLowerCase()===f)return t}return null}
function chev(){return '<span class="chev"></span>'}
function cname(){for(var i=0;i<tokens.length;i++)if(sameChain(tokens[i]))return tokens[i].chain;var c=String(s.chain);var m={'1':'ethereum','8453':'base','42161':'arbitrum','10':'optimism','137':'polygon','56':'bnb','43114':'avalanche'};return m[c]||c}
function cap(x){x=String(x);if(/^(bnb|bsc)$/i.test(x))return 'BNB Chain';return x.charAt(0).toUpperCase()+x.slice(1)}
function paintTk(){var a=nm(s.from,s.fromSym),b=nm(s.to,s.toSym);$('sw-from').innerHTML=ico(a,s.from)+esc(a)+chev();$('sw-to').innerHTML=ico(b,s.to)+esc(b)+chev()}
function paint(){if(document.activeElement!==$('sw-amount'))$('sw-amount').value=view(s.amount);fit('sw-amount');$('sw-cl').textContent='on '+cap(cname());paintTk();loadCat();
 var sel=$('sw-chain');if(sel&&sel.value!==s.chain){var has=false;for(var i=0;i<sel.options.length;i++)if(sel.options[i].value===s.chain)has=true;if(!has){var o=document.createElement('option');o.value=s.chain;o.textContent=s.chain;sel.appendChild(o)}sel.value=s.chain}
 paint2()}
function setGo(label,off){$('sw-amount').setAttribute('aria-invalid',/^Not enough/.test(label));var g=$('sw-go');g.textContent=label;g.disabled=!!off}
function quote(){clearTimeout(timer);timer=setTimeout(run,300)}
var again=0;function put(h){var q=$('sw-q');q.innerHTML=h;if(q.querySelector('[data-again]')){if(again++<3)timer=setTimeout(run,4000);else q.querySelector('.note').textContent='No price right now. Try again in a minute.'}else again=0;var w=q.querySelector('.qwrap'),a=parseFloat(s.amount);
  if(w&&w.dataset.ok){$('sw-get').textContent=got(w.dataset.getamt);$('sw-get').className='big';fit('sw-get');$('sw-getusd').textContent=w.dataset.getusd;if(w.dataset.getsym&&!/^0x/i.test(w.dataset.getsym))s.toSym=w.dataset.getsym;paintTk();paint2();
   var t=mine();var over=t&&a>parseFloat(t.balance);setGo(over?'Not enough balance':(cw()?'Swap':(onSol()?'Connect a Solana wallet':'Connect wallet')),!!over)}
  else{$('sw-get').textContent='0';fit('sw-get');$('sw-get').className='big dim';$('sw-getusd').textContent='';setGo('No quote',true)}}
/* The swap is built while the person reads the quote, so the wallet opens on the press. Only for an amount they can pay. */
var prep=null,buildUrl=function(){return '/swap/build?'+qs()},can=function(){var w=$('sw-q').querySelector('.qwrap');return !busy&&!$('sw-go').disabled&&w&&w.dataset.ok&&(onSol()||!!cw())};
function ready(){if(can())window.btbReady(buildUrl())}
['pointerenter','pointerdown','focus'].forEach(function(n){$('sw-go').addEventListener(n,ready)});
function run(){clearTimeout(prep);if(ctl)ctl.abort();try{history.replaceState({},'','/swap?'+qs())}catch(e){}
 var a=parseFloat(s.amount),q=$('sw-q');if(!(a>0)){q.innerHTML='';$('sw-get').textContent='0';fit('sw-get');$('sw-get').className='big dim';$('sw-getusd').textContent='';setGo('Enter an amount',true);return}
 q.innerHTML='<div class="qcard"><div class="skel" style="height:150px;margin:8px 0"></div></div>';setGo('Getting quote...',true);ctl=new AbortController();
 fetch('/swap/quote?'+qs(),{signal:ctl.signal,credentials:'same-origin',cache:'no-store'}).then(function(r){return r.text()}).then(function(h){put(h);qat=Date.now();prep=setTimeout(function(){if(!mine())return;ready();var w=tokens.filter(sameChain)[0];if(w&&!onSol())window.btbCan(w.chainId)},700)}).catch(function(e){if(e.name!=='AbortError'){q.innerHTML='';setGo('Try again',true)}})}
/* While the page is open and used, the quote on it is made again; with the token list open, what each coin is worth is. */
var qat=0,used=Date.now();['pointerdown','keydown','focus'].forEach(function(n){root.addEventListener(n,function(){used=Date.now()},true)});
function liveUrl(){if(busy||Date.now()-used>600000)return '';if(!sheet.hidden)return seen?'/swap/tokens?live=1':'';var w=$('sw-q').querySelector('.qwrap');return w&&w.dataset.ok&&Date.now()-qat>9000?'/swap/quote?'+qs():''}
function liveUse(d,u){if(typeof d==='string'){var q=$('sw-q'),n=document.createElement('div');n.innerHTML=d;if(busy||!sheet.hidden||u!=='/swap/quote?'+qs()||!q.querySelector('.qwrap')||!n.querySelector('.qwrap[data-ok]')||String(getSelection()))return;var o=[].map.call(q.querySelectorAll('details'),function(x){return x.open});put(d);[].forEach.call(q.querySelectorAll('details'),function(x,i){x.open=!!o[i]});qat=Date.now();return}
 var by={};(d.tokens||[]).forEach(function(t){by[t.chainId+':'+t.address]=t.usd});tokens.forEach(function(t){var k=t.chainId+':'+t.address;if(k in by)t.usd=by[k]});if(sheet.hidden)return;
 list.querySelectorAll('[data-k="m"]').forEach(function(b){var t=tokens[+b.dataset.i],i=b.querySelector('.tr i');if(t&&i)i.textContent=t.usd?money(t.usd):''});
 var c=document.createElement('div');c.innerHTML=chips();var now=c.querySelectorAll('button i');$('sw-chips').querySelectorAll('button i').forEach(function(x,i){if(now[i])x.textContent=now[i].textContent})}
function loadTokens(){window.btbTokens(root,'/swap/tokens',function(t,all){tokens=t;seen=all;paint();if(!$('sw-sheet').hidden)render($('sw-search').value)})}
var amt=$('sw-amount');amt.addEventListener('input',function(){var v=amt.value.replace(/,/g,'.').replace(/[^0-9.]/g,'');var p=v.split('.');if(p.length>2)v=p[0]+'.'+p.slice(1).join('');amt.value=v;s.amount=v;fit('sw-amount');quote();paint2()});
function paint2(){var k=seen&&!!cw(),h=foot(mine());if($('sw-bal').innerHTML!==h)$('sw-bal').innerHTML=h;$('sw-tbal').textContent=bal(mine(),k);$('sw-gbal').textContent=bal(held(s.to),k)}
root.addEventListener('click',function(e){var m=e.target.closest('#sw-bal [data-part]'),t=m&&mine();if(t){s.amount=part(t,m.dataset.part);paint();quote()}});
$('sw-chain').addEventListener('change',function(e){s.chain=e.target.value;paint();quote()});
$('sw-flip').addEventListener('click',function(){var a=[s.from,s.fromSym];s.from=s.to;s.fromSym=s.toSym;s.to=a[0];s.toSym=a[1];paint();quote()});
var hx=function(v){v=String(v||'0');return v.indexOf('0x')===0?v:'0x'+BigInt(v).toString(16)},sleep=function(t){return new Promise(function(r){setTimeout(r,t)})},busy=false;
function say(t,c){var m=$('sw-msg');m.textContent=t||'';m.className='swmsg'+(c?' '+c:'')}
function post(u,b){return fetch(u,{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify(b)}).catch(function(){})}
async function doSwap(){if(busy)return;busy=true;var done=false;say('');
 try{setGo('Preparing...',true);var P=await window.btbPlan(buildUrl());
  if(P.fallback){window.__leave(P.fallback);return}
  await window.btbRun(P,{go:setGo,say:say});
  done=true;setGo('Swapped',true);say('Done. Your balances will refresh.','ok');fetch('/swap/done',{credentials:'same-origin'});setTimeout(function(){s.amount='';paint();$('sw-q').innerHTML='';$('sw-get').textContent='0';fit('sw-get');$('sw-get').className='big dim';$('sw-getusd').textContent='';setGo('Enter an amount',true);loadTokens()},3500)
 }catch(e){say(e&&e.code===4001?'Cancelled in your wallet. Nothing was sent.':((e&&(e.shortMessage||e.message))||'Stopped'),'err')}
 finally{busy=false;if(!done)run()}}
$('sw-go').addEventListener('click',function(){if(!cw()){var w=$('walletbtn');if(w)w.click();return}doSwap()});
var sheet=$('sw-sheet'),list=$('sw-list'),search=$('sw-search'),ftimer=null;
var cat={},more={},pkTab='tokens';
function ckey(){return side==='from'&&pkChain!=='all'?pkChain:s.chain}
function loadCat(){var k=ckey();if(cat[k])return;cat[k]={loading:true};fetch('/swap/catalog?chain='+encodeURIComponent(k),{credentials:'same-origin'}).then(function(r){return r.json()}).then(function(d){cat[k]={popular:d.popular||[],tokens:d.tokens||[],rwa:d.rwa||[]};cat[k].popular.concat(cat[k].tokens,cat[k].rwa).forEach(function(t){if(t.logo){if(t.address)LG[String(t.address).toLowerCase()]=t.logo;var sk='s:'+String(t.symbol).toLowerCase();if(!LG[sk])LG[sk]=t.logo}});if(!sheet.hidden)render(search.value.trim());paintTk()}).catch(function(){cat[k]={popular:[],tokens:[],rwa:[]}})}
function sec(title,rows,id,sub,cap){if(!rows.length)return '';var lim=more[id]?rows.length:(cap||40),h='<div class="ph2">'+title+' <span class="cnt">'+rows.length.toLocaleString('en-US')+'</span></div><div class="tg">';rows.slice(0,lim).forEach(function(t){h+=row(t.symbol,sub(t),'','','data-k="f" data-sym="'+esc(t.symbol)+'" data-a="'+esc(t.address)+'"',t.address)});if(rows.length>lim)h+='<button type="button" class="trow" data-k="more" data-sec="'+id+'"><span class="tl"><b>Show '+(rows.length-lim)+' more</b></span></button>';return h+'</div>'}
function sameChainName(n){return String(s.chain).toLowerCase()===String(n).toLowerCase()||tokens.some(function(t){return String(t.chain).toLowerCase()===String(n).toLowerCase()&&String(t.chainId)===String(s.chain)})}
function open(sd){side=sd;pkChain='all';pkTab='tokens';sheet.hidden=false;search.value='';list.scrollTop=0;render('')}
var LG={};function logoOf(sym,addr){return (addr&&LG[String(addr).toLowerCase()])||LG['s:'+String(sym).toLowerCase()]||''}
function ico(sym,addr){var u=logoOf(sym,addr),L=esc(String(sym).replace(/[^A-Za-z0-9]/g,'').slice(0,2).toUpperCase()||'?');return '<span class="ti">'+(u?'<img src="'+esc(u)+'" alt="" loading="lazy" onerror="this.remove()">':'')+'<em>'+L+'</em></span>'}
function row(sym,sub,right,rsub,attrs,addr){return '<button type="button" class="trow" '+attrs+'>'+ico(sym,addr)+'<span class="tl"><b>'+esc(sym)+'</b><i>'+esc(sub)+'</i></span><span class="tr"><b>'+esc(right)+'</b><i>'+esc(rsub)+'</i></span></button>'}
function chips(){if(side!=='from')return '';var tot={},order=[];tokens.forEach(function(t){var k=String(t.chain).toLowerCase();if(!(k in tot)){tot[k]=0;order.push(k)}tot[k]+=parseFloat(t.usd)||0});var list=order.length?order:DEF;var h='<div class="chips2">';if(order.length)h+='<button type="button" data-c="all" class="'+(pkChain==='all'?'on':'')+'">All</button>';list.forEach(function(k){h+='<button type="button" data-c="'+esc(k)+'" class="'+(pkChain===k?'on':'')+'">'+esc(cap(k))+(order.length?'<i>'+money(tot[k])+'</i>':'')+'</button>'});return h+'</div>'}
function render(q){var ql=q.toLowerCase(),h='';var c=cat[ckey()];if(!c){loadCat();c={loading:true}}
 var hasRwa=!c.loading&&c.rwa&&c.rwa.length>0;if(!hasRwa&&pkTab==='stocks')pkTab='tokens';
 if(hasRwa){h+='<div class="pktabs"><button type="button" data-tab="tokens" class="'+(pkTab==='tokens'?'on':'')+'">Tokens</button><button type="button" data-tab="stocks" class="'+(pkTab==='stocks'?'on':'')+'">Stocks &amp; RWA <span class="cnt">'+c.rwa.length+'</span></button></div>'}
 var f=function(t){return !ql||String(t.symbol).toLowerCase().indexOf(ql)>=0||String(t.name||'').toLowerCase().indexOf(ql)>=0||String(t.address).toLowerCase()===ql};
 if(pkTab==='stocks'){h+=sec('Stocks & RWA',c.rwa.filter(f),'rwa',function(t){return (t.name||'')+(t.type?' · '+t.type:'')},50)}
 else{var mineList=tokens.filter(function(t){return (side==='from'?(pkChain==='all'||String(t.chain).toLowerCase()===pkChain):sameChain(t))&&(!ql||String(t.symbol).toLowerCase().indexOf(ql)>=0||String(t.name||'').toLowerCase().indexOf(ql)>=0)});
  if(mineList.length){h+='<div class="ph2">Your tokens</div><div class="tg">';mineList.forEach(function(t){h+=row(t.symbol,t.chain,fmt(t.balance),t.usd?money(t.usd):'','data-k="m" data-i="'+tokens.indexOf(t)+'"')});h+='</div>'}
  if(c.loading)h+='<div class="ph2">Loading tokens...</div>';else{h+=sec('Tokens',c.tokens.filter(f),'all',function(t){return t.name||short(t.address)},40)}}
 $('sw-chips').innerHTML=chips();list.innerHTML=h;if(ql.length>=2){clearTimeout(ftimer);ftimer=setTimeout(function(){fetch('/swap/find?q='+encodeURIComponent(q)+'&chain='+encodeURIComponent(s.chain),{credentials:'same-origin'}).then(function(r){return r.json()}).then(function(d){if(search.value!==q)return;var x='<div class="ph2">Results</div><div class="tg">';(d.tokens||[]).forEach(function(t){x+=row(t.symbol,t.name||short(t.address),'','','data-k="f" data-sym="'+esc(t.symbol)+'" data-a="'+esc(t.address)+'"')});if((d.tokens||[]).length)list.innerHTML=h+x+'</div>'})},250)}}
search.addEventListener('input',function(){render(search.value.trim())});
$('sw-from').addEventListener('click',function(){open('from')});$('sw-to').addEventListener('click',function(){open('to')});
$('sw-close').addEventListener('click',function(){sheet.hidden=true});sheet.addEventListener('click',function(e){if(e.target===sheet)sheet.hidden=true});
$('sw-chips').addEventListener('click',function(e){var b=e.target.closest('button[data-c]');if(!b)return;pkChain=b.dataset.c;render(search.value.trim())});
list.addEventListener('click',function(e){var tb=e.target.closest('button[data-tab]');if(tb){pkTab=tb.dataset.tab;list.scrollTop=0;render(search.value.trim());return}var b=e.target.closest('.trow');if(!b)return;var k=b.dataset.k,v,sym;if(k==='more'){more[b.dataset.sec]=true;render(search.value.trim());return}
 if(k==='m'){var t=tokens[+b.dataset.i];sym=t.symbol;v=isNative(t.address)?t.symbol:t.address;if(side==='from'&&!sameChain(t)){s.chain=String(t.chain).toLowerCase()==='solana'?'solana':String(t.chain);var d=defTo(sym,s.chain);s.to=d;s.toSym=d}}
 else{if(k==='s'){sym=b.dataset.s;v=sym}else{sym=b.dataset.sym;v=b.dataset.a||sym}if(side==='from'&&pkChain!=='all'&&pkChain.toLowerCase()!==String(s.chain).toLowerCase()&&!sameChainName(pkChain)){s.chain=pkChain;var d2=defTo(sym,pkChain);s.to=d2;s.toSym=d2}}
 if(side==='from'){s.from=v;s.fromSym=sym}else{s.to=v;s.toSym=sym}sheet.hidden=true;paint();quote()});
paint();loadTokens();if(parseFloat(s.amount)>0)run();else setGo('Enter an amount',true);window.btbLive(root,liveUrl,liveUse)})();"##;

/// The part of a quote under the form: the rate on one line, the rest one tap away.
fn swap_details(r: &Value) -> String {
    let row = |label: &str, main: String| format!(r#"<div class="qr"><span>{label}</span><b>{}</b></div>"#, esc(&main));
    let mut h = format!(r#"<details class="qdet"><summary><span>{}</span><span class="chev"></span></summary>"#, esc(s(r, "rate")));
    h.push_str(&row("Price impact", r["priceImpactPct"].as_f64().map(|x| format!("{}%", pct_plain(x))).unwrap_or_default()));
    h.push_str(&row("Network fee", usd_small(&r["gasUsd"])));
    h.push_str(&row("BTB fee", r["btbFeePct"].as_f64().map(|x| format!("{}%", pct_plain(x))).unwrap_or_default()));
    h.push_str(&row("Route", s(r, "route").to_string()));
    h.push_str("</details>");
    if let Some(w) = r["warning"].as_str().filter(|w| !w.is_empty()) {
        h.push_str(&format!(r#"<div class="warnbox">{}</div>"#, note(w, true)));
    }
    h
}

/// `/swap/go`: build the swap for the connected wallet and send the person to its sign link.
pub async fn swap_go(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let pg = Page::new("Swap", "swap", None);
    let back = format!("/swap?{}", qs(&[("chain", q(&qm, "chain").to_string()), ("from", q(&qm, "from").to_string()), ("to", q(&qm, "to").to_string()), ("amount", q(&qm, "amount").to_string())]));
    let fail = |msg: &str| bad(pg.render(&format!(r#"<section class="bar"><h1>Could not build the swap</h1></section>{}<a class="btn" href="{}">Back</a>"#, note(msg, true), esc(&back))));
    let Some(wallet) = cookie_wallet(&h) else { return fail("Connect a wallet first.") };
    if !valid_amount(q(&qm, "amount")) {
        return fail("Enter an amount.");
    }
    let a = args(&[("chain", json!(q(&qm, "chain"))), ("tokenIn", json!(q(&qm, "from"))), ("tokenOut", json!(q(&qm, "to"))), ("amount", json!(q(&qm, "amount"))), ("wallet", json!(wallet))]);
    match api_uncounted(&app, "build_swap", a).await {
        Ok(r) => match r["signLink"].as_str() {
            Some(l) if l.starts_with("https://") || l.starts_with("http://") || l.starts_with('/') => redirect(l),
            _ => fail(r["signLinkWithheld"].as_str().unwrap_or("No sign link can be made here: this server has no signing secret set (SIGN_LINK_SECRET).")),
        },
        Err(e) => fail(&e),
    }
}

fn sym_label(v: &str) -> String {
    if v.starts_with("0x") && v.len() > 14 && v.is_ascii() {
        format!("{}...{}", &v[..6], &v[v.len() - 4..])
    } else {
        v.to_string()
    }
}

/// `/swap/bridge`: move a token between Solana, Sui and any of LI.FI's supported EVM chains, with interactive token picker and live quotes.
pub async fn bridge_page(State(app): State<App>, _h: HeaderMap, Query(qm): Q) -> Response {
    let mut pg = Page::new("Bridge", "swap", None);
    pg.canonical = Some("/swap/bridge");
    let from_raw = if q(&qm, "fromChain").is_empty() { "base" } else { q(&qm, "fromChain") };
    let to_raw = if q(&qm, "toChain").is_empty() { "ethereum" } else { q(&qm, "toChain") };
    let lifi = crate::crosschain::all(&app.http).await;
    let chain_opts: Vec<(String, String)> = lifi.iter().map(|c| (crate::crosschain::page_id(c.id), c.name.clone())).collect();
    let from_id = crate::crosschain::chain(&app.http, from_raw).await.map(|c| crate::crosschain::page_id(c.id)).unwrap_or_else(|| "8453".into());
    let to_id = crate::crosschain::chain(&app.http, to_raw).await.map(|c| crate::crosschain::page_id(c.id)).unwrap_or_else(|| "1".into());
    let token_in = if q(&qm, "tokenIn").is_empty() { "USDC" } else { q(&qm, "tokenIn") };
    let token_out = if q(&qm, "tokenOut").is_empty() { token_in } else { q(&qm, "tokenOut") };
    let amount = q(&qm, "amount");
    let init = json!({
        "fromChain": from_id, "toChain": to_id,
        "from": token_in, "fromSym": sym_label(token_in),
        "to": token_out, "toSym": sym_label(token_out),
        "amount": amount,
    })
    .to_string()
    .replace("</", "<\\/");
    let mut body = format!(
        r#"{STYLE}<section class="bar"><h1 class="sr">Bridge</h1></section>{}<div class="swapbox" id="br-box">
<div class="fld"><div class="fh"><label>From</label>{}<span class="bl" id="br-tbal"></span></div><div class="rw"><input class="big" id="br-amount" inputmode="decimal" placeholder="0" value="{}" autocomplete="off"><button type="button" class="tkb" id="br-from">{}<span class="chev"></span></button></div><div class="fb" id="br-bal"></div></div>
<button type="button" class="flip" id="br-flip" aria-label="Swap sides"><svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M8 5v14m0 0-4-4m4 4 4-4M16 19V5m0 0-4 4m4-4 4 4"/></svg></button>
<div class="fld"><div class="fh"><label>To</label>{}<span class="bl" id="br-gbal"></span></div><div class="rw"><span class="big dim" id="br-get">0</span><button type="button" class="tkb" id="br-to">{}<span class="chev"></span></button></div><div class="fb"><span id="br-getusd"></span></div></div>
<div class="fld" id="br-to2" hidden><label for="br-rec" id="br-recl">Receiving address</label><input id="br-rec" autocomplete="off" autocapitalize="off" spellcheck="false"><div class="fb" id="br-recn"></div></div>
<div id="br-q"></div>
<button type="button" class="btn go" id="br-go" disabled>Enter an amount</button>
<div id="br-msg" class="swmsg" role="status" aria-live="polite"></div>
</div>
<div class="pick" id="sw-sheet" hidden><div class="pk"><div class="pkh"><b>Choose a token</b><button type="button" id="sw-close" class="pkx" aria-label="Close"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" aria-hidden="true"><path d="M6 6l12 12M18 6 6 18"/></svg></button><input id="sw-search" type="search" aria-label="Search tokens" placeholder="Token or address" autocomplete="off" spellcheck="false"></div><div id="sw-list"></div></div></div>
<script id="br-init" type="application/json">{init}</script>"#,
        tabs("bridge"),
        chain_select("br-fc", "fromChain", &from_id, &chain_opts),
        esc(amount),
        esc(&sym_label(token_in)),
        chain_select("br-tc", "toChain", &to_id, &chain_opts),
        esc(&sym_label(token_out)),
    );
    // Follow a transfer by its source transaction.
    let hash = q(&qm, "track");
    body.push_str(&format!(r#"<details class="more"{}><summary>Find a transfer</summary><form class="trk" action="/swap/bridge" method="get"><input name="track" aria-label="Transaction hash" placeholder="Transaction hash" value="{}" autocomplete="off" spellcheck="false"><button class="btn" type="submit">Find</button></form></details>"#, if hash.is_empty() { "" } else { " open" }, esc(hash)));
    if !hash.is_empty() {
        pg.tools.push("bridge_status");
        match api(&app, "bridge_status", args(&[("hash", json!(hash))])).await {
            Ok(r) => body.push_str(&status_card(&r)),
            Err(e) => body.push_str(&trouble(&e)),
        }
    }
    pg.tools.push("build_bridge");
    pg.extra_js = Some(BRIDGE_JS);
    ok(pg.render(&body), "no-store")
}

const BRIDGE_JS: &str = r##"(function(){
var $=function(id){return document.getElementById(id)};
var U=window.btbBal,fmt=U.fmt,money=U.money,got=U.got,fit=U.fit,bal=U.bal,foot=U.foot,part=U.part,view=U.view;
var s=JSON.parse($('br-init').textContent);
var tokens=[],cat={},LG={},more={},side='from',pkTab='tokens',timer=null,ctl=null,signUrl='',seen=false;
var sheet=$('sw-sheet'),list=$('sw-list'),search=$('sw-search');
function esc(v){return String(v==null?'':v).replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/"/g,'&quot;')}
function ck(n){var m=document.cookie.match(new RegExp('(?:^|; )'+n+'=([^;]+)'));return m?decodeURIComponent(m[1]):''}
/* Three kinds of networks, each with its own wallet and its own kind of address. */
var KIND={evm:{n:'EVM',re:/^0x[0-9a-f]{40}$/i,hint:'0x...'},solana:{n:'Solana',re:/^[1-9A-HJ-NP-Za-km-z]{32,44}$/,hint:'Solana address'},sui:{n:'Sui',re:/^0x[0-9a-f]{64}$/i,hint:'0x and 64 digits'}};
function an(k){return (k==='evm'?'an ':'a ')+KIND[k].n}
function kd(c){return c==='solana'||c==='sui'?c:'evm'}
function wal(k){var w=k==='solana'?ck('btb_sol')||ck('btb_wallet'):k==='sui'?ck('btb_sui'):ck('btb_wallet');return KIND[k].re.test(w)?w:''}
function cw(){return wal(kd(s.fromChain))}
function other(){return kd(s.fromChain)!==kd(s.toChain)}
var typed={};
/* Who receives on a network with another kind of address: what was typed, or the wallet of that kind connected here. */
function rec(){var k=kd(s.toChain);return k in typed?typed[k]:wal(k)}
function recOk(){return !other()||KIND[kd(s.toChain)].re.test(rec())}
function paintRec(){var b=$('br-to2'),k=kd(s.toChain),i=$('br-rec'),own=wal(k),r=rec();b.hidden=!other();if(b.hidden)return;$('br-recl').textContent='Receiving '+KIND[k].n+' address';i.placeholder=KIND[k].hint;if(document.activeElement!==i)i.value=r;
 var bad=r&&!KIND[k].re.test(r);i.setAttribute('aria-invalid',!!bad);$('br-recn').textContent=bad?'This is not '+an(k)+' address.':own&&r===own?'Your connected '+KIND[k].n+' wallet.':r?'Check every character. This cannot be undone.':'Paste your address, or connect '+an(k)+' wallet.'}
function chev(){return ' <span class="chev"></span>'}
function isAddr(a){return /^0x[0-9a-f]{40}$|::/i.test(a)||KIND.solana.re.test(a)}
function isNative(a){return !isAddr(a)||/^0x0+$|^0xe{40}$|^0x0*2::sui::sui$/i.test(a)}
function short(v){return v&&v.length>14?v.slice(0,6)+'...'+v.slice(-4):(v||'')}
function qs(){return 'fromChain='+encodeURIComponent(s.fromChain)+'&toChain='+encodeURIComponent(s.toChain)+'&tokenIn='+encodeURIComponent(s.from)+'&tokenOut='+encodeURIComponent(s.to)+'&amount='+encodeURIComponent(s.amount)}
function ask(){return qs()+(other()&&recOk()?'&recipient='+encodeURIComponent(rec()):'')}
function logoOf(cid,sym,addr){return (addr&&LG[cid+':'+String(addr).toLowerCase()])||LG[cid+':s:'+String(sym).toLowerCase()]||LG[s.fromChain+':s:'+String(sym).toLowerCase()]||''}
function ico(cid,sym,addr){var u=logoOf(cid,sym,addr),L=esc(String(sym).replace(/[^A-Za-z0-9]/g,'').slice(0,2).toUpperCase()||'?');return '<span class="ti">'+(u?'<img src="'+esc(u)+'" alt="" loading="lazy" onerror="this.remove()">':'')+'<em>'+L+'</em></span>'}
function row(cid,sym,sub,right,rsub,attrs,addr){return '<button type="button" class="trow" '+attrs+'>'+ico(cid,sym,addr)+'<span class="tl"><b>'+esc(sym)+'</b><i>'+esc(sub)+'</i></span><span class="tr"><b>'+esc(right)+'</b><i>'+esc(rsub)+'</i></span></button>'}
function loadCat(cid){if(cat[cid])return;cat[cid]={loading:true};fetch('/swap/catalog?chain='+encodeURIComponent(cid),{credentials:'same-origin'}).then(function(r){return r.json()}).then(function(d){cat[cid]={tokens:d.tokens||[],rwa:d.rwa||[]};cat[cid].tokens.concat(cat[cid].rwa).forEach(function(t){if(t.logo){if(t.address)LG[cid+':'+String(t.address).toLowerCase()]=t.logo;var sk=cid+':s:'+String(t.symbol).toLowerCase();if(!LG[sk])LG[sk]=t.logo}});paintTk();if(!sheet.hidden&&curCid()===cid)render(search.value.trim())}).catch(function(){cat[cid]={tokens:[],rwa:[]}})}
function curCid(){return side==='from'?s.fromChain:s.toChain}
function mine(){return held(s.fromChain,s.from)}
/* A coin by its address or its name; only `native` and the zero address mean the network's own coin. */
function held(c,a){var f=String(a).toLowerCase(),own=/^native$|^0x0+$|^0xe{40}$|^0x0*2::sui::sui$/.test(f)||c==='solana'&&f==='sol'||c==='sui'&&f==='sui';return tokens.find(function(t){var x=String(t.address||'').toLowerCase();return (t.chainId===-2?'sui':String(t.chainId))===String(c)&&(x===f||String(t.symbol).toLowerCase()===f||own&&(!x||/^native$|^0x0+$|^0xe{40}$|^0x0*2::sui::sui$/.test(x)||x==='sol'))})}
function paintTk(){$('br-from').innerHTML=ico(s.fromChain,s.fromSym,s.from)+esc(s.fromSym)+chev();$('br-to').innerHTML=ico(s.toChain,s.toSym,s.to)+esc(s.toSym)+chev()}
function paint(){if(document.activeElement!==$('br-amount'))$('br-amount').value=view(s.amount);fit('br-amount');$('br-fc').value=s.fromChain;$('br-tc').value=s.toChain;paintTk();paintRec();loadCat(s.fromChain);loadCat(s.toChain);var k=seen&&!!cw();$('br-bal').innerHTML=foot(mine());$('br-tbal').textContent=bal(mine(),k);$('br-gbal').textContent=bal(held(s.toChain,s.to),seen&&!!wal(kd(s.toChain)))}
function setGo(label,off){$('br-amount').setAttribute('aria-invalid',/^Not enough/.test(label));var g=$('br-go');g.textContent=label;g.disabled=!!off}
function quote(){clearTimeout(timer);if(!busy)timer=setTimeout(run,350)}
function run(){if(ctl)ctl.abort();try{history.replaceState({},'','/swap/bridge?'+qs())}catch(e){}
 signUrl='';var a=parseFloat(s.amount),q=$('br-q');
 if(s.fromChain===s.toChain){q.innerHTML='';$('br-get').textContent='0';fit('br-get');$('br-get').className='big dim';$('br-getusd').textContent='';setGo('Pick two different chains',true);return}
 if(!(a>0)){q.innerHTML='';$('br-get').textContent='0';fit('br-get');$('br-get').className='big dim';$('br-getusd').textContent='';setGo('Enter an amount',true);return}
 q.innerHTML='<div class="qcard"><div class="skel" style="height:120px;margin:8px 0"></div></div>';setGo('Finding route...',true);ctl=new AbortController();
 fetch('/swap/bridge/quote?'+ask(),{signal:ctl.signal,credentials:'same-origin',cache:'no-store'}).then(function(r){return r.text()}).then(function(h){q.innerHTML=h;var w=q.querySelector('.bwrap');
  if(w&&w.dataset.ok){$('br-get').textContent=got(w.dataset.getamt);$('br-get').className='big';fit('br-get');$('br-getusd').textContent=w.dataset.getusd;signUrl=w.dataset.sign||'';
   if(!cw()){setGo(kd(s.fromChain)==='evm'?'Connect wallet':'Connect '+an(kd(s.fromChain))+' wallet',false)}else if(w.dataset.balok==='0'){setGo('Not enough balance',true)}else if(!recOk()){setGo('Enter the receiving address',true)}else if(signUrl){setGo('Bridge',false)}else{setGo('Unavailable',true)}}
  else{$('br-get').textContent='0';fit('br-get');$('br-get').className='big dim';$('br-getusd').textContent='';setGo('No route',true)}}).catch(function(e){if(e.name!=='AbortError'){q.innerHTML='';setGo('Try again',true)}})}
function sec(cid,title,rows,id,sub,cap){if(!rows.length)return '';var lim=more[cid+':'+id]?rows.length:(cap||40),h='<div class="ph2">'+title+' <span class="cnt">'+rows.length.toLocaleString('en-US')+'</span></div><div class="tg">';rows.slice(0,lim).forEach(function(t){h+=row(cid,t.symbol,sub(t),'','','data-k="f" data-sym="'+esc(t.symbol)+'" data-a="'+esc(t.address)+'"',t.address)});if(rows.length>lim)h+='<button type="button" class="trow" data-k="more" data-sec="'+id+'"><span class="tl"><b>Show '+(rows.length-lim)+' more</b></span></button>';return h+'</div>'}
function open(sd){side=sd;pkTab='tokens';sheet.hidden=false;search.value='';list.scrollTop=0;loadCat(curCid());render('')}
function render(q){var cid=curCid(),ql=q.toLowerCase(),h='';var c=cat[cid];if(!c){loadCat(cid);c={loading:true}}
 var hasRwa=!c.loading&&c.rwa&&c.rwa.length>0;if(!hasRwa&&pkTab==='stocks')pkTab='tokens';
 if(hasRwa){h+='<div class="pktabs"><button type="button" data-tab="tokens" class="'+(pkTab==='tokens'?'on':'')+'">Tokens</button><button type="button" data-tab="stocks" class="'+(pkTab==='stocks'?'on':'')+'">Stocks &amp; RWA <span class="cnt">'+c.rwa.length+'</span></button></div>'}
 var f=function(t){return !ql||String(t.symbol).toLowerCase().indexOf(ql)>=0||String(t.name||'').toLowerCase().indexOf(ql)>=0||String(t.address).toLowerCase()===ql};
 if(pkTab==='stocks'){h+=sec(cid,'Stocks & RWA',c.rwa.filter(f),'rwa',function(t){return (t.name||'')+(t.type?' · '+t.type:'')},50)}
 else{if(side==='from'){var ml=tokens.filter(function(t){return (t.chainId===-2?'sui':String(t.chainId))===String(cid)&&(!ql||String(t.symbol).toLowerCase().indexOf(ql)>=0||String(t.name||'').toLowerCase().indexOf(ql)>=0)});if(ml.length){h+='<div class="ph2">Your tokens</div><div class="tg">';ml.forEach(function(t){h+=row(cid,t.symbol,t.name||short(t.address),fmt(t.balance),t.usd?money(t.usd):'','data-k="m" data-sym="'+esc(t.symbol)+'" data-a="'+esc(isNative(t.address)?t.symbol:t.address)+'"',t.address)});h+='</div>'}}
  if(c.loading)h+='<div class="ph2">Loading tokens...</div>';else{var fl=c.tokens.filter(f);if(!fl.length&&(cid==='sui'?/^0x[0-9a-f]{1,64}::\w+::\w+$/i:KIND[kd(cid)].re).test(q)){h+=row(cid,short(q),q,'','','data-k="f" data-sym="'+esc(short(q))+'" data-a="'+esc(q)+'"',q)}else h+=sec(cid,'Tokens',fl,'all',function(t){return t.name||short(t.address)},40)}}
 list.innerHTML=h}
$('br-amount').addEventListener('input',function(e){var v=e.target.value.replace(/,/g,'.').replace(/[^0-9.]/g,'');var p=v.split('.');if(p.length>2)v=p[0]+'.'+p.slice(1).join('');e.target.value=v;s.amount=v;fit('br-amount');quote()});
/* SOL and SUI are names of coins on their own networks only. */
function home(t){return /^(sol|sui)$/i.test(t)}
$('br-rec').addEventListener('input',function(e){typed[kd(s.toChain)]=e.target.value.trim();paintRec();quote()});
$('br-fc').addEventListener('change',function(e){s.fromChain=e.target.value;if(isAddr(s.from)||home(s.from)){s.from='USDC';s.fromSym='USDC'}paint();quote()});
$('br-tc').addEventListener('change',function(e){s.toChain=e.target.value;if(isAddr(s.to)||home(s.to)){s.to='USDC';s.toSym='USDC'}paint();quote()});
$('br-flip').addEventListener('click',function(){var fc=s.fromChain,ft=s.from,fs=s.fromSym;s.fromChain=s.toChain;s.from=s.to;s.fromSym=s.toSym;s.toChain=fc;s.to=ft;s.toSym=fs;paint();quote()});
$('br-from').addEventListener('click',function(){open('from')});$('br-to').addEventListener('click',function(){open('to')});
$('sw-close').addEventListener('click',function(){sheet.hidden=true});sheet.addEventListener('click',function(e){if(e.target===sheet)sheet.hidden=true});
search.addEventListener('input',function(){render(search.value.trim())});
list.addEventListener('click',function(e){var tb=e.target.closest('button[data-tab]');if(tb){pkTab=tb.dataset.tab;list.scrollTop=0;render(search.value.trim());return}
 var b=e.target.closest('.trow');if(!b)return;var k=b.dataset.k;if(k==='more'){more[curCid()+':'+b.dataset.sec]=true;render(search.value.trim());return}
 var sym=b.dataset.sym,v=b.dataset.a||sym;if(side==='from'){s.from=v;s.fromSym=sym}else{s.to=v;s.toSym=sym}sheet.hidden=true;paint();quote()});
$('br-bal').addEventListener('click',function(e){var m=e.target.closest('[data-part]'),t=m&&mine();if(t){s.amount=part(t,m.dataset.part);paint();quote()}});
/* One press, as on Swap: the steps are built and dry run, and the wallet opens here. A Safe goes to the sign page. */
var busy=false,buildUrl=function(){return '/pools/lp/bridge?'+ask()};
function say(t,c){var m=$('br-msg');m.textContent=t||'';m.className='swmsg'+(c?' '+c:'')}
['pointerenter','pointerdown','focus'].forEach(function(n){$('br-go').addEventListener(n,function(){if(!busy&&signUrl&&cw()&&!$('br-go').disabled)window.btbReady(buildUrl())})});
async function doBridge(){if(busy)return;busy=true;clearTimeout(timer);var done=false,hash='';say('');
 try{setGo('Preparing...',true);var P=await window.btbPlan(buildUrl());if(P.fallback){window.__leave(P.fallback);return}
  await window.btbRun(P,{go:setGo,say:say,sent:function(h){hash=h}});done=true;setGo('Sent',true);say('Sent. It arrives on the other network in a few minutes. ','ok');
  if(hash){var a=document.createElement('a');a.href='/swap/bridge?track='+encodeURIComponent(hash);a.textContent='Follow it';$('br-msg').appendChild(a)}
  fetch('/swap/done',{credentials:'same-origin'});setTimeout(function(){s.amount='';paint();run();loadTokens()},3500)
 }catch(e){say(e&&e.code===4001?'Cancelled in your wallet. Nothing was sent.':((e&&(e.shortMessage||e.message))||'Stopped'),'err')}
 finally{busy=false;if(!done)run()}}
$('br-go').addEventListener('click',function(){if(!cw()){var w=$('walletbtn');if(w)w.click();return}if(signUrl)doBridge()});
function loadTokens(){window.btbTokens($('br-box'),'/swap/tokens?vm=all',function(t,all){tokens=t;seen=all;paint();if(!sheet.hidden)render(search.value.trim())})}
loadTokens();
paint();if(parseFloat(s.amount)>0)run();else setGo('Enter an amount',true)})();"##;

/// The bridge the page asks for, and the wallet connected here that would sign it. Each side's network has its own kind of
/// wallet; with none connected the arguments hold an address that is only good for a price.
pub(super) fn bridge_args(h: &HeaderMap, qm: &HashMap<String, String>) -> (Map<String, Value>, Option<String>) {
    use crate::crosschain::{kind_of, Kind};
    let own = |k: Kind| match k { Kind::Evm => cookie_wallet(h).filter(|w| is_evm(w)), Kind::Sol => cookie_sol(h), Kind::Sui => cookie_sui(h) };
    let (from, to) = (kind_of(q(qm, "fromChain")), kind_of(q(qm, "toChain")));
    let wallet = own(from);
    let mut a = args(&["fromChain", "toChain", "tokenIn", "tokenOut", "amount"].map(|k| (k, json!(q(qm, k)))));
    a.insert("wallet".into(), json!(wallet.as_deref().unwrap_or(from.nobody())));
    // The page always says who receives when the kinds differ; nothing is guessed here.
    if from != to && !q(qm, "recipient").is_empty() {
        a.insert("recipient".into(), json!(q(qm, "recipient")));
    }
    (a, wallet)
}

/// `/swap/bridge/quote`: the built bridge route as an HTML fragment (uses a preview wallet when none is connected).
pub async fn bridge_quote(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    if !valid_amount(q(&qm, "amount")) {
        return fragment(String::new());
    }
    let (a, connected) = bridge_args(&h, &qm);
    match api_uncounted(&app, "build_bridge", a).await {
        Ok(r) => fragment(bridge_card(&r, connected.is_some())),
        Err(e) => fragment(trouble(&e)),
    }
}

fn bridge_card(r: &Value, has_wallet: bool) -> String {
    let qd = &r["quote"];
    let recv = s(qd, "receive");
    let get_amt = recv.split_whitespace().next().unwrap_or("0");
    let get_usd = usd_small(&qd["receiveUsd"]);
    let sign = if has_wallet { r["signLink"].as_str().filter(|l| l.starts_with("https://") || l.starts_with("http://") || l.starts_with('/')).unwrap_or("") } else { "" };
    let bal_ok = if has_wallet && r["balanceOk"].as_bool() == Some(false) { "0" } else { "1" };
    let row = |label: &str, main: String| format!(r#"<div class="qr"><span>{label}</span><b>{}</b></div>"#, esc(&main));
    let mut h = format!(
        r#"<div class="bwrap" data-ok="1" data-getamt="{}" data-getusd="{}" data-sign="{}" data-balok="{bal_ok}"><details class="qdet" open><summary><span>{} · {}</span><span class="chev"></span></summary>"#,
        esc(get_amt), esc(&get_usd), esc(sign), esc(s(qd, "route")), esc(s(qd, "eta"))
    );
    h.push_str(&row("At least", s(qd, "receiveAtLeast").to_string()));
    h.push_str(&row("Fees", usd_small(&qd["feesUsd"])));
    h.push_str(&row("Network fee", usd_small(&qd["gasUsd"])));
    h.push_str(&row("Time", s(qd, "eta").to_string()));
    h.push_str(&row("Route", s(qd, "route").to_string()));
    h.push_str("</details>");
    // Who receives stands in its own field right above.
    for w in r["warnings"].as_array().into_iter().flatten().filter_map(|w| w.as_str()).filter(|w| !w.starts_with("The money goes to ")) {
        h.push_str(&format!(r#"<div class="warnbox">{}</div>"#, note(w, true)));
    }
    h.push_str("</div>");
    h
}

fn status_card(r: &Value) -> String {
    let mut h = String::from(r#"<div class="qcard">"#);
    for (k, label) in [("status", "Status"), ("detail", "Detail"), ("sent", "Sent"), ("received", "Received"), ("receivingTx", "Arrival transaction"), ("note", "Note")] {
        let v = match (k, r[k].as_str()) { ("status", Some("DONE")) => "Delivered".into(), ("status", Some("PENDING")) => "On its way".into(), ("status", Some("FAILED")) => "Not delivered".into(), ("status", Some("NOT_FOUND")) => "Not found yet".into(), ("note", _) if r["status"] != "NOT_FOUND" => String::new(), _ => plain(&r[k]) };
        if !v.is_empty() {
            h.push_str(&format!(r#"<div class="qr"><span>{label}</span><b>{}</b></div>"#, esc(&v)));
        }
    }
    if r["status"].is_null() {
        h.push_str(&format!(r#"<div class="qr"><span>Answer</span><b>{}</b></div>"#, esc(&r.to_string().chars().take(300).collect::<String>())));
    }
    h.push_str("</div>");
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wallets_answer_is_never_kept_in_the_page() {
        // "Still reading" was kept for 30 seconds, so every later look got it again and no balance came.
        let site = include_str!("../web.rs");
        assert!(site.contains("!(o&&o.cache==='no-store')&&u.origin===location.origin&&FRAG") && !site.contains(r"(catalog|tokens)"));
        assert!(RUN_JS.contains("fetch(url,{credentials:'same-origin',cache:'no-store'})"));
    }

    #[test]
    fn the_bridge_never_shows_another_coins_balance() {
        // "USDC" counted as the network's own coin, so a wallet with more ETH than USDC saw its ETH as its USDC.
        let held = BRIDGE_JS.split("function held(").nth(1).unwrap().split('\n').next().unwrap();
        assert!(!held.contains("isNative("), "{held}");
    }

    #[test]
    fn swap_and_bridge_read_balances_with_one_code() {
        // The bridge asked once and showed no balance while a wallet was still being read.
        for js in [SWAP_JS, BRIDGE_JS] {
            assert!(js.contains("window.btbTokens(") && js.contains("U=window.btbBal") && !js.contains("fetch('/swap/tokens"));
        }
    }

    #[test]
    fn the_bridge_signs_on_its_own_page() {
        // One press as on Swap: the button runs the steps here, and only a Safe leaves for the sign page.
        assert!(BRIDGE_JS.contains("window.btbRun(P") && BRIDGE_JS.contains("/pools/lp/bridge?") && !BRIDGE_JS.contains("location.href=signUrl"));
    }

    #[test]
    fn the_bridge_page_uses_the_wallet_of_each_side() {
        // The receiving address goes with the quote and with the build, and only between networks with other addresses.
        for want in ["function ask(){return qs()+(other()&&recOk()", "'/swap/bridge/quote?'+ask()", "'/pools/lp/bridge?'+ask()"] {
            assert!(BRIDGE_JS.contains(want), "{want}");
        }
        assert!(!SWAP_JS.contains("function ask(){return qs()"));
        let (s, e) = ("H8sMJSCQxfKiFTCfDR3DUMLPwcRbM61LGFJ8N4dK3WjS", "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045");
        let mut h = HeaderMap::new();
        h.insert("cookie", format!("btb_wallet={e}; btb_sol={s}").parse().unwrap());
        let qm = |f: &str, t: &str, r: &str| HashMap::from([("fromChain".to_string(), f.to_string()), ("toChain".into(), t.into()), ("recipient".into(), r.into())]);
        let (a, w) = bridge_args(&h, &qm("solana", "8453", e));
        assert!(w.as_deref() == Some(s) && a["wallet"] == s && a["recipient"] == e);
        let (a, w) = bridge_args(&h, &qm("8453", "1", s));
        assert!(w.as_deref() == Some(e) && a.get("recipient").is_none());
        // No Sui wallet connected: a price only.
        let (a, w) = bridge_args(&h, &qm("sui", "8453", e));
        assert!(w.is_none() && crate::sui::is_address(a["wallet"].as_str().unwrap()));
    }

    #[test]
    fn details_are_collapsed() {
        let q = json!({ "rate": "1 USDC = 0.0007 ETH", "priceImpactPct": 0.2, "btbFeePct": 1.0, "gasUsd": 0.01, "route": "pancake-v3", "warning": "Thin pool" });
        let h = swap_details(&q);
        assert!(h.starts_with("<details class=\"qdet\"><summary>") && !h.contains(" open"));
        for want in ["1 USDC = 0.0007 ETH", "Price impact", "0.2%", "BTB fee", "pancake-v3", "Thin pool"] {
            assert!(h.contains(want), "missing {want}");
        }
        assert!(h.find("<summary>").unwrap() < h.find("Price impact").unwrap());
    }

    #[test]
    fn labels_survive_any_text() {
        assert_eq!(sym_label("0x833589fcd6edb6e08f4c7c32d4f71b54bda02913").chars().filter(|c| c.is_ascii_hexdigit()).count(), 9);
        // From the page address, so anyone can send it: cutting inside a letter would panic.
        assert!(!sym_label("0xааааааааааааааа").is_empty());
    }

    #[test]
    fn amounts_and_cards() {
        assert!(valid_amount("10") && valid_amount("0.25") && !valid_amount("0") && !valid_amount("1e3") && !valid_amount("") && !valid_amount("1.") && !valid_amount("-2"));
        let b = bridge_card(&json!({ "quote": { "send": "10 USDC on Base", "receive": "9.9 USDC", "receiveAtLeast": "9.8 USDC", "feesUsd": 0.12, "gasUsd": 0.01, "eta": "under a minute once the source transaction confirms", "route": "across", "sendUsd": 10.0, "receiveUsd": 9.9 }, "balanceOk": false, "signLink": "https://btb.finance/sign/x", "warnings": ["Quote goes stale"] }), true);
        for want in ["data-getamt=\"9.9\"", "data-balok=\"0\"", "9.8 USDC", "https://btb.finance/sign/x", "Quote goes stale", "across"] {
            assert!(b.contains(want), "missing {want}");
        }
    }
}
