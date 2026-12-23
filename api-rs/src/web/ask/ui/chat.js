// Starting up, the model list, and asking: the stream of events becomes charts, approval cards, then the answer.
var booted=(async function(){var j=await chats();stored=!!(j&&j.stored);
 if(stored){$('ask-hist-btn').hidden=false;$('ask-menu').querySelector('[data-a=hist]').hidden=false;$('ask-menu').querySelector('[data-a=share]').hidden=false;$('ask-share-btn').hidden=false;$('ask-note').textContent='Chats are saved on BTB for 90 days. Delete them any time in History. Free models may log questions: do not paste private keys.';
  var last='';try{last=localStorage.getItem('btb-ask-chat')||''}catch(e){}
  var ok=last?await loadChat(last):false;if(!ok&&j.chats.length)await loadChat(j.chats[0].id);paintSide()}
 else{try{hist=JSON.parse(sessionStorage.getItem(KEY)||'[]')}catch(e){hist=[]}show(hist);$('ask-note').textContent='Chats stay in this tab only. Free models may log questions: do not paste private keys.'}})();
function parseModelName(raw){var free=/\(free\)\s*$/i.test(raw);var clean=raw.replace(/\s*\(free\)\s*$/i,'').trim();if(/^auto\b/i.test(clean))return{title:'Auto',sub:'Picks the best available model',free:free};var i=clean.indexOf(':');if(i>0)return{title:clean.slice(i+1).trim(),sub:clean.slice(0,i).trim(),free:free};return{title:clean,sub:'',free:free}}
function renderModelMenu(curId){var menu=$('ask-mdl-menu'),lbl=$('ask-mdl-lbl');if(!menu)return;menu.innerHTML=models.map(function(m){var p=parseModelName(m.name||m.id),on=m.id===curId;if(on&&lbl)lbl.textContent=p.title;return '<button type="button" role="option" aria-selected="'+(on?'true':'false')+'" data-id="'+esc(m.id)+'" class="'+(on?'on':'')+'"><span class="mt"><b>'+esc(p.title)+'</b>'+(p.sub?'<small>'+esc(p.sub)+'</small>':'')+'</span>'+(p.free?'<span class="mtag">Free</span>':'')+'<span class="mchk" aria-hidden="true">'+(on?'✓':'')+'</span></button>'}).join('')}
fetch('/ask/models',{cache:'no-store'}).then(function(r){return r.json()}).then(function(j){models=j.models||[];var inp=$('ask-model'),saved='';try{saved=localStorage.getItem('btb-ask-model')||''}catch(e){}
 var cur=(saved&&models.some(function(m){return m.id===saved}))?saved:(models[0]?models[0].id:'');
 inp.value=cur;renderModelMenu(cur);
 if(j.configured===false){$('ask-note').textContent='The agent is not switched on yet.'}
 // A question typed on the home page starts a new chat here; without the agent it waits in the box.
 var next='';try{next=sessionStorage.getItem('btb-ask-next')||'';sessionStorage.removeItem('btb-ask-next')}catch(e){}
 if(next)booted.catch(function(){}).then(function(){newChat();if(j.configured===false){$('ask-in').value=next;grow()}else ask(next)})}).catch(function(){});
(function(){var btn=$('ask-mdl-btn'),menu=$('ask-mdl-menu'),inp=$('ask-model');if(!btn||!menu)return;
 btn.addEventListener('click',function(e){e.stopPropagation();var pm=$('ask-menu');if(pm)pm.hidden=true;menu.hidden=!menu.hidden;btn.setAttribute('aria-expanded',String(!menu.hidden))});
 menu.addEventListener('click',function(e){var b=e.target.closest('button[data-id]');if(!b)return;var id=b.dataset.id;inp.value=id;try{localStorage.setItem('btb-ask-model',id)}catch(_){}renderModelMenu(id);menu.hidden=true;btn.setAttribute('aria-expanded','false')});
 document.addEventListener('click',function(e){if(!menu.hidden&&!menu.contains(e.target)&&e.target!==btn){menu.hidden=true;btn.setAttribute('aria-expanded','false')}});
 document.addEventListener('keydown',function(e){if(e.key==='Escape'&&!menu.hidden){menu.hidden=true;btn.setAttribute('aria-expanded','false')}})})();
