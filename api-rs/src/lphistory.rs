//! lp_history: what an amount in a price range of a pool would have earned over the last days, from the pool's own
//! past. Every concentrated pool counts the fees each unit of liquidity earned (feeGrowthGlobal). Read at many past
//! blocks together with the price, that gives the fees a range collected while the price was inside it: measured, not
//! estimated from volume. No index and no stored history, but the nodes must still know the chain's old state, so
//! each node is tried first with the same question at ten blocks from the first day asked for to now.
//!
//! Uniswap V3 and pools that answer like it (Pancake V3, Sushi V3, Slipstream), and Uniswap V4 through StateView.
//! realapr.rs uses the same reading for the pool list.
//! Kept in memory: the looks of the last 32 pool and period pairs for ten minutes, about 45 KB each and up to half a
//! megabyte with a pool's whole tick map, so 16 MB at the very most.

use crate::onecall::asm;
use crate::pools::{num, round2};
use crate::tools::{bad, opt_num, opt_str, ToolError};
use alloy_primitives::U256;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

const KEEP: Duration = Duration::from_mins(10);
const KEPT: usize = 32;
const MAX_DAYS: f64 = 30.0;
/// Looks per answer: one an hour up to 15 days, one every two hours for 30.
pub const MOST_LOOKS: usize = 360;
const LEAST_LOOKS: usize = 96;
/// Past questions sent together. More is refused by many nodes.
const TOGETHER: usize = 10;
/// Requests at the same time to one node.
const AT_ONCE: usize = 4;
/// All the reading of one answer stops after this long; what is missing then is said.
const PATIENCE: Duration = Duration::from_secs(25);
/// Bytes a look takes in an answer. An answer sent this way may have 24,576, so 190 pools.
const LOOK: usize = 128;

/// Free nodes known to keep old state, beside the ones the pool of nodes has (tried before use like those).
pub(crate) const KEEPERS: &[(i64, &str)] = &[
    (1, "https://ethereum-public.nodies.app"),
    (1, "https://eth.backrun.io"),
    (1, "https://eth.drpc.org"),
    (8453, "https://base-mainnet.public.blastapi.io"),
    (8453, "https://base.api.pocket.network"),
    (56, "https://bsc-mainnet.public.blastapi.io"),
    (42161, "https://arbitrum-one.public.blastapi.io"),
];

/// The pool at one past moment.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Look {
    pub at: i64,
    pub sqrt: f64,
    pub tick: i32,
    pub liquidity: f64,
    pub g0: U256,
    pub g1: U256,
}

/// What a pool is made of.
#[derive(Clone, Debug)]
struct Meta {
    symbols: [String; 2],
    tokens: [String; 2],
    decimals: [i32; 2],
    spacing: i32,
    slipstream: bool,
    hooks: bool,
}

struct Past {
    meta: Meta,
    looks: Vec<Look>,
    asked: usize,
    map: Option<crate::poolmap::Map>,
}

// ---- reading the past ----

/// Asks each pool for its price, liquidity and fee counters and adds the block's own time, so an answer from another
/// block than the one asked for shows. Sent as code without an address: every node takes that. Four words a pool:
/// mark, tick and price; liquidity and time; the two counters. All pools are of one kind: V3 addresses, or V4 ids
/// (`view`: the chain's StateView).
fn look_code(pools: &[String], view: Option<&str>) -> Vec<u8> {
    let (n, base) = (pools.len(), 0x200);
    let out = base + 32 * n;
    // 0x100: the pool, 0x120: which one, 0x140: where to write. Answers from 0x40 on.
    let ask = |sel: &str, at: usize, words: usize| {
        let (put, args, to) = match view {
            Some(v) => ("0x100 MLOAD 4 MSTORE", 36, v),
            None => ("", 4, "0x100 MLOAD"),
        };
        format!("{sel} 0xe0 SHL 0 MSTORE {put} {} {at} {args} 0 {to} 200000 STATICCALL {} RETURNDATASIZE GT AND ", 32 * words, 32 * words - 1)
    };
    let asks = match view {
        Some(_) => format!("{} {} AND {} AND", ask("0xc815641c", 0x40, 2), ask("0xfa6793d5", 0x80, 1), ask("0x9ec538c8", 0xa0, 2)),
        None => format!("{} {} AND {} AND {} AND", ask("0x3850c7bd", 0x40, 2), ask("0x1a686502", 0x80, 1), ask("0xf3058399", 0xa0, 1), ask("0x46141319", 0xc0, 1)),
    };
    let mut code = asm(&format!(
        "{} @END {base} CODECOPY {out} 0x140 MSTORE 0
        pool: DUP1 0x120 MSTORE 32 MUL {base} ADD MLOAD 0x100 MSTORE {asks} 184 SHL
        0x40 MLOAD 0xffffffffffffffffffffffffffffffffffffffff AND OR 0x60 MLOAD 0xffffff AND 160 SHL OR 0x140 MLOAD MSTORE
        0x80 MLOAD 128 SHL TIMESTAMP OR 0x140 MLOAD 32 ADD MSTORE 0xa0 MLOAD 0x140 MLOAD 64 ADD MSTORE 0xc0 MLOAD 0x140 MLOAD 96 ADD MSTORE
        0x140 MLOAD {LOOK} ADD 0x140 MSTORE 0x120 MLOAD 1 ADD DUP1 {n} GT @pool JUMPI
        {out} 0x140 MLOAD SUB {out} RETURN",
        32 * n
    ));
    for p in pools {
        let b = crate::launchpads::unhex(p);
        code.extend(std::iter::repeat_n(0u8, 32usize.saturating_sub(b.len())));
        code.extend(b);
    }
    code
}

/// The block's time, and the look when the pool answered all of it (one that did not exist yet did not).
fn look_of(b: &[u8]) -> Option<(i64, Option<Look>)> {
    if b.len() != LOOK {
        return None;
    }
    let at = i64::from_be_bytes(b[56..64].try_into().ok()?);
    let float = |b: &[u8]| b.iter().fold(0.0, |a, x| a * 256.0 + f64::from(*x));
    let sqrt = float(&b[12..32]) / 2f64.powi(96);
    let look = Look { at, sqrt, tick: i32::from_be_bytes([b[9], b[10], b[11], 0]) >> 8, liquidity: float(&b[32..48]), g0: U256::from_be_slice(&b[64..96]), g1: U256::from_be_slice(&b[96..128]) };
    Some((at, (b[8] == 1 && sqrt > 0.0).then_some(look)))
}

type Call = (Value, u64);

/// Several past calls to one node in one request. All of them or nothing.
async fn ask_node(http: &reqwest::Client, url: &str, calls: &[Call]) -> Result<Vec<Vec<u8>>, String> {
    let body: Vec<Value> = calls.iter().enumerate().map(|(i, (c, b))| json!({ "jsonrpc": "2.0", "id": i, "method": "eth_call", "params": [c, format!("0x{b:x}")] })).collect();
    let r = http.post(url).json(&body).timeout(Duration::from_secs(8)).send().await.map_err(|e| e.without_url().to_string())?;
    if !r.status().is_success() {
        return Err(r.status().to_string());
    }
    let v: Vec<Value> = r.json().await.map_err(|_| "not a list of answers".to_string())?;
    let mut out = vec![Vec::new(); calls.len()];
    for x in &v {
        if let (Some(i), Some(h)) = (x["id"].as_u64(), x["result"].as_str())
            && let Some(o) = out.get_mut(i as usize)
        {
            *o = crate::launchpads::unhex(h);
        }
    }
    if out.iter().any(Vec::is_empty) {
        return Err(v.iter().find_map(|x| x["error"]["message"].as_str()).unwrap_or("an answer is missing").to_string());
    }
    Ok(out)
}

