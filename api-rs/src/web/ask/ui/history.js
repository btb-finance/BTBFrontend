// Saved chats: the History sheet, opening one, starting a new one.
function save(){if(stored)return;try{sessionStorage.setItem(KEY,JSON.stringify(hist.slice(-20)))}catch(e){}}
async function loadChat(id){try{var r=await fetch('/ask/chat?id='+encodeURIComponent(id),{credentials:'same-origin',cache:'no-store'});if(!r.ok)return false;var j=await r.json();chatId=id;try{localStorage.setItem('btb-ask-chat',id)}catch(e){}show(j.messages||[]);return true}catch(e){return false}}
async function chats(){try{var r=await fetch('/ask/chats',{credentials:'same-origin',cache:'no-store'});return await r.json()}catch(e){return null}}
function newChat(){chatId='';hist=[];try{localStorage.removeItem('btb-ask-chat');sessionStorage.removeItem(KEY)}catch(e){}show([]);$('ask-hist').hidden=true;$('ask-in').focus&&window.innerWidth>1000&&$('ask-in').focus()}
async function openHist(){var j=await chats();if(!j)return;$('ask-hist').hidden=false;var l=$('ask-hl');
 l.innerHTML=j.chats.length?j.chats.map(function(c){return '<div class="hrow"><button type="button" class="o" data-id="'+esc(c.id)+'"><b>'+esc(c.title)+'</b><i>'+esc(ago(c.updated))+'</i></button><button type="button" class="x" data-del="'+esc(c.id)+'" aria-label="Delete chat">&times;</button></div>'}).join(''):'<div class="muted" style="padding:16px">No saved chats yet.</div>';
 $('ask-hnote').textContent=j.signedIn?'Saved for 90 days on your wallet account':'Saved for 90 days on this device. Sign in on the Account page to see them elsewhere.'}
$('ask-hist-btn').addEventListener('click',openHist);$('ask-hist-x').addEventListener('click',function(){$('ask-hist').hidden=true});$('ask-new').addEventListener('click',newChat);
$('ask-hist').addEventListener('click',async function(e){if(e.target===$('ask-hist')){$('ask-hist').hidden=true;return}var o=e.target.closest('[data-id]'),x=e.target.closest('[data-del]');
 if(o){await loadChat(o.dataset.id);$('ask-hist').hidden=true}
 else if(x){await post('/ask/chat/delete',{id:x.dataset.del});if(x.dataset.del===chatId)newChat();openHist()}});
$('ask-del-all').addEventListener('click',async function(){if(!confirm('Delete all your saved chats?'))return;await post('/ask/chat/delete',{all:true});newChat();openHist()});

// The chat list that stays open at the left on wide screens.
async function paintSide(){var j=await chats();var l=$('side-list');if(!l||!j)return;
 l.innerHTML=j.chats.length?j.chats.map(function(c){return '<div class="hrow'+(c.id===chatId?' on':'')+'"><button type="button" class="o" data-id="'+esc(c.id)+'"><b>'+esc(c.title)+'</b><i>'+esc(ago(c.updated))+'</i></button><button type="button" class="x" data-del="'+esc(c.id)+'" aria-label="Delete chat">&times;</button></div>'}).join(''):'<div class="muted" style="padding:12px">No saved chats yet.</div>'}
if($('ask-side')){$('side-new').addEventListener('click',function(){newChat();paintSide()});
 $('side-list').addEventListener('click',async function(e){var o=e.target.closest('[data-id]'),x=e.target.closest('[data-del]');
  if(o){await loadChat(o.dataset.id);paintSide()}
  else if(x){await post('/ask/chat/delete',{id:x.dataset.del});if(x.dataset.del===chatId)newChat();paintSide()}})}
