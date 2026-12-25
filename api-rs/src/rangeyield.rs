//! Measured ±5% range APR, in Rust (a port of src/lib/rangeYield.ts and convex/rangeYieldActions.ts).
//!
//! Every concentrated pool keeps feeGrowthInside(lower, upper): the fees one unit of liquidity in that range has
//! earned so far. Once a day, per pool, the band opened yesterday (a ±5% range around that day's price, its edges on
//! initialized ticks) is read again and closed: the difference is exactly what a ±5% position earned, no volume or
//! USD prices involved. Then today's band opens. The headline is the last 7 such days, days-weighted, plus the price
//! effect against holding. A chain with no saved state first fills in the past week from historical blocks.
//!
//! Uniswap V3 and forks, Aerodrome/Velodrome Slipstream (told apart by the ticks() answer size) and Uniswap V4
//! through StateView. State is kept on disk (persist.rs); results feed the pool pipeline (poolsync.rs).

pub mod sol;

use crate::launchpads::selector;
use alloy_primitives::{I256, U256};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

const DAY: i64 = 86_400_000;
const WINDOW: i64 = DAY * 74 / 10;
const MIN_BAND_AGE: i64 = DAY * 9 / 10;
const MAX_OPEN_AGE: i64 = 3 * DAY;
const KEEP_YIELD: i64 = 3 * DAY;
const MAX_POOLS_PER_CHAIN: usize = 1500;
const SEED_FROM_DAYS: i64 = 7;
const RANGE: f64 = 5.0;
const MAX_TICK: i64 = 887_272;
const FAR_WORDS: i64 = 6;

#[derive(Clone, Serialize, Deserialize)]
struct Band {
    t: i64,
    lo: i64,
    hi: i64,
    f0: String,
    f1: String,
    sp: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    s: Option<u64>,
}

#[derive(Clone, Serialize, Deserialize)]
struct DayResult {
    t: i64,
    d: f64,
    a: f64,
    n: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    i: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    x: Option<u8>,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct PoolBands {
    #[serde(skip_serializing_if = "Option::is_none")]
    s: Option<i64>,
    b: Vec<Band>,
    #[serde(default)]
    r: Vec<DayResult>,
}

/// [fee APR %, net % vs holding, days, in range % or -1, scaled 0/1, measured at ms], as the Convex job kept it.
pub type YieldEntry = [f64; 6];

#[derive(Serialize, Deserialize, Default)]
struct ChainState {
    bands: HashMap<String, PoolBands>,
    yields: HashMap<String, YieldEntry>,
    shares: HashMap<String, f64>,
    seeded: bool,
}

static STATE: LazyLock<Mutex<HashMap<i64, ChainState>>> = LazyLock::new(|| Mutex::new(crate::persist::load::<HashMap<i64, ChainState>>("rangeyield").unwrap_or_default()));

fn save_state() {
    let g = STATE.lock().unwrap();
    crate::persist::save("rangeyield", &*g);
}

/// The latest figures per chain and pool id (lowercase), and each pool's LP fee share.
pub fn results() -> (HashMap<i64, HashMap<String, YieldEntry>>, HashMap<i64, HashMap<String, f64>>) {
    let g = STATE.lock().unwrap();
    (g.iter().map(|(c, s)| (*c, s.yields.clone())).collect(), g.iter().map(|(c, s)| (*c, s.shares.clone())).collect())
}

/// Seeds the figures from rows that already carry them (the last Convex snapshot), for chains with none yet.
pub fn seed_from_rows(rows: &[Value]) {
    let mut g = STATE.lock().unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    for p in rows {
        let (Some(c), Some(id)) = (chain_of(p), p["id"].as_str()) else { continue };
        let st = g.entry(c).or_default();
        let id = id.to_lowercase();
        if let (Some(apr), Some(ry)) = (p["aprRange"].as_f64(), p["rangeYield"].as_object())
            && !st.yields.contains_key(&id)
        {
            st.yields.insert(id.clone(), [apr, ry.get("netPct").and_then(|v| v.as_f64()).unwrap_or(0.0), ry.get("days").and_then(|v| v.as_f64()).unwrap_or(0.0), ry.get("inRangePct").and_then(|v| v.as_f64()).unwrap_or(-1.0), if ry.get("scaled").and_then(|v| v.as_bool()) == Some(true) { 1.0 } else { 0.0 }, now as f64]);
        }
        if let Some(cut) = p["lpCutPct"].as_f64() {
            st.shares.entry(id).or_insert(1.0 - cut / 100.0);
        }
    }
}

fn chain_of(p: &Value) -> Option<i64> {
    p["chainId"].as_i64().or_else(|| p["chainId"].as_f64().map(|x| x as i64))
}

// ---- reading pools ----

#[derive(Clone)]
struct YPool {
    id: String,
    v4: Option<(&'static str, &'static str)>, // (PositionManager, StateView)
    spacing: Option<i64>,
    fee_tier: Option<f64>,
}

#[derive(Clone)]
struct Now {
    tick: i64,
    sqrt_p: f64,
    spacing: i64,
    lp_share: Option<f64>,
}

fn word(b: &[u8], i: usize) -> Option<U256> {
    b.get(i * 32..i * 32 + 32).map(U256::from_be_slice)
}
fn words(b: &[u8]) -> usize {
    b.len() / 32
}
fn signed(w: U256) -> i64 {
    I256::from_raw(w).as_i64()
}
fn w_i(x: i64) -> [u8; 32] {
    I256::try_from(x).unwrap_or(I256::ZERO).to_be_bytes::<32>()
}
fn hexb(h: &str) -> Vec<u8> {
    let h = h.trim_start_matches("0x");
    (0..h.len() / 2).filter_map(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).ok()).collect()
}
fn call(sig: &str, args: &[[u8; 32]]) -> Vec<u8> {
    let mut d = hexb(&selector(sig));
    for a in args {
        d.extend_from_slice(a);
    }
    d
}
fn id32(id: &str) -> [u8; 32] {
    let b = hexb(id);
    let mut w = [0u8; 32];
    let n = b.len().min(32);
    w[..n].copy_from_slice(&b[..n]);
    w
}
fn bytes25(id: &str) -> [u8; 32] {
    // poolKeys(bytes25): the first 25 bytes of the pool id, left aligned.
    let mut w = id32(id);
    for x in w.iter_mut().skip(25) {
        *x = 0;
    }
    w
}
fn tick_of(ratio: f64) -> f64 {
    ratio.ln() / 1.0001f64.ln()
}

