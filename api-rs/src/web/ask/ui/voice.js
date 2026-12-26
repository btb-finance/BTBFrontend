// Voice: the mic turns the composer into a listening bar with a timer and a waveform. The words appear in the box as they
// are spoken. The mic button keeps the text, the cross throws this recording away, the arrow stops and sends.
(function(){var SR=window.SpeechRecognition||window.webkitSpeechRecognition,mic=$('ask-mic');if(!SR){mic.hidden=true;return}
 var comp=$('ask-form'),bars=[].slice.call($('vox-wave').children),v={on:false,rec:null,base:'',said:'',heard:false,t0:0,timer:null,raf:0,stream:null,ctx:null,note:''};
 // A phone gives the microphone to one user at a time: opening it again for the waveform leaves the recogniser deaf. It also
 // starts a run only from a tap, so there one tap is one spoken question.
 var phone=/Android|iPhone|iPad|iPod/i.test(navigator.userAgent)||navigator.platform==='MacIntel'&&navigator.maxTouchPoints>1;
 var WHY={'not-allowed':'Allow the microphone for this site in your browser settings, then tap the mic again.','service-not-allowed':'Voice is off in this browser. Use the mic on your keyboard.','language-not-supported':'Voice does not know this language here. Use the mic on your keyboard.','audio-capture':'No microphone found, or another app is using it.','network':'Voice needs a connection. Check yours and try again.','no-speech':'Nothing heard. Tap the mic and speak.'};
 function clock(){var s=Math.floor((Date.now()-v.t0)/1000);$('vox-time').textContent=Math.floor(s/60)+':'+('0'+(s%60)).slice(-2)}
 // The waveform follows the real microphone level on a computer; on a phone it moves on its own.
 function meter(){bars.forEach(function(b){b.style.height=''});comp.classList.remove('flat');
  if(phone||!navigator.mediaDevices||!navigator.mediaDevices.getUserMedia){comp.classList.add('flat');return}
  navigator.mediaDevices.getUserMedia({audio:true}).then(function(st){if(!v.on){st.getTracks().forEach(function(t){t.stop()});return}v.stream=st;var AC=window.AudioContext||window.webkitAudioContext;v.ctx=new AC();var an=v.ctx.createAnalyser();an.fftSize=64;v.ctx.createMediaStreamSource(st).connect(an);var data=new Uint8Array(an.frequencyBinCount);
   (function tick(){if(!v.on)return;an.getByteFrequencyData(data);bars.forEach(function(b,i){var x=data[(i*2)%data.length]/255;b.style.height=(4+Math.round(x*24))+'px'});v.raf=requestAnimationFrame(tick)})()},function(){comp.classList.add('flat')})}
 function stop(discard,why){if(!v.on)return;v.on=false;var r=v.rec;if(r){r.onresult=r.onend=r.onerror=null;try{discard?r.abort():r.stop()}catch(_){}}clearInterval(v.timer);cancelAnimationFrame(v.raf);if(v.stream)v.stream.getTracks().forEach(function(t){t.stop()});if(v.ctx)try{v.ctx.close()}catch(_){}v.stream=null;v.ctx=null;
  comp.classList.remove('listening');$('ask-vbar').hidden=true;mic.classList.remove('on');if(discard)$('ask-in').value=v.base;grow();$('ask-note').textContent=why||v.note}
 function start(){if(v.on||busy)return;v.on=true;v.base=v.said=$('ask-in').value.trim();v.heard=false;if(!v.note)v.note=$('ask-note').textContent;
  var rec=v.rec=new SR();rec.lang=navigator.language||document.documentElement.lang||'en-US';rec.continuous=!phone;rec.interimResults=true;
  rec.onresult=function(e){var t='';for(var i=0;i<e.results.length;i++)t+=e.results[i][0].transcript;t=t.trim();if(t)v.heard=true;$('ask-in').value=(v.said?v.said+' ':'')+t;grow()};
  // On a computer a pause can end a run: keep what was said and listen on until the person stops it. A phone stops there.
  rec.onend=function(){if(!v.on)return;if(phone){stop(false,v.heard?'':WHY['no-speech']);return}v.said=$('ask-in').value.trim();try{rec.start()}catch(_){stop(false)}};
  rec.onerror=function(e){var k=e&&e.error;if(k==='aborted'||k==='no-speech'&&!phone)return;stop(false,WHY[k]||'Voice stopped. Use the mic on your keyboard.')};
  try{rec.start()}catch(_){v.on=false;$('ask-note').textContent=WHY['service-not-allowed'];return}
  v.t0=Date.now();clock();v.timer=setInterval(clock,500);comp.classList.add('listening');$('ask-vbar').hidden=false;mic.classList.add('on');$('ask-note').textContent='Tap the mic to stop, or the arrow to send.';meter()}
 mic.addEventListener('click',function(){v.on?stop(false):start()});
 $('vox-stop').addEventListener('click',function(){stop(false)});$('vox-cancel').addEventListener('click',function(){stop(true)});
 $('vox-send').addEventListener('click',function(){stop(false);if($('ask-in').value.trim())comp.requestSubmit()});
 document.addEventListener('keydown',function(e){if(e.key==='Escape'&&v.on)stop(true)})})();
