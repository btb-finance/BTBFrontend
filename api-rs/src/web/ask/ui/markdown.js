// Markdown for display only: headings, lists (numbered too), tables, quotes, dividers, code, bold, italics and links.
// A [label](url) alone on its line becomes a button; fenced code becomes a code block.
function render(t){var btns=[],blocks=[],out='',open=null,para=[];
 t=String(t).replace(/\r/g,'').replace(/```([a-zA-Z0-9]*)\n([\s\S]*?)```/g,function(_,lang,code){blocks.push('<div class="cb2" data-lang="'+esc(lang||'text')+'" data-code="'+esc(code.replace(/\n$/,''))+'"></div>');return '\n@@BLOCK'+(blocks.length-1)+'@@\n'});
 var link=function(u){return /^(https?:\/\/|\/)/.test(u)};
 var txt=function(s){var codes=[];s=esc(s).replace(/`([^`]+)`/g,function(_,c){codes.push(c);return '@@C'+(codes.length-1)+'@@'});
  s=s.replace(/\[([^\]]{1,80})\]\(([^\s)]+)\)/g,function(m,a,u){return link(u)?'<a href="'+u+'">'+a+'</a>':m})
   .replace(/\*\*([^*]+)\*\*/g,'<b>$1</b>').replace(/(^|[\s(])\*([^*\s][^*]*?)\*(?=[\s).,;:!?]|$)/g,'$1<i>$2</i>').replace(/(^|[\s(])_([^_\s][^_]*?)_(?=[\s).,;:!?]|$)/g,'$1<i>$2</i>');
  return s.replace(/@@C(\d+)@@/g,function(_,i){return '<code>'+codes[+i]+'</code>'})};
 var flush=function(){if(para.length){out+='<p dir="auto">'+para.map(txt).join('<br>')+'</p>';para=[]}};
 var close=function(){flush();if(open){out+='</'+open+'>';open=null}};
 var cells=function(l){return l.trim().replace(/^\|/,'').replace(/\|$/,'').split('|').map(function(c){return c.trim()})};
 var lines=t.split('\n');
 for(var i=0;i<lines.length;i++){var l=lines[i],s=l.trim(),m;
  if(!s){close();continue}
  if((m=s.match(/^\[([^\]]{1,40})\]\((https?:\/\/[^\s)]+|\/[^\s)]*)\)$/))){close();btns.push([m[1],m[2]]);continue}
  if((m=s.match(/^@@BLOCK(\d+)@@$/))){close();out+=blocks[+m[1]];continue}
  if(/^(-{3,}|\*{3,}|_{3,})$/.test(s)){close();out+='<hr>';continue}
  if((m=s.match(/^(#{1,6})\s+(.*)$/))){close();var h=m[1].length<3?3:m[1].length===3?4:5;out+='<h'+h+' dir="auto">'+txt(m[2].replace(/\s*#+$/,''))+'</h'+h+'>';continue}
  if(s.charAt(0)==='|'&&i+1<lines.length&&/^\|?\s*:?-{2,}/.test(lines[i+1].trim())){close();var head=cells(s),al=cells(lines[i+1]).map(function(c){return /-:$/.test(c)?'r':''});i++;
   var rows=[];while(i+1<lines.length&&lines[i+1].trim().charAt(0)==='|'){i++;rows.push(cells(lines[i]))}
   // A column of numbers stands to the right, title included.
   var num=function(c){return !c||/^(Rs\s?|[-+~]?\$)?[-+~]?[\d.,]+\s*[%KMBTx]?$/i.test(c.replace(/\*/g,''))};
   head.forEach(function(_,k){if(k&&rows.length&&rows.every(function(r){return num(r[k])}))al[k]='r'});
   var tb='<div class="mtbl"><table dir="auto"'+(head.length<4?' class="asis"':'')+'><thead><tr>'+head.map(function(c,k){return '<th'+(al[k]?' class="r"':'')+'>'+txt(c)+'</th>'}).join('')+'</tr></thead><tbody>'+rows.map(function(r){return '<tr>'+r.map(function(c,k){return '<td'+(al[k]?' class="r"':'')+'>'+txt(c)+'</td>'}).join('')+'</tr>'}).join('');
   out+=tb+'</tbody></table></div>';continue}
  if((m=s.match(/^>\s?(.*)$/))){if(open!=='blockquote'){close();out+='<blockquote>';open='blockquote'}para.push(m[1]);continue}
  if((m=l.match(/^\s*[-*+]\s+(.*)$/))){flush();if(open!=='ul'){close();out+='<ul dir="auto">';open='ul'}out+='<li dir="auto">'+txt(m[1])+'</li>';continue}
  if((m=l.match(/^\s*(\d{1,3})[.)]\s+(.*)$/))){flush();if(open!=='ol'){close();out+='<ol dir="auto"'+(m[1]!=='1'?' start="'+(+m[1])+'"':'')+'>';open='ol'}out+='<li dir="auto">'+txt(m[2])+'</li>';continue}
  if(open==='ul'||open==='ol'){close()}
  para.push(s)}
 close();
 if(btns.length)out+='<div class="btns">'+btns.map(function(b,i){var u=b[1].replace(/^https:\/\/btb\.finance/,'');return '<a class="'+(i?'alt':'')+'" href="'+esc(u)+'">'+esc(b[0])+'</a>'}).join('')+'</div>';
  // An answer mostly in Urdu (or Arabic script) reads right to left as a whole, even lines that start with a symbol.
 var all=lines.join(' '),rtl=all.match(/[\u0600-\u06FF]/g),ltr=all.match(/[A-Za-z]/g);
 if(rtl&&rtl.length>(ltr?ltr.length:0))return '<div dir="rtl" class="rtl">'+out.replace(/ dir="auto"/g,'')+'</div>';
 return out}