async fn mc(http: &reqwest::Client, chain: i64, calls: &[(String, Vec<u8>)], block: Option<u64>) -> Vec<Option<Vec<u8>>> {
    crate::positions::mc_at(http, chain, calls, block).await
}

/// Share of swap fees LPs keep, from slot0's sixth word (fork layouts differ) or Slipstream's unstakedFee.
fn lp_share_of(slot0_words: usize, fp: Option<U256>, unstaked: Option<U256>) -> Option<f64> {
    if slot0_words == 6 {
        return unstaked.filter(|u| *u <= U256::from(1_000_000u64)).map(|u| 1.0 - u.to::<u64>() as f64 / 1e6);
    }
    if slot0_words < 7 {
        return None;
    }
    let fp = fp?.saturating_to::<u64>();
    if fp == 0 {
        return Some(1.0);
    }
    if fp < 256 {
        let cut = |n: u64| if n == 0 { 0.0 } else { 1.0 / n as f64 };
        return Some(1.0 - (cut(fp % 16) + cut(fp >> 4)) / 2.0);
    }
    let (lo, hi) = (fp % 65536, fp / 65536);
    if lo <= 10_000 && hi <= 10_000 {
        return Some(1.0 - (lo + hi) as f64 / 2.0 / 10_000.0);
    }
    (fp <= 1_000_000).then(|| 1.0 - fp as f64 / 1_000_000.0)
}

/// Reads the LP fee share of listed pools that have none yet (the daily run gives it to the busiest ones only), so a new
/// pool never shows the protocol's part of the fees as its LPs'. Returns how many were read; a pool that cannot be
/// read is tried again at the next build.
pub async fn fill_shares(http: &reqwest::Client, rows: &[Value]) -> usize {
    let mut todo: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    {
        let g = STATE.lock().unwrap();
        for p in rows {
            let (Some(c), Some(id)) = (chain_of(p), p["id"].as_str().map(str::to_lowercase)) else { continue };
            if p["liquidityModel"] == "CLMM" && p["project"] != "metric" && id.len() == 42 && id.starts_with("0x") && crate::rpcpool::has_chain(c) && !g.get(&c).is_some_and(|s| s.shares.contains_key(&id)) {
                todo.entry(c).or_default().push(id);
            }
        }
    }
    let mut read = 0;
    for (chain, ids) in todo {
        let calls: Vec<(String, Vec<u8>)> = ids.iter().flat_map(|id| [(id.clone(), call("slot0()", &[])), (id.clone(), call("unstakedFee()", &[]))]).collect();
        let res = mc(http, chain, &calls, None).await;
        let found: Vec<(String, f64)> = ids
            .into_iter()
            .enumerate()
            .filter_map(|(i, id)| {
                let s = res[2 * i].as_ref()?;
                let share = lp_share_of(words(s), word(s, 5), res[2 * i + 1].as_ref().and_then(|b| word(b, 0)))?;
                Some((id, (share * 10_000.0).round() / 10_000.0))
            })
            .collect();
        read += found.len();
        STATE.lock().unwrap().entry(chain).or_default().shares.extend(found);
    }
    if read > 0 {
        save_state();
    }
    read
}

