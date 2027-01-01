//! The one shared place for how controls look and behave on every page: text sizes, the search box, dropdowns, filter
//! pills and the toolbar around them. Pages say what they need (`Bar`, `pick`, `field_logos`); nothing about the looks
//! is written in a page. CSS and JS here are part of the site's own style.css and site.js, so a page adds nothing.

use super::*;

/// The measures of the whole site. Text: Apple's iOS sizes on phones and tablets, sizes in the way of apple.com on computers. Use `var(--t-...)`, never a px size.
/// Corners: `--r` a box, `--r-in` what sits in a box (fields, tiles), `--r-xs` a mark; buttons and pills are round (999px).
/// Heights: `--ctl` every button, field and pill; `--ctl-l` the one main action of a page.
pub const SIZES: &str = r#"
:root{--t-hero:40px;--t-large:34px;--t-title:28px;--t-title2:22px;--t-title3:20px;--t-head:17px;--t-body:17px;--t-sub:15px;--t-foot:13px;--t-cap:12px;--t-cap2:11px;--ctl:44px;--ctl-l:50px;--pad:12px;--r:18px;--r-in:12px;--r-xs:6px;--tight:-.015em;--font:-apple-system,BlinkMacSystemFont,"SF Pro Text","Inter","Segoe UI",Roboto,system-ui,sans-serif;--mono:ui-monospace,"SF Mono",SFMono-Regular,Menlo,"JetBrains Mono",Consolas,monospace}
@media (min-width:1001px){:root{--t-hero:64px;--t-large:40px;--t-title:28px;--t-title2:21px;--t-title3:19px;--t-head:15px;--t-body:15px;--t-sub:14px;--t-foot:13px;--t-cap:12px;--t-cap2:11px;--ctl:36px;--ctl-l:44px}}
"#;

