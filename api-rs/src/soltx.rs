//! Shared parts of a Solana build: compute budget, token accounts, wrapping SOL, Token-2022 rules, size, and the dry
//! run that also says what the wallet's balances become. Used by the Meteora and Kamino builders.
//!
//! A transaction built here gets a sign link only when its dry run passed.

use crate::solana::{ata, m, rpc, Ix, ATA_PROGRAM, SOL_MINT, SYSTEM_PROGRAM, TOKEN_2022, TOKEN_PROGRAM};
use serde_json::{json, Value};
use std::collections::HashMap;

pub const MEMO: &str = "MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr";
const COMPUTE_BUDGET: &str = "ComputeBudget111111111111111111111111111111";
/// The most bytes a Solana transaction may have.
pub const MAX_TX: usize = 1232;
/// Every account pays rent for this many bytes on top of its data.
pub const HEAD: u64 = 128;
/// Priority fee in millionths of a lamport for each compute unit.
const UNIT_PRICE: u64 = 50_000;
/// One signature's fee in lamports.
pub const SIGNATURE: u64 = 5_000;

pub fn budget(units: u32) -> [Ix; 2] {
    let mut limit = vec![2u8];
    limit.extend_from_slice(&units.to_le_bytes());
    let mut price = vec![3u8];
    price.extend_from_slice(&UNIT_PRICE.to_le_bytes());
    [Ix { program: COMPUTE_BUDGET.into(), accounts: vec![], data: limit }, Ix { program: COMPUTE_BUDGET.into(), accounts: vec![], data: price }]
}

/// What the network takes for a transaction, in lamports.
pub fn network_fee(signatures: u64, units: u32) -> u64 {
    signatures * SIGNATURE + (units as u64 * UNIT_PRICE).div_ceil(1_000_000)
}

/// Makes `owner`'s token account for a mint; nothing happens when it is there already.
pub fn make_account(payer: &str, owner: &str, mint: &str, prog: &str) -> Ix {
    Ix {
        program: ATA_PROGRAM.into(),
        accounts: vec![m(payer, true, true), m(&ata(owner, mint, prog), false, true), m(owner, false, false), m(mint, false, false), m(SYSTEM_PROGRAM, false, false), m(prog, false, false)],
        data: vec![1],
    }
}

/// Puts SOL into the wallet's wrapped SOL account, which must exist.
pub fn wrap(wallet: &str, lamports: u64) -> [Ix; 2] {
    let acct = ata(wallet, SOL_MINT, TOKEN_PROGRAM);
    let mut d = 2u32.to_le_bytes().to_vec();
    d.extend_from_slice(&lamports.to_le_bytes());
    [
        Ix { program: SYSTEM_PROGRAM.into(), accounts: vec![m(wallet, true, true), m(&acct, false, true)], data: d },
        Ix { program: TOKEN_PROGRAM.into(), accounts: vec![m(&acct, false, true)], data: vec![17] },
    ]
}

/// Closes the wallet's wrapped SOL account: everything in it comes back as SOL.
pub fn unwrap(wallet: &str) -> Ix {
    Ix { program: TOKEN_PROGRAM.into(), accounts: vec![m(&ata(wallet, SOL_MINT, TOKEN_PROGRAM), false, true), m(wallet, false, true), m(wallet, true, false)], data: vec![9] }
}

/// What a mint's own rules do to amounts.
#[derive(Clone, Debug, PartialEq)]
pub struct MintRules {
    pub decimals: u32,
    /// Shown amount per plain amount: some stock tokens grow this instead of the balance. 1 for nearly all.
    pub shown: f64,
}

