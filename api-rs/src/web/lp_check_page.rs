//! `/lp-check`: paste a wallet and see at once which of its liquidity positions are out of range and earn nothing. No
//! account and no signature. Everything comes from the `wallet_positions` tool; the page adds the way to a Telegram alert
//! and to the daily check-in. The address goes in the body of the request, so it is not in any link.

use super::portfolio_page::dollars;
use super::*;

const STYLE: &str = "<style>.lpc{max-width:440px;margin:clamp(16px,6vh,64px) auto 0}.lpc.up{margin-top:12px}.lpc h1{margin:0 0 8px;font-size:var(--t-title);letter-spacing:var(--tight);line-height:1.15;text-align:center}.lpc.up :is(h1,.lpc-s){display:none}.lpc-s{margin:0 0 20px;color:var(--mute);text-align:center}
.lpc form{display:flex;gap:8px}.lpc form input{flex:1;min-width:0;height:var(--ctl-l);font-size:var(--t-body)}.lpc form .btn{height:var(--ctl-l);font-size:var(--t-head);flex:none}
.lpc-a{max-width:760px;margin:16px auto 0}.lpc-h{padding:12px 16px 4px;text-align:center}.lpc-h h2{margin:0;font-size:var(--t-title);letter-spacing:var(--tight);line-height:1.15}.lpc-h p{margin:8px 0 0;color:var(--mute)}.lpc-h .acts{display:flex;flex-wrap:wrap;justify-content:center;gap:8px;margin-top:16px}.lpc-h .acts .btn{height:var(--ctl-l)}
.lpc-n{margin:12px 16px 0;color:var(--mute);font-size:var(--t-foot);line-height:1.5;text-align:center}.lpc-n a{color:var(--blue)}@media (max-width:640px){.lpc-h .acts .btn{flex:1 1 100%}}</style>";

const JS: &str = r#"(()=>{const F=document.getElementById('lpc-f');if(!F||F.dataset.init)return;F.dataset.init='1';
const I=document.getElementById('lpc-w'),G=document.getElementById('lpc-go'),O=document.getElementById('pf');let n=0;
F.onsubmit=async e=>{e.preventDefault();const w=I.value.trim();if(!w){I.setAttribute('aria-invalid','true');I.focus();return}
const k=++n;G.disabled=true;G.textContent='Checking...';F.parentNode.classList.add('up');
O.innerHTML='<div class="lpc-a"><div class="lpc-h"><div class="skel" style="width:70%;height:28px;margin:0 auto"></div><p>Reading every network. This can take up to half a minute.</p></div></div>';
let h;try{const r=await fetch('/lp-check/data',{method:'POST',credentials:'same-origin',cache:'no-store',headers:{'content-type':'text/plain'},body:w});h=await r.text();if(r.status===400)I.setAttribute('aria-invalid','true');if(!h)throw 0}catch(_){h='<div class="lpc-a"><p class="lpc-n" role="alert">No answer right now. Try again.</p></div>'}
if(k!==n||!O.isConnected)return;O.innerHTML=h;G.disabled=false;G.textContent='Check'};
if(I.value)F.requestSubmit()})();"#;

/// The answer in one line, and what it means in money.
fn headline(t: &Value) -> (String, String) {
    let n = |k: &str| t[k].as_u64().unwrap_or(0);
    let (all, out, inside) = (n("positions"), n("outOfRange"), n("inRange"));
    let value = t["valueUsd"].as_f64();
    let worth = value.map(|v| format!("{} in total.", dollars(v))).unwrap_or_default();
    if out > 0 {
        let head = if all == 1 { "Your position is out of range".to_string() } else if out == all { format!("All {all} positions are out of range") } else { format!("{out} of {all} positions {} out of range", if out == 1 { "is" } else { "are" }) };
        let idle = t["outOfRangeUsd"].as_f64().map(|v| format!("{} earns no trading fees right now.", dollars(v))).unwrap_or_else(|| if out == 1 { "It earns no trading fees right now.".into() } else { "They earn no trading fees right now.".into() });
        return (head, idle);
    }
    // Some can be closed with fees left, or not be known: then it does not say all.
    if inside == all {
        return (if all == 1 { "Your position is in range".into() } else { format!("All {all} positions are in range") }, format!("Earning trading fees. {worth}").trim_end().into());
    }
    (format!("{inside} of {all} positions {} in range", if inside == 1 { "is" } else { "are" }), worth)
}

