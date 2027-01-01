//! Buttons that go straight to the sign page: opening or closing a loop, claiming from every position of a network. The
//! server builds the steps with `build_bundle` (a dry run) and hands back the sign link; nothing is signed or sent here.

use super::portfolio_page::num;
use super::*;

/// `<button data-sign>`: part of the site's own script, so it works on every page.
pub(super) const JS: &str = r##"(()=>{if(window.__direct)return;window.__direct=1;
document.addEventListener('click',async e=>{const b=e.target.closest&&e.target.closest('[data-sign-step]');if(!b||b.disabled)return;e.preventDefault();
if(!(/"chain":"solana"/.test(b.dataset.signStep)?/(?:^|; )(btb_sol=|btb_wallet=[1-9A-HJ-NP-Za-km-z]{32})/:/"chain":"sui"/.test(b.dataset.signStep)?/(?:^|; )btb_sui=0x/:/(?:^|; )btb_wallet=0x/).test(document.cookie)){const w=document.getElementById('walletbtn');if(w)w.click();return}
const t=b.textContent;b.disabled=true;b.textContent='Checking...';let j={};
try{j=await(await fetch('/direct/sign',{method:'POST',credentials:'same-origin',cache:'no-store',headers:{'content-type':'application/json'},body:b.dataset.signStep})).json()}catch(_){}
b.disabled=false;b.textContent=t;if(j.link){if(document.documentElement.classList.contains('embed')&&window.__leave)window.__leave(j.link);else location.href=j.link}else window.toast&&toast(j.error||'Could not check this. Try again.','err')})})();"##;