// The bear tells a new answer: it talks for a moment while the lines come in, then sits still.
function talk(d){if(!BEAR)return;var b=d.querySelector('.bw');d.classList.add('fresh');if(b)b.className='bw talk';setTimeout(function(){d.classList.remove('fresh');if(b)b.className='bw'},2600)}
async function ask(text){if(busy||!text.trim())return;setBusy(true);add('user',esc(text));$('ask-in').value='';grow();
 var tk=thinkEl(),w=tk.el;$('ask-msgs').appendChild(w);w.scrollIntoView({block:'end'});function endThink(){tk.stop();w.remove()}
 var fl=chipsState();ctl=new AbortController();
 try{var r=await fetch('/ask/send',{method:'POST',signal:ctl.signal,headers:{'content-type':'application/json'},credentials:'same-origin',body:JSON.stringify({message:text,chat_id:chatId,wallet:fl.wallet,history:stored?[]:hist.slice(-10).map(function(h){return{role:h.role,content:h.content}}),model:$('ask-model').value})});
  if(!r.ok){var j=await r.json().catch(function(){return{}});endThink();add('assistant',esc(j.error||'The agent could not answer just now.'));setBusy(false);return}
  var rd=r.body.getReader(),dec=new TextDecoder(),buf='',done=false;
  function handleLine(line){if(!line)return;var e;try{e=JSON.parse(line)}catch(_){return}
   if(e.t==='ping')return;
   if(e.t==='chat'){chatId=e.id;try{localStorage.setItem('btb-ask-chat',e.id)}catch(_){}}
   else if(e.t==='thought'){tk.thought(e.text);w.scrollIntoView({block:'end'})}
   else if(e.t==='action'){tk.action(e);w.scrollIntoView({block:'end'})}
   else if(e.t==='chart'){var ch=chartEl(e.chart);ch.classList.add('live');$('ask-msgs').insertBefore(ch,w)}
   else if(e.t==='card'){var ca=approvalEl(e.card);ca.classList.add('live');$('ask-msgs').insertBefore(ca,w)}
   else if(e.t==='done'){done=true;endThink();document.querySelectorAll('.live').forEach(function(n){n.remove()});talk(add('assistant',render(e.reply),e.steps,e.extra));ring(e.extra&&e.extra.context?e.extra.context.pct:0);hist.push({role:'user',content:text},{role:'assistant',content:e.reply,steps:e.steps,extra:e.extra});save();if(stored)paintSide()}
   else if(e.t==='error'){done=true;endThink();document.querySelectorAll('.live').forEach(function(n){n.remove()});add('assistant',esc(e.message))}}
  while(true){var x=await rd.read();if(x.done)break;buf+=dec.decode(x.value,{stream:true});var ls=buf.split('\n');buf=ls.pop();for(var i=0;i<ls.length;i++)handleLine(ls[i])}
  if(buf.trim())handleLine(buf.trim());
  if(!done){endThink();add('assistant','The agent could not answer just now. Try again.')}
 }catch(e){endThink();document.querySelectorAll('.live').forEach(function(n){n.remove()});add('assistant',e&&e.name==='AbortError'?'Stopped.':'The agent could not answer just now. Try again.')}
 setBusy(false);ctl=null}
$('ask-form').addEventListener('submit',function(e){e.preventDefault();if(busy){ctl&&ctl.abort();return}ask($('ask-in').value)});
$('ask-in').addEventListener('keydown',function(e){if(e.key==='Enter'&&!e.shiftKey&&window.innerWidth>1000){e.preventDefault();$('ask-form').requestSubmit()}});
$('ask-sug').addEventListener('click',function(e){var b=e.target.closest('button');if(b)ask(b.dataset.q||b.textContent)});
function exitAsk(){if(history.length>1){history.back()}else{location.href='/pools'}}
var exBtn=$('ask-exit');if(exBtn)exBtn.onclick=exitAsk;
(function(){var sx=0,sy=0,edge=false;root.addEventListener('touchstart',function(e){if(e.touches.length!==1)return;sx=e.touches[0].clientX;sy=e.touches[0].clientY;edge=sx<28},{passive:true});root.addEventListener('touchend',function(e){if(!edge||!e.changedTouches.length)return;edge=false;var dx=e.changedTouches[0].clientX-sx,dy=Math.abs(e.changedTouches[0].clientY-sy);if(dx>80&&dy<60)exitAsk()},{passive:true})})();
setBusy(false);