/// The answer of the tool as the lower part of the page. `own`: the browser is connected with this wallet.
fn render(wallet: &str, v: &Value, own: bool) -> String {
    let list: Vec<&Value> = v["positions"].as_array().into_iter().flatten().collect();
    let missed: Vec<&str> = v["notRead"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
    let missed = if missed.is_empty() { String::new() } else { format!(r#"<p class="lpc-n">Could not be read right now: {}. Try again in a minute.</p>"#, esc(&missed.join(", "))) };
    if list.is_empty() {
        return format!(r#"<div class="lpc-a"><div class="lpc-h"><h2>No open positions found</h2><p>Lending and vault deposits are on the Portfolio page.</p><div class="acts"><a class="btn" href="/portfolio/{w}">See the portfolio</a><a class="btn" href="/pools">Find a pool</a></div></div></div>{missed}"#, w = esc(wallet));
    }
    let (head, sub) = headline(&v["totals"]);
    let evm = is_evm(wallet);
    let alert = if evm { format!(r#"<a class="btn go" href="/alerts?kind=range&amp;wallet={}">Alert me on Telegram</a>"#, esc(wallet)) } else { String::new() };
    let checkin = if evm && v["totals"]["valueUsd"].as_f64().is_some_and(|x| x >= crate::rewards::LP_MIN_USD) { r#"<p class="lpc-n">Is this your wallet? Check in every day and get a share of the <a href="/mine">weekly BTB</a>.</p>"# } else { "" };
    let rows: String = list.iter().map(|p| portfolio_page::lp_card(p, own)).collect();
    format!(
        r#"<div class="lpc-a"><div class="lpc-h" role="status"><h2>{}</h2><p>{}</p><div class="acts">{alert}<a class="btn" href="/portfolio/{}">See the portfolio</a></div></div></div>{missed}<div class="pf-tray{}"><div class="pf-in pf-list po">{rows}</div></div>{checkin}"#,
        esc(&head), esc(&sub), esc(wallet), if own { "" } else { " nod" }
    )
}

/// `/lp-check`
pub async fn page(h: HeaderMap) -> Response {
    let mut pg = Page::new("Is my LP in range?", "lp-check", None);
    pg.canonical = Some("/lp-check");
    pg.desc = Some("Paste a wallet and see which liquidity positions are out of range and earn no fees. Uniswap, Pancake, Aerodrome, Orca, Raydium and more. Free, no account.");
    pg.tools.push("wallet_positions");
    pg.extra_js = Some(JS);
    let body = format!(
        r#"{}{STYLE}<div class="lpc"><h1>Is my LP in range?</h1><p class="lpc-s">Out of range, a position earns no fees. Paste a wallet to check all of yours.</p><form id="lpc-f" novalidate><input id="lpc-w" aria-label="Wallet address" placeholder="0x... or a Solana address" value="{}" autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false"><button class="btn go" id="lpc-go">Check</button></form></div><div id="pf"></div>{}"#,
        portfolio_page::STYLE,
        esc(&cookie_wallet(&h).unwrap_or_default()),
        ui::answers("About ranges", &answers::range())
    );
    ok(pg.render(&body), "no-store")
}

/// `/lp-check/data`: the answer for the wallet in the body.
pub async fn data(State(app): State<App>, h: HeaderMap, body: String) -> Response {
    let w = body.trim();
    let html = |code: StatusCode, b: String| (code, [("content-type", "text/html; charset=utf-8"), ("cache-control", "no-store")], b).into_response();
    if !(is_evm(w) || crate::solana::is_address(w)) {
        return html(StatusCode::BAD_REQUEST, format!(r#"<div class="lpc-a">{}</div>"#, note("Use an address that starts with 0x and has 42 characters, or a Solana address.", true)));
    }
    match api(&app, "wallet_positions", args(&[("address", json!(w))])).await {
        Ok(v) => html(StatusCode::OK, render(w, &v, cookie_wallet(&h).is_some_and(|c| c.eq_ignore_ascii_case(w)))),
        Err(e) => html(StatusCode::OK, format!(r#"<div class="lpc-a">{}</div>"#, note(&e, true))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: &str = "0x8b2411bf30df42b09e22448c1fbe657ee6c6d39c";

    #[test]
    fn the_answer_is_one_clear_line() {
        let h = |v: Value| headline(&v);
        assert_eq!(h(json!({ "positions": 3, "inRange": 1, "outOfRange": 2, "valueUsd": 44.1, "outOfRangeUsd": 43.49 })), ("2 of 3 positions are out of range".into(), "$43.49 earns no trading fees right now.".into()));
        assert_eq!(h(json!({ "positions": 1, "inRange": 0, "outOfRange": 1, "valueUsd": null, "outOfRangeUsd": null })).0, "Your position is out of range");
        assert_eq!(h(json!({ "positions": 2, "inRange": 2, "outOfRange": 0, "valueUsd": 10.0, "outOfRangeUsd": 0.0 })), ("All 2 positions are in range".into(), "Earning trading fees. $10.00 in total.".into()));
        // One is closed with fees left: it is not out of range, and not in range either.
        assert_eq!(h(json!({ "positions": 2, "inRange": 1, "outOfRange": 0, "valueUsd": 10.0 })).0, "1 of 2 positions is in range");
    }

    #[test]
    fn leads_to_the_alert_and_the_check_in() {
        let p = json!({ "pair": "WETH-<b>", "dex": "Uniswap V3", "chain": "Base", "chainId": 8453, "tokenId": "7", "positionManager": "0x03a520b32c04bf3beef7beb72e919cf822ed34f1", "inRange": false, "valueUsd": 5.0, "price": {}, "amounts": {} });
        let v = json!({ "totals": { "positions": 1, "inRange": 0, "outOfRange": 1, "valueUsd": 5.0, "outOfRangeUsd": 5.0 }, "positions": [p], "notRead": ["Celo <i>"] });
        let h = render(W, &v, false);
        assert!(h.contains(&format!("/alerts?kind=range&amp;wallet={W}")) && h.contains(r#"href="/mine""#) && h.contains("Could not be read right now: Celo &lt;i&gt;"));
        assert!(!h.contains("<b>-") && !h.contains("WETH-<b>") && !h.contains(">Manage<"));
        assert!(render(W, &v, true).contains(">Manage<"));
        assert_eq!(h.matches("btn go").count(), 1);
        // Alerts and the check-in know no Solana wallets.
        let sol = render("7xKXtg2CW87d97TXJSDpbD5jBkheTqA83TZRuJosgAsU", &v, true);
        assert!(!sol.contains("/alerts") && !sol.contains("/mine"));
        let none = render(W, &json!({ "totals": { "positions": 0 }, "positions": [], "notRead": [] }), true);
        assert!(none.contains("No open positions found") && !none.contains("Alert me"));
    }
}
