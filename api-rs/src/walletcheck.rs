//! "Did this wallet do anything?", asked before a saved answer is used.
//!
//! For each chain: the gas coin (every transaction the wallet sends spends some) and the balances of the tokens the wallet holds (plus the
//! chain's common tokens, so a first USDC arriving is seen too). Wallets asked about within a few milliseconds of
//! each other share one Multicall per chain, so a hundred wallets cost a few requests. It is a single eth_call, not a
//! JSON-RPC batch: many public nodes cap batches at 3 to 50 requests.
//!
//! Token balances are read instead of searching Transfer events: most public nodes refuse that search without a token
//! address (measured 2026-12-22), and balances show tokens leaving as well as arriving.

use crate::launchpads::{calldata, unhex, T};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

const ZERO: &str = "0x0000000000000000000000000000000000000000";
const MULTICALL3: &str = "0xcA11bde05977b3631167028862bE2a173976CA11";
/// How long requests wait for each other before one is sent for all of them.
const GATHER: Duration = Duration::from_millis(40);
/// A chain slower than this is reported as not checked; the others still count.
const ANSWER_WITHIN: Duration = Duration::from_millis(2_800);
const MAX_WALLETS: usize = 25;
const MAX_TOKENS: usize = 500;
const MAX_TOKENS_EACH: usize = 100;
/// A read made this soon after a change may have come from a node that had not seen it yet, so it is made once more.
const SETTLE_MS: i64 = 15_000;
const COMMON: &[&str] = &["USDC", "USDT", "USDT0", "USDC.E", "USDBC", "DAI", "USDS", "USDE", "USDG", "WETH", "WBTC", "CBBTC", "BTCB", "WSTETH", "WEETH", "CBETH", "WBNB", "WPOL", "AERO", "ARB", "OP", "LINK", "UNI", "AAVE", "BTB"];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    /// The block's time: a reading older than the last one comes from a node that is behind.
    pub time: u128,
    pub gas: u128,
    pub tokens: HashMap<String, u128>,
}

/// A token to watch; `position` marks the receipt of a deposit (an aToken, a vault share): when it moves, the deposit did.
#[derive(Clone, Debug, PartialEq)]
pub struct Watch {
    pub address: String,
    pub position: bool,
}

struct Ask {
    wallet: String,
    tokens: Vec<String>,
    tx: tokio::sync::oneshot::Sender<Option<Reading>>,
}

#[derive(Default)]
struct State {
    base: HashMap<(String, i64), Reading>,
    /// When a change was last seen, in ms.
    changed: HashMap<(String, i64), i64>,
    /// The newest reading and when it was asked for (ms): what saved answers get their balances from.
    now: HashMap<(String, i64), (i64, Reading)>,
}

static S: LazyLock<Mutex<State>> = LazyLock::new(Default::default);
static QUEUE: LazyLock<Mutex<HashMap<i64, Vec<Ask>>>> = LazyLock::new(Default::default);

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn outdated(changed: i64, started: i64, now: i64) -> bool {
    started < changed || (started < changed + SETTLE_MS && now >= changed + SETTLE_MS)
}

/// True when the wallet changed on the chain after a read that started at `started` (ms).
pub fn stale(wallet: &str, chain: i64, started: i64) -> bool {
    S.lock().unwrap().changed.get(&(wallet.to_lowercase(), chain)).is_some_and(|c| outdated(*c, started, now_ms()))
}

/// True when a change was seen after `started` (ms), leaving out the second read made to be safe.
pub fn changed_since(wallet: &str, started: i64) -> bool {
    let w = wallet.to_lowercase();
    S.lock().unwrap().changed.iter().any(|((x, _), c)| *x == w && started < *c)
}

/// Starts watching the tokens a read found, from the balances it found.
pub fn seed(wallet: &str, v: &Value) {
    let w = wallet.to_lowercase();
    let mut s = S.lock().unwrap();
    for t in ["tokens", "swappable"].iter().flat_map(|k| v[*k].as_array().into_iter().flatten()) {
        let (Some(c), Some(a), Some(raw)) = (t["chainId"].as_i64(), t["address"].as_str(), raw_units(t)) else { continue };
        if a != "0x0000000000000000000000000000000000000000" && let Some(b) = s.base.get_mut(&(w.clone(), c)) {
            b.tokens.entry(a.to_lowercase()).or_insert(raw);
        }
    }
}

