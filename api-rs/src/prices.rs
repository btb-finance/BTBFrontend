//! Live token prices in USD, read from the pools themselves on chain: no price feed, no rate limit.
//!
//! - Which pools: every EVM pool in the snapshot with $10K+ TVL on a chain the RPC pool serves (rpcpool.rs: chainlist
//!   nodes, ranked and replaced by this server). Uniswap V3 style pools (Uniswap, Sushi, PancakeSwap V3, Aerodrome
//!   Slipstream...) give `slot0()`, V2 style pools (Uniswap V2, Aerodrome basic...) give `getReserves()`, Uniswap V4
//!   pools give `StateView.getSlot0(id)`. Each pool's kind is found by asking once.
//! - How often: every chain is read every 10 seconds, all its pools in one or a few small programs that give 48 bytes
//!   back for each (poolmap.rs); what they leave open is asked call by call as before.
//!   Reading state (not swap events) gives a price for quiet pools too.
//! - Dollars: the main USD stablecoins of the chain (by symbol, and only the address holding the most liquidity, so a
//!   fake "USDC" never anchors) are $1. Then every other token takes its price from its deepest pool against an
//!   already priced token ($50K+ TVL), over up to four hops (token to WETH to USDC). Thin pools never set a price.
//! - Out: token_price and pool_price tools (MCP and REST), the live tick stream, and portfolio::prices, which reads
//!   these first and asks DefiLlama only for what is not here.

use crate::launchpads::{selector, unhex};
use crate::snapshot::Shared;
use axum::response::sse::{Event, KeepAlive, Sse};
use bytes::Bytes;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::sync::{LazyLock, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

const EVERY: Duration = Duration::from_secs(10);
const MIN_TRACK_TVL: f64 = 10_000.0;
const MIN_PRICE_TVL: f64 = 50_000.0;
/// A stablecoin address anchors at $1 only with this much TVL across its pools.
const MIN_ANCHOR_TVL: f64 = 1_000_000.0;
/// No coin with a real market costs more than this (whole bitcoins cost about a tenth of it).
const MOST_USD: f64 = 1_000_000.0;
/// Plain dollar stablecoins (not yield-bearing ones such as sUSDe, whose price is above $1).
const ANCHORS: &[&str] = &["USDC", "USDT", "USDT0", "USD₮0", "DAI", "USDS", "USDC.E", "USDBC", "USDG", "PYUSD", "FDUSD", "USD1", "RLUSD", "USDB"];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Unknown,
    V3,
    V2,
    /// Aerodrome / Velodrome stable pools: x³y + xy³ curve, so the reserves ratio is not the price.
    V2Stable,
    V4,
    Dead,
}

/// What one Multicall answer is for.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Ask {
    Slot0,
    Reserves,
    Stable,
    Liquidity,
}

#[derive(Clone)]
struct Tracked {
    pool: String,
    t0: String,
    t1: String,
    s0: String,
    s1: String,
    dex: String,
    tvl: f64,
}

#[derive(Clone, Debug)]
pub struct PoolPx {
    pub pool: String,
    pub pair: String,
    pub dex: String,
    pub token0: String,
    pub token1: String,
    pub symbol0: String,
    pub symbol1: String,
    /// token1 per token0, in whole tokens.
    pub price1_per0: f64,
    pub tvl: f64,
    /// Liquidity at the current price (concentrated pools): a pool whose positions are all out of range keeps a
    /// stale price nobody trades against, so it never prices a token.
    pub active: bool,
    /// The price as a tick (concentrated pools).
    pub tick: Option<i32>,
    pub at: Instant,
}

#[derive(Clone, Debug)]
pub struct TokenPx {
    pub symbol: String,
    pub usd: f64,
    /// The pool the price came from, and its TVL.
    pub pool: String,
    pub pool_tvl: f64,
    pub anchor: bool,
    /// Pools that could price it, and how many of them agree within 2% of the price given.
    pub pools: usize,
    pub agree: usize,
    /// False when only pools without liquidity at their price could price it (their last trade price).
    pub live: bool,
    pub at: Instant,
}

#[derive(Default)]
struct Store {
    pools: HashMap<(i64, String), PoolPx>,
    tokens: HashMap<(i64, String), TokenPx>,
    kinds: HashMap<(i64, String), Kind>,
    decimals: HashMap<(i64, String), u32>,
    rounds: HashMap<i64, (Instant, usize, usize)>,
    /// The last price each token had from a pool with liquidity. As many entries as `tokens`.
    last_live: HashMap<(i64, String), (f64, Instant)>,
}

static STORE: LazyLock<RwLock<Store>> = LazyLock::new(Default::default);
static TICKS: LazyLock<broadcast::Sender<Bytes>> = LazyLock::new(|| broadcast::channel(4096).0);

fn addr(s: &str) -> Option<String> {
    let a = s.trim().to_lowercase();
    (a.len() == 42 && a.starts_with("0x") && a[2..].chars().all(|c| c.is_ascii_hexdigit())).then_some(a)
}

/// A 32-byte word as f64 (enough precision for a price; never overflows like u128 would for a uint160).
fn word_f64(b: &[u8], i: usize) -> Option<f64> {
    let w = b.get(i * 32..i * 32 + 32)?;
    Some(w.iter().fold(0.0, |acc, x| acc * 256.0 + *x as f64))
}

