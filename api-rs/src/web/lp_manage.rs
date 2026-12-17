//! LP management (`/lp/{chain}/{id}`): one open position of the connected wallet with what can be done to it:
//! collect fees, take part of it out, close it, claim or unstake when it sits in a gauge.
//!
//! The position and its numbers come from the `wallet_positions` tool. The steps are built here as unsigned contract calls
//! (`build_tx` dry runs them) and the person signs them in their own wallet through `window.btbRun`; this server never
//! signs or sends. Percentages, minimum amounts and dollar figures are all worked out on this side.

use super::*;
use crate::positions::{Layout, DEXES};
use super::portfolio_page::{dollars, num, sig};

const MAX_U128: &str = "340282366920938463463374607431768211455";
/// What each removal accepts at the least, as a share of the simulated amounts.
const KEEP_PCT: u128 = 99;
const REMOVE_CHIPS: [u32; 3] = [25, 50, 75];

fn reply(status: StatusCode, v: Value) -> Response {
    (status, [("content-type", "application/json"), ("cache-control", "no-store")], v.to_string()).into_response()
}

/// The chain slug the `wallet_positions` tool takes, to its chain id.
fn chain_id(slug: &str) -> Option<i64> {
    match slug.to_lowercase().as_str() {
        "ethereum" => Some(1),
        "base" => Some(8453),
        "bnb" => Some(56),
        "robinhood" => Some(4663),
        "arc" => Some(5042),
        "unichain" => Some(130),
        _ => None,
    }
}

/// "BNB Chain" -> "bnb", "Base" -> "base".
fn slug_of(chain_name: &str) -> String {
    chain_name.split_whitespace().next().unwrap_or("").to_lowercase()
}

/// `pct` percent of `liq`, rounded down; 100 is exactly all of it.
fn pct_of(liq: u128, pct: u32) -> u128 {
    let pct = pct.min(100) as u128;
    if pct == 100 { liq } else { liq / 100 * pct + (liq % 100) * pct / 100 }
}

/// The smallest amount a removal may return: 99 percent of what the dry run returns.
fn min_of(amount: u128) -> u128 {
    amount / 100 * KEEP_PCT + (amount % 100) * KEEP_PCT / 100
}

fn word(hex: &str, i: usize) -> Option<u128> {
    let h = hex.trim_start_matches("0x");
    let w = h.get(i * 64..i * 64 + 64)?;
    u128::from_str_radix(&w[32..], 16).ok()
}

fn w256(x: u128) -> String {
    format!("{x:064x}")
}

/// Calldata of `decreaseLiquidity((tokenId, liquidity, amount0Min, amount1Min, deadline))`, for the dry run that finds the amounts.
fn decrease_data(id: u128, liq: u128, min0: u128, min1: u128, deadline: u128) -> String {
    format!("0x0c49ccbe{}{}{}{}{}", w256(id), w256(liq), w256(min0), w256(min1), w256(deadline))
}

/// Everything the steps need to know about the position.
struct Pos {
    chain: i64,
    npm: String,
    id: u128,
    wallet: String,
    gauge: Option<String>,
}

fn step(address: &str, function: &str, args: Value) -> Value {
    json!({ "address": address, "function": function, "args": args })
}

fn collect_step(p: &Pos) -> Value {
    step(&p.npm, "collect((uint256,address,uint128,uint128))", json!([[p.id.to_string(), p.wallet, MAX_U128, MAX_U128]]))
}

fn decrease_step(p: &Pos, liq: u128, min0: u128, min1: u128, deadline: u64) -> Value {
    step(&p.npm, "decreaseLiquidity((uint256,uint128,uint256,uint256,uint256))", json!([[p.id.to_string(), liq.to_string(), min0.to_string(), min1.to_string(), deadline.to_string()]]))
}

fn burn_step(p: &Pos) -> Value {
    step(&p.npm, "burn(uint256)", json!([p.id.to_string()]))
}