async fn read_now(http: &reqwest::Client, chain: i64, pools: &[YPool], block: Option<u64>) -> Vec<Option<Now>> {
    let calls: Vec<(String, Vec<u8>)> = pools
        .iter()
        .flat_map(|p| match p.v4 {
            Some((posm, sv)) => vec![(sv.to_string(), call("getSlot0(bytes32)", &[id32(&p.id)])), (posm.to_string(), call("poolKeys(bytes25)", &[bytes25(&p.id)]))],
            None => vec![(p.id.clone(), call("slot0()", &[])), (p.id.clone(), call("tickSpacing()", &[]))],
        })
        .collect();
    let v3: Vec<usize> = (0..pools.len()).filter(|i| pools[*i].v4.is_none()).collect();
    let unst_calls: Vec<(String, Vec<u8>)> = v3.iter().map(|i| (pools[*i].id.clone(), call("unstakedFee()", &[]))).collect();
    let (res, unst) = futures::join!(mc(http, chain, &calls, block), mc(http, chain, &unst_calls, block));
    let unst_of: HashMap<usize, Option<U256>> = v3.iter().zip(unst).map(|(i, r)| (*i, r.and_then(|b| word(&b, 0)))).collect();
    pools
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let (s, k) = (res.get(i * 2)?.clone()?, res.get(i * 2 + 1)?.clone()?);
            if words(&s) < 2 {
                return None;
            }
            let sqrt = word(&s, 0)?;
            let sqrt_p = f64::from(sqrt) / 2f64.powi(96);
            let tick = signed(word(&s, 1)?);
            let read = if p.v4.is_some() { if words(&k) >= 5 { signed(word(&k, 3)?) } else { 0 } } else if words(&k) >= 1 { signed(word(&k, 0)?) } else { 0 };
            let spacing = if read > 0 && read <= 20_000 { read } else { p.spacing.unwrap_or(0) };
            if !(sqrt_p > 0.0) || (p.v4.is_none() && spacing <= 0) {
                return None;
            }
            let lp_share = if p.v4.is_some() { Some(1.0) } else { lp_share_of(words(&s), word(&s, 5), unst_of.get(&i).cloned().flatten()) };
            Some(Now { tick, sqrt_p, spacing, lp_share })
        })
        .collect()
}

/// Tick spacing of V4 pools the PositionManager never saw: the candidate whose bitmap decodes to live ticks.
async fn find_v4_spacing(http: &reqwest::Client, chain: i64, pools: &[YPool], now: &mut [Option<Now>], block: Option<u64>) {
    let todo: Vec<usize> = (0..pools.len()).filter(|i| pools[*i].v4.is_some() && now[*i].as_ref().is_some_and(|n| n.spacing == 0)).collect();
    if todo.is_empty() {
        return;
    }
    const BASE: &[i64] = &[1, 2, 5, 10, 20, 25, 30, 40, 50, 60, 64, 80, 100, 120, 128, 150, 160, 180, 200, 240, 250, 256, 300, 400, 500, 600, 1000, 2000];
    let candidates = |p: &YPool| {
        let f = p.fee_tier.unwrap_or(0.0);
        let mut v: Vec<i64> = [f / 100.0, f / 50.0, f / 200.0, f / 20.0].into_iter().filter(|x| x.fract() == 0.0 && *x > 0.0 && *x <= 20_000.0).map(|x| x as i64).collect();
        for b in BASE {
            if !v.contains(b) {
                v.push(*b);
            }
        }
        v
    };
    let ticks_now: HashMap<usize, i64> = todo.iter().map(|i| (*i, now_tick(&now[*i]))).collect();
    let reqs: Vec<(usize, i64, i64)> = todo.iter().flat_map(|i| { let t = ticks_now[i]; candidates(&pools[*i]).into_iter().map(move |s| (*i, s, t.div_euclid(s) >> 8)) }).collect();
    let bitmap_calls: Vec<(String, Vec<u8>)> = reqs.iter().map(|(i, _, w)| (pools[*i].v4.unwrap().1.to_string(), call("getTickBitmap(bytes32,int16)", &[id32(&pools[*i].id), w_i(*w)]))).collect();
    let bitmaps = mc(http, chain, &bitmap_calls, block).await;
    let mut checks: Vec<(usize, i64)> = Vec::new();
    for (r, (i, s, w)) in reqs.iter().enumerate() {
        let Some(bits) = bitmaps[r].as_ref().and_then(|b| word(b, 0)) else { continue };
        if bits.is_zero() {
            continue;
        }
        let mut set: Vec<i64> = (0..256).filter(|b| bits.bit(*b)).map(|b| (w * 256 + b as i64) * s).collect();
        let t = now_tick(&now[*i]);
        set.sort_by_key(|x| (x - t).abs());
        for tick in set.into_iter().take(3) {
            checks.push((r, tick));
        }
    }
    let info_calls: Vec<(String, Vec<u8>)> = checks.iter().map(|(r, tick)| (pools[reqs[*r].0].v4.unwrap().1.to_string(), call("getTickInfo(bytes32,int24)", &[id32(&pools[reqs[*r].0].id), w_i(*tick)]))).collect();
    let infos = mc(http, chain, &info_calls, block).await;
    let mut verdict: HashMap<usize, bool> = HashMap::new();
    for (j, (r, _)) in checks.iter().enumerate() {
        let live = infos[j].as_ref().and_then(|b| word(b, 0)).is_some_and(|x| !x.is_zero());
        let e = verdict.entry(*r).or_insert(true);
        *e = *e && live;
    }
    let mut left = Vec::new();
    for i in &todo {
        match reqs.iter().enumerate().find(|(r, q)| q.0 == *i && verdict.get(r) == Some(&true)) {
            Some((_, q)) => {
                if let Some(n) = now[*i].as_mut() {
                    n.spacing = q.1;
                }
            }
            None => left.push(*i),
        }
    }
    // Nothing near the price: the candidate whose full-range edge holds liquidity.
    let edge: Vec<(usize, i64)> = left.iter().flat_map(|i| candidates(&pools[*i]).into_iter().map(move |s| (*i, s))).collect();
    let edge_calls: Vec<(String, Vec<u8>)> = edge.iter().map(|(i, s)| (pools[*i].v4.unwrap().1.to_string(), call("getTickInfo(bytes32,int24)", &[id32(&pools[*i].id), w_i((-MAX_TICK).div_euclid(*s) * s + if (-MAX_TICK) % s != 0 { *s } else { 0 })]))).collect();
    let einfo = mc(http, chain, &edge_calls, block).await;
    for i in left {
        if let Some((j, _)) = edge.iter().enumerate().find(|(j, q)| q.0 == i && einfo[*j].as_ref().and_then(|b| word(b, 0)).is_some_and(|x| !x.is_zero())) {
            if let Some(n) = now[i].as_mut() {
                n.spacing = edge[j].1;
            }
        }
    }
}
fn now_tick(n: &Option<Now>) -> i64 {
    n.as_ref().map(|n| n.tick).unwrap_or(0)
}

