//! Measured ±5% range APR for Solana concentrated pools: Orca Whirlpools and Raydium CLMM.
//!
//! The same method as the EVM pools (the parent module): a band around today's price, its edges on initialized ticks,
//! opened today and read again a day later; the growth of feeGrowthInside is exactly what a ±5% position earned.
//! Both DEXes keep Uniswap V3's counters (fee growth global and outside each tick, Q64.64 here instead of Q128.128),
//! read from the pool and tick-array accounts. Solana nodes keep no past account state, so there is no backfill: a
//! pool's first day appears a day after its first band opens. Meteora DLMM (price bins, not ticks) is not measured.

use super::{measure, summarize, tick_of, Band, Inside, Now, PoolBands, YieldEntry, KEEP_YIELD, MAX_OPEN_AGE, MIN_BAND_AGE, RANGE, WINDOW};
use alloy_primitives::U256;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

pub(crate) const ORCA: &str = "whirLbMiicVdio4qvUfM5KAg6Ct8VwpYzGff3uctyCc";
pub(crate) const RAYDIUM: &str = "CAMMCzo5YL8w4VFF8KVHrK22GGUsp5VTaW7grrKgrWqK";
const MAX_POOLS: usize = 300;
/// A pool whose ±7% window spans more tick arrays than this is skipped (very fine spacing: too many reads).
const MAX_ARRAYS_PER_POOL: i64 = 32;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Kind {
    Orca,
    Raydium,
}

#[derive(Clone)]
struct SPool {
    id: String,
    kind: Kind,
}

/// A pool's live state: current tick, sqrt price, tick spacing, fee growth globals (Q64.64).
#[derive(Clone, Debug)]
struct State {
    tick: i64,
    sqrt_p: f64,
    spacing: i64,
    g0: u128,
    g1: u128,
}

#[derive(Serialize, Deserialize, Default)]
struct SolState {
    bands: HashMap<String, PoolBands>,
    yields: HashMap<String, YieldEntry>,
}

static STATE: LazyLock<Mutex<SolState>> = LazyLock::new(|| Mutex::new(crate::persist::load::<SolState>("rangeyield-solana").unwrap_or_default()));

/// The latest figures per Solana pool address (exact case).
pub fn results() -> HashMap<String, YieldEntry> {
    STATE.lock().unwrap().yields.clone()
}

fn u128_at(b: &[u8], o: usize) -> Option<u128> {
    Some(u128::from_le_bytes(b.get(o..o + 16)?.try_into().ok()?))
}
fn i32_at(b: &[u8], o: usize) -> Option<i64> {
    Some(i32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?) as i64)
}
fn u16_at(b: &[u8], o: usize) -> Option<i64> {
    Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?) as i64)
}

/// The pool account: Orca Whirlpool or Raydium PoolState (offsets checked against the DEX APIs and the sqrt price).
fn decode_pool(kind: Kind, d: &[u8]) -> Option<State> {
    let (sp, sq, tk, f0, f1) = match kind {
        Kind::Orca => (41, 65, 81, 165, 245),
        Kind::Raydium => (235, 253, 269, 277, 293),
    };
    let spacing = u16_at(d, sp)?;
    let sqrt = u128_at(d, sq)?;
    if spacing <= 0 || sqrt == 0 {
        return None;
    }
    Some(State { tick: i32_at(d, tk)?, sqrt_p: sqrt as f64 / 2f64.powi(64), spacing, g0: u128_at(d, f0)?, g1: u128_at(d, f1)? })
}

pub(crate) fn ticks_per_array(kind: Kind) -> i64 {
    match kind {
        Kind::Orca => 88,
        Kind::Raydium => 60,
    }
}

pub(crate) fn array_start(kind: Kind, tick: i64, spacing: i64) -> i64 {
    let span = ticks_per_array(kind) * spacing;
    tick.div_euclid(span) * span
}

pub(crate) fn array_address(kind: Kind, pool: &str, start: i64) -> Option<String> {
    let pool_key: [u8; 32] = bs58::decode(pool).into_vec().ok()?.try_into().ok()?;
    Some(match kind {
        Kind::Orca => crate::solana::pda(&[b"tick_array", &pool_key, start.to_string().as_bytes()], ORCA),
        Kind::Raydium => crate::solana::pda(&[b"tick_array", &pool_key, &(start as i32).to_be_bytes()], RAYDIUM),
    })
}

