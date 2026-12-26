// The thinking block: an animated icon, what the agent is doing with a timer, its note on what you asked, and a checklist of
// what it ran. While it works the block is open; in the finished message it folds into "Worked for 4 s".
var DOTS='<span class="dots"><i></i><i></i><i></i><i></i><i></i><i></i><i></i><i></i><i></i></span>';
// The bear at work, on BTB only (psxlens.com keeps the dots): it ponders, hunts with a magnifying glass, writes, then talks.
var BEAR=root.dataset.bear!=null;
function bearHtml(mode){return '<span class="bw '+mode+'" aria-hidden="true"><b class="cub"></b><u></u><span class="pz"><i></i><i></i><i></i></span><svg class="gl" viewBox="0 0 24 24" fill="none"><path d="m14.500 14.500 6.500 6.500" stroke="#8a5a2b" stroke-width="4" stroke-linecap="round"/><circle cx="9.500" cy="9.500" r="7" fill="#bfe3ff" fill-opacity=".55" stroke="#1d1d1f" stroke-width="2.400"/><path d="M6 8.500A4 4 0 0 1 9 5.500" stroke="#fff" stroke-width="1.800" stroke-linecap="round"/></svg><svg class="pn" viewBox="0 0 24 24"><path d="M3 21l1.500-5.500L16 4l4 4L8.500 19.500z" fill="#FFC21A" stroke="#1d1d1f" stroke-width="1.800" stroke-linejoin="round"/><path d="M3 21l1.500-5.500 4 4z" fill="#1d1d1f"/></svg></span>'}
function actRow(a){var ic=a.state==='done'?ICON.check:a.state==='failed'?ICON.minus:'';return '<li class="'+esc(a.state)+'"><span class="ai">'+ic+'</span><span class="al">'+esc(a.label)+'</span>'+(a.detail?'<span class="ad">'+esc(a.detail)+'</span>':'')+'</li>'}
function thinkEl(){var d=el('div','think live'),acts=[],t0=Date.now();
 d.innerHTML='<div class="thh">'+(BEAR?bearHtml('ponder'):DOTS)+'<b class="thv">'+(BEAR?'The bear is thinking...':'Thinking...')+'</b><span class="tt">0s</span><button type="button" class="tch" aria-label="Show or hide details">'+ICON.down+'</button></div><div class="thb"><p class="tho" hidden></p><ul class="tha"></ul></div>';
 var tt=d.querySelector('.tt'),v=d.querySelector('.thv'),tho=d.querySelector('.tho'),ul=d.querySelector('.tha');
 var bw=d.querySelector('.bw');function mode(m){if(bw)bw.className='bw '+m}
 var timer=setInterval(function(){tt.textContent=Math.round((Date.now()-t0)/1000)+'s'},500);
 d.querySelector('.tch').addEventListener('click',function(){d.classList.toggle('shut')});
 return {el:d,
  thought:function(t){tho.hidden=false;tho.textContent=t},
  action:function(e){acts[e.i]={label:e.label,state:e.state,detail:e.detail};ul.innerHTML=acts.map(actRow).join('');var run=acts.filter(function(a){return a&&a.state==='running'}).length;if(e.state==='running'){v.textContent=e.doing+'...';mode('hunt')}else if(!run){v.textContent=BEAR?'Putting it together...':'Thinking...';mode('write')}},
  stop:function(){clearInterval(timer)}}}
function workedEl(ex){var r=ex.ran||{},n=(r.tools||[]).length,s=((r.wall||r.ms||0)/1000).toFixed(1);var d=el('details','think done');
 d.innerHTML='<summary>'+(BEAR?'':DOTS)+'<b>Worked for '+s+' s</b><span class="tt">'+n+(n===1?' tool':' tools')+(r.rows?' &middot; '+r.rows+(r.rows===1?' row':' rows'):'')+'</span>'+ICON.down+'</summary><div class="thb">'+(ex.thought?'<p class="tho">'+esc(ex.thought)+'</p>':'')+'<ul class="tha">'+(ex.actions||[]).map(actRow).join('')+'</ul></div>';return d}