/// Reads a mint, or says why BTB does not build with it: tokens that take a fee on every transfer, or that call another
/// program on every transfer, would make the amounts shown wrong or the transaction fail.
pub fn mint_rules(owner: &str, d: &[u8], now: i64) -> Result<MintRules, String> {
    let decimals = *d.get(44).ok_or("This token could not be read.")? as u32;
    let mut out = MintRules { decimals, shown: 1.0 };
    if owner == TOKEN_PROGRAM {
        return Ok(out);
    }
    if owner != TOKEN_2022 {
        return Err("This is not a token on Solana.".into());
    }
    // Extensions follow the base account: at 166, each with a two byte kind, a two byte length and its data.
    let u16_at = |o: usize| d.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let mut at = 166;
    while let (Some(kind), Some(len)) = (u16_at(at), u16_at(at + 2)) {
        let body = d.get(at + 4..at + 4 + len as usize).ok_or("This token could not be read.")?;
        match kind {
            0 => break,
            // Transfer fee: two authorities, the fees held back, then the older and the newer fee (epoch, most, basis points).
            1 => {
                let bps = |o: usize| body.get(o..o + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]));
                if bps(88) > 0 || bps(106) > 0 {
                    return Err("This token takes a fee on every transfer, so the amounts would not be right. BTB does not build with it yet.".into());
                }
            }
            9 => return Err("This token cannot be moved, so it cannot be deposited.".into()),
            // Transfer hook: an authority and the program called on every transfer.
            14 if body.get(32..64).is_some_and(|p| p.iter().any(|x| *x != 0)) => {
                return Err("This token runs its own program on every transfer. BTB does not build with it yet.".into());
            }
            // Shown amount: an authority, the multiplier, when the next one starts, the next one.
            25 => {
                let f = |o: usize| body.get(o..o + 8).map(|b| f64::from_le_bytes(b.try_into().unwrap_or_default()));
                let from = body.get(40..48).map_or(i64::MAX, |b| i64::from_le_bytes(b.try_into().unwrap_or_default()));
                out.shown = if now >= from { f(48) } else { f(32) }.filter(|x| x.is_finite() && *x > 0.0).ok_or("This token could not be read.")?;
            }
            // Pausable: an authority, then whether transfers are stopped now.
            26 if body.get(32) == Some(&1) => return Err("Transfers of this token are paused by its issuer right now.".into()),
            _ => {}
        }
        at += 4 + len as usize;
    }
    Ok(out)
}

/// Accounts with their owner and bytes; `None` means there is no such account. A node that does not answer is an error,
/// never "not there".
pub async fn read(http: &reqwest::Client, keys: &[String]) -> Result<Vec<Option<(String, Vec<u8>)>>, String> {
    let ask = |c: Vec<String>| async move {
        let r = rpc(http, "getMultipleAccounts", json!([c, { "encoding": "base64", "commitment": "confirmed" }])).await;
        if r.is_ok() { return r; }
        // Public nodes refuse a burst: one more try after a breath.
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        rpc(http, "getMultipleAccounts", json!([c, { "encoding": "base64", "commitment": "confirmed" }])).await
    };
    let chunks = futures::future::join_all(keys.chunks(100).map(|c| ask(c.to_vec()))).await;
    let mut out = Vec::with_capacity(keys.len());
    for (c, r) in keys.chunks(100).zip(chunks) {
        let r = r.map_err(|_| BUSY.to_string())?;
        let l = r["value"].as_array().filter(|l| l.len() == c.len()).ok_or(BUSY)?;
        out.extend(l.iter().map(|v| (!v.is_null()).then(|| (v["owner"].as_str().unwrap_or("").to_string(), bytes(v)))));
    }
    Ok(out)
}
const BUSY: &str = "Solana did not answer right now. Try again in a moment.";

/// An address lookup table a project publishes, kept for an hour (at most 50 tables).
pub async fn table(http: &reqwest::Client, addr: &str) -> Vec<String> {
    type Kept = HashMap<String, (std::time::Instant, Vec<String>)>;
    static SEEN: std::sync::LazyLock<std::sync::Mutex<Kept>> = std::sync::LazyLock::new(Default::default);
    if let Some((at, l)) = SEEN.lock().unwrap().get(addr) && at.elapsed().as_secs() < 3600 {
        return l.clone();
    }
    let l = crate::solana::lookup_table(http, addr).await;
    if !l.is_empty() {
        let mut s = SEEN.lock().unwrap();
        if s.len() >= 50 {
            s.clear();
        }
        s.insert(addr.into(), (std::time::Instant::now(), l.clone()));
    }
    l
}

/// The bytes a transaction of this message takes.
pub fn size(msg: &[u8], signers: usize) -> usize {
    1 + 64 * signers + msg.len()
}

/// A message that fits, with the lookup table only when it is needed.
pub async fn message(http: &reqwest::Client, payer: &str, ixs: &[Ix], blockhash: &str, lut: Option<&str>) -> Result<(Vec<u8>, Vec<String>), String> {
    let (msg, signers) = crate::solana::v0_message(payer, ixs, blockhash, None);
    if size(&msg, signers.len()) <= MAX_TX {
        return Ok((msg, signers));
    }
    if let Some(t) = lut {
        let keys = table(http, t).await;
        if !keys.is_empty() {
            let (msg, signers) = crate::solana::v0_message(payer, ixs, blockhash, Some((t, &keys)));
            if size(&msg, signers.len()) <= MAX_TX {
                return Ok((msg, signers));
            }
        }
    }
    Err("This does not fit into one Solana transaction.".into())
}

