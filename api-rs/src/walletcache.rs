//! Wallet reads are the expensive calls (dozens of chains and protocols each). Each wallet is read in full at most
//! once an hour; every answer in between comes from that read at once, with its age.
//!
//! - First time a wallet is seen: the full read starts in the background; if it is not done in a few seconds, the
//!   wallet's token balances answer first (with a note that positions are still loading), and the full read is
//!   ready for the next call.
//! - Older than an hour: the last read answers at once and a new one runs in the background.
//! - Wallets asked about in the last week are kept fresh in the background, hourly; others are not read at all.
//! - fresh: true asks for a read sooner than hourly: that is the paid fast refresh.

use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

pub const TOOLS: &[&str] = &["wallet_overview", "wallet_portfolio", "wallet_positions", "wallet_tokens", "wallet_pnl"];
const FREE_EVERY: Duration = Duration::from_secs(3600);
/// Within 2 minutes of the last read or clean on-chain check, serve from RAM with 0 RPC calls.
const HOT_TTL: Duration = Duration::from_secs(120);
const KEEP_WARM_FOR: Duration = Duration::from_secs(7 * 24 * 3600);
const FIRST_WAIT: Duration = Duration::from_secs(8);
const TRANSFER_TOPIC: &str = "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";

#[derive(Clone, Debug)]
struct ChainFp {
    nonce: String,
    balance: String,
    block: u64,
}

struct Entry {
    at: Instant,
    checked_at: Instant,
    utc: chrono::DateTime<chrono::Utc>,
    value: Value,
}

#[derive(Default)]
struct State {
    done: HashMap<String, Entry>,
    running: HashSet<String>,
    probing: HashSet<String>,
    /// (wallet_lower, chain_id) -> last seen (nonce, native_balance, block)
    fp: HashMap<(String, i64), ChainFp>,
    /// key -> (tool, args, last asked)
    seen: HashMap<String, (String, Map<String, Value>, Instant)>,
}

static S: LazyLock<Mutex<State>> = LazyLock::new(Default::default);
static NOTIFY: LazyLock<tokio::sync::Notify> = LazyLock::new(tokio::sync::Notify::new);