/// Initialized ticks of one tick-array account: tick -> (fee growth outside 0, outside 1).
pub(crate) fn decode_ticks(kind: Kind, d: &[u8], spacing: i64) -> HashMap<i64, (u128, u128)> {
    let mut out = HashMap::new();
    match kind {
        Kind::Raydium => {
            // TickArrayState: discriminator, pool id, start (i32), 60 TickState of 168 bytes (tick, net, gross, outside 0/1, ...).
            for i in 0..60 {
                let o = 44 + i * 168;
                let (Some(t), Some(gross), Some(a), Some(b)) = (i32_at(d, o), u128_at(d, o + 20), u128_at(d, o + 36), u128_at(d, o + 52)) else { break };
                if gross != 0 {
                    out.insert(t, (a, b));
                }
            }
        }
        Kind::Orca => {
            let Some(start) = i32_at(d, 8) else { return out };
            if d.len() == 9988 {
                // Fixed TickArray: discriminator, start, 88 ticks of 113 bytes (initialized, net, gross, outside a/b, rewards), pool.
                for i in 0..88 {
                    let o = 12 + i * 113;
                    let (Some(&init), Some(a), Some(b)) = (d.get(o), u128_at(d, o + 33), u128_at(d, o + 49)) else { break };
                    if init != 0 {
                        out.insert(start + i as i64 * spacing, (a, b));
                    }
                }
            } else {
                // Dynamic TickArray: discriminator, start, pool, tick bitmap (u128), then per tick a tag byte and, when
                // initialized, 112 bytes (net, gross, outside a/b, rewards).
                let mut o = 60;
                for i in 0..88 {
                    let Some(&tag) = d.get(o) else { break };
                    if tag == 0 {
                        o += 1;
                        continue;
                    }
                    let (Some(a), Some(b)) = (u128_at(d, o + 33), u128_at(d, o + 49)) else { break };
                    out.insert(start + i as i64 * spacing, (a, b));
                    o += 113;
                }
            }
        }
    }
    out
}

/// Account data for many addresses, 100 per call; None for an account that does not exist.
async fn accounts(http: &reqwest::Client, keys: &[String]) -> Vec<Option<Vec<u8>>> {
    let mut out = Vec::with_capacity(keys.len());
    for chunk in keys.chunks(100) {
        let r = crate::solana::rpc(http, "getMultipleAccounts", json!([chunk, { "encoding": "base64" }])).await;
        let list = r.ok().and_then(|v| v["value"].as_array().cloned()).unwrap_or_default();
        for i in 0..chunk.len() {
            let data = list.get(i).and_then(|a| a["data"][0].as_str()).and_then(|b| base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b).ok());
            out.push(data);
        }
    }
    out
}

/// feeGrowthInside for a band, as V3 computes it (wrapping), raised to Q128 so the shared measure reads it.
fn inside(st: &State, lo: i64, hi: i64, t_lo: Option<&(u128, u128)>, t_hi: Option<&(u128, u128)>) -> Inside {
    let (Some(l), Some(u)) = (t_lo, t_hi) else {
        return Inside { f0: U256::ZERO, f1: U256::ZERO, ok: false, s: None };
    };
    let calc = |out_lo: u128, out_hi: u128, global: u128| {
        let below = if st.tick >= lo { out_lo } else { global.wrapping_sub(out_lo) };
        let above = if st.tick < hi { out_hi } else { global.wrapping_sub(out_hi) };
        U256::from(global.wrapping_sub(below).wrapping_sub(above)) << 64
    };
    Inside { f0: calc(l.0, u.0, st.g0), f1: calc(l.1, u.1, st.g1), ok: true, s: None }
}

fn now_of(st: &State) -> Now {
    Now { tick: st.tick, sqrt_p: st.sqrt_p, spacing: st.spacing, lp_share: None }
}

/// Orca and Raydium concentrated pools in the list, busiest first.
fn pools_for(rows: &[Value]) -> Vec<SPool> {
    let mut list: Vec<&Value> = rows.iter().filter(|p| p["chain"] == "Solana" && (p["project"] == "orca-whirlpools" || p["project"] == "raydium-clmm")).collect();
    list.sort_by(|a, b| b["volume24hUsd"].as_f64().unwrap_or(0.0).total_cmp(&a["volume24hUsd"].as_f64().unwrap_or(0.0)));
    let mut seen = HashSet::new();
    list.into_iter()
        .filter_map(|p| {
            let id = p["id"].as_str()?.to_string();
            let kind = if p["project"] == "orca-whirlpools" { Kind::Orca } else { Kind::Raydium };
            seen.insert(id.clone()).then_some(SPool { id, kind })
        })
        .take(MAX_POOLS)
        .collect()
}