/// Band edges: the initialized ticks nearest -5% and +5% (within 3.5% to 7%), else the nearest further out, else
/// full range (measure then scales the wider band to ±5%).
async fn pick_bands(http: &reqwest::Client, chain: i64, pools: &[YPool], now: &[Option<Now>], block: Option<u64>) -> Vec<Option<(i64, i64)>> {
    let word_of = |t: i64, s: i64| t.div_euclid(s) >> 8;
    struct Win {
        lo: (i64, i64),
        hi: (i64, i64),
        lo_t: f64,
        hi_t: f64,
    }
    let windows: Vec<Option<Win>> = now
        .iter()
        .map(|n| {
            let n = n.as_ref().filter(|n| n.spacing > 0)?;
            let t = n.tick as f64;
            Some(Win {
                lo: ((t + tick_of(0.93)).ceil() as i64, (t + tick_of(0.965)).floor() as i64),
                hi: ((t + tick_of(1.035)).ceil() as i64, (t + tick_of(1.07)).floor() as i64),
                lo_t: t + tick_of(1.0 - RANGE / 100.0),
                hi_t: t + tick_of(1.0 + RANGE / 100.0),
            })
        })
        .collect();
    let mut ticks: HashMap<usize, Vec<i64>> = HashMap::new();
    let read = |reqs: Vec<(usize, i64)>| async move {
        let calls: Vec<(String, Vec<u8>)> = reqs
            .iter()
            .map(|(i, w)| match pools[*i].v4 {
                Some((_, sv)) => (sv.to_string(), call("getTickBitmap(bytes32,int16)", &[id32(&pools[*i].id), w_i(*w)])),
                None => (pools[*i].id.clone(), call("tickBitmap(int16)", &[w_i(*w)])),
            })
            .collect();
        let res = mc(http, chain, &calls, block).await;
        (reqs, res)
    };
    let mut span: HashMap<usize, (i64, i64)> = HashMap::new();
    let mut near = Vec::new();
    for (i, w) in windows.iter().enumerate() {
        let Some(w) = w else { continue };
        let s = now[i].as_ref().unwrap().spacing;
        let (a, b) = (word_of(w.lo.0, s), word_of(w.hi.1, s));
        if b - a > 10 {
            continue;
        }
        span.insert(i, (a, b));
        for x in a..=b {
            near.push((i, x));
        }
    }
    let add = |reqs: Vec<(usize, i64)>, res: Vec<Option<Vec<u8>>>, ticks: &mut HashMap<usize, Vec<i64>>| {
        for ((i, w), r) in reqs.iter().zip(res) {
            let Some(bits) = r.as_ref().and_then(|b| word(b, 0)) else { continue };
            if bits.is_zero() {
                continue;
            }
            let s = now[*i].as_ref().unwrap().spacing;
            let list = ticks.entry(*i).or_default();
            for b in 0..256 {
                if bits.bit(b) {
                    list.push((w * 256 + b as i64) * s);
                }
            }
        }
    };
    let (reqs, res) = read(near).await;
    add(reqs, res, &mut ticks);
    let in_window = |ticks: &HashMap<usize, Vec<i64>>, i: usize, r: (i64, i64)| ticks.get(&i).is_some_and(|l| l.iter().any(|t| *t >= r.0 && *t <= r.1));
    let mut far = Vec::new();
    for (i, (a, b)) in &span {
        let w = windows[*i].as_ref().unwrap();
        if !in_window(&ticks, *i, w.lo) {
            for x in (a - FAR_WORDS..*a).rev() {
                far.push((*i, x));
            }
        }
        if !in_window(&ticks, *i, w.hi) {
            for x in b + 1..=b + FAR_WORDS {
                far.push((*i, x));
            }
        }
    }
    let (reqs, res) = read(far).await;
    add(reqs, res, &mut ticks);
    (0..pools.len())
        .map(|i| {
            let w = windows[i].as_ref()?;
            if !span.contains_key(&i) {
                return None;
            }
            let s = now[i].as_ref()?.spacing;
            let list = ticks.get(&i).cloned().unwrap_or_default();
            let nearest = |r: (i64, i64), target: f64| list.iter().filter(|t| **t >= r.0 && **t <= r.1).min_by(|a, b| ((**a as f64) - target).abs().total_cmp(&((**b as f64) - target).abs())).copied();
            let below = list.iter().filter(|t| **t < w.lo.0).max().copied();
            let above = list.iter().filter(|t| **t > w.hi.1).min().copied();
            let full_lo = -(MAX_TICK / s) * s;
            let full_hi = (MAX_TICK / s) * s;
            let lo = nearest(w.lo, w.lo_t).or(below).unwrap_or(full_lo);
            let hi = nearest(w.hi, w.hi_t).or(above).unwrap_or(full_hi);
            (lo < hi).then_some((lo, hi))
        })
        .collect()
}