/// A node that keeps old state, and how many past calls it takes in one request.
type Keeper = (&'static str, usize);

/// Many past calls over several nodes, each at most AT_ONCE requests at a time. None where no node answered in time.
async fn ask_past(http: &reqwest::Client, nodes: &[Keeper], calls: &[Call], until: Instant) -> Vec<Option<Vec<u8>>> {
    let size = nodes.iter().map(|n| n.1).min().unwrap_or(1);
    let jobs: Mutex<Vec<(usize, u8)>> = Mutex::new((0..calls.len().div_ceil(size)).rev().map(|i| (i, 0)).collect());
    let out: Mutex<Vec<Option<Vec<u8>>>> = Mutex::new(vec![None; calls.len()]);
    let (jobs, results) = (&jobs, &out);
    let work = |url: &'static str| async move {
        let mut failed = 0;
        while failed < 3 && Instant::now() < until {
            let Some((i, tries)) = ({ jobs.lock().unwrap().pop() }) else { break };
            let part = &calls[i * size..calls.len().min((i + 1) * size)];
            match ask_node(http, url, part).await {
                Ok(a) => {
                    failed = 0;
                    let mut r = results.lock().unwrap();
                    a.into_iter().enumerate().for_each(|(j, b)| r[i * size + j] = Some(b));
                }
                Err(_) => {
                    failed += 1;
                    if tries < 5 {
                        jobs.lock().unwrap().push((i, tries + 1));
                    }
                    tokio::time::sleep(Duration::from_millis(400 * failed)).await;
                }
            }
        }
    };
    // A second and third round for parts put back when the other workers had already gone home.
    for _ in 0..3 {
        let workers: Vec<futures::future::BoxFuture<'_, ()>> = nodes.iter().flat_map(|n| (0..AT_ONCE).map(move |_| n.0)).map(|u| Box::pin(work(u)) as _).collect();
        futures::future::join_all(workers).await;
        if jobs.lock().unwrap().is_empty() || Instant::now() >= until {
            break;
        }
    }
    out.into_inner().unwrap()
}

/// The block nearest a time, between known (block, time) points; before the first one, by the pace just after it.
fn block_at(points: &[(u64, i64)], t: i64) -> u64 {
    let i = points.partition_point(|p| p.1 < t).clamp(1, points.len() - 1);
    let (a, b) = (points[i - 1], points[i]);
    let per = (b.0 as f64 - a.0 as f64) / (b.1 - a.1).max(1) as f64;
    (a.0 as f64 + (t - a.1) as f64 * per).round().max(1.0) as u64
}

/// Two blocks to ask for next when looking for the one at a time: the likely one, and the middle of what is left, which
/// halves the search also where the pace changes.
fn around_time(points: &[(u64, i64)], t: i64) -> [u64; 2] {
    let i = points.partition_point(|p| p.1 < t).clamp(1, points.len() - 1);
    [block_at(points, t), points[i - 1].0.midpoint(points[i].0)]
}

/// Puts newly seen (block, time) pairs among the known ones. One that does not fit between its neighbours came from
/// another block than asked, and is left out.
fn nearer(points: &mut Vec<(u64, i64)>, seen: impl Iterator<Item = (u64, i64)>) {
    for p in seen {
        let i = points.partition_point(|x| x.0 < p.0);
        if points.get(i).is_none_or(|x| x.0 > p.0 && x.1 >= p.1) && (i == 0 || points[i - 1].1 <= p.1) {
            points.insert(i, p);
        }
    }
}

/// The nodes of a chain that answer from `days` ago, and points in time to find blocks by. Each node is asked the
/// real question at ten blocks from then to now; the time in each answer shows whether it looked where it was told.
async fn keepers(http: &reqwest::Client, chain: i64, call: &Value, days: f64) -> Result<(Vec<Keeper>, Vec<(u64, i64)>), String> {
    let label = crate::portfolio::chain_label(chain);
    let head = |b: Option<u64>| async move {
        let tag = b.map(|b| format!("0x{b:x}")).unwrap_or_else(|| "latest".into());
        let v = crate::rpcpool::post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getBlockByNumber", "params": [tag, false] }), Duration::from_secs(8)).await.ok()?;
        let n = |k: &str| i64::from_str_radix(v["result"][k].as_str()?.trim_start_matches("0x"), 16).ok();
        Some((n("number")? as u64, n("timestamp")?))
    };
    let unread = || format!("{label} did not answer just now. Try again in a minute.");
    let (top, now) = head(None).await.ok_or_else(unread)?;
    let near = head(Some(top.saturating_sub(2000))).await.ok_or_else(unread)?;
    let first = now - (days * 86_400.0) as i64;
    let mut points = vec![near, (top, now)];
    // Not the newest blocks: another node may not have them yet.
    let end = block_at(&points, now - 45);
    let mut nodes: Vec<&'static str> = crate::rpcpool::nodes(chain);
    for (_, u) in KEEPERS.iter().filter(|k| k.0 == chain) {
        if !nodes.contains(u) {
            nodes.push(u);
        }
    }
    let mut good: Vec<Keeper> = nodes.iter().map(|u| (*u, TOGETHER)).collect();
    for _ in 0..5 {
        let start = block_at(&points, first).min(end - 1);
        let ask: Vec<Call> = (0..TOGETHER as u64).map(|i| (call.clone(), start + (end - start) * i / (TOGETHER as u64 - 1))).collect();
        let tried = futures::future::join_all(good.iter().map(|(u, size)| {
            let ask = &ask;
            async move {
                // One that refuses ten together may take three.
                for n in if *size == TOGETHER { vec![TOGETHER, 3] } else { vec![*size] } {
                    let some: Vec<Call> = if n == TOGETHER { ask.clone() } else { vec![ask[0].clone(), ask[4].clone(), ask[9].clone()] };
                    if let Ok(a) = ask_node(http, u, &some).await {
                        let seen: Option<Vec<(u64, i64)>> = some.iter().zip(&a).map(|(c, b)| Some((c.1, look_of(b.get(..LOOK)?)?.0))).collect();
                        let honest = seen.filter(|s| s.windows(2).all(|w| w[0].1 < w[1].1) && s[s.len() - 1].1 <= now);
                        return honest.map(|s| ((*u, n), s));
                    }
                }
                None
            }
        }))
        .await;
        let ok: Vec<(Keeper, Vec<(u64, i64)>)> = tried.into_iter().flatten().collect();
        let Some(seen) = ok.iter().map(|x| &x.1).max_by_key(|s| s.len()) else {
            return Err(format!("No free node of {label} keeps the state of {} days ago just now, so this cannot be measured there. Fewer days may work; lp_range_sim gives an estimate.", num(days)));
        };
        points = seen.clone();
        points.push((top, now));
        good = ok.iter().map(|x| x.0).collect();
        // Nodes that take ten at once, if there are any; else all of them, three at a time.
        if good.iter().any(|g| g.1 == TOGETHER) {
            good.retain(|g| g.1 == TOGETHER);
        }
        if (points[0].1 - first).abs() < 1200 {
            return Ok((good, points));
        }
    }
    Err(format!("The blocks of {label} from {} days ago could not be placed in time.", num(days)))
}

