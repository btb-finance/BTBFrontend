// The thinking block: an animated icon, what the agent is doing with a timer, its note on what you asked, and a checklist of
// what it ran. While it works the block is open; in the finished message it folds into "Worked for 4 s".
var DOTS='<span class="dots"><i></i><i></i><i></i><i></i><i></i><i></i><i></i><i></i><i></i></span>';
function actRow(a){var ic=a.state==='done'?ICON.check:a.state==='failed'?'&times;':'';return '<li class="'+esc(a.state)+'"><span class="ai">'+ic+'</span><span class="al">'+esc(a.label)+'</span>'+(a.detail?'<span class="ad">'+esc(a.detail)+'</span>':'')+'</li>'}
function thinkEl(){var d=el('div','think live'),acts=[],t0=Date.now();
 d.innerHTML='<div class="thh">'+DOTS+'<b class="thv">Thinking...</b><span class="tt">0s</span><button type="button" class="tch" aria-label="Show or hide details">'+ICON.down+'</button></div><div class="thb"><p class="tho" hidden></p><ul class="tha"></ul></div>';
 var tt=d.querySelector('.tt'),v=d.querySelector('.thv'),tho=d.querySelector('.tho'),ul=d.querySelector('.tha');
 var timer=setInterval(function(){tt.textContent=Math.round((Date.now()-t0)/1000)+'s'},500);
 d.querySelector('.tch').addEventListener('click',function(){d.classList.toggle('shut')});
 return {el:d,
  thought:function(t){tho.hidden=false;tho.textContent=t},
  action:function(e){acts[e.i]={label:e.label,state:e.state,detail:e.detail};ul.innerHTML=acts.map(actRow).join('');if(e.state==='running')v.textContent=e.doing+'...'; else v.textContent='Thinking...'},
  stop:function(){clearInterval(timer)}}}
function workedEl(ex){var r=ex.ran||{},n=(r.tools||[]).length,s=((r.wall||r.ms||0)/1000).toFixed(1);var d=el('details','think done');
 d.innerHTML='<summary>'+DOTS+'<b>Worked for '+s+' s</b><span class="tt">'+n+(n===1?' tool':' tools')+(r.rows?' &middot; '+r.rows+(r.rows===1?' row':' rows'):'')+'</span>'+ICON.down+'</summary><div class="thb">'+(ex.thought?'<p class="tho">'+esc(ex.thought)+'</p>':'')+'<ul class="tha">'+(ex.actions||[]).map(actRow).join('')+'</ul></div>';return d}