struct Inside {
    f0: U256,
    f1: U256,
    ok: bool,
    s: Option<u64>,
}

async fn read_globals(http: &reqwest::Client, chain: i64, pools: &[&YPool], block: Option<u64>) -> HashMap<String, (U256, U256)> {
    let v3: Vec<&&YPool> = pools.iter().filter(|p| p.v4.is_none()).collect();
    let calls: Vec<(String, Vec<u8>)> = v3.iter().flat_map(|p| [(p.id.clone(), call("feeGrowthGlobal0X128()", &[])), (p.id.clone(), call("feeGrowthGlobal1X128()", &[]))]).collect();
    let res = mc(http, chain, &calls, block).await;
    let mut out = HashMap::new();
    for (i, p) in v3.iter().enumerate() {
        if let (Some(a), Some(b)) = (res[i * 2].as_ref().and_then(|b| word(b, 0)), res[i * 2 + 1].as_ref().and_then(|b| word(b, 0))) {
            out.insert(p.id.to_lowercase(), (a, b));
        }
    }
    out
}

async fn read_inside(http: &reqwest::Client, chain: i64, items: &[(&YPool, &Now, i64, i64)], globals: &HashMap<String, (U256, U256)>, block: Option<u64>) -> Vec<Option<Inside>> {
    let calls: Vec<(String, Vec<u8>)> = items
        .iter()
        .flat_map(|(p, _, lo, hi)| match p.v4 {
            Some((_, sv)) => vec![
                (sv.to_string(), call("getFeeGrowthInside(bytes32,int24,int24)", &[id32(&p.id), w_i(*lo), w_i(*hi)])),
                (sv.to_string(), call("getTickInfo(bytes32,int24)", &[id32(&p.id), w_i(*lo)])),
                (sv.to_string(), call("getTickInfo(bytes32,int24)", &[id32(&p.id), w_i(*hi)])),
            ],
            None => vec![
                (p.id.clone(), call("snapshotCumulativesInside(int24,int24)", &[w_i(*lo), w_i(*hi)])),
                (p.id.clone(), call("ticks(int24)", &[w_i(*lo)])),
                (p.id.clone(), call("ticks(int24)", &[w_i(*hi)])),
            ],
        })
        .collect();
    let res = mc(http, chain, &calls, block).await;
    items
        .iter()
        .enumerate()
        .map(|(i, (p, now, lo, hi))| {
            let (a, l, u) = (res[i * 3].clone(), res[i * 3 + 1].clone()?, res[i * 3 + 2].clone()?);
            if p.v4.is_some() {
                let a = a?;
                if words(&l) < 4 || words(&u) < 4 || words(&a) < 2 {
                    return None;
                }
                return Some(Inside { f0: word(&a, 0)?, f1: word(&a, 1)?, ok: !word(&l, 0)?.is_zero() && !word(&u, 0)?.is_zero(), s: None });
            }
            let (nl, nu) = (words(&l), words(&u));
            let at = if nl == 8 && nu == 8 { 2 } else if nl == 10 && nu == 10 { 3 } else { return None };
            let (g0, g1) = *globals.get(&p.id.to_lowercase())?;
            let inside = |out_lo: U256, out_hi: U256, global: U256| {
                let below = if now.tick >= *lo { out_lo } else { global.wrapping_sub(out_lo) };
                let above = if now.tick < *hi { out_hi } else { global.wrapping_sub(out_hi) };
                global.wrapping_sub(below).wrapping_sub(above)
            };
            let ok = !word(&l, 0)?.is_zero() && !word(&u, 0)?.is_zero() && word(&l, nl - 1)? == U256::from(1) && word(&u, nu - 1)? == U256::from(1);
            let s = a.as_ref().filter(|a| words(a) >= 3).and_then(|a| word(a, 2)).map(|x| x.saturating_to::<u64>());
            Some(Inside { f0: inside(word(&l, at)?, word(&u, at)?, g0), f1: inside(word(&l, at + 1)?, word(&u, at + 1)?, g1), ok, s })
        })
        .collect()
}

fn amounts_per_l(s: f64, sa: f64, sb: f64) -> (f64, f64) {
    if s <= sa {
        (1.0 / sa - 1.0 / sb, 0.0)
    } else if s >= sb {
        (0.0, sb - sa)
    } else {
        (1.0 / s - 1.0 / sb, s - sa)
    }
}