/// Pools of one kind at `count` moments over the last days, oldest first, without the moments no node answered and
/// those before a pool existed. One reading at a time per chain, so its nodes never get more than AT_ONCE requests
/// each from here.
pub async fn series(http: &reqwest::Client, chain: i64, pools: &[String], view: Option<&str>, days: f64, count: usize) -> Result<Vec<Vec<Look>>, String> {
    static TURN: LazyLock<Mutex<HashMap<i64, Arc<tokio::sync::Mutex<()>>>>> = LazyLock::new(Default::default);
    if pools.is_empty() || pools.len() * LOOK > 24_000 {
        return Err("too many pools at once".into());
    }
    let turn = Arc::clone(TURN.lock().unwrap().entry(chain).or_default());
    let Ok(_mine) = tokio::time::timeout(PATIENCE, turn.lock()).await else { return Err("Too many of these are being read on this chain right now. Try again in a minute.".into()) };
    let until = Instant::now() + PATIENCE;
    let call = json!({ "data": format!("0x{}", look_code(pools, view).iter().map(|b| format!("{b:02x}")).collect::<String>()) });
    let (nodes, points) = keepers(http, chain, &call, days).await?;
    let (t0, t1) = (points[0].1, points[points.len() - 2].1);
    let mut blocks: Vec<u64> = (0..=count as i64).map(|i| block_at(&points, t0 + (t1 - t0) * i / count as i64)).collect();
    blocks.dedup();
    Ok(at_blocks(http, &nodes, &points, &call, pools.len(), &blocks, until).await)
}

/// The same pools at `count` moments inside each of the given spans of time, oldest first, all in one list per pool.
/// For the few steps of a series that carry so much that two looks at their ends are not enough.
pub async fn closer(http: &reqwest::Client, chain: i64, pools: &[String], view: Option<&str>, spans: &[(i64, i64)], count: i64) -> Result<Vec<Vec<Look>>, String> {
    let Some(first) = spans.iter().map(|s| s.0).min() else { return Ok(vec![vec![]; pools.len()]) };
    if pools.is_empty() || pools.len() * LOOK > 24_000 {
        return Err("too many pools at once".into());
    }
    let call = json!({ "data": format!("0x{}", look_code(pools, view).iter().map(|b| format!("{b:02x}")).collect::<String>()) });
    let days = (chrono::Utc::now().timestamp() - first) as f64 / 86_400.0 + 0.1;
    let (nodes, mut points) = keepers(http, chain, &call, days).await?;
    let until = Instant::now() + PATIENCE;
    // Ten points in a month place a block within hours where the pace of the chain changes (Robinhood Chain), and a
    // span is two hours long: its ends are found first, each round nearer.
    for _ in 0..4 {
        let mut ends: Vec<u64> = spans.iter().flat_map(|s| [s.0, s.1]).flat_map(|t| around_time(&points, t)).filter(|b| points.iter().all(|p| p.0 != *b)).collect();
        ends.sort_unstable();
        ends.dedup();
        if ends.is_empty() {
            break;
        }
        let calls: Vec<Call> = ends.iter().map(|b| (call.clone(), *b)).collect();
        let got = ask_past(http, &nodes, &calls, until).await;
        nearer(&mut points, ends.iter().zip(&got).filter_map(|(b, g)| Some((*b, look_of(g.as_ref()?.get(..LOOK)?)?.0))));
    }
    let mut blocks: Vec<u64> = spans.iter().flat_map(|(a, b)| (1..=count).map(move |i| a + (b - a) * i / (count + 1))).map(|t| block_at(&points, t)).collect();
    blocks.sort_unstable();
    blocks.dedup();
    Ok(at_blocks(http, &nodes, &points, &call, pools.len(), &blocks, until).await)
}

async fn at_blocks(http: &reqwest::Client, nodes: &[Keeper], points: &[(u64, i64)], call: &Value, pools: usize, blocks: &[u64], until: Instant) -> Vec<Vec<Look>> {
    let calls: Vec<Call> = blocks.iter().map(|b| (call.clone(), *b)).collect();
    let got = ask_past(http, nodes, &calls, until).await;
    let mut out: Vec<Vec<Look>> = vec![Vec::with_capacity(got.len()); pools];
    let mut before = i64::MIN;
    for (b, block) in got.iter().zip(blocks) {
        let Some(b) = b.as_ref().filter(|b| b.len() == LOOK * pools) else { continue };
        let Some((at, _)) = look_of(&b[..LOOK]) else { continue };
        // From another block than asked: left out like one not answered.
        let due = points.windows(2).find(|w| w[1].0 >= *block).map(|w| w[0].1 - 60..=w[1].1 + 60);
        if due.is_none_or(|d| !d.contains(&at)) || at <= before {
            continue;
        }
        before = at;
        for (o, c) in out.iter_mut().zip(b.chunks(LOOK)) {
            o.extend(look_of(c).and_then(|x| x.1));
        }
    }
    out
}

/// The same pools now, for chains whose nodes forget: realapr.rs collects these day by day.
pub async fn now(http: &reqwest::Client, chain: i64, pools: &[String], view: Option<&str>) -> Option<Vec<Option<Look>>> {
    let data = format!("0x{}", look_code(pools, view).iter().map(|b| format!("{b:02x}")).collect::<String>());
    let v = crate::rpcpool::post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_call", "params": [{ "data": data }, "latest"] }), Duration::from_secs(10)).await.ok()?;
    let b = crate::launchpads::unhex(v["result"].as_str()?);
    (b.len() == LOOK * pools.len()).then(|| b.chunks(LOOK).map(|c| look_of(c).and_then(|x| x.1)).collect())
}

/// Tokens, decimals, symbols and tick spacing.
async fn meta(http: &reqwest::Client, chain: i64, pool: &str) -> Result<Meta, String> {
    let sel = |s: &str| crate::launchpads::unhex(&crate::launchpads::selector(s));
    let ask = |to: &str, s: &str| (to.to_string(), sel(s));
    let word = |b: &Option<Vec<u8>>| b.as_ref().filter(|b| b.len() >= 32).map(|b| U256::from_be_slice(&b[..32]));
    let addr = |b: &[u8]| format!("0x{}", b[12..32].iter().map(|x| format!("{x:02x}")).collect::<String>());
    let step = |w: U256| i32::try_from(w).ok().filter(|s| *s > 0);
    let (tokens, spacing, slipstream, hooks) = if pool.len() == 66 {
        let (manager, _) = crate::positions::v4_of(chain).ok_or("Uniswap V4 is not read on this chain yet.")?;
        let mut d = sel("poolKeys(bytes25)");
        d.extend(crate::launchpads::unhex(&pool[..52]));
        d.extend([0u8; 7]);
        let r = crate::positions::mc(http, chain, &[(manager.to_string(), d)]).await;
        let key = r[0].as_ref().filter(|b| b.len() >= 160 && b[64..160].iter().any(|x| *x != 0));
        let Some((b, s)) = key.and_then(|b| Some((b, step(U256::from_be_slice(&b[96..128]))?))) else { return Err("The coins of this Uniswap V4 pool could not be read: nobody opened a position in it through Uniswap's own contract, or the chain did not answer.".into()) };
        ([addr(&b[..32]), addr(&b[32..64])], s, false, b[128..160].iter().any(|x| *x != 0))
    } else {
        let r = crate::positions::mc(http, chain, &["token0()", "token1()", "tickSpacing()", "slot0()", "feeGrowthGlobal0X128()"].map(|s| ask(pool, s))).await;
        let token = |i: usize| r[i].as_ref().filter(|b| b.len() == 32).map(|b| addr(b));
        let (Some(t0), Some(t1), Some(s), Some(slot0), Some(_)) = (token(0), token(1), word(&r[2]).and_then(step), &r[3], &r[4]) else {
            return Err("This address does not answer like a Uniswap V3 style pool (Uniswap V3, Pancake V3, Sushi V3, Slipstream), or the chain did not answer. V2 style and Solana pools are not covered.".into());
        };
        ([t0, t1], s, slot0.len() == 192, false)
    };
    // A V4 pool can hold the chain's own coin, which has no contract to ask.
    const OWN: &str = "0x0000000000000000000000000000000000000000";
    let (dec, sym) = futures::join!(async { crate::positions::mc(http, chain, &[ask(&tokens[0], "decimals()"), ask(&tokens[1], "decimals()")]).await }, crate::poolsync::symbols(http, chain, &tokens));
    let decimal = |i: usize| if tokens[i] == OWN { Some(18) } else { word(&dec[i]).and_then(|w| i32::try_from(w).ok()).filter(|d| (0..=36).contains(d)) };
    let (Some(d0), Some(d1)) = (decimal(0), decimal(1)) else { return Err("The decimals of this pool's coins could not be read. Try again in a minute.".into()) };
    let name = |i: usize| if tokens[i] == OWN { crate::poolsync::native_symbol(chain).to_string() } else { sym.get(&tokens[i]).cloned().unwrap_or_else(|| format!("token{i}")) };
    Ok(Meta { symbols: [name(0), name(1)], decimals: [d0, d1], spacing, slipstream, hooks, tokens })
}