pub const CSS: &str = r#"
select{-webkit-appearance:none;appearance:none;height:var(--ctl);padding:0 32px 0 14px;border-radius:999px;border:0;background:var(--fill) url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24' fill='none' stroke='%23858F9E' stroke-width='2.4' stroke-linecap='round' stroke-linejoin='round'%3E%3Cpath d='m6 9 6 6 6-6'/%3E%3C/svg%3E") no-repeat right 12px center/14px;color:var(--text);font-family:var(--font);font-size:var(--t-sub);font-weight:600;cursor:pointer}
select:hover{border-color:var(--mute)}select:focus{outline:0;border-color:var(--blue);box-shadow:0 0 0 3px var(--blue-soft)}
@media (max-width:1000px){input:not(.big),select,textarea,.tb-q input{font-size:var(--t-body)!important}}
.tb{display:flex;align-items:flex-start;gap:8px;margin:0;min-width:0}
.tb-l,.tb-r{display:flex;align-items:center;gap:8px;min-width:0}.tb-l{flex:1 1 auto;flex-wrap:wrap}.tb-r{flex:none;margin-left:auto}
.tb-q,.tbp,.tb-reset{height:var(--ctl);min-height:0!important;border-radius:999px!important;font-family:var(--font);font-size:var(--t-sub);line-height:1;box-sizing:border-box}
.tb-q{display:flex;align-items:center;gap:8px;flex:0 1 250px;min-width:170px;padding:0 14px;background:var(--fill);border:0;color:var(--mute);transition:border-color .12s,box-shadow .12s}
.tb-q:hover{background:var(--fill2)}.tb-q:focus-within{box-shadow:0 0 0 2px var(--blue)}
.tb-q svg{flex:none;width:16px;height:16px}
.tb-q input,.tb-q input:focus{flex:1;min-width:0;width:100%;height:100%;padding:0;border:0;outline:0;background:none;color:var(--text);font:inherit;-webkit-appearance:none;appearance:none}.tb-q input::placeholder{color:var(--mute)}.tb-q input::-webkit-search-cancel-button{-webkit-appearance:none}
.tbf{position:relative;display:inline-flex;min-width:0}
button.tbp,a.tbp,label.tbp{display:inline-flex;align-items:center;gap:7px;max-width:260px;padding:0 14px;background:var(--fill);border:0;color:var(--text);font-weight:600;cursor:pointer;white-space:nowrap;user-select:none;-webkit-tap-highlight-color:transparent;transition:border-color .12s,background .12s}
button.tbp:hover,a.tbp:hover,label.tbp:hover{background:var(--fill2);color:var(--text);transform:none}
.tbp:focus-visible,.tb-reset:focus-visible,.tbf .x:focus-visible{outline:0;box-shadow:0 0 0 3px var(--blue-soft);border-color:var(--blue)}
/* Words in buttons: normal digits, so "1" has no gap around it, and one arrow that is as heavy as the text and sits close to it. */
button,.btn,.tbp,select{font-variant-numeric:normal;letter-spacing:normal;word-spacing:normal}
:is(button,.btn,.tbp) svg.chev{border:0;transform:none}:is(button,.btn,.tbp) svg:has(>path[d="m6 9 6 6 6-6"]){width:16px!important;height:16px!important;margin:0 -4px 0 -3px;stroke-width:3;opacity:.55}
/* A choice in a list of settings is plain text with the up and down arrow, as on a phone; only actions are filled. */
.btn.on,.btn.on:hover{background:var(--blue-soft);color:var(--blue)}.tbf.row>.tbp,.tbf.row>.tbp:hover{gap:5px;padding:0;background:none;color:var(--soft);font-size:var(--t-body);font-weight:400}.tbf.row>.tbp svg{width:11px!important;height:15px!important;margin:0;stroke-width:2.6;opacity:.7}
.tbp .tx{min-width:0;overflow:hidden;text-overflow:ellipsis;line-height:1.3}.tbp svg{flex:none;width:14px;height:14px}.tbp img{flex:none;width:18px;height:18px;border-radius:50%;object-fit:cover;background:var(--card2)}
.tbp input{position:absolute;opacity:0;width:0;height:0;margin:0;pointer-events:none}
.tbf.on .tbp,label.tbp:has(input:checked){background:var(--blue-soft);color:var(--blue)}
.tbf.on .tbp{border-radius:999px 0 0 999px!important;padding-right:9px;border-right:0}
.tbf .x{display:none}.tbf.on .x{display:inline-flex;align-items:center;justify-content:center;width:calc(var(--ctl) - 2px);height:var(--ctl);padding:0 4px 0 0;border:0;min-height:0!important;border-radius:0 999px 999px 0!important;background:var(--blue-soft);color:var(--blue);cursor:pointer;transform:none}.tbf.on .x:hover{background:var(--card2)}.tbf .x svg{width:13px;height:13px}
.tb-reset{display:inline-flex;align-items:center;gap:7px;padding:0 10px;color:var(--mute);font-weight:600;white-space:nowrap}.tb-reset:hover{color:var(--text)}.tb-reset svg{width:15px;height:15px}
button.tb-f b{font-weight:600;color:var(--mute)}button.tb-f[aria-expanded=true]{background:var(--fill2)}
.tb.shut .tb-l .tbf:not(.on),.tb.shut .tb-l label.tbp:not(:has(input:checked)){display:none}
button.tbp.go,a.tbp.go,button.tbp.go:hover,a.tbp.go:hover{background:var(--text);border-color:var(--text);color:var(--bg)}
/* Every control answers a press, and one that cannot be pressed looks it. */
#safewait:not(:empty){margin:clamp(4px,2vh,20px) 0 24px}#safewait h2{margin:0 0 10px}
/* A page change melts, and never holds back a tap. */::view-transition{pointer-events:none}::view-transition-old(root),::view-transition-new(root){animation-duration:.14s}
/* No blue box over what is tapped: phones draw one of their own. */*{-webkit-tap-highlight-color:transparent}
:is(button,.btn,.tbp,summary):active:not(:disabled){filter:brightness(.88)}html[data-theme=light] :is(button,.btn,.tbp,summary):active:not(:disabled){filter:brightness(.93)}:is(.btn,.tbp).go:active:not(:disabled){filter:none;opacity:.8}
main a:active:not(.btn):not(.tbp),.tabbar a:active{opacity:.65}
:is(button,.btn,.tbp):disabled{filter:grayscale(1);opacity:.45;cursor:default}
/* A button at work shows a turning ring (`ui.rs` sees it by its text); a field with a mistake turns red until it is changed. */
button[aria-busy=true]:disabled{filter:none;opacity:.75;cursor:progress}button[aria-busy=true]::before{content:"";display:inline-block;flex:none;width:14px;height:14px;margin-right:9px;border:2px solid currentColor;border-right-color:transparent;border-radius:50%;vertical-align:-2px;animation:turn .8s linear infinite}@keyframes turn{to{transform:rotate(360deg)}}@media (prefers-reduced-motion:reduce){button[aria-busy=true]::before{animation-duration:3s}}
.fld{transition:border-color .12s,box-shadow .12s}.fld:has(input:focus){border-color:var(--blue);box-shadow:0 0 0 3px var(--blue-soft)}main input[aria-invalid=true]{color:var(--red);border-color:var(--red)}.fld:has(input[aria-invalid=true]){border-color:var(--red);box-shadow:0 0 0 3px color-mix(in srgb,var(--red) 16%,transparent)}
.pop{position:fixed;z-index:95;display:flex;flex-direction:column;min-width:220px;max-width:min(340px,calc(100vw - 24px));max-height:min(420px,70vh);background:var(--card);border:1px solid var(--line2);border-radius:var(--r);box-shadow:var(--lift);overflow:hidden;font-family:var(--font);animation:popin .12s ease-out}.pop[hidden]{display:none}@keyframes popin{from{opacity:0;transform:translateY(-4px)}}
.pop-h{display:none}.pop .tb-q{flex:none;margin:8px 8px 2px;border-radius:var(--r-in)!important;height:var(--ctl)}
.pop-l{overflow:auto;padding:6px;overscroll-behavior:contain}
.pop-l button{display:grid;grid-template-columns:minmax(0,1fr) auto 16px;align-items:center;gap:10px;width:100%;min-height:var(--ctl);height:auto;padding:5px 10px;border:0;border-radius:var(--r-in);background:none;color:var(--text);font-family:inherit;font-size:var(--t-sub);font-weight:400;text-align:left;cursor:pointer;transform:none}
.pop-l button:hover,.pop-l button.cur{background:var(--card2);color:var(--text)}.pop-l button.on{font-weight:600}
.pop-l .n{display:flex;align-items:center;gap:9px;min-width:0}.pop-l .n span{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.pop-l img{flex:none;width:22px;height:22px;border-radius:50%;object-fit:cover;background:var(--card2)}.pop-l .c{color:var(--mute);font-size:var(--t-foot);font-variant-numeric:tabular-nums}.pop-l svg{width:15px;height:15px;color:var(--blue)}
.pop-e{padding:18px;text-align:center;color:var(--mute);font-size:var(--t-sub)}.popbg{position:fixed;inset:0;z-index:94}.popbg[hidden]{display:none}
@media (max-width:1000px){
.tb{flex-wrap:wrap}.tb-l{flex:1 1 100%;flex-wrap:nowrap;overflow-x:auto;scrollbar-width:none;margin:0 calc(var(--pad)*-1);padding:3px var(--pad);scroll-padding:var(--pad)}.tb-l::-webkit-scrollbar{display:none}.tb-l>*{flex:none}
.tb-l:has(.tb-q){flex-wrap:wrap;overflow:visible;margin:0;padding:0}.tb-l .tb-q{flex:1 1 100%}
.tb-r{flex:1 1 100%;margin:0;justify-content:space-between}
.popbg{background:rgba(0,0,0,.5)}.pop{left:0!important;right:0!important;top:auto!important;bottom:0!important;width:auto!important;max-width:none;max-height:78vh;border-radius:var(--r) var(--r) 0 0;padding-bottom:calc(8px + env(safe-area-inset-bottom));animation:popup .18s ease-out}@keyframes popup{from{transform:translateY(30%)}}
.pop-h{display:block;padding:16px 18px 6px;font-size:var(--t-head);font-weight:600}.pop .tb-q{margin:6px 14px}
}
/* Every row of choices (tabs, chains, ranges, presets): the same pills, on one line that slides on a phone. */
main :is(.chips,.tr-presets){display:flex;flex-wrap:wrap;gap:8px;width:auto;max-width:100%;margin:10px 0 12px;padding:0;background:none;border:0;border-radius:0}
main :is(.chips,.tr-presets)>:is(a,button.tr-preset){display:inline-flex;align-items:center;gap:7px;flex:none;height:var(--ctl);min-height:0;padding:0 14px;border:0;border-radius:999px;background:var(--fill);color:var(--text);font-family:var(--font);font-size:var(--t-sub);font-weight:600;line-height:1;white-space:nowrap;box-shadow:none;transform:none}
main :is(.chips,.tr-presets)>:is(a,button.tr-preset):hover{background:var(--fill2)}main :is(.chips,.tr-presets)>:is(a,button).on{background:var(--blue-soft);color:var(--blue)}
@media (max-width:640px){main :is(.chips,.tr-presets){flex-wrap:nowrap;overflow-x:auto;scrollbar-width:none;margin-left:calc(var(--pad)*-1);margin-right:calc(var(--pad)*-1);padding:2px var(--pad);max-width:100vw;scroll-padding:var(--pad)}}
/* Views of one page, or a pick of one from a few, are one track with a raised part. It fills a phone and slides when it does not fit. */
main :is(.dtabs,.slc,.wsw,.hm-tabs,.alchips:has(>a),.picks){position:relative;display:flex;flex-wrap:nowrap;gap:0;width:max-content;max-width:100%;min-width:0;box-sizing:border-box;margin:10px 0 12px;padding:3px;border:0;border-radius:999px;background:var(--fill);overflow-x:auto;scrollbar-width:none;overscroll-behavior-x:contain}main :is(.dtabs,.slc,.wsw,.hm-tabs,.alchips:has(>a),.picks)::-webkit-scrollbar{display:none}
main :is(.dtabs,.slc,.wsw,.hm-tabs,.alchips:has(>a),.picks)>:is(a,button){display:inline-flex;align-items:center;justify-content:center;gap:7px;flex:1 0 auto;width:auto;height:calc(var(--ctl) - 6px)!important;min-height:0!important;margin:0;padding:0 16px;border:0;border-radius:999px;background:none;color:var(--text);font-family:var(--font);font-size:var(--t-sub);font-weight:400;line-height:1;white-space:nowrap;box-shadow:none;transform:none;cursor:pointer}main :is(.dtabs,.slc,.wsw,.hm-tabs,.alchips:has(>a),.picks)>:is(a,button):hover{background:none;color:var(--text)}
main :is(.dtabs,.slc,.wsw,.hm-tabs,.alchips:has(>a),.picks)>:is(a,button).on,main :is(.dtabs,.slc,.wsw,.hm-tabs,.alchips:has(>a),.picks)>:is(a,button).on:hover{background:var(--seg);color:var(--text);font-weight:600;box-shadow:0 1px 4px rgba(0,0,0,.13)}
@media (max-width:640px){main :is(.dtabs,.slc,.wsw,.hm-tabs,.alchips:has(>a),.picks){width:100%}main :is(.dtabs,.slc,.wsw,.hm-tabs,.alchips:has(>a),.picks)>:is(a,button){padding:0 13px}}
main .hm-tabs.hm-tabs{margin:0;width:max-content}main .hm-tabs>button.on{border:0}main .dtabs.dtabs{margin:2px auto 0}@media (min-width:641px){main .dtabs.dtabs{min-width:260px}main .dtabs.dtabs~.swapbox{margin-top:16px}}
.tbf.sel>select{display:none!important}.tbf.sel{max-width:100%}.tbf.sel>.tbp{width:100%;max-width:none;justify-content:space-between}:is(label,.tr-mobpick)>.tbf.sel{display:flex;width:100%}
/* On a tablet or a narrow window the bar is one line, and takes a second one only when chosen filters need it. */
@media (min-width:641px) and (max-width:1000px){main .lean-top .tb:has(.tb-f){flex:1 1 auto;gap:8px}main .lean-top .tb:has(.tb-f) .tb-l{flex:0 1 auto;max-width:100%;flex-wrap:wrap}main .lean-top .tb:has(.tb-f) .tb-r{flex:0 0 auto}}
/* The filter bar on a phone: search, then round filter and sort buttons on the same line; opened filters are small pills below.
   A bar without a search field keeps its words, side by side. */
@media (max-width:640px){
main .tb:has(.tb-f){flex-wrap:wrap;gap:8px}main .tb:has(.tb-f)>:is(.tb-l,.tb-r){display:contents}
main .tb:has(.tb-f) :is(.tbp,.x,.tb-reset){height:36px;font-size:var(--t-foot)}main .tb:has(.tb-f) .tbf.on .x{width:32px}
main .tb:has(.tb-f) .tb-l>*{order:4}main .tb:has(.tb-f) .tb-f{order:2}main .tb:has(.tb-f) .tb-r>.tbf{order:3}
main .tb:has(.tb-f) .tb-q{order:1;flex:1 1 calc(100% - 48px);min-width:0;height:40px;border-color:transparent;background:var(--fill)}
main .tb:has(.tb-f):has(.tb-q) :is(.tb-f,.tb-r>.tbf .tbp){position:relative;width:40px;min-width:40px;height:40px;padding:0;justify-content:center;font-size:0;border:0;border-radius:50%!important;background:var(--fill);box-shadow:none}
main .tb:has(.tb-r>.tbf) .tb-q{flex-basis:calc(100% - 96px)}main .tb-q input{text-overflow:ellipsis}main .tb:has(.tb-f) .tb-r>a{order:5}main .tb.shut:has(.tb-q) .tb-r>a{display:none}
main .tb:has(.tb-f):has(.tb-q) .tb-f svg{width:18px;height:18px}main .tb:has(.tb-f):has(.tb-q) .tb-f[aria-expanded=true],main .tb:has(.tb-f):has(.tb-q) .tb-r .tbf.on .tbp{background:var(--blue-soft);color:var(--blue)}
main .tb:has(.tb-f):has(.tb-q) .tb-f b{position:absolute;top:-3px;right:-3px;min-width:16px;height:16px;padding:0 4px;border-radius:99px;background:var(--blue);color:var(--bg);font-size:10px;line-height:16px;text-align:center}
main .tb:has(.tb-f):has(.tb-q) .tb-r .tbf :is(.tx,.x,.tbp>svg){display:none}
main .tb:has(.tb-f):has(.tb-q) .tb-r>.tbf .tbp::before{content:"";width:18px;height:18px;background:currentColor;-webkit-mask:var(--sort) center/contain no-repeat;mask:var(--sort) center/contain no-repeat}
}
:root{--fill:rgba(118,118,128,.24);--fill2:rgba(118,118,128,.36);--seg:#5E5E63;--sort:url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24' fill='none' stroke='%23000' stroke-width='2.3' stroke-linecap='round' stroke-linejoin='round'%3E%3Cpath d='M8 5v14m0 0-4-4m4 4 4-4M16 19V5m0 0-4 4m4-4 4 4'/%3E%3C/svg%3E")}html[data-theme=light]{--fill:rgba(118,118,128,.14);--fill2:rgba(118,118,128,.24);--seg:#FFFFFF}
main .pf-apsub .badge{position:static}
/* A phone uses its whole width: every card runs edge to edge, and a card inside a card loses its own frame. */
@media (max-width:640px){
main :is(.ho-card,.ho-n,.hm-term,.ovl,.bcard.flat,.pf-tray,.opp,.sample,.tr-panel,.pr-card,.wgx,.wgc,.sn-box,.sn-tbl,.tbl,.rows,.swapbox,.acard,.cols2>div:has(>.ph)){margin-left:0;margin-right:0;width:auto;max-width:none;border:0;border-radius:var(--r)}
main :is(.ho-card,.bcard.flat,.wgx,.wgc,.pr-card,.sn-box,.opp){padding-left:18px;padding-right:18px}
main .acard{padding:16px}main .addgrid,main .addgrid .col{gap:10px}main .acard .fld{margin-left:0;margin-right:0}
main .scform{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:8px}main .scform>.tb-l{display:contents}main .scform .tb-q{grid-column:1/-1}main .scform .tbp{width:100%}main .scform .tb-r{margin:0}
main :is(.ho,.wg,.hm-wrap){gap:22px;padding-top:12px}main :is(.ho-do,.ho-steps,.ho-price){gap:10px}main .ho-code{gap:16px}main .ho-code pre{padding-left:var(--pad);padding-right:var(--pad)}
main .ho-n>:last-child:nth-child(odd){grid-column:1/-1}
main .swapbox{padding-left:var(--pad);padding-right:var(--pad)}
}
/* The top bar on a phone: logo, three round buttons, the balance and the wallet's picture (its address is in the menu). */
@media (max-width:640px){
/* --isl: the strip the iPhone keeps for its clock and camera, only where the page reaches the top of the screen (the installed app, html.full).
 Wallet browsers report the same inset though their own bar already covers the clock: there it would be an empty black gap. The strip is taller than the camera, so the bar starts 8px inside it. */
html.full header{--isl:max(0px,calc(env(safe-area-inset-top) - 8px))}header{height:calc(48px + var(--isl,0px))!important;min-height:48px!important;padding:calc(4px + var(--isl,0px)) var(--pad) 4px!important;gap:8px!important;transition:transform .22s ease}
header>*{transition:opacity .15s}nav.tabbar{padding-bottom:max(4px,calc(env(safe-area-inset-bottom) - 14px))!important}/* The clock is always white there, so its strip is always black. */
header::before{content:"";position:absolute;left:0;right:0;top:0;height:var(--isl,0px);background:#000;transition:transform .22s ease}html.hdr-up header::before{transform:translateY(48px)}
html.hdr-up header{transform:translateY(-48px)}html.hdr-up header>*{opacity:0;pointer-events:none}
@media (prefers-reduced-motion:reduce){header,header>*{transition:none}}
header .hlogo{width:32px!important;height:32px!important}
header .hbar{height:40px!important;padding:0 2px!important}header .hbar .hb{width:38px!important;min-width:38px!important;height:38px!important}header .hbar .hb svg{width:20px;height:20px}
header .nw{height:40px!important;padding:0 14px!important;display:inline-flex;align-items:center}header .nw[hidden]{display:none}
header .wal:not(.off){width:40px;min-width:40px!important;height:40px!important;padding:0!important;font-size:0!important;border-radius:50%!important;overflow:hidden}header .wal:not(.off) :is(.wt,.mono,svg){display:none}header .wal .av{width:38px!important;height:38px!important;font-size:var(--t-sub)!important}
header .wal.off{height:40px!important;padding:0 16px!important;font-size:var(--t-sub)!important}
.sheetbox{top:calc(58px + env(safe-area-inset-top));right:var(--pad)}
}
/* Table rows shown as cards: three short facts a line, and no empty ones. */
@media (max-width:640px){table.stack:not(.s3):not(.pools) tr{grid-template-columns:repeat(3,minmax(0,1fr));gap:10px 12px}table.stack td:empty{display:none}table.stack td{font-size:var(--t-sub)}}
/* A long list on a phone opens short, with a button for more. */
.fold-x{display:none!important}.fold-b{display:flex!important;width:100%;height:48px;margin:0;border:0!important;border-top:1px solid var(--line)!important;border-radius:0!important;background:none!important;color:var(--blue)!important;font-size:var(--t-sub);font-weight:600;transform:none!important}

/* Type: one family, two weights (400 and 600), one spacing for headlines, neutral grays. The system font spaces small text by itself. */
b,strong,h1,h2,h3,h4,th{font-weight:600}h1,h2,h3{letter-spacing:var(--tight);line-height:1.12;text-wrap:balance}p{text-wrap:pretty}
@media (min-width:1001px){header nav .ng a{font-weight:400!important;color:var(--text)!important}header nav .ng a.on{font-weight:600!important}header nav .ng a{padding-top:6px!important;padding-bottom:6px!important}}header .wal .mono,header .wal{font-family:var(--font)}
@media (min-width:1001px) and (max-width:1400px){.tb-l .tb-q{flex:1 1 150px;min-width:150px}.tb .tbp{padding-left:12px;padding-right:12px}.tb{gap:6px}.tb-l{gap:6px}}
.toast{position:fixed;left:50%;bottom:calc(24px + env(safe-area-inset-bottom));z-index:120;max-width:min(420px,calc(100vw - 32px));padding:12px 18px;border-radius:var(--r);background:var(--text);color:var(--bg);font-size:var(--t-sub);font-weight:600;text-align:center;opacity:0;visibility:hidden;transform:translate(-50%,12px);transition:opacity .18s,transform .18s,visibility .18s}.toast.in{opacity:1;visibility:visible;transform:translate(-50%,0)}.toast.ok::before{content:"";display:inline-block;width:8px;height:8px;border-radius:50%;margin-right:9px;background:#2EC48A;vertical-align:1px}.toast.err{background:var(--red);color:var(--bg)}@media (max-width:1000px){.toast{bottom:calc(84px + env(safe-area-inset-bottom))}}@media (prefers-reduced-motion:reduce){.toast{transition:none}}
.toast button{height:auto;min-height:0;margin:-12px -18px -12px 0;padding:12px 18px;border:0;background:none;color:inherit;font:inherit;text-decoration:underline;text-underline-offset:3px;box-shadow:none}
table[data-sort] th{cursor:pointer;user-select:none;-webkit-user-select:none}table[data-sort] th[aria-sort]{color:var(--text)}table[data-sort] th[aria-sort]::after{content:"\2193";margin-left:4px}table[data-sort] th[aria-sort=ascending]::after{content:"\2191"}
/* Pointing at one part of a chart quiets the others. */
/* One measure across a list: a bar and its number on every row. */
/* The page's name in the top bar, where the page has no heading of its own. */
header{flex-wrap:nowrap}header .wal,header .nw{flex:none;white-space:nowrap}.hd{order:1;flex:0 1 auto;min-width:0;overflow:hidden;line-height:1.25}.hd b{display:block;font-size:var(--t-title3);font-weight:600;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
@media (min-width:641px) and (max-width:1240px){header .hsp-lbl,header .hsearch-pill kbd{display:none}}body:has(main h1:not(.sr)) .hd{display:none}
@media (max-width:640px){header .hbar{margin-left:auto!important}.hd{flex:1 1 0;overflow:hidden}.hd b{overflow:hidden;text-overflow:ellipsis}.hd b{font-size:var(--t-head);white-space:nowrap}body:not(:has(main h1:not(.sr))) header:has(.hd) .sp{display:none}}
@media (min-width:1001px){header{padding-left:clamp(16px,2.5vw,28px)!important;padding-right:clamp(16px,2.5vw,28px)!important}header nav a{padding-top:7px!important;padding-bottom:7px!important}header nav .ng{margin-bottom:20px!important}html[data-rail] header nav .ng a{height:34px}html[data-rail] header{padding-left:calc(clamp(16px,2.5vw,28px) + 38px)!important}}
.cmd-d{display:block;font-style:normal;font-weight:400;font-size:var(--t-foot);color:var(--mute)}
/* More on a phone: every row says what it is for. */
.tabbar .sheet.sheet{display:block;max-height:calc(100dvh - 150px);overflow-y:auto;overscroll-behavior:contain;padding:4px 6px 8px}
.tabbar .sheet.sheet :is(a,button){display:flex;flex-direction:row;justify-content:flex-start;gap:14px;min-height:52px;padding:7px 10px;text-align:left}.tabbar .sheet.sheet :is(a,button)[hidden]{display:none}
.tabbar .sheet.sheet :is(a,button) span{min-width:0;display:block}.tabbar .sheet.sheet :is(a,button) b{display:block;font-size:var(--t-body);font-weight:600;color:var(--text)}.tabbar .sheet.sheet :is(a,button) i{display:block;font-style:normal;font-weight:400;font-size:var(--t-foot);color:var(--mute)}
@media (min-width:641px) and (max-width:1000px){.tabbar .sheet.sheet{display:grid;grid-template-columns:repeat(2,minmax(0,1fr))}}
/* One box, never a box in a box: the tray is the card, what is in it has no frame of its own. */
main .pf-tray{padding:0;background:var(--card)}
/* Everything fits: nothing leaves the screen, no word is cut, whatever the width. */
fieldset{min-width:0}
main>:is(h1:not(.sr),#av,a.noembed,a.muted){margin-top:16px}main>:is(a.noembed,a.muted){display:inline-block}main>a.muted+h1:not(.sr){margin-top:4px}
#av{margin-bottom:12px}
.ph h2{min-width:0;overflow-wrap:break-word}
.copybox{position:relative;margin:12px 0;border-radius:var(--r);background:var(--card);overflow:hidden}.copybox::before{content:"Example";display:flex;align-items:center;height:44px;padding:0 18px;border-bottom:.5px solid var(--sep);color:var(--mute);font-size:var(--t-foot)}main .copybox pre.code{margin:0;padding:14px 18px 16px;border:0;border-radius:0;background:none;max-width:none;overflow:visible;white-space:pre-wrap;overflow-wrap:anywhere;font-size:var(--t-foot);line-height:1.6}
.tr-top .row,.tr-bar .row{display:flex;gap:8px}
@media (max-width:640px){.ph h2{white-space:normal}.cmd-keys,.cmd-foot{display:none!important}}
/* Only a small phone with the wide Connect button beside a page name has no room for the theme button; it is in More there. */
@media (max-width:374px){body:not(:has(main h1:not(.sr))) header:has(.hd b):has(.wal.off) #themebtn{display:none!important}}
@media (max-width:350px){body:not(:has(main h1:not(.sr))) header:has(.hd b) .wal{padding-left:10px;padding-right:10px}body:not(:has(main h1:not(.sr))) .hd b{font-size:var(--t-sub);letter-spacing:var(--tight)}}
.addgrid .acard{grid-template-columns:minmax(0,1fr)}.addgrid .acard .big{min-width:0}
.alchips .als b{white-space:normal!important}
.bears{overflow-x:clip}
.dsec th{overflow-wrap:normal!important}.dsec td .mono{overflow-wrap:break-word}
@media (min-width:1001px) and (max-width:1160px){main th,main .pc .sub2{white-space:normal}}
@media (max-width:820px){.seo .tbl td{overflow-wrap:anywhere}.seo .tbl .mono,.seo .tbl code{white-space:normal;overflow-wrap:anywhere}}
@media (max-width:640px){.scroll>table:not(.stack) :is(th,td){padding-left:6px;padding-right:6px}.scroll:has(>table:not(.stack)){overflow-x:auto}}
@media (max-width:350px){.rng .lbl b{font-size:var(--t-foot)}table.stack td.mono{font-size:var(--t-foot)}body:not(:has(main h1:not(.sr))) header{padding-left:8px!important;padding-right:8px!important}body:not(:has(main h1:not(.sr))) .hd b{font-size:var(--t-foot);letter-spacing:-.03em}.ho-r .m i,.cmd-list .hl i,.cmd-l .cmd-d,.pop-l .n span{white-space:normal!important}}
@media (min-width:1001px) and (max-width:1160px){.dsec .scroll td{overflow-wrap:anywhere}.dsec .scroll :is(th,td){padding-left:4px;padding-right:4px}}
/* The one thing that leads a page: a small name, the thing itself in large type, a line under it, and what to do about it. */
.ld{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:14px 40px;align-items:center;padding:20px 22px;margin-bottom:12px;background:var(--card);border:1px solid var(--line);border-radius:var(--r)}
.ld .k{font-size:var(--t-sub)}.ld .n{font-size:clamp(34px,5vw,64px);line-height:1.05;letter-spacing:-.035em;font-weight:600;font-variant-numeric:tabular-nums;margin:6px 0 8px;overflow-wrap:anywhere}.ld p{margin:0;color:var(--soft);font-size:var(--t-sub)}
.ld .do{display:grid;gap:10px;justify-items:stretch;min-width:240px;text-align:center}.ld .do .btn{height:var(--ctl-l);font-size:var(--t-head)}.ld .do b{font-weight:600;color:var(--text)}
.ld.owed{grid-template-columns:minmax(0,1fr) auto;padding:16px 28px}
@media (max-width:640px){.ld,.ld.owed{grid-template-columns:minmax(0,1fr);padding:16px 18px}}
/* A quiet list in one card: a name with a small line under it, on the right a value or a button. Rows can be links. */
.folds{border-radius:var(--r);background:var(--card);overflow:hidden}.folds>details+details{border-top:.5px solid var(--sep)}.folds summary{display:flex;align-items:center;gap:16px;min-height:54px;padding:8px 18px;box-sizing:border-box;list-style:none;cursor:pointer}.folds summary::-webkit-details-marker{display:none}main .folds details[open]>summary{display:flex!important}.folds summary>span{flex:1;min-width:0}.folds summary small{display:block;color:var(--mute);font-size:var(--t-foot)}.folds summary>b{font-weight:600;font-variant-numeric:tabular-nums}.folds summary::after{content:"";flex:none;width:8px;height:8px;border:solid var(--mute);border-width:2px 2px 0 0;transform:rotate(45deg);opacity:.7}.folds details[open]>summary::after{transform:rotate(135deg)}main .folds .ql{margin:0;border-radius:0;background:var(--fill)}
.ql{background:var(--card);border-radius:var(--r);overflow:hidden}
.ql>:is(div,a),.ql .un>div{position:relative;display:flex;align-items:center;gap:4px 16px;min-height:54px;padding:8px 18px;box-sizing:border-box;color:var(--text)}.ql>:is(div,a)+:is(div,a)::before,.ql .un>div+div::before,.ql>.un:not(:empty)+div::before{content:"";position:absolute;top:0;left:18px;right:0;border-top:.5px solid var(--sep)}
.ql span{min-width:0;overflow-wrap:anywhere}.ql span:not(.r){flex:1}.ql .r{flex:none;max-width:56%;text-align:right}.ql b{font-weight:600;font-variant-numeric:tabular-nums}.ql span>b{display:block}.ql small{display:block;font-size:var(--t-foot);line-height:1.45;color:var(--mute)}.ql small a{color:var(--blue)}
@media (hover:hover){.ql>a:hover{background:var(--card2)}}
.ql>a::after{content:"";flex:none;width:8px;height:8px;border:solid var(--mute);border-width:2px 2px 0 0;transform:rotate(45deg);opacity:.7}
.qh{font-size:var(--t-head);margin:16px 0 6px;scroll-margin-top:72px}.qp{margin:8px 0;max-width:680px;color:var(--soft);font-size:var(--t-sub);line-height:1.55}.qp a,.qt a{color:var(--blue)}.qt{margin:0;font-family:var(--mono);font-size:var(--t-foot);line-height:2}.qt a{display:inline-block;margin-right:14px}
main .copybox>button{position:absolute;top:0;right:4px;height:44px!important;min-height:0!important;padding:0 14px;border:0;background:none;color:var(--blue);font-size:var(--t-sub);font-weight:600}.ql .mono{margin-top:4px;color:var(--soft)}.ld .ad{font-family:var(--font);font-size:clamp(22px,3.4vw,40px);letter-spacing:-.02em;margin-bottom:0}
.ql>div:target{background:var(--blue-soft)}.da b a{color:var(--text)}main .tr-lk{height:36px;min-height:0;padding:0 8px;border:0;background:none;color:var(--blue);font-size:var(--t-sub);font-weight:600}main .tr-lk:hover{background:none;opacity:.7}.tr-keyin.tr-keyin{height:var(--ctl);border:0;border-radius:999px;padding:0 16px;background:var(--fill);font-family:var(--font)}.da .v{margin:0;font-size:var(--t-title3)}@media (min-width:641px){.da .r:not(:last-child){min-width:150px}}@media (max-width:640px){.da>div{flex-wrap:wrap}.da span:first-child{flex:1 1 100%}.da .r{text-align:left;max-width:none;flex:1}.da .r:last-child{flex:none;margin-left:auto}}
/* The rest of a page, behind one button. */
main details.more{margin:16px 0 0}main details.more>summary{display:flex;align-items:center;justify-content:center;width:max-content;min-height:var(--ctl);margin:0 auto;padding:0 18px;border:0;border-radius:999px;background:var(--fill);font-size:var(--t-sub);font-weight:600;cursor:pointer;list-style:none}main details.more>summary::-webkit-details-marker{display:none}main details.more[open]>summary{display:none}main details.more h2{font-size:var(--t-head);margin:16px 0 6px}
/* Questions about what the page shows, answered in full sentences: closed for people, read whole by search engines. */
main details.qa{margin:16px 0}main details.qa>summary{display:flex;align-items:center;justify-content:center;width:100%;min-height:var(--ctl);padding:0 18px;border-radius:999px;background:var(--fill);font-size:var(--t-sub);font-weight:600;cursor:pointer;list-style:none}main details.qa>summary::-webkit-details-marker{display:none}main details.qa>summary>h2{all:unset}.qa>div{margin-top:12px;padding:18px 20px;border-radius:var(--r);background:var(--card)}.qa h3{margin:16px 0 4px;font-size:var(--t-body);overflow-wrap:anywhere}.qa h3:first-child{margin-top:0}.qa p{margin:0;color:var(--soft);font-size:var(--t-body);overflow-wrap:anywhere}
main>.sect.sect{margin-top:16px;margin-bottom:16px}
/* What needs attention: the first one leads, the rest follow quietly. A dot says how bad. */
.now{margin:8px 0 14px}.now>a,.now details>a{position:relative;display:block;padding:9px 0 9px 22px;color:var(--text)}.now a::before,.now-s::before{content:"";position:absolute;left:0;top:1.05em;width:9px;height:9px;border-radius:50%;background:var(--line2)}.now a.bad::before,.now-s.bad::before{background:var(--red)}.now a.careful::before,.now-s.careful::before{background:var(--amber)}
.now a b{font-size:var(--t-head);margin-right:10px}.now a span{color:var(--mute);font-size:var(--t-sub)}.now a:hover b,.now-s:hover{color:var(--blue)}
.now>a:first-child{padding-bottom:16px}.now>a:first-child::before{top:1.35em;width:11px;height:11px}.now>a:first-child b,.now-q{display:block;font-size:var(--t-title);font-weight:600;letter-spacing:var(--tight);line-height:1.18;text-wrap:balance}.now>a:first-child span{display:block;margin-top:5px;font-size:var(--t-body)}
.now-q{margin:0}.now-m{margin:12px 0 0;color:var(--mute);font-size:var(--t-sub)}.now-q+.now-m{margin-top:5px;font-size:var(--t-body)}.now details summary{padding:9px 0 9px 22px;color:var(--blue);font-size:var(--t-sub);font-weight:600;cursor:pointer;list-style:none}.now details[open] summary{display:none}
.now-s{position:relative;display:block;margin:14px 0 2px;padding:4px 0 4px 18px;color:var(--soft);font-size:var(--t-sub)}.now-s::before{top:.75em}
/* A plain list: no frame, one line under each row, few columns; stays a list on a phone. `ui::lean`. */
.lean-top{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:0 16px;margin:0 0 12px}.lean-top .tb-r:empty{display:none}.lean-top>:is(.picks,.sect){order:0;width:auto}.lean-top>.sect{margin-bottom:10px}main section.bar:has(.tb){margin-bottom:12px}.lean-top .tb{order:1;flex:0 1 auto}@media (min-width:641px){.lean-top .tb-l{flex-wrap:nowrap}.lean-top .tb .tb-q{flex:0 0 220px;width:220px}}
main table.lean{table-layout:auto}main table.lean :is(th,td){padding:12px 14px;background:none;font-size:var(--t-sub);white-space:normal;vertical-align:middle}main table.lean :is(th,.n){white-space:nowrap}main table.lean th{padding-top:8px;padding-bottom:8px;font-size:var(--t-foot)}main table.lean :is(th,td):first-child{padding-left:0}main table.lean :is(th,td):last-child{padding-right:0}
main table.lean td small{display:block;margin-top:2px;color:var(--mute);font-size:var(--t-foot);font-weight:400}main .lgo{position:relative;display:grid;place-items:center;flex:none;width:32px;height:32px;border-radius:50%;overflow:hidden;background:var(--card2);color:var(--soft);font-size:var(--t-foot);font-weight:600}main table.lean .lgo img{position:absolute;inset:0;display:block;width:100%;height:100%;margin:0;background:var(--card)}main .lgo+span{min-width:0}
main table.lean td img{width:20px;height:20px;margin-right:9px;border-radius:50%;vertical-align:-5px;object-fit:cover}main table.lean td img~small{padding-left:29px}main table.lean td a:not(.tkn a){color:var(--text)}main table.lean td a:hover{color:var(--blue)}main table.lean td.w{white-space:normal;color:var(--soft)}
table.lean:not(.all) tr.rest{display:none}main button.lean-b{height:var(--ctl);margin:4px 0 0;padding:0;border:0;background:none;color:var(--blue);font-size:var(--t-sub);font-weight:600}
/* A row that opens: its name is a button, the row after it (`tr.det`) holds the rest. */
main table.lean button.lean-t{display:flex;justify-content:flex-start;align-items:center;gap:12px;width:100%;min-height:0;height:auto;padding:0;border:0;background:none;color:var(--text);font:inherit;text-align:left;white-space:normal;transform:none}main table.lean button.lean-t:hover b{color:var(--blue)}
main table.lean .lean-t b::after{content:"";display:inline-block;width:5px;height:5px;margin:0 4px 3px 9px;border:solid var(--mute);border-width:0 1.5px 1.5px 0;transform:rotate(45deg)}main table.lean .lean-t[aria-expanded=true] b::after{margin-bottom:0;transform:rotate(225deg)}main table.lean tr.det{display:none}main table.lean tr.det.open{display:table-row}main table.lean tr:has(+tr.det.open) td{border-bottom:0}main table.lean tr.det>td{padding:0 0 18px;white-space:normal}main table.lean tr.det p{margin:0 0 8px;max-width:76ch;color:var(--soft);line-height:1.5}
main table.lean .us{display:none}main table.lean td .btn{height:36px;display:inline-flex;align-items:center}
.lean-n,.lean-0{margin:14px 0;color:var(--mute);font-size:var(--t-foot)}.lean-n a{color:var(--mute);text-decoration:underline;text-underline-offset:3px}.lean-0{padding:18px 0;font-size:var(--t-body)}main table.lean~h2{margin:16px 0 4px;font-size:var(--t-title3)}
.lean-d{margin:14px 0;color:var(--soft);font-size:var(--t-sub)}.lean-d summary{color:var(--text);cursor:pointer}.lean-d ul{margin:8px 0 0;padding-left:20px;line-height:1.6}
@media (max-width:640px){main table.lean .xs{display:none}main table.lean .us{display:block}main table.lean .us.in{display:inline}main table.lean .lean-t b{display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:2;overflow:hidden}main table.lean .lean-t small{overflow:hidden;text-overflow:ellipsis}main .lean-top .tb-l:has(.tb-q){flex-wrap:nowrap}main .lean-top .tb-l .tb-q{flex:1 1 0;min-width:0}main table.lean td:not(:first-child) img{display:none}main table.lean td:not(:first-child) img~small{padding-left:0}main table.lean th.n{white-space:normal}main table.lean button.lean-t{gap:8px}main .lgo{width:28px;height:28px}main table.lean td .btn{height:44px}main table.lean :is(th,td){padding-left:6px;padding-right:6px}main table.lean td.w{overflow-wrap:break-word}.now a:not(:first-child) span{display:block;margin-top:2px}.lean-top .tb{flex:1 1 100%}}
@media (max-width:640px){main table.lean{border-collapse:separate;border-spacing:0;background:var(--card);border-radius:var(--r);overflow:hidden}main table.lean :is(th,td){border-color:var(--sep)!important}main table.lean tr>:first-child{padding-left:16px!important}main table.lean tr>:last-child{padding-right:16px!important}main table.lean tbody>tr:last-child>td{border-bottom:0!important}main table.lean .n b{font-weight:600}}
@media (max-width:350px){main table.lean :is(th,td){padding-left:3px;padding-right:3px}main table.lean th.n{white-space:normal}main table.lean td .btn{padding:0 9px}main table.lean td:not(.n){overflow-wrap:anywhere}}
/* One list for the whole site (`ui::lean` and the pool list): no frame, a quiet head, one line under each row, rows of one height, quiet round buttons. */
main table.lean td{height:60px}main table.lean td .btn,main .plist .acts .btn{height:var(--ctl);padding:0 14px;font-size:var(--t-sub);font-weight:600;background:var(--fill);border:0;color:var(--text);box-shadow:none}
@media (hover:hover){main :is(table.lean tbody tr:not(.det),.plist li):hover>*{background:none}main :is(table.lean td,.plist .acts) .btn:hover{background:var(--fill2)}}
main .btn.btn{border-radius:999px}
/* On a computer the menu of a page stands at the left and its filters at the right, also when there is no menu. */
@media (min-width:1001px){main .lean-top>.tb{margin-left:auto}
/* Without a menu the search takes the free place at the left, large; Filters and Sort stay at the right. */
main .lean-top:not(:has(>:is(.picks,.sect)))>.tb:has(.tb-q){flex:1 1 100%;margin-left:0}main .lean-top:not(:has(>:is(.picks,.sect)))>.tb .tb-l:has(.tb-q){flex:1 1 auto}main .lean-top.lean-top:not(:has(>:is(.picks,.sect)))>.tb .tb-q.tb-q{flex:1 1 200px;width:auto;max-width:560px}main .lean-top.lean-top:not(:has(>:is(.picks,.sect)))>.tb .tb-l:has(.tb-q){flex-wrap:wrap}main .lean-top .tb-l>.tbf{flex:none}}
/* Every page starts on the same line under the top bar. */
main section.bar:has(.sr){padding-top:14px;padding-bottom:0}main>h1.sr+.lean-top{margin-top:6px}main input.dq{height:var(--ctl);padding:0 14px;border-radius:999px}@media (max-width:640px){main .dtabs.dtabs{margin-top:0}}
/* On a computer every filter fits, so there is nothing to fold away. */
/* The one "Show more" of a page: a quiet line that opens the rest. */
main details.show>summary{display:flex;align-items:center;min-height:44px;width:max-content;max-width:100%;color:var(--blue);font-size:var(--t-sub);font-weight:600;cursor:pointer;list-style:none}main details.show>summary::-webkit-details-marker{display:none}main details.show[open]>summary{color:var(--mute)}
/* Words that explain themselves (`nav::WORDS`). */
@media (hover:hover){[data-word]{cursor:help}[data-word]:hover{color:var(--text)}}
.wtip{position:fixed;z-index:120;width:max-content;max-width:min(280px,calc(100vw - 24px));padding:11px 14px;border-radius:var(--r);background:var(--card2);border:1px solid var(--line2);box-shadow:var(--lift);font-size:var(--t-sub);line-height:1.4;color:var(--text)}.wtip[hidden]{display:none}.wtip b{display:block;margin-bottom:2px}
/* Menus, sheets and bars after Apple's: see-through material, quiet counts, one tick, grouped rows on a phone, one way to close. */
:root{--mat:rgba(37,37,40,.78);--bar:rgba(22,22,23,.72);--sh:#1C1C1E;--cell:#2C2C2E;--sep:rgba(84,84,88,.5)}html[data-theme=light]{--mat:rgba(250,250,252,.82);--bar:rgba(255,255,255,.76);--sh:#F2F2F7;--cell:#FFFFFF;--sep:rgba(60,60,67,.16)}
.pop,.sheetbox,.cmd-panel{background:var(--mat);-webkit-backdrop-filter:blur(30px) saturate(180%);backdrop-filter:blur(30px) saturate(180%);border:.5px solid var(--sep)}
.pop-l em{flex:none;width:22px;height:22px;border-radius:50%;display:grid;place-items:center;background:var(--fill);color:var(--soft);font-style:normal;font-size:var(--t-cap);font-weight:600}
.pop-l button:hover,.pop-l button.cur,#walletmenu a:hover,#walletmenu button:hover,.nf-item:hover,.cmd-list a:hover,.cmd-list a.on{background:var(--fill)}.pop-l button.on{font-weight:400}
.pop .tb-q{background:var(--fill);border-color:transparent!important;box-shadow:none!important}.tbp[aria-expanded=true]{background:var(--fill2)}
.wm-head,.wm-sec,.nf-head,.nf-item,.cmd-top{border-color:var(--sep)}.nf-foot{background:none;border-color:var(--sep);color:var(--blue)}.nf-head button{color:var(--blue)!important}#walletmenu .out,#walletmenu .out svg{color:var(--red)}
.cmd-top{padding:14px 18px}.cmd-top input{height:36px;font-size:var(--t-title3)}.cmd-foot,.cmd-keys{display:none}.cmd-esc{height:36px!important;padding:0!important;background:none!important;border:0!important;color:var(--blue)!important;font-family:var(--font);font-size:var(--t-body)!important}@media (min-width:641px){.cmd-esc{display:none!important}}
header{background:none!important}header::after{content:"";position:absolute;inset:0;z-index:-1;background:var(--bar);-webkit-backdrop-filter:blur(20px) saturate(180%);backdrop-filter:blur(20px) saturate(180%)}
html[data-rail] header nav .ng{margin-bottom:8px!important}
@media (max-width:640px){main .tb.tb:has(.alamt) .alamt{order:0!important;flex:1 1 100%;width:100%;max-width:none}main .alamt.alamt input{flex:1;width:auto;text-align:left}}
.sh-h{display:none}.pop:not(.full) .pop-h{display:none}
.pop.full .pop-h,.sh-h{position:relative;flex:none;display:flex;align-items:center;justify-content:center;height:58px;padding:8px 14px 0;touch-action:none}.pop.full .pop-h::before,.sh-h::before{content:"";position:absolute;top:6px;left:50%;width:36px;height:5px;margin-left:-18px;border-radius:99px;background:var(--fill2)}.pop-h b,.sh-h b{font-size:var(--t-head);font-weight:600;color:var(--text)}
.pop-h button{position:absolute;top:14px;display:inline-flex;align-items:center;justify-content:center;height:36px;min-height:0;padding:0;border:0;background:none;color:var(--blue);font:inherit;font-size:var(--t-body);cursor:pointer}.pop-h :is(.pop-b,.pop-r){left:16px}.pop-h :is(.pop-x,.pop-d){right:16px}.pop-h .pop-d{font-weight:600}
.pop-h .pop-b,.pop-h .pop-x,.tabbar .sheet.sheet .sh-x{width:32px;height:32px;min-height:0;border-radius:50%;background:var(--fill);color:var(--soft)}.pop-h .pop-b,.pop-h .pop-x{top:16px}.pop-h svg,.sh-x svg{width:15px!important;height:15px!important}
.pop[data-k=one] :is(.pop-b,.pop-r,.pop-d),.pop[data-k=in] :is(.pop-r,.pop-d),.pop[data-k=all] :is(.pop-b,.pop-x),.pop-h [hidden]{display:none}
.pop.full .tb-q{margin:4px 16px 10px}.pop.full .pop-l{margin:4px 16px 12px;padding:0;border-radius:var(--r);background:var(--cell)}
.pop.full .pop-l button{position:relative;min-height:48px;padding:8px 16px;border-radius:0;font-size:var(--t-body)}.pop.full .pop-l button+button::before{content:"";position:absolute;top:0;left:16px;right:0;height:.5px;background:var(--sep)}.pop.full .pop-l button:has(img,em)::before{left:51px!important}.pop.full .pop-l .c{font-size:var(--t-sub);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.pop.full .pop-l img,.pop.full .pop-l em{width:26px;height:26px}
.pop-l .go-r{width:13px;height:13px;color:var(--mute)}.pop[data-k=all] .c{font-size:var(--t-body)}.pop-l [role=switch]{grid-template-columns:minmax(0,1fr) auto}.sw{width:51px;height:31px;border-radius:99px;background:var(--fill2);position:relative;transition:background .2s}.sw::after{content:"";position:absolute;top:2px;left:2px;width:27px;height:27px;border-radius:50%;background:#fff;box-shadow:0 2px 6px rgba(0,0,0,.2);transition:transform .2s}[aria-checked=true] .sw{background:#34C759}[aria-checked=true] .sw::after{transform:translateX(20px)}
/* The end of a page: small quiet links with thin lines between, and the places to reach us as marks. */
footer{align-items:center;justify-content:space-between;flex-wrap:wrap;gap:4px 24px!important;border-top:.5px solid var(--sep)!important}footer>div{display:flex;align-items:center}.ft-l a{position:relative;display:inline-flex;align-items:center;min-height:32px;padding:0 11px;color:var(--mute);font-size:var(--t-cap)}.ft-l a:first-child{padding-left:0}.ft-l a+a::before{content:"";position:absolute;left:0;top:50%;height:11px;margin-top:-5.5px;border-left:1px solid var(--sep)}
.ft-s{gap:4px;margin-right:-9px}.ft-s a{display:inline-flex;align-items:center;justify-content:center;width:36px;height:36px;border-radius:50%;color:var(--mute)}.ft-s svg{width:18px;height:18px}@media (hover:hover){.ft-l a:hover{color:var(--text)}.ft-s a:hover{color:var(--text);background:var(--fill)}}
@media (max-width:640px){footer{flex-direction:column;justify-content:center;padding:10px 16px!important}.ft-s{order:-1;gap:10px;margin:0}.ft-s a{width:44px;height:44px}.ft-s svg{width:20px;height:20px}}
@media (max-width:1000px){
.popbg{background:rgba(0,0,0,.4);touch-action:none}
.pop{background:var(--sh);-webkit-backdrop-filter:none;backdrop-filter:none;border:0;max-height:82dvh;transition:transform .2s;animation:shup .3s cubic-bezier(.32,.72,0,1)}@keyframes shup{from{transform:translateY(100%)}}
nav.tabbar{background:var(--bar)!important;-webkit-backdrop-filter:blur(20px) saturate(180%);backdrop-filter:blur(20px) saturate(180%);border-top:.5px solid var(--sep)}nav.tabbar>a.on,nav.tabbar summary.on{background:none!important;color:var(--blue)}
.tabbar details[open]>summary::before{content:"";position:absolute;left:0;right:0;bottom:0;height:100dvh;z-index:1;background:rgba(0,0,0,.4);cursor:default}
.tabbar .sheet.sheet{display:block;left:0;right:0;bottom:0;z-index:2;max-height:88dvh;padding:0 16px calc(16px + env(safe-area-inset-bottom));background:var(--sh);border:0;border-radius:var(--r) var(--r) 0 0;transition:transform .2s;animation:shup .3s cubic-bezier(.32,.72,0,1)}
.tabbar .sheet.sheet .sh-h{margin:0 -16px;position:sticky;top:0;z-index:3;background:var(--sh)}.tabbar .sheet.sheet .sh-x{position:absolute;top:16px;right:16px;padding:0;justify-content:center;border:0}
.tabbar .sheet .grp{margin:4px 0 14px;border-radius:var(--r);background:var(--cell);overflow:hidden}.tabbar .sheet.sheet .grp>a{border-radius:0;min-height:56px;padding:8px 16px;background:none}.tabbar .sheet.sheet .grp>a::before{content:"";position:absolute;inset:0 0 auto 54px;height:.5px;background:var(--sep)}.tabbar .sheet.sheet .grp>a:first-child::before{display:none}.tabbar .sheet.sheet .grp>a svg{color:var(--blue)}.tabbar .sheet.sheet .grp>a b{font-weight:400}.tabbar .sheet.sheet .grp>a.on b{font-weight:600}
.tabbar .look{display:flex;align-items:center;justify-content:space-between;gap:12px;min-height:56px;padding:8px 10px 8px 16px;font-size:var(--t-body);color:var(--text)}.tabbar .look>div{display:flex;padding:2px;border-radius:99px;background:var(--fill)}.tabbar .sheet.sheet .look button{min-height:34px;padding:0 13px;border:0;border-radius:99px;background:none;color:var(--text);font-size:var(--t-sub);font-weight:400}
html[data-look=light] .tabbar .sheet.sheet [data-set=light],html[data-look=dark] .tabbar .sheet.sheet [data-set=dark],html[data-look=auto] .tabbar .sheet.sheet [data-set=auto]{background:var(--seg);font-weight:600;box-shadow:0 1px 4px rgba(0,0,0,.14)}
}
@media (min-width:1001px){
.pop.full{width:380px;max-width:380px;max-height:min(600px,calc(100dvh - 96px));background:var(--sh)}.pop.full .pop-h{height:52px;padding:0 14px}.pop.full .pop-h::before{display:none}.pop-h button{top:8px}.pop-h .pop-b,.pop-h .pop-x{top:10px}.pop.full .pop-l button{min-height:44px}.pop.full .pop-l button:hover,.pop.full .pop-l button.cur{background:var(--fill)}
.tb:has(.tb-f) .tb-r{order:2}.tb:has(.tb-f):has(.tb-q) .tb-q{flex:1 1 220px;max-width:560px}.tb:has(.tb-f):has(.tbf.on) .tb-reset{display:none}main table.pools th{background:none}
/* A list is one rounded card with thin lines, like a grouped list on an iPad. */
main section.plist.plist{background:var(--card);border-radius:var(--r);padding:0 18px}main .pl-top:has(+.plist){padding:0 18px}main section.plist :is(li,.plh){border-color:var(--sep)}
main table.lean{border-collapse:separate;border-spacing:0;background:var(--card);border-radius:var(--r)}main table.lean :is(th,td){border-color:var(--sep)!important}main table.lean tr>:first-child{padding-left:18px!important}main table.lean tr>:last-child{padding-right:18px!important}main table.lean tbody>tr:last-child>td{border-bottom:0!important}
}
@media (min-width:641px) and (max-width:1000px){.pop,.tabbar .sheet.sheet{max-width:560px!important;margin-inline:auto!important}}
@media (prefers-reduced-motion:reduce){.pop,.tabbar .sheet.sheet{animation:none}}@media (prefers-reduced-transparency:reduce){:root,html[data-theme=light]{--mat:var(--card);--bar:var(--bg)}}
/* Android: the same solid bars. A blur is drawn again on every frame of a scroll, and low-end phones stutter from it. */
html.lite{--mat:var(--card);--bar:var(--bg)}html.lite :is(*,*::before,*::after){-webkit-backdrop-filter:none!important;backdrop-filter:none!important}
"#;

const LENS: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.8-3.8"/></svg>"#;
const CHEV: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 9 6 6 6-6"/></svg>"#;
pub const CROSS: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" aria-hidden="true"><path d="M6 6l12 12M18 6 6 18"/></svg>"#;
const LINES: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" aria-hidden="true"><path d="M4 7h16M7 12h10M10 17h4"/></svg>"#;
const UNDO: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 4v6h6"/><path d="M3.5 10a9 9 0 1 1-1 5"/></svg>"#;

/// "Uniswap V3 (775)" into ("Uniswap V3", "775").
fn split(l: &str) -> (String, String) {
    match l.rsplit_once(" (").filter(|(_, c)| c.ends_with(')')) {
        Some((n, c)) => (n.to_string(), c.trim_end_matches(')').to_string()),
        None => (l.to_string(), String::new()),
    }
}

/// "1 token", "3 tokens".
pub fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// One dropdown. `opts` are `(value, "Name (count)")`; `none` is the value that means "not filtered".
pub struct Pick<'a> {
    pub name: &'a str,
    pub title: &'a str,
    pub cur: &'a str,
    pub none: &'a str,
    pub opts: &'a [(String, String)],
    /// A logo for each option, or empty.
    pub logos: &'a [String],
}

impl Pick<'_> {
    fn on(&self) -> bool {
        self.cur != self.none && self.opts.iter().any(|(v, _)| v.eq_ignore_ascii_case(self.cur))
    }

    /// As a filter: its name while nothing is chosen, then "Chain: Base" with a cross that clears it.
    pub fn filter(&self) -> String {
        self.html(self.on(), if self.on() { None } else { Some(self.title.to_string()) })
    }

    /// As a setting that always has a value ("Sort: APR"): no cross.
    pub fn setting(&self) -> String {
        self.html(false, None)
    }

    fn html(&self, on: bool, text: Option<String>) -> String {
        let at = self.opts.iter().position(|(v, _)| v.eq_ignore_ascii_case(self.cur)).unwrap_or(0);
        let logo = self.logos.get(at).filter(|l| on && !l.is_empty()).map(|l| format!(r#"<img src="{}" alt="" referrerpolicy="no-referrer" onerror="this.remove()">"#, esc(l))).unwrap_or_default();
        let text = text.unwrap_or_else(|| format!("{}: {}", self.title, self.opts.get(at).map(|(_, l)| split(l).0).unwrap_or_default()));
        let rows: Vec<Value> = self.opts.iter().enumerate().map(|(i, (v, l))| { let (n, c) = split(l); json!([v, n, c, self.logos.get(i).cloned().unwrap_or_default()]) }).collect();
        format!(
            r#"<span class="tbf{}" data-none="{}"><input type="hidden" name="{}" value="{}"><button type="button" class="tbp" data-title="{}" aria-haspopup="listbox">{logo}<span class="tx">{}</span>{CHEV}</button><button type="button" class="x" aria-label="Clear {}">{CROSS}</button><script type="application/json">{}</script></span>"#,
            if on { " on" } else { "" }, esc(self.none), esc(self.name), esc(if on { &self.opts[at].0 } else { self.cur }), esc(self.title), esc(&text), esc(self.title), json!(rows).to_string().replace('<', "\\u003c")
        )
    }
}

/// The search box alone, for pages that filter a list in place.
pub fn search(name: &str, id: &str, cur: &str, hint: &str) -> String {
    format!(r#"<label class="tb-q">{LENS}<input type="search" name="{name}"{} value="{}" placeholder="{}" aria-label="{}" autocomplete="off" autocapitalize="off" spellcheck="false" enterkeyhint="search"></label>"#, if id.is_empty() { String::new() } else { format!(r#" id="{id}""#) }, esc(cur), esc(hint), esc(hint))
}

/// An on or off pill.
pub fn toggle(name: &str, id: &str, label: &str, on: bool) -> String {
    format!(r#"<label class="tbp"><input type="checkbox"{} value="1"{}>{}</label>"#, if id.is_empty() { format!(r#" name="{name}""#) } else { format!(r#" id="{id}""#) }, if on { " checked" } else { "" }, esc(label))
}

/// The toolbar above a list: search, filters, Reset on the left; Filters with its count and the settings on the right.
#[derive(Default)]
pub struct Bar<'a> {
    pub action: &'a str,
    /// (current text, hint)
    pub search: Option<(&'a str, &'a str)>,
    pub filters: Vec<Pick<'a>>,
    /// (name, label, on)
    pub toggles: Vec<(&'a str, &'a str, bool)>,
    pub settings: Vec<Pick<'a>>,
    /// Even a single filter goes behind the Filters button, so the bar stays one line on a phone.
    pub sheet: bool,
    /// Anything more for the right side (a link styled `tbp`, or `tbp go` for the main one).
    pub extra: String,
}

impl Bar<'_> {
    pub fn html(&self) -> String {
        let n = self.filters.iter().filter(|f| f.on()).count() + self.toggles.iter().filter(|t| t.2).count();
        let typed = self.search.is_some_and(|(q, _)| !q.is_empty());
        let mut l = self.search.map(|(q, hint)| search("q", "", q, hint)).unwrap_or_default();
        // What is on comes first, so it is seen without scrolling on a phone.
        let mut fs: Vec<(usize, &Pick)> = self.filters.iter().enumerate().collect();
        fs.sort_by_key(|f| !f.1.on());
        // `data-i` keeps the rows of the Filters sheet in one order, whatever is chosen.
        l.extend(fs.iter().map(|(i, f)| f.filter().replacen(" data-none=", &format!(r#" data-i="{i}" data-none="#), 1)));
        l.extend(self.toggles.iter().map(|(name, label, on)| toggle(name, "", label, *on)));
        if n > 0 || typed {
            l.push_str(&format!(r#"<a class="tb-reset" href="{}">{UNDO}Reset</a>"#, esc(self.action)));
        }
        let many = self.sheet || self.filters.len() + self.toggles.len() > 1;
        let f = if many { format!(r#"<button type="button" class="tbp tb-f" aria-haspopup="dialog" aria-expanded="false">{LINES}Filters{}</button>"#, if n > 0 { format!(" <b>{n}</b>") } else { String::new() }) } else { String::new() };
        let r: String = self.settings.iter().map(Pick::setting).collect();
        format!(r#"<form class="tb{}" action="{}" method="get" role="search"><div class="tb-l">{l}</div><div class="tb-r">{f}{r}{}</div></form>"#, if many { " shut" } else { "" }, esc(self.action), self.extra)
    }
}

/// One listener for the whole site: every dropdown, cross, toggle and Filters button, now and after in-page navigation.
pub const JS: &str = r##"(()=>{if(window.__ui)return;window.__ui=1;
const esc=x=>String(x==null?'':x).replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
const TICK='<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.8" stroke-linecap="round" stroke-linejoin="round"><path d="m5 12.5 4.5 4.5L19 7.5"/></svg>';
let bg,pop,cur=null,opts=[],at=-1,own=null,all=null,dirty=false;
const make=()=>{if(pop&&pop.isConnected)return;bg=document.createElement('div');bg.className='popbg';bg.hidden=true;pop=document.createElement('div');pop.className='pop';pop.hidden=true;pop.setAttribute('role','dialog');
pop.innerHTML='<div class="pop-h"><button type="button" class="pop-b" aria-label="Back"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="m15 5-7 7 7 7"/></svg></button><button type="button" class="pop-r">Reset</button><b></b><button type="button" class="pop-x" aria-label="Close"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round"><path d="M6 6l12 12M18 6 6 18"/></svg></button><button type="button" class="pop-d">Done</button></div><label class="tb-q"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.8-3.8"/></svg><input type="search" placeholder="Search" aria-label="Search" autocomplete="off"></label><div class="pop-l" role="listbox"></div>';
document.body.append(bg,pop);bg.addEventListener('click',done);pop.querySelector('input').addEventListener('input',()=>{at=-1;draw()});pop.addEventListener('click',e=>{const t=e.target;if(t.closest('.pop-b')){openAll(all);return}if(t.closest('.pop-r')){const a=all.querySelector('.tb-reset');dirty=false;shut();a&&a.click();return}if(t.closest('.pop-x,.pop-d')){done();return}const b=t.closest('.pop-l button');if(!b)return;if(b.dataset.f){open(picks(all)[+b.dataset.f]);return}if(b.dataset.t){const c=all.querySelectorAll('.tb-l label.tbp input')[+b.dataset.t];c.checked=!c.checked;dirty=true;openAll(all);return}choose(b.dataset.v)})};
const list=()=>pop.querySelector('.pop-l');
const box=f=>f.querySelector('select')||f.querySelector('input[type=hidden]');
const list0=f=>{const s=f.querySelector('select');if(!s)return JSON.parse(f.querySelector('script').textContent);return [...s.options].map(o=>[o.value,o.textContent.trim(),'',''])};
function draw(){const q=pop.querySelector('input').value.trim().toLowerCase(),v=own?own.v:box(cur).value,pics=opts.some(o=>o[3]),rows=opts.filter(o=>!q||String(o[1]).toLowerCase().includes(q));
list().innerHTML=rows.length?rows.map((o,i)=>'<button type="button" role="option" aria-selected="'+(o[0]===v)+'" class="'+(o[0]===v?'on':'')+(i===at?' cur':'')+'" data-v="'+esc(o[0])+'"><span class="n">'+(o[3]?'<img src="'+esc(o[3])+'" alt="" loading="lazy" referrerpolicy="no-referrer" onerror="const m=document.createElement(\'em\');m.textContent=this.nextSibling.textContent[0];this.replaceWith(m)">':pics&&o[0]?'<em>'+esc(String(o[1])[0])+'</em>':'')+'<span>'+esc(o[1])+'</span></span><span class="c">'+esc(o[2])+'</span>'+(o[0]===v?TICK:'<span></span>')+'</button>').join(''):'<div class="pop-e">Nothing matches.</div>'}
/* On a phone every filter lives in one sheet: a row for each with its value, a list one step in, and Done sends them together. */
/* Inside a panel its own close button steps aside, so only one shows. */
const lone=on=>{try{const x=window.top!==window&&window.parent.document.getElementById('drx');if(x&&innerWidth<=1000)x.style.visibility=on?'hidden':''}catch(_){}};
function head(t,k){lone(true);pop.dataset.k=k;pop.classList.toggle('full',innerWidth<=1000||k!=='one'||opts.length>8);pop.querySelector('.pop-h b').textContent=t}
const picks=f=>[...f.querySelectorAll('.tb-l .tbf')].sort((a,b)=>(a.dataset.i||0)-(b.dataset.i||0));
function openAll(f){make();cur=null;own=null;opts=[];all=f;head('Filters','all');pop.querySelector('.pop-r').hidden=!f.querySelector('.tb-reset');pop.querySelector('.tb-q').style.display='none';pop.style.width='';
const val=x=>{const o=list0(x).find(r=>r[0]===box(x).value);return o?o[1]:''};
list().innerHTML=picks(f).map((x,i)=>'<button type="button" data-f="'+i+'"><span class="n"><span>'+esc(x.querySelector('.tbp').dataset.title)+'</span></span><span class="c">'+esc(val(x))+'</span><svg class="go-r" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"><path d="m9 5 7 7-7 7"/></svg></button>').join('')+[...f.querySelectorAll('.tb-l label.tbp')].map((x,i)=>'<button type="button" role="switch" data-t="'+i+'" aria-checked="'+x.querySelector('input').checked+'"><span class="n"><span>'+esc(x.textContent.trim())+'</span></span><i class="sw"></i></button>').join('');list().scrollTop=0;bg.hidden=pop.hidden=false;const b=f.querySelector('.tb-f');b.setAttribute('aria-expanded','true');place(b)}
/* On a computer the panel hangs under the button that opened it; from a button in the right half it opens to the left, so it stays over its own list. */
function place(b){const r=b.getBoundingClientRect(),full=pop.classList.contains('full'),w=full?0:Math.max(r.width,220);pop.style.width=w>220?w+'px':'';const pw=pop.offsetWidth,ph=pop.offsetHeight;pop.style.left=Math.max(12,Math.min(r.left+r.width/2>innerWidth/2?r.right-pw:r.left,innerWidth-pw-12))+'px';pop.style.top=(!full&&r.bottom+6+ph>innerHeight&&r.top-6-ph>0?r.top-6-ph:Math.max(12,Math.min(r.bottom+8,innerHeight-ph-12)))+'px'}
function done(){const f=all,d=dirty;shut();if(f&&d)send(f)}
window.__menu=(b,title,rows,v,fn)=>{if(own&&own.b===b){shut();return}open(null,{b,title,rows,v,fn})};
function open(f,o){make();cur=f;own=o||null;opts=o?o.rows:list0(f);at=-1;const b=o?o.b:f.querySelector('.tbp');head(o?o.title:b.dataset.title||'',all?'in':'one');const s=pop.querySelector('input');s.value='';s.parentNode.style.display=opts.length>8?'':'none';list().scrollTop=0;draw();bg.hidden=pop.hidden=false;b.setAttribute('aria-expanded','true');
place(all?all.querySelector('.tb-f'):b);if(innerWidth>1000&&opts.length>8)s.focus();const on=list().querySelector('.on');if(on)on.scrollIntoView({block:'nearest'})}
function shut(){if(!pop||pop.hidden)return;bg.hidden=pop.hidden=true;lone(false);pop.style.transform='';const b=own?own.b:all?all.querySelector('.tb-f'):cur&&cur.querySelector('.tbp');if(cur)cur.querySelector('.tbp').setAttribute('aria-expanded','false');if(b){b.setAttribute('aria-expanded','false');b.focus({preventScroll:true})}cur=own=all=null;dirty=false}
function choose(v){if(own){const o=own;shut();o.fn(v);return}const f=cur,a=all;if(a){if(box(f).value!==v)dirty=true;set(f,v,true);openAll(a);return}shut();set(f,v)}
function set(f,v,quiet){const i=box(f);if(i.value===v)return;if(i.tagName==='SELECT'){i.value=v;i.dispatchEvent(new Event('input',{bubbles:true}));i.dispatchEvent(new Event('change',{bubbles:true}));return}i.value=v;const o=JSON.parse(f.querySelector('script').textContent).find(x=>x[0]===v),b=f.querySelector('.tbp');const none=v===(f.dataset.none||'');f.classList.toggle('on',!none);b.querySelector('.tx').textContent=none?b.dataset.title:b.dataset.title+': '+(o?o[1]:v);if(quiet)return;if(i.form&&i.form.classList.contains('tb')&&i.form.hasAttribute('action'))send(i.form);else i.dispatchEvent(new Event('change',{bubbles:true}))}
function send(f){f.requestSubmit?f.requestSubmit():f.submit()}
document.addEventListener('click',e=>{const t=e.target;if(!t.closest)return;const x=t.closest('.tbf .x');if(x){const f=x.closest('.tbf');set(f,f.dataset.none||'');return}const b=t.closest('.tbf>.tbp');if(b){const f=b.closest('.tbf');cur===f?shut():open(f);return}const q=t.closest('.tb-f');if(q){openAll(q.closest('.tb'))}});
document.addEventListener('change',e=>{const i=e.target;if(i.type==='checkbox'&&i.name&&i.closest('form.tb[action]'))send(i.form)});
document.addEventListener('keydown',e=>{if(!pop||pop.hidden)return;if(e.key==='Escape'){e.preventDefault();done();return}if(all&&!cur)return;const n=list().querySelectorAll('button');if(e.key==='ArrowDown'||e.key==='ArrowUp'){e.preventDefault();if(!n.length)return;at=(at+(e.key==='ArrowDown'?1:-1)+n.length)%n.length;n.forEach((x,k)=>x.classList.toggle('cur',k===at));n[at].scrollIntoView({block:'nearest'})}else if(e.key==='Enter'&&n.length){e.preventDefault();choose(n[Math.max(at,0)].dataset.v)}});
let ww=innerWidth;addEventListener('resize',()=>{if(innerWidth!==ww){ww=innerWidth;shut()}});
/* A sheet follows the finger down from its title and closes past 80px. */
{let s=null,y=0,d=0;addEventListener('touchstart',e=>{const h=e.target.closest&&e.target.closest('.pop-h,.sh-h');s=h&&innerWidth<=1000?h.parentNode:null;y=e.touches[0].clientY;d=0},{passive:true});addEventListener('touchmove',e=>{if(!s)return;d=Math.max(0,e.touches[0].clientY-y);s.style.transition='none';s.style.transform='translateY('+d+'px)'},{passive:true});addEventListener('touchend',()=>{if(!s)return;s.style.transition='';s.style.transform='';if(d>80){const m=s.closest('details');m?m.open=false:done()}s=null})}
/* A plain <select> anywhere becomes the same pill; the select stays underneath, so the page's own code still works. */
/* On a phone the top bar leaves while you scroll down and is back at the first scroll up. */
{let y0=scrollY,h=document.documentElement;addEventListener('scroll',()=>{const y=Math.max(0,scrollY);const up=h.classList.contains('hdr-up');/* Back only after a real scroll up, so an unsteady finger does not make it flash. */if(up?y>y0:y<y0){y0=y;return}if(up?y0-y<40&&y>80:y-y0<8||y<=80)return;y0=y;if(up)h.classList.remove('hdr-up');else if(innerWidth<=640&&!document.querySelector('header :focus-visible'))h.classList.add('hdr-up')},{passive:true})}
const names=s=>s.getAttribute('aria-label')||(s.closest('label')||{}).firstChild?.textContent||'';
window.__sel=()=>document.querySelectorAll('main select').forEach(s=>{const lab=()=>{const o=s.options[s.selectedIndex],t=s.parentNode.querySelector&&s.parentNode.querySelector('.tbp .tx');if(t){const v=o?o.textContent.trim():'';if(t.textContent!==v)t.textContent=v}};if(s.dataset.ui){lab();return}if(s.hidden||s.multiple||s.closest('[hidden]')&&!s.closest('main [hidden]'))return;s.dataset.ui='1';const w=document.createElement('span');w.className='tbf sel'+('row' in s.dataset?' row':'');if(s.getAttribute('style'))w.style.cssText=s.getAttribute('style');s.before(w);w.append(s);const b=document.createElement('button');b.type='button';b.className='tbp';b.dataset.title=names(s).trim();b.setAttribute('aria-label',b.dataset.title);b.setAttribute('aria-haspopup','listbox');b.innerHTML='row' in s.dataset?'<span class="tx"></span><svg viewBox="5 2 14 20" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m7 9 5-5 5 5M7 15l5 5 5-5"/></svg>':'<span class="tx"></span><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="m6 9 6 6 6-6"/></svg>';w.append(b);const d=Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype,'value');Object.defineProperty(s,'value',{configurable:true,get(){return d.get.call(s)},set(v){d.set.call(s,v);lab()}});s.addEventListener('change',lab);lab()});window.__sel();
/* Long lists on a phone: the first 12 rows, then 25 more a tap. Typing in a page's own filter shows them all. */
const rows=()=>document.querySelectorAll('main table:not(.lean)>tbody,main [data-fold]');
const unfold=()=>{document.querySelectorAll('.fold-x').forEach(x=>x.classList.remove('fold-x'));document.querySelectorAll('.fold-b').forEach(x=>x.remove())};
window.__fold=()=>{if(innerWidth>640)return;rows().forEach(b=>{if(b.dataset.folded||b.children.length<=17||b.closest('.plist')||document.querySelector('main [data-more]'))return;b.dataset.folded='1';const l=[...b.children];l.slice(12).forEach(x=>x.classList.add('fold-x'));const t=document.createElement('button');t.type='button';t.className='fold-b';let n=12;const say=()=>{t.textContent='Show more ('+(l.length-n)+')'};say();t.onclick=()=>{l.slice(n,n+25).forEach(x=>x.classList.remove('fold-x'));n+=25;n>=l.length?t.remove():say()};const h=b.tagName==='TBODY'?b.parentElement:b;(h.parentElement.classList.contains('scroll')?h.parentElement:h).after(t)})};window.__fold();
/* A long list goes on by itself while scrolling. After five parts it asks, so the end of the page stays in reach. */
const inside=d=>d.querySelector('main')||d.body,lists=d=>[...inside(d).querySelectorAll('tbody,ul[data-fold]')];let more=0,moreSeen=null;
const nextPart=async()=>{const p=document.querySelector('main [data-more]'),a=p&&p.querySelector('a');if(!a||p.dataset.busy)return false;p.dataset.busy='1';const word=a.textContent;a.textContent='Loading...';
try{const e=await window.__page(a.dataset.part||a.href);if(!p.isConnected)return false;const d=new DOMParser().parseFromString(e.html,'text/html'),old=lists(document),at=old.filter(l=>l.compareDocumentPosition(p)&4).length-1,/* A part on its own holds only the list. */from=d.querySelector('main')?lists(d)[at]:lists(d).pop(),to=old[at];if(!from||!to)throw 0;
/* Only the very same row is a repeat: one pool can hold many positions. */const key=r=>r.textContent.replace(/\s+/g,'')+[...r.querySelectorAll('a[href]')].map(l=>l.getAttribute('href')).join(' '),have=new Set([...to.children].map(key));for(const r of [...from.children])if(!have.has(key(r)))to.append(document.adoptNode(r))
more++;const n=inside(d).querySelector('[data-more] a');if(n){a.setAttribute('href',n.getAttribute('href'));if(n.dataset.part)a.dataset.part=n.dataset.part;a.textContent=word;delete p.dataset.busy;watchMore()}else p.remove();return true}catch(_){a.textContent='Try again';delete p.dataset.busy;return false}};
const eye=new IntersectionObserver(x=>{if(x.some(i=>i.isIntersecting)&&more<5)nextPart()},{rootMargin:'900px 0px'});
const watchMore=()=>{const p=document.querySelector('main [data-more]');eye.disconnect();if(!p)return;if(p!==moreSeen){moreSeen=p;more=0;document.querySelectorAll('main .lean-b').forEach(b=>{b.previousElementSibling.classList.add('all');b.remove()})}eye.observe(p)};
window.__parts=()=>document.querySelector('main [data-more]')||more?more:0;window.__more=async n=>{for(let i=0;i<40&&!document.querySelector('main [data-more]');i++)await new Promise(r=>setTimeout(r,100));eye.disconnect();while(more<n&&await nextPart());};
document.addEventListener('click',e=>{const a=e.target.closest&&e.target.closest('[data-more] a');if(!a||e.metaKey||e.ctrlKey||e.shiftKey||e.button)return;e.preventDefault();e.stopPropagation();nextPart()},true);window.__watchMore=()=>{more=0;moreSeen=null;watchMore()};watchMore();
/* Parts that load after the page get the same. */
let ft=0;new MutationObserver(()=>{clearTimeout(ft);ft=setTimeout(()=>{{const p=document.querySelector('main [data-more]');if(p&&p!==moreSeen)watchMore()}(window.__label||window.__fold)();window.__sel();window.__word();busy()},60)}).observe(document.body,{childList:true,subtree:true});
/* The circle turns only on a button somebody pressed, while its work runs: never on one that waits for a press or a quote. */
document.addEventListener('click',e=>{const b=e.target.closest&&e.target.closest('main button');if(b&&b.getAttribute('aria-busy')!=='true'){b.__hit=Date.now();b.__was=b.textContent}},true);
const busy=()=>document.querySelectorAll('main button:not(.tbp)').forEach(b=>{const t=b.textContent,on=!!b.__hit&&/(\.\.\.|in wallet)$/.test(t.trim())&&!/^(Getting quote|Finding route)/.test(t.trim())&&(b.disabled||t!==b.__was);if(!on&&b.__hit&&Date.now()-b.__hit>1000)b.__hit=0;if(on!==(b.getAttribute('aria-busy')==='true'))on?b.setAttribute('aria-busy','true'):b.removeAttribute('aria-busy')});
document.addEventListener('input',e=>{if(e.target.getAttribute&&e.target.getAttribute('aria-invalid')==='true')e.target.removeAttribute('aria-invalid')},true);
document.addEventListener('input',e=>{if(e.target.closest&&e.target.closest('main')&&/^(search|text)$/.test(e.target.type||''))unfold()});
/* A column title or label that is exactly a word from the list explains itself: a tap, a click, Enter, or the mouse resting on it. */
const WD=window.__words||{},wk=x=>(x||'').trim().toLowerCase().replace(/\s+/g,' ');let tip,tf=null,tt=0;
window.__word=()=>{document.querySelectorAll('main th:not([data-word]),main .k:not([data-word]),main .mk:not([data-word]),main .pf-lbl:not([data-word])').forEach(e=>{if(e.children.length||!WD[wk(e.textContent)])return;e.dataset.word=wk(e.textContent);e.tabIndex=0;e.setAttribute('aria-description',WD[e.dataset.word])});
document.querySelectorAll('main table.stack td[data-label]:not([data-word])').forEach(e=>{const w=wk(e.dataset.label);if(WD[w])e.dataset.word=w})};
const tipOff=()=>{clearTimeout(tt);if(tip)tip.hidden=true;tf=null};
const tipOn=e=>{if(tf===e)return;clearTimeout(tt);if(!tip||!tip.isConnected){tip=document.createElement('div');tip.className='wtip';tip.setAttribute('role','tooltip');document.body.append(tip)}
tf=e;tip.innerHTML='<b>'+esc(e.dataset.label||e.textContent.trim())+'</b>'+esc(WD[e.dataset.word]);tip.hidden=false;const r=e.getBoundingClientRect(),h=tip.offsetHeight;tip.style.left=Math.max(12,Math.min(r.left,innerWidth-tip.offsetWidth-12))+'px';tip.style.top=(r.bottom+8+h>innerHeight-70&&r.top-8-h>0?r.top-8-h:r.bottom+8)+'px'};
const wordAt=t=>{const e=t.closest&&t.closest('[data-word]');return e&&!(e.tagName==='TD'&&(innerWidth>640||t.closest('a,button')))?e:null};
document.addEventListener('click',ev=>{const e=wordAt(ev.target);if(!e){tipOff();return}if(tf===e&&ev.detail&&matchMedia('(hover:none)').matches)tipOff();else tipOn(e)});
document.addEventListener('mouseover',ev=>{if(!matchMedia('(hover:hover)').matches)return;const e=wordAt(ev.target);clearTimeout(tt);if(e&&e.tagName!=='TD')tt=setTimeout(()=>tipOn(e),250);else if(tf)tt=setTimeout(tipOff,150)});
document.addEventListener('keydown',ev=>{if(ev.key==='Escape')tipOff();else if(ev.key==='Enter'&&document.activeElement&&document.activeElement.dataset.word)tipOn(document.activeElement)});
document.addEventListener('focusin',ev=>{const e=wordAt(ev.target);if(e&&e===ev.target&&e.matches(':focus-visible'))tipOn(e)});document.addEventListener('focusout',ev=>{if(tf===ev.target)tipOff()});
addEventListener('scroll',tipOff,{passive:true,capture:true});
/* Phones start with only the filters in use; the choice is remembered. */
/* A short message over any page: `toast('Copied','ok')`, with a button `toast('Unfollowed','ok',['Undo',fn])`. It leaves by itself; an error stays longer. */
let tb,tq=0;window.toast=(t,k,act)=>{if(!tb||!tb.isConnected){tb=document.createElement('div');tb.className='toast';tb.setAttribute('role','status');tb.setAttribute('aria-live','polite');document.body.append(tb);tb.addEventListener('click',()=>tb.classList.remove('in'))}tb.textContent=t;if(act){const b=document.createElement('button');b.type='button';b.textContent=act[0];b.onclick=e=>{e.stopPropagation();tb.classList.remove('in');act[1]()};tb.append(b)}tb.classList.toggle('err',k==='err');tb.classList.toggle('ok',k==='ok');void tb.offsetWidth;tb.classList.add('in');clearTimeout(tq);tq=setTimeout(()=>tb.classList.remove('in'),k==='err'||act?7000:3500)};
/* A table that holds its whole list (`data-sort`) sorts by a tap on a column title: largest first, then smallest. */
const val=c=>{const t=c?c.textContent.trim():'',m=t.replace(/,/g,'').match(/(-?)\s*\$?\s*([\d.]+)\s*([KMBT%]?)/i);return m&&/\d/.test(t)?(m[1]?-1:1)*m[2]*({K:1e3,M:1e6,B:1e9,T:1e12}[(m[3]||'').toUpperCase()]||1):null};
const sortBy=th=>{const T=th.closest('table'),B=T.tBodies[0],i=th.cellIndex,num=th.classList.contains('n'),up=th.getAttribute('aria-sort')===(num?'descending':'ascending')?num:!num;[...T.querySelectorAll('th')].forEach(x=>x.removeAttribute('aria-sort'));th.setAttribute('aria-sort',up?'ascending':'descending');
const L=[...B.rows].map(w=>[num?val(w.cells[i]):w.cells[i].textContent.trim().toLowerCase(),w]);L.sort((a,b)=>a[0]===b[0]?0:a[0]===null?1:b[0]===null?-1:(a[0]<b[0]?-1:1)*(up?1:-1));L.forEach(x=>B.append(x[1]))};
const sth=t=>t.closest&&t.closest('table[data-sort] th');
document.addEventListener('click',e=>{const b=e.target.closest&&e.target.closest('.lean-b');if(b){b.previousElementSibling.classList.add('all');b.remove();return}const o=e.target.closest&&e.target.closest('.lean-t');if(o){o.setAttribute('aria-expanded',String(o.closest('tr').nextElementSibling.classList.toggle('open')))}});
document.addEventListener('click',e=>{const t=sth(e.target);if(t)sortBy(t)});document.addEventListener('keydown',e=>{const t=sth(e.target);if(t&&(e.key==='Enter'||e.key===' ')){e.preventDefault();sortBy(t)}});
window.__uiInit=()=>{document.querySelectorAll('main :is(.dtabs,.slc,.wsw,.alchips,.picks)>.on').forEach(o=>{const t=o.parentNode;if(t.scrollWidth>t.clientWidth)t.scrollLeft=o.offsetLeft-(t.clientWidth-o.offsetWidth)/2});window.__watchMore&&window.__watchMore();document.querySelectorAll('table[data-sort] th').forEach(t=>{t.tabIndex=0});document.querySelectorAll('form.tb').forEach(f=>{const b=f.querySelector('.tb-f');if(!b)return;f.classList.add('shut');b.setAttribute('aria-expanded','false');b.setAttribute('aria-haspopup','dialog')})};window.__uiInit();window.__word()})();"##;

/// Questions and answers about what the page shows, in full sentences made from its own numbers: for people behind one
/// button, for search engines and assistants also as data. Only what is on the page or was read for it may stand here.
pub fn answers(title: &str, list: &[(String, String)]) -> String {
    if list.is_empty() {
        return String::new();
    }
    let ld = serde_json::json!({ "@context": "https://schema.org", "@type": "FAQPage", "mainEntity": list.iter().map(|(q, a)| serde_json::json!({ "@type": "Question", "name": q, "acceptedAnswer": { "@type": "Answer", "text": a } })).collect::<Vec<_>>() });
    let body: String = list.iter().map(|(q, a)| format!("<h3>{}</h3><p>{}</p>", super::esc(q), super::esc(a))).collect();
    format!(r#"<script type="application/ld+json">{}</script><details class="qa"><summary><h2>{}</h2></summary><div>{body}</div></details>"#, ld.to_string().replace('<', "\\u003c"), super::esc(title))
}

/// A plain list: the header cells, whole `<tr>` rows, and how many show before "Show all". A column of class `xs` is left out on a phone.
/// The end of a list that goes on: the next part comes in by itself while scrolling (`more` in JS below). Without scripts,
/// and for search engines, it is a plain link to the next part.
pub fn more(next: &str) -> String {
    format!(r#"<div class="pager" data-more><a class="btn" rel="next" href="{}">Show more</a></div>"#, super::esc(next))
}

/// The same for a list that comes from its own address (`part`) after the page.
pub fn more_part(next: &str, part: &str) -> String {
    format!(r#"<div class="pager" data-more><a class="btn" rel="next" href="{}" data-part="{}">Show more</a></div>"#, super::esc(next), super::esc(part))
}

pub fn lean(head: &str, rows: &[String], shown: usize) -> String {
    let body: String = rows.iter().enumerate().map(|(i, r)| if i < shown { r.clone() } else { r.replacen("<tr", r#"<tr class="rest""#, 1) }).collect();
    let more = if rows.len() > shown { format!(r#"<button type="button" class="lean-b">Show all {}</button>"#, rows.len()) } else { String::new() };
    format!(r#"<table class="lean"><thead><tr>{head}</tr></thead><tbody>{body}</tbody></table>{more}"#)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every text color reads on every surface, in both themes: at least 4.5 to 1 (WCAG AA).
    /// Boxes and fields take their corners from SIZES, so every page looks like the same site.
    /// One kind of button on every page: a gray fill without a line, solid for the main one, blue tint when chosen.
    #[test]
    fn buttons_have_no_outline() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = vec![src.join("web.rs")];
        for d in ["web", "web/ask/ui"] {
            files.extend(std::fs::read_dir(src.join(d)).unwrap().map(|f| f.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "rs" || x == "css")));
        }
        let mut own = vec![];
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            for rule in text.split('}') {
                let Some((sel, body)) = rule.rsplit_once('{') else { continue };
                let last = sel.rsplit(['\n', '{', '"']).next().unwrap_or("").trim();
                let button = last.split(',').any(|x| [".btn", ".tbp", "button", ".chip", ".tkb", "select"].iter().any(|b| x.trim_end().ends_with(b)));
                // The example questions on Ask are cards, not buttons.
                if button && !last.starts_with(".sug") && !last.starts_with("input") && body.contains("px solid var(--line") && body.contains("border:") {
                    own.push(format!("{}: {last}", f.file_name().unwrap().to_string_lossy()));
                }
            }
        }
        assert!(own.is_empty(), "outlined buttons: {own:?}");
    }

    #[test]
    fn corners_are_shared() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = vec![src.join("web.rs")];
        for d in ["web", "web/ask", "web/ask/ui"] {
            files.extend(std::fs::read_dir(src.join(d)).unwrap().map(|f| f.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "rs" || x == "css")));
        }
        let mut own = vec![];
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            for (at, _) in text.match_indices("border-radius:") {
                let v: String = text[at + 14..].chars().take_while(|c| !";}\"!".contains(*c)).collect();
                // Up to 5px is a bar or a mark, 90px and more is round.
                if v.split_whitespace().filter_map(|x| x.strip_suffix("px")?.parse::<f64>().ok()).any(|n| n > 5.0 && n < 90.0) {
                    own.push(format!("{}: {v}", f.file_name().unwrap().to_string_lossy()));
                }
            }
        }
        assert!(own.is_empty(), "use var(--r), var(--r-in) or var(--r-xs): {own:?}");
    }

    #[test]
    fn text_colors_can_be_read() {
        let light = |h: &str| -> f64 {
            let c = |i: usize| { let x = f64::from(u8::from_str_radix(&h[i..i + 2], 16).unwrap()) / 255.0; if x <= 0.03928 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) } };
            0.2126 * c(0) + 0.7152 * c(2) + 0.0722 * c(4)
        };
        let src = include_str!("../web.rs");
        for theme in [":root{--bg:#", "html[data-theme=light]{--bg:#"] {
            let css = src.lines().find(|l| l.contains(theme)).unwrap();
            let get = |n: &str| { let k = format!("--{n}:#"); let i = css.find(&k).unwrap() + k.len(); light(&css[i..i + 6]) };
            for text in ["text", "soft", "mute", "blue", "green", "amber", "red", "accent"] {
                for surface in ["bg", "bg2", "card", "card2"] {
                    let (a, b) = (get(text), get(surface));
                    let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                    assert!(ratio >= 4.5, "{text} on {surface} is {ratio:.2} in {theme}");
                }
            }
        }
    }

    #[test]
    fn toolbar_shows_what_is_on() {
        let opts = vec![(String::new(), "All chains".to_string()), ("Base".into(), "Base (12)".into())];
        let pick = |cur| Pick { name: "chain", title: "Chain", cur, none: "", opts: &opts, logos: &[] };
        let h = Bar { action: "/pools", search: Some(("", "Search")), filters: vec![pick("Base")], toggles: vec![("stable", "Stable", true)], ..Default::default() }.html();
        assert!(h.contains("Chain: Base<") && h.contains(r#"class="tbf on""#) && h.contains("Filters <b>2</b>") && h.contains("Reset") && h.contains("checked"));
        let h = Bar { action: "/pools", filters: vec![pick("")], ..Default::default() }.html();
        assert!(h.contains(r#"<span class="tx">Chain</span>"#) && !h.contains("Reset") && !h.contains("tb-f"));
        assert!(pick("").setting().contains("Chain: All chains"));
        // An unknown value from the address bar is never shown as a filter that is on.
        assert!(!pick("\"><script>").filter().contains("<script>\""));
    }
}
