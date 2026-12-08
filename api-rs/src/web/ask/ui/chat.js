// Starting up, the model list, and asking: the stream of events becomes a plan card, charts, approval cards, then the answer.
(async function(){var j=await chats();stored=!!(j&&j.stored);
 if(stored){$('ask-hist-btn').hidden=false;$('ask-menu').querySelector('[data-a=hist]').hidden=false;$('ask-menu').querySelector('[data-a=share]').hidden=false;$('ask-share-btn').hidden=false;$('ask-note').textContent='Chats are saved on BTB for 90 days. Delete them any time in History. Free models may log questions: do not paste private keys.';
  var last='';try{last=localStorage.getItem('btb-ask-chat')||''}catch(e){}
  var ok=last?await loadChat(last):false;if(!ok&&j.chats.length)await loadChat(j.chats[0].id);paintSide()}
 else{try{hist=JSON.parse(sessionStorage.getItem(KEY)||'[]')}catch(e){hist=[]}show(hist);$('ask-note').textContent='Chats stay in this tab only. Free models may log questions: do not paste private keys.'}})();
fetch('/ask/models',{cache:'no-store'}).then(function(r){return r.json()}).then(function(j){models=j.models||[];var s=$('ask-model'),saved='';try{saved=localStorage.getItem('btb-ask-model')||''}catch(e){}
 s.innerHTML=models.map(function(m){return '<option value="'+esc(m.id)+'">'+esc(m.name)+'</option>'}).join('');
 if(saved&&[].some.call(s.options,function(o){return o.value===saved}))s.value=saved;s.onchange=function(){try{localStorage.setItem('btb-ask-model',s.value)}catch(e){}};
 if(j.configured===false){$('ask-note').textContent='The agent is not switched on yet.'}}).catch(function(){});
async function ask(text){if(busy||!text.trim())return;setBusy(true);add('user',esc(text));$('ask-in').value='';grow();
 var tk=thinkEl(),w=tk.el;$('ask-msgs').appendChild(w);w.scrollIntoView({block:'end'});function endThink(){tk.stop();w.remove()}
 var livePlan=null,fl=chipsState();ctl=new AbortController();
 try{var r=await fetch('/ask/send',{method:'POST',signal:ctl.signal,headers:{'content-type':'application/json'},credentials:'same-origin',body:JSON.stringify({message:text,chat_id:chatId,plan:fl.plan,wallet:fl.wallet,history:stored?[]:hist.slice(-10).map(function(h){return{role:h.role,content:h.content}}),model:$('ask-model').value})});
  if(!r.ok){var j=await r.json().catch(function(){return{}});endThink();add('assistant',esc(j.error||'The agent could not answer just now.'));setBusy(false);return}
  var rd=r.body.getReader(),dec=new TextDecoder(),buf='',done=false;
  while(true){var x=await rd.read();if(x.done)break;buf+=dec.decode(x.value,{stream:true});var ls=buf.split('\n');buf=ls.pop();
   for(var i=0;i<ls.length;i++){if(!ls[i])continue;var e;try{e=JSON.parse(ls[i])}catch(_){continue}
    if(e.t==='chat'){chatId=e.id;try{localStorage.setItem('btb-ask-chat',e.id)}catch(_){}}
    else if(e.t==='thought'){tk.thought(e.text);w.scrollIntoView({block:'end'})}
    else if(e.t==='action'){tk.action(e);w.scrollIntoView({block:'end'})}
    else if(e.t==='plan'){livePlan=planEl({title:e.title,steps:e.steps},true);$('ask-msgs').insertBefore(livePlan.el,w);livePlan.el.querySelector('.pstop').addEventListener('click',function(){ctl&&ctl.abort()})}
    else if(e.t==='progress'&&livePlan){livePlan.set(e.i,e.state,e.note);w.scrollIntoView({block:'end'});var b=livePlan.el.querySelector('.pstop');if(b)b.addEventListener('click',function(){ctl&&ctl.abort()})}
    else if(e.t==='chart'){var ch=chartEl(e.chart);ch.classList.add('live');$('ask-msgs').insertBefore(ch,w)}
    else if(e.t==='card'){var ca=approvalEl(e.card);ca.classList.add('live');$('ask-msgs').insertBefore(ca,w)}
    else if(e.t==='done'){done=true;endThink();document.querySelectorAll('.live').forEach(function(n){n.remove()});add('assistant',render(e.reply),e.steps,e.extra);ring(e.extra&&e.extra.context?e.extra.context.pct:0);hist.push({role:'user',content:text},{role:'assistant',content:e.reply,steps:e.steps,extra:e.extra});save();if(stored)paintSide()}
    else if(e.t==='error'){done=true;endThink();document.querySelectorAll('.live').forEach(function(n){n.remove()});add('assistant',esc(e.message))}}}
  if(!done){endThink();add('assistant','The agent could not answer just now. Try again.')}
 }catch(e){endThink();document.querySelectorAll('.live').forEach(function(n){n.remove()});add('assistant',e&&e.name==='AbortError'?'Stopped.':'The agent could not answer just now. Try again.')}
 setBusy(false);ctl=null}
$('ask-form').addEventListener('submit',function(e){e.preventDefault();if(busy){ctl&&ctl.abort();return}ask($('ask-in').value)});
$('ask-in').addEventListener('keydown',function(e){if(e.key==='Enter'&&!e.shiftKey&&window.innerWidth>1000){e.preventDefault();$('ask-form').requestSubmit()}});
$('ask-sug').addEventListener('click',function(e){var b=e.target.closest('button');if(b)ask(b.dataset.q||b.textContent)});
setBusy(false);