fn raw_units(t: &Value) -> Option<u128> {
    let dec = t["decimals"].as_u64()? as usize;
    let (whole, part) = t["balance"].as_str()?.split_once('.').unwrap_or((t["balance"].as_str()?, ""));
    (part.len() <= dec).then(|| format!("{whole}{part:0<dec$}").parse().ok()).flatten()
}

/// The chains where the wallet changed after a read that started at `started` (ms).
pub fn stale_chains(wallet: &str, started: i64) -> Vec<i64> {
    let (w, now) = (wallet.to_lowercase(), now_ms());
    let mut v: Vec<i64> = S.lock().unwrap().changed.iter().filter(|((x, _), c)| *x == w && outdated(**c, started, now)).map(|((_, c), _)| *c).collect();
    v.sort();
    v
}

/// The balances read after `started` (ms), by chain and token (the gas coin under the zero address), and the seconds
/// since the oldest of them.
pub fn newest(wallet: &str, started: i64) -> (HashMap<(i64, String), u128>, Option<u64>) {
    let w = wallet.to_lowercase();
    let (mut out, mut oldest) = (HashMap::new(), None::<i64>);
    for ((_, c), (at, r)) in S.lock().unwrap().now.iter().filter(|((x, _), (at, _))| *x == w && *at > started) {
        out.insert((*c, ZERO.to_string()), r.gas);
        out.extend(r.tokens.iter().map(|(t, n)| ((*c, t.clone()), *n)));
        oldest = Some(oldest.map_or(*at, |o| o.min(*at)));
    }
    (out, oldest.map(|o| (now_ms() - o).max(0) as u64 / 1000))
}

/// Compares a new reading with the last one: must the chain be read again? None: the node is behind, the reading says
/// nothing. Balances themselves go into the saved answer from `newest`, so what only rose does not need a read:
/// - spending gas means the wallet did something, and a token going down means something took it: read again;
/// - a rise under a hundredth of a percent is a token that grows by itself (measured from the last change, so it adds up);
/// - a bigger rise was received. Only where the wallet has a deposit (`busy`) may it have come out of that.
fn moved(old: &Reading, new: &Reading, position: &dyn Fn(&str) -> bool, busy: bool) -> Option<bool> {
    if new.time < old.time {
        return None;
    }
    if new.gas < old.gas || new.gas > old.gas && busy {
        return Some(true);
    }
    Some(new.tokens.iter().any(|(t, n)| match old.tokens.get(t) {
        None => false,
        // Its first coin of a kind has no row in the saved answer yet.
        Some(0) => *n > 0,
        Some(o) => n < o || n - o > o / 10_000 && (busy || position(t)),
    }))
}

/// Keeps a reading as what the next one is compared with. True when the wallet changed; None when the node was behind.
fn note(wallet: &str, chain: i64, asked: i64, new: Reading, position: &dyn Fn(&str) -> bool, busy: bool) -> Option<bool> {
    let mut s = S.lock().unwrap();
    let k = (wallet.to_string(), chain);
    if s.now.get(&k).is_none_or(|(_, r)| r.time <= new.time) {
        s.now.insert(k.clone(), (asked, new.clone()));
    }
    let Some(old) = s.base.get_mut(&k) else {
        s.base.insert(k, new);
        return Some(false);
    };
    let changed = moved(old, &new, position, busy)?;
    if changed {
        old.tokens.extend(new.tokens);
        old.gas = new.gas;
    } else {
        // Growth is measured from the last change, so many small steps still add up to one. What was received counts from
        // now on, or spending a part of it later would still look like a rise.
        old.gas = new.gas;
        for (t, n) in new.tokens {
            let o = old.tokens.entry(t).or_insert(n);
            if n > *o && n - *o > *o / 10_000 {
                *o = n;
            }
        }
    }
    old.time = new.time;
    if changed {
        s.changed.insert(k, now_ms());
    }
    Some(changed)
}

