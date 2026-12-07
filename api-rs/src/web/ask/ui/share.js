// Share chat: a sheet with Only me or Anyone with the link, the link and its expiry, and a preview of what people will see.
var sharing={on:false,url:'',days:7};
function shareChatId(){return chatId}
function paintShare(){var any=sharing.on;$('share-seg').querySelectorAll('button').forEach(function(b){b.classList.toggle('on',(b.dataset.m==='all')===any)});
 $('share-note').textContent=any?'Anyone with the link can view it.':'Only you can open this chat.';$('share-link').hidden=!any;$('share-exp').hidden=!any;if(any){$('share-url').textContent=sharing.url;$('share-days').value=String(sharing.days)}}
async function openShare(){if(!chatId||!stored)return;$('ask-share').hidden=false;$('share-title').textContent='Loading...';
 var r=await fetch('/ask/share?chat_id='+encodeURIComponent(chatId),{credentials:'same-origin',cache:'no-store'});var j=r.ok?await r.json():{on:false};
 sharing.on=!!j.on;sharing.url=j.url||'';sharing.days=j.on&&j.expires?Math.max(1,Math.round((j.expires-Date.now()/1000)/86400)):(j.on?0:7);
 if(sharing.on&&[1,7,30,0].indexOf(sharing.days)<0)sharing.days=sharing.days>20?30:sharing.days>3?7:1;
 var first=document.querySelector('.m.u');$('share-title').textContent=(first?first.textContent:'This chat').slice(0,60)+' · BTB Ask';
 var ms=[].slice.call(document.querySelectorAll('#ask-msgs .m')).slice(0,2);$('share-prev').innerHTML=ms.map(function(m){var u=m.classList.contains('u');return '<div class="pv"><b>'+(u?'You':'BTB Agent')+'</b><p>'+esc((m.innerText||'').replace(/\s+/g,' ').slice(0,160))+'</p></div>'}).join('');
 paintShare()}
async function setShare(on,days){var r=await post('/ask/share',{chat_id:chatId,on:on,days:days});var j=r.ok?await r.json():null;if(!j)return;sharing.on=!!j.on;sharing.url=j.url||'';sharing.days=days;paintShare()}
$('ask-share-btn').addEventListener('click',openShare);
$('share-x').addEventListener('click',function(){$('ask-share').hidden=true});$('ask-share').addEventListener('click',function(e){if(e.target===$('ask-share'))$('ask-share').hidden=true});
$('share-seg').addEventListener('click',function(e){var b=e.target.closest('button');if(!b)return;setShare(b.dataset.m==='all',+$('share-days').value||7)});
$('share-days').addEventListener('change',function(){if(sharing.on)setShare(true,+$('share-days').value)});
$('share-copy').addEventListener('click',function(e){copyText(e.target,sharing.url)});