/// What a band earned between its opening and now, in token1 at today's price (no USD needed).
fn measure(band: &Band, now: &Now, inside: &Inside, at: i64) -> Option<DayResult> {
    let days = (at - band.t) as f64 / DAY as f64;
    if !(days > 0.5) || !inside.ok {
        return None;
    }
    let half = U256::MAX >> 1;
    let d0 = inside.f0.wrapping_sub(band.f0.parse::<U256>().ok()?);
    let d1 = inside.f1.wrapping_sub(band.f1.parse::<U256>().ok()?);
    if d0 > half || d1 > half {
        return None;
    }
    let price = now.sqrt_p * now.sqrt_p;
    let p_open = band.sp * band.sp;
    let low_pct = (1.0001f64.powf(band.lo as f64) / p_open - 1.0) * 100.0;
    let high_pct = (1.0001f64.powf(band.hi as f64) / p_open - 1.0) * 100.0;
    let scaled = !((-7.01..=-3.49).contains(&low_pct) && (3.49..=7.01).contains(&high_pct));
    let (sa, sb) = if scaled { (band.sp * (1.0 - RANGE / 100.0).sqrt(), band.sp * (1.0 + RANGE / 100.0).sqrt()) } else { (1.0001f64.powf(band.lo as f64 / 2.0), 1.0001f64.powf(band.hi as f64 / 2.0)) };
    let (h0, h1) = amounts_per_l(band.sp, sa, sb);
    let (p0, p1) = amounts_per_l(now.sqrt_p, sa, sb);
    let hold = h0 * price + h1;
    if !(hold > 0.0) {
        return None;
    }
    let q128 = 2f64.powi(128);
    let fees = f64::from(d0) / q128 * price + f64::from(d1) / q128;
    let fee_apr = fees / hold * (365.0 / days) * 100.0;
    if !fee_apr.is_finite() || fee_apr < 0.0 || fee_apr > 100_000.0 {
        return None;
    }
    let in_range = match (scaled, inside.s, band.s) {
        (false, Some(s1), Some(s0)) => Some((((s1.wrapping_sub(s0)) % (1u64 << 32)) as f64 / ((at - band.t) as f64 / 1000.0) * 100.0).min(100.0)),
        _ => None,
    };
    let net = (fees + p0 * price + p1 - hold) / hold * 100.0;
    let r = |x: f64, d: i32| (x * 10f64.powi(d)).round() / 10f64.powi(d);
    Some(DayResult { t: at, d: r(days, 3), a: r(fee_apr, 2), n: r(net, 3), i: in_range.map(|x| x.round()), x: scaled.then_some(1) })
}

fn summarize(days: &[DayResult], at: i64) -> Option<YieldEntry> {
    let total: f64 = days.iter().map(|x| x.d).sum();
    if !(total > 0.0) {
        return None;
    }
    let fee = days.iter().map(|x| x.a * x.d).sum::<f64>() / total;
    let net: f64 = days.iter().map(|x| x.n).sum();
    let in_range = if days.iter().all(|x| x.i.is_some()) { (days.iter().map(|x| x.i.unwrap() * x.d).sum::<f64>() / total).round() } else { -1.0 };
    let r = |x: f64, d: i32| (x * 10f64.powi(d)).round() / 10f64.powi(d);
    Some([r(fee, 2), r(net, 2), r(total, 1), in_range, if days.iter().any(|x| x.x.is_some()) { 1.0 } else { 0.0 }, at as f64])
}

async fn open_bands(http: &reqwest::Client, chain: i64, pools: &[YPool], now: &[Option<Now>], at: i64, block: Option<u64>) -> Vec<Option<Band>> {
    let picks = pick_bands(http, chain, pools, now, block).await;
    let refs: Vec<&YPool> = pools.iter().collect();
    let globals = read_globals(http, chain, &refs, block).await;
    let idx: Vec<usize> = (0..pools.len()).filter(|i| now[*i].is_some() && picks[*i].is_some()).collect();
    let items: Vec<(&YPool, &Now, i64, i64)> = idx.iter().map(|i| (&pools[*i], now[*i].as_ref().unwrap(), picks[*i].unwrap().0, picks[*i].unwrap().1)).collect();
    let inside = read_inside(http, chain, &items, &globals, block).await;
    let mut out: Vec<Option<Band>> = vec![None; pools.len()];
    for (j, i) in idx.iter().enumerate() {
        let Some(r) = &inside[j] else { continue };
        if !r.ok {
            continue;
        }
        let (lo, hi) = picks[*i].unwrap();
        out[*i] = Some(Band { t: at, lo, hi, f0: r.f0.to_string(), f1: r.f1.to_string(), sp: now[*i].as_ref().unwrap().sqrt_p, s: r.s });
    }
    out
}

async fn close_bands(http: &reqwest::Client, chain: i64, pools: &[YPool], now: &[Option<Now>], state: &mut HashMap<String, PoolBands>, at: i64, min_age: i64, block: Option<u64>) -> usize {
    let mut to_read: Vec<(usize, Band)> = Vec::new();
    for (i, p) in pools.iter().enumerate() {
        let mut bands = state.get(&p.id).map(|e| e.b.clone()).unwrap_or_default();
        bands.sort_by_key(|b| b.t);
        if let Some(b) = bands.into_iter().find(|b| at - b.t >= min_age) && now[i].is_some() {
            to_read.push((i, b));
        }
    }
    if to_read.is_empty() {
        return 0;
    }
    let refs: Vec<&YPool> = to_read.iter().map(|(i, _)| &pools[*i]).collect();
    let globals = read_globals(http, chain, &refs, block).await;
    let items: Vec<(&YPool, &Now, i64, i64)> = to_read.iter().map(|(i, b)| (&pools[*i], now[*i].as_ref().unwrap(), b.lo, b.hi)).collect();
    let inside = read_inside(http, chain, &items, &globals, block).await;
    let mut closed = 0;
    for (j, (i, band)) in to_read.iter().enumerate() {
        let Some(r) = &inside[j] else { continue };
        let entry = state.entry(pools[*i].id.clone()).or_default();
        entry.b.retain(|x| x.t != band.t);
        if let Some(m) = measure(band, now[*i].as_ref().unwrap(), r, at) {
            entry.r.retain(|x| x.t != at);
            entry.r.push(m);
            closed += 1;
        }
    }
    closed
}

