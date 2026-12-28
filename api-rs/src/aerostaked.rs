//! staked_yield: what a position staked in an Aero gauge really earned over the last 30 days, measured on the chain.
//!
//! Since 2026-10-22 AERO reaches a gauge second by second: LeafVoter keeps one growing total per gauge
//! (projectedCumulativeRewardShare), cut at a cap the DEX moves every few minutes. There is no weekly reward rate, no
//! periodFinish. A concentrated pool shares that total among the staked liquidity at the price of the moment
//! (rewardGrowthGlobalX128), a V2 gauge among all staked LP tokens (rewardPerTokenStored). Both are only brought up to
//! date when somebody interacts, so the part since then is added here, the way the gauge's own earned() does it.
//!
//! Every hour of the last 30 days is read once (price, staked liquidity, the counters), many pools and many past blocks
//! per request, then only the new hours are added. A price range earned the growth of the hours the price was inside it;
//! for the standard ranges the pool's own tick counters give the exact figure, equal to earned() of real positions.
//! AERO is valued at its price of each hour, tokens through the same pools at the same block.
//!
//! The old Slipstream gauges (Aerodrome on Base, Velodrome on OP Mainnet) stopped paying on 2026-10-22 and earned nothing
//! since. Old V2 pools say nothing about their gauge themselves, so they are answered as not measured.
//!
//! In memory and on disk (persist.rs, one file per chain): at most 500 pools with 780 hours of 28 bytes, about 11 MB.

use crate::onecall::asm;
use crate::pools::{num, round2, Pool};
use crate::tools::{bad, opt_num, opt_str, ToolError};
use alloy_primitives::U256;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

/// The same address on every chain Aero runs on.
const VOTER: &str = "0x382409fad8503fbcdbb27a4211551fa03e884078";
const AERO: &str = "0x3f5bf3edac59d650d8fdf9657a71f2f904a3a4ee";
const OLD_GAUGES_END: i64 = 1_792_627_200;
const HOUR: i64 = 3600;
const DAYS: f64 = 30.0;
/// Hours kept: 30 days and a little more, so the start of the last exact reading stays.
const KEEP: usize = 780;
/// A gauge that paid less than this in 30 days is not followed.
const LEAST_AERO: f64 = 100.0;
/// Pools per program: an answer may have 24,576 bytes.
const TOGETHER: usize = 50;
const LOOK: usize = 192;
const FULL: f64 = 887_272.0;
/// An hourly figure is not given when more of it than this cannot be placed for certain. Chosen on 63
/// exact ranges, then checked on 121 others: of the 69 below it the worst was 12.2% off, above it up to 17 times too high.
const UNSURE: f64 = 0.2;

struct Net {
    chain: i64,
    /// Dollar coins every other price is taken from.
    usd: &'static [&'static str],
    /// Free nodes that keep 30 days of old state, and how many past calls each takes at once (tried 2026-12-25).
    nodes: &'static [(&'static str, usize)],
    most: usize,
}

/// Not Robinhood Chain: its one free node with old state answered 210 of 721 questions on 2026-12-25.
const NETS: &[Net] = &[
    Net { chain: 8453, usd: &["0x833589fcd6edb6e08f4c7c32d4f71b54bda02913"], nodes: &[("https://base-rpc.publicnode.com", 24), ("https://base-mainnet.public.blastapi.io", 10), ("https://base.api.pocket.network", 10)], most: 200 },
    Net { chain: 1, usd: &["0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48"], nodes: &[("https://ethereum-public.nodies.app", 10), ("https://eth.backrun.io", 10), ("https://eth.drpc.org", 3)], most: 60 },
    Net { chain: 10, usd: &["0x0b2c639c533813f4aa9d7837caf62653d097ff85"], nodes: &[("https://op.api.pocket.network", 10), ("https://optimism.rpc.sentio.xyz", 3)], most: 40 },
    Net { chain: 42161, usd: &["0xaf88d065e77c8cc2239327c5edb3a432268e5831"], nodes: &[("https://arbitrum-one-public.nodies.app", 10), ("https://arbitrum-one.public.blastapi.io", 10)], most: 60 },
    Net { chain: 57073, usd: &["0xe343167631d89b6ffc58b88d6b7fb0228795491d"], nodes: &[("https://rpc-gel.inkonchain.com", 10), ("https://ink-rpc.publicnode.com", 10), ("https://rpc-qnd.inkonchain.com", 10)], most: 40 },
    Net { chain: 5042, usd: &["0x3600000000000000000000000000000000000000"], nodes: &[("https://rpc.mainnet.arc.io", 10), ("https://arc.drpc.org", 10)], most: 20 },
];

fn net(chain: i64) -> Option<&'static Net> {
    NETS.iter().find(|n| n.chain == chain)
}

// ---- what is kept ----

/// Series of a pool, one number per hour. For a V2 pool A and B are the reserves behind one LP token; for a
/// concentrated one the root of the price and the liquidity in use. G, F0 and F1 grew since the last hour that was
/// read, per unit of liquidity; E is what the gauge got, in AERO.
const A: usize = 0;
const B: usize = 1;
const G: usize = 2;
const S: usize = 3;
const F0: usize = 4;
const F1: usize = 5;
const E: usize = 6;

#[derive(Clone, Serialize, Deserialize)]
struct Kept {
    gauge: String,
    v2: bool,
    stable: bool,
    spacing: i64,
    tokens: [String; 2],
    decimals: [i32; 2],
    symbols: [String; 2],
    #[serde(with = "packed")]
    v: [Vec<f32>; 7],
    /// The counters at the last hour that was read.
    last: Option<[U256; 4]>,
    exact: Vec<Exact>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Chain {
    blocks: Vec<u64>,
    times: Vec<i64>,
    pools: HashMap<String, Kept>,
    /// When the list of gauges was last read.
    listed: i64,
}

/// What a range earned per unit of liquidity between two blocks, from the pool's tick counters.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Exact {
    width: f64,
    b0: u64,
    b1: u64,
    lo: i64,
    hi: i64,
    aero: f64,
    f0: f64,
    f1: f64,
    /// Seconds in range.
    inside: f64,
}