/// Reads every tick array a list of (pool index, array start) needs, and returns the initialized ticks per pool.
async fn read_ticks(http: &reqwest::Client, pools: &[SPool], states: &[Option<State>], wants: &[(usize, i64)]) -> HashMap<usize, HashMap<i64, (u128, u128)>> {
    let mut keys = Vec::new();
    let mut owners = Vec::new();
    for (i, start) in wants {
        if let Some(a) = array_address(pools[*i].kind, &pools[*i].id, *start) {
            keys.push(a);
            owners.push(*i);
        }
    }
    let data = accounts(http, &keys).await;
    let mut out: HashMap<usize, HashMap<i64, (u128, u128)>> = HashMap::new();
    for (j, d) in data.into_iter().enumerate() {
        let i = owners[j];
        let (Some(d), Some(st)) = (d, states[i].as_ref()) else { continue };
        out.entry(i).or_default().extend(decode_ticks(pools[i].kind, &d, st.spacing));
    }
    out
}

/// One daily run: close bands at least a day old, open today's, update the figures. Returns (measured, closed, opened).
pub async fn refresh(http: &reqwest::Client, rows: &[Value]) -> Option<(usize, usize, usize)> {
    let pools = pools_for(rows);
    if pools.is_empty() {
        return None;
    }
    let raw = accounts(http, &pools.iter().map(|p| p.id.clone()).collect::<Vec<_>>()).await;
    let states: Vec<Option<State>> = raw.iter().zip(&pools).map(|(d, p)| d.as_deref().and_then(|d| decode_pool(p.kind, d))).collect();
    if states.iter().all(Option::is_none) {
        tracing::warn!("range yield solana: no pool account could be read");
        return None;
    }
    let (mut bands, previous) = {
        let g = STATE.lock().unwrap();
        (g.bands.clone(), g.yields.clone())
    };
    let at = chrono::Utc::now().timestamp_millis();

    // Close: the oldest band of each pool that is at least MIN_BAND_AGE old, read at its two edges.
    let mut to_close: Vec<(usize, Band)> = Vec::new();
    for (i, p) in pools.iter().enumerate() {
        if states[i].is_none() {
            continue;
        }
        let mut list = bands.get(&p.id).map(|e| e.b.clone()).unwrap_or_default();
        list.sort_by_key(|b| b.t);
        if let Some(b) = list.into_iter().find(|b| at - b.t >= MIN_BAND_AGE) {
            to_close.push((i, b));
        }
    }
    let wants: Vec<(usize, i64)> = to_close
        .iter()
        .flat_map(|(i, b)| {
            let (k, s) = (pools[*i].kind, states[*i].as_ref().unwrap().spacing);
            let (a, z) = (array_start(k, b.lo, s), array_start(k, b.hi, s));
            if a == z { vec![(*i, a)] } else { vec![(*i, a), (*i, z)] }
        })
        .collect();
    let ticks = read_ticks(http, &pools, &states, &wants).await;
    let mut closed = 0;
    for (i, band) in &to_close {
        let st = states[*i].as_ref().unwrap();
        let t = ticks.get(i);
        let ins = inside(st, band.lo, band.hi, t.and_then(|m| m.get(&band.lo)), t.and_then(|m| m.get(&band.hi)));
        let entry = bands.entry(pools[*i].id.clone()).or_default();
        entry.b.retain(|x| x.t != band.t);
        if let Some(m) = measure(band, &now_of(st), &ins, at) {
            entry.r.retain(|x| x.t != at);
            entry.r.push(m);
            closed += 1;
        }
    }

    // Figures: the last WINDOW of days per pool; a pool not measured this round keeps its figure for KEEP_YIELD.
    let mut yields: HashMap<String, YieldEntry> = HashMap::new();
    for p in &pools {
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

    // Open: pools with no band younger than MIN_BAND_AGE. Read the tick arrays across ±7% and pick the edges.
    let due: Vec<usize> = (0..pools.len()).filter(|i| states[*i].is_some() && !bands.get(&pools[*i].id).is_some_and(|e| e.b.iter().any(|x| at - x.t < MIN_BAND_AGE))).collect();
    let mut wants = Vec::new();
    for &i in &due {
        let (k, st) = (pools[i].kind, states[i].as_ref().unwrap());
        let t = st.tick as f64;
        let (a, z) = (array_start(k, (t + tick_of(0.93)).floor() as i64, st.spacing), array_start(k, (t + tick_of(1.07)).ceil() as i64, st.spacing));
        let span = ticks_per_array(k) * st.spacing;
        if (z - a) / span + 1 > MAX_ARRAYS_PER_POOL {
            continue;
        }
        let mut s = a;
        while s <= z {
            wants.push((i, s));
            s += span;
        }
    }
    let ticks = read_ticks(http, &pools, &states, &wants).await;
    let mut opened = 0;
    for &i in &due {
        let st = states[i].as_ref().unwrap();
        let Some(list) = ticks.get(&i) else { continue };
        let Some((lo, hi)) = pick_edges(st, list) else { continue };
        let ins = inside(st, lo, hi, list.get(&lo), list.get(&hi));
        if !ins.ok {
            continue;
        }
        bands.entry(pools[i].id.clone()).or_default().b.push(Band { t: at, lo, hi, f0: ins.f0.to_string(), f1: ins.f1.to_string(), sp: st.sqrt_p, s: None });
        opened += 1;
    }

    let listed: HashSet<&String> = pools.iter().map(|p| &p.id).collect();
    bands.retain(|id, _| listed.contains(id));
    let measured = yields.len();
    {
        let mut g = STATE.lock().unwrap();
        g.bands = bands;
        g.yields = yields;
        crate::persist::save("rangeyield-solana", &*g);
    }
    Some((measured, closed, opened))
}

/// Band edges as the EVM reader picks them: the initialized ticks nearest -5% and +5% within 3.5% to 7%, else the
/// nearest further out inside the ±7% read (measure then scales the wider band to ±5%). None when a side has none.
fn pick_edges(st: &State, ticks: &HashMap<i64, (u128, u128)>) -> Option<(i64, i64)> {
    let t = st.tick as f64;
    let lo_w = ((t + tick_of(0.93)).ceil() as i64, (t + tick_of(0.965)).floor() as i64);
    let hi_w = ((t + tick_of(1.035)).ceil() as i64, (t + tick_of(1.07)).floor() as i64);
    let (lo_t, hi_t) = (t + tick_of(1.0 - RANGE / 100.0), t + tick_of(1.0 + RANGE / 100.0));
    let nearest = |w: (i64, i64), target: f64| ticks.keys().filter(|k| **k >= w.0 && **k <= w.1).min_by(|a, b| ((**a as f64) - target).abs().total_cmp(&((**b as f64) - target).abs())).copied();
    let lo = nearest(lo_w, lo_t).or_else(|| ticks.keys().filter(|k| **k < lo_w.0).max().copied())?;
    let hi = nearest(hi_w, hi_t).or_else(|| ticks.keys().filter(|k| **k > hi_w.1).min().copied())?;
    (lo < st.tick && hi > st.tick && lo < hi).then_some((lo, hi))
}

#[cfg(test)]
mod tests {
    /// Live: decodes the busiest Orca and Raydium SOL-USDC pools and their tick arrays, and opens a band on each.
    /// cargo test sol_range_live -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn sol_range_live() {
        let http = reqwest::Client::new();
        let pools = vec![
            super::SPool { id: "Czfq3xZZDmsdGdUyrNLtRhGc47cXcZtLG4crryfu44zE".into(), kind: super::Kind::Orca },
            super::SPool { id: "3ucNos4NbumPLZNWztqGHNFFgkHeRMBQAVemeeomsUxv".into(), kind: super::Kind::Raydium },
        ];
        let raw = super::accounts(&http, &pools.iter().map(|p| p.id.clone()).collect::<Vec<_>>()).await;
        let states: Vec<Option<super::State>> = raw.iter().zip(&pools).map(|(d, p)| d.as_deref().and_then(|d| super::decode_pool(p.kind, d))).collect();
        for (i, p) in pools.iter().enumerate() {
            let st = states[i].clone().expect("pool decoded");
            println!("{:?} {st:?}", p.kind);
            let k = p.kind;
            let span = super::ticks_per_array(k) * st.spacing;
            let a = super::array_start(k, st.tick - 800, st.spacing);
            let z = super::array_start(k, st.tick + 800, st.spacing);
            let wants: Vec<(usize, i64)> = (0..).map(|n| a + n * span).take_while(|s| *s <= z).map(|s| (i, s)).collect();
            let ticks = super::read_ticks(&http, &pools, &states, &wants).await;
            let list = ticks.get(&i).cloned().unwrap_or_default();
            let mut ks: Vec<i64> = list.keys().copied().collect();
            ks.sort();
            println!("  arrays {} initialized ticks {} first {:?} last {:?} all on spacing {}", wants.len(), ks.len(), ks.first(), ks.last(), ks.iter().all(|t| t % st.spacing == 0));
            let edges = super::pick_edges(&st, &list);
            println!("  edges {edges:?} (current {})", st.tick);
            if let Some((lo, hi)) = edges {
                let ins = super::inside(&st, lo, hi, list.get(&lo), list.get(&hi));
                println!("  inside ok {} f0 {} f1 {} (global {} {})", ins.ok, ins.f0 >> 64, ins.f1 >> 64, st.g0, st.g1);
            }
        }
    }
}

