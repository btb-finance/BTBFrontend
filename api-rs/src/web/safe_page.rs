//! `/safe`: use the site as a Safe. An owner finds the Safe with their own wallet, or pastes its address; from then on the
//! site shows the Safe's pools and balances. Choosing one proves nothing: anything private still asks an owner to sign.

use super::*;

const STYLE: &str = "<style>.sfe{max-width:480px;margin:clamp(4px,2vh,20px) auto 0}.sfe>h1{margin:0;text-align:center;font-size:var(--t-title);letter-spacing:var(--tight)}.sfe>p{margin:8px 0 22px;text-align:center;color:var(--mute)}.sfe>.btn.go{width:100%;height:var(--ctl-l);font-size:var(--t-head)}.sfe form{display:flex;gap:8px;margin-top:12px}.sfe form input{flex:1;min-width:0;height:var(--ctl-l);box-sizing:border-box;padding:0 18px;border:0;border-radius:999px;background:var(--fill);color:var(--text)}.sfe form .btn{height:var(--ctl-l);padding:0 22px}#sfl{margin-top:20px}#sfl:empty{display:none}#sfl .none{margin:0;text-align:center;color:var(--mute);font-size:var(--t-sub)}</style>";

const JS: &str = r#"(function(){var b=document.getElementById('sff');if(!b||b.dataset.init)return;b.dataset.init='1';var l=document.getElementById('sfl'),f=document.getElementById('sfp');
function use(a){try{localStorage.setItem('btb-safe',a.toLowerCase())}catch(_){}document.cookie='btb_wallet='+a+'; path=/; max-age=31536000; SameSite=Lax';location.href='/portfolio'}
function note(t){l.innerHTML='<p class="none"></p>';l.firstChild.textContent=t}
b.onclick=async function(){var e=window.__eth(),o=b.textContent;if(!e){note('No wallet found in this browser. Open this page in your wallet app, or paste the address of the Safe.');return}
b.disabled=true;b.textContent='Looking...';try{var a=(await e.request({method:'eth_requestAccounts'}))[0],r=await fetch('/safe/list?owner='+a,{cache:'no-store'});if(!r.ok)throw 0;l.innerHTML=await r.text()}catch(x){note(x&&x.code===4001?'Cancelled in your wallet.':'Could not look for your Safes. Paste the address instead.')}b.disabled=false;b.textContent=o};
l.onclick=function(e){var x=e.target.closest('[data-safe]');if(x){e.preventDefault();use(x.dataset.safe)}};
f.onsubmit=function(e){e.preventDefault();var v=f.a.value.trim().replace(/^[a-z0-9]+:/i,'');if(/^0x[0-9a-fA-F]{40}$/.test(v))use(v);else{f.a.setAttribute('aria-invalid','true');note('That is not an address. It starts with 0x.')}}
})();"#;

pub async fn page() -> Response {
    let mut pg = Page::new("Use a Safe", "portfolio", None);
    pg.noindex = true;
    pg.extra_js = Some(JS);
    ok(pg.render(&format!(r#"{STYLE}<section class="sfe"><h1>Use a Safe</h1><p>Connect the wallet of an owner to find your Safes.</p><button type="button" class="btn go" id="sff">Find my Safes</button><form id="sfp"><input name="a" aria-label="Address of the Safe" placeholder="Or paste its address" autocomplete="off" autocapitalize="off" spellcheck="false" required><button type="submit" class="btn">Use it</button></form><div id="sfl" aria-live="polite"></div><div id="safewait"></div></section>"#)), "no-store")
}

/// One row for each address, with the chains it is on.
fn rows(found: &[(i64, String)]) -> String {
    let mut by: Vec<(&str, Vec<String>)> = vec![];
    for (c, a) in found {
        let name = crate::portfolio::chain_label(*c);
        match by.iter_mut().find(|x| x.0.eq_ignore_ascii_case(a)) { Some(x) => x.1.push(name), None => by.push((a, vec![name])) }
    }
    if by.is_empty() { return r#"<p class="none">This wallet owns no Safe that we can find. You can paste its address.</p>"#.into() }
    let list: String = by.iter().map(|(a, on)| format!(r#"<a href="/portfolio" data-safe="{0}"><span><b>{1}...{2}</b><small>{3}</small></span></a>"#, esc(a), esc(&a[..6]), esc(&a[a.len() - 4..]), esc(&on.join(", ")))).collect();
    format!(r#"<div class="ql">{list}</div>"#)
}

/// `/safe/list?owner=0x...`
pub async fn list(State(app): State<App>, Query(qm): Q) -> Response {
    let o = q(&qm, "owner");
    if !is_evm(o) { return StatusCode::BAD_REQUEST.into_response(); }
    let mut found = crate::safe::owned(&app.http, o).await;
    found.retain(|(_, a)| is_evm(a));
    super::swap_page::fragment(rows(&found))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_site_and_the_safe_app_may_frame_a_page() {
        let r = ok(String::new(), "no-store");
        assert_eq!(r.headers()["content-security-policy"], "frame-ancestors 'self' https://app.safe.global");
        assert!(r.headers().get("x-frame-options").is_none(), "it would block the Safe app again");
        let h = Page::new("x", "portfolio", None).render("");
        let (safe, first) = (h.find("__safeEth").unwrap(), h.find("btb-theme").unwrap());
        assert!(safe < first, "it runs before every other script");
    }

    #[test]
    fn one_row_for_a_safe_on_two_chains() {
        let a = "0x1111111111111111111111111111111111112222".to_string();
        let h = rows(&[(8453, a.clone()), (1, a), (1, "0x3333333333333333333333333333333333334444".into())]);
        assert!(h.matches("data-safe").count() == 2 && h.contains("0x1111...2222") && h.contains("Base, Ethereum"), "{h}");
        assert!(rows(&[]).contains("no Safe"));
    }
}