/// Concentrated pools on a chain the reader can address, busiest first.
fn pools_for(rows: &[Value], chain: i64) -> Vec<YPool> {
    let v4 = crate::positions::v4_of(chain);
    let mut list: Vec<&Value> = rows
        .iter()
        .filter(|p| chain_of(p) == Some(chain) && p["liquidityModel"] == "CLMM" && p["project"] != "metric")
        .filter(|p| {
            let id = p["id"].as_str().unwrap_or("");
            (id.len() == 42 && id.starts_with("0x")) || (id.len() == 66 && id.starts_with("0x") && p["project"].as_str().unwrap_or("").to_lowercase().contains("uniswap") && v4.is_some())
        })
        .collect();
    list.sort_by(|a, b| b["volume24hUsd"].as_f64().unwrap_or(0.0).total_cmp(&a["volume24hUsd"].as_f64().unwrap_or(0.0)));
    let mut seen = HashSet::new();
    list.into_iter()
        .filter_map(|p| {
            let id = p["id"].as_str()?.to_lowercase();
            seen.insert(id.clone()).then(|| YPool { v4: if id.len() == 66 { v4 } else { None }, id, spacing: None, fee_tier: p["feeTier"].as_f64() })
        })
        .take(MAX_POOLS_PER_CHAIN)
        .collect()
}

