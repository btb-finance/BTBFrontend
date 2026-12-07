// Voice: the mic turns the composer into a listening bar with a timer and a live waveform. The words appear in the box as they
// are spoken. The mic button keeps the text, the cross throws this recording away, the arrow stops and sends.
(function(){var SR=window.SpeechRecognition||window.webkitSpeechRecognition,mic=$('ask-mic');if(!SR){mic.hidden=true;return}
 var comp=$('ask-form'),bars=[].slice.call($('vox-wave').children),v={on:false,rec:null,base:'',t0:0,timer:null,raf:0,stream:null,ctx:null,note:''};
 function clock(){var s=Math.floor((Date.now()-v.t0)/1000);$('vox-time').textContent=Math.floor(s/60)+':'+('0'+(s%60)).slice(-2)}
 // The waveform follows the real microphone level when the browser allows it, else it breathes on its own.
 function meter(){bars.forEach(function(b){b.style.height=''});comp.classList.remove('flat');
  if(!navigator.mediaDevices||!navigator.mediaDevices.getUserMedia){comp.classList.add('flat');return}
  navigator.mediaDevices.getUserMedia({audio:true}).then(function(st){if(!v.on){st.getTracks().forEach(function(t){t.stop()});return}v.stream=st;var AC=window.AudioContext||window.webkitAudioContext;v.ctx=new AC();var an=v.ctx.createAnalyser();an.fftSize=64;v.ctx.createMediaStreamSource(st).connect(an);var data=new Uint8Array(an.frequencyBinCount);
   (function tick(){if(!v.on)return;an.getByteFrequencyData(data);bars.forEach(function(b,i){var x=data[(i*2)%data.length]/255;b.style.height=(4+Math.round(x*24))+'px'});v.raf=requestAnimationFrame(tick)})()},function(){comp.classList.add('flat')})}
 function stop(discard){if(!v.on)return;v.on=false;try{v.rec.stop()}catch(_){}clearInterval(v.timer);cancelAnimationFrame(v.raf);if(v.stream)v.stream.getTracks().forEach(function(t){t.stop()});if(v.ctx)try{v.ctx.close()}catch(_){}v.stream=null;v.ctx=null;
  comp.classList.remove('listening');$('ask-vbar').hidden=true;mic.classList.remove('on');if(discard)$('ask-in').value=v.base;grow();$('ask-note').textContent=v.note}
 function start(){if(v.on||busy)return;v.on=true;v.base=$('ask-in').value.trim();v.note=$('ask-note').textContent;
  var rec=v.rec=new SR();rec.lang=document.documentElement.lang||'en-US';rec.continuous=true;rec.interimResults=true;
  rec.onresult=function(e){var t='';for(var i=0;i<e.results.length;i++)t+=e.results[i][0].transcript;$('ask-in').value=(v.base?v.base+' ':'')+t.trim();grow()};
  // A pause can end a recognition run; keep listening until the person stops it.
  rec.onend=function(){if(v.on){try{rec.start()}catch(_){stop(false)}}};rec.onerror=function(e){if(e&&(e.error==='not-allowed'||e.error==='service-not-allowed')){stop(false);$('ask-note').textContent='Microphone access is blocked for this site.'}};
  try{rec.start()}catch(_){v.on=false;return}
  v.t0=Date.now();clock();v.timer=setInterval(clock,500);comp.classList.add('listening');$('ask-vbar').hidden=false;mic.classList.add('on');$('ask-note').textContent='Tap the mic to turn it off; the arrow sends.';meter()}
 mic.addEventListener('click',function(){v.on?stop(false):start()});
 $('vox-stop').addEventListener('click',function(){stop(false)});$('vox-cancel').addEventListener('click',function(){stop(true)});
 $('vox-send').addEventListener('click',function(){stop(false);if($('ask-in').value.trim())comp.requestSubmit()});
 document.addEventListener('keydown',function(e){if(e.key==='Escape'&&v.on)stop(true)})})();