/// What to watch per chain, from a saved wallet answer of any of the wallet tools.
pub fn watch_list(v: &Value) -> HashMap<i64, Vec<Watch>> {
    let mut out: HashMap<i64, Vec<Watch>> = HashMap::new();
    let mut add = |row: &Value, field: &str, position: bool| {
        let Some(c) = row["chainId"].as_i64().or_else(|| row["chain"].as_str().and_then(crate::lite::token_chain_id)) else { return };
        let list = out.entry(c).or_default();
        let Some(a) = row[field].as_str().map(str::to_lowercase) else { return };
        if a.len() == 42 && a.starts_with("0x") && a != "0x0000000000000000000000000000000000000000" && !list.iter().any(|w| w.address == a) {
            list.push(Watch { address: a, position });
        }
    };
    for root in [v, &v["holdings"]] {
        for g in root["protocols"].as_array().into_iter().flatten() {
            for p in g["positions"].as_array().into_iter().flatten() {
                add(p, "address", true);
            }
        }
        for k in ["positions", "liquidityPools"] {
            for p in root[k].as_array().into_iter().flatten() {
                add(p, "positionManager", false);
            }
        }
        for k in ["tokens", "swappable", "walletTokens"] {
            for t in root[k].as_array().into_iter().flatten() {
                add(t, "address", false);
            }
        }
    }
    out
}

/// The chains where a saved answer shows a deposit or a pool position. None when that answer does not show them all.
pub fn busy_chains(v: &Value) -> Option<BTreeSet<i64>> {
    let h = v.get("holdings")?;
    let deposits = h["protocols"].as_array()?.iter().flat_map(|g| g["positions"].as_array().into_iter().flatten());
    Some(deposits.chain(h["liquidityPools"].as_array()?).filter_map(|r| r["chainId"].as_i64().or_else(|| r["chain"].as_str().and_then(crate::lite::token_chain_id))).collect())
}

/// Reads the wallet on each chain and compares. Returns the chains that did not answer.
pub async fn check(http: &reqwest::Client, wallet: &str, watch: &HashMap<i64, Vec<Watch>>, busy: Option<&BTreeSet<i64>>) -> Vec<i64> {
    let w = wallet.to_lowercase();
    let mut chains: BTreeSet<i64> = crate::tokens::MAIN_CHAINS.iter().copied().collect();
    chains.extend(watch.keys());
    chains.retain(|c| crate::rpcpool::has_chain(*c));
    let empty = Vec::new();
    let reads = futures::future::join_all(chains.into_iter().map(|c| {
        let mine = watch.get(&c).unwrap_or(&empty);
        let mut tokens: Vec<String> = mine.iter().map(|t| t.address.clone()).collect();
        tokens.extend(crate::tokens::listed(c, COMMON));
        if let Some(b) = S.lock().unwrap().base.get(&(w.clone(), c)) {
            tokens.extend(b.tokens.keys().cloned());
        }
        let mut seen = std::collections::HashSet::new();
        tokens.retain(|t| seen.insert(t.clone()));
        tokens.truncate(MAX_TOKENS_EACH);
        let w = w.clone();
        async move {
            let asked = now_ms();
            let ok = match tokio::time::timeout(ANSWER_WITHIN, ask(http, c, w.clone(), tokens)).await.ok().flatten() {
                Some(r) => note(&w, c, asked, r, &|t| mine.iter().any(|x| x.position && x.address == t), busy.is_none_or(|b| b.contains(&c))).is_some(),
                None => false,
            };
            (c, ok)
        }
    }))
    .await;
    reads.into_iter().filter(|(_, ok)| !ok).map(|(c, _)| c).collect()
}

/// One wallet's reading, sent together with every other wallet asked about on the chain at the same moment.
async fn ask(http: &reqwest::Client, chain: i64, wallet: String, tokens: Vec<String>) -> Option<Reading> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let first = {
        let mut q = QUEUE.lock().unwrap();
        let v = q.entry(chain).or_default();
        v.push(Ask { wallet, tokens, tx });
        v.len() == 1
    };
    if first {
        let http = http.clone();
        tokio::spawn(async move {
            tokio::time::sleep(GATHER).await;
            let asks = QUEUE.lock().unwrap().remove(&chain).unwrap_or_default();
            futures::future::join_all(split(asks).into_iter().map(|g| send(&http, chain, g))).await;
        });
    }
    rx.await.ok().flatten()
}

