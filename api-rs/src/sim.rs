//! Dry runs of a whole flow: every step in order on top of the state the earlier steps leave (eth_simulateV1), so
//! an approval followed by a swap, or a deposit followed by a borrow, is checked end to end before anyone signs.
//! Falls back to a plain eth_call of the first step on a node without eth_simulateV1.

use serde_json::{json, Value};
use std::time::Duration;

pub struct Step<'a> {
    pub to: &'a str,
    pub data: &'a str,
    pub value: u128,
}

/// Why a call reverted, in words: Error(string), Panic(uint256), a known custom error, or the raw selector.
pub fn revert_reason(data: &str, msg: &str) -> String {
    let d = data.trim_start_matches("0x");
    if let Some(rest) = d.strip_prefix("08c379a0") && let Some(text) = crate::swap::decode_string(&format!("0x{rest}")) {
        return known_text(&text).map(String::from).unwrap_or(text);
    }
    if let Some(rest) = d.strip_prefix("4e487b71") {
        let code = u64::from_str_radix(rest.get(56..64).unwrap_or("0"), 16).unwrap_or(0);
        return match code {
            0x11 => "arithmetic overflow or underflow (often: the amount is more than the balance)".into(),
            0x12 => "division by zero".into(),
            0x32 => "array index out of range".into(),
            _ => format!("panic 0x{code:x}"),
        };
    }
    if d.len() >= 8 {
        let sel = &d[..8];
        if let Some(name) = known_error(sel) {
            return name.to_string();
        }
        return format!("custom error 0x{sel}{}", if msg.is_empty() { String::new() } else { format!(" ({msg})") });
    }
    if msg.contains("insufficient funds") || msg.contains("OutOfFunds") {
        return "the wallet does not hold enough of the gas coin for this".into();
    }
    if let Some(t) = known_text(msg.trim_start_matches("execution reverted: ")) {
        return t.into();
    }
    if msg.is_empty() { "no reason given".into() } else { msg.trim_start_matches("execution reverted: ").chars().take(200).collect() }
}

/// Custom errors from the protocols BTB builds for, matched by the selector of their signature.
fn known_error(sel: &str) -> Option<&'static str> {
    const ERRORS: &[(&str, &str)] = &[
        ("ERC20InsufficientBalance(address,uint256,uint256)", "the wallet holds less of the token than this amount"),
        ("ERC20InsufficientAllowance(address,uint256,uint256)", "the approval is smaller than this amount"),
        ("CollateralBalanceIsZero()", "Aave: no collateral (supply an asset and enable it as collateral first)"),
        ("CollateralCannotCoverNewBorrow()", "Aave: the collateral cannot cover this borrow (borrow less or add collateral)"),
        ("HealthFactorLowerThanLiquidationThreshold()", "Aave: the health factor would fall below 1 (borrow less)"),
        ("NoDebtOfSelectedType()", "Aave: there is no debt of this kind to repay"),
        ("NotEnoughAvailableUserBalance()", "Aave: the wallet has less supplied than this amount"),
        ("BorrowingNotEnabled()", "Aave: borrowing this asset is not enabled"),
        ("ReserveFrozen()", "Aave: this market is frozen"),
        ("ReservePaused()", "Aave: this market is paused"),
        ("BorrowCapExceeded()", "Aave: the borrow cap is reached"),
        ("SupplyCapExceeded()", "Aave: the supply cap is reached"),
        ("InvalidAmount()", "Aave: the amount must be above zero"),
        ("AssetNotBorrowableInIsolation()", "Aave: this asset cannot be borrowed against isolated collateral"),
        ("LtvValidationFailed()", "Aave: no collateral counts for this borrow (supply a collateral asset, enable it as collateral, or borrow less)"),
        ("UserInIsolationModeOrLtvZero()", "Aave: the collateral is isolated or has an LTV of 0"),
    ];
    ERRORS.iter().find(|(sig, _)| crate::launchpads::selector(sig) == sel).map(|(_, text)| *text)
}