/// f32 lists as base64: a tenth of the time and a third of the size of numbers written out.
mod packed {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    pub fn serialize<Z: Serializer>(v: &[Vec<f32>; 7], s: Z) -> Result<Z::Ok, Z::Error> {
        v.each_ref().map(|l| STANDARD.encode(l.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>())).serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[Vec<f32>; 7], D::Error> {
        let mut out: [Vec<f32>; 7] = Default::default();
        for (o, t) in out.iter_mut().zip(<[String; 7]>::deserialize(d)?) {
            *o = STANDARD.decode(t).map_err(serde::de::Error::custom)?.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        }
        Ok(out)
    }
}

/// A chain's hours with the dollar price of every token in them.
struct Seen {
    c: Chain,
    usd: HashMap<String, Vec<f32>>,
    aero: Vec<f32>,
}

static STATE: LazyLock<Mutex<HashMap<i64, Arc<Seen>>>> = LazyLock::new(Default::default);

/// For /health: the hours kept per pool, and the dollar prices beside them.
pub fn mem_stats() -> serde_json::Value {
    let g = STATE.lock().unwrap();
    let floats = |l: &Vec<f32>| l.capacity() * 4 + 24;
    let bytes: usize = g.values().map(|s| {
        s.c.pools.values().map(|k| 500 + k.v.iter().map(floats).sum::<usize>() + k.exact.capacity() * std::mem::size_of::<Exact>()).sum::<usize>()
            + s.usd.values().map(|l| 90 + floats(l)).sum::<usize>() + floats(&s.aero) + (s.c.blocks.capacity() + s.c.times.capacity()) * 8
    }).sum();
    crate::memreport::line(g.values().map(|s| s.c.pools.len()).sum(), bytes)
}

fn seen(chain: i64) -> Option<Arc<Seen>> {
    STATE.lock().unwrap().get(&chain).cloned()
}

/// Puts a chain's hours in use. Other chains take the price of AERO from Base, so Base goes first.
fn publish(net: &Net, c: Chain) {
    let usd = dollars(net, &c);
    let aero = if net.chain == 8453 {
        usd.get(AERO).cloned().unwrap_or_else(|| vec![f32::NAN; c.times.len()])
    } else {
        let base = seen(8453);
        c.times.iter().map(|t| base.as_ref().and_then(|b| at_time(&b.c.times, &b.aero, *t)).unwrap_or(f32::NAN)).collect()
    };
    STATE.lock().unwrap().insert(net.chain, Arc::new(Seen { c, usd, aero }));
}

/// The value nearest a time, at most two hours away.
fn at_time(times: &[i64], v: &[f32], t: i64) -> Option<f32> {
    let i = times.partition_point(|x| *x < t);
    let near = [i.checked_sub(1), Some(i)].into_iter().flatten().filter(|j| *j < times.len()).min_by_key(|j| (times[*j] - t).abs())?;
    ((times[near] - t).abs() <= 2 * HOUR).then(|| v[near]).filter(|x| x.is_finite())
}

// ---- reading the past ----

fn sel(sig: &str) -> String {
    format!("0x{}", crate::launchpads::selector(sig))
}
fn unhex(h: &str) -> Vec<u8> {
    crate::launchpads::unhex(h)
}
fn hex(b: &[u8]) -> String {
    alloy_primitives::hex::encode(b)
}
fn word(b: &[u8], i: usize) -> Option<U256> {
    b.get(i * 32..i * 32 + 32).map(U256::from_be_slice)
}
fn address(w: U256) -> String {
    format!("0x{}", hex(&w.to_be_bytes::<32>()[12..]))
}
fn signed(x: i64) -> U256 {
    if x < 0 { U256::MAX - U256::from((-x - 1) as u64) } else { U256::from(x as u64) }
}
fn tick24(w: U256) -> i64 {
    let t = (w & U256::from(0xff_ffffu64)).to::<i64>();
    if t >> 23 == 1 { t - (1 << 24) } else { t }
}

/// One program that asks each pool and its gauge everything an hour needs. Sent as code without an address, which every
/// node takes. Six words per pool. Concentrated: mark, tick and price; staked liquidity and block time; the reward
/// counter brought up to date; the two fee counters; what the gauge got in all, and the liquidity in use. V2: mark and
/// time; the reserves; LP tokens in all and staked; the reward counter; the two fee counters packed; what the gauge got.
fn look_code(pools: &[(String, String)], v2: bool) -> Vec<u8> {
    let (n, base) = (pools.len(), 0x400);
    let out = base + 64 * n;
    let (pool, gauge) = ("0x320 MLOAD", "0x340 MLOAD");
    let ask = |sig: &str, to: &str, at: usize, words: usize, arg: &str| {
        let (put, len) = if arg.is_empty() { (String::new(), 4) } else { (format!("{arg} 4 MSTORE"), 36) };
        format!("{} 0xe0 SHL 0 MSTORE {put} {} {at} {len} 0 {to} 600000 STATICCALL {} RETURNDATASIZE GT AND", sel(sig), 32 * words, 32 * words - 1)
    };
    let (asks, put) = if v2 {
        (
            vec![
                ask("getReserves()", pool, 0x40, 2, ""), ask("totalSupply()", pool, 0x80, 1, ""), ask("totalSupply()", gauge, 0xa0, 1, ""), ask("projectedRewardPerToken()", gauge, 0xc0, 1, ""),
                ask("index0()", pool, 0xe0, 1, ""), ask("index1()", pool, 0x100, 1, ""), ask("projectedCumulativeRewardShare(address)", VOTER, 0x140, 1, gauge),
            ],
            "184 SHL TIMESTAMP OR 0x360 MLOAD MSTORE 0x40 MLOAD 128 SHL 0x60 MLOAD OR 0x360 MLOAD 32 ADD MSTORE 0x80 MLOAD 128 SHL 0xa0 MLOAD OR 0x360 MLOAD 64 ADD MSTORE
             0xc0 MLOAD 0x360 MLOAD 96 ADD MSTORE 0xe0 MLOAD 128 SHL 0x100 MLOAD OR 0x360 MLOAD 128 ADD MSTORE 0x140 MLOAD 0x360 MLOAD 160 ADD MSTORE",
        )
    } else {
        (
            vec![
                ask("slot0()", pool, 0x40, 2, ""), ask("liquidity()", pool, 0x80, 1, ""), ask("stakedLiquidity()", pool, 0xa0, 1, ""), ask("rewardGrowthGlobalX128()", pool, 0xc0, 1, ""),
                ask("feeGrowthGlobal0X128()", pool, 0xe0, 1, ""), ask("feeGrowthGlobal1X128()", pool, 0x100, 1, ""), ask("lastCumulativeRewardShare()", gauge, 0x120, 1, ""),
                ask("projectedCumulativeRewardShare(address)", VOTER, 0x140, 1, gauge),
            ],
            "184 SHL 0x40 MLOAD OR 0x60 MLOAD 0xffffff AND 160 SHL OR 0x360 MLOAD MSTORE 0xa0 MLOAD 128 SHL TIMESTAMP OR 0x360 MLOAD 32 ADD MSTORE
             0xa0 MLOAD ISZERO @none JUMPI 0x140 MLOAD 0x120 MLOAD LT ISZERO @none JUMPI
               0xa0 MLOAD 0x120 MLOAD 0x140 MLOAD SUB 128 SHL DIV 0xc0 MLOAD ADD 0xc0 MSTORE
             none: 0xc0 MLOAD 0x360 MLOAD 64 ADD MSTORE 0xe0 MLOAD 0x360 MLOAD 96 ADD MSTORE 0x100 MLOAD 0x360 MLOAD 128 ADD MSTORE
             0x140 MLOAD 128 SHL 0x80 MLOAD OR 0x360 MLOAD 160 ADD MSTORE",
        )
    };
    let asks = asks.iter().enumerate().map(|(i, a)| if i == 0 { a.clone() } else { format!("{a} AND") }).collect::<Vec<_>>().join(" ");
    let mut code = asm(&format!(
        "{} @END {base} CODECOPY {out} 0x360 MSTORE 0
        pool: DUP1 0x300 MSTORE 64 MUL {base} ADD DUP1 MLOAD 0x320 MSTORE 32 ADD MLOAD 0x340 MSTORE
        {asks} {put} 0x360 MLOAD {LOOK} ADD 0x360 MSTORE
        0x300 MLOAD 1 ADD DUP1 {n} GT @pool JUMPI {out} 0x360 MLOAD SUB {out} RETURN",
        64 * n
    ));
    for a in pools.iter().flat_map(|(p, g)| [p, g]) {
        code.extend([0u8; 12]);
        code.extend(unhex(a));
    }
    code
}

/// A pool and its gauge at one moment.
#[derive(Clone, Debug)]
struct Look {
    at: i64,
    a: f64,
    b: f64,
    staked: f64,
    /// Reward counter, two fee counters, all AERO the gauge ever got.
    c: [U256; 4],
}

fn look_of(b: &[u8], v2: bool) -> Option<Look> {
    let w = |i| word(b, i);
    let split = |x: U256| (x >> 128, x & U256::from(u128::MAX));
    if b.len() != LOOK || (w(0)? >> 184) != U256::from(1) {
        return None;
    }
    if v2 {
        let ((r0, r1), (all, staked), (f0, f1)) = (split(w(1)?), split(w(2)?), split(w(4)?));
        let all = f64::from(all);
        return (all > 0.0).then(|| Look { at: (w(0).unwrap() & U256::from(u64::MAX)).to::<i64>(), a: f64::from(r0) / all, b: f64::from(r1) / all, staked: f64::from(staked), c: [w(3).unwrap(), f0, f1, w(5).unwrap()] });
    }
    let ((staked, at), (all, used)) = (split(w(1)?), split(w(5)?));
    let root = f64::from(w(0)? & ((U256::from(1) << 160) - U256::from(1))) / 2f64.powi(96);
    (root > 0.0).then(|| Look { at: at.to::<i64>(), a: root, b: f64::from(used), staked: f64::from(staked), c: [w(2).unwrap(), w(3).unwrap(), w(4).unwrap(), all] })
}

type Node = (&'static str, usize);

/// Programs at past blocks, a few per request. At most two requests run at a time per reading; an answer that is missing
/// after every node was asked twice (a single node six times, some say too many now and then) is None.
async fn ask(http: &reqwest::Client, nodes: &[Node], calls: &[(Arc<String>, u64)]) -> Vec<Option<Vec<u8>>> {
    use futures::StreamExt;
    let Some(size) = nodes.first().map(|n| n.1) else { return vec![None; calls.len()] };
    let part = |i: usize, part: Vec<(Arc<String>, u64)>| async move {
        let mut out: Vec<Option<Vec<u8>>> = vec![None; part.len()];
        for turn in 0..(nodes.len() * 2).max(6) {
            let (url, takes) = nodes[(i + turn) % nodes.len()];
            let left: Vec<usize> = (0..part.len()).filter(|j| out[*j].is_none()).collect();
            if left.is_empty() {
                break;
            }
            if turn > 0 {
                tokio::time::sleep(Duration::from_millis(400 * turn as u64)).await;
            }
            for some in left.chunks(takes) {
                let body: Vec<Value> = some.iter().map(|j| json!({ "jsonrpc": "2.0", "id": j, "method": "eth_call", "params": [{ "data": part[*j].0.as_str() }, format!("0x{:x}", part[*j].1)] })).collect();
                let Ok(r) = http.post(url).json(&body).timeout(Duration::from_secs(25)).send().await else { break };
                // Some nodes answer a list of one question without the list.
                let l = match r.json::<Value>().await {
                    Ok(Value::Array(l)) => l,
                    Ok(one @ Value::Object(_)) => vec![one],
                    _ => break,
                };
                for x in &l {
                    if let (Some(j), Some(h)) = (x["id"].as_u64(), x["result"].as_str().filter(|h| h.len() > 2)) && let Some(o) = out.get_mut(j as usize) {
                        *o = Some(unhex(h));
                    }
                }
            }
        }
        out
    };
    let parts: Vec<futures::future::BoxFuture<'_, Vec<Option<Vec<u8>>>>> = calls.chunks(size).enumerate().map(|(i, c)| Box::pin(part(i, c.to_vec())) as _).collect();
    futures::stream::iter(parts).buffered(2).collect::<Vec<_>>().await.into_iter().flatten().collect()
}

fn sent(code: &[u8]) -> Arc<String> {
    Arc::new(format!("0x{}", hex(code)))
}

/// Looks of some pools of one kind at some blocks: per block, per pool.
async fn looks(http: &reqwest::Client, nodes: &[Node], pools: &[(String, String)], v2: bool, blocks: &[u64]) -> Vec<Vec<Option<Look>>> {
    let mut out: Vec<Vec<Option<Look>>> = vec![Vec::with_capacity(pools.len()); blocks.len()];
    for some in pools.chunks(TOGETHER) {
        let code = sent(&look_code(some, v2));
        let calls: Vec<_> = blocks.iter().map(|b| (Arc::clone(&code), *b)).collect();
        for (o, b) in out.iter_mut().zip(ask(http, nodes, &calls).await) {
            let b = b.filter(|b| b.len() == LOOK * some.len()).unwrap_or_default();
            o.extend((0..some.len()).map(|i| look_of(b.get(i * LOOK..(i + 1) * LOOK)?, v2)));
        }
    }
    out
}

/// The time of blocks, as the nodes see it when they run something there.
async fn clock(http: &reqwest::Client, nodes: &[Node], blocks: &[u64]) -> Vec<Option<i64>> {
    let code = sent(&asm("TIMESTAMP 0 MSTORE 32 0 RETURN"));
    let calls: Vec<_> = blocks.iter().map(|b| (Arc::clone(&code), *b)).collect();
    ask(http, nodes, &calls).await.into_iter().map(|b| word(&b?, 0)?.try_into().ok()).collect()
}

/// The block nearest a time between known (block, time) points, by the pace between them.
fn block_at(points: &[(u64, i64)], t: i64) -> u64 {
    let i = points.partition_point(|p| p.1 < t).clamp(1, points.len() - 1);
    let (a, b) = (points[i - 1], points[i]);
    (a.0 as f64 + (t - a.1) as f64 * (b.0 - a.0) as f64 / (b.1 - a.1).max(1) as f64).round().max(1.0) as u64
}

/// The nodes that show this chain's state of `from` right now, and points in time to find blocks by. A node is trusted
/// when it gives the right time for an old block; the pace of blocks is measured, never assumed.
async fn ready(http: &reqwest::Client, net: &Net, from: i64) -> Result<(Vec<Node>, Vec<(u64, i64)>), String> {
    let head = |b: Option<u64>| async move {
        let tag = b.map(|b| format!("0x{b:x}")).unwrap_or_else(|| "latest".into());
        let v = crate::rpcpool::post(http, net.chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getBlockByNumber", "params": [tag, false] }), Duration::from_secs(8)).await.ok()?;
        let n = |k: &str| i64::from_str_radix(v["result"][k].as_str()?.trim_start_matches("0x"), 16).ok();
        Some((n("number")? as u64, n("timestamp")?))
    };
    let silent = || "the chain did not answer".to_string();
    let top = head(None).await.ok_or_else(silent)?;
    // A little behind the newest block: another node may not have it yet.
    let near = head(Some(top.0.saturating_sub(5000))).await.ok_or_else(silent)?;
    let mut points = vec![near, top];
    let mut nodes: Vec<Node> = net.nodes.to_vec();
    for _ in 0..6 {
        let b = block_at(&points, from).min(near.0);
        let times = futures::future::join_all(nodes.iter().map(|n| { let one = [*n]; async move { clock(http, &one, &[b]).await[0] } })).await;
        // The time most nodes give; one that answers from another block falls out.
        let Some(t) = times.iter().flatten().copied().max_by_key(|t| (times.iter().flatten().filter(|x| *x == t).count(), *t)) else { return Err("no free node keeps its old state just now".into()) };
        nodes = nodes.into_iter().zip(&times).filter(|(_, x)| **x == Some(t)).map(|x| x.0).collect();
        if points.iter().all(|p| p.0 != b) {
            points.push((b, t));
            points.sort();
        }
        if (t - from).abs() < 600 {
            break;
        }
    }
    let days = (top.1 - points[0].1) / 86_400;
    if days > 1 {
        let blocks: Vec<u64> = (1..days).map(|d| block_at(&points, points[0].1 + d * 86_400)).collect();
        let times = clock(http, &nodes, &blocks).await;
        points.extend(blocks.into_iter().zip(times).filter_map(|(b, t)| Some((b, t?))));
        points.sort();
        points.dedup_by_key(|p| p.0);
    }
    Ok((nodes, points))
}

/// Many small questions at one past block: contract, function, arguments, words wanted. None for one that failed.
async fn past_calls(http: &reqwest::Client, nodes: &[Node], calls: &[(String, &str, Vec<U256>, usize)], block: u64) -> Vec<Option<Vec<U256>>> {
    let mut parts: Vec<&[(String, &str, Vec<U256>, usize)]> = vec![];
    let (mut from, mut words) = (0, 0);
    for (i, c) in calls.iter().enumerate() {
        if i - from >= 250 || words + c.3 + 1 > 700 {
            parts.push(&calls[from..i]);
            (from, words) = (i, 0);
        }
        words += c.3 + 1;
    }
    parts.push(&calls[from..]);
    let codes: Vec<(Arc<String>, u64)> = parts.iter().map(|p| (sent(&calls_code(p)), block)).collect();
    let mut out = Vec::with_capacity(calls.len());
    for (p, b) in parts.iter().zip(ask(http, nodes, &codes).await) {
        let b = b.unwrap_or_default();
        let mut o = 0;
        for c in p.iter() {
            let ok = word(&b, o) == Some(U256::from(1));
            out.push(if ok { (1..=c.3).map(|i| word(&b, o + i)).collect() } else { None });
            o += c.3 + 1;
        }
    }
    out
}

fn calls_code(calls: &[(String, &str, Vec<U256>, usize)]) -> Vec<u8> {
    let mut at = 0x400;
    let mut s = String::new();
    for (to, sig, args, words) in calls {
        s += &format!("{} 0xe0 SHL 0 MSTORE ", sel(sig));
        args.iter().enumerate().for_each(|(i, a)| s += &format!("0x{a:x} {} MSTORE ", 4 + 32 * i));
        s += &format!("{} {} {} 0 {to} 300000 STATICCALL {} RETURNDATASIZE GT AND {at} MSTORE ", 32 * words, at + 32, 4 + 32 * args.len(), 32 * words - 1);
        at += 32 * (words + 1);
    }
    asm(&format!("{s} {} 0x400 RETURN", at - 0x400))
}

// ---- the exact figure of a range ----

/// Ticks `pct` each way around a price; 100 and more is the full range.
fn around(root: f64, pct: f64) -> (f64, f64) {
    if pct >= 100.0 {
        return (-FULL, FULL);
    }
    let t = |r: f64| (root * root * r).ln() / 1.0001f64.ln();
    (t(1.0 - pct / 100.0).max(-FULL), t(1.0 + pct / 100.0).min(FULL))
}

/// Growth between two ticks out of a counter and the two outside values.
fn within(all: U256, lo_out: U256, hi_out: U256, tick: i64, lo: i64, hi: i64) -> U256 {
    let below = if tick >= lo { lo_out } else { all.wrapping_sub(lo_out) };
    let above = if tick < hi { hi_out } else { all.wrapping_sub(hi_out) };
    all.wrapping_sub(below).wrapping_sub(above)
}

/// One pool to read exactly: address, gauge, tick spacing, root of the price at the start, half widths in %.
type Wish = (String, String, i64, f64, Vec<f64>);

/// Reads what the wanted ranges earned from the ticks themselves. An edge is moved to the nearest tick somebody used at
/// the start and at the end, at most a tenth of the range's width away; a range without such ticks is left out and
/// measured hour by hour instead.
async fn exact(http: &reqwest::Client, nodes: &[Node], wishes: &[Wish], (b0, t0): (u64, i64), (b1, t1): (u64, i64)) -> Vec<Vec<Exact>> {
    let mut out: Vec<Vec<Exact>> = vec![vec![]; wishes.len()];
    // Which ticks were in use around each edge.
    let mut edges: Vec<(usize, f64, f64, f64)> = vec![];
    let mut maps: HashMap<(usize, i64), Vec<i64>> = HashMap::new();
    for (i, w) in wishes.iter().enumerate() {
        let here = around(w.3, 0.0).0;
        for pct in w.4.iter().filter(|p| **p < 100.0) {
            let (lo, hi) = around(w.3, *pct);
            for e in [lo, hi] {
                let slack = ((e - here).abs() * 0.1).max(w.2 as f64 / 2.0 + 0.5);
                edges.push((i, *pct, e, slack));
                let of = |t: f64| ((t / w.2 as f64).floor() as i64) >> 8;
                (of(e - slack)..=of(e + slack)).take(8).for_each(|x| { maps.entry((i, x)).or_default(); });
            }
        }
    }
    let keys: Vec<(usize, i64)> = maps.keys().copied().collect();
    let calls: Vec<_> = keys.iter().map(|(i, x)| (wishes[*i].0.clone(), "tickBitmap(int16)", vec![signed(*x)], 1)).collect();
    // In use at the start and still at the end.
    let (then, now) = (past_calls(http, nodes, &calls, b0).await, past_calls(http, nodes, &calls, b1).await);
    for (k, (a, b)) in keys.iter().zip(then.into_iter().zip(now)) {
        let bits = a.zip(b).map(|(a, b)| a[0] & b[0]).unwrap_or_default();
        maps.insert(*k, (0..256).filter(|b| bits.bit(*b)).map(|b| (k.1 * 256 + b as i64) * wishes[k.0].2).collect());
    }
    let near = |(i, _, e, slack): &(usize, f64, f64, f64)| maps.iter().filter(|(k, _)| k.0 == *i).flat_map(|(_, l)| l).copied().filter(|t| (*t as f64 - e).abs() <= *slack).min_by(|a, b| (*a as f64 - e).abs().total_cmp(&(*b as f64 - e).abs()));
    let ranges: Vec<(usize, f64, i64, i64)> = edges.chunks(2).filter_map(|e| Some((e[0].0, e[0].1, near(&e[0])?, near(&e[1])?))).filter(|r| r.2 < r.3).collect();
    let ask: Vec<(&str, &str, i64, i64)> = ranges.iter().map(|r| (wishes[r.0].0.as_str(), wishes[r.0].1.as_str(), r.2, r.3)).collect();
    for (r, e) in ranges.iter().zip(growth(http, nodes, &ask, (b0, t0), (b1, t1)).await) {
        out[r.0].extend(e.map(|e| Exact { width: r.1, ..e }));
    }
    out
}

/// What ranges (pool, gauge, lower and upper tick) earned per unit of liquidity between two blocks, from the counters
/// the pool keeps at the ticks. None where a tick was not in use at both moments or something was not answered.
async fn growth(http: &reqwest::Client, nodes: &[Node], ranges: &[(&str, &str, i64, i64)], (b0, t0): (u64, i64), (b1, t1): (u64, i64)) -> Vec<Option<Exact>> {
    if ranges.is_empty() {
        return vec![];
    }
    let mut pools: Vec<(&str, &str)> = ranges.iter().map(|r| (r.0, r.1)).collect();
    pools.sort();
    pools.dedup();
    let mut calls = vec![];
    for (p, g) in &pools {
        for (to, sig, words) in [(p, "slot0()", 2), (p, "rewardGrowthGlobalX128()", 1), (p, "stakedLiquidity()", 1), (p, "feeGrowthGlobal0X128()", 1), (p, "feeGrowthGlobal1X128()", 1), (g, "lastCumulativeRewardShare()", 1)] {
            calls.push((to.to_string(), sig, vec![], words));
        }
        calls.push((VOTER.into(), "projectedCumulativeRewardShare(address)", vec![U256::from_be_slice(&unhex(g))], 1));
    }
    for r in ranges {
        [r.2, r.3].iter().for_each(|t| calls.push((r.0.to_string(), "ticks(int24)", vec![signed(*t)], 10)));
    }
    let (then, now) = (past_calls(http, nodes, &calls, b0).await, past_calls(http, nodes, &calls, b1).await);
    // Rewards, fees and seconds inside a range at one of the two moments.
    let count = |r: &[Option<Vec<U256>>], n: usize, t: i64| -> Option<[U256; 4]> {
        let (pool, _, lo, hi) = ranges[n];
        let p = 7 * pools.iter().position(|x| x.0 == pool)?;
        let one = |j: usize| r[p + j].as_ref().map(|w| w[0]);
        let tick = tick24(r[p].as_ref()?[1]);
        let (mut reward, staked, had, has) = (one(1)?, one(2)?, one(5)?, one(6)?);
        if !staked.is_zero() && has > had {
            reward = reward.wrapping_add(((has - had) << 128) / staked);
        }
        let (l, h) = (r[7 * pools.len() + 2 * n].as_ref()?, r[7 * pools.len() + 2 * n + 1].as_ref()?);
        if l[9] != U256::from(1) || h[9] != U256::from(1) {
            return None;
        }
        let of = |all: U256, k: usize| within(all, l[k], h[k], tick, lo, hi);
        Some([of(reward, 5), of(one(3)?, 3), of(one(4)?, 4), of(U256::from(t as u64), 8)])
    };
    (0..ranges.len())
        .map(|n| {
            let (a, b) = (count(&then, n, t0)?, count(&now, n, t1)?);
            let grew = |k: usize| Some(b[k].wrapping_sub(a[k])).filter(|d| *d < U256::MAX >> 1).map(|d| f64::from(d) / 2f64.powi(128));
            // Seconds are kept in 32 bits.
            let inside = (b[3].wrapping_sub(a[3]) & U256::from(u32::MAX)).to::<u64>() as f64;
            let whole = (t1 - t0) as f64;
            (inside <= whole + 120.0).then_some(Exact { width: 0.0, b0, b1, lo: ranges[n].2, hi: ranges[n].3, aero: grew(0)?, f0: grew(1)?, f1: grew(2)?, inside: inside.min(whole) })
        })
        .collect()
}

// ---- counting ----

impl Kept {
    /// token1 per token0 in whole tokens, at one hour.
    fn price(&self, i: usize) -> f64 {
        let (a, b) = (f64::from(self.v[A][i]), f64::from(self.v[B][i]));
        let whole = 10f64.powi(self.decimals[0] - self.decimals[1]);
        if !self.v2 {
            return a * a * whole;
        }
        if !self.stable {
            return b / a * whole;
        }
        // x3y + y3x: the slope of the curve at the reserves.
        let (x, y) = (a / 10f64.powi(self.decimals[0]), b / 10f64.powi(self.decimals[1]));
        (3.0 * x * x * y + y * y * y) / (x * x * x + 3.0 * x * y * y)
    }

    /// How much stands behind the price, in whole token1: which pool to take a price from.
    fn depth(&self, i: usize) -> f64 {
        let (a, b) = (f64::from(self.v[A][i]), f64::from(self.v[B][i]));
        let raw = if self.v2 { b * f64::from(self.v[S][i]) } else { a * b };
        raw / 10f64.powi(self.decimals[1])
    }

    fn valid(&self, i: usize) -> bool {
        self.v[A].get(i).is_some_and(|x| x.is_finite())
    }

    fn add(&mut self, l: Option<&Look>) {
        let Some(l) = l else {
            self.v.iter_mut().for_each(|v| v.push(f32::NAN));
            return;
        };
        let unit = if self.v2 { 1e18 } else { 2f64.powi(128) };
        let grew = |k: usize| self.last.as_ref().map(|o| l.c[k].wrapping_sub(o[k])).filter(|d| *d < U256::MAX >> 1).map_or(0.0, f64::from);
        let row = [l.a, l.b, grew(0) / unit, l.staked, grew(1) / unit, grew(2) / unit, grew(3) / 1e18];
        self.v.iter_mut().zip(row).for_each(|(v, x)| v.push(x as f32));
        self.last = Some(l.c);
    }

    /// Smallest units of the two tokens behind one unit of liquidity between two ticks, at one hour.
    fn holds(&self, i: usize, lo: f64, hi: f64) -> (f64, f64) {
        if self.v2 {
            return (f64::from(self.v[A][i]), f64::from(self.v[B][i]));
        }
        let root = |t: f64| 1.0001f64.powf(t / 2.0);
        let (a, b) = (root(lo), root(hi));
        let s = f64::from(self.v[A][i]).clamp(a, b);
        (1.0 / s - 1.0 / b, s - a)
    }

    fn tick(&self, i: usize) -> f64 {
        2.0 * f64::from(self.v[A][i]).ln() / 1.0001f64.ln()
    }
}

/// The dollar price of every token at every hour. Starts at the dollar coin and goes from the deepest pool to the next,
/// so a price never comes from a thin pool when a deep one has it.
fn dollars(net: &Net, c: &Chain) -> HashMap<String, Vec<f32>> {
    let n = c.times.len();
    let mut usd: HashMap<String, Vec<f32>> = net.usd.iter().map(|t| (t.to_string(), vec![1.0; n])).collect();
    // Each pool at its last hour that was read.
    let mut left: Vec<(&Kept, usize)> = c.pools.values().filter_map(|k| Some((k, (0..n).rev().find(|i| k.valid(*i))?))).collect();
    loop {
        let best = left
            .iter()
            .enumerate()
            .filter_map(|(j, (k, i))| {
                let one = match (usd.get(&k.tokens[0]), usd.get(&k.tokens[1])) {
                    (None, Some(p)) => f64::from(p[*i]),
                    (Some(p), None) => f64::from(p[*i]) / k.price(*i),
                    _ => return None,
                };
                Some((j, k.depth(*i) * one)).filter(|x| x.1.is_finite())
            })
            .max_by(|a, b| a.1.total_cmp(&b.1));
        let Some((j, _)) = best else { return usd };
        let (k, _) = left.swap_remove(j);
        let first = usd.contains_key(&k.tokens[0]);
        let known = &usd[&k.tokens[usize::from(!first)]];
        let mut before = f32::NAN;
        let line: Vec<f32> = (0..n)
            .map(|i| {
                if k.valid(i) && known[i].is_finite() {
                    let p = f64::from(known[i]);
                    let v = (if first { p / k.price(i) } else { p * k.price(i) }) as f32;
                    if v.is_finite() && v > 0.0 {
                        before = v;
                    }
                }
                before
            })
            .collect();
        usd.insert(k.tokens[usize::from(first)].clone(), line);
    }
}

#[derive(Default, Debug)]
struct Run {
    aero: f64,
    usd: f64,
    f0: f64,
    f1: f64,
    /// Seconds in range.
    inside: f64,
    /// Part of `aero` that hourly readings cannot place for certain.
    unsure: f64,
}

/// The part of the way between two ticks that lies in a range.
fn part(a: f64, b: f64, lo: f64, hi: f64) -> f64 {
    if a == b {
        return if a >= lo && a < hi { 1.0 } else { 0.0 };
    }
    ((a.max(b).min(hi) - a.min(b).max(lo)) / (a - b).abs()).max(0.0)
}

/// What one unit of liquidity between two ticks earned between two hours. Within an hour the price is taken to have
/// moved straight from one reading to the next. `mine`: liquidity that joins the stakers and takes its share of the same
/// rewards.
fn walk(s: &Seen, k: &Kept, (i0, i1): (usize, usize), lo: f64, hi: f64, mine: f64) -> Run {
    let mut r = Run::default();
    let mut from = i0;
    for i in i0 + 1..=i1 {
        if !k.valid(i) {
            continue;
        }
        let share = if k.v2 { 1.0 } else { part(k.tick(from), k.tick(i), lo, hi) };
        if share > 0.0 {
            let grew = f64::from(k.v[G][i]) / 1e18;
            // Stakers the hour's AERO was really shared among: what the gauge got over what each unit got. It sees the
            // minutes when hardly anybody was staked at the price, which pay a little stake very well and a big one not.
            let others = (f64::from(k.v[S][from] + k.v[S][i]) / 2.0).min(if grew > 0.0 { f64::from(k.v[E][i]) / grew } else { f64::MAX });
            let aero = grew * share * if mine > 0.0 { others / (others + mine) } else { 1.0 };
            let price = f64::from(s.aero[i]);
            // More growth than the stake seen at the hour's ends explains came while few were staked, maybe out of the
            // range when an edge is within 10% (1,000 ticks; such spikes were seen); and in an hour the price crossed an edge the reward may lie on either side of it.
            let seen = (f64::from(k.v[S][from]) + f64::from(k.v[S][i])) / 2.0;
            let plain = if seen > 0.0 { (f64::from(k.v[E][i]) / seen).min(grew) } else { 0.0 };
            let (a, b) = if k.v2 { (0.0, 0.0) } else { (k.tick(from), k.tick(i)) };
            let near = !k.v2 && ((lo > -FULL && a.min(b) - lo < 1000.0) || (hi < FULL && hi - a.max(b) < 1000.0));
            r.unsure += if near { (grew - plain) * share } else { 0.0 } + plain * share.min(1.0 - share);
            r.aero += aero;
            r.usd += aero * price;
            r.f0 += f64::from(k.v[F0][i]) * share;
            r.f1 += f64::from(k.v[F1][i]) * share;
            r.inside += share * (s.c.times[i] - s.c.times[from]) as f64;
        }
        from = i;
    }
    r
}

/// Dollars for the smallest unit of each token at one hour. One known side is enough: the pool's price gives the other.
fn units(s: &Seen, k: &Kept, i: usize) -> Option<(f64, f64)> {
    let of = |j: usize| s.usd.get(&k.tokens[j]).map(|v| f64::from(v[i])).filter(|x| x.is_finite() && *x > 0.0);
    let p = k.price(i);
    let (a, b) = match (of(0), of(1)) {
        (_, Some(b)) => (b * p, b),
        (Some(a), None) => (a, a / p),
        _ => return None,
    };
    Some((a / 10f64.powi(k.decimals[0]), b / 10f64.powi(k.decimals[1])))
}

/// The hours of a pool inside the asked days: the first and last that were read, at least a day apart.
fn window(s: &Seen, k: &Kept, days: f64) -> Option<(usize, usize)> {
    let n = s.c.times.len();
    let i1 = (0..n).rev().find(|i| k.valid(*i))?;
    let start = s.c.times[i1] - (days * 86_400.0) as i64 - HOUR / 2;
    let i0 = (0..i1).find(|i| s.c.times[*i] >= start && k.valid(*i))?;
    // At least nine of ten hours read, and no long gap taken for a quiet time.
    let read = (i0..=i1).filter(|i| k.valid(*i)).count();
    let whole = (s.c.times[i1] - s.c.times[i0]) / HOUR + 1;
    (whole >= 24 && read as i64 * 10 >= whole * 9).then_some((i0, i1))
}

/// Half widths to show: 5, 10 and 30% each way, much narrower where the price hardly moved, and always the full range.
fn widths(k: &Kept, (i0, i1): (usize, usize)) -> Vec<f64> {
    if k.v2 {
        return vec![100.0];
    }
    let (mut lo, mut hi) = (f64::MAX, 0f64);
    for i in (i0..=i1).filter(|i| k.valid(*i)) {
        let p = k.price(i);
        (lo, hi) = (lo.min(p), hi.max(p));
    }
    if hi / lo < 1.01 { vec![0.1, 0.5, 2.0, 100.0] } else if hi / lo < 1.03 { vec![0.5, 1.0, 5.0, 100.0] } else { vec![5.0, 10.0, 30.0, 100.0] }
}

/// The exact reading of a range when it can be believed: a tick that was given up and used again in between starts
/// counting anew, its seconds too, and those can be checked against the hours.
fn believed<'a>(k: &'a Kept, s: &Seen, w: (usize, usize), width: f64) -> Option<(&'a Exact, Run)> {
    let e = k.exact.iter().find(|e| e.width == width && e.b0 == s.c.blocks[w.0] && e.b1 == s.c.blocks[w.1])?;
    let (r, all) = (walk(s, k, w, e.lo as f64, e.hi as f64, 0.0), walk(s, k, w, -FULL, FULL, 0.0));
    ((e.inside - r.inside).abs() <= 0.02 * all.inside && e.aero <= all.aero * 1.001e18).then_some((e, r))
}

/// $1,000 got less than this part of what the first dollar did: the gauge was almost empty, and no yearly rate says what
/// a person would have earned (one new pool came to 52 trillion percent).
const THIN: f64 = 0.8;

fn thin(first_dollar: f64, thousand: f64) -> bool {
    thousand < THIN * first_dollar
}

/// Which paid more over the period, AERO or the trading fees: "same" when they are closer than the figures are sure to
/// be (5% for exact ones, 12.5% for hourly ones, whose worst error seen was 12.2%). Null: not certain.
fn better(staked: &Value, fees: &Value, exact: bool) -> Value {
    let (Some(a), Some(f)) = (staked.as_f64(), fees.as_f64()) else { return Value::Null };
    let near = if exact { 0.05 } else { 0.125 };
    json!(if (a - f).abs() <= near * a.max(f) { "same" } else if a > f { "stake" } else { "dont_stake" })
}

/// The answer for a pool, from its narrowest range with a figure.
fn answer_of(ranges: &[Value]) -> Value {
    match ranges.iter().find(|r| !r["better"].is_null()) {
        Some(r) => json!({ "range": r["range"], "better": r["better"], "stakedAprPct": r["aprPct"], "aprLowPct": r["aprLowPct"], "aprHighPct": r["aprHighPct"], "feeAprPct": r["unstakedFeeAprPct"], "dayAprPct": r["dayAprPct"] }),
        None => Value::Null,
    }
}

/// One range of one pool over the hours, for an amount: the fields the pool pages use for fee ranges, for staking.
fn figure(s: &Seen, k: &Kept, w: (usize, usize), width: f64, amount: f64) -> Option<Value> {
    let (t0, t1) = (s.c.times[w.0], s.c.times[w.1]);
    let days = (t1 - t0) as f64 / 86_400.0;
    let sure = believed(k, s, w, width);
    let (mut lo, mut hi) = match &sure {
        Some((e, _)) => (e.lo as f64, e.hi as f64),
        None => around(f64::from(k.v[A][w.0]), width),
    };
    if sure.is_none() && width < 100.0 {
        // Positions can only begin and end on the pool's grid.
        let step = k.spacing.max(1) as f64;
        (lo, hi) = ((lo / step).round() * step, (hi / step).round() * step);
        let here = k.tick(w.0);
        (lo, hi) = (lo.min((here / step).floor() * step), hi.max((here / step).floor() * step + step));
    }
    let ((x0, y0), (x1, y1)) = (k.holds(w.0, lo, hi), k.holds(w.1, lo, hi));
    let ((u0, u1), (v0, v1)) = (units(s, k, w.0)?, units(s, k, w.1)?);
    let (open, hold, end) = (x0 * u0 + y0 * u1, x0 * v0 + y0 * v1, x1 * v0 + y1 * v1);
    if !(open > 0.0 && hold > 0.0) {
        return None;
    }
    let mine = amount / open;
    let (mut one, mut own) = (walk(s, k, w, lo, hi, 0.0), walk(s, k, w, lo, hi, mine));
    // No price of AERO for an hour that paid: no figure, rather than one that is too low.
    if !one.usd.is_finite() {
        return None;
    }
    let one_hourly = one.usd;
    if let Some((e, seen)) = &sure {
        for r in [&mut one, &mut own] {
            (r.aero, r.usd) = if seen.aero > 0.0 { let more = e.aero / 1e18 / seen.aero; (r.aero * more, r.usd * more) } else { (e.aero / 1e18, e.aero / 1e18 * f64::from(s.aero[w.1])) };
            (r.f0, r.f1, r.inside) = (e.f0, e.f1, e.inside);
        }
    }
    // One hour with hardly anybody staked can hold half of a month's growth: no figure when it may lie outside.
    let guess = !full_range(width) && sure.is_none() && one.unsure > UNSURE * one.aero;
    let year = |paid: f64| num(round2(paid / hold / days * 36_500.0));
    let fees = one.f0 * v0 + one.f1 * v1;
    let full = full_range(width);
    let away = |t: f64| num(round2((1.0001f64.powf(t - k.tick(w.0)) - 1.0) * 100.0));
    let mut v = json!({
        "range": if full { "full range".to_string() } else { format!("±{width}%") },
        "lowPct": if full { Value::Null } else { away(lo) }, "highPct": if full { Value::Null } else { away(hi) },
        "aprPct": year(one.usd), "netPct": num(round2((end + one.usd - hold) / hold * 100.0)),
        "inRangePct": num((one.inside / (t1 - t0) as f64 * 1000.0).round() / 10.0),
        "unstakedFeeAprPct": year(fees),
        "forAmount": { "usd": num(amount), "aprPct": year(own.usd), "aero": num(round2(own.aero * mine)), "earnedUsd": num(round2(own.usd * mine)) },
        "days": num((days * 10.0).round() / 10.0), "measured": true, "exact": full || sure.is_some(),
    });
    if guess {
        ["aprPct", "netPct", "unstakedFeeAprPct", "forAmount"].iter().for_each(|f| v[*f] = Value::Null);
        v["measured"] = json!(false);
        v["why"] = json!("The price jumped near the edge of this range in hours that paid a lot, so hourly readings cannot say how much of it this range got.");
    }
    let thousand = if amount == 1000.0 { own.usd } else { walk(s, k, w, lo, hi, 1000.0 / open).usd * if one_hourly > 0.0 { one.usd / one_hourly } else { 1.0 } };
    if !guess && thin(one.usd, thousand) {
        ["aprPct", "netPct", "unstakedFeeAprPct"].iter().for_each(|f| v[*f] = Value::Null);
        v["measured"] = json!(false);
        v["why"] = json!("Hardly anybody was staked here for a part of the time, so the first dollar got far more than $1,000 would have. forAmount says what your amount would have got.");
    }
    v["better"] = better(&v["aprPct"], &v["unstakedFeeAprPct"], v["exact"] == true);
    Some(v)
}

fn full_range(width: f64) -> bool {
    width >= 100.0
}

/// Openings that are averaged, and the hours between two. The hour a position was opened decides where its range lies:
/// one hour later gave 109% in place of 95% for the same pool.
const STARTS: usize = 8;
const APART: usize = 6;

/// The hours at which the averaged positions are opened: the window's own start first.
fn openings(s: &Seen, k: &Kept, w: (usize, usize)) -> Vec<usize> {
    let mut l = vec![w.0];
    if s.c.times[w.1] - s.c.times[w.0] >= 8 * 86_400 {
        l.extend((1..STARTS).filter_map(|j| (w.0 + j * APART..w.1).take(APART).find(|i| k.valid(*i))));
    }
    l
}

/// `figure` for a position opened at any of eight moments of the first two days: the average, and the lowest and highest
/// APR among them. No average when less than six of them are certain. A short history has one opening.
fn typical(s: &Seen, k: &Kept, w: (usize, usize), width: f64, amount: f64) -> Option<Value> {
    let mut first = figure(s, k, w, width, amount)?;
    let starts = openings(s, k, w);
    if starts.len() < 2 {
        return Some(first);
    }
    let mut all = vec![first.clone()];
    all.extend(starts[1..].iter().filter_map(|i| figure(s, k, (*i, w.1), width, amount)));
    let sure: Vec<&Value> = all.iter().filter(|v| v["aprPct"].is_number()).collect();
    let mean = |l: &[&Value], at: &str| -> Value {
        let x: Vec<f64> = l.iter().filter_map(|v| v.pointer(at)?.as_f64()).collect();
        if x.is_empty() { Value::Null } else { num(round2(x.iter().sum::<f64>() / x.len() as f64)) }
    };
    let every: Vec<&Value> = all.iter().collect();
    first["inRangePct"] = mean(&every, "/inRangePct");
    if first["forAmount"].is_object() || !sure.is_empty() {
        first["forAmount"] = json!({ "usd": num(amount), "aprPct": mean(&every, "/forAmount/aprPct"), "aero": mean(&every, "/forAmount/aero"), "earnedUsd": mean(&every, "/forAmount/earnedUsd") });
    }
    if sure.len() * 4 < STARTS * 3 {
        if first["why"].is_null() {
            first["why"] = json!("Opened a few hours later, the same range has no certain figure.");
        }
        ["aprPct", "netPct", "unstakedFeeAprPct", "better"].iter().for_each(|f| first[*f] = Value::Null);
        first["measured"] = json!(false);
        return Some(first);
    }
    let aprs = || sure.iter().filter_map(|v| v["aprPct"].as_f64());
    first["aprLowPct"] = num(aprs().fold(f64::MAX, f64::min));
    first["aprHighPct"] = num(aprs().fold(f64::MIN, f64::max));
    for f in ["aprPct", "netPct", "unstakedFeeAprPct"] {
        first[f] = mean(&sure, &format!("/{f}"));
    }
    first["measured"] = json!(true);
    first["openings"] = json!(sure.len());
    first["exact"] = json!(full_range(width));
    first.as_object_mut()?.remove("why");
    first["better"] = better(&first["aprPct"], &first["unstakedFeeAprPct"], full_range(width));
    Some(first)
}

/// What an amount in a range around the price got over the last 24 hours while the price was in the range, as a yearly
/// rate, its own share counted. The rate of one moment jumps too much to show: 1,083% and 100% within minutes.
fn day_apr(s: &Seen, k: &Kept, width: f64, amount: f64) -> Option<f64> {
    let i1 = (0..s.c.times.len()).rev().find(|i| k.valid(*i))?;
    let i0 = (0..i1).find(|i| s.c.times[*i] >= s.c.times[i1] - 86_400 - HOUR / 2 && k.valid(*i))?;
    let took = (s.c.times[i1] - s.c.times[i0]) as f64;
    if took < 20.0 * HOUR as f64 {
        return None;
    }
    let (u0, u1) = units(s, k, i1)?;
    let (lo, hi) = around(f64::from(k.v[A][i1]), width);
    let (x, y) = k.holds(i1, lo, hi);
    let mine = amount / (x * u0 + y * u1);
    let apr = walk(s, k, (i0, i1), -FULL, FULL, mine).usd * mine / amount * 86_400.0 / took * 36_500.0;
    apr.is_finite().then_some(apr)
}

/// What a gauge pays now and who shares it.
struct Now {
    look: Look,
    per_day: f64,
    at: i64,
    live: bool,
}

/// From the last hours in memory.
fn lately(s: &Seen, k: &Kept) -> Option<Now> {
    let i = (1..s.c.times.len()).rev().find(|i| k.valid(*i) && k.valid(i - 1))?;
    let v = |j: usize| f64::from(k.v[j][i]);
    Some(Now { look: Look { at: s.c.times[i], a: v(A), b: v(B), staked: v(S), c: [U256::ZERO; 4] }, per_day: v(E) * 86_400.0 / (s.c.times[i] - s.c.times[i - 1]) as f64, at: s.c.times[i], live: false })
}

/// The APR of an amount staked now in a range around the price of now, while the price stays in it.
fn now_apr(s: &Seen, k: &Kept, n: &Now, width: f64, amount: f64, aero: f64) -> Option<f64> {
    let i = (0..s.c.times.len()).rev().find(|i| k.valid(*i))?;
    let (u0, u1) = units(s, k, i)?;
    let at = Kept { v: [vec![n.look.a as f32], vec![n.look.b as f32], vec![], vec![], vec![], vec![], vec![]], ..k.lean() };
    let (lo, hi) = around(n.look.a, width);
    let (x, y) = at.holds(0, lo, hi);
    let mine = amount / (x * u0 + y * u1);
    let apr = n.per_day * mine / (n.look.staked + mine) * aero * 36_500.0 / amount;
    apr.is_finite().then_some(apr)
}

impl Kept {
    /// The same pool without its hours.
    fn lean(&self) -> Kept {
        Kept { gauge: self.gauge.clone(), v2: self.v2, stable: self.stable, spacing: self.spacing, tokens: self.tokens.clone(), decimals: self.decimals, symbols: self.symbols.clone(), v: Default::default(), last: None, exact: vec![] }
    }
}

// ---- background work ----

struct Gauge {
    pool: String,
    gauge: String,
    v2: bool,
    spacing: i64,
}

/// Every gauge the chain's voter pays, from its own registry.
async fn gauges(http: &reqwest::Client, chain: i64) -> Option<Vec<Gauge>> {
    let list = |b: &Option<Vec<u8>>| -> Vec<String> { b.as_ref().map(|b| (2..b.len() / 32).filter_map(|i| word(b, i)).map(address).collect()).unwrap_or_default() };
    let with = |sig: &str, a: &str| { let mut d = unhex(&sel(sig)); d.extend([0u8; 12]); d.extend(unhex(a)); d };
    let mc = |c: Vec<(String, Vec<u8>)>| async move { crate::positions::mc(http, chain, &c).await };
    let registry = address(word(mc(vec![(VOTER.into(), unhex(&sel("FACTORY_REGISTRY()")))]).await[0].as_ref()?, 0)?);
    let makers = list(&mc(vec![(registry.clone(), unhex(&sel("gaugeFactories()")))]).await[0]);
    let lists = mc(makers.iter().map(|f| (registry.clone(), with("factoryToGauges(address)", f))).collect()).await;
    // A list that was not read must not look like gauges that are gone.
    if makers.is_empty() || lists.iter().any(Option::is_none) {
        return None;
    }
    let all: Vec<String> = lists.iter().flat_map(&list).collect();
    let pools: Vec<String> = mc(all.iter().map(|g| (registry.clone(), with("gaugeToTarget(address)", g))).collect()).await.into_iter().map(|b| b.and_then(|b| word(&b, 0)).map(address)).collect::<Option<_>>()?;
    let steps = mc(pools.iter().map(|p| (p.clone(), unhex(&sel("tickSpacing()")))).collect()).await;
    Some(all.into_iter().zip(pools).zip(steps).map(|((gauge, pool), s)| { let s = s.and_then(|b| word(&b, 0)).and_then(|w| i64::try_from(w).ok()); Gauge { pool, gauge, v2: s.is_none(), spacing: s.unwrap_or(0) } }).collect())
}

/// The fixed facts of pools: tokens, decimals, symbols, which curve.
async fn facts(http: &reqwest::Client, chain: i64, list: &[Gauge]) -> Vec<Option<Kept>> {
    let mc = |c: Vec<(String, Vec<u8>)>| async move { crate::positions::mc(http, chain, &c).await };
    let r = mc(list.iter().flat_map(|g| ["token0()", "token1()"].map(|s| (g.pool.clone(), unhex(&sel(s))))).collect()).await;
    let token = |i: usize| r[i].as_ref().and_then(|b| word(b, 0)).map(address);
    let mut all: Vec<String> = (0..r.len()).filter_map(token).collect();
    // A V2 pool says in its own symbol which curve it has (sAMM or vAMM).
    all.extend(list.iter().filter(|g| g.v2).map(|g| g.pool.clone()));
    all.sort();
    all.dedup();
    let (dec, sym) = futures::join!(mc(all.iter().map(|t| (t.clone(), unhex(&sel("decimals()")))).collect()), crate::poolsync::symbols(http, chain, &all));
    let dec: HashMap<&String, i32> = all.iter().zip(&dec).filter_map(|(t, d)| Some((t, i32::try_from(word(d.as_ref()?, 0)?).ok().filter(|d| *d <= 36)?))).collect();
    list.iter()
        .enumerate()
        .map(|(i, g)| {
            let t = [token(2 * i)?, token(2 * i + 1)?];
            let stable = if g.v2 { sym.get(&g.pool)?.starts_with('s') } else { false };
            let name = |j: usize| sym.get(&t[j]).cloned().unwrap_or_else(|| "?".into());
            Some(Kept { gauge: g.gauge.clone(), v2: g.v2, stable, spacing: g.spacing, decimals: [*dec.get(&t[0])?, *dec.get(&t[1])?], symbols: [name(0), name(1)], tokens: t, v: Default::default(), last: None, exact: vec![] })
        })
        .collect()
}

fn save(chain: i64) {
    if let Some(s) = seen(chain) {
        crate::persist::save(&format!("aerostaked-{chain}"), &s.c);
    }
}

/// Brings one chain up to date: the hours since the last run for the pools already followed, once a day the list of
/// gauges, all 30 days for new pools (biggest first, kept after every group) and the exact figures.
async fn refresh(http: &reqwest::Client, net: &Net, most: usize) -> Result<String, String> {
    let now = chrono::Utc::now().timestamp();
    let from = now - (DAYS * 86_400.0) as i64 - HOUR;
    let mut c = seen(net.chain).map(|s| s.c.clone()).unwrap_or_default();
    if c.times.last().is_none_or(|t| *t < from) {
        c = Chain::default();
    }
    let daily = now - c.listed > 23 * HOUR;
    let (nodes, points) = ready(http, net, if daily { from } else { c.times[0] }).await?;
    let top = points[points.len() - 1];
    let end = top.1 - 60;
    let mut t = c.times.last().map_or(from, |t| t + HOUR);
    let mut blocks = vec![];
    while t <= end {
        blocks.push(block_at(&points, t));
        t += HOUR;
    }
    blocks.retain(|b| c.blocks.last().is_none_or(|l| b > l));
    blocks.dedup();
    let times = clock(http, &nodes, &blocks).await;
    // Hours left out now would never be asked again: rather nothing, and once more in an hour.
    if times.iter().filter(|t| t.is_some()).count() * 20 < times.len() * 19 {
        return Err("too many hours were not answered".into());
    }
    let new: Vec<(u64, i64)> = blocks.into_iter().zip(times).filter_map(|(b, t)| Some((b, t?))).collect();
    let fresh: Vec<u64> = new.iter().map(|x| x.0).collect();
    for v2 in [false, true] {
        let keys: Vec<(String, String)> = c.pools.iter().filter(|(_, k)| k.v2 == v2).map(|(p, k)| (p.clone(), k.gauge.clone())).collect();
        let got = looks(http, &nodes, &keys, v2, &fresh).await;
        for row in &got {
            keys.iter().zip(row).for_each(|((p, _), l)| c.pools.get_mut(p).unwrap().add(l.as_ref()));
        }
    }
    c.blocks.extend(new.iter().map(|x| x.0));
    c.times.extend(new.iter().map(|x| x.1));
    let old = c.times.len().saturating_sub(KEEP);
    c.blocks.drain(..old);
    c.times.drain(..old);
    c.pools.values_mut().for_each(|k| k.v.iter_mut().for_each(|v| { v.drain(..old.min(v.len())); }));
    if c.times.len() < 2 {
        return Err("the past could not be read".into());
    }
    let hours = new.len();
    publish(net, c.clone());
    if !daily {
        return Ok(format!("{hours} hours added to {} pools", c.pools.len()));
    }

    // Who was paid most in these 30 days.
    let list = gauges(http, net.chain).await.ok_or("the list of gauges was not read")?;
    let mut paid: Vec<(f64, Gauge)> = vec![];
    let ends = [c.blocks[0], *c.blocks.last().unwrap()];
    let (v2s, cls): (Vec<Gauge>, Vec<Gauge>) = list.into_iter().partition(|g| g.v2);
    for (kind, v2) in [(cls, false), (v2s, true)] {
        let keys: Vec<(String, String)> = kind.iter().map(|g| (g.pool.clone(), g.gauge.clone())).collect();
        let r = looks(http, &nodes, &keys, v2, &ends).await;
        for (i, g) in kind.into_iter().enumerate() {
            let Some(b) = &r[1][i] else {
                // Not read just now: a pool already followed keeps its place and its hours.
                if let Some(k) = c.pools.get(&g.pool) {
                    paid.push((k.v[E].iter().filter(|x| x.is_finite()).map(|x| f64::from(*x)).sum(), g));
                }
                continue;
            };
            let had = r[0][i].as_ref().map_or(U256::ZERO, |a| a.c[3]);
            paid.push((f64::from(b.c[3].saturating_sub(had)) / 1e18, g));
        }
    }
    if paid.is_empty() || paid.iter().all(|x| x.0 < LEAST_AERO) {
        return Err("no gauge could be read".into());
    }
    paid.retain(|x| x.0 >= LEAST_AERO);
    paid.sort_by(|a, b| b.0.total_cmp(&a.0));
    paid.truncate(most.min(net.most));
    let stay: HashSet<String> = paid.iter().map(|x| x.1.pool.clone()).collect();
    c.pools.retain(|p, _| stay.contains(p));
    let wanted: Vec<Gauge> = paid.into_iter().map(|x| x.1).filter(|g| !c.pools.contains_key(&g.pool)).collect();
    let about = facts(http, net.chain, &wanted).await;
    let mut todo: Vec<(String, Kept)> = wanted.into_iter().zip(about).filter_map(|(g, k)| Some((g.pool, k?))).collect();
    let added = todo.len();
    while !todo.is_empty() {
        // Pools of one kind go together.
        let kind = todo[0].1.v2;
        let mut group: Vec<(String, Kept)> = vec![];
        let mut rest = vec![];
        for x in todo {
            if x.1.v2 == kind && group.len() < TOGETHER { group.push(x) } else { rest.push(x) }
        }
        todo = rest;
        let keys: Vec<(String, String)> = group.iter().map(|(p, k)| (p.clone(), k.gauge.clone())).collect();
        for row in looks(http, &nodes, &keys, kind, &c.blocks).await {
            group.iter_mut().zip(&row).for_each(|((_, k), l)| k.add(l.as_ref()));
        }
        c.pools.extend(group);
        publish(net, c.clone());
        save(net.chain);
        tokio::time::sleep(Duration::from_secs(2)).await;
    }

    // The standard ranges exactly.
    let s = seen(net.chain).ok_or("nothing kept")?;
    // Every opening of a pool; the first one comes first, it says which days the figures speak of.
    let mut by_start: std::collections::BTreeMap<(usize, usize, usize), Vec<Wish>> = Default::default();
    for (p, k) in s.c.pools.iter().filter(|(_, k)| !k.v2 && k.spacing > 0) {
        if let Some(w) = window(&s, k, DAYS) {
            for (j, i) in openings(&s, k, w).into_iter().enumerate() {
                by_start.entry((j, i, w.1)).or_default().push((p.clone(), k.gauge.clone(), k.spacing, f64::from(k.v[A][i]), widths(k, w)));
            }
        }
    }
    let mut sure = 0;
    c.pools.values_mut().for_each(|k| k.exact.clear());
    for ((_, i0, i1), wishes) in by_start {
        let w = (i0, i1);
        for some in wishes.chunks(12) {
            let r = exact(http, &nodes, some, (s.c.blocks[w.0], s.c.times[w.0]), (s.c.blocks[w.1], s.c.times[w.1])).await;
            for (x, e) in some.iter().zip(r) {
                sure += e.len();
                c.pools.get_mut(&x.0).unwrap().exact.extend(e);
            }
        }
    }
    c.listed = now;
    let n = c.pools.len();
    publish(net, c);
    save(net.chain);
    Ok(format!("{n} pools, {added} new, {hours} hours added, {sure} ranges read exactly"))
}

/// Loads what was kept, then keeps it up to date: every hour the newest hour, once a day the rest. One chain after
/// another, never more than two requests at a time.
pub fn start(http: reqwest::Client) {
    for net in NETS {
        if let Some(c) = crate::persist::load::<Chain>(&format!("aerostaked-{}", net.chain)).filter(|c| c.times.len() > 1 && c.pools.values().all(|k| k.v.iter().all(|v| v.len() == c.times.len()))) {
            publish(net, c);
        }
    }
    tokio::spawn(async move {
        // The server's own start comes first.
        tokio::time::sleep(Duration::from_mins(4)).await;
        let mut hour = 0u64;
        loop {
            let begun = Instant::now();
            for net in NETS {
                match refresh(&http, net, usize::MAX).await {
                    Ok(done) => tracing::info!(chain = net.chain, done, "staked yields"),
                    Err(why) => tracing::warn!(chain = net.chain, why, "staked yields not updated"),
                }
                if hour % 6 == 5 {
                    save(net.chain);
                }
            }
            hour += 1;
            tokio::time::sleep(Duration::from_hours(1).saturating_sub(begun.elapsed()).max(Duration::from_mins(10))).await;
        }
    });
}

// ---- answers ----

fn day(t: i64) -> Value {
    chrono::DateTime::from_timestamp(t, 0).map(|d| json!(d.format("%Y-%m-%dT%H:%M:%SZ").to_string())).unwrap_or(Value::Null)
}

/// AERO in dollars now: the live price, else the last hour's.
fn aero_now(s: &Seen) -> Option<f64> {
    let key = (8453, AERO.to_string());
    crate::prices::usd_of(std::slice::from_ref(&key)).get(&key).copied().or_else(|| s.aero.iter().rev().find(|x| x.is_finite()).map(|x| f64::from(*x)))
}

/// A range over the last 7 days only: the average of up to four openings, six hours apart, in the first day of them. None
/// when a whole week was not read or when fewer than three openings have a certain figure.
fn week(s: &Seen, k: &Kept, width: f64) -> Option<Value> {
    let w = window(s, k, 7.0)?;
    if !(6.9..7.1).contains(&((s.c.times[w.1] - s.c.times[w.0]) as f64 / 86_400.0)) {
        return None;
    }
    let all: Vec<Value> = (0..4).filter_map(|j| (w.0 + j * APART..w.1).take(APART).find(|i| k.valid(*i))).filter_map(|i| figure(s, k, (i, w.1), width, 1000.0)).filter(|v| v["aprPct"].is_number() && v["netPct"].is_number()).collect();
    if all.len() < 3 {
        return None;
    }
    let mean = |f: &str| num(round2(all.iter().filter_map(|v| v[f].as_f64()).sum::<f64>() / all.len() as f64));
    Some(json!({ "aprPct": mean("aprPct"), "netPct": mean("netPct"), "inRangePct": mean("inRangePct"), "days": 7 }))
}

/// The standard ranges of a pool for $1,000, as short as a list needs them.
fn short(s: &Seen, k: &Kept) -> Option<Value> {
    // The hours the exact figures were read for, so both speak of the same days.
    let w = k.exact.first().and_then(|e| Some((s.c.blocks.iter().position(|b| *b == e.b0)?, s.c.blocks.iter().position(|b| *b == e.b1)?))).or_else(|| window(s, k, DAYS))?;
    let n = lately(s, k);
    let ranges: Vec<Value> = widths(k, w)
        .into_iter()
        .filter_map(|x| {
            let mut v = typical(s, k, w, x, 1000.0)?;
            v.as_object_mut()?.remove("forAmount");
            v["dayAprPct"] = day_apr(s, k, x, 1000.0).map_or(Value::Null, |x| num(round2(x)));
            // Only for the two ranges that stand for a pool in a list.
            if (x == 1.0 || x == 5.0) && let Some(w) = week(s, k, x) {
                v["last7d"] = w;
            }
            Some(v)
        })
        .collect();
    if ranges.is_empty() {
        return None;
    }
    let paid: f64 = (w.0 + 1..=w.1).map(|i| f64::from(k.v[E][i])).filter(|x| x.is_finite()).sum();
    Some(json!({ "answer": answer_of(&ranges), "ranges": ranges, "from": day(s.c.times[w.0]), "to": day(s.c.times[w.1]), "gaugeGotAero": num(paid.round()), "gaugeGetsAeroPerDayNow": n.map_or(Value::Null, |n| num(n.per_day.round())), "measured": true }))
}

/// Adds `stakedMeasured` to pool rows that have a staked position measured: what the standard ranges earned from
/// staking over the last 30 days. Rows are found by `key` or `poolKey` (base:0x...), or by `chain` with `pool` or `id`.
pub fn with_staked(rows: &mut [Value]) {
    for r in rows {
        let text = |k: &str| r[k].as_str().map(str::to_lowercase);
        let Some((chain, pool)) = text("key").or_else(|| text("poolKey")).and_then(|k| k.split_once(':').map(|(a, b)| (a.to_string(), b.to_string()))).or_else(|| Some((text("chain")?, text("pool").or_else(|| text("id"))?))) else { continue };
        let Some(s) = crate::pools::chain_name_id(&chain).or_else(|| crate::lite::rpc_chain_id(&chain)).and_then(seen) else { continue };
        if let Some(v) = s.c.pools.get(&pool).and_then(|k| short(&s, k)) {
            r["stakedMeasured"] = v;
        }
    }
}

const NOTES: [&str; 5] = [
    "A position opened once and never moved, staked the whole time: the average of eight openings, six hours apart, in the first two days (openings says how many were certain; aprLowPct and aprHighPct are the lowest and highest of them). dayAprPct is the pace of the last 24 hours while the price stays in the range, not what a position earned. aprPct is AERO in dollars at the price of each hour, a year, against the two coins just kept; netPct is rewards and price movement together against keeping the coins, over the period. Gas is not counted.",
    "A pool's AERO follows the votes of AERO stakers, which change at any time, and a cap the DEX moves every few minutes: the past is no promise.",
    "Staked liquidity gets AERO, not trading fees; unstakedFeeAprPct is what the same range earned in fees without staking. Rewards are lost when a position is unstaked within minutes of staking.",
    "better says which paid more over the period: stake (the AERO), dont_stake (the trading fees), same (closer than the figures are sure to be) or null (not certain). answer is that of the narrowest range with a figure.",
    "exact true: the AERO comes from the pool's own tick counters. exact false: read once an hour, so moves in and out of the range within an hour are estimated; such figures were mostly within 1%, at worst 12%, off when compared with exact ones. Where they could be further off, aprPct is null, measured is false and why says it. forAmount is always an estimate from hourly readings. Not financial advice.",
];

pub fn definition(read: &Value) -> Value {
    json!({ "name": "staked_yield", "title": "What staked Aero LP really earned",
        "description": "Measured APR of liquidity staked in Aero gauges (Base, Ethereum, OP Mainnet, Arbitrum, Ink, Arc): what a staked position in a price range really earned in AERO over the last 30 days, read from the pool's own counters on the chain, with time in range, the result against just holding, and the fee APR of the same range without staking. For one pool also the APR now for your amount, your own share included. Without a pool: the biggest pools. Answers \"what does staking this Aero LP really pay\" and \"stake or keep the fees\".",
        "inputSchema": { "type": "object", "properties": {
            "pool": { "type": "string", "description": "Pool address, or a pool key like base:0x... Leave out for a list." },
            "chain": { "type": "string", "description": "Chain name or id. Default base for a pool address, every chain for the list." },
            "rangePct": { "type": "number", "exclusiveMinimum": 0, "description": "With pool: your own range, this many % each side of the price at the start; 100 or more is the full range. Left out: the standard ranges (5, 10, 30 and full, narrower where the price hardly moves)." },
            "amountUsd": { "type": "number", "exclusiveMinimum": 0, "description": "Default 1000. Your own share thins out the rewards, more so in small pools." },
            "days": { "type": "number", "minimum": 1, "maximum": 30, "description": "With pool: how many days back. Default 30." },
            "sortBy": { "type": "string", "enum": ["size", "apr", "net", "aero", "gain", "loss"], "description": "List order: pool size (default), best measured APR, best result against holding, AERO the gauge got, or by how much staking beat the fees (gain) or lost to them (loss)." },
            "query": { "type": "string", "description": "For the list: only pools matching these token symbols or a token address, like \"AERO USDC\"." },
            "limit": { "type": "integer", "minimum": 1, "maximum": 300, "description": "Default 20." },
            "offset": { "type": "integer", "minimum": 0, "description": "For the list: skip this many, for paging. poolsMeasured says how many there are." }
        } }, "annotations": read })
}

pub async fn staked_yield(a: &Map<String, Value>, http: &reqwest::Client, pools: &[Pool]) -> Result<Value, ToolError> {
    let amount = opt_num(a, "amountUsd")?.unwrap_or(1000.0);
    let days = opt_num(a, "days")?.unwrap_or(DAYS);
    let width = opt_num(a, "rangePct")?;
    if !(amount > 0.0 && amount < 1e12) || !(1.0..=DAYS).contains(&days) || width.is_some_and(|w| w <= 0.0) {
        return Err(bad("amountUsd and rangePct must be above zero, days from 1 to 30"));
    }
    let name = opt_str(a, "chain")?;
    let id = |c: &str| crate::pools::chain_name_id(c).or_else(|| crate::lite::rpc_chain_id(c)).filter(|c| net(*c).is_some()).ok_or_else(|| bad("Aero gauges are measured on base, ethereum, optimism, arbitrum, ink and arc"));
    match opt_str(a, "pool")? {
        Some(p) => {
            let p = p.trim().to_lowercase();
            let (chain, pool) = match p.split_once(':') {
                Some((c, p)) => (id(c)?, p.to_string()),
                None => (id(name.as_deref().unwrap_or("base"))?, p),
            };
            if pool.len() != 42 || !pool.starts_with("0x") || !pool[2..].bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(bad("pool must be a pool address (0x and 40 characters) or a pool key like base:0x..."));
            }
            one(http, chain, &pool, width, amount, days).await
        }
        None => list(a, name.as_deref().map(id).transpose()?, pools),
    }
}

fn building(chain: i64) -> ToolError {
    ToolError(format!("The staked yields of {} are still being read from the chain. Try again in some minutes.", crate::portfolio::chain_label(chain)))
}

fn list(a: &Map<String, Value>, chain: Option<i64>, pools: &[Pool]) -> Result<Value, ToolError> {
    let sort = opt_str(a, "sortBy")?.unwrap_or_else(|| "size".into());
    let limit = opt_num(a, "limit")?.unwrap_or(20.0).clamp(1.0, 300.0) as usize;
    let skip = opt_num(a, "offset")?.unwrap_or(0.0).max(0.0) as usize;
    let query = opt_str(a, "query")?.filter(|q| !q.trim().is_empty());
    let wanted: Vec<&Pool> = query.as_ref().map_or_else(|| pools.iter().collect(), |q| crate::pools::search(pools, q));
    let known: HashMap<(i64, String), &Pool> = wanted.into_iter().filter(|p| p.id.len() == 42).filter_map(|p| Some(((crate::pools::chain_id_of(p).or_else(|| crate::lite::rpc_chain_id(&p.chain))?, p.id.to_lowercase()), p))).collect();
    let (mut rows, mut waiting) = (vec![], vec![]);
    for n in NETS.iter().filter(|n| chain.is_none_or(|c| c == n.chain)) {
        let Some(s) = seen(n.chain).filter(|s| !s.c.pools.is_empty()) else {
            waiting.push(crate::portfolio::chain_label(n.chain));
            continue;
        };
        for (p, k) in &s.c.pools {
            let Some(mut v) = short(&s, k) else { continue };
            let about = known.get(&(n.chain, p.clone()));
            if about.is_none() && query.is_some() { continue; }
            let best = |f: &str| v["ranges"].as_array().into_iter().flatten().filter_map(|r| r[f].as_f64()).fold(f64::MIN, f64::max);
            let by = match sort.as_str() {
                "apr" => best("aprPct"),
                "net" => best("netPct"),
                "gain" | "loss" => {
                    let x = &v["answer"];
                    x["stakedAprPct"].as_f64().zip(x["feeAprPct"].as_f64()).map_or(f64::MIN, |(a, f)| if sort == "gain" { a - f } else { f - a })
                }
                "aero" => v["gaugeGotAero"].as_f64().unwrap_or(0.0),
                _ => about.map_or(0.0, |p| p.tvl()),
            };
            v["chain"] = json!(crate::portfolio::chain_label(n.chain));
            v["pool"] = json!(p);
            v["pair"] = json!(about.map_or_else(|| k.symbols.join("-"), |p| p.pair.clone()));
            v["kind"] = json!(kind(k));
            v["tvlUsd"] = about.map_or(Value::Null, |p| num(p.tvl().round()));
            if let Some(p) = about {
                v["poolKey"] = json!(crate::pools::pool_key(p));
                v["tokenLogos"] = json!(crate::pools::token_logos(p));
                let b = crate::pools::brief(p, crate::pools::pool_risk_ref(p));
                for f in ["dex", "dexLogo", "chainLogo", "feePct", "risk", "stablePair", "canAddOnBtb"] {
                    v[f] = b[f].clone();
                }
            }
            rows.push((by, v["gaugeGotAero"].as_f64().unwrap_or(0.0), v));
        }
    }
    if rows.is_empty() && query.is_none() {
        return Err(building(chain.unwrap_or(8453)));
    }
    rows.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.total_cmp(&a.1)));
    let said = |w: &str| rows.iter().filter(|r| r.2["answer"]["better"] == w).count();
    let answers = json!({ "stake": said("stake"), "dontStake": said("dont_stake"), "same": said("same"), "notCertain": rows.iter().filter(|r| r.2["answer"].is_null()).count() });
    Ok(json!({
        "answers": answers,
        "poolsMeasured": rows.len(), "sortedBy": sort, "pools": rows.into_iter().skip(skip).take(limit).map(|x| x.2).collect::<Vec<_>>(),
        "notReadYet": waiting, "dayAprIsFor": "$1,000 in the range around the price of now, at what the last 24 hours paid while the price stays in the range", "notes": NOTES,
    }))
}