/// A token account the dry run watches.
pub struct Watch {
    pub mint: String,
    pub symbol: String,
    pub account: String,
    pub unit: f64,
}

/// The dry run, with the change of each watched balance and of SOL (`changes`, whole tokens, less than zero is paid).
pub async fn dry_run(http: &reqwest::Client, tx: &str, wallet: &str, watch: &[Watch]) -> Value {
    dry_run_with(http, tx, wallet, watch, &[]).await.0
}

/// The same, with the bytes each of the `also` accounts would have afterwards (empty when the run failed).
pub async fn dry_run_with(http: &reqwest::Client, tx: &str, wallet: &str, watch: &[Watch], also: &[String]) -> (Value, Vec<Vec<u8>>) {
    let mut addrs: Vec<String> = vec![wallet.to_string()];
    addrs.extend(watch.iter().map(|w| w.account.clone()));
    let old_ones = addrs.clone();
    addrs.extend(also.iter().cloned());
    let before = rpc(http, "getMultipleAccounts", json!([old_ones, { "encoding": "base64", "commitment": "confirmed" }]));
    let run = rpc(http, "simulateTransaction", json!([tx, { "encoding": "base64", "sigVerify": false, "replaceRecentBlockhash": true, "commitment": "confirmed", "accounts": { "encoding": "base64", "addresses": addrs } }]));
    let (before, run) = futures::join!(before, run);
    let v = match run {
        Ok(r) => r["value"].clone(),
        Err(e) => return (json!({ "status": "not_run", "reason": e }), vec![]),
    };
    if !v["err"].is_null() {
        let logs = v["logs"].as_array().cloned().unwrap_or_default();
        let tail: Vec<&Value> = logs.iter().rev().filter(|l| !l.as_str().unwrap_or("").contains("consumed")).take(6).collect();
        return (json!({ "status": "reverted", "error": v["err"], "reason": why(&logs).or_else(|| no_sol(&v["err"])), "logs": tail.into_iter().rev().collect::<Vec<_>>() }), vec![]);
    }
    let mut out = json!({ "status": "passed", "computeUnits": v["unitsConsumed"] });
    if let (Ok(b), Some(a)) = (before, v["accounts"].as_array()) {
        let old = &b["value"];
        let mut changes = Vec::new();
        let sol = |x: &Value| x["lamports"].as_u64().unwrap_or(0) as f64;
        let d = sol(&a[0]) - sol(&old[0]);
        if d != 0.0 {
            changes.push(json!({ "symbol": "SOL", "address": SOL_MINT, "amount": round9(d / 1e9) }));
        }
        for (i, w) in watch.iter().enumerate() {
            let d = held(&a[i + 1]) - held(&old[i + 1]);
            if d != 0.0 {
                changes.push(json!({ "symbol": if w.mint == SOL_MINT { "WSOL" } else { &w.symbol }, "address": w.mint, "amount": round9(d / w.unit) }));
            }
        }
        out["changes"] = json!(changes);
    }
    let after = v["accounts"].as_array().map(|a| a.iter().skip(1 + watch.len()).map(bytes).collect()).unwrap_or_default();
    (out, after)
}

fn round9(x: f64) -> Value {
    crate::pools::num((x * 1e9).round() / 1e9)
}

fn bytes(a: &Value) -> Vec<u8> {
    a["data"][0].as_str().and_then(|x| base64::Engine::decode(&base64::engine::general_purpose::STANDARD, x).ok()).unwrap_or_default()
}

/// The balance in a token account as the node returned it.
fn held(a: &Value) -> f64 {
    bytes(a).get(64..72).map_or(0.0, |b| u64::from_le_bytes(b.try_into().unwrap_or_default()) as f64)
}

/// A wallet that cannot pay the network fee never gets as far as a program.
fn no_sol(err: &Value) -> Option<String> {
    matches!(err.as_str(), Some("AccountNotFound" | "InvalidAccountForFee" | "InsufficientFundsForFee")).then(|| "this wallet has no SOL for the network fee".into())
}