async fn past(http: &reqwest::Client, chain: i64, pool: &str, days: f64) -> Result<Arc<Past>, String> {
    type Key = (i64, String, u32);
    static CACHE: LazyLock<Mutex<HashMap<Key, (Instant, Arc<Past>)>>> = LazyLock::new(Default::default);
    let key = (chain, pool.to_string(), days as u32);
    if let Some(p) = CACHE.lock().unwrap().get(&key).filter(|x| x.0.elapsed() < KEEP) {
        return Ok(Arc::clone(&p.1));
    }
    let meta = meta(http, chain, pool).await?;
    let asked = ((days * 24.0) as usize).clamp(LEAST_LOOKS, MOST_LOOKS);
    let view = if pool.len() == 66 { crate::positions::v4_of(chain).map(|v| v.1) } else { None };
    let list = [pool.to_string()];
    let (looks, map) = futures::join!(series(http, chain, &list, view, days, asked), async { if view.is_none() { crate::poolmap::whole(http, chain, pool, meta.spacing, None).await } else { None } });
    let looks = looks?.remove(0);
    if looks.len() < 2 {
        return Err("This pool did not exist yet in that time, or its past could not be read.".into());
    }
    let p = Arc::new(Past { meta, looks, asked: asked + 1, map: map.filter(|m| m.ticks.len() <= 20_000) });
    let mut c = CACHE.lock().unwrap();
    c.retain(|_, x| x.0.elapsed() < KEEP);
    if c.len() >= KEPT && let Some(k) = c.iter().min_by_key(|x| x.1.0).map(|x| x.0.clone()) {
        c.remove(&k);
    }
    c.insert(key, (Instant::now(), Arc::clone(&p)));
    Ok(p)
}

// ---- counting ----

fn root(tick: i32) -> f64 {
    1.0001f64.powf(f64::from(tick) / 2.0)
}

/// What one unit of liquidity between two ticks holds at a price, in smallest units.
fn holds(sqrt: f64, lo: i32, hi: i32) -> (f64, f64) {
    let (a, b) = (root(lo), root(hi));
    let s = sqrt.clamp(a, b);
    (1.0 / s - 1.0 / b, s - a)
}

/// How much a counter grew between two looks, for one unit of liquidity.
fn grew(a: U256, b: U256) -> f64 {
    Some(b.wrapping_sub(a)).filter(|d| *d < U256::MAX >> 1).map_or(0.0, |d| f64::from(d) / 2f64.powi(128))
}

/// Whether the fee counters leapt between two looks without the money behind it. The counters say what ONE unit of
/// liquidity earned, so a trade of a few cents through empty ticks moves them as far as millions in a full pool.
///
/// Such a trade gives itself away. A price going up pays its fee in token1, going down in token0, and per unit of
/// liquidity each is the fee times the way the price went. So counter1 / counter0 is the average price at which the
/// fees were paid. Trading near the pool's price gives that price, however heavy: in the crash of 2026-12-04 the
/// average was at most 18% off. A sweep to 400 times the price and back gives
/// something else. More than AWAY from both ends is a leap. What a plain move from one end to the other can explain,
/// with fees up to ONE_WAY, is taken off first, and DUST is let through.
///
/// Two more are leaps whatever the average: more than LEAP of what full range liquidity is worth in one step, and
/// more than a fiftieth of that while the pool went from nearly empty to full or back (EMPTY times), because then
/// nobody knows how much liquidity shared the fees.
pub fn leapt(a: &Look, b: &Look) -> bool {
    const LEAP: f64 = 0.05;
    const AWAY: f64 = 1.25;
    const ONE_WAY: f64 = 0.03;
    const DUST: f64 = 1e-5;
    const EMPTY: f64 = 200.0;
    let (g0, g1) = (grew(a.g0, b.g0), grew(a.g1, b.g1));
    let size = (g0 * b.sqrt * b.sqrt + g1) / (2.0 * b.sqrt);
    let (low, high) = (a.sqrt.min(b.sqrt), a.sqrt.max(b.sqrt));
    let moved = ONE_WAY * (high - low);
    let elsewhere = g1 > g0 * high * high * AWAY + moved || g0 * low * low / AWAY > g1 + moved;
    let emptied = a.liquidity.min(b.liquidity) * EMPTY < a.liquidity.max(b.liquidity);
    size > LEAP || (size > DUST && elsewhere) || (size > LEAP / 50.0 && emptied)
}

/// Fees `mine` units of liquidity between two ticks collected over the looks (token0, token1), and the share of the
/// time in range. Between two looks of which only one is in range, half counts. `joins`: the liquidity comes on top of
/// what the pool had, so it takes its share of the same fees instead of adding to them.
///
/// A step in which the counters leapt is left out (last number: how many). A trade that swept the price through empty
/// ticks and back does that: 70 cbBTC of "fees" in a small Uniswap V4 pool. Those were earned far outside any range
/// somebody would have been in.
fn collected(looks: &[Look], lo: i32, hi: i32, mine: f64, joins: bool) -> ((f64, f64), f64, usize) {
    let (mut fees, mut inside, mut all, mut leaps) = ((0.0, 0.0), 0.0, 0.0, 0);
    for w in looks.windows(2) {
        let within: Vec<&Look> = w.iter().filter(|l| (lo..hi).contains(&l.tick)).collect();
        let part = within.len() as f64 / 2.0;
        let time = (w[1].at - w[0].at) as f64;
        all += time;
        inside += part * time;
        if within.is_empty() {
            continue;
        }
        let (d0, d1) = (grew(w[0].g0, w[1].g0), grew(w[0].g1, w[1].g1));
        if leapt(&w[0], &w[1]) {
            leaps += 1;
            continue;
        }
        let others = within.iter().map(|l| l.liquidity).sum::<f64>() / within.len() as f64;
        let share = if joins { others / (others + mine) } else { 1.0 };
        fees.0 += d0 * mine * part * share;
        fees.1 += d1 * mine * part * share;
    }
    (fees, if all > 0.0 { inside / all } else { 0.0 }, leaps)
}

/// A range over the looks, opened at the first and never moved: everything in token1 at the last price, for `mine`
/// units of liquidity.
pub struct Run {
    pub fees: f64,
    pub end: f64,
    pub hold: f64,
    pub inside: f64,
    pub days: f64,
    /// Steps left out because the counters leapt.
    pub leaps: usize,
}

