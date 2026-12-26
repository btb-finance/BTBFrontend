//! A plan: several steps a person collected on the site (or an agent wrote down), each a recipe or a list of actions, as one
//! bundle and one signature. Recipes are written out as actions, put behind each other, and their "$1" references moved
//! along. Every step keeps to itself: its "$net", sell_all and send_all never touch what another step brought in. Only
//! "$plan.USDC" reaches back to the steps before.
//!
//! More than one bundle can hold (12 actions) goes into a second signature, which is built after the first is on chain.

use crate::bundle::{listed, reference, MAX_ACTIONS, PLAN};
use crate::tools::{bad, Ctx, ToolError};
use futures::StreamExt;
use serde_json::{json, Map, Value};
use std::ops::Range;
use std::time::Duration;

pub const MAX_STEPS: usize = 40;

/// Every "$3.WETH" in a value moved by the number of actions that now come first. "$net" and "$plan" have no number.
fn shift(v: &Value, by: usize) -> Value {
    match v {
        Value::String(s) => match reference(s) {
            Some((n, what)) if n != 0 && n != PLAN => json!(format!("${}.{what}", n + by)),
            _ => v.clone(),
        },
        Value::Array(l) => Value::Array(l.iter().map(|x| shift(x, by)).collect()),
        Value::Object(m) => Value::Object(m.iter().map(|(k, x)| (k.clone(), shift(x, by))).collect()),
        _ => v.clone(),
    }
}

/// The highest step number a value refers to; 0 when it refers to none.
fn highest(v: &Value) -> usize {
    match v {
        Value::String(s) => reference(s).map_or(0, |(n, _)| if n == PLAN { 0 } else { n }),
        Value::Array(l) => l.iter().map(highest).max().unwrap_or(0),
        Value::Object(m) => m.values().map(highest).max().unwrap_or(0),
        _ => 0,
    }
}

/// Whether a step uses what the plan's earlier steps leave.
fn reaches_back(v: &Value) -> bool {
    match v {
        Value::String(s) => reference(s).is_some_and(|r| r.0 == PLAN),
        Value::Array(l) => l.iter().any(reaches_back),
        Value::Object(m) => m.values().any(reaches_back),
        _ => false,
    }
}

/// The steps' actions behind each other as one list. `from` says where the step of an action starts.
fn join(steps: &[Vec<Value>]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for (i, s) in steps.iter().enumerate() {
        let from = out.len();
        out.extend(s.iter().map(|x| {
            let mut args = shift(&x["args"], from);
            // Two steps may both call a pot "1": money of different steps never meets.
            if let Some(p) = args["pot"].as_str().filter(|p| !p.is_empty()).map(|p| format!("{}.{p}", i + 1)) { args["pot"] = json!(p); }
            json!({ "do": x["do"], "args": args, "from": from })
        }));
    }
    out
}

fn sends(s: &[Value]) -> bool {
    s.iter().any(|x| matches!(x["do"].as_str(), Some("send" | "send_all")))
}

/// A loop is checked as a whole list (health, what is owed), so it never shares a signature with another step.
fn alone(s: &[Value]) -> bool {
    s.iter().any(|x| x["do"].as_str().is_some_and(|d| d == "morpho_loan" || crate::loops::STEPS.contains(&d))) || crate::loops::is_loop(s)
}

/// Which steps share a signature: in order, as many as fit into one bundle, nothing after a bridge, and a loop on its own.
fn pack(steps: &[Vec<Value>]) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut size = 0;
    for (i, s) in steps.iter().enumerate() {
        let bridged = alone(s) || i > 0 && (alone(&steps[i - 1]) || steps[i - 1].last().is_some_and(|x| x["do"] == "bridge"));
        match out.last_mut() {
            Some(r) if size + s.len() <= MAX_ACTIONS && !bridged => { r.end = i + 1; size += s.len(); }
            _ => { out.push(i..i + 1); size = s.len(); }
        }
    }
    out
}

/// What is wrong with the order, before anything is built.
fn order(steps: &[Vec<Value>]) -> Result<(), String> {
    for (i, s) in steps.iter().enumerate() {
        for (k, x) in s.iter().enumerate() {
            if highest(&x["args"]) > k { return Err(format!("Step {}: action {} uses a result that does not come before it", i + 1, k + 1)); }
        }
        if i > 0 && sends(&steps[i - 1]) && !sends(s) { return Err(format!("Step {i} sends money away, so it must be last. Move step {} before it.", i + 1)); }
    }
    Ok(())
}

/// "Step 4 (swap) fails" counts actions; the person counts the steps of the plan.
fn renamed(e: &str, sizes: &[usize]) -> String {
    let Some((n, rest)) = e.strip_prefix("Step ").and_then(|t| t.split_once(' ')) else { return e.to_string() };
    let Ok(n) = n.parse::<usize>() else { return e.to_string() };
    let mut end = 0;
    let at = sizes.iter().position(|s| { end += s; n <= end });
    at.map_or_else(|| e.to_string(), |i| format!("Step {} {rest}", i + 1))
}

