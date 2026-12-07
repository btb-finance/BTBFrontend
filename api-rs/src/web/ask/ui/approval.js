// The approval card: what will change, what it costs, what was checked, then Cancel or Sign in wallet. The text comes from
// the build tool's own `preview`; signing happens in the person's wallet through window.btbRun.
function approvalEl(c){var p=c.preview,d=el('div','appr');
 if(!p){p={title:c.title,chain:'',changes:[],rows:c.steps.map(function(s,i){return {label:'Step '+(i+1),value:s}}),scope:'',checks:[{label:c.dry==='passed'?'Dry run passed':'Dry run '+c.dry,state:c.dry==='passed'?'ok':'wait'}],warnings:c.warnings||[],footnote:''}}
 var ch=(p.changes||[]).map(function(x){var side=x.tone==='in'?'in':'out';
  return '<div class="ach"><span class="aic">'+(x.tone==='in'?'+':'&minus;')+'</span><span class="al"><b>'+esc(x.label)+'</b><i>'+esc(x.detail||'')+'</i></span><span class="ar"><b class="'+side+'">'+esc(x.amount)+'</b>'+(x.usd?'<i>'+esc(x.usd)+'</i>':'')+(x.before!=null?'<i>'+(x.after!=null?esc(x.before)+' &rarr; '+esc(x.after):'You hold '+esc(x.before))+'</i>':'')+'</span></div>'}).join('');
 var rows=(p.rows||[]).map(function(r){return '<div class="arow"><span>'+esc(r.label)+'</span><b>'+esc(r.value)+'</b></div>'}).join('');
 var checks=(p.checks||[]).map(function(k){return '<div class="achk '+esc(k.state)+'"><i></i>'+esc(k.label)+'</div>'}).join('');
 var warn=(p.warnings||[]).map(function(w){return '<div class="awarn">'+esc(w)+'</div>'}).join('');
 d.innerHTML='<div class="ahd"><span class="aicon">'+ICON.swap+'</span><b>'+esc(p.title)+'</b><span class="achain">'+esc(p.chain||'')+'</span></div>'+
  (ch?'<div class="asec"><div class="ak">What will change</div>'+ch+'</div>':'')+(rows?'<div class="asec arows">'+rows+'</div>':'')+
  (p.scope?'<div class="asec ascope">'+ICON.shield+'<span>'+esc(p.scope)+'</span></div>':'')+
  '<div class="asec">'+checks+warn+'</div><div class="aft"><button type="button" class="acancel">Cancel</button><button type="button" class="aok">Sign in wallet</button></div><div class="amsg" role="status" aria-live="polite"></div>'+(p.footnote?'<div class="afoot">'+esc(p.footnote)+'</div>':'');
 var ok=d.querySelector('.aok'),msg=d.querySelector('.amsg'),busyS=false;
 var say=function(t,k){msg.textContent=t||'';msg.className='amsg'+(k?' '+k:'')};
 d.querySelector('.acancel').addEventListener('click',function(){if(busyS)return;d.classList.add('done');d.querySelector('.aft').remove();say('Cancelled. Nothing was signed.')});
 ok.addEventListener('click',async function(){if(busyS)return;if(!cw()){var w=$('walletbtn');if(w)w.click();return}busyS=true;say('');
  try{ok.disabled=true;ok.textContent='Preparing...';var r=await fetch('/ask/sign?link='+encodeURIComponent(c.link),{credentials:'same-origin',cache:'no-store'});var P=await r.json();if(!r.ok)throw new Error(P.error||'Could not prepare the steps');
   if(P.fallback){location.href=P.fallback;return}
   await window.btbRun(P,{go:function(t){ok.textContent=t},say:function(t){say(t)}});
   d.classList.add('done');d.querySelector('.aft').remove();say('Signed. Your balances will refresh.','okm');fetch('/swap/done',{credentials:'same-origin'})
  }catch(e){say(e&&e.code===4001?'Cancelled in your wallet. Nothing was sent.':((e&&(e.shortMessage||e.message))||'Stopped'),'err');ok.disabled=false;ok.textContent='Sign in wallet'}
  busyS=false});
 return d}