impl Run {
    pub fn of(looks: &[Look], lo: i32, hi: i32, mine: f64, joins: bool) -> Option<Run> {
        let (first, last) = (looks.first()?, looks.last()?);
        let days = (last.at - first.at) as f64 / 86_400.0;
        let worth = |(a, b): (f64, f64)| (a * last.sqrt * last.sqrt + b) * mine;
        let (fees, inside, leaps) = collected(looks, lo, hi, mine, joins);
        let hold = worth(holds(first.sqrt, lo, hi));
        (days > 0.0 && hold > 0.0).then(|| Run { fees: fees.0 * last.sqrt * last.sqrt + fees.1, end: worth(holds(last.sqrt, lo, hi)), hold, inside, days, leaps })
    }
    /// Fees a year against the two coins just kept: the same figure in any currency.
    pub fn apr(&self) -> f64 {
        self.fees / self.hold / self.days * 36_500.0
    }
    /// The whole result against just keeping the coins, in % over the period.
    pub fn net(&self) -> f64 {
        (self.end + self.fees - self.hold) / self.hold * 100.0
    }
    pub fn in_range(&self) -> f64 {
        (self.inside * 1000.0).round() / 10.0
    }
}

/// Ticks around a price at a tick, `pct` each way; 100 and more is the full range.
pub fn around(sqrt: f64, pct: f64) -> (i32, i32) {
    if pct >= 100.0 {
        return (-887_272, 887_272);
    }
    let t = |r: f64| ((sqrt * sqrt * r).ln() / 1.0001f64.ln()).round().clamp(-887_272.0, 887_271.0) as i32;
    let lo = t(1.0 - pct / 100.0);
    (lo, t(1.0 + pct / 100.0).max(lo + 1))
}

/// Dollars per whole token1 at the first and the last look, and how that is known.
fn dollars(m: &Meta, chain: i64, first: f64, last: f64) -> (f64, f64, &'static str) {
    let live = crate::prices::usd_of(&[(chain, m.tokens[0].clone()), (chain, m.tokens[1].clone())]);
    let usd = |i: usize| live.get(&(chain, m.tokens[i].clone())).copied();
    // Coins that stay at a dollar, not ones that grow (sUSDe): those take their live price.
    let dollar = |i: usize| match usd(i) {
        Some(p) => crate::pools::is_usd_stable(&m.symbols[i]) && (p - 1.0).abs() < 0.02,
        None => ["USDC", "USDT", "DAI", "USDS", "USDBC", "USD₮0", "USDT0", "USDC.E", "USDG", "FDUSD", "PYUSD"].contains(&m.symbols[i].to_uppercase().as_str()),
    };
    if dollar(1) {
        (1.0, 1.0, "dollar")
    } else if dollar(0) {
        (1.0 / first, 1.0 / last, "dollar")
    } else if let Some(p) = usd(1).or_else(|| usd(0).map(|p| p / last)) {
        (p, p, "today")
    } else {
        (1.0, 1.0, "unknown")
    }
}

/// A range asked for: its name, how far it goes each way at the start in %, and its ticks.
struct Range {
    name: String,
    lo: i32,
    hi: i32,
}

/// Ticks for two prices (token1 per token0, whole tokens), on the pool's grid.
fn ticks(m: &Meta, low: f64, high: f64) -> (i32, i32) {
    let raw = 10f64.powi(m.decimals[1] - m.decimals[0]);
    let edge = 887_272 / m.spacing * m.spacing;
    let t = |p: f64| ((p * raw).ln() / 1.0001f64.ln() / f64::from(m.spacing)).round().clamp(-1e6, 1e6) as i32 * m.spacing;
    let lo = if low > 0.0 { t(low).clamp(-edge, edge - m.spacing) } else { -edge };
    let hi = if high.is_finite() { t(high).clamp(lo + m.spacing, edge) } else { edge };
    (lo, hi)
}

fn count(p: &Past, chain: i64, amount: f64, ranges: &[Range]) -> Value {
    let (m, first, last) = (&p.meta, &p.looks[0], &p.looks[p.looks.len() - 1]);
    let whole = 10f64.powi(m.decimals[0] - m.decimals[1]);
    let price = |l: &Look| l.sqrt * l.sqrt * whole;
    let (usd_then, usd_now, known) = dollars(m, chain, price(first), price(last));
    let days = (last.at - first.at) as f64 / 86_400.0;
    // Smallest units of token1 for a dollar.
    let (one_then, one_now) = (10f64.powi(m.decimals[1]) / usd_then, 10f64.powi(m.decimals[1]) / usd_now);
    let sig = |x: f64| {
        let d = 7 - x.log10().ceil().clamp(-300.0, 300.0) as i32;
        if x > 0.0 && d.abs() < 300 { num((x * 10f64.powi(d)).round() / 10f64.powi(d)) } else { num(x) }
    };
    let full = |t: i32| t.abs() > 887_272 - m.spacing;
    let mut leaps = 0;
    let rows: Vec<Value> = ranges
        .iter()
        .filter_map(|r| {
            let (x, y) = holds(first.sqrt, r.lo, r.hi);
            let mine = amount * one_then / (x * first.sqrt * first.sqrt + y);
            // Without a dollar price the amount cannot be compared with the pool's own liquidity.
            let run = Run::of(&p.looks, r.lo, r.hi, mine, known != "unknown")?;
            let usd = |v: f64| num(round2(v / one_now));
            let away = |t: i32| if full(t) { Value::Null } else { num(round2((1.0001f64.powi(t) / (first.sqrt * first.sqrt) - 1.0) * 100.0)) };
            let mut v = json!({
                "range": r.name, "lowPct": away(r.lo), "highPct": away(r.hi),
                "lowerPrice": if full(r.lo) { json!(0) } else { sig(1.0001f64.powi(r.lo) * whole) }, "upperPrice": if full(r.hi) { Value::Null } else { sig(1.0001f64.powi(r.hi) * whole) },
                "inRangePct": num(run.in_range()), "inRangeAtEnd": (r.lo..r.hi).contains(&last.tick),
                "feesUsd": usd(run.fees), "aprPct": num(round2(run.apr())),
                "positionUsd": usd(run.end), "endValueUsd": usd(run.end + run.fees),
                "holdValueUsd": usd(run.hold), "vsHoldUsd": usd(run.end + run.fees - run.hold), "netPct": num(round2(run.net())),
                "days": num((days * 10.0).round() / 10.0), "measured": true,
            });
            leaps = leaps.max(run.leaps);
            if let Some(map) = p.map.as_ref().filter(|_| known != "unknown") {
                let (a, b) = map.holds(r.lo, r.hi);
                v["othersInRangeNowUsd"] = num(((a * last.sqrt * last.sqrt + b) / one_now).round());
            }
            Some(v)
        })
        .collect();
    let best = rows.iter().max_by(|a, b| a["netPct"].as_f64().unwrap_or(f64::MIN).total_cmp(&b["netPct"].as_f64().unwrap_or(f64::MIN))).map(|r| r["range"].clone());
    let day = |t: i64| chrono::DateTime::from_timestamp(t, 0).map(|d| d.format("%Y-%m-%dT%H:%M:%SZ").to_string());
    let every = (last.at - first.at) as f64 / (p.looks.len() - 1) as f64 / 60.0;
    let mut notes = vec![
        format!("Measured from the pool's own fee counters at {} past moments, one every {} minutes. Moves in and out of a range between two of them are not seen, so narrow ranges are less exact.", p.looks.len(), every.round()),
        "Not counted: gas, the swap into the two coins, moving the range when the price leaves it, and extra rewards (farms, Merkl).".into(),
        "The position is opened once at the start and never moved. holdValueUsd is the same two coins just kept in the wallet; aprPct is fees a year against that value; netPct is the whole result against it, over the period.".into(),
        "endValueUsd is the position plus its fees, both at the last price. The past does not promise the future. Not financial advice.".into(),
    ];
    if p.looks.len() < p.asked {
        notes.push(format!("{} of {} moments could not be read or came before the pool started. The counters bridge the gaps, but time in range is less exact.", p.asked - p.looks.len(), p.asked));
    }
    if leaps > 0 {
        notes.push(format!("{leaps} steps were left out: the fee counters leapt there as they do when a trade sweeps the price through ticks without liquidity, which no normal range earns from."));
    }
    match known {
        "today" => notes.push(format!("No dollar coin in this pool: {} is counted at today's dollar price the whole time, so its own move against the dollar is not in these figures. aprPct and netPct are not affected.", m.symbols[1])),
        "unknown" => notes.push("No dollar price for these coins: the amounts are shares of your amount, and the effect of your own money on the pool's fees is not taken off.".into()),
        _ => {}
    }
    if m.slipstream {
        notes.push("On this pool fees go to positions that are not staked. A staked position gives its fees to the voters and earns the DEX's own coin instead, which is not counted here.".into());
    }
    if m.hooks {
        notes.push("This pool runs a hook, extra code that can take its own fees or change what a position gets. Only the pool's own fee counters are measured.".into());
    }
    json!({
        "pair": m.symbols.join("-"), "amountUsd": num(amount), "days": num((days * 100.0).round() / 100.0), "from": day(first.at), "to": day(last.at),
        "startPrice": sig(price(first)), "endPrice": sig(price(last)), "priceChangePct": num(round2((price(last) / price(first) - 1.0) * 100.0)),
        "priceIs": format!("{} per {}", m.symbols[1], m.symbols[0]),
        "momentsRead": p.looks.len(), "momentsAsked": p.asked, "ranges": rows, "bestAgainstHolding": best, "notes": notes,
    })
}