fn split(asks: Vec<Ask>) -> Vec<Vec<Ask>> {
    let mut out: Vec<Vec<Ask>> = Vec::new();
    let mut n = 0;
    for a in asks {
        if out.last().is_none_or(|g| g.len() >= MAX_WALLETS || n + a.tokens.len() > MAX_TOKENS) {
            out.push(Vec::new());
            n = 0;
        }
        n += a.tokens.len();
        out.last_mut().unwrap().push(a);
    }
    out
}

fn body(asks: &[Ask]) -> Value {
    let call = |to: &str, data: String| T::Tup(vec![T::Addr(to.into()), T::Bool(true), T::Bytes(unhex(&data))]);
    let mut calls = vec![call(MULTICALL3, calldata("getCurrentBlockTimestamp()", &[]))];
    for a in asks {
        calls.push(call(MULTICALL3, calldata("getEthBalance(address)", &[T::Addr(a.wallet.clone())])));
        let of = calldata("balanceOf(address)", &[T::Addr(a.wallet.clone())]);
        calls.extend(a.tokens.iter().map(|t| call(t, of.clone())));
    }
    json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_call", "params": [{ "to": MULTICALL3, "data": calldata("aggregate3((address,bool,bytes)[])", &[T::Arr(calls)]) }, "latest"] })
}

fn parse(asks: &[Ask], v: &Value) -> Vec<Option<Reading>> {
    let n = 1 + asks.iter().map(|a| 1 + a.tokens.len()).sum::<usize>();
    let raw = unhex(v["result"].as_str().unwrap_or("0x"));
    // Each result takes more than three words; a shorter answer is cut off or not from Multicall3.
    if raw.len() < 64 + n * 96 {
        return asks.iter().map(|_| None).collect();
    }
    let b = crate::tokens::decode_aggregate3(&raw, n);
    let mut at = 1;
    asks.iter()
        .map(|a| {
            let mine = &b[at..=at + a.tokens.len()];
            at += mine.len();
            (b[0] > 0).then(|| Reading { time: b[0], gas: mine[0], tokens: a.tokens.iter().cloned().zip(mine[1..].iter().copied()).collect() })
        })
        .collect()
}

/// All wallets in one small program that returns only what they hold (held.rs). A token it could not settle is left out of
/// the reading, so it is not compared. None when a wallet has no answer: then the usual way is asked.
async fn short(http: &reqwest::Client, chain: i64, asks: &[Ask]) -> Option<Vec<Option<Reading>>> {
    let q: Vec<(String, Vec<String>)> = asks.iter().map(|a| (a.wallet.clone(), a.tokens.clone())).collect();
    // The whole check has 2.8 seconds, so the usual way keeps its share of them.
    let l = tokio::time::timeout(Duration::from_millis(1_400), crate::held::read(http, chain, &q, None, Duration::from_millis(1_400))).await.ok()??;
    l.into_iter()
        .zip(asks)
        .map(|(r, a)| {
            let whole = r.time > 0 && r.got.iter().filter(|b| b.is_none()).count() * 10 <= r.got.len();
            Some(Some(Reading { time: r.time, gas: r.gas.filter(|_| whole)?, tokens: a.tokens.iter().cloned().zip(r.got).filter_map(|(t, b)| Some((t, b?))).collect() }))
        })
        .collect()
}

async fn send(http: &reqwest::Client, chain: i64, asks: Vec<Ask>) {
    if let Some(l) = short(http, chain, &asks).await {
        for (a, r) in asks.into_iter().zip(l) {
            let _ = a.tx.send(r);
        }
        return;
    }
    let post = |b: Value| async move { crate::rpcpool::post(http, chain, &b, Duration::from_secs(3)).await };
    let answers = match post(body(&asks)).await {
        Ok(v) => parse(&asks, &v),
        // Too big for these nodes: once more in two halves.
        Err(_) if asks.len() > 1 => {
            let (a, b) = asks.split_at(asks.len() / 2);
            let (x, y) = futures::join!(post(body(a)), post(body(b)));
            let half = |g: &[Ask], r: Result<Value, String>| r.map(|v| parse(g, &v)).unwrap_or_else(|_| g.iter().map(|_| None).collect());
            let mut out = half(a, x);
            out.extend(half(b, y));
            out
        }
        Err(_) => asks.iter().map(|_| None).collect(),
    };
    for (a, r) in asks.into_iter().zip(answers) {
        let _ = a.tx.send(r);
    }
}