/// A button for one step ({chain, recipe or actions, args}).
pub(super) fn button(label: &str, class: &str, step: &Value) -> String {
    format!(r#"<button type="button" class="{class}" data-sign-step="{}">{}</button>"#, esc(&step.to_string()), esc(label))
}

/// A position as recipes take it.
fn who(p: &Value) -> Value {
    let mut m = json!({ "tokenId": p["tokenId"] });
    if let Some(pm) = p["positionManager"].as_str().filter(|x| is_evm(x)) { m["positionManager"] = json!(pm); }
    m
}

/// The chain of a position or token, when a bundle can work there.
fn chain_of(p: &Value) -> Option<i64> {
    p["chainId"].as_i64().or_else(|| crate::lite::rpc_chain_id(s(p, "chain"))).filter(|c| crate::rpcpool::has_chain(*c))
}

/// Positions a bundle can act on: on an EVM chain, with a number.
fn usable(o: &Value) -> Vec<(i64, &Value)> {
    o["holdings"]["liquidityPools"].as_array().into_iter().flatten().filter(|p| !s(p, "tokenId").is_empty() && s(p, "tokenId").chars().all(|c| c.is_ascii_digit())).filter_map(|p| Some((chain_of(p)?, p))).collect()
}

/// What waits in a position: pool fees, or a staked one's rewards.
fn waiting(p: &Value) -> f64 {
    if p["staked"].is_object() { num(&p["staked"]["earnedUsd"]) } else { num(&p["uncollectedFeesUsd"]) }
}

fn has_waiting(p: &Value) -> bool {
    waiting(p) >= 0.01 || num(&p["staked"]["earned"]) > 0.0
}

/// Over the positions on Portfolio: one button per network where more than one position has something to claim. A single
/// one is claimed on its own card. At most ten positions a signature.
pub(super) fn claim_buttons(o: &Value) -> String {
    let mut by: std::collections::BTreeMap<i64, Vec<&Value>> = Default::default();
    for (c, p) in usable(o) {
        if has_waiting(p) { by.entry(c).or_default().push(p); }
    }
    by.retain(|_, l| l.len() > 1);
    let many = by.len() > 1;
    by.into_iter().map(|(c, l)| {
        let step = json!({ "chain": crate::tokens::chain_name(c), "actions": l.iter().take(10).map(|p| claim_action(p)).collect::<Vec<_>>() });
        let label = if many { format!("Claim all on {}", crate::portfolio::chain_label(c)) } else { "Claim all".to_string() };
        button(&label, "btn", &step)
    }).collect()
}

fn claim_action(p: &Value) -> Value {
    let mut a = json!({ "do": "manage_position", "args": who(p) });
    a["args"]["action"] = json!(if p["staked"].is_object() { "claim" } else { "collect" });
    a
}

fn reply(v: Value) -> Response {
    (StatusCode::OK, [("content-type", "application/json"), ("cache-control", "no-store")], v.to_string()).into_response()
}

/// `POST /direct/sign` with one step: the page that signs it, for the connected wallet, or why it cannot be done.
pub async fn sign(State(app): State<App>, h: HeaderMap, body: String) -> Response {
    // On Solana and Sui, and on Aave V4, one tool builds the whole loan, so there is no bundle around it.
    if let Some(v) = serde_json::from_str::<Value>(&body).ok().filter(|v| body.len() < 50_000 && (v["chain"] == "solana" || v["chain"] == "sui" || v["tool"] == "build_borrow")) {
        let (sui, sol) = (v["chain"] == "sui", v["chain"] == "solana");
        let Some(wallet) = (if sui { cookie_sui(&h) } else if sol { cookie_sol(&h) } else { cookie_wallet(&h).filter(|w| is_evm(w)) }) else { return reply(json!({ "error": if sui { "Connect a Sui wallet first." } else if sol { "Connect a Solana wallet first." } else { "Connect your wallet first." } })) };
        let one = if sui { (s(&v["actions"][0], "do") == "borrow").then(|| &v["actions"][0]["args"]) } else { (v["tool"] == "build_borrow").then(|| &v["args"]) };
        let Some(mut a) = one.and_then(|x| x.as_object().cloned()) else { return reply(json!({ "error": "This could not be read. Reload the page and try again." })) };
        a.insert("wallet".into(), json!(wallet));
        return match api_uncounted(&app, "build_borrow", a).await {
            Ok(r) => match r["signLink"].as_str() {
                Some(l) => reply(json!({ "link": format!("/sign/{}", crate::signlink::token_of(l)) })),
                None => reply(json!({ "error": r["signLinkWithheld"].as_str().or(r["warning"].as_str()).or(r["warnings"][0].as_str()).unwrap_or("The check before signing did not pass.") })),
            },
            Err(e) => reply(json!({ "error": e })),
        };
    }
    let Some(wallet) = cookie_wallet(&h).filter(|w| is_evm(w)) else { return reply(json!({ "error": "Connect your wallet first." })) };
    let Some(step) = serde_json::from_str::<Value>(&body).ok().filter(|v| body.len() < 50_000 && v["chain"].is_string()) else { return reply(json!({ "error": "This could not be read. Reload the page and try again." })) };
    match api_uncounted(&app, "build_bundle", args(&[("chain", step["chain"].clone()), ("wallet", json!(wallet)), ("steps", json!([step]))])).await {
        Ok(r) => match r["signLink"].as_str() {
            Some(l) => reply(json!({ "link": format!("/sign/{}", crate::signlink::token_of(l)) })),
            None => reply(json!({ "error": "It passed the check, but no sign link could be made. Try again in a moment." })),
        },
        Err(e) => reply(json!({ "error": plain(&e) })),
    }
}

/// There is one step here, so "Step 1: " says nothing.
fn plain(e: &str) -> &str {
    e.strip_prefix("Step 1: ").unwrap_or(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claims_all_of_a_network_at_once() {
        let p = |chain: i64, id: &str, usd: f64| json!({ "chainId": chain, "tokenId": id, "uncollectedFeesUsd": usd });
        let one = json!({ "holdings": { "liquidityPools": [p(8453, "1", 5.0), p(8453, "2", 0.0)] } });
        assert_eq!(claim_buttons(&one), "", "a single one is claimed on its card");
        let two = json!({ "holdings": { "liquidityPools": [p(8453, "1", 5.0), p(8453, "2", 3.0), p(1, "9", 4.0)] } });
        let h = claim_buttons(&two);
        assert!(h.matches("<button").count() == 1 && h.contains(">Claim all<") && h.matches("manage_position").count() == 2 && h.contains("collect"), "{h}");
        assert_eq!(plain("Step 1: too much"), "too much");
    }
}