/// One step as a list of actions.
async fn expand(i: usize, x: &Value, chain: i64, wallet: &str, ctx: &Ctx<'_>) -> Result<(String, Vec<Value>), ToolError> {
    let named = |e: ToolError| ToolError(format!("Step {}: {}", i + 1, e.0));
    if let Some(c) = x["chain"].as_str().filter(|c| !c.trim().is_empty()) && crate::lite::rpc_chain_id(c) != Some(chain) {
        return Err(named(bad("it is on another network; each network has its own signature")));
    }
    let said = x["label"].as_str().unwrap_or("").chars().take(80).collect::<String>();
    let (made, l) = match x["recipe"].as_str().map(str::trim).filter(|r| !r.is_empty()) {
        Some(r) => crate::bundle::recipe(r, x["args"].as_object().unwrap_or(&Map::new()), chain, wallet, ctx).await.map_err(named)?,
        None => (said.clone(), x["actions"].as_array().cloned().unwrap_or_default()),
    };
    // A recipe names a token by its address when it was given one: the person's own words are better then.
    let title = if made.contains("0x") { said } else { made };
    Ok((title, listed(&json!(l)).map_err(named)?))
}

/// `build_bundle` with `steps`: the first signature built and dry run, and what is left for the next one.
pub async fn build(a: &Map<String, Value>, chain: i64, wallet: &str, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let steps = a["steps"].as_array().filter(|l| !l.is_empty()).ok_or_else(|| bad("steps must be a list such as [{\"recipe\":\"exit\",\"args\":{...}},{\"actions\":[...]}]"))?;
    if steps.len() > MAX_STEPS { return Err(bad(format!("A plan takes up to {MAX_STEPS} steps on one network"))); }
    let jobs: Vec<_> = steps.iter().enumerate().map(|(i, x)| Box::pin(expand(i, x, chain, wallet, ctx))).collect();
    let read: Vec<_> = futures::stream::iter(jobs).buffered(4).collect().await;
    let (mut titles, mut lists) = (Vec::new(), Vec::new());
    for r in read { let (t, l) = r?; titles.push(t); lists.push(l); }
    order(&lists).map_err(bad)?;
    let parts = pack(&lists);
    let now = parts[0].clone();
    let sizes: Vec<usize> = lists[now.clone()].iter().map(Vec::len).collect();
    let title = if now.len() == 1 { titles[0].clone() } else { format!("{} steps on {}", now.len(), crate::portfolio::chain_label(chain)) };
    let mut r = Box::pin(crate::bundle::linked(title, join(&lists[now.clone()]), chain, wallet.to_string(), ctx)).await.map_err(|e| ToolError(renamed(&e.0, &sizes)))?;
    let mut n = 0;
    let of: Vec<Value> = now.clone().map(|i| { let first = n + 1; n += lists[i].len(); json!({ "step": i + 1, "actions": [first, n] }) }).collect();
    r["signatures"] = json!(parts.iter().enumerate().map(|(k, p)| {
        let mut s = json!({ "number": k + 1, "steps": p.clone().map(|i| i + 1).collect::<Vec<_>>(), "ready": k == 0 });
        if k > 0 {
            s["note"] = json!("Built and dry run after the signature before it is on chain. Nothing about it is checked yet.");
            // Its proceeds are in the wallet by then, where "$plan" no longer finds them.
            if let Some(i) = Some(p.start).filter(|i| lists[*i].iter().any(|x| reaches_back(&x["args"]))) {
                s["problem"] = json!(format!("Step {} uses what earlier steps bring in, but they are in the signature before. Enter an amount for it.", i + 1));
            }
        }
        s
    }).collect::<Vec<_>>());
    r["planSteps"] = json!(of);
    Ok(r)
}

// ---- who gets the money ----

/// Alchemy's names of the networks its transfer index covers.
const INDEXED: &[(i64, &str)] = &[(1, "eth-mainnet"), (8453, "base-mainnet"), (42161, "arb-mainnet"), (10, "opt-mainnet"), (137, "polygon-mainnet"), (56, "bnb-mainnet"), (130, "unichain-mainnet")];

