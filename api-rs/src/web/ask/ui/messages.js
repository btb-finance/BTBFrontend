// A message in the chat: the tools it ran, charts, the words, then any approval cards.
function setHome(on){var a=$('ask');if(a)a.classList.toggle('home',!!on)}
function add(role,html,steps,extra){var d=el('div','m '+(role==='user'?'u':'a'));var ex=extra||{};
 var top=d;if(role!=='user'&&BEAR){top=el('div','who',bearHtml(''));d.appendChild(top)}
 if(role!=='user'&&ex.ran&&ex.ran.tools&&ex.ran.tools.length)top.appendChild(ex.actions?workedEl(ex):ranEl(ex.ran));
 if(role!=='user'&&ex.charts&&ex.charts.length){d.classList.add('wide');ex.charts.forEach(function(c){d.appendChild(chartEl(c))})}
 var body=el('div','ans',html);d.appendChild(body);hydrateBlocks(body);if(body.querySelector('.mtbl'))d.classList.add('wide');
 if(role!=='user'&&ex.cards&&ex.cards.length){d.classList.add('wide');ex.cards.forEach(function(c){d.appendChild(approvalEl(c))})}
 if(role!=='user'&&ex.model){var mn=ex.model,m0=(models||[]).filter(function(m){return m.id===ex.model})[0];if(m0)mn=m0.name;var nm=function(id){var x=(models||[]).filter(function(m){return m.id===id})[0];return x?x.name:id};d.appendChild(el('div','by','Answered by '+esc(mn)+(ex.chosen?'. '+esc(nm(ex.chosen))+' was busy, so another model answered.':'')))}
 if(role!=='user'){var cb=el('div','macts','<button type="button" class="mcp" aria-label="Copy answer" title="Copy"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V6a2 2 0 0 1 2-2h9"/></svg><span>Copy</span></button>');cb.firstChild.addEventListener('click',function(){var b=cb.firstChild,sp=b.querySelector('span');var txt=(body.innerText||'').trim();try{navigator.clipboard.writeText(txt).then(function(){sp.textContent='Copied';setTimeout(function(){sp.textContent='Copy'},1400)},function(){sp.textContent='Not copied'})}catch(_){sp.textContent='Not copied'}});d.appendChild(cb)}
 if(!ex.ran&&steps&&steps.length){d.appendChild(el('div','chips3',steps.map(function(s){return '<span>'+esc(s)+'</span>'}).join('')))}
 $('ask-msgs').appendChild(d);setHome(false);d.scrollIntoView({block:'end'});return d}
function show(msgs){$('ask-msgs').innerHTML='';msgs.forEach(function(h){add(h.role,h.role==='user'?esc(h.content):render(h.content),h.steps,h.extra)});setHome(!msgs.length);
 var last=msgs.filter(function(m){return m.extra&&m.extra.context}).pop();ring(last?last.extra.context.pct:0)}
