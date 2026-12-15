//! A searchable picker for filters with a long list (DEXes, chains): a button that opens a sheet with a search box, the list
//! sorted as the API returned it with each count on the right, and the current choice ticked. Picking one submits the form.

use super::*;

/// One filter field: a hidden input holding the value, and a button showing the current choice. `opts` are
/// `(value, "Name (count)")`, with a logo per option (`logos[i]` for `opts[i]`; empty for none) in the list and on the button.
pub fn field_logos(name: &str, cur: &str, opts: &[(String, String)], logos: &[String], title: &str) -> String {
    let at = opts.iter().position(|(v, _)| v == cur).unwrap_or(0);
    let label = opts.get(at).map(|(_, l)| split(l).0).unwrap_or_default();
    let logo = logos.get(at).filter(|l| !l.is_empty()).map(|l| img(l)).unwrap_or_default();
    let rows: Vec<Value> = opts.iter().enumerate().map(|(i, (v, l))| { let (n, c) = split(l); json!([v, n, c, logos.get(i).cloned().unwrap_or_default()]) }).collect();
    format!(
        r#"<div class="pf"><input type="hidden" name="{name}" value="{}"><button type="button" class="pfb" data-title="{}" aria-haspopup="dialog"><span class="pfn">{logo}<span>{}</span></span><i class="chev"></i></button><script type="application/json" class="pfo">{}</script></div>"#,
        esc(cur), esc(title), esc(&label), json!(rows).to_string().replace('<', "\\u003c")
    )
}

fn img(src: &str) -> String {
    format!(r#"<img class="pfi" src="{}" alt="" loading="lazy" referrerpolicy="no-referrer" onerror="this.remove()">"#, esc(src))
}

/// "Uniswap V3 (775)" into ("Uniswap V3", "775").
fn split(l: &str) -> (String, String) {
    match l.rsplit_once(" (").filter(|(_, c)| c.ends_with(')')) {
        Some((n, c)) => (n.to_string(), c.trim_end_matches(')').to_string()),
        None => (l.to_string(), String::new()),
    }
}

pub fn sheet() -> &'static str {
    r#"<div class="pfs" id="pfs" hidden><div class="pfp"><div class="pfh"><b id="pft"></b><button type="button" class="btn" id="pfx">Close</button></div><input id="pfq" type="search" placeholder="Search" autocomplete="off" aria-label="Search"><div id="pfl" class="pfl"></div></div></div>"#
}

pub const STYLE: &str = r#"<style>
.pf{flex:1 1 150px;min-width:0}.pfb{display:flex;align-items:center;justify-content:space-between;gap:12px;width:100%;height:46px;padding:0 16px;border-radius:12px;background:var(--card2);border:1px solid var(--line);color:var(--text);font:inherit;cursor:pointer;text-align:left}.pfb span{min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.pfb .chev{flex:none;width:7px;height:7px;border-right:2px solid var(--mute);border-bottom:2px solid var(--mute);transform:rotate(45deg) translateY(-2px);display:inline-block}
.pfs{position:fixed;inset:0;z-index:90;background:rgba(0,0,0,.5);display:flex;align-items:center;justify-content:center;padding:16px}.pfs[hidden]{display:none}
.pfp{width:min(460px,100%);max-height:min(640px,82vh);display:flex;flex-direction:column;background:var(--card);border:1px solid var(--line2);border-radius:18px;overflow:hidden}
.pfh{display:flex;justify-content:space-between;align-items:center;gap:12px;padding:12px 16px}.pfh b{font-size:16px}
.pfp input{margin:0 16px 8px;width:calc(100% - 32px);height:42px;border-radius:12px;background:var(--card2);border:1px solid var(--line2);color:var(--text);padding:0 12px;font:inherit}
.pfl{overflow:auto;padding:0 8px 12px}.pfr{display:grid!important;grid-template-columns:minmax(0,1fr) auto 18px;align-items:center;gap:12px;width:100%;box-sizing:border-box;height:auto!important;min-height:44px;padding:8px 12px;border:0;border-radius:10px;background:none;color:var(--text);font:inherit;text-align:left;cursor:pointer}.pfr:hover{background:var(--card2)}.pfr.on{background:var(--card2);font-weight:600}.pfr .n{min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.pfr .c{flex:none;color:var(--mute);font-size:13px;font-variant-numeric:tabular-nums}.pfr .t{flex:none;width:16px;color:var(--gold)}
.pfn{display:flex!important;align-items:center;gap:10px;min-width:0}.pfn>span{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.pfi{flex:none;width:22px;height:22px;border-radius:50%;object-fit:cover;background:var(--card2)}.pfr .pfi{width:26px;height:26px}.pfr .n{display:flex;align-items:center;gap:10px}
.pfe{padding:16px;color:var(--mute);text-align:center}
@media (max-width:1000px){.pfs{align-items:flex-end;padding:0}.pfp{border-radius:18px 18px 0 0;max-height:78vh;margin-bottom:calc(68px + env(safe-area-inset-bottom))}}
</style>"#;

pub const JS: &str = r##"(function(){var sh=document.getElementById('pfs');if(!sh||sh.dataset.init)return;sh.dataset.init='1';
var cur=null,opts=[];var $=function(i){return document.getElementById(i)};
var esc=function(x){return String(x==null?'':x).replace(/[&<>"']/g,function(c){return {'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]})};
function draw(){var q=$('pfq').value.toLowerCase().trim(),val=cur.querySelector('input[type=hidden]').value;var rows=opts.filter(function(o){return !q||String(o[1]).toLowerCase().indexOf(q)>=0});
 $('pfl').innerHTML=rows.length?rows.map(function(o){return '<button type="button" class="pfr'+(o[0]===val?' on':'')+'" data-v="'+esc(o[0])+'"><span class="n">'+(o[3]?'<img class="pfi" src="'+esc(o[3])+'" alt="" loading="lazy" referrerpolicy="no-referrer" onerror="this.remove()">':'')+'<span>'+esc(o[1])+'</span></span><span class="c">'+esc(o[2])+'</span><span class="t">'+(o[0]===val?'&#10003;':'')+'</span></button>'}).join(''):'<div class="pfe">Nothing matches.</div>'}
function open(f){cur=f;opts=JSON.parse(f.querySelector('.pfo').textContent);$('pft').textContent=f.querySelector('.pfb').dataset.title||'';$('pfq').value='';draw();sh.hidden=false;if(window.innerWidth>1000)$('pfq').focus()}
function close(){sh.hidden=true;cur=null}
document.addEventListener('click',function(e){var b=e.target.closest&&e.target.closest('.pfb');if(b){open(b.closest('.pf'));return}});
$('pfq').addEventListener('input',draw);$('pfx').addEventListener('click',close);
sh.addEventListener('click',function(e){if(e.target===sh){close();return}var r=e.target.closest('.pfr');if(!r||!cur)return;var f=cur,form=f.closest('form');f.querySelector('input[type=hidden]').value=r.dataset.v;close();if(form)form.submit()});
document.addEventListener('keydown',function(e){if(e.key==='Escape'&&!sh.hidden)close()});
})();"##;