/// Whether this wallet ever sent anything to this address on this chain; None when no index could say.
pub async fn sent_before(http: &reqwest::Client, chain: i64, wallet: &str, to: &str) -> Option<bool> {
    if let (Some(key), Some((_, net))) = (crate::keys::get("ALCHEMY_KEY"), INDEXED.iter().find(|n| n.0 == chain)) {
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "alchemy_getAssetTransfers", "params": [{ "fromBlock": "0x0", "fromAddress": wallet, "toAddress": to, "category": ["external", "erc20"], "maxCount": "0x1", "excludeZeroValue": true }] });
        let v: Value = http.post(format!("https://{net}.g.alchemy.com/v2/{key}")).json(&body).timeout(Duration::from_secs(6)).send().await.ok()?.json().await.ok()?;
        return v["result"]["transfers"].as_array().map(|l| !l.is_empty());
    }
    if [1, 4663, 5042].contains(&chain) && let Some(key) = crate::keys::get("BLOCKSCOUT_API_KEY") {
        let url = format!("https://api.blockscout.com/{chain}/api/v2/addresses/{wallet}/token-transfers?filter=from&apikey={key}");
        return seen_in(&tokio::time::timeout(Duration::from_secs(6), crate::positions::blockscout_get(http, &url)).await.ok()??, to);
    }
    None
}

/// Read from the newest page of token transfers: found there means yes, not found means no only when it is the only page.
/// Sends of the coin itself are not in it, so "no" is never said for certain here.
fn seen_in(v: &Value, to: &str) -> Option<bool> {
    v["items"].as_array()?.iter().any(|t| t["to"]["hash"].as_str().is_some_and(|h| h.eq_ignore_ascii_case(to))).then_some(true)
}

