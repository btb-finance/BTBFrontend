//! Dry runs of a whole flow: every step in order on top of the state the earlier steps leave (eth_simulateV1), so
//! an approval followed by a swap, or a deposit followed by a borrow, is checked end to end before anyone signs.
//! Falls back to a plain eth_call of the first step on a node without eth_simulateV1.

use serde_json::{json, Value};
use std::time::{Duration, Instant};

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
        ("HealthFactorBelowThreshold()", "Aave V4: the health factor would fall below 1 (borrow less or add collateral)"),
        ("AddCapExceeded(uint256)", "Aave V4: this market takes no more of this token now"),
        ("DrawCapExceeded(uint256)", "Aave V4: this market lends no more of this token now"),
        ("InsufficientLiquidity(uint256)", "Aave V4: the hub has too little of this token now"),
        ("ReserveNotBorrowable()", "Aave V4: this token cannot be borrowed in this market"),
        ("SpokeHalted()", "Aave V4: this market is halted"),
        ("SpokeNotActive()", "Aave V4: this market is not active"),
        ("PolicyForbids(bytes32,uint64)", "the token's maker does not let this wallet move it"),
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

/// A person waits in front of a dry run: all its tries together get this long. Nodes that hang once took over 40 seconds.
const PATIENCE: Duration = Duration::from_secs(9);

