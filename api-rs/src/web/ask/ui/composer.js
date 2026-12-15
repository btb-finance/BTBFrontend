// The composer: a rounded card with the text, then a toolbar: plus menu, mode chips, model, context ring, mic, send.
var models=[];
function ring(pct){pct=Math.max(0,Math.min(100,+pct||0));var c=$('ask-ring');if(!c)return;c.querySelector('circle.v').style.strokeDashoffset=(50.27*(1-pct/100)).toFixed(2);c.querySelector('b').textContent=Math.round(pct)+'%';c.classList.toggle('hot',pct>=80)}
function grow(){var t=$('ask-in');t.style.height='auto';t.style.height=Math.min(t.scrollHeight,180)+'px'}
function setBusy(b){busy=b;var s=$('ask-go');s.classList.toggle('stop',b);s.setAttribute('aria-label',b?'Stop':'Send');s.innerHTML=b?'<svg width="16" height="16" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><rect x="6" y="6" width="12" height="12" rx="2"/></svg>':'<svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 19V5"/><path d="m5 12 7-7 7 7"/></svg>'}
function chipsState(){return {plan:!$('chip-plan').hidden&&$('chip-plan').getAttribute('aria-pressed')==='true',wallet:$('chip-wallet').getAttribute('aria-pressed')==='true'}}
['chip-plan','chip-wallet'].forEach(function(id){$(id).addEventListener('click',function(){var b=$(id),on=b.getAttribute('aria-pressed')!=='true';b.setAttribute('aria-pressed',on);b.classList.toggle('on',on);try{localStorage.setItem('btb-'+id,on?'1':'0')}catch(e){}})});
['chip-plan','chip-wallet'].forEach(function(id){try{var v=localStorage.getItem('btb-'+id);if(v!==null){var on=v==='1';$(id).setAttribute('aria-pressed',on);$(id).classList.toggle('on',on)}}catch(e){}});
$('ask-in').addEventListener('input',grow);
$('ask-plus').addEventListener('click',function(e){e.stopPropagation();var m=$('ask-menu');m.hidden=!m.hidden});
document.addEventListener('click',function(e){var m=$('ask-menu');if(m&&!m.hidden&&!m.contains(e.target))m.hidden=true});
$('ask-menu').addEventListener('click',function(e){var b=e.target.closest('button');if(!b)return;$('ask-menu').hidden=true;if(b.dataset.a==='new')newChat();else if(b.dataset.a==='hist')openHist();else if(b.dataset.a==='share')openShare();else if(b.dataset.a==='wallet'){var w=$('walletbtn');if(w)w.click()}});