async fn block_days_back(http: &reqwest::Client, chain: i64, days_back: i64) -> Option<(u64, i64, u64, i64)> {
    let get = |n: Option<u64>| async move {
        let tag = n.map(|b| format!("0x{b:x}")).unwrap_or_else(|| "latest".into());
        let v = crate::rpcpool::post(http, chain, &serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getBlockByNumber", "params": [tag, false] }), Duration::from_secs(15)).await.ok()?;
        let num = u64::from_str_radix(v["result"]["number"].as_str()?.trim_start_matches("0x"), 16).ok()?;
        let ts = i64::from_str_radix(v["result"]["timestamp"].as_str()?.trim_start_matches("0x"), 16).ok()?;
        Some((num, ts))
    };
    let (hn, ht) = get(None).await?;
    let target = ht - 86_400 * days_back;
    let (rn, rt) = get(Some(hn.saturating_sub(10_000))).await?;
    let mut per_sec = 10_000.0 / (ht - rt).max(1) as f64;
    let mut guess = hn.saturating_sub((per_sec * 86_400.0 * days_back as f64).round() as u64);
    let _ = rn;
    for _ in 0..4 {
        let (bn, bt) = get(Some(guess)).await?;
        let off = bt - target;
        if off.abs() < 900 {
            return Some((hn, ht, bn, bt));
        }
        per_sec = (hn - guess) as f64 / (ht - bt).max(1) as f64;
        guess = (guess as i64 - (off as f64 * per_sec).round() as i64).max(1) as u64;
    }
    let (bn, bt) = get(Some(guess)).await?;
    Some((hn, ht, bn, bt))
}

/// One past day of a chain's first week: a band opened `days_back` days ago, measured a day later. None when the
/// chain's nodes keep no history that far.
async fn seed_day(http: &reqwest::Client, chain: i64, pools: &[YPool], state: &mut HashMap<String, PoolBands>, days_back: i64) -> Option<usize> {
    let (_, head_t, open_b, open_t) = block_days_back(http, chain, days_back).await?;
    let (close_b, close_t) = if days_back > 1 { let x = block_days_back(http, chain, days_back - 1).await?; (Some(x.2), x.3) } else { (None, head_t) };
    let known: Vec<YPool> = pools.iter().map(|p| YPool { spacing: state.get(&p.id).and_then(|s| s.s), ..p.clone() }).collect();
    let mut then = read_now(http, chain, &known, Some(open_b)).await;
    if then.iter().filter(|x| x.is_some()).count() * 10 < pools.len() * 3 {
        return None;
    }
    find_v4_spacing(http, chain, &known, &mut then, Some(open_b)).await;
    // A node that ignores the block answers today's counters: mostly unchanged globals mean no history.
    let refs: Vec<&YPool> = known.iter().collect();
    let (past_g, today_g) = futures::join!(read_globals(http, chain, &refs, Some(open_b)), read_globals(http, chain, &refs, None));
    let (mut same, mut compared) = (0, 0);
    for (id, g) in &past_g {
        if let Some(t) = today_g.get(id) {
            compared += 1;
            if t == g {
                same += 1;
            }
        }
    }
    if compared > 0 && same * 2 > compared {
        return None;
    }
    let bands = open_bands(http, chain, &known, &then, open_t * 1000, Some(open_b)).await;
    for (i, b) in bands.into_iter().enumerate() {
        let Some(b) = b else { continue };
        let e = state.entry(known[i].id.clone()).or_default();
        if e.s.is_none() {
            e.s = then[i].as_ref().map(|n| n.spacing);
        }
        e.b.push(b);
    }
    let close_known: Vec<YPool> = known.iter().enumerate().map(|(i, p)| YPool { spacing: then[i].as_ref().map(|n| n.spacing).filter(|s| *s > 0).or(p.spacing), ..p.clone() }).collect();
    let close_now = read_now(http, chain, &close_known, close_b).await;
    Some(close_bands(http, chain, &close_known, &close_now, state, close_t * 1000, DAY / 2, close_b).await)
}

/// One daily run on one chain: close yesterday's bands, open today's, update the figures.
async fn measure_chain(http: &reqwest::Client, chain: i64, rows: &[Value]) -> Option<(usize, usize, usize)> {
    let pools = pools_for(rows, chain);
    if pools.is_empty() {
        return None;
    }
    let (mut bands, previous, seeded) = {
        let g = STATE.lock().unwrap();
        let st = g.get(&chain);
        (st.map(|s| s.bands.clone()).unwrap_or_default(), st.map(|s| s.yields.clone()).unwrap_or_default(), st.is_some_and(|s| s.seeded))
    };
    // First run on this chain: fill in the past week where the nodes keep history.
    if !seeded && bands.is_empty() {
        for d in (1..=SEED_FROM_DAYS).rev() {
            match seed_day(http, chain, &pools, &mut bands, d).await {
                Some(n) => tracing::info!(chain, days_back = d, closed = n, "range yield seed"),
                None => {
                    tracing::info!(chain, days_back = d, "range yield seed: no history");
                    break;
                }
            }
        }
    }
    let known: Vec<YPool> = pools.iter().map(|p| YPool { spacing: bands.get(&p.id).and_then(|s| s.s), ..p.clone() }).collect();
    let mut now = read_now(http, chain, &known, None).await;
    find_v4_spacing(http, chain, &known, &mut now, None).await;
    for (i, p) in known.iter().enumerate() {
        if let Some(n) = &now[i] && n.spacing > 0 {
            bands.entry(p.id.clone()).or_default().s = Some(n.spacing);
        }
    }
    let at = chrono::Utc::now().timestamp_millis();
    let closed = close_bands(http, chain, &known, &now, &mut bands, at, MIN_BAND_AGE, None).await;
    let shares: HashMap<String, f64> = known.iter().enumerate().filter_map(|(i, p)| now[i].as_ref().and_then(|n| n.lp_share).map(|s| (p.id.clone(), (s * 10_000.0).round() / 10_000.0))).collect();
    let mut yields: HashMap<String, YieldEntry> = HashMap::new();
    for p in &known {
        let Some(e) = bands.get_mut(&p.id) else { continue };
        e.b.retain(|x| at - x.t <= MAX_OPEN_AGE);
        e.r.retain(|x| at - x.t <= WINDOW);
        let last = e.r.iter().map(|x| x.t).max().unwrap_or(at);
        if let Some(y) = summarize(&e.r, last) {
            yields.insert(p.id.clone(), y);
        }
    }
    for (id, y) in previous {
        if !yields.contains_key(&id) && (at as f64 - y[5]) < KEEP_YIELD as f64 {
            yields.insert(id, y);
        }
    }
    let due: Vec<usize> = (0..known.len()).filter(|i| now[*i].is_some() && !bands.get(&known[*i].id).is_some_and(|e| e.b.iter().any(|x| at - x.t < MIN_BAND_AGE))).collect();
    let due_pools: Vec<YPool> = due.iter().map(|i| known[*i].clone()).collect();
    let due_now: Vec<Option<Now>> = due.iter().map(|i| now[*i].clone()).collect();
    let fresh = open_bands(http, chain, &due_pools, &due_now, at, None).await;
    let mut opened = 0;
    for (j, b) in fresh.into_iter().enumerate() {
        if let Some(b) = b {
            bands.entry(due_pools[j].id.clone()).or_default().b.push(b);
            opened += 1;
        }
    }
    let listed: HashSet<&String> = known.iter().map(|p| &p.id).collect();
    bands.retain(|id, _| listed.contains(id));
    let measured = yields.len();
    {
        let mut g = STATE.lock().unwrap();
        let st = g.entry(chain).or_default();
        st.bands = bands;
        st.yields = yields;
        st.shares.extend(shares);
        st.seeded = true;
    }
    save_state();
    Some((measured, closed, opened))
}

/// Daily: every chain in the pool list, one after another.
pub async fn refresh(http: &reqwest::Client, rows: &[Value]) -> usize {
    let mut chains: BTreeMap<i64, ()> = BTreeMap::new();
    for p in rows {
        if let Some(c) = chain_of(p) && crate::rpcpool::chains().contains(&c) {
            chains.insert(c, ());
        }
    }
    let mut total = 0;
    for chain in chains.keys() {
        let started = std::time::Instant::now();
        if let Some((m, c, o)) = measure_chain(http, *chain, rows).await {
            tracing::info!(chain, measured = m, closed = c, opened = o, secs = started.elapsed().as_secs(), "range yield");
            total += m;
        }
    }
    total
}