/// What is left until `end`, unless it is too little to be worth another try.
fn time_left(end: Instant) -> Option<Duration> {
    Some(end.saturating_duration_since(Instant::now())).filter(|d| *d > Duration::from_secs(1))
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
    let end = Instant::now() + PATIENCE;
    for _ in 0..2 {
        let Some(left) = time_left(end) else { break };
        let Ok(v) = crate::rpcpool::post(http, chain, &body, left).await else { continue };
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
    if let Some(mut out) = in_place(http, chain, from, steps, end).await {
        name_errors(http, &mut out).await;
        return out;
    }
    // Fallback: the first step alone.
    let first = &steps[0];
    let mut c = json!({ "from": from, "to": first.to, "data": first.data });
    if first.value > 0 {
        c["value"] = json!(format!("0x{:x}", first.value));
    }
    let r = crate::rpcpool::post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_call", "params": [c, "latest"] }), Duration::from_secs(4)).await;
    let head = match r {
        Ok(v) if v.get("error").is_none() => json!({ "status": "passed" }),
        Ok(v) => json!({ "status": "reverted", "reason": revert_reason(v["error"]["data"].as_str().unwrap_or(""), v["error"]["message"].as_str().unwrap_or("")) }),
        Err(e) => json!({ "status": "unknown", "reason": e }),
    };
    let mut out = vec![head];
    out.extend((1..steps.len()).map(|_| json!({ "status": "skipped", "reason": "This node cannot simulate steps in sequence; this step runs after the one before it." })));
    out
}

/// For chains whose nodes have no eth_simulateV1 (Avalanche): a small program stands in the wallet's place inside one
/// eth_call and makes every step itself, so each contract sees the wallet as the caller. Nothing is put on chain. The
/// call data is, for each step: to, value, length, then the data filled up to whole words. The answer is how many steps
/// passed and, when one failed, its reason.
///
/// Anyone else calling the wallet meets a plain wallet: nothing happens. Only the question whether it takes an NFT
/// (onERC721Received and the two of ERC-1155) is answered with yes, as a contract that sees code here asks it.
const ONE_AFTER_ANOTHER: &str = "
    CALLER ADDRESS EQ @loop JUMPI
    0 CALLDATALOAD 224 SHR
    DUP1 353073666 EQ @takes JUMPI
    DUP1 4063915617 EQ @takes JUMPI
    DUP1 3155786881 EQ @takes JUMPI
    0 0 RETURN
    takes: 224 SHL 0 MSTORE 32 0 RETURN
    loop: 0 MLOAD CALLDATASIZE EQ @done JUMPI
    0 MLOAD 64 ADD CALLDATALOAD
    DUP1 0 MLOAD 96 ADD 128 CALLDATACOPY
    0 0 DUP3 128 0 MLOAD 32 ADD CALLDATALOAD 0 MLOAD CALLDATALOAD GAS CALL ISZERO @bad JUMPI
    31 ADD 31 NOT AND 96 ADD 0 MLOAD ADD 0 MSTORE
    32 MLOAD 1 ADD 32 MSTORE
    @loop JUMP
    done: 32 32 RETURN
    bad: RETURNDATASIZE 0 64 RETURNDATACOPY RETURNDATASIZE 32 ADD 32 RETURN";

fn packed(steps: &[Step<'_>]) -> String {
    let mut d = String::from("0x");
    for s in steps {
        let data = s.data.trim_start_matches("0x");
        d += &format!("{:0>64}{:0>64x}{:0>64x}{data:0<w$}", s.to.trim_start_matches("0x"), s.value, data.len() / 2, w = data.len().div_ceil(64) * 64);
    }
    d
}

/// What the program answered, as one result a step. None when it did not run.
fn unpacked(ret: &str, n: usize) -> Option<Vec<Value>> {
    let b = ret.trim_start_matches("0x");
    let passed = usize::from_str_radix(b.get(..64)?, 16).ok().filter(|p| *p <= n)?;
    let mut out: Vec<Value> = (0..passed).map(|_| json!({ "status": "passed" })).collect();
    if passed < n {
        out.push(json!({ "status": "reverted", "reason": revert_reason(&format!("0x{}", &b[64..]), "execution reverted"), "step": passed + 1 }));
        out.extend((passed + 1..n).map(|_| json!({ "status": "not reached" })));
    }
    Some(out)
}

async fn in_place(http: &reqwest::Client, chain: i64, from: &str, steps: &[Step<'_>], end: Instant) -> Option<Vec<Value>> {
    // Inside a bundle the nodes answer on top of the steps before, which is their own way of doing this.
    if crate::rpcpool::is_after() {
        return None;
    }
    let code: String = crate::onecall::asm(ONE_AFTER_ANOTHER).iter().map(|x| format!("{x:02x}")).collect();
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_call", "params": [{ "from": from, "to": from, "data": packed(steps) }, "latest", { from: { "code": format!("0x{code}") } }] });
    for _ in 0..2 {
        let left = time_left(end)?;
        if let Ok(v) = crate::rpcpool::post(http, chain, &body, left).await && let Some(out) = v["result"].as_str().and_then(|r| unpacked(r, steps.len())) {
            return Some(out);
        }
    }
    None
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

/// What a list of transactions did to a wallet, from their logs: a dry run's or a receipt's.
#[derive(Default, Debug, Clone)]
pub struct Moved {
    /// Token address (0xeeee... for the native coin) to the net change in base units.
    pub net: indexmap::IndexMap<String, i128>,
    /// NFTs that arrived: (contract, id, minted just now).
    pub nft_in: Vec<(String, u128, bool)>,
    pub nft_out: Vec<(String, u128)>,
    /// Tokens sent straight on to another address: (token, to, amount).
    pub sent: Vec<(String, String, u128)>,
}

impl Moved {
    pub fn read(&mut self, logs: &Value, wallet: &str) {
        const TRANSFER: &str = "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";
        const DEPOSIT: &str = "0xe1fffcc4923d04b559f4d29a8bfc6cda04eb5b0d3c460751c2402c5c5cc9109c";
        const WITHDRAWAL: &str = "0x7fcf532c15f0a6db0bd6d0e038bea71d30d808c7d98cb3bf7268a95bf5081b65";
        let me = format!("0x{:0>64}", wallet.trim_start_matches("0x").to_lowercase());
        for l in logs.as_array().into_iter().flatten() {
            let t: Vec<&str> = l["topics"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
            let addr = l["address"].as_str().unwrap_or("").to_lowercase();
            let amt = i128::from_str_radix(l["data"].as_str().unwrap_or("0x0").trim_start_matches("0x").trim_start_matches('0').get(..).filter(|s| !s.is_empty() && s.len() <= 31).unwrap_or("0"), 16).unwrap_or(0);
            let mine = |i: usize| t[i].eq_ignore_ascii_case(&me);
            match (t.first().copied(), t.len()) {
                (Some(TRANSFER), 3) => {
                    if mine(1) {
                        *self.net.entry(addr.clone()).or_default() -= amt;
                        if !mine(2) && t[2].len() == 66 { self.sent.push((addr.clone(), format!("0x{}", &t[2][26..].to_lowercase()), amt as u128)); }
                    }
                    if mine(2) { *self.net.entry(addr).or_default() += amt; }
                }
                (Some(TRANSFER), 4) if mine(1) != mine(2) => {
                    let id = u128::from_str_radix(t[3].trim_start_matches("0x").trim_start_matches('0'), 16).unwrap_or(0);
                    if mine(2) {
                        self.nft_in.push((addr, id, t[1].trim_start_matches("0x").chars().all(|c| c == '0')));
                    } else if self.nft_in.iter().any(|x| x.0 == addr && x.1 == id) {
                        self.nft_in.retain(|x| x.0 != addr || x.1 != id);
                    } else {
                        self.nft_out.push((addr, id));
                    }
                }
                (Some(DEPOSIT), 2) if mine(1) => *self.net.entry(addr).or_default() += amt,
                (Some(WITHDRAWAL), 2) if mine(1) => *self.net.entry(addr).or_default() -= amt,
                _ => {}
            }
        }
    }
}

/// Every step's result and what the whole list moves, in one traced dry run. None when no node could run it.
pub async fn run(http: &reqwest::Client, chain: i64, from: &str, steps: &[Step<'_>]) -> Option<(Vec<Value>, Moved)> {
    if steps.is_empty() {
        return Some((vec![], Moved::default()));
    }
    let calls: Vec<Value> = steps.iter().map(|s| { let mut c = json!({ "from": from, "to": s.to, "data": s.data }); if s.value > 0 { c["value"] = json!(format!("0x{:x}", s.value)); } c }).collect();
    // The coin's change is the wallet's balance before and after: some chains' nodes (Robinhood Chain) do not log coins that
    // move, so a launch fee looked free. Multicall3's getEthBalance, asked as the first and the last call.
    let bal = json!({ "from": "0x000000000000000000000000000000000000dead", "to": "0xca11bde05977b3631167028862be2a173976ca11", "data": format!("0x4d2301cc{:0>64}", from.trim_start_matches("0x").to_lowercase()) });
    let n = calls.len();
    let calls: Vec<Value> = std::iter::once(bal.clone()).chain(calls).chain(std::iter::once(bal)).collect();
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_simulateV1", "params": [{ "blockStateCalls": [{ "calls": calls }], "validation": false, "traceTransfers": true }, "latest"] });
    let end = Instant::now() + PATIENCE;
    for _ in 0..3 {
        let Some(left) = time_left(end) else { break };
        let Ok(v) = crate::rpcpool::post(http, chain, &body, left).await else { continue };
        let Some(all) = v["result"][0]["calls"].as_array().filter(|a| a.len() == n + 2) else { continue };
        let results = &all[1..=n];
        let mut moved = Moved::default();
        let mut out = Vec::new();
        let mut failed = false;
        for (i, r) in results.iter().enumerate() {
            if failed {
                out.push(json!({ "status": "not reached" }));
            } else if r["status"] == "0x1" {
                moved.read(&r["logs"], from);
                out.push(json!({ "status": "passed", "gasUsed": u64::from_str_radix(r["gasUsed"].as_str().unwrap_or("0x0").trim_start_matches("0x"), 16).unwrap_or(0) }));
            } else {
                failed = true;
                let data = r["error"]["data"].as_str().or(r["returnData"].as_str()).unwrap_or("");
                out.push(json!({ "status": "reverted", "reason": revert_reason(data, r["error"]["message"].as_str().unwrap_or("")), "step": i + 1 }));
            }
        }
        name_errors(http, &mut out).await;
        let held = |r: &Value| r["returnData"].as_str().filter(|h| r["status"] == "0x1" && h.len() == 66).and_then(|h| i128::from_str_radix(&h[2..], 16).ok());
        if !failed && let (Some(a), Some(b)) = (held(&all[0]), held(&all[n + 1])) {
            moved.net.insert(crate::outcome::COIN.into(), b - a);
        }
        moved.net.retain(|_, v| *v != 0);
        return Some((out, moved));
    }
    None
}

/// What the wallet sends and receives over the whole flow, from the dry run's traced transfers. Empty when no node can trace.
pub async fn changes(http: &reqwest::Client, chain: i64, from: &str, steps: &[Step<'_>]) -> Vec<(String, i128)> {
    run(http, chain, from, steps).await.map(|(_, m)| m.net.into_iter().collect()).unwrap_or_default()
}

#[cfg(test)]
mod moved_tests {
    use super::*;

    #[test]
    fn logs_become_what_the_wallet_paid_and_got() {
        const T: &str = "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";
        let me = "0x00000000000000000000000000000000000000cc";
        let w = |a: &str| format!("0x{a:0>64}");
        let log = |addr: &str, topics: Vec<String>, data: &str| json!({ "address": addr, "topics": std::iter::once(T.to_string()).chain(topics).collect::<Vec<_>>(), "data": data });
        let mut m = Moved::default();
        m.read(&json!([
            log("0xUSDC", vec![w("cc"), w("dd")], "0x64"),
            log("0xAERO", vec![w("ee"), w("cc")], "0x0a"),
            log("0xNFT", vec![w("0"), w("cc"), w("2a")], "0x"),
            log("0xNFT", vec![w("cc"), w("ff"), w("07")], "0x"),
        ]), me);
        assert_eq!((m.net["0xusdc"], m.net["0xaero"]), (-100, 10));
        assert_eq!(m.nft_in, [("0xnft".to_string(), 42, true)]);
        assert_eq!(m.nft_out, [("0xnft".to_string(), 7)]);
        assert_eq!(m.sent[0].1, "0x00000000000000000000000000000000000000dd");
        // Minted and staked in the same list: it neither arrives nor leaves.
        m.read(&json!([log("0xNFT", vec![w("cc"), w("ff"), w("2a")], "0x")]), me);
        assert!(m.nft_in.is_empty() && m.nft_out.len() == 1);
    }
}

#[cfg(test)]
mod in_place_tests {
    use super::*;

    #[test]
    fn steps_are_packed_and_answers_read() {
        assert!(!crate::onecall::asm(ONE_AFTER_ANOTHER).is_empty());
        let a = "0x94e7a5dcbe816e498b89ab752661904e2f56c485";
        let d = packed(&[Step { to: a, data: "0xd0e30db0", value: 5 }, Step { to: a, data: "0x", value: 0 }]);
        let w = |i: usize| &d[2 + 64 * i..66 + 64 * i];
        assert_eq!((d.len(), w(0).ends_with(&a[2..]), w(1).ends_with('5'), w(2).ends_with('4'), w(3).starts_with("d0e30db0"), w(6)), (2 + 64 * 7, true, true, true, true, "0".repeat(64).as_str()));
        let n = |x: usize| format!("{x:064x}");
        assert_eq!(summary(&unpacked(&format!("0x{}", n(2)), 2).unwrap())["status"], "passed");
        let bad = unpacked(&format!("0x{}{}", n(1), crate::launchpads::selector("HealthFactorBelowThreshold()")), 3).unwrap();
        assert_eq!((bad.len(), &bad[0]["status"], &bad[2]["status"], &bad[1]["step"]), (3, &json!("passed"), &json!("not reached"), &json!(2)));
        assert!(bad[1]["reason"].as_str().unwrap().contains("Aave V4"), "{bad:?}");
        // A node without overrides answers nothing or something else.
        assert!(unpacked("0x", 2).is_none() && unpacked(&n(9), 2).is_none() && unpacked(&"f".repeat(64), 2).is_none());
    }

    /// An NFT sent with the safe transfer asks the receiver first: a wallet takes it on Avalanche too.
    /// cargo test takes_an_nft_live -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "asks public nodes"]
    async fn takes_an_nft_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::refresh(&http).await;
        crate::rpcpool::rank(&http).await;
        // Uniswap V3's position manager on Avalanche.
        let npm = "0x655c406ebfa14ee2006250925e54ec43ad184f8b";
        let asks: Vec<(String, Vec<u8>)> = (60_000u128..60_060).map(|i| (npm.to_string(), crate::launchpads::unhex(&format!("0x6352211e{}", crate::builders::pad_u(i))))).collect();
        let r = crate::positions::mc(&http, 43114, &asks).await;
        let owners: Vec<(u128, String)> = r.iter().enumerate().filter_map(|(i, b)| b.as_deref().filter(|b| b.len() >= 32).map(|b| (60_000 + i as u128, crate::launchpads::word_addr(b, 0)))).collect();
        let (mut passed, mut tried) = (0, 0);
        for (id, w) in owners.iter().take(4) {
            let send = |to: &str| format!("0x42842e0e{}{}{}", crate::builders::pad_addr(w), crate::builders::pad_addr(to), crate::builders::pad_u(*id));
            let (own, stranger) = (send(w), send(npm));
            let good = steps(&http, 43114, w, &[Step { to: npm, data: &own, value: 0 }, Step { to: npm, data: &own, value: 0 }]).await;
            // A contract that takes no NFT still refuses it.
            let bad = steps(&http, 43114, w, &[Step { to: npm, data: &own, value: 0 }, Step { to: npm, data: &stranger, value: 0 }]).await;
            println!("{id} {w}: {good:?} {bad:?}");
            tried += 1;
            passed += i32::from(good.iter().all(|x| x["status"] == "passed") && bad[1]["status"] == "reverted");
        }
        assert!(tried > 0 && passed == tried, "{passed} of {tried}");
    }

    /// Avalanche has no eth_simulateV1: approve and supply, and the same with a supply that is too big.
    /// cargo test in_place_live -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "asks public nodes"]
    async fn in_place_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::refresh(&http).await;
        crate::rpcpool::rank(&http).await;
        let (usdc, spoke, w) = ("0xb97ef9ef8734c71904d8002f8b6bc66dd9c48a6e", "0x435272ceff93a1e657e8abfdf0a13e95900a3a56", "0xf04c572e6cf90ee47e4cee2379a25d25ec508fb5");
        let ok = crate::builders::approve_data(spoke, 1_000_000);
        let supply = |x: u128| format!("0x{}{}{}{}", crate::launchpads::selector("supply(uint256,uint256,address)"), crate::builders::pad_u(2), crate::builders::pad_u(x), crate::builders::pad_addr(w));
        for (x, want) in [(1_000_000, "passed"), (1_000_001, "reverted")] {
            let d = supply(x);
            let r = steps(&http, 43114, w, &[Step { to: usdc, data: &ok, value: 0 }, Step { to: spoke, data: &d, value: 0 }]).await;
            println!("{x}: {r:?}");
            assert_eq!((r[0]["status"].as_str(), r[1]["status"].as_str()), (Some("passed"), Some(want)));
        }
        // Without the approval the first step fails, and nothing after it is tried.
        let d = supply(1_000_000);
        let r = steps(&http, 43114, w, &[Step { to: spoke, data: &d, value: 0 }, Step { to: usdc, data: &ok, value: 0 }]).await;
        println!("{r:?}");
        assert_eq!((r[0]["status"].as_str(), r[1]["status"].as_str()), (Some("reverted"), Some("not reached")));
    }
}