// ---- the tool ----

pub fn definition(read: &Value) -> Value {
    json!({ "name": "lp_history", "title": "What an LP range really earned",
        "description": "What an amount in a price range of a pool would have earned over the last days, measured from the pool's own fee counters at many past blocks: time in range, fees, end value, the value of only holding, and the difference, for several range widths side by side or for your own lower and upper price. The past, not a forecast (lp_range_sim estimates ahead). Uniswap V3 and V4, Pancake V3, Sushi V3 and Slipstream pools on chains whose free nodes keep old state, Ethereum, Base, BNB Chain and Arbitrum among them. Takes some seconds.",
        "inputSchema": { "type": "object", "properties": {
            "pool": { "type": "string", "description": "Pool address or Uniswap V4 pool id, or a pool key like base:0x..." },
            "chain": { "type": "string", "description": "Chain name or id; not needed with a pool key." },
            "amountUsd": { "type": "number", "description": "Default 1000." },
            "days": { "type": "number", "minimum": 1, "maximum": 30, "description": "How many days back, 1 to 30. Default 7." },
            "rangesPct": { "type": "array", "items": { "type": "number" }, "description": "Half widths around the price at the start, in %, up to 8, e.g. [2, 5, 20]; 100 or more for full range. Default [2, 5, 10, 20, 50]." },
            "lowerPrice": { "type": "number", "description": "Your own range instead: lower price, second token per first token as pool_price gives it (price1Per0). Give upperPrice too." },
            "upperPrice": { "type": "number" }
        }, "required": ["pool"] }, "annotations": read })
}

/// Widths as a list, or over GET as "2,5,10".
fn widths(v: Option<&Value>) -> Result<Option<Vec<f64>>, ToolError> {
    let list: Vec<Option<f64>> = match v {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Array(a)) => a.iter().map(Value::as_f64).collect(),
        Some(Value::Number(n)) => vec![n.as_f64()],
        Some(Value::String(s)) => s.trim_matches(['[', ']']).split(',').map(|x| x.trim().parse().ok()).collect(),
        _ => return Err(bad("rangesPct must be a list of numbers")),
    };
    match list.into_iter().collect::<Option<Vec<f64>>>() {
        Some(l) if (1..=8).contains(&l.len()) && l.iter().all(|x| *x > 0.0 && x.is_finite()) => Ok(Some(l)),
        _ => Err(bad("rangesPct must be 1 to 8 numbers above 0")),
    }
}