/// Drops what is remembered about wallets `keep` says no to.
pub fn forget(keep: &dyn Fn(&str) -> bool) {
    let mut s = S.lock().unwrap();
    s.base.retain(|(w, _), _| keep(w));
    s.changed.retain(|(w, _), _| keep(w));
    s.now.retain(|(w, _), _| keep(w));
}

pub fn mem_stats() -> (usize, usize) {
    let s = S.lock().unwrap();
    (s.base.len(), s.base.values().chain(s.now.values().map(|x| &x.1)).map(|r| 160 + r.tokens.len() * 90).sum())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn r(time: u128, gas: u128, t: &[(&str, u128)]) -> Reading {
        Reading { time, gas, tokens: t.iter().map(|(a, n)| (a.to_string(), *n)).collect() }
    }

    #[test]
    fn sees_what_moved() {
        let old = r(10, 5_000, &[("usdc", 1_000_000), ("ausdc", 1_000_000), ("dai", 0)]);
        let m = |new: Reading, busy: bool| moved(&old, &new, &|t| t == "ausdc", busy);
        for busy in [false, true] {
            assert_eq!(m(old.clone(), busy), Some(false));
            assert_eq!(m(r(11, 4_999, &[]), busy), Some(true), "paid gas");
            assert_eq!(m(r(11, 5_000, &[("usdc", 0)]), busy), Some(true), "taken by an approved app");
            assert_eq!(m(r(11, 5_000, &[("usdc", 1_000_001)]), busy), Some(false), "a token that grows by itself, on no list");
            assert_eq!(m(r(11, 5_000, &[("ausdc", 1_000_050)]), busy), Some(false), "interest");
            assert_eq!(m(r(11, 5_000, &[("ausdc", 1_000_500)]), busy), Some(true), "a deposit");
            assert_eq!(m(r(11, 5_000, &[("dai", 7)]), busy), Some(true), "its first DAI has no row yet");
            assert_eq!(m(r(11, 5_000, &[("new", 7)]), busy), Some(false), "first time watched");
            assert_eq!(m(r(9, 4_000, &[]), busy), None, "a node that is behind");
            // Received: the balance alone moves, unless it may have come out of a deposit.
            assert_eq!(m(r(11, 5_000, &[("usdc", 2_000_000)]), busy), Some(busy));
            assert_eq!(m(r(11, 6_000, &[]), busy), Some(busy));
        }
    }

    #[test]
    fn the_newest_balances_are_kept_but_not_older_than_the_read() {
        let w = "0xnewest";
        note(w, 1, 100, r(10, 5, &[("usdc", 7)]), &|_| false, false);
        note(w, 1, 200, r(12, 6, &[("usdc", 9)]), &|_| false, false);
        note(w, 1, 300, r(11, 1, &[("usdc", 1)]), &|_| false, false);
        let (m, age) = newest("0xNewest", 150);
        assert_eq!((m[&(1, "usdc".to_string())], m[&(1, ZERO.to_string())]), (9, 6));
        assert!(age.is_some());
        assert!(newest(w, 200).0.is_empty(), "the read began after it");
    }

    #[test]
    fn spending_what_was_just_received_is_seen() {
        let w = "0xreceived";
        let at = |time: u128, gas: u128, usdc: u128| note(w, 1, 1, r(time, gas, &[("usdc", usdc)]), &|_| false, false);
        assert_eq!(at(10, 5, 1_000), Some(false));
        assert_eq!(at(11, 500, 2_000), Some(false), "received ETH and USDC");
        assert_eq!(at(12, 500, 1_500), Some(true), "an app took some of it");
        assert_eq!(at(13, 900, 1_500), Some(false));
        assert_eq!(at(14, 899, 1_500), Some(true), "paid gas from it");
    }

    #[test]
    fn knows_where_a_wallet_has_deposits() {
        let v = json!({ "holdings": { "protocols": [{ "positions": [{ "chainId": 1 }] }], "liquidityPools": [{ "chain": "base" }] } });
        assert_eq!(busy_chains(&v), Some(BTreeSet::from([1, 8453])));
        assert_eq!(busy_chains(&json!({ "tokens": [] })), None);
    }

    #[test]
    fn balances_back_to_units() {
        assert_eq!(raw_units(&json!({ "decimals": 6, "balance": "12.5" })), Some(12_500_000));
        assert_eq!(raw_units(&json!({ "decimals": 0, "balance": "7" })), Some(7));
        assert_eq!(raw_units(&json!({ "decimals": 18, "balance": "0.000000000000000001" })), Some(1));
    }

    #[test]
    fn a_read_right_after_a_change_is_made_once_more() {
        assert!(outdated(1_000, 999, 1_001));
        assert!(!outdated(1_000, 1_001, 2_000));
        assert!(outdated(1_000, 1_001, 1_000 + SETTLE_MS));
        assert!(!outdated(1_000, 1_000 + SETTLE_MS, 1_000 + SETTLE_MS * 9));
    }

    #[test]
    fn finds_chains_that_hold_only_a_position() {
        let v = json!({ "holdings": { "protocols": [{ "protocol": "Aave V3", "positions": [{ "chainId": 42161, "address": "0x00000000000000000000000000000000000000AA" }] }], "liquidityPools": [{ "chain": "base" }] } });
        let w = watch_list(&v);
        assert_eq!(w[&42161], vec![Watch { address: "0x00000000000000000000000000000000000000aa".into(), position: true }]);
        assert!(w.contains_key(&8453));
    }

    fn asks(n: usize, tokens: usize) -> Vec<Ask> {
        (0..n).map(|i| Ask { wallet: format!("0x{i:040x}"), tokens: (0..tokens).map(|t| format!("0x{:040x}", t + 1)).collect(), tx: tokio::sync::oneshot::channel().0 }).collect()
    }

    #[test]
    fn a_hundred_wallets_share_a_few_requests() {
        assert_eq!(split(asks(100, 20)).len(), 4);
        assert_eq!(split(asks(100, 100)).len(), 20);
    }

    #[test]
    fn a_missing_answer_is_not_a_zero() {
        let a = asks(2, 1);
        assert_eq!(parse(&a, &json!({ "result": "0x" })), vec![None, None]);
        // (bool, bytes)[] of time 9, then gas 5 and token 7, gas 6 and token 8.
        let w = |n: usize| format!("{n:064x}");
        let mut h = format!("0x{}{}", w(32), w(5));
        h.extend((0..5).map(|i| w(160 + i * 128)));
        h.extend([9, 5, 7, 6, 8].map(|n| [w(1), w(64), w(32), w(n)].concat()));
        let t = a[0].tokens[0].clone();
        assert_eq!(parse(&a, &json!({ "result": h })), vec![Some(r(9, 5, &[(&t, 7)])), Some(r(9, 6, &[(&t, 8)]))]);
    }

    /// Real nodes: cargo test live_check -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn live_check() {
        let http = reqwest::Client::new();
        for round in 0..2 {
            let t = Instant::now();
            let before = crate::walletcheck::S.lock().unwrap().base.len();
            let ws: Vec<String> = (0..100).map(|i| format!("0x{:040x}", 0xd8da6bf26964af9d7eed9e03e53415d3u128 + i)).collect();
            let none = HashMap::new();
            let bad = futures::future::join_all(ws.iter().map(|w| check(&http, w, &none, None))).await;
            println!("round {round}: 100 wallets x {} chains in {:?}, unread {:?}, saved {} -> {}", crate::tokens::MAIN_CHAINS.len(), t.elapsed(), bad.iter().flatten().collect::<BTreeSet<_>>(), before, S.lock().unwrap().base.len());
        }
        println!("changed: {}", S.lock().unwrap().changed.len());
    }
}