/// The program's own words for a failure, from its log.
fn why(logs: &[Value]) -> Option<String> {
    let l = logs.iter().filter_map(Value::as_str);
    let said = l.clone().rev().find_map(|x| x.split_once("Error Message: ").map(|(_, e)| e.trim_end_matches('.').to_string()));
    said.or_else(|| l.rev().find_map(|x| x.strip_prefix("Program log: Error: ").map(|e| e.trim_end_matches('.').to_string())))
}

/// Completes a build: the link only when the dry run passed and nothing is missing from the wallet.
pub fn finish(mut r: Value, title: &str, wallet: &str, steps: Vec<(String, Value)>, tool: &str) -> Value {
    if r["simulation"]["status"] != "passed" {
        r["signLinkWithheld"] = json!(match r["simulation"]["status"].as_str() {
            Some("reverted") => format!("The dry run failed on Solana, so no sign link was made.{}", r["simulation"]["reason"].as_str().map(|x| format!(" Solana said: {x}.")).unwrap_or_default()),
            Some("skipped") => r["simulation"]["reason"].as_str().unwrap_or("Not enough in the wallet.").to_string(),
            _ => "The dry run could not be made right now, so no sign link was made. Try again in a moment.".into(),
        });
        if let Some(o) = r.as_object_mut() {
            o.remove("transaction");
        }
        return r;
    }
    if r["preview"].is_null() {
        r["preview"] = preview(&r);
    }
    crate::signlink::with_solana_steps(r, title, wallet, steps.into_iter().map(|(label, args)| json!({ "label": label, "to": "", "data": "", "value": "0", "solana": { "tool": tool, "args": args } })).collect())
}