#[cfg(test)]
mod scale_test {
    /// Live: a ±5% band on SOL-USDC read twice 3 minutes apart, annualized. Checks the Q64 scaling (expect tens to a
    /// few hundred percent, not millions). cargo test sol_range_scale -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn sol_range_scale() {
        let http = reqwest::Client::new();
        let pools = vec![
            super::SPool { id: "Czfq3xZZDmsdGdUyrNLtRhGc47cXcZtLG4crryfu44zE".into(), kind: super::Kind::Orca },
            super::SPool { id: "3ucNos4NbumPLZNWztqGHNFFgkHeRMBQAVemeeomsUxv".into(), kind: super::Kind::Raydium },
        ];
        let ids: Vec<String> = pools.iter().map(|p| p.id.clone()).collect();
        let read = |edges: Option<Vec<(i64, i64)>>| {
            let (http, pools, ids) = (http.clone(), pools.clone(), ids.clone());
            async move {
                let raw = super::accounts(&http, &ids).await;
                let states: Vec<Option<super::State>> = raw.iter().zip(&pools).map(|(d, p)| d.as_deref().and_then(|d| super::decode_pool(p.kind, d))).collect();
                let mut out = Vec::new();
                for (i, p) in pools.iter().enumerate() {
                    let st = states[i].clone().unwrap();
                    let span = super::ticks_per_array(p.kind) * st.spacing;
                    let (a, z) = (super::array_start(p.kind, st.tick - 800, st.spacing), super::array_start(p.kind, st.tick + 800, st.spacing));
                    let wants: Vec<(usize, i64)> = (0..).map(|n| a + n * span).take_while(|s| *s <= z).map(|s| (i, s)).collect();
                    let t = super::read_ticks(&http, &pools, &states, &wants).await;
                    let list = t.get(&i).cloned().unwrap_or_default();
                    let (lo, hi) = edges.as_ref().map(|e| e[i]).unwrap_or_else(|| super::pick_edges(&st, &list).unwrap());
                    out.push((st.clone(), lo, hi, super::inside(&st, lo, hi, list.get(&lo), list.get(&hi))));
                }
                out
            }
        };
        let first = read(None).await;
        let t0 = std::time::Instant::now();
        tokio::time::sleep(std::time::Duration::from_secs(180)).await;
        let second = read(Some(first.iter().map(|x| (x.1, x.2)).collect())).await;
        let secs = t0.elapsed().as_secs_f64();
        for (i, name) in ["Orca", "Raydium"].iter().enumerate() {
            let (s0, lo, hi, a) = &first[i];
            let (s1, _, _, b) = &second[i];
            let q128 = 2f64.powi(128);
            let d0 = f64::from(b.f0.wrapping_sub(a.f0)) / q128;
            let d1 = f64::from(b.f1.wrapping_sub(a.f1)) / q128;
            let price = s1.sqrt_p * s1.sqrt_p;
            let (sa, sb) = (1.0001f64.powf(*lo as f64 / 2.0), 1.0001f64.powf(*hi as f64 / 2.0));
            let (h0, h1) = super::super::amounts_per_l(s0.sqrt_p, sa, sb);
            let hold = h0 * price + h1;
            let apr = (d0 * price + d1) / hold * (365.0 * 86400.0 / secs) * 100.0;
            println!("{name}: {secs:.0}s band {lo}..{hi} fee APR {apr:.1}% (d0 {d0:.3e} d1 {d1:.3e})");
        }
    }
}

#[cfg(test)]
mod run_test {
    /// Live: the daily run on today's Orca and Raydium pools (opens bands; closes none on a first run).
    /// cargo test sol_range_run -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn sol_range_run() {
        let http = reqwest::Client::new();
        let mut notes = serde_json::Map::new();
        let rows = crate::poolsync::solana_pools(&http, &mut notes).await;
        let n = super::pools_for(&rows).len();
        let t = std::time::Instant::now();
        let r = super::refresh(&http, &rows).await;
        println!("pools {n} result (measured, closed, opened) {r:?} in {}s", t.elapsed().as_secs());
    }
}
