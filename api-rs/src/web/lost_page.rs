//! The page for an address that leads nowhere. A person gets a bear and a way back; a program gets the plain 404.

use super::*;

const STYLE: &str = "<style>.lost{display:flex;flex-direction:column;align-items:center;justify-content:center;min-height:min(620px,72vh);text-align:center;padding:24px 0}.lost h1{font-size:clamp(38px,6vw,76px);line-height:1;letter-spacing:-.035em;margin:26px 0 0;max-width:10em;text-wrap:balance}.lost p{font-size:var(--t-title3);line-height:1.45;color:var(--soft);margin:18px 0 26px;max-width:460px;text-wrap:balance}.lost .cub{--w:min(210px,46vw);cursor:pointer}.lost .look{animation:look 4s ease-in-out infinite}@keyframes look{0%,100%{transform:translateX(-26px) rotate(-4deg)}50%{transform:translateX(26px) rotate(4deg)}}.lost div{display:flex;flex-wrap:wrap;gap:10px;justify-content:center}.lost .tbp{height:44px;padding:0 22px}.lost small{margin-top:24px;min-height:20px;font-size:var(--t-sub);color:var(--mute)}@media (prefers-reduced-motion:reduce){.lost .look{animation:none}}</style>";

/// Every tap finds another bear.
const JS: &str = r#"(()=>{const c=document.getElementById('lostb'),o=document.getElementById('lostn');if(!c)return;const seen=new Set([0]);let n=0;c.addEventListener('click',()=>{n=(n+1+Math.floor(Math.random()*6))%8;c.style.setProperty('--n',n);seen.add(n);c.classList.remove('hop');void c.offsetWidth;c.classList.add('hop');o.textContent=seen.size<8?'Bears found: '+seen.size+' of 8':'You found all 8 bears. The page is still missing.'})})();"#;

pub fn page() -> Response {
    let mut pg = Page::new("Page not found", "", None);
    pg.noindex = true;
    pg.extra_js = Some(JS);
    let body = format!(r#"{STYLE}<style>{}</style><section class="lost"><span class="look"><b class="cub" id="lostb" aria-hidden="true"></b></span><h1>The bear looked everywhere.</h1><p>This page is not here. It may have moved, or the link has a typo.</p><div><a class="tbp go" href="/">Take me home</a><a class="tbp" href="/pools">See pools</a></div><small id="lostn" aria-live="polite">Tap the bear while you are here.</small></section>"#, home_page::CUB);
    (StatusCode::NOT_FOUND, [("content-type", "text/html; charset=utf-8"), ("cache-control", "no-store")], pg.render(&body)).into_response()
}

/// Whether a person's browser asks, not a program.
pub fn wants_page(h: &HeaderMap) -> bool {
    h.get("accept").and_then(|a| a.to_str().ok()).is_some_and(|a| a.contains("text/html"))
}