/// What the dry run moved, as the preview every build has. SOL and wrapped SOL are one; a change as small as the network
/// fee is the fee, not a payment.
fn preview(r: &Value) -> Value {
    let sim = &r["simulation"];
    let one = [sim.clone()];
    let runs = sim["transactions"].as_array().map_or(&one[..], |l| &l[..]);
    let mut sum: indexmap::IndexMap<String, (String, f64)> = Default::default();
    for c in runs.iter().flat_map(|x| x["changes"].as_array().into_iter().flatten()) {
        let (at, sym) = (c["address"].as_str().unwrap_or(""), c["symbol"].as_str().unwrap_or("?"));
        sum.entry(at.into()).or_insert((if at == SOL_MINT { "SOL" } else { sym }.into(), 0.0)).1 += c["amount"].as_f64().unwrap_or(0.0);
    }
    // Rent is no part of the payment: it is named on its own line.
    let (paid, back) = (r["rentSol"].as_f64().unwrap_or(0.0), r["rentBackSol"].as_f64().unwrap_or(0.0));
    if let Some(x) = sum.get_mut(SOL_MINT) {
        x.1 += paid - back;
    }
    let rent: Vec<Value> = [("Rent for new accounts", paid), ("Rent you get back", back)].iter().filter(|x| x.1 > 0.0).map(|(k, v)| json!({ "label": k, "value": format!("{} SOL", crate::outcome::short(*v)) })).collect();
    let mut rows: Vec<(String, f64)> = sum.into_values().filter(|(s, a)| a.abs() > if s == "SOL" { 0.0005 } else { 0.0 }).collect();
    rows.sort_by(|a, b| (a.1 > 0.0).cmp(&(b.1 > 0.0)));
    json!({ "changes": rows.iter().map(|(s, a)| {
        let out = *a < 0.0;
        json!({ "label": if out { "You send" } else { "You get" }, "detail": format!("{s} on Solana"), "amount": format!("{}{} {s}", if out { "-" } else { "+" }, crate::outcome::short(a.abs())), "tone": if out { "out" } else { "in" } })
    }).collect::<Vec<_>>(), "rows": rent })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mint(ext: &[(u16, Vec<u8>)]) -> Vec<u8> {
        let mut d = vec![0u8; 166];
        d[44] = 8;
        d[165] = 1;
        for (k, b) in ext {
            d.extend_from_slice(&k.to_le_bytes());
            d.extend_from_slice(&(b.len() as u16).to_le_bytes());
            d.extend_from_slice(b);
        }
        d
    }

    #[test]
    fn token_rules() {
        assert_eq!(mint_rules(TOKEN_PROGRAM, &mint(&[])[..82], 0).unwrap(), MintRules { decimals: 8, shown: 1.0 });
        assert!(mint_rules(SYSTEM_PROGRAM, &mint(&[]), 0).is_err() && mint_rules(TOKEN_PROGRAM, &[0; 10], 0).is_err());
        let mut fee = vec![0u8; 108];
        assert!(mint_rules(TOKEN_2022, &mint(&[(1, fee.clone())]), 0).is_ok());
        fee[106] = 5;
        assert!(mint_rules(TOKEN_2022, &mint(&[(1, fee)]), 0).unwrap_err().contains("fee on every transfer"));
        let mut hook = vec![0u8; 64];
        hook[0] = 1;
        assert!(mint_rules(TOKEN_2022, &mint(&[(14, hook.clone())]), 0).is_ok(), "an authority alone calls nothing");
        hook[40] = 1;
        assert!(mint_rules(TOKEN_2022, &mint(&[(12, vec![0; 32]), (14, hook)]), 0).is_err());
        let mut shown = vec![0u8; 56];
        shown[32..40].copy_from_slice(&1.0f64.to_le_bytes());
        shown[40..48].copy_from_slice(&100i64.to_le_bytes());
        shown[48..56].copy_from_slice(&2.5f64.to_le_bytes());
        let d = mint(&[(25, shown)]);
        assert_eq!((mint_rules(TOKEN_2022, &d, 99).unwrap().shown, mint_rules(TOKEN_2022, &d, 100).unwrap().shown), (1.0, 2.5));
        let mut stop = vec![0u8; 33];
        stop[32] = 1;
        assert!(mint_rules(TOKEN_2022, &mint(&[(26, stop)]), 0).unwrap_err().contains("paused"));
        // Cut short in the middle of an extension.
        let d = mint(&[(25, vec![0; 56])]);
        assert!(mint_rules(TOKEN_2022, &d[..200], 0).is_err());
    }

    #[test]
    fn no_link_without_a_passed_dry_run() {
        for (sim, says) in [(json!({ "status": "reverted", "reason": "Slippage" }), "Slippage"), (json!({ "status": "not_run" }), "could not be made"), (json!({ "status": "skipped", "reason": "Not enough SOL" }), "Not enough SOL")] {
            let r = finish(json!({ "simulation": sim, "transaction": { "data": "x" } }), "t", "w", vec![("a".into(), json!({}))], "build_lend");
            assert!(r["signLink"].is_null() && r["transaction"].is_null() && r["signLinkWithheld"].as_str().unwrap().contains(says), "{r}");
        }
    }

    #[test]
    fn preview_from_the_dry_run() {
        let c = |s: &str, at: &str, a: f64| json!({ "symbol": s, "address": at, "amount": a });
        let p = preview(&json!({ "simulation": { "changes": [c("SOL", SOL_MINT, -1.5), c("WSOL", SOL_MINT, 0.5), c("USDC", "u", 20.0)] } }));
        let l: Vec<&str> = p["changes"].as_array().unwrap().iter().map(|x| x["amount"].as_str().unwrap()).collect();
        assert_eq!(l, ["-1 SOL", "+20 USDC"]);
        // Several transactions are one sum; the network fee alone is no payment.
        let p = preview(&json!({ "simulation": { "transactions": [{ "changes": [c("USDC", "u", 1.0), c("SOL", SOL_MINT, -0.00005)] }, { "changes": [c("USDC", "u", 2.0)] }] } }));
        assert_eq!((p["changes"].as_array().unwrap().len(), p["changes"][0]["amount"].as_str()), (1, Some("+3 USDC")));
        // Rent stands on its own line.
        let p = preview(&json!({ "rentSol": 0.0146, "simulation": { "changes": [c("SOL", SOL_MINT, -0.01463), c("USDC", "u", -100.0)] } }));
        assert_eq!((p["changes"].as_array().unwrap().len(), p["changes"][0]["amount"].as_str(), p["rows"][0]["value"].as_str()), (1, Some("-100 USDC"), Some("0.0146 SOL")));
    }

    #[test]
    fn failure_in_words() {
        let l = vec![json!("Program log: AnchorError occurred. Error Code: X. Error Number: 6004. Error Message: Exceeded bin slippage tolerance."), json!("Program X failed")];
        assert_eq!(why(&l).as_deref(), Some("Exceeded bin slippage tolerance"));
        assert_eq!(why(&[json!("Program log: Error: insufficient funds")]).as_deref(), Some("insufficient funds"));
        assert_eq!(why(&[]), None);
        assert_eq!(network_fee(2, 600_000), 10_000 + 30_000);
    }
}