/// The ABI-checked way to find a position in the answer of `wallet_positions`.
fn find<'a>(list: &'a Value, id: &str, dex: &str) -> Option<&'a Value> {
    list["positions"].as_array()?.iter().find(|p| s(p, "tokenId") == id && (dex.is_empty() || s(p, "dex").eq_ignore_ascii_case(dex)))
}

fn layout_ok(chain: i64, npm: &str) -> bool {
    DEXES.iter().any(|d| d.chain == chain && d.npm.eq_ignore_ascii_case(npm) && matches!(d.layout, Layout::V3 | Layout::Slip))
}

async fn lookup(app: &App, h: &HeaderMap, qm: &HashMap<String, String>) -> Result<(String, Value, i64), String> {
    let wallet = cookie_wallet(h).filter(|w| is_evm(w)).ok_or("Connect your wallet first.")?;
    let slug = q(qm, "chain").to_lowercase();
    let cid = chain_id(&slug).ok_or("This chain is not supported here.")?;
    let list = api_uncounted(app, "wallet_positions", args(&[("address", json!(wallet)), ("chain", json!(slug))])).await?;
    let p = find(&list, q(qm, "id"), q(qm, "dex")).cloned().ok_or("This position is not in your wallet any more.")?;
    Ok((wallet, p, cid))
}

/// `/lp/{chain}/{id}`: the page answers at once and the position fills in.
pub async fn page(Path((chain, id)): Path<(String, String)>, Query(qm): Q) -> Response {
    let mut pg = Page::new("Position", "portfolio", None);
    pg.noindex = true;
    pg.tools.push("wallet_positions");
    pg.tools.push("build_tx");
    pg.extra_js = Some(JS);
    let ok_ids = chain_id(&chain).is_some() && !id.is_empty() && id.chars().all(|c| c.is_ascii_digit());
    if !ok_ids {
        return bad(pg.render(&note("That position link is not valid.", true)));
    }
    let u = format!("/lp/data?chain={}&id={}&dex={}", urlenc(&chain), urlenc(&id), urlenc(q(&qm, "dex")));
    let body = format!(
        r#"{}<a class="muted" href="/portfolio">&larr; Portfolio</a><h1 class="sr">Position</h1><div id="lpm" data-u="{}"><div class="skel" style="height:190px;margin:12px 0"></div></div><div id="lpm-msg" class="swmsg"></div>"#,
        super::portfolio_page::STYLE,
        esc(&u)
    );
    ok(pg.render(&body), "no-store")
}

