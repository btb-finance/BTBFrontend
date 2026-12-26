// The composer: a rounded card with the text, then a toolbar: how full the chat is (once it matters), mic, send.
var models=[];
function ring(pct){pct=Math.max(0,Math.min(100,+pct||0));var c=$('ask-ring');if(!c)return;c.querySelector('circle.v').style.strokeDashoffset=(50.27*(1-pct/100)).toFixed(2);c.querySelector('b').textContent=Math.round(pct)+'%';c.classList.toggle('hot',pct>=80);c.hidden=pct<60}
function grow(){var t=$('ask-in');t.style.height='auto';t.style.height=Math.min(t.scrollHeight,180)+'px'}
function setBusy(b){busy=b;var s=$('ask-go');s.classList.toggle('stop',b);s.setAttribute('aria-label',b?'Stop':'Send');s.innerHTML=b?'<svg width="16" height="16" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><rect x="6" y="6" width="12" height="12" rx="2"/></svg>':'<svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 19V5"/><path d="m5 12 7-7 7 7"/></svg>'}
$('ask-in').addEventListener('input',grow);