/// The warning for an address this wallet has not sent to.
pub fn first_time(before: Option<bool>) -> Option<String> {
    match before {
        Some(true) => None,
        Some(false) => Some("This wallet has never sent anything to that address on this network. Send a small amount first if you are not sure.".into()),
        None => Some("BTB could not check whether this wallet sent to that address before. Send a small amount first if you are not sure.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(d: &str, args: Value) -> Value { json!({ "do": d, "args": args }) }

    #[test]
    fn pots_of_two_steps_never_meet() {
        let s = vec![act("balance", json!({ "pot": "1" })), act("add_liquidity", json!({ "pot": "1" }))];
        let l = join(&[s.clone(), vec![act("swap", json!({}))], s]);
        assert_eq!(l.iter().map(crate::bundle::pot).collect::<Vec<_>>(), ["1.1", "1.1", "", "3.1", "3.1"]);
    }

    #[test]
    fn references_move_with_their_step() {
        let a = vec![act("manage_position", json!({ "tokenId": "7" })), act("swap", json!({ "amount": "$1.WETH" }))];
        let b = vec![act("lend", json!({ "amount": "5" })), act("borrow", json!({})), act("swap", json!({ "amount": "$2.0xAB.raw", "deep": [{ "x": "$1.USDC" }] }))];
        let l = join(&[a.clone(), b, a]);
        assert_eq!(l.len(), 7);
        assert_eq!(l.iter().map(|x| x["from"].as_u64().unwrap()).collect::<Vec<_>>(), [0, 0, 2, 2, 2, 5, 5]);
        assert_eq!(l[1]["args"]["amount"], "$1.WETH");
        assert_eq!((&l[4]["args"]["amount"], &l[4]["args"]["deep"][0]["x"]), (&json!("$4.0xAB.raw"), &json!("$3.USDC")));
        assert_eq!(l[6]["args"]["amount"], "$6.WETH");
        // Never beyond the step's own actions, never before them.
        for (i, x) in l.iter().enumerate() {
            let h = highest(&x["args"]);
            assert!(h <= i && (h == 0 || h > x["from"].as_u64().unwrap() as usize), "{x}");
        }
    }

    #[test]
    fn two_digit_numbers_and_position_numbers_move_too() {
        let v = shift(&json!({ "tokenId": "$9.tokenId", "positionManager": "$9.positionManager" }), 3);
        assert_eq!(v, json!({ "tokenId": "$12.tokenId", "positionManager": "$12.positionManager" }));
        assert_eq!(shift(&json!("$1.WETH"), 11), json!("$12.WETH"));
    }

    #[test]
    fn everything_else_stays_as_it_is() {
        let v = json!({ "a": "$net.USDC", "b": "$net", "c": "$plan.WETH", "d": "12.5", "e": 7, "f": null, "g": "costs $1 a day", "h": true, "i": "$0.X", "to": "0x00000000000000000000000000000000000000Ab" });
        assert_eq!(shift(&v, 5), v);
        let one = [act("swap", json!({ "amount": "$net.USDC" }))];
        assert_eq!(join(&[one.to_vec()])[0]["args"], one[0]["args"]);
    }

    #[test]
    fn signatures_hold_twelve_actions_and_never_cut_a_step() {
        let s = |n: usize| vec![act("swap", json!({})); n];
        assert_eq!(pack(&[s(5), s(7)]), [0..2]);
        assert_eq!(pack(&[s(5), s(8), s(4), s(1)]), [0..1, 1..3, 3..4]);
        assert_eq!(pack(&[s(12), s(1)]), [0..1, 1..2]);
        assert_eq!(pack(&[vec![act("bridge", json!({}))], s(1)]), [0..1, 1..2]);
        // A loop never shares its signature, whatever comes before or after it.
        assert_eq!(pack(&[s(1), vec![act("loop_lend", json!({}))], s(1), s(1)]), [0..1, 1..2, 2..4]);
    }

    #[test]
    fn money_leaves_last() {
        let (send, all, swap) = (vec![act("send", json!({}))], vec![act("manage_position", json!({})), act("send_all", json!({}))], vec![act("swap", json!({}))]);
        assert!(order(&[swap.clone(), send.clone(), all.clone()]).is_ok());
        assert!(order(&[send, swap.clone()]).unwrap_err().contains("must be last"));
        assert!(order(&[all, swap]).is_err());
        // A step may only use what it did itself: "$2" in its second action is its own future.
        assert!(order(&[vec![act("swap", json!({})), act("swap", json!({ "amount": "$2.USDC" }))]]).unwrap_err().contains("action 2"));
        assert!(order(&[vec![act("swap", json!({}))], vec![act("send", json!({ "amount": "$1.USDC" }))]]).is_err());
        assert!(order(&[vec![act("swap", json!({}))], vec![act("send", json!({ "amount": "$plan.USDC" }))]]).is_ok());
    }

    #[test]
    fn a_failure_names_the_step_the_person_sees() {
        assert_eq!(renamed("Step 4 (swap) cannot be built, so no link was made: x", &[2, 3]), "Step 2 (swap) cannot be built, so no link was made: x");
        assert_eq!(renamed("Step 2 (send) fails", &[2, 3]), "Step 1 (send) fails");
        assert_eq!(renamed("There is nothing to sign.", &[2]), "There is nothing to sign.");
        assert_eq!(renamed("Step 9 (send) fails", &[2]), "Step 9 (send) fails");
    }

    #[test]
    fn an_address_is_only_known_when_it_was_seen() {
        let v = json!({ "items": [{ "to": { "hash": "0xAb" } }], "next_page_params": null });
        assert_eq!(seen_in(&v, "0xaB"), Some(true));
        assert_eq!(seen_in(&v, "0xcd"), None);
        assert_eq!(seen_in(&Value::Null, "0xcd"), None);
        assert!(first_time(Some(true)).is_none() && first_time(Some(false)).unwrap().contains("never") && first_time(None).unwrap().contains("could not"));
    }

    /// Dry runs on Base for any wallet with an unstaked position that has fees; nothing is signed.
    /// SIGN_LINK_SECRET=any-local-text-of-32-letters-or-more WALLET=0x... ID=123 cargo test plan_live -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn plan_live() {
        let (wallet, id) = (std::env::var("WALLET").unwrap(), std::env::var("ID").unwrap());
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::rank(&http).await;
        let (snap, feed, index, catalog, tokens, signed) = (crate::snapshot::Snapshot { pools: Default::default(), updated_at: Default::default(), chains: Default::default() }, crate::rates::Feed, crate::store::Index::default(), Default::default(), Default::default(), Default::default());
        let ctx = Ctx { snap: &snap, http: &http, convex: "", index: &index, rates: &feed, catalog: &catalog, tokens: &tokens, signed: &signed };
        let (weth, usdc, to) = ("0x4200000000000000000000000000000000000006", "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913", "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045");
        let claim = json!({ "actions": [{ "do": "manage_position", "args": { "tokenId": id, "action": "collect" } }] });
        let swap = |a: &str| json!({ "actions": [{ "do": "swap", "args": { "tokenIn": weth, "tokenOut": usdc, "amount": a } }] });
        let send = |a: &str| json!({ "actions": [{ "do": "send", "args": { "token": usdc, "amount": a, "to": to } }] });
        let run = async |steps: Value| build(&Map::from_iter([("steps".to_string(), steps)]), 8453, &wallet.to_lowercase(), &ctx).await;
        let r = run(json!([claim, swap(&format!("$plan.{weth}")), send(&format!("$plan.{usdc}"))])).await.map_err(|e| e.0).unwrap();
        println!("{}", r["summary"]);
        assert_eq!((&r["simulation"]["status"], r["planSteps"].as_array().unwrap().len()), (&json!("passed"), 3));
        // The claimed tokens of step 1 are not step 2's to send.
        let e = run(json!([claim, { "actions": [{ "do": "send_all", "args": { "to": to } }] }])).await.err().unwrap().0;
        assert!(e.starts_with("Step 2") && e.contains("nothing to send"), "{e}");
        let r = run(json!([{ "recipe": "claim_and_send", "args": { "tokenId": id, "to": to } }])).await.map_err(|e| e.0).unwrap();
        assert!(r["actions"][1]["do"] == "send_all" && r["warnings"][0].as_str().unwrap().contains(to));
    }
}