fn kind(k: &Kept) -> &'static str {
    match (k.v2, k.stable) {
        (false, _) => "concentrated",
        (true, true) => "stable, full range",
        (true, false) => "volatile, full range",
    }
}

async fn one(http: &reqwest::Client, chain: i64, pool: &str, width: Option<f64>, amount: f64, days: f64) -> Result<Value, ToolError> {
    let s = seen(chain).filter(|s| !s.c.pools.is_empty());
    let Some((s, k)) = s.as_ref().and_then(|s| Some((s, s.c.pools.get(pool)?))) else { return without(http, chain, pool, s.is_some()).await };
    let too_young = || ToolError("This pool was read for less than a day so far, too many of its hours could not be read, or its coins have no price. No figure is given rather than a guess.".into());
    let mut w = window(s, k, days).ok_or_else(too_young)?;
    let standard = |x: &f64| k.exact.iter().any(|e| e.width == *x || *x >= 100.0);
    if days == DAYS && let Some(e) = k.exact.first() && width.iter().all(standard)
        && let (Some(i0), Some(i1)) = (s.c.blocks.iter().position(|b| *b == e.b0), s.c.blocks.iter().position(|b| *b == e.b1))
    {
        w = (i0, i1);
    }
    let sizes = width.map_or_else(|| widths(k, w), |x| vec![x]);
    let n = net(chain).unwrap();
    let mut at = Kept { v: k.v.clone(), exact: k.exact.clone(), ..k.lean() };
    // Exact for these hours too, and what the gauge pays in this hour. Without an answer in time: the hours in memory.
    let live = async {
        let (nodes, points) = ready(http, n, chrono::Utc::now().timestamp() - 2 * HOUR).await.ok()?;
        let top = points[points.len() - 1];
        let ends = [block_at(&points, top.1 - HOUR), top.0.saturating_sub(3)];
        let key = [(pool.to_string(), k.gauge.clone())];
        let (s, nodes) = (&s, &nodes);
        let missing: Vec<usize> = if k.v2 || k.spacing <= 0 { vec![] } else { openings(s, k, w).into_iter().filter(|i| sizes.iter().any(|x| *x < 100.0 && !k.exact.iter().any(|e| e.width == *x && e.b0 == s.c.blocks[*i] && e.b1 == s.c.blocks[w.1]))).collect() };
        let sizes = &sizes;
        let each = missing.into_iter().map(|i| async move {
            let wish = [(pool.to_string(), k.gauge.clone(), k.spacing, f64::from(k.v[A][i]), sizes.clone())];
            exact(http, nodes, &wish, (s.c.blocks[i], s.c.times[i]), (s.c.blocks[w.1], s.c.times[w.1])).await.pop().unwrap_or_default()
        });
        let (now, sure) = futures::join!(looks(http, nodes, &key, k.v2, &ends), futures::future::join_all(each));
        Some((now, sure))
    };
    let mut now = None;
    if let Ok(Some((l, sure))) = tokio::time::timeout(Duration::from_secs(15), live).await {
        at.exact.extend(sure.into_iter().flatten());
        if let (Some(Some(a)), Some(Some(b))) = (l.first().and_then(|x| x.first()), l.get(1).and_then(|x| x.first())) && b.at > a.at {
            now = Some(Now { per_day: f64::from(b.c[3].saturating_sub(a.c[3])) / 1e18 * 86_400.0 / (b.at - a.at) as f64, look: b.clone(), at: b.at, live: true });
        }
    }
    let now = now.or_else(|| lately(s, k));
    let aero = aero_now(s);
    let ranges: Vec<Value> = sizes
        .iter()
        .filter_map(|x| {
            let mut v = typical(s, &at, w, *x, amount)?;
            v["dayAprPct"] = day_apr(s, &at, *x, amount).map_or(Value::Null, |x| num(round2(x)));
            v["nowAprPct"] = now.as_ref().zip(aero).and_then(|(n, a)| now_apr(s, k, n, *x, amount, a)).map_or(Value::Null, |x| num(round2(x)));
            Some(v)
        })
        .collect();
    if ranges.is_empty() {
        return Err(too_young());
    }
    let paid: f64 = (w.0 + 1..=w.1).map(|i| f64::from(k.v[E][i])).filter(|x| x.is_finite()).sum();
    let mut notes: Vec<String> = NOTES.iter().map(|x| x.to_string()).collect();
    if chain != 8453 {
        notes.push("On this chain the reward is paid as a receipt token that is redeemed one for one for AERO on Base; it is valued at the AERO price on Base.".into());
    }
    Ok(json!({
        "chain": crate::portfolio::chain_label(chain), "chainId": chain, "pool": pool, "gauge": k.gauge, "pair": k.symbols.join("-"), "kind": kind(k),
        "from": day(s.c.times[w.0]), "to": day(s.c.times[w.1]), "days": num(((s.c.times[w.1] - s.c.times[w.0]) as f64 / 8640.0).round() / 10.0),
        "answer": answer_of(&ranges), "ranges": ranges, "gaugeGotAero": num(paid.round()),
        "now": now.map(|n| json!({ "at": day(n.at), "live": n.live, "gaugeGetsAeroPerDay": num(n.per_day.round()), "aeroUsd": aero, "amountUsd": num(amount), "means": "nowAprPct: this amount staked now around the price of now, own share included, while the price stays in the range. From what the gauge got in the last hour." })),
        "notes": notes,
    }))
}

