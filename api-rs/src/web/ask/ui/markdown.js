// Markdown for display only: [label](url) on its own line becomes a button, "- " lines become a list.
function render(t){var btns=[],lines=[],list=false,out='',blocks=[];t=String(t).replace(/```([a-zA-Z0-9]*)\n([\s\S]*?)```/g,function(_,lang,code){blocks.push('<div class="cb2" data-lang="'+esc(lang||'text')+'" data-code="'+esc(code.replace(/\n$/,''))+'"></div>');return '\n@@BLOCK'+(blocks.length-1)+'@@\n'}).split('\n');
 t.forEach(function(l){var m=l.trim().match(/^\[([^\]]{1,40})\]\((https?:\/\/[^\s)]+|\/[^\s)]*)\)$/);if(m){btns.push([m[1],m[2]]);return}lines.push(l)});
 lines.forEach(function(l){var b=l.match(/^\s*[-*]\s+(.*)$/);var txt=function(s){return esc(s).replace(/\*\*([^*]+)\*\*/g,'<b>$1</b>').replace(/\[([^\]]{1,40})\]\((https?:\/\/[^\s)]+|\/[^\s)]*)\)/g,function(_,a,u){return '<a href="'+esc(u)+'">'+a+'</a>'})};
  var bm=l.trim().match(/^@@BLOCK(\d+)@@$/);if(bm){if(list){out+='</ul>';list=false}out+=blocks[+bm[1]];return}
  if(b){if(!list){out+='<ul>';list=true}out+='<li>'+txt(b[1])+'</li>'}else{if(list){out+='</ul>';list=false}if(l.trim())out+='<div>'+txt(l)+'</div>'}});
 if(list)out+='</ul>';
 if(btns.length)out+='<div class="btns">'+btns.map(function(b,i){var u=b[1].replace(/^https:\/\/btb\.finance/,'');return '<a class="'+(i?'alt':'')+'" href="'+esc(u)+'">'+esc(b[0])+'</a>'}).join('')+'</div>';
 return out}