fn key(tool: &str, args: &Map<String, Value>) -> String {
    let mut a: Vec<(String, String)> = args.iter().filter(|(k, _)| k.as_str() != "fresh").map(|(k, v)| (k.clone(), v.to_string().to_lowercase())).collect();
    a.sort();
    format!("{tool}|{}", a.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&"))
}

fn mins(d: Duration) -> u64 {
    d.as_secs() / 60
}

fn annotate(mut v: Value, e_at: Instant, utc: chrono::DateTime<chrono::Utc>, refreshing: bool, fresh_asked: bool) -> Value {
    let age = e_at.elapsed();
    let next = FREE_EVERY.saturating_sub(age);
    let mut note = format!("Read {} minute(s) ago. Wallets are read in full once an hour for free", mins(age));
    if refreshing {
        note.push_str("; a new read is running now, ask again in a minute for it");
    } else {
        note.push_str(&format!("; the next free read is in {} minute(s)", mins(next).max(1)));
    }
    note.push('.');
    if fresh_asked && !refreshing {
        note.push_str(" A refresh sooner than hourly is the paid fast refresh, which is not switched on yet; this is the latest free read.");
    }
    if let Some(m) = v.as_object_mut() {
        m.insert("dataAge".into(), json!({ "asOf": utc.to_rfc3339(), "ageMinutes": mins(age), "nextFreeRefreshMinutes": if refreshing { 0 } else { mins(next).max(1) }, "note": note }));
    }
    v
}

/// Runs the read now and stores it (one at a time per key).
fn start(app: crate::App, tool: String, args: Map<String, Value>, k: String) {
    {
        let mut s = S.lock().unwrap();
        if !s.running.insert(k.clone()) {
            return;
        }
    }
    tokio::spawn(async move {
        let r = crate::run_tool_now(&app, &tool, &args).await;
        {
            let mut s = S.lock().unwrap();
            s.running.remove(&k);
            if let Ok(v) = r {
                if s.done.len() > 20_000 {
                    s.done.retain(|_, e| e.at.elapsed() < FREE_EVERY * 2);
                }
                let now = Instant::now();
                s.done.insert(k, Entry { at: now, checked_at: now, utc: chrono::Utc::now(), value: v });
            }
        }
        NOTIFY.notify_waiters();
    });
}

fn wallet_of(args: &Map<String, Value>) -> Option<String> {
    args.get("wallet")
        .or_else(|| args.get("address"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_lowercase())
        .filter(|s| s.len() == 42 && s.starts_with("0x"))
}

fn active_chains_of(v: &Value) -> Vec<i64> {
    let mut out = Vec::new();
    let mut push = |id: i64| {
        if id > 0 && crate::rpcpool::has_chain(id) && !out.contains(&id) {
            out.push(id);
        }
    };
    for arr_key in ["tokens", "positions", "swappable", "protocols"] {
        for item in v[arr_key].as_array().into_iter().flatten() {
            if let Some(id) = item["chainId"].as_i64() {
                push(id);
            } else if let Some(ch) = item["chain"].as_str().and_then(crate::lite::token_chain_id) {
                push(ch);
            }
        }
    }
    if out.is_empty() {
        out.extend([8453, 1, 42161]);
    }
    out.truncate(5);
    out
}

/// Lightweight on-chain fingerprint check on a wallet's active chains (1 small RPC batch + incoming Transfer logs).
/// If anything changed (outgoing swap/lend/LP, incoming ETH, or incoming ERC-20/aToken transfer), refreshes immediately;
/// otherwise keeps serving the cached portfolio with 0 heavy scans.
fn probe_changes(app: crate::App, wallet: String, chains: Vec<i64>, tool: String, clean: Map<String, Value>, k: String) {
    {
        let mut s = S.lock().unwrap();
        if s.running.contains(&k) || !s.probing.insert(k.clone()) {
            return;
        }
        if let Some(e) = s.done.get_mut(&k) {
            e.checked_at = Instant::now();
        }
    }
    tokio::spawn(async move {
        let topic2 = format!("0x000000000000000000000000{}", &wallet[2..]);
        let mut changed_chains: Vec<i64> = Vec::new();
        for cid in chains {
            let prev = S.lock().unwrap().fp.get(&(wallet.clone(), cid)).cloned();
            let batch = json!([
                { "jsonrpc": "2.0", "id": 1, "method": "eth_getTransactionCount", "params": [&wallet, "latest"] },
                { "jsonrpc": "2.0", "id": 2, "method": "eth_getBalance", "params": [&wallet, "latest"] },
                { "jsonrpc": "2.0", "id": 3, "method": "eth_blockNumber", "params": [] }
            ]);
            let Ok(v) = crate::rpcpool::post(&app.http, cid, &batch, Duration::from_secs(6)).await else { continue };
            let Some(arr) = v.as_array() else { continue };
            let res = |id: u64| arr.iter().find(|x| x["id"] == id).and_then(|x| x["result"].as_str()).map(String::from);
            let (Some(nonce), Some(balance), Some(blk_hex)) = (res(1), res(2), res(3)) else { continue };
            let block = u64::from_str_radix(blk_hex.trim_start_matches("0x"), 16).unwrap_or(0);
            let mut chain_changed = false;
            if let Some(ref p) = prev {
                if p.nonce != nonce || p.balance != balance {
                    chain_changed = true;
                } else if block > p.block && block - p.block <= 2000 {
                    let logs_req = json!({
                        "jsonrpc": "2.0", "id": 1, "method": "eth_getLogs",
                        "params": [{
                            "fromBlock": format!("0x{:x}", p.block + 1),
                            "toBlock": format!("0x{:x}", block),
                            "topics": [TRANSFER_TOPIC, Value::Null, &topic2]
                        }]
                    });
                    if let Ok(lv) = crate::rpcpool::post(&app.http, cid, &logs_req, Duration::from_secs(6)).await
                        && lv["result"].as_array().is_some_and(|a| !a.is_empty())
                    {
                        chain_changed = true;
                    }
                }
            }
            S.lock().unwrap().fp.insert((wallet.clone(), cid), ChainFp { nonce, balance, block });
            if chain_changed {
                changed_chains.push(cid);
            }
        }
        S.lock().unwrap().probing.remove(&k);
        if changed_chains.is_empty() {
            return;
        }
        // Surgical single-chain refresh: if only 1 chain changed, re-scan ONLY that chain and splice it into the cached entry.
        if changed_chains.len() == 1
            && !clean.contains_key("chain")
            && matches!(tool.as_str(), "wallet_tokens" | "wallet_positions" | "wallet_portfolio")
        {
            let cid = changed_chains[0];
            let mut one = clean.clone();
            one.insert("chain".into(), json!(cid.to_string()));
            if let Ok(fresh_one) = crate::run_tool_now(&app, &tool, &one).await {
                let mut s = S.lock().unwrap();
                if let Some(entry) = s.done.get_mut(&k) {
                    splice_chain(&mut entry.value, &fresh_one, cid);
                    let now = Instant::now();
                    entry.at = now;
                    entry.checked_at = now;
                    entry.utc = chrono::Utc::now();
                    return;
                }
            }
        }
        start(app, tool, clean, k);
    });
}

/// Replaces only the rows for `cid` inside a multi-chain cached response (`tokens`, `positions`, `protocols`).
fn splice_chain(cached: &mut Value, fresh_one: &Value, cid: i64) {
    let is_cid = |item: &Value| {
        item["chainId"].as_i64() == Some(cid)
            || item["chain"].as_str().and_then(crate::lite::token_chain_id) == Some(cid)
    };
    for arr_key in ["tokens", "positions", "protocols"] {
        if let (Some(dst), Some(src)) = (
            cached.get_mut(arr_key).and_then(|v| v.as_array_mut()),
            fresh_one.get(arr_key).and_then(|v| v.as_array()),
        ) {
            dst.retain(|x| !is_cid(x));
            dst.extend(src.iter().cloned());
        }
    }
    if let Some(toks) = cached["tokens"].as_array() {
        let sum: f64 = toks.iter().filter_map(|t| t["usd"].as_f64()).sum();
        if cached.get("totalUsd").is_some() {
            cached["totalUsd"] = json!((sum * 100.0).round() / 100.0);
        }
    }
}

pub async fn get(app: &crate::App, tool: &str, args: &Map<String, Value>) -> Result<Value, crate::tools::ToolError> {
    let k = key(tool, args);
    let fresh = args.get("fresh").and_then(|v| v.as_bool()).unwrap_or(false);
    let mut clean = args.clone();
    clean.remove("fresh");
    let cached = {
        let mut s = S.lock().unwrap();
        s.seen.insert(k.clone(), (tool.to_string(), clean.clone(), Instant::now()));
        s.done.get(&k).map(|e| (e.at, e.checked_at, e.utc, e.value.clone()))
    };
    if let Some((at, checked_at, utc, v)) = cached {
        let stale = at.elapsed() >= FREE_EVERY;
        if stale {
            start(app.clone(), tool.to_string(), clean, k.clone());
        } else if checked_at.elapsed() >= HOT_TTL
            && let Some(w) = wallet_of(&clean)
        {
            probe_changes(app.clone(), w, active_chains_of(&v), tool.to_string(), clean, k.clone());
        }
        return Ok(annotate(v, at, utc, stale, fresh));
    }
    // Never read: start the full read and wait a little for it.
    start(app.clone(), tool.to_string(), clean.clone(), k.clone());
    let deadline = Instant::now() + if tool == "wallet_tokens" { Duration::from_secs(40) } else { FIRST_WAIT };
    // The quick read is not kept warm on its own: only what was asked for is.
    // Balances first, in parallel, for a quick first answer (EVM wallets).
    let wallet = clean.get("wallet").and_then(|w| w.as_str()).unwrap_or("").to_string();
    let quick_key = if tool != "wallet_tokens" && wallet.starts_with("0x") {
        let mut qa = Map::new();
        qa.insert("wallet".into(), json!(wallet));
        qa.insert("_mainChains".into(), json!(true));
        let qk = key("wallet_tokens", &qa);
        start(app.clone(), "wallet_tokens".into(), qa, qk.clone());
        Some(qk)
    } else {
        None
    };
    loop {
        let notified = NOTIFY.notified();
        let (ready, running) = {
            let s = S.lock().unwrap();
            (s.done.get(&k).map(|e| (e.value.clone(), e.at, e.utc)), s.running.contains(&k))
        };
        if let Some((v, at, utc)) = ready {
            return Ok(annotate(v, at, utc, false, false));
        }
        if !running {
            break; // it failed: run it here to return its error
        }
        let now = Instant::now();
        if now >= deadline {
            // Still reading positions: answer with balances if they are in.
            let quick = {
                let s = S.lock().unwrap();
                quick_key.as_ref().and_then(|q| s.done.get(q)).map(|e| e.value.clone())
            };
            if let Some(mut v) = quick {
                v["loading"] = json!(format!("This wallet is being read in full for the first time (all chains and protocols). These are its token balances; ask again in about 30 seconds for {tool} with positions, lending and fees."));
                return Ok(v);
            }
            let hard = deadline + Duration::from_secs(30);
            if tool != "wallet_tokens" && now < hard {
                let _ = tokio::time::timeout(hard.saturating_duration_since(now).min(Duration::from_secs(2)), notified).await;
                continue;
            }
            return Ok(json!({ "wallet": wallet, "loading": format!("This wallet is being read for the first time across every chain. Ask again in about 30 seconds for {tool}.") }));
        }
        let _ = tokio::time::timeout(deadline.saturating_duration_since(now), notified).await;
    }
    crate::run_tool_now(app, tool, &clean).await
}

/// After a wallet transacts: its cached reads count as old, so the next look answers at once and starts a fresh read.
pub fn mark_stale(wallet: &str) {
    let w = wallet.to_lowercase();
    let mut s = S.lock().unwrap();
    for (k, e) in s.done.iter_mut() {
        if k.contains(&w) {
            if let Some(old) = Instant::now().checked_sub(FREE_EVERY + Duration::from_secs(1)) {
                e.at = old;
            }
        }
    }
}

/// What the cache has for a read right now.
pub enum Peek {
    /// The full read (possibly an hour old; a newer one is started in the background when it is).
    Ready(Value),
    /// Only the token balances are in so far (the full read is running).
    Partial(Value),
    /// Nothing yet; the reads have been started.
    Loading,
}

/// Like `get` but never waits: for pages that answer at once and fill in as the reads finish.
pub fn peek(app: &crate::App, tool: &str, args: &Map<String, Value>) -> Peek {
    let k = key(tool, args);
    let mut clean = args.clone();
    clean.remove("fresh");
    let cached = {
        let mut s = S.lock().unwrap();
        s.seen.insert(k.clone(), (tool.to_string(), clean.clone(), Instant::now()));
        s.done.get(&k).map(|e| (e.at, e.utc, e.value.clone()))
    };
    if let Some((at, utc, v)) = cached {
        let stale = at.elapsed() >= FREE_EVERY;
        if stale {
            start(app.clone(), tool.to_string(), clean, k);
        }
        return Peek::Ready(annotate(v, at, utc, stale, false));
    }
    start(app.clone(), tool.to_string(), clean.clone(), k);
    let wallet = clean.get("wallet").and_then(|w| w.as_str()).unwrap_or("").to_string();
    if tool != "wallet_tokens" && wallet.starts_with("0x") {
        let mut qa = Map::new();
        qa.insert("wallet".into(), json!(wallet));
        qa.insert("_mainChains".into(), json!(true));
        let qk = key("wallet_tokens", &qa);
        let quick = S.lock().unwrap().done.get(&qk).map(|e| e.value.clone());
        match quick {
            Some(v) => return Peek::Partial(v),
            None => start(app.clone(), "wallet_tokens".into(), qa, qk),
        }
    }
    Peek::Loading
}

/// Keeps wallets asked about in the last week fresh, hourly, in the background.
pub fn keep_warm(app: crate::App) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(300)).await;
            let due: Vec<(String, String, Map<String, Value>)> = {
                let mut s = S.lock().unwrap();
                s.seen.retain(|_, (_, _, at)| at.elapsed() < KEEP_WARM_FOR);
                s.seen
                    .iter()
                    .filter(|(k, _)| s.done.get(*k).is_none_or(|e| e.at.elapsed() >= FREE_EVERY) && !s.running.contains(*k))
                    .map(|(k, (t, a, _))| (k.clone(), t.clone(), a.clone()))
                    .take(20)
                    .collect()
            };
            for (k, t, a) in due {
                start(app.clone(), t, a, k);
                tokio::time::sleep(Duration::from_secs(3)).await; // spread the reads out
            }
        }
    });
}

/// For /health: the stored wallet answers (full JSON trees), and the wallets kept warm.
pub fn mem_stats() -> Vec<(&'static str, Value)> {
    let s = S.lock().unwrap();
    let done: usize = s.done.iter().map(|(k, e)| k.capacity() + std::mem::size_of::<Entry>() + crate::memreport::value_bytes(&e.value)).sum();
    let seen: usize = s.seen.iter().map(|(k, (t, a, _))| k.capacity() + t.capacity() + crate::memreport::map_bytes(a) + 64).sum();
    vec![
        ("walletAnswers", crate::memreport::line(s.done.len(), done)),
        ("walletsKeptWarm", crate::memreport::line(s.seen.len(), seen)),
        ("walletFingerprints", crate::memreport::line(s.fp.len(), s.fp.len() * 160)),
    ]
}