pub async fn lp_history(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let raw = opt_str(a, "pool")?.ok_or_else(|| bad("pool is required"))?;
    let (chain, id) = match raw.split_once(':') {
        Some((c, i)) => (c.to_string(), i.trim().to_lowercase()),
        None => (opt_str(a, "chain")?.ok_or_else(|| bad("chain is required (or a pool key like base:0x...)"))?, raw.trim().to_lowercase()),
    };
    let cid = crate::pools::chain_name_id(&chain).filter(|c| crate::rpcpool::has_chain(*c)).ok_or_else(|| bad(format!("\"{chain}\" is not an EVM chain this can read")))?;
    if !matches!(id.len(), 42 | 66) || !id.starts_with("0x") || !id[2..].bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad("pool must be a pool address or a Uniswap V4 pool id; Solana pools are not covered"));
    }
    let amount = opt_num(a, "amountUsd")?.unwrap_or(1000.0);
    if !(1.0..=1e9).contains(&amount) {
        return Err(bad("amountUsd must be from 1 to 1000000000"));
    }
    let days = opt_num(a, "days")?.unwrap_or(7.0);
    if days.fract() != 0.0 || !(1.0..=MAX_DAYS).contains(&days) {
        return Err(bad("days must be a whole number from 1 to 30"));
    }
    let own = match (opt_num(a, "lowerPrice")?, opt_num(a, "upperPrice")?) {
        (None, None) => None,
        (Some(l), Some(u)) if l > 0.0 && u > l => Some((l, u)),
        _ => return Err(bad("lowerPrice and upperPrice go together, the upper one above the lower one, both above 0")),
    };
    let asked = widths(a.get("rangesPct"))?;
    let p = past(http, cid, &id, days).await.map_err(ToolError)?;
    let start = p.looks[0].sqrt.powi(2) * 10f64.powi(p.meta.decimals[0] - p.meta.decimals[1]);
    let mut ranges: Vec<Range> = Vec::new();
    if let Some((l, u)) = own {
        let (lo, hi) = ticks(&p.meta, l, u);
        ranges.push(Range { name: "your prices".into(), lo, hi });
    }
    for w in asked.or_else(|| own.is_none().then(|| vec![2.0, 5.0, 10.0, 20.0, 50.0])).into_iter().flatten() {
        let (lo, hi) = if w >= 100.0 { ticks(&p.meta, 0.0, f64::INFINITY) } else { ticks(&p.meta, start * (1.0 - w / 100.0), start * (1.0 + w / 100.0)) };
        ranges.push(Range { name: if w >= 100.0 { "full range".into() } else { format!("±{}%", num(w)) }, lo, hi });
    }
    let mut v = count(&p, cid, amount, &ranges);
    v["pool"] = json!(id);
    v["chain"] = json!(crate::portfolio::chain_label(cid));
    v["chainId"] = json!(cid);
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(at: i64, tick: i32, g: u64) -> Look {
        Look { at, sqrt: root(tick), tick, liquidity: 1000.0, g0: U256::ZERO, g1: U256::from(g) << 120 }
    }
    fn meta() -> Meta {
        Meta { symbols: ["WETH".into(), "USDC".into()], tokens: ["0xa".into(), "0xb".into()], decimals: [18, 6], spacing: 10, slipstream: false, hooks: false }
    }

    #[test]
    fn a_step_is_found_where_the_pace_of_a_chain_changes() {
        // Ten blocks a second for the first half, one a second after it.
        let time = |b: u64| if b < 1_000_000 { b as i64 / 10 } else { 100_000 + (b - 1_000_000) as i64 };
        let mut points = vec![(0, 0), (1_100_000, time(1_100_000))];
        let want = 60_000;
        assert!((time(block_at(&points, want)) - want).abs() > 3600);
        for _ in 0..4 {
            let b = around_time(&points, want);
            nearer(&mut points, b.map(|b| (b, time(b))).into_iter());
        }
        assert!((time(block_at(&points, want)) - want).abs() < 600, "{points:?}");
        // From another block than asked, or known already: left out.
        let n = points.len();
        nearer(&mut points, [(1, 90_000), (1_099_999, 5), (0, 0)].into_iter());
        assert_eq!(points.len(), n);
    }

    #[test]
    fn the_question_is_built_and_read() {
        let one = "0xd0b53d9277642d899df5c87a3966a349a798f224".to_string();
        assert!(look_code(&[one.clone()], None).len() < 400);
        assert_eq!(look_code(&[one.clone(), one.clone()], None).len() - look_code(&[one.clone()], None).len(), 32);
        assert!(look_code(&[format!("0x{}", "ab".repeat(32))], Some(&one)).len() < 400);
        let mut b = vec![0u8; 128];
        b[63] = 77;
        assert!(matches!(look_of(&b), Some((77, None))));
        b[8] = 1;
        b[19] = 1; // 2^96
        b[9..12].copy_from_slice(&[0xff, 0xff, 0xfb]);
        b[47] = 5;
        b[95] = 3;
        let l = look_of(&b).unwrap().1.unwrap();
        assert_eq!((l.at, l.tick, l.sqrt, l.liquidity, l.g0, l.g1), (77, -5, 1.0, 5.0, U256::from(3), U256::ZERO));
        assert!(look_of(&b[..127]).is_none());
    }

    #[test]
    fn fees_count_only_in_range() {
        // In, in, out, out: all of the first step, half of the second, none of the third.
        // Trades pay in both coins, here as much in each: the price is about 1.
        let look = |s: i64, t: i32, g: u64| { let l = look(s, t, g); Look { g0: l.g1 >> 4, g1: l.g1 >> 4, ..l } };
        let l = [look(0, 0, 0), look(100, 5, 10), look(200, 50, 30), look(300, 60, 70)];
        let ((a, b), t, leaps) = collected(&l, -10, 10, 1000.0, false);
        assert_eq!((a, b, t, leaps), (b, 20_000.0 / 4096.0, 0.5, 0));
        // As much again as the pool had: half of the same fees.
        assert_eq!(collected(&l, -10, 10, 1000.0, true).0.1, 10_000.0 / 4096.0);
        // Counters wrap around and never run backwards.
        let w = [Look { g1: U256::MAX, ..look(0, 0, 0) }, Look { g0: U256::from(1u8) << 120, g1: U256::from(1u8) << 120, ..look(1, 0, 0) }];
        assert!((collected(&w, -10, 10, 256.0, false).0.1 - 1.0).abs() < 1e-9);
        // A leap of 20% of the value in one step is no fee income.
        let c = collected(&[look(0, 0, 0), look(1, 0, 1030), look(2, 0, 1040)], -10, 10, 409.6, false);
        assert!((c.0.1 - 1.0).abs() < 1e-9 && c.2 == 1);
        let back = [look(0, 0, 5), look(1, 0, 4)];
        assert_eq!(collected(&back, -10, 10, 1.0, false).0.1, 0.0);
    }

    #[test]
    fn blocks_are_found_by_time() {
        let p = [(100, 1000), (200, 1100), (400, 1150)];
        assert_eq!((block_at(&p, 1050), block_at(&p, 1125), block_at(&p, 900), block_at(&p, 1150)), (150, 300, 1, 400));
    }

    #[test]
    fn prices_become_ticks_on_the_grid() {
        let m = meta();
        let (lo, hi) = ticks(&m, 1500.0, 1700.0);
        assert!(lo % 10 == 0 && hi % 10 == 0 && lo < hi);
        let back = |t: i32| 1.0001f64.powi(t) * 1e12;
        assert!((back(lo) / 1500.0 - 1.0).abs() < 0.001 && (back(hi) / 1700.0 - 1.0).abs() < 0.001);
        assert_eq!(ticks(&m, 0.0, f64::INFINITY), (-887_270, 887_270));
        // Narrower than one step of the grid is still one step.
        assert_eq!({ let (a, b) = ticks(&m, 1600.0, 1600.01); b - a }, 10);
        assert_eq!((around(1.0, 100.0), around(1.0, 10.0)), ((-887_272, 887_272), (-1054, 953)));
    }

    #[test]
    fn a_quiet_price_keeps_the_money_and_adds_the_fees() {
        let t = ((1600.0f64 * 1e-12).ln() / 1.0001f64.ln()) as i32;
        // Fees in both coins, worth the same: 1,600 dollars a coin is 1.6e-9 in smallest units.
        let at = |s: i64, g: u64| Look { g0: (U256::from(g) << 100) * U256::from(625_000_000u64), g1: U256::from(g) << 100, liquidity: 1e18, ..look(s, t, 0) };
        let p = Past { meta: meta(), looks: vec![at(0, 0), at(86_400, 100)], asked: 2, map: None };
        let (lo, hi) = ticks(&p.meta, 1440.0, 1760.0);
        let v = count(&p, 8453, 1000.0, &[Range { name: "x".into(), lo, hi }, Range { name: "off".into(), lo: hi, hi: hi + 100 }]);
        let r = &v["ranges"][0];
        assert_eq!((r["positionUsd"].as_f64(), r["holdValueUsd"].as_f64(), r["inRangePct"].as_f64()), (Some(1000.0), Some(1000.0), Some(100.0)));
        let fees = r["feesUsd"].as_f64().unwrap();
        assert!(fees > 0.0 && (r["vsHoldUsd"].as_f64().unwrap() - fees).abs() < 0.011, "{v}");
        assert_eq!((v["ranges"][1]["feesUsd"].as_f64(), &v["bestAgainstHolding"]), (Some(0.0), &json!("x")));
    }

    #[test]
    fn widths_from_a_list_or_text() {
        assert_eq!(widths(Some(&json!("2, 5"))).ok().unwrap(), Some(vec![2.0, 5.0]));
        assert_eq!(widths(Some(&json!([10]))).ok().unwrap(), Some(vec![10.0]));
        assert!(widths(Some(&json!([0]))).is_err() && widths(Some(&json!("a"))).is_err() && widths(None).is_ok_and(|w| w.is_none()));
    }

    /// Real positions: fees counted from the looks against what collect() itself says at both ends.
    /// c test lphistory::tests::real_positions_live -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn real_positions_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        let sel = |s: &str| crate::launchpads::unhex(&crate::launchpads::selector(s));
        let hex = |b: &[u8]| format!("0x{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>());
        let list = [
            (8453i64, "0x03a520b32c04bf3beef7beb72e919cf822ed34f1", "0xd0b53d9277642d899df5c87a3966a349a798f224", 500u64),
            (1, "0xc36442b4a4522e871399cd717abdd847ab11fe88", "0x88e6a0c2ddd26feeb64f039a2c41296fcb3f5640", 500),
            (42161, "0xc36442b4a4522e871399cd717abdd847ab11fe88", "0xc6962004f452be9203591991d15f6b388e09e8d0", 500),
            (56, "0x46a15b0b27311cedf172ab29e4f4766fbe7f4364", "0x36696169c63e42cd08ce11f5deebbcebae652050", 500),
        ];
        let days: f64 = std::env::var("DAYS").ok().and_then(|d| d.parse().ok()).unwrap_or(1.0);
        // CHAIN: only that one.
        let only: Option<i64> = std::env::var("CHAIN").ok().and_then(|c| c.parse().ok());
        for (chain, npm, pool, fee) in list {
            if only.is_some_and(|c| c != chain) {
                continue;
            }
            let t = Instant::now();
            let m = super::meta(&http, chain, pool).await.unwrap();
            let l = match series(&http, chain, &[pool.to_string()], None, days, MOST_LOOKS).await {
                Ok(mut l) => l.remove(0),
                Err(e) => { println!("{chain}: {e}"); continue }
            };
            let took = t.elapsed();
            // The same nodes, and exact looks at the two blocks collect() is asked at.
            let call = json!({ "data": hex(&look_code(&[pool.to_string()], None)) });
            let (nodes, points) = keepers(&http, chain, &call, days).await.unwrap();
            let (b0, b1) = (block_at(&points, l[0].at + 60), block_at(&points, l[l.len() - 1].at - 60));
            let ends = ask_past(&http, &nodes, &[(call.clone(), b0), (call.clone(), b1)], Instant::now() + PATIENCE).await;
            let end = |i: usize| ends[i].as_ref().and_then(|b| look_of(b)?.1);
            let (Some(e0), Some(e1)) = (end(0), end(1)) else { println!("{chain}: the ends were not read"); continue };
            let between = l.iter().filter(|x| x.at > e0.at && x.at < e1.at).cloned();
            let l: Vec<Look> = std::iter::once(e0.clone()).chain(between).chain(std::iter::once(e1.clone())).collect();
            let far = || Instant::now() + Duration::from_secs(40);
            let num32 = |n: u64| { let mut w = [0u8; 32]; w[24..].copy_from_slice(&n.to_be_bytes()); w };
            let to = |d: Vec<u8>, b: u64| (json!({ "to": npm, "data": hex(&d) }), b);
            let word = |b: &[u8], i: usize| U256::from_be_slice(&b[32 * i..32 * i + 32]);
            let total = word(ask_past(&http, &nodes, &[to(sel("totalSupply()"), b0)], far()).await[0].as_ref().unwrap(), 0).to::<u64>();
            let step = if days > 1.0 { 25 } else { 1 };
            let calls: Vec<Call> = (0..if chain == 42161 { 600 } else { 2400 }).map(|i| { let mut d = sel("tokenByIndex(uint256)"); d.extend(num32(total - 1 - i * step)); to(d, b0) }).collect();
            let ids: Vec<U256> = ask_past(&http, &nodes, &calls, far()).await.iter().flatten().map(|b| word(b, 0)).collect();
            let info = |id: &U256, b: u64| { let mut d = sel("positions(uint256)"); d.extend(id.to_be_bytes::<32>()); to(d, b) };
            let calls: Vec<Call> = ids.iter().map(|i| info(i, b0)).collect();
            let then = ask_past(&http, &nodes, &calls, far()).await;
            let side = |b: &[u8], i: usize| hex(&b[32 * i + 12..32 * i + 32]);
            let mine: Vec<(U256, i32, i32, U256, Vec<u8>)> = ids.iter().zip(&then).filter_map(|(id, b)| {
                let b = b.as_ref().filter(|b| b.len() == 384)?;
                let tick = |i: usize| i32::from_be_bytes(b[32 * i + 28..32 * i + 32].try_into().unwrap());
                (side(b, 2) == m.tokens[0] && side(b, 3) == m.tokens[1] && word(b, 4) == U256::from(fee) && !word(b, 7).is_zero() && (tick(5)..tick(6)).contains(&e0.tick)).then(|| (*id, tick(5), tick(6), word(b, 7), b[256..].to_vec()))
            }).take(60).collect();
            let calls: Vec<Call> = mine.iter().map(|p| info(&p.0, b1)).collect();
            let still = ask_past(&http, &nodes, &calls, far()).await;
            let kept: Vec<&(U256, i32, i32, U256, Vec<u8>)> = mine.iter().zip(&still).filter(|(p, b)| b.as_ref().is_some_and(|b| b.len() == 384 && word(b, 7) == p.3 && b[256..] == p.4[..])).map(|x| x.0).take(12).collect();
            println!("{chain} {}: {} looks over {days} days in {took:.1?}; {} positions in this pool, {} not touched", m.symbols.join("-"), l.len(), mine.len(), kept.len());
            let (mut sum, mut real_sum, mut worst) = (vec![0.0; 4], 0.0, 0.0f64);
            for (id, lo, hi, liq, _) in kept {
                let mut d = sel("ownerOf(uint256)");
                d.extend(id.to_be_bytes::<32>());
                let owner = ask_past(&http, &nodes, &[to(d.clone(), b0), to(d, b1)], far()).await;
                let mut said = Vec::new();
                for (o, b) in owner.iter().zip([b0, b1]) {
                    let Some(o) = o else { break };
                    let mut d = sel("collect((uint256,address,uint128,uint128))");
                    d.extend(id.to_be_bytes::<32>());
                    d.extend(&o[..32]);
                    d.extend(U256::from(u128::MAX).to_be_bytes::<32>().repeat(2));
                    if let Some(c) = ask_past(&http, &nodes, &[(json!({ "from": hex(&o[12..32]), "to": npm, "data": hex(&d) }), b)], far()).await.remove(0) {
                        said.push((f64::from(word(&c, 0)), f64::from(word(&c, 1))));
                    }
                }
                if said.len() < 2 || said[1].0 < said[0].0 || said[1].1 < said[0].1 { println!("  #{id}: collect() gave nothing to compare"); continue }
                let p2 = l[l.len() - 1].sqrt.powi(2);
                let real = (said[1].0 - said[0].0) * p2 + said[1].1 - said[0].1;
                if real <= 0.0 { continue }
                let every: Vec<f64> = [1usize, 4, 15, 30].iter().map(|n| {
                    let mut s: Vec<Look> = l.iter().step_by(*n).cloned().collect();
                    if (l.len() - 1) % n != 0 { s.push(l[l.len() - 1].clone()); }
                    let ((a, b), ..) = collected(&s, *lo, *hi, f64::from(*liq), false);
                    a * p2 + b
                }).collect();
                let off = |x: f64| (x / real - 1.0) * 100.0;
                let usd = real * 10f64.powi(-m.decimals[1]);
                println!("  #{id} width {:.1}%: earned {usd:.6} {}, counted {:+.2}% off; with every 4th look {:+.2}%, 15th {:+.2}%, 30th {:+.2}%", (1.0001f64.powi(hi - lo) - 1.0) * 100.0, m.symbols[1], off(every[0]), off(every[1]), off(every[2]), off(every[3]));
                real_sum += 1.0;
                worst = worst.max(off(every[0]).abs());
                sum.iter_mut().zip(&every).for_each(|(s, e)| *s += off(*e).abs());
            }
            println!("  average distance {:?} % over {real_sum} positions, worst {worst:.2}%", sum.iter().map(|s| (s / real_sum * 100.0).round() / 100.0).collect::<Vec<_>>());
        }
    }

    /// The tool as it answers. c test tool_answers_live -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn tool_answers_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        for a in [
            json!({ "pool": "base:0xd0b53d9277642d899df5c87a3966a349a798f224", "days": 30, "rangesPct": "5,10,30,100" }),
            json!({ "pool": "0xdce6394339af00981949f5f3baf27e3610c76326a700af57e4b3e3ae4977f78d", "chain": "ethereum", "days": 7, "lowerPrice": 1400, "upperPrice": 1800 }),
            json!({ "pool": "0x7aea2e8a3843516afa07293a10ac8e49906dabd1", "chain": "base", "days": 3, "rangesPct": [5] }),
            json!({ "pool": "0x36696169c63e42cd08ce11f5deebbcebae652050", "chain": "bnb", "days": 30, "rangesPct": [10] }),
            json!({ "pool": "0x36696169c63e42cd08ce11f5deebbcebae652050", "chain": "avalanche", "days": 30 }),
        ] {
            let t = Instant::now();
            match lp_history(a.as_object().unwrap(), &http).await {
                Ok(v) => println!("{:.1?} {v:#}", t.elapsed()),
                Err(e) => println!("{:.1?} refused: {}", t.elapsed(), e.0),
            }
        }
    }
}