/// A chain by any name this file itself gives it: the stream says "HyperEVM", so asking for hyperevm must work.
fn chain_named(name: &str) -> Option<i64> {
    let key = crate::pools::chain_key(name);
    crate::pools::chain_name_id(name).or_else(|| crate::rpcpool::chains().into_iter().find(|c| crate::pools::chain_key(&crate::portfolio::chain_label(*c)) == key))
}

fn chain_of(p: &crate::pools::Pool) -> Option<i64> {
    crate::pools::chain_id_of(p)
}

/// The pools to follow, per chain, from the snapshot.
fn tracked(snap: &crate::snapshot::Snapshot, served: &HashSet<i64>) -> HashMap<i64, Vec<Tracked>> {
    let mut out: HashMap<i64, Vec<Tracked>> = HashMap::new();
    for p in &snap.pools {
        let Some(chain) = chain_of(p).filter(|c| served.contains(c)) else { continue };
        if p.tvl() < MIN_TRACK_TVL {
            continue;
        }
        let id = p.id.trim().to_lowercase();
        let v4 = id.len() == 66 && id.starts_with("0x");
        if !(v4 || addr(&id).is_some()) {
            continue;
        }
        let toks = p.tokens();
        if toks.len() != 2 {
            continue;
        }
        // V4 pools may hold native ETH (address zero), which the snapshot lists as 0x000...0 or 0xeee...e.
        let norm = |t: &str| -> Option<String> {
            let a = addr(t)?;
            Some(if v4 && a.starts_with("0xeeeeeeeeee") { "0x0000000000000000000000000000000000000000".into() } else { a })
        };
        let (Some(a), Some(b)) = (norm(&toks[0]), norm(&toks[1])) else { continue };
        if a == b {
            continue;
        }
        let syms: Vec<&str> = p.pair.split('-').collect();
        let (sa, sb) = if syms.len() == 2 { (syms[0].to_string(), syms[1].to_string()) } else { (String::new(), String::new()) };
        // Pools order their tokens by address: token0 is the smaller.
        let (t0, t1, s0, s1) = if a < b { (a, b, sa, sb) } else { (b, a, sb, sa) };
        out.entry(chain).or_default().push(Tracked { pool: id, t0, t1, s0, s1, dex: crate::tools::dex_label(p), tvl: p.tvl() });
    }
    out
}