/// One button; `q` is the query its click sends to `/lp/build`.
fn button(label: &str, sub: &str, query: &str, cls: &str) -> String {
    format!(r#"<button type="button" class="btn {cls}" data-q="{}"><b>{}</b>{}</button>"#, esc(query), esc(label), if sub.is_empty() { String::new() } else { format!("<i>{}</i>", esc(sub)) })
}

/// The action buttons for a position, each with what it does worked out. Pure, so it is tested.
fn actions(p: &Value, chain_slug: &str, mine: bool, supported: bool) -> String {
    let id = s(p, "tokenId");
    let dex = s(p, "dex");
    let qs = |action: &str, pct: u32| format!("chain={}&id={}&dex={}&action={action}&pct={pct}", urlenc(chain_slug), urlenc(id), urlenc(dex));
    if !mine {
        return r#"<div class="pad muted">This position is held by a BTB smart wallet. Manage it from the auto-management page.</div>"#.into();
    }
    if !supported {
        return r#"<div class="pad muted">This position cannot be managed here yet.</div>"#.into();
    }
    let value = num(&p["valueUsd"]);
    let fees = num(&p["uncollectedFeesUsd"]);
    let closed = p["closed"].as_bool() == Some(true);
    let mut out = String::new();
    if let Some(st) = p["staked"].as_object() {
        if st.get("in").and_then(|v| v.as_str()) != Some("gauge") {
            return r#"<div class="pad muted">This position is staked in a farm. Unstake it there first.</div>"#.into();
        }
        let reward = st.get("reward").and_then(|v| v.as_str()).unwrap_or("rewards");
        let earned = st.get("earned").and_then(|v| v.as_f64()).unwrap_or(0.0);
        if earned > 0.0 {
            out.push_str(&button(&format!("Claim {reward}"), &format!("{} {}", sig(earned), reward), &qs("claim", 0), "go"));
        }
        out.push_str(&button("Unstake", "Then collect or remove", &qs("unstake", 0), ""));
        return format!(r#"<div class="lpacts">{out}</div>"#);
    }
    if fees >= 0.01 || p["uncollectedFees"].as_object().is_some_and(|m| m.values().any(|v| num(v) > 0.0)) {
        out.push_str(&button("Collect fees", &dollars(fees), &qs("collect", 0), "go"));
    }
    if !closed {
        let chips: String = REMOVE_CHIPS.iter().map(|c| button(&format!("Remove {c}%"), &dollars(value * *c as f64 / 100.0), &qs("remove", *c), "")).collect();
        out.push_str(&format!(r#"<div class="lpchips">{chips}</div>"#));
        out.push_str(&button("Remove all and close", &dollars(value), &qs("close", 100), ""));
    } else {
        out.push_str(&button("Close position", "Nothing left in it", &qs("close", 100), ""));
    }
    let pair = s(p, "pair").replace('-', " ");
    out.push_str(&format!(r#"<a class="btn" href="/pools?q={}&amp;chain={}">Add liquidity again</a>"#, urlenc(&pair), urlenc(chain_slug)));
    format!(r#"<div class="lpacts">{out}</div>"#)
}

const STYLE: &str = r#"<style>.lpacts{display:grid;gap:8px;margin:12px 0}.lpacts .btn{display:flex;justify-content:space-between;align-items:center;min-height:48px;width:100%;text-align:left}.lpacts .btn i{font-style:normal;color:var(--mute);font-weight:500;font-size:13px;font-family:"JetBrains Mono",ui-monospace,monospace}.lpchips{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:8px}.lpchips .btn{flex-direction:column;align-items:flex-start;gap:2px}.lpacts .btn:disabled{opacity:.5}</style>"#;

/// `/lp/data`: the position card with its buttons, as a fragment.
pub async fn data(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    match lookup(&app, &h, &qm).await {
        Ok((_, p, cid)) => {
            let npm = s(&p, "positionManager");
            let mine = s(&p, "heldBy") == "wallet";
            let card = format!(r#"<div class="rows">{}</div>"#, super::portfolio_page::lp_card(&p, false));
            super::swap_page::fragment(format!("{STYLE}{card}{}", actions(&p, &slug_of(s(&p, "chain")), mine, layout_ok(cid, npm))))
        }
        Err(e) => super::swap_page::fragment(format!(r#"{}<a class="btn" href="/portfolio">Portfolio</a>"#, note(&e, true))),
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// `/lp/build`: the steps for one action on one position, ready for the page to send to the wallet itself.
pub async fn build(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let fail = |m: &str| reply(StatusCode::BAD_REQUEST, json!({ "error": m }));
    let (wallet, p, cid) = match lookup(&app, &h, &qm).await {
        Ok(x) => x,
        Err(e) => return fail(&e),
    };
    let npm = s(&p, "positionManager").to_lowercase();
    if s(&p, "heldBy") != "wallet" || !layout_ok(cid, &npm) {
        return fail("This position cannot be managed here.");
    }
    let Ok(id) = q(&qm, "id").parse::<u128>() else { return fail("Bad position id.") };
    let gauge = p["staked"]["contract"].as_str().filter(|_| p["staked"]["in"].as_str() == Some("gauge")).map(String::from);
    if p["staked"].is_object() && gauge.is_none() {
        return fail("This position is staked in a farm. Unstake it there first.");
    }
    let pos = Pos { chain: cid, npm: npm.clone(), id, wallet: wallet.clone(), gauge: gauge.clone() };
    let action = q(&qm, "action");
    let pct: u32 = q(&qm, "pct").parse().unwrap_or(0);
    // The position's liquidity, read from the position manager (field 8 of positions(id)).
    let liquidity = || async {
        let r = crate::swap::eth_call(&app.http, cid, &npm, &format!("0x99fbab88{}", w256(id)), None).await?;
        word(&r, 7).ok_or_else(|| "Could not read the position.".to_string())
    };
    let (steps, title): (Vec<Value>, &str) = match action {
        "collect" if gauge.is_none() => (vec![collect_step(&pos)], "Collect fees"),
        "claim" => match &pos.gauge {
            Some(g) => (vec![step(g, "getReward(uint256)", json!([id.to_string()]))], "Claim rewards"),
            None => return fail("This position is not staked."),
        },
        "unstake" => match &pos.gauge {
            Some(g) => (vec![step(g, "withdraw(uint256)", json!([id.to_string()]))], "Unstake position"),
            None => return fail("This position is not staked."),
        },
        "remove" | "close" if gauge.is_none() => {
            let all = action == "close";
            let pct = if all { 100 } else { pct };
            if pct == 0 || pct > 100 || (!all && !REMOVE_CHIPS.contains(&pct)) {
                return fail("Choose how much to remove.");
            }
            let liq = match liquidity().await {
                Ok(l) => l,
                Err(e) => return fail(&e),
            };
            let take = pct_of(liq, pct);
            let deadline = now_secs() + 20 * 60;
            let mut steps = Vec::new();
            if take > 0 {
                // A dry run as the owner says what comes out; the step accepts 99 percent of that at the least.
                let amounts = match crate::swap::eth_call(&app.http, cid, &npm, &decrease_data(id, take, 0, 0, deadline as u128), Some(&wallet)).await {
                    Ok(r) => (word(&r, 0), word(&r, 1)),
                    Err(e) => return fail(&format!("The removal would not go through: {e}")),
                };
                let (Some(a0), Some(a1)) = amounts else { return fail("Could not estimate what comes out.") };
                steps.push(decrease_step(&pos, take, min_of(a0), min_of(a1), deadline));
            }
            steps.push(collect_step(&pos));
            if all {
                steps.push(burn_step(&pos));
            }
            (steps, if all { "Remove all and close position" } else { "Remove liquidity" })
        }
        _ => return fail("Unknown action."),
    };
    let r = api_uncounted(&app, "build_tx", args(&[("chain", json!(pos.chain.to_string())), ("wallet", json!(wallet)), ("steps", json!(steps)), ("title", json!(title))])).await;
    match r {
        Ok(r) => super::swap_page::plan_response(&app, &wallet, &r).await,
        Err(e) => fail(&e),
    }
}

const JS: &str = r##"(function(){var r=document.getElementById('lpm');if(!r||r.dataset.init)return;r.dataset.init='1';
var $=function(i){return document.getElementById(i)},enc=encodeURIComponent,busy=false;
function say(t,c){var m=$('lpm-msg');m.textContent=t||'';m.className='swmsg'+(c?' '+c:'')}
function fill(){return fetch(r.dataset.u,{credentials:'same-origin',cache:'no-store'}).then(function(x){return x.text()}).then(function(h){r.innerHTML=h}).catch(function(){})}
fill();
r.addEventListener('click',async function(e){var b=e.target.closest('button[data-q]');if(!b||busy)return;busy=true;var orig=b.innerHTML,done=false;say('');
 var go=function(t,d){b.textContent=t;var all=r.querySelectorAll('button');for(var i=0;i<all.length;i++)all[i].disabled=true};
 try{go('Preparing...',true);var x=await fetch('/lp/build?'+b.dataset.q,{credentials:'same-origin',cache:'no-store'});var P=await x.json();if(!x.ok)throw new Error(P.error||'Could not build it');
  if(P.fallback){location.href=P.fallback;return}
  await window.btbRun(P,{go:go,say:say});done=true;say('Done.','ok');fetch('/swap/done',{credentials:'same-origin'});setTimeout(fill,4000)
 }catch(err){say(err&&err.code===4001?'Cancelled in your wallet. Nothing was sent.':((err&&(err.shortMessage||err.message))||'Stopped'),'err')}
 finally{busy=false;if(!done){b.innerHTML=orig;var all=r.querySelectorAll('button');for(var i=0;i<all.length;i++)all[i].disabled=false}}})})();
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentages_and_minimums() {
        assert_eq!(pct_of(1000, 25), 250);
        assert_eq!(pct_of(1001, 100), 1001);
        assert_eq!(pct_of(u128::MAX, 50), u128::MAX / 100 * 50 + (u128::MAX % 100) * 50 / 100);
        assert_eq!(min_of(1000), 990);
        assert_eq!(min_of(0), 0);
        assert_eq!(slug_of("BNB Chain"), "bnb");
        assert_eq!(chain_id("base"), Some(8453));
        assert_eq!(chain_id("nope"), None);
    }

    #[test]
    fn calldata_and_words() {
        let d = decrease_data(5, 7, 1, 2, 3);
        assert!(d.starts_with("0x0c49ccbe") && d.len() == 10 + 5 * 64 && d.ends_with(&w256(3)));
        let r = format!("0x{}{}", w256(11), w256(22));
        assert_eq!((word(&r, 0), word(&r, 1), word(&r, 2)), (Some(11), Some(22), None));
    }

    #[test]
    fn buttons_follow_the_position() {
        let live = json!({ "tokenId": "42", "dex": "Aero", "pair": "WETH-USDC", "valueUsd": 200.0, "uncollectedFeesUsd": 1.5, "uncollectedFees": { "WETH": 0.001 }, "closed": false, "staked": null });
        let h = actions(&live, "base", true, true);
        for want in ["Collect fees", "$1.50", "Remove 25%", "$50.00", "Remove 50%", "Remove all and close", "$200.00", "action=remove&amp;pct=75", "Add liquidity again", "q=WETH%20USDC"] {
            assert!(h.contains(want), "missing {want}: {h}");
        }
        let closed = json!({ "tokenId": "43", "dex": "Aero", "pair": "A-B", "valueUsd": 0.0, "uncollectedFeesUsd": 0.0, "uncollectedFees": { "A": 0 }, "closed": true });
        let h = actions(&closed, "base", true, true);
        assert!(h.contains("Close position") && !h.contains("Collect fees") && !h.contains("Remove 25%"));
        let staked = json!({ "tokenId": "44", "dex": "Aero", "pair": "A-B", "valueUsd": 5.0, "staked": { "in": "gauge", "contract": "0x1", "reward": "AERO", "earned": 2.5 } });
        let h = actions(&staked, "base", true, true);
        assert!(h.contains("Claim AERO") && h.contains("Unstake") && !h.contains("Remove"));
        assert!(actions(&json!({ "staked": { "in": "farm" } }), "base", true, true).contains("farm"));
        assert!(actions(&live, "base", false, true).contains("smart wallet"));
        assert!(actions(&live, "base", true, false).contains("cannot be managed"));
    }

    #[test]
    fn steps_are_plain_contract_calls() {
        let p = Pos { chain: 8453, npm: "0xabc".into(), id: 9, wallet: "0xw".into(), gauge: None };
        let c = collect_step(&p);
        assert_eq!(c["function"], "collect((uint256,address,uint128,uint128))");
        assert_eq!(c["args"][0][2], MAX_U128);
        assert_eq!(decrease_step(&p, 10, 9, 8, 100)["args"][0][1], "10");
        assert_eq!(burn_step(&p)["args"][0], "9");
        assert!(layout_ok(8453, "0x4857DB576eE0e45F10525eC59527BfD10beeC60b"));
        assert!(!layout_ok(4663, "0x2ebd7b85a4e08d5b508b04ba147976c94afe6590"));
    }
}
