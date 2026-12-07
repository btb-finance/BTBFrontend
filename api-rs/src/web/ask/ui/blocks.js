// Code in an answer: an HTML file becomes a live preview in a sandboxed frame (no access to this page, no network) with a
// Code tab; other code is shown with a Copy button.
var FRAME_NOTE='<meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="Content-Security-Policy" content="default-src \'none\'; img-src data: blob:; style-src \'unsafe-inline\'; script-src \'unsafe-inline\'; font-src data:"><style>:root{color-scheme:light dark}body{margin:0;font-family:system-ui,-apple-system,Segoe UI,Roboto,sans-serif}</style><script>function __h(){parent.postMessage({btbH:document.documentElement.scrollHeight},"*")}addEventListener("load",__h);new ResizeObserver(__h).observe(document.documentElement)<\/script>';
window.addEventListener('message',function(e){if(!e.data||typeof e.data.btbH!=='number')return;document.querySelectorAll('.cb2 iframe').forEach(function(f){if(f.contentWindow===e.source)f.style.height=Math.max(160,Math.min(720,e.data.btbH+2))+'px'})});
function copyText(btn,text){try{navigator.clipboard.writeText(text).then(function(){var o=btn.textContent;btn.textContent='Copied';setTimeout(function(){btn.textContent=o},1400)},function(){btn.textContent='Not copied'})}catch(_){btn.textContent='Not copied'}}
function hydrateBlocks(root){root.querySelectorAll('.cb2').forEach(function(b){if(b.dataset.done)return;b.dataset.done='1';var lang=b.dataset.lang,code=b.dataset.code,isUI=/^(html|htm)$/i.test(lang)&&/<\w/.test(code);
 b.removeAttribute('data-code');b.className='cb2'+(isUI?' ui':'');
 var pre='<pre><code></code></pre>';
 if(isUI){b.innerHTML='<div class="cbh"><div class="cbt"><button type="button" class="on" data-t="p">Preview</button><button type="button" data-t="c">Code</button></div><span class="cba"><button type="button" data-a="copy">Copy code</button><button type="button" data-a="big">Expand</button></span></div><div class="cbp"><iframe sandbox="allow-scripts" title="Preview" loading="lazy"></iframe></div><div class="cbc" hidden>'+pre+'</div>';
  b.querySelector('iframe').srcdoc=FRAME_NOTE+code}
 else{b.innerHTML='<div class="cbh"><span class="cbl">'+esc(lang)+'</span><span class="cba"><button type="button" data-a="copy">Copy</button></span></div><div class="cbc">'+pre+'</div>'}
 b.querySelector('code').textContent=code;
 b.addEventListener('click',function(e){var t=e.target.closest('button');if(!t)return;
  if(t.dataset.t){b.querySelectorAll('.cbt button').forEach(function(x){x.classList.toggle('on',x===t)});b.querySelector('.cbp').hidden=t.dataset.t!=='p';b.querySelector('.cbc').hidden=t.dataset.t!=='c'}
  else if(t.dataset.a==='copy')copyText(t,code);
  else if(t.dataset.a==='big'){var on=b.classList.toggle('big');t.textContent=on?'Close':'Expand';document.body.classList.toggle('noscroll',on)}})})}