/// Aave's older string error codes ("35") and Morpho's text errors, in words.
fn known_text(text: &str) -> Option<&'static str> {
    Some(match text.trim() {
        "26" => "Aave: the amount must be above zero",
        "27" | "28" => "Aave: this market is not active or is frozen",
        "29" | "30" => "Aave: this market is paused or frozen",
        "31" => "Aave: borrowing this asset is not enabled",
        "34" => "Aave: no collateral (supply an asset and enable it as collateral first)",
        "35" => "Aave: the health factor would fall below 1 (borrow less)",
        "36" => "Aave: the collateral cannot cover this borrow (borrow less or add collateral)",
        "39" => "Aave: there is no debt of this kind to repay",
        "50" => "Aave: the borrow cap is reached",
        "51" => "Aave: the supply cap is reached",
        "insufficient collateral" => "Morpho: the collateral cannot cover this borrow",
        "insufficient liquidity" => "Morpho: the market has too little to lend",
        _ => return None,
    })
}

/// Each step's result, in order: {"status": "passed"} or {"status": "reverted", "reason": ...}. Steps after the
/// first failure are "not reached".
pub async fn steps(http: &reqwest::Client, chain: i64, from: &str, steps: &[Step<'_>]) -> Vec<Value> {
    if steps.is_empty() {
        return vec![];
    }
    let calls: Vec<Value> = steps
        .iter()
        .map(|s| {
            let mut c = json!({ "from": from, "to": s.to, "data": s.data });
            if s.value > 0 {
                c["value"] = json!(format!("0x{:x}", s.value));
            }
            c
        })
        .collect();
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_simulateV1", "params": [{ "blockStateCalls": [{ "calls": calls }], "validation": false }, "latest"] });
    // Two tries: a node in the pool may not offer eth_simulateV1.
    for _ in 0..2 {
        let Ok(v) = crate::rpcpool::post(http, chain, &body, Duration::from_secs(20)).await else { continue };
        let Some(results) = v["result"][0]["calls"].as_array() else { continue };
        let mut out = Vec::new();
        let mut failed = false;
        for (i, r) in results.iter().enumerate() {
            if failed {
                out.push(json!({ "status": "not reached" }));
                continue;
            }
            if r["status"].as_str() == Some("0x1") {
                out.push(json!({ "status": "passed", "gasUsed": u64::from_str_radix(r["gasUsed"].as_str().unwrap_or("0x0").trim_start_matches("0x"), 16).unwrap_or(0) }));
            } else {
                failed = true;
                let data = r["error"]["data"].as_str().or(r["returnData"].as_str()).unwrap_or("");
                let msg = r["error"]["message"].as_str().unwrap_or("");
                out.push(json!({ "status": "reverted", "reason": revert_reason(data, msg), "step": i + 1 }));
            }
        }
        name_errors(http, &mut out).await;
        return out;
    }
    // Fallback: the first step alone.
    let first = &steps[0];
    let mut c = json!({ "from": from, "to": first.to, "data": first.data });
    if first.value > 0 {
        c["value"] = json!(format!("0x{:x}", first.value));
    }
    let r = crate::rpcpool::post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_call", "params": [c, "latest"] }), Duration::from_secs(15)).await;
    let head = match r {
        Ok(v) if v.get("error").is_none() => json!({ "status": "passed" }),
        Ok(v) => json!({ "status": "reverted", "reason": revert_reason(v["error"]["data"].as_str().unwrap_or(""), v["error"]["message"].as_str().unwrap_or("")) }),
        Err(e) => json!({ "status": "unknown", "reason": e }),
    };
    let mut out = vec![head];
    out.extend((1..steps.len()).map(|_| json!({ "status": "skipped", "reason": "This node cannot simulate steps in sequence; this step runs after the one before it." })));
    out
}

/// One summary for a flow: passed when every step passed, otherwise the first failure.
pub fn summary(results: &[Value]) -> Value {
    if let Some(bad) = results.iter().find(|r| r["status"] == "reverted") {
        return bad.clone();
    }
    if results.iter().all(|r| r["status"] == "passed") {
        return json!({ "status": "passed", "note": if results.len() > 1 { "Every step was dry run in order, each on the state the one before leaves." } else { "Dry run passed." } });
    }
    results.iter().find(|r| r["status"] != "passed").cloned().unwrap_or(json!({ "status": "unknown" }))
}

/// Names unknown custom errors from the public signature database ("custom error 0x5b263df7" becomes its name).
async fn name_errors(http: &reqwest::Client, out: &mut [Value]) {
    for r in out.iter_mut() {
        let Some(reason) = r["reason"].as_str().map(String::from) else { continue };
        let Some(sel) = reason.strip_prefix("custom error 0x").map(|x| x[..8.min(x.len())].to_string()) else { continue };
        let url = format!("https://api.openchain.xyz/signature-database/v1/lookup?function=0x{sel}&filter=true");
        if let Ok(resp) = http.get(&url).timeout(Duration::from_secs(5)).send().await
            && let Ok(v) = resp.json::<Value>().await
            && let Some(name) = v["result"]["function"][format!("0x{sel}")][0]["name"].as_str()
        {
            r["reason"] = json!(format!("{name} (a custom error of the contract)"));
        }
    }
}

/// What the wallet sends and receives over the whole flow, from the dry run's traced transfers (ERC-20 Transfer logs,
/// native coin movements, and WETH-style deposits and withdrawals): token address (0xeeee... for the native coin) to
/// the net change in base units. Empty when the node cannot trace.
pub async fn changes(http: &reqwest::Client, chain: i64, from: &str, steps: &[Step<'_>]) -> Vec<(String, i128)> {
    const TRANSFER: &str = "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";
    const DEPOSIT: &str = "0xe1fffcc4923d04b559f4d29a8bfc6cda04eb5b0d3c460751c2402c5c5cc9109c";
    const WITHDRAWAL: &str = "0x7fcf532c15f0a6db0bd6d0e038bea71d30d808c7d98cb3bf7268a95bf5081b65";
    if steps.is_empty() {
        return vec![];
    }
    let calls: Vec<Value> = steps.iter().map(|s| { let mut c = json!({ "from": from, "to": s.to, "data": s.data }); if s.value > 0 { c["value"] = json!(format!("0x{:x}", s.value)); } c }).collect();
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_simulateV1", "params": [{ "blockStateCalls": [{ "calls": calls }], "validation": false, "traceTransfers": true }, "latest"] });
    let me = format!("0x{:0>64}", from.trim_start_matches("0x").to_lowercase());
    for _ in 0..2 {
        let Ok(v) = crate::rpcpool::post(http, chain, &body, Duration::from_secs(20)).await else { continue };
        let Some(results) = v["result"][0]["calls"].as_array() else { continue };
        let mut net: indexmap::IndexMap<String, i128> = indexmap::IndexMap::new();
        for c in results {
            for l in c["logs"].as_array().into_iter().flatten() {
                let t: Vec<&str> = l["topics"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
                let addr = l["address"].as_str().unwrap_or("").to_lowercase();
                let amt = i128::from_str_radix(l["data"].as_str().unwrap_or("0x0").trim_start_matches("0x").trim_start_matches('0').get(..).filter(|s| !s.is_empty() && s.len() <= 30).unwrap_or("0"), 16).unwrap_or(0);
                match (t.first().copied(), t.len()) {
                    (Some(TRANSFER), 3) => {
                        if t[1].eq_ignore_ascii_case(&me) { *net.entry(addr.clone()).or_default() -= amt; }
                        if t[2].eq_ignore_ascii_case(&me) { *net.entry(addr).or_default() += amt; }
                    }
                    (Some(DEPOSIT), 2) if t[1].eq_ignore_ascii_case(&me) => *net.entry(addr).or_default() += amt,
                    (Some(WITHDRAWAL), 2) if t[1].eq_ignore_ascii_case(&me) => *net.entry(addr).or_default() -= amt,
                    _ => {}
                }
            }
        }
        return net.into_iter().filter(|(_, v)| *v != 0).collect();
    }
    vec![]
}
