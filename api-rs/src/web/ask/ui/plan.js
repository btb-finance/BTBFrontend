// The plan card: a title, the steps with a tick, a spinner or a number, and a note on the right of each as it finishes.
function planEl(plan,live){var d=el('div','plan'+(live?' live':''));
 var steps=plan.steps.map(function(s){return typeof s==='string'?{title:s,state:'pending',note:''}:s});
 function icon(s,i){return s.state==='done'?'<span class="pi done">'+ICON.check+'</span>':s.state==='running'?'<span class="pi run"><i></i><i></i><i></i></span>':'<span class="pi">'+(i+1)+'</span>'}
 function paint(){var n=steps.length,k=steps.findIndex(function(s){return s.state!=='done'}),fin=k<0;
  d.innerHTML='<div class="plh">'+ICON.spark+'<b>'+esc(plan.title)+'</b></div><div class="plb"><div class="pls">'+(fin?'All '+n+' steps done':'Step '+(k+1)+' of '+n)+'</div><ul class="pll">'+steps.map(function(s,i){return '<li class="'+s.state+'">'+icon(s,i)+'<span class="pt">'+esc(s.title)+'</span><span class="pn">'+esc(s.note||'')+'</span></li>'}).join('')+'</ul></div>'+(live?'<div class="plf"><span>Working on it</span><button type="button" class="pstop">Stop</button></div>':'')}
 paint();
 return {el:d,set:function(i,state,note){if(steps[i]){steps[i].state=state;if(note)steps[i].note=note;paint()}}}}