/// Why a pool has no figures: an old gauge that ended, or a pool that is not followed.
async fn without(http: &reqwest::Client, chain: i64, pool: &str, ready: bool) -> Result<Value, ToolError> {
    let ask = |to: &str, sig: &str| (to.to_string(), unhex(&sel(sig)));
    let r = crate::positions::mc(http, chain, &[ask(pool, "periodFinish()"), ask(pool, "token0()")]).await;
    let number = |b: &Option<Vec<u8>>| b.as_ref().and_then(|b| word(b, 0));
    if r[1].is_none() {
        return Err(ToolError(format!("No pool answers at this address on {}, or the chain did not answer just now.", crate::portfolio::chain_label(chain))));
    }
    let zero = |why: String| json!({ "chain": crate::portfolio::chain_label(chain), "chainId": chain, "pool": pool, "ranges": [], "stakedAprPct": 0, "why": why });
    // Only the old concentrated pools have a reward period of their own.
    if let Some(end) = number(&r[0]).and_then(|w| i64::try_from(w).ok()) {
        let now = chrono::Utc::now().timestamp();
        if end > 0 && end < now - (DAYS * 86_400.0) as i64 {
            let date = chrono::DateTime::from_timestamp(end, 0).map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default();
            let moved = if end == OLD_GAUGES_END { " The old Slipstream gauges stopped that day; AERO now goes to the new Aero pools." } else { "" };
            return Ok(zero(format!("This is an old pool: its gauge paid its last rewards on {date}, so staking here earned nothing in the last 30 days.{moved}")));
        }
    }
    if !ready {
        return Err(building(chain));
    }
    Err(ToolError(format!("This pool is not among those measured, which does not say that it earns nothing: only the biggest Aero gauges of each chain are, by AERO they got in 30 days (at least {LEAST_AERO}), and the list is read once a day.")))
}

#[cfg(test)]
mod tests;