pub fn start(http: reqwest::Client, snap: Shared) {
    tokio::spawn(async move {
        let served: HashSet<i64> = crate::rpcpool::chains().into_iter().collect();
        let mut running: HashSet<i64> = HashSet::new();
        loop {
            let s = snap.read().await.clone();
            if let Some(s) = s {
                let by_chain = tracked(&s, &served);
                for (chain, _) in by_chain.iter() {
                    if running.insert(*chain) {
                        let (http, snap, served) = (http.clone(), snap.clone(), served.clone());
                        let chain = *chain;
                        tokio::spawn(async move {
                            loop {
                                let pools = match snap.read().await.clone() {
                                    Some(s) => tracked(&s, &served).remove(&chain).unwrap_or_default(),
                                    None => vec![],
                                };
                                let started = Instant::now();
                                round(&http, chain, &pools).await;
                                tokio::time::sleep(EVERY.saturating_sub(started.elapsed()).max(Duration::from_secs(2))).await;
                            }
                        });
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    });
}

/// What the chain said about one pool. Everything is None when it was asked and did not answer that.
#[derive(Clone, Default, Debug, PartialEq)]
struct Read {
    /// The square root price as stored (times 2^96).
    slot0: Option<f64>,
    tick: Option<i32>,
    reserves: Option<(f64, f64)>,
    stable: bool,
    liquidity: Option<f64>,
}

/// The usual questions per pool by its kind; a pool of unknown kind is asked everything once.
fn questions(pools: &[Tracked], kinds: &[Kind], state_view: Option<&str>, skip: &[Option<Read>]) -> (Vec<(String, Vec<u8>)>, Vec<(usize, Ask)>) {
    let sel = |s: &str| unhex(&selector(s));
    let (sel_slot0, sel_res, sel_stable, sel_liq) = (sel("slot0()"), sel("getReserves()"), sel("stable()"), sel("liquidity()"));
    let mut calls: Vec<(String, Vec<u8>)> = Vec::new();
    let mut slots: Vec<(usize, Ask)> = Vec::new();
    for (i, (p, k)) in pools.iter().zip(kinds).enumerate() {
        if skip[i].is_some() {
            continue;
        }
        let mut ask = |to: &str, data: &Vec<u8>, what: Ask| {
            calls.push((to.to_string(), data.clone()));
            slots.push((i, what));
        };
        match k {
            Kind::V3 => {
                ask(&p.pool, &sel_slot0, Ask::Slot0);
                ask(&p.pool, &sel_liq, Ask::Liquidity);
            }
            Kind::V2 | Kind::V2Stable => ask(&p.pool, &sel_res, Ask::Reserves),
            Kind::V4 => {
                if let Some(sv) = state_view {
                    let mut d = sel("getSlot0(bytes32)");
                    d.extend(unhex(&p.pool));
                    ask(sv, &d, Ask::Slot0);
                    let mut d = sel("getLiquidity(bytes32)");
                    d.extend(unhex(&p.pool));
                    ask(sv, &d, Ask::Liquidity);
                }
            }
            Kind::Unknown => {
                ask(&p.pool, &sel_slot0, Ask::Slot0);
                ask(&p.pool, &sel_liq, Ask::Liquidity);
                ask(&p.pool, &sel_res, Ask::Reserves);
                ask(&p.pool, &sel_stable, Ask::Stable);
            }
            Kind::Dead => {}
        }
    }
    (calls, slots)
}

/// Puts the usual answers with their pools.
fn sort_in(slots: &[(usize, Ask)], res: Vec<Option<Vec<u8>>>, out: &mut [Option<Read>]) {
    for ((i, what), r) in slots.iter().zip(res) {
        let Some(b) = r else { continue };
        let g = out[*i].get_or_insert_default();
        match what {
            Ask::Slot0 if b.len() >= 32 * 4 => {
                g.slot0 = word_f64(&b, 0).filter(|x| *x > 0.0);
                g.tick = Some(i32::from_be_bytes([b[61], b[62], b[63], 0]) >> 8);
            }
            Ask::Reserves if b.len() >= 64 => g.reserves = word_f64(&b, 0).zip(word_f64(&b, 1)).filter(|(a, b)| *a > 0.0 && *b > 0.0),
            Ask::Stable => g.stable = b.len() == 32 && word_f64(&b, 0) == Some(1.0),
            Ask::Liquidity => g.liquidity = word_f64(&b, 0),
            _ => {}
        }
    }
}

/// Pools of a known kind through one program; the ones it leaves open stay None.
async fn read_compact(http: &reqwest::Client, chain: i64, pools: &[Tracked], kinds: &[Kind], state_view: Option<&str>, block: Option<u64>) -> Vec<Option<Read>> {
    use crate::poolmap::{Ask as Pool, State};
    let mut out: Vec<Option<Read>> = vec![None; pools.len()];
    let mut which = Vec::new();
    let mut asks = Vec::new();
    for (i, (p, k)) in pools.iter().zip(kinds).enumerate() {
        let id = unhex(&p.pool);
        let ask = match k {
            Kind::V3 => id.try_into().ok().map(Pool::V3),
            Kind::V2 | Kind::V2Stable => id.try_into().ok().map(Pool::V2),
            Kind::V4 if state_view.is_some() => id.try_into().ok().map(Pool::V4),
            _ => None,
        };
        if let Some(a) = ask {
            which.push(i);
            asks.push(a);
        }
    }
    let float = |b: &[u8]| b.iter().fold(0.0, |acc, x| acc * 256.0 + *x as f64);
    for (i, s) in which.into_iter().zip(crate::poolmap::states(http, chain, &asks, state_view, block).await) {
        out[i] = s.map(|s| match s {
            State::Tick { sqrt, tick, liquidity } => Read { slot0: Some(float(&sqrt)).filter(|x| *x > 0.0), tick: Some(tick), liquidity: Some(float(&liquidity.to_be_bytes())), ..Read::default() },
            State::Reserves(a, b) => Read { reserves: Some((float(&a.to_be_bytes()), float(&b.to_be_bytes()))).filter(|(a, b)| *a > 0.0 && *b > 0.0), ..Read::default() },
        });
    }
    out
}

/// Every pool: the compact way first, then the usual questions for the rest.
async fn read_all(http: &reqwest::Client, chain: i64, pools: &[Tracked], kinds: &[Kind], state_view: Option<&str>, block: Option<u64>) -> Vec<Option<Read>> {
    let mut out = read_compact(http, chain, pools, kinds, state_view, block).await;
    let (calls, slots) = questions(pools, kinds, state_view, &out);
    if !calls.is_empty() {
        let res = crate::positions::mc_at(http, chain, &calls, block).await;
        sort_in(&slots, res, &mut out);
    }
    out
}

/// One read of every pool on a chain, then the USD prices.
async fn round(http: &reqwest::Client, chain: i64, pools: &[Tracked]) {
    if pools.is_empty() {
        return;
    }
    let sel_dec = unhex(&selector("decimals()"));
    let state_view = crate::positions::v4_of(chain).map(|v| v.1.to_lowercase());
    // Decimals for tokens not seen yet (native ETH is 18).
    let need: Vec<String> = {
        let st = STORE.read().unwrap();
        let mut set: HashSet<String> = HashSet::new();
        for p in pools {
            for t in [&p.t0, &p.t1] {
                if !st.decimals.contains_key(&(chain, t.clone())) && !t.starts_with("0x000000000000000000000000000000000000000") {
                    set.insert(t.clone());
                }
            }
        }
        set.into_iter().collect()
    };
    if !need.is_empty() {
        let calls: Vec<(String, Vec<u8>)> = need.iter().map(|t| (t.clone(), sel_dec.clone())).collect();
        let res = crate::positions::mc(http, chain, &calls).await;
        let mut st = STORE.write().unwrap();
        for (t, r) in need.iter().zip(res) {
            if let Some(d) = r.and_then(|b| word_f64(&b, 0)).filter(|d| *d <= 36.0) {
                st.decimals.insert((chain, t.clone()), d as u32);
            }
        }
    }
    // The calls per pool by its kind; a pool of unknown kind is asked everything once.
    let kinds: Vec<Kind> = {
        let st = STORE.read().unwrap();
        pools.iter().map(|p| if p.pool.len() == 66 { Kind::V4 } else { st.kinds.get(&(chain, p.pool.clone())).copied().unwrap_or(Kind::Unknown) }).collect()
    };
    let reads = read_all(http, chain, pools, &kinds, state_view.as_deref(), None).await;
    let now = Instant::now();
    let mut answered = 0usize;
    let mut st = STORE.write().unwrap();
    let mut found: HashMap<usize, (Kind, f64, bool)> = HashMap::new();
    for (i, k) in kinds.iter().enumerate() {
        let Some(g) = &reads[i] else { continue };
        let p = &pools[i];
        let native = |t: &str| t.starts_with("0x000000000000000000000000000000000000000");
        let d0 = if native(&p.t0) { Some(18) } else { st.decimals.get(&(chain, p.t0.clone())).copied() };
        let d1 = if native(&p.t1) { Some(18) } else { st.decimals.get(&(chain, p.t1.clone())).copied() };
        let (Some(d0), Some(d1)) = (d0, d1) else { continue };
        let scale = 10f64.powi(d0 as i32 - d1 as i32);
        let Read { slot0, reserves, stable, liquidity: liq, .. } = *g;
        let kind = match k {
            Kind::Unknown if slot0.is_some() => Kind::V3,
            Kind::Unknown if reserves.is_some() => if stable { Kind::V2Stable } else { Kind::V2 },
            other => *other,
        };
        let (price, active) = match kind {
            Kind::V3 | Kind::V4 => match slot0 {
                Some(sq) => {
                    let r = sq / 2f64.powi(96);
                    (r * r * scale, liq.is_some_and(|l| l > 0.0))
                }
                None => continue,
            },
            Kind::V2 => match reserves {
                Some((r0, r1)) => (r1 / r0 * scale, true),
                None => continue,
            },
            Kind::V2Stable => match reserves {
                Some((r0, r1)) => {
                    // Marginal price on x³y + xy³ = k, in whole tokens.
                    let (x, y) = (r0 / 10f64.powi(d0 as i32), r1 / 10f64.powi(d1 as i32));
                    ((3.0 * x * x * y + y * y * y) / (x * x * x + 3.0 * x * y * y), true)
                }
                None => continue,
            },
            _ => continue,
        };
        if price.is_finite() && price > 0.0 {
            found.insert(i, (kind, price, active));
        }
    }
    for (i, p) in pools.iter().enumerate() {
        let key = (chain, p.pool.clone());
        match found.get(&i) {
            Some((k, price, active)) => {
                answered += 1;
                if p.pool.len() == 42 {
                    st.kinds.insert(key.clone(), *k);
                }
                let changed = st.pools.get(&key).is_none_or(|old| ((old.price1_per0 - price) / price).abs() > 1e-4);
                let px = PoolPx { pool: p.pool.clone(), pair: format!("{}-{}", p.s0, p.s1), dex: p.dex.clone(), token0: p.t0.clone(), token1: p.t1.clone(), symbol0: p.s0.clone(), symbol1: p.s1.clone(), price1_per0: *price, tvl: p.tvl, active: *active, tick: reads[i].as_ref().and_then(|r| r.tick), at: now };
                if changed {
                    let _ = TICKS.send(Bytes::from(pool_json(chain, &px).to_string()));
                }
                st.pools.insert(key, px);
            }
            // A pool that answered neither read (a stable-swap or another design) is not asked again.
            None if kinds[i] == Kind::Unknown && reads[i].is_some() => {
                st.kinds.insert(key, Kind::Dead);
            }
            None => {}
        }
    }
    usd(&mut st, chain, now);
    st.rounds.insert(chain, (now, pools.len(), answered));
}

/// The price this token had when a pool with liquidity last gave one: here within a day, or now on another chain
/// under the same address.
fn seen_live(st: &Store, chain: i64, token: &str) -> Option<f64> {
    st.last_live.get(&(chain, token.to_string())).filter(|x| x.1.elapsed() < Duration::from_hours(24)).map(|x| x.0).or_else(|| {
        st.last_live.iter().find(|((c, t), x)| *c != chain && t == token && x.1.elapsed() < Duration::from_mins(2)).map(|(_, x)| x.0)
    })
}

/// Whether a last trade price from a pool without liquidity is too far off to show: more than any coin costs, a
/// dollar coin (or one that grows from a dollar) nowhere near a dollar, or 100 times off the last live price.
fn absurd(usd: f64, symbol: &str, live: Option<f64>) -> bool {
    let far = |from: f64, times: f64| usd > from * times || usd < from / times;
    !(1e-18..=MOST_USD).contains(&usd) || crate::pools::is_usd_stable(symbol) && far(1.0, 3.0) || live.is_some_and(|l| far(l, 100.0))
}

/// Dollar prices for a chain from its pool prices.
fn usd(st: &mut Store, chain: i64, now: Instant) {
    let pools: Vec<PoolPx> = st.pools.iter().filter(|((c, _), p)| *c == chain && now.duration_since(p.at) < Duration::from_mins(5)).map(|(_, p)| p.clone()).collect();
    // Anchors: per stablecoin symbol, only the address with the most pool TVL, and only with $1M+.
    let mut by_sym: HashMap<String, HashMap<String, f64>> = HashMap::new();
    for p in &pools {
        for (t, s) in [(&p.token0, &p.symbol0), (&p.token1, &p.symbol1)] {
            let u = s.to_uppercase();
            if ANCHORS.contains(&u.as_str()) {
                *by_sym.entry(u).or_default().entry(t.clone()).or_default() += p.tvl;
            }
        }
    }
    let mut price: HashMap<String, (f64, String, f64, bool, String)> = HashMap::new();
    for (sym, addrs) in by_sym {
        if let Some((a, tvl)) = addrs.into_iter().max_by(|x, y| x.1.total_cmp(&y.1)).filter(|(_, tvl)| *tvl >= MIN_ANCHOR_TVL) {
            price.insert(a, (1.0, String::new(), tvl, true, sym));
        }
    }
    if price.is_empty() {
        return;
    }
    let deep: Vec<&PoolPx> = pools.iter().filter(|p| p.tvl >= MIN_PRICE_TVL).collect();
    let mut counts: HashMap<String, (usize, usize, bool)> = HashMap::new();
    // Tokens priced only from a last trade price (no pool with liquidity at its price). They keep that price for
    // token_price, labelled low confidence, but never price another token: a stale price would pass on as "live".
    let mut stale: HashSet<String> = HashSet::new();
    // Hop by hop: every pool linking an unpriced token to a priced one is a candidate; the TVL-weighted median of the
    // candidates is the price, so one odd pool cannot set it.
    for _ in 0..4 {
        let mut cands: HashMap<String, Vec<(f64, f64, String, String, bool)>> = HashMap::new();
        for p in &deep {
            let base = |t: &String| price.get(t).filter(|_| !stale.contains(t));
            match (base(&p.token0), base(&p.token1)) {
                (Some(x), None) => cands.entry(p.token1.clone()).or_default().push((x.0 / p.price1_per0, p.tvl, p.pool.clone(), p.symbol1.clone(), p.active)),
                (None, Some(y)) => cands.entry(p.token0.clone()).or_default().push((y.0 * p.price1_per0, p.tvl, p.pool.clone(), p.symbol0.clone(), p.active)),
                _ => {}
            }
        }
        if cands.is_empty() {
            break;
        }
        for (t, mut c) in cands {
            c.retain(|x| x.0.is_finite() && x.0 > 0.0);
            if c.is_empty() {
                continue;
            }
            // Pools with liquidity at their price first; out-of-range pools only when nothing else can price it.
            let live = c.iter().any(|x| x.4);
            if live {
                c.retain(|x| x.4);
            }
            c.sort_by(|a, b| a.0.total_cmp(&b.0));
            let total: f64 = c.iter().map(|x| x.1).sum();
            let mut acc = 0.0;
            let med = c.iter().find(|x| {
                acc += x.1;
                acc >= total / 2.0
            }).map(|x| x.0).unwrap_or(c[0].0);
            let near: Vec<&(f64, f64, String, String, bool)> = c.iter().filter(|x| ((x.0 - med) / med).abs() <= 0.02).collect();
            // The price shown comes from the deepest pool that agrees with the median.
            let best = near.iter().max_by(|a, b| a.1.total_cmp(&b.1)).copied().unwrap_or(&c[0]);
            counts.insert(t.clone(), (c.len(), near.len(), live));
            if !live {
                stale.insert(t.clone());
            }
            price.insert(t, (best.0, best.2.clone(), best.1, false, best.3.clone()));
        }
    }
    for (t, (v, pool, tvl, anchor, sym)) in price {
        let (n, agree, live) = counts.get(&t).copied().unwrap_or((1, 1, true));
        // The last price of an empty pool can be anything. One that makes no sense is no price at all.
        if !live && absurd(v, &sym, seen_live(st, chain, &t)) {
            st.tokens.remove(&(chain, t));
            continue;
        }
        if live {
            st.last_live.insert((chain, t.clone()), (v, now));
        }
        st.tokens.insert((chain, t), TokenPx { symbol: sym, usd: v, pool, pool_tvl: tvl, anchor, pools: n, agree, live, at: now });
    }
}

// ---- reading ----

/// Live USD prices for (chain, token) keys that were read in the last two minutes. Only prices backed by a pool with
/// liquidity at its price: a last trade price can be off by any amount (sUSDS once read 4.7e48 USD), so callers fall
/// back to their other source instead.
pub fn usd_of(keys: &[(i64, String)]) -> HashMap<(i64, String), f64> {
    let st = STORE.read().unwrap();
    keys.iter()
        .filter_map(|(c, a)| {
            let k = (*c, a.to_lowercase());
            st.tokens.get(&k).filter(|t| t.live && t.at.elapsed() < Duration::from_mins(2)).map(|t| (k, t.usd))
        })
        .collect()
}

fn pool_json(chain: i64, p: &PoolPx) -> Value {
    let mut v = json!({
        "chainId": chain, "chain": crate::portfolio::chain_label(chain), "pool": p.pool, "pair": p.pair, "dex": p.dex,
        "token0": { "address": p.token0, "symbol": p.symbol0 }, "token1": { "address": p.token1, "symbol": p.symbol1 },
        "price1Per0": p.price1_per0, "price0Per1": 1.0 / p.price1_per0, "tvlUsd": p.tvl.round(), "liquidityAtPrice": p.active, "secondsAgo": p.at.elapsed().as_secs(),
    });
    if let Some(t) = p.tick {
        v["tick"] = json!(t);
    }
    v
}

fn token_json(chain: i64, addr: &str, t: &TokenPx) -> Value {
    json!({
        "chainId": chain, "chain": crate::portfolio::chain_label(chain), "token": addr, "symbol": t.symbol, "priceUsd": t.usd,
        "change24hPct": if t.anchor { Some(0.0) } else { crate::pricepast::change_24h(chain, addr, t.usd) },
        "from": if t.anchor { json!("dollar stablecoin, counted as $1") } else { json!({ "pool": t.pool, "poolTvlUsd": t.pool_tvl.round(), "poolsChecked": t.pools, "poolsAgreeing": t.agree }) },
        "confidence": if !t.live { "low: last trade price, no liquidity at the current price" } else if t.anchor || t.agree >= 2 { "high" } else if t.pools == 1 { "single pool" } else { "low: pools disagree" },
        "secondsAgo": t.at.elapsed().as_secs(),
    })
}

use crate::tools::{bad, opt_num, opt_str, ToolError};

/// token_price: one token (address or symbol), or the most liquid priced tokens of a chain.
pub fn token_price(a: &Map<String, Value>) -> Result<Value, ToolError> {
    let chain = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required"))?;
    let cid = chain_named(&chain).ok_or_else(|| bad(format!("unknown chain \"{chain}\"")))?;
    let st = STORE.read().unwrap();
    let mut rows: Vec<(&String, &TokenPx)> = st.tokens.iter().filter(|((c, _), t)| *c == cid && t.at.elapsed() < Duration::from_mins(2)).map(|((_, a), t)| (a, t)).collect();
    if let Some(q) = opt_str(a, "token")?.filter(|q| !q.trim().is_empty()) {
        let q = q.trim().to_lowercase();
        rows.retain(|(a, t)| **a == q || t.symbol.to_lowercase() == q);
        // A symbol several tokens share: the one with the deepest pool is the real one.
        rows.sort_by(|x, y| y.1.pool_tvl.total_cmp(&x.1.pool_tvl));
        let Some((addr, t)) = rows.first() else {
            return Err(ToolError(format!("No live price for {q} on {chain}: no pool with $50K+ liquidity links it to a dollar stablecoin. Use find_token or quick_token_check.")));
        };
        let mut out = token_json(cid, addr, t);
        if rows.len() > 1 {
            out["otherTokensWithThisSymbol"] = json!(rows[1..].iter().take(5).map(|(a, t)| json!({ "token": a, "priceUsd": t.usd, "poolTvlUsd": t.pool_tvl.round() })).collect::<Vec<_>>());
        }
        return Ok(out);
    }
    rows.sort_by(|x, y| y.1.pool_tvl.total_cmp(&x.1.pool_tvl));
    let n = opt_num(a, "limit")?.unwrap_or(50.0).clamp(1.0, 500.0) as usize;
    let round = st.rounds.get(&cid);
    Ok(json!({
        "chain": crate::portfolio::chain_label(cid), "priced": rows.len(),
        "lastReadSecondsAgo": round.map(|r| r.0.elapsed().as_secs()), "poolsRead": round.map(|r| r.2), "poolsFollowed": round.map(|r| r.1),
        "poolsWithLiquidityAtPrice": st.pools.iter().filter(|((c, _), p)| *c == cid && p.active).count(),
        "tokens": rows.iter().take(n).map(|(a, t)| token_json(cid, a, t)).collect::<Vec<_>>(),
        "how": "Read from the pools on chain every 10 seconds; each token priced through its deepest pool ($50K+) to a dollar stablecoin.",
    }))
}

/// pool_price: a pool's live price both ways.
pub fn pool_price(a: &Map<String, Value>) -> Result<Value, ToolError> {
    let raw = opt_str(a, "pool")?.ok_or_else(|| bad("pool is required"))?;
    let (chain, id) = match raw.split_once(':') {
        Some((c, i)) => (c.to_string(), i.to_string()),
        None => (opt_str(a, "chain")?.ok_or_else(|| bad("chain is required (or a pool key like base:0x...)"))?, raw),
    };
    let cid = chain_named(&chain).ok_or_else(|| bad(format!("unknown chain \"{chain}\"")))?;
    let st = STORE.read().unwrap();
    let p = st.pools.get(&(cid, id.trim().to_lowercase())).ok_or_else(|| ToolError("No live price for this pool: it is not followed (EVM pools with $10K+ TVL), or its design is not read yet (stable-swap pools).".into()))?;
    Ok(pool_json(cid, p))
}

pub fn definitions(read: &Value) -> Vec<Value> {
    vec![
        json!({ "name": "token_price", "title": "Live token price",
            "description": "A token's USD price read live from on-chain pools every 10 seconds (no price feed): through its deepest pool to a dollar stablecoin, with the pool it came from. Give a token address or symbol; leave token out for the chain's most liquid tokens. EVM chains.",
            "inputSchema": { "type": "object", "properties": {
                "chain": { "type": "string", "description": "ethereum, base, bnb, arbitrum, optimism, polygon, unichain, robinhood, arc..." },
                "token": { "type": "string", "description": "Token address (best) or symbol." },
                "limit": { "type": "integer", "minimum": 1, "maximum": 500 }
            }, "required": ["chain"] }, "annotations": read }),
        json!({ "name": "pool_price", "title": "Live pool price",
            "description": "A pool's live price both ways (token1 per token0 and back), read from the pool on chain every 10 seconds. Pool key like base:0x... or chain plus pool address / V4 id. Solana: Orca and Raydium concentrated pools (solana:ADDRESS), read from the pool account.",
            "inputSchema": { "type": "object", "properties": {
                "pool": { "type": "string" }, "chain": { "type": "string" }
            }, "required": ["pool"] }, "annotations": read }),
    ]
}

/// GET /api/v1/prices/stream: pool price changes as server-sent events, optionally for one chain or pool.
pub fn stream(q: HashMap<String, String>) -> Sse<impl futures::Stream<Item = Result<Event, Infallible>>> {
    let chain = q.get("chain").and_then(|c| chain_named(c));
    let pool = q.get("pool").map(|p| p.to_lowercase());
    let s = futures::stream::unfold(TICKS.subscribe(), move |mut rx| {
        let pool = pool.clone();
        async move {
            loop {
                match rx.recv().await {
                    Ok(b) => {
                        if chain.is_some() || pool.is_some() {
                            let v: Value = serde_json::from_slice(&b).unwrap_or_default();
                            if chain.is_some_and(|c| v["chainId"].as_i64() != Some(c)) || pool.as_ref().is_some_and(|p| v["pool"].as_str() != Some(p.as_str())) {
                                continue;
                            }
                        }
                        return Some((Ok(Event::default().event("price").data(String::from_utf8_lossy(&b).into_owned())), rx));
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => return None,
                }
            }
        }
    });
    Sse::new(s).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)).text("ping"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn words() {
        let mut b = vec![0u8; 64];
        b[31] = 2;
        b[63] = 1;
        assert_eq!(super::word_f64(&b, 0), Some(2.0));
        assert_eq!(super::word_f64(&b, 1), Some(1.0));
        // A uint160 above u128 still reads.
        let mut big = vec![0u8; 32];
        big[11] = 1;
        assert!(super::word_f64(&big, 0).unwrap() > 1e45);
    }

    /// sUSDS on Ethereum once showed 4.7e48 dollars: the last price of a pool nobody has liquidity in.
    #[test]
    fn an_empty_pool_gives_no_absurd_price() {
        use super::*;
        let now = Instant::now();
        let px = |pool: &str, s0: &str, s1: &str, price: f64, active: bool| PoolPx { pool: pool.into(), pair: format!("{s0}-{s1}"), dex: String::new(), token0: s0.to_lowercase(), token1: s1.to_lowercase(), symbol0: s0.into(), symbol1: s1.into(), price1_per0: price, tvl: 2_000_000.0, active, tick: None, at: now };
        let mut st = Store::default();
        for p in [px("a", "sUSDS", "USDC", 4.7e48, false), px("b", "OLD", "USDC", 0.02, false), px("c", "WETH", "USDC", 1600.0, true), px("d", "ODD", "USDC", 5e9, false), px("e", "LIVE", "USDC", 3e7, true)] {
            st.pools.insert((1, p.pool.clone()), p);
        }
        usd(&mut st, 1, now);
        let got = |st: &Store, t: &str| st.tokens.get(&(1, t.to_string())).map(|t| (t.usd, t.live));
        assert_eq!((got(&st, "susds"), got(&st, "odd")), (None, None));
        // A last price that makes sense stays, marked as not live; a live one is never judged.
        assert_eq!((got(&st, "old"), got(&st, "weth"), got(&st, "live")), (Some((0.02, false)), Some((1600.0, true)), Some((3e7, true))));
        // WETH's liquidity goes and somebody pushes the empty pool: the last live price tells.
        st.pools.insert((1, "c".into()), px("c", "WETH", "USDC", 200_000.0, false));
        usd(&mut st, 1, now);
        assert_eq!(got(&st, "weth"), None);
        assert!(absurd(0.2, "USDe", None) && !absurd(1.24, "sUSDe", None) && !absurd(150_000.0, "WBTC", Some(100_000.0)) && absurd(f64::NAN, "X", None));
    }

    /// Price, tick, liquidity and reserves of real pools, both ways at one block: every one must be the same.
    /// c test compact_same_live -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn compact_same_live() {
        use super::*;
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::rank(&http).await;
        let mut wrong = 0;
        for (chain, network, name) in [(1i64, "ethereum", "Ethereum"), (8453, "base", "Base"), (56, "bsc", "BNB Chain"), (42161, "arbitrum", "Arbitrum")] {
            // POOLS_FILE: {"1": ["0x...", ...], ...}, for when the listing service has had enough of us.
            let ids: Vec<String> = match std::env::var("POOLS_FILE") {
                Ok(f) => serde_json::from_str::<HashMap<String, Vec<String>>>(&std::fs::read_to_string(f).unwrap()).unwrap().remove(&chain.to_string()).unwrap_or_default(),
                Err(_) => crate::poolsync::discover_chain(&http, chain, network, name, 300).await.iter().filter_map(|r| r["id"].as_str().map(String::from)).collect(),
            };
            let pools: Vec<Tracked> = ids.iter().map(|i| i.to_lowercase()).map(|pool| Tracked { pool, t0: String::new(), t1: String::new(), s0: String::new(), s1: String::new(), dex: String::new(), tvl: 0.0 }).collect();
            let view = crate::positions::v4_of(chain).map(|v| v.1.to_lowercase());
            let none = vec![None; pools.len()];
            let first: Vec<Kind> = pools.iter().map(|p| if p.pool.len() == 66 { Kind::V4 } else { Kind::Unknown }).collect();
            let v = crate::rpcpool::post(&http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_blockNumber", "params": [] }), Duration::from_secs(8)).await.unwrap();
            let block = Some(u64::from_str_radix(v["result"].as_str().unwrap().trim_start_matches("0x"), 16).unwrap() - 4);
            let usual = |kinds: Vec<Kind>| {
                let (http, pools, view, none) = (&http, &pools, view.as_deref(), &none);
                async move {
                    let (calls, slots) = questions(pools, &kinds, view, none);
                    let mut out = none.clone();
                    let t = Instant::now();
                    sort_in(&slots, crate::positions::mc_usual(http, chain, &calls, block).await, &mut out);
                    (out, t.elapsed().as_millis())
                }
            };
            let (probe, _) = usual(first.clone()).await;
            let kinds: Vec<Kind> = first.iter().zip(&probe).map(|(k, r)| match r {
                _ if *k == Kind::V4 => Kind::V4,
                Some(r) if r.slot0.is_some() => Kind::V3,
                Some(r) if r.reserves.is_some() => Kind::V2,
                _ => Kind::Dead,
            }).collect();
            let (old, old_ms) = usual(kinds.clone()).await;
            let t = Instant::now();
            let new = read_compact(&http, chain, &pools, &kinds, view.as_deref(), block).await;
            let ms = t.elapsed().as_millis();
            let asked = kinds.iter().filter(|k| **k != Kind::Dead).count();
            let (mut same, mut open) = (0, 0);
            for i in (0..pools.len()).filter(|i| kinds[*i] != Kind::Dead) {
                match (&new[i], &old[i]) {
                    (None, _) => open += 1,
                    (n, o) if n == o => same += 1,
                    (n, o) => {
                        wrong += 1;
                        println!("{chain} {} {:?}: new {n:?} usual {o:?}", pools[i].pool, kinds[i]);
                    }
                }
            }
            assert!(asked >= 50, "{chain}: only {asked} pools to compare");
            let n = |k: Kind| kinds.iter().filter(|x| **x == k).count();
            println!("{chain}: {same} of {asked} the same (V3 {}, V2 {}, V4 {}), left to the usual way {open}; new {ms} ms, usual {old_ms} ms", n(Kind::V3), n(Kind::V2), n(Kind::V4));
        }
        assert_eq!(wrong, 0);
    }
}

// ---- the world price API (src/worldprice.rs) ----

/// Live prices (read in the last two minutes) of every EVM token with this symbol, on every chain, deepest pool first.
pub fn by_symbol(symbol: &str) -> Vec<(i64, String, TokenPx)> {
    let st = STORE.read().unwrap();
    let mut v: Vec<(i64, String, TokenPx)> = st.tokens.iter()
        .filter(|(_, t)| t.at.elapsed() < Duration::from_mins(2) && t.symbol.eq_ignore_ascii_case(symbol))
        .map(|((c, a), t)| (*c, a.clone(), t.clone()))
        .collect();
    v.sort_by(|a, b| b.2.pool_tvl.total_cmp(&a.2.pool_tvl));
    v
}

/// Every live price with a pool deep enough to set one, for the notes of the past day (pricepast.rs).
pub fn all_live() -> Vec<(i64, String, f64)> {
    let st = STORE.read().unwrap();
    st.tokens.iter().filter(|(_, t)| t.live && !t.anchor && t.at.elapsed() < Duration::from_mins(2)).map(|((c, a), t)| (*c, a.clone(), t.usd)).collect()
}

/// Live prices of these (chain, address) tokens where read in the last two minutes.
pub fn by_address(keys: &[(i64, String)]) -> Vec<(i64, String, TokenPx)> {
    let st = STORE.read().unwrap();
    keys.iter()
        .filter_map(|(c, a)| {
            let k = (*c, a.to_lowercase());
            st.tokens.get(&k).filter(|t| t.at.elapsed() < Duration::from_mins(2)).map(|t| (k.0, k.1, t.clone()))
        })
        .collect()
}

/// Every symbol with a live price, with its deepest pool's TVL, deepest first.
pub fn live_symbols() -> Vec<(String, f64)> {
    let st = STORE.read().unwrap();
    let mut m: HashMap<String, f64> = HashMap::new();
    for t in st.tokens.values().filter(|t| t.at.elapsed() < Duration::from_mins(2)) {
        let e = m.entry(t.symbol.to_uppercase()).or_insert(0.0);
        *e = e.max(t.pool_tvl);
    }
    let mut v: Vec<_> = m.into_iter().collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1));
    v
}

/// The json a token price is shown with (also for the world price API).
pub fn token_view(chain: i64, addr: &str, t: &TokenPx) -> Value {
    token_json(chain, addr, t)
}
