//! Metric (docs.metric.xyz): pools priced by an oracle. The money sits in bins set as percents around the oracle's
//! price, so a range moves with the price by itself. A position is no NFT: it is what an (owner, number) pair holds in
//! each bin. Metric's own app gives every new position a random number, so a wallet's positions are listed by Metric's
//! public API and then read from the chain.
//!
//! A deposit goes through Metric's LiquidityAdder: it measures the pool in the same transaction and takes at most the two
//! amounts it was given. Taking out is a call of the pool itself. What a position earns stays inside its bins, so there
//! is nothing to collect.
//!
//! The math and the calls follow Metric's own published SDK (@metric.xyz/metric-omm-sdk-v1 0.9.0); its three contracts
//! have the same address and code on every chain it runs on.

use crate::builders::{flow, tx_out, Call};
use crate::launchpads::{calldata, unhex, word, word_addr, T};
use crate::pools::Pool as Row;
use crate::positions::{mc, price_json, round_sig, token_meta};
use crate::tools::{bad, Ctx, ToolError};
use ruint::aliases::U512 as W;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

const FACTORY: &str = "0x2a53833cc95548cf52c7b159110e22d3a9018f32";
const ADDER: &str = "0x768587f812460b85add52ec6974ca942e1fef945";
/// MetricOmmPoolDataProvider: Metric's read contract.
const LENS: &str = "0x9831026ce8d3c797d629a34d3200195194861116";
const API: &str = "https://api.metric.xyz/public/v1/evm";
/// Where a deposit and a withdrawal were dry run for real. Pools of other chains are shown, with Metric's own link.
pub const BUILDS: &[i64] = &[1, 56, 4663, 8453];
/// Bins one pool can have at most here: the biggest pools have about a hundred.
const MOST_BINS: i32 = 600;
/// Positions read from the chain for one wallet.
const MOST_POSITIONS: usize = 30;

fn w(x: u128) -> W {
    W::from(x)
}
fn e18() -> W {
    w(1_000_000_000_000_000_000)
}
/// The top of a bin, as the pool counts it: 2^104 - 1.
fn top() -> W {
    w((1 << 104) - 1)
}
fn up(a: W, b: W) -> W {
    if b.is_zero() { W::ZERO } else { a.div_ceil(b) }
}
fn f(x: W) -> f64 {
    x.to_string().parse().unwrap_or(0.0)
}
fn small(x: W) -> u128 {
    x.saturating_to::<u128>()
}
/// A signed whole number as an ABI word.
fn int(x: i32) -> T {
    let mut b = [if x < 0 { 0xff } else { 0 }; 32];
    b[28..].copy_from_slice(&x.to_be_bytes());
    T::B32(b)
}
fn int_at(b: &[u8], i: usize) -> i32 {
    b.get(i * 32 + 28..i * 32 + 32).map_or(0, |x| i32::from_be_bytes(x.try_into().unwrap()))
}
fn data(sig: &str, args: &[T]) -> Vec<u8> {
    unhex(&calldata(sig, args))
}
/// The words of a `bytes32[]` answer.
fn list(b: &[u8]) -> Vec<W> {
    (0..word(b, 1) as usize).map_while(|i| b.get((i + 2) * 32..(i + 3) * 32)).map(W::from_be_slice).collect()
}

/// One price step: what it holds (in the pool's scaled units), its width in millionths of the price, and its shares.
#[derive(Clone, Copy, Debug, Default)]
struct Bin {
    held: [W; 2],
    width: u32,
    shares: W,
}

#[derive(Clone, Debug)]
pub struct Pool {
    chain: i64,
    id: String,
    token: [String; 2],
    sym: [String; 2],
    dec: [u32; 2],
    /// What turns a token's own units into the pool's scaled ones.
    scale: [W; 2],
    /// Scaled tokens one share costs in an empty bin, times 1e18.
    first: [W; 2],
    /// The least shares a bin may be left with.
    least: W,
    low: i32,
    paused: bool,
    cur: i32,
    /// Where the pool stands inside the current bin, 0 to 2^104 - 1.
    at: W,
    /// How far the bottom of the current bin is from the oracle's price, in millionths.
    off: i32,
    provider: String,
    bins: Vec<Bin>,
}

impl Pool {
    fn high(&self) -> i32 {
        self.low + self.bins.len() as i32 - 1
    }
    fn bin(&self, i: i32) -> Bin {
        self.bins.get((i - self.low) as usize).copied().unwrap_or_default()
    }
    /// Where a bin starts and ends, as a fraction of the oracle's price (0.001 is 0.1% above it).
    fn edges(&self, i: i32) -> (f64, f64) {
        let mut lo = self.off as i64;
        for k in self.cur..i { lo += self.bin(k).width as i64 }
        for k in i..self.cur { lo -= self.bin(k).width as i64 }
        (lo as f64 / 1e6, (lo + self.bin(i).width as i64) as f64 / 1e6)
    }
    /// The pool's own price against the oracle's.
    fn here(&self) -> f64 {
        let (lo, hi) = self.edges(self.cur);
        lo + (hi - lo) * f(self.at) / f(top())
    }
    /// token1 per token0 in whole tokens, from a price in the pool's scaled units.
    fn human(&self, x: f64) -> f64 {
        x * 10f64.powi(self.dec[0] as i32 - self.dec[1] as i32) * f(self.scale[0]) / f(self.scale[1])
    }
    /// The farthest a range can reach on its wider side, in percent of the price.
    pub fn widest_pct(&self) -> f64 {
        let now = 1.0 + self.here();
        let (lo, hi) = (self.edges(self.low).0, self.edges(self.high()).1);
        (((1.0 + hi) / now - 1.0).max(1.0 - (1.0 + lo) / now) * 10_000.0).round() / 100.0
    }
    /// Which of the two tokens a bin takes: above the pool's price token0, below it token1, the current one both.
    fn takes(&self, i: i32) -> [bool; 2] {
        [i > self.cur || i == self.cur && self.at < top(), i < self.cur || i == self.cur && !self.at.is_zero()]
    }
}

// ---- reading ----

fn decode(chain: i64, id: &str, imm: &[u8], slot: &[u8], provider: &[u8]) -> Result<Pool, String> {
    if imm.len() < 24 * 32 || slot.len() < 7 * 32 || word_addr(imm, 0) != FACTORY {
        return Err("This is not a Metric pool.".into());
    }
    let (low, high) = (int_at(imm, 9), int_at(imm, 10));
    if high < low || high - low >= MOST_BINS {
        return Err("This Metric pool has more price steps than BTB reads.".into());
    }
    let n = |i: usize| W::from_be_slice(&imm[i * 32..i * 32 + 32]);
    let p = Pool {
        chain, id: id.to_lowercase(), token: [word_addr(imm, 1), word_addr(imm, 2)], sym: Default::default(), dec: [18; 2], scale: [n(3), n(4)], first: [n(5), n(6)], least: n(7), low,
        paused: word(slot, 0) > 0, cur: int_at(slot, 1), at: w(word(slot, 2)), off: int_at(slot, 3), provider: word_addr(provider, 0), bins: vec![Bin::default(); (high - low + 1) as usize],
    };
    if p.scale.iter().any(W::is_zero) || !(low..=high).contains(&p.cur) { Err("Could not read this Metric pool.".into()) } else { Ok(p) }
}

/// Puts in what `binStates` and `binTotalShares` answered.
fn fill(p: &mut Pool, states: &[u8], shares: &[u8]) -> Result<(), String> {
    let (states, shares) = (list(states), list(shares));
    if states.len() != p.bins.len() || shares.len() != p.bins.len() {
        return Err("Could not read the price steps of this Metric pool. Try again in a moment.".into());
    }
    let mask = top();
    for ((b, s), n) in p.bins.iter_mut().zip(states).zip(shares) {
        *b = Bin { held: [s & mask, (s >> 104) & mask], width: small((s >> 208) & w(0xffff)) as u32, shares: n };
    }
    Ok(())
}

pub async fn read_pool(http: &reqwest::Client, chain: i64, id: &str) -> Result<Pool, String> {
    let at = |sig: &str| (LENS.to_string(), data(sig, &[T::Addr(id.into())]));
    let r = mc(http, chain, &[(id.to_string(), data("getImmutables()", &[])), at("slot0(address)"), at("priceProvider(address)"), (FACTORY.to_string(), data("isPool(address)", &[T::Addr(id.into())]))]).await;
    let g = |i: usize| r.get(i).and_then(|x| x.as_deref()).unwrap_or(&[]);
    if g(0).is_empty() || g(1).is_empty() {
        return Err("Could not read this Metric pool on chain. Try again in a moment.".into());
    }
    // The factory's own word: any contract can answer getImmutables.
    if word(g(3), 0) != 1 {
        return Err("This is not a Metric pool.".into());
    }
    let mut p = decode(chain, id, g(0), g(1), g(2))?;
    let idx = || T::Arr((p.low..=p.high()).map(int).collect());
    let asks = [(LENS.to_string(), data("binStates(address,int16[])", &[T::Addr(id.into()), idx()])), (LENS.to_string(), data("binTotalShares(address,int16[])", &[T::Addr(id.into()), idx()]))];
    let (b, meta) = futures::join!(mc(http, chain, &asks), token_meta(http, chain, &p.token));
    let g = |i: usize| b.get(i).and_then(|x| x.as_deref()).unwrap_or(&[]);
    fill(&mut p, g(0), g(1))?;
    for i in 0..2 {
        let (s, d) = meta.get(&p.token[i]).cloned().ok_or("Could not read the tokens of this Metric pool. Try again in a moment.")?;
        (p.sym[i], p.dec[i]) = (s, d);
    }
    Ok(p)
}

/// The oracle's price now, times 2^64 and in the pool's scaled units: from Metric's API, else from the pool's own price
/// contract, which says nothing in the seconds between two updates. It only sizes the two amounts against each other.
async fn oracle(http: &reqwest::Client, p: &Pool) -> Option<W> {
    let api = async {
        let v: Value = http.get(format!("{API}/{}/{}/bid_ask", p.chain, p.id)).timeout(Duration::from_secs(8)).send().await.ok()?.error_for_status().ok()?.json().await.ok()?;
        W::from_str_radix(v["referencePriceX64"].as_str()?, 10).ok()
    };
    if let Some(x) = api.await.filter(|x| !x.is_zero()) {
        return Some(x);
    }
    // It answers only the pool, so the question is asked as the pool.
    let h = crate::swap::eth_call(http, p.chain, &p.provider, &calldata("getQuote()", &[]), Some(&p.id)).await.ok()?;
    unhex(&h).get(64..96).map(W::from_be_slice).filter(|x| !x.is_zero())
}

/// The pool's price in whole tokens (token1 per token0).
fn price_of(p: &Pool, oracle: W) -> f64 {
    p.human(f(oracle) / 2f64.powi(64) * (1.0 + p.here()))
}

/// How wide the add page may offer ranges: the pool's own reach, or a small one when it is not read in time.
pub async fn widest(http: &reqwest::Client, row: &Row) -> f64 {
    let read = async { read_pool(http, crate::pools::chain_id_of(row)?, &row.id).await.ok() };
    tokio::time::timeout(Duration::from_millis(1500), read).await.ok().flatten().map_or(0.5, |p| p.widest_pct())
}

/// What the add page says under a Metric pool: how its range works, and who may hold its tokens.
pub fn words(row: &Row) -> Vec<String> {
    let chain = crate::pools::chain_id_of(row).unwrap_or(0);
    let who = row.tokens().iter().filter_map(|t| crate::rwa::holder_note(chain, t));
    std::iter::once("The range is set around an oracle's price and moves with it, so you do not have to move it. What it earns stays inside the position. The APR is that of the whole pool over 7 days: what one width earned by itself is not known.".to_string()).chain(who).collect()
}

/// Whether an address is a Metric pool on this chain, by its factory. Kept, because it never changes.
pub async fn is_pool(http: &reqwest::Client, chain: i64, id: &str) -> bool {
    static KNOWN: LazyLock<Mutex<HashMap<(i64, String), bool>>> = LazyLock::new(Default::default);
    let key = (chain, id.to_lowercase());
    if let Some(x) = KNOWN.lock().unwrap().get(&key) {
        return *x;
    }
    let Some(b) = mc(http, chain, &[(FACTORY.to_string(), data("isPool(address)", &[T::Addr(id.into())]))]).await.pop().flatten().filter(|b| b.len() >= 32) else { return false };
    let yes = word(&b, 0) == 1;
    let mut m = KNOWN.lock().unwrap();
    if m.len() > 2000 {
        m.clear();
    }
    m.insert(key, yes);
    yes
}

/// The listed Metric pool a tool was asked about.
fn listed<'a>(a: &Map<String, Value>, pools: &'a [Row]) -> Option<&'a Row> {
    let id = a.get("pool")?.as_str()?;
    crate::pools::find_pool(pools, a.get("chain").and_then(|c| c.as_str()), id).filter(|p| p.project == "metric")
}

/// `pool_price` for a Metric pool; None for any other.
pub async fn pool_price(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Option<Result<Value, ToolError>> {
    let row = listed(a, &ctx.snap.pools)?;
    let chain = crate::pools::chain_id_of(row)?;
    Some(async {
        let p = read_pool(ctx.http, chain, &row.id).await?;
        let x = price_of(&p, oracle(ctx.http, &p).await.ok_or("This pool has no live price right now. Try again in a moment.")?);
        Ok(json!({
            "chainId": chain, "chain": row.chain, "pool": p.id, "pair": row.pair, "dex": "Metric",
            "token0": { "address": p.token[0], "symbol": p.sym[0] }, "token1": { "address": p.token[1], "symbol": p.sym[1] },
            "price1Per0": x, "price0Per1": 1.0 / x, "widestRangePct": p.widest_pct(), "source": "Metric's oracle price and the pool on chain",
        }))
    }.await.map_err(ToolError))
}

/// `lp_range_sim` for a Metric pool: its range moves with the price, so there is no time out of range and no moving. What
/// one width earns against another is not published, so every row says what the pool's liquidity earned as a whole.
pub fn simulate(p: &Row, amount: f64, days: f64, ranges: &[f64]) -> Value {
    let apr = p.apy_base.or(p.apy);
    let rows: Vec<Value> = ranges.iter().map(|r| json!({
        "range": if *r >= 9.99 { "full range".to_string() } else { format!("±{}%", crate::pools::num(r * 100.0)) },
        "feeAprPct": apr.map(|x| (x * 10.0).round() / 10.0), "cappedAtPoolFees": false, "timeInRangePct": null, "feesUsd": apr.map(|x| (amount * x * days / 365.0).round() / 100.0),
        "expectedRebalances": 0, "typicalMovePct": null, "impermanentLossAtTypicalMovePct": null, "lossFromPriceMovesUsd": null, "netVsHoldUsd": null, "lossAtMoves": [],
    })).collect();
    json!({
        "pool": crate::pools::pool_key(p), "pair": p.pair, "chain": p.chain, "amountUsd": amount, "days": days, "liquidityModel": p.liquidity_model, "rangeFollowsPrice": true,
        "dailyVolatilityPct": null, "volatilitySource": null, "aprAnchor": "what all liquidity of the pool earned over 7 days, after the pool's own cuts (Metric)", "ranges": rows,
        "notes": [
            "The range is set around an oracle's price and moves with it, so it does not have to be moved.",
            "The APR is that of the whole pool over 7 days. What a narrow or a wide range earned by itself is not known.",
            "Losses from trades at a bad moment and from price moves are not in it. Estimates from recent data, not promises. Not financial advice.",
        ],
    })
}

// ---- adding ----

/// The bins a request asks for: `rangePct` each way (none is the whole pool), `rangeTicks` bins around the price, or
/// `minPrice` and `maxPrice`; `oneSide` keeps the ones above or below the price.
fn choose(a: &Map<String, Value>, p: &Pool, now: f64) -> Result<(Vec<i32>, Option<f64>, bool), String> {
    let num = |k: &str| a.get(k).and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|x| x.parse().ok()))).filter(|x| x.is_finite());
    let pct = match a.get("rangePct") {
        Some(Value::Null) => None,
        Some(v) if v.as_f64() == Some(0.0) => None,
        Some(v) => Some(v.as_f64().unwrap_or(5.0).clamp(0.001, 500.0)),
        None => Some(5.0),
    };
    let custom = match (num("minPrice"), num("maxPrice")) {
        (Some(lo), Some(hi)) if lo > 0.0 && hi > lo => Some((lo, hi)),
        (None, None) => None,
        (Some(_), Some(_)) => return Err("minPrice must be above zero and below maxPrice (token1 per token0)".into()),
        _ => return Err("give both minPrice and maxPrice, or neither".into()),
    };
    let here = 1.0 + p.here();
    let all = p.low..=p.high();
    // A bin belongs to a range when its middle does; the bin at the price always belongs to one around it.
    let within = |lo: f64, hi: f64| all.clone().filter(|i| { let (x, y) = p.edges(*i); let m = 1.0 + (x + y) / 2.0; m >= lo && m <= hi || lo <= here && hi >= here && *i == p.cur }).collect::<Vec<_>>();
    let ticks = num("rangeTicks").filter(|n| *n >= 1.0);
    let mut bins = match (custom, ticks, pct) {
        (Some((lo, hi)), ..) => within(lo / now * here, hi / now * here),
        (_, Some(n), _) => { let lo = p.cur - (n as i32 - 1) / 2; all.clone().filter(|i| (lo..lo.saturating_add(n as i32)).contains(i)).collect() }
        (_, _, Some(x)) => within(here * (1.0 - x / 100.0), here * (1.0 + x / 100.0)),
        _ => all.clone().collect(),
    };
    match a.get("oneSide").and_then(|v| v.as_str()).unwrap_or("").trim() {
        "" => {}
        side @ ("above" | "below") => {
            let k = usize::from(side == "below");
            let only = |i: &i32| p.takes(*i)[k] && !p.takes(*i)[1 - k];
            bins.retain(only);
            if bins.is_empty() {
                bins = if k == 0 { all.clone().find(only) } else { all.clone().rev().find(only) }.into_iter().collect();
            }
        }
        _ => return Err("oneSide must be above (token0 only) or below (token1 only)".into()),
    }
    // Bins of no width hold nothing.
    bins.retain(|i| p.bin(*i).width > 0);
    if bins.is_empty() { Err("That range is outside what this pool offers around the price.".into()) } else { Ok((bins, pct, custom.is_some())) }
}

/// The shares that put the same value (`per`, in `side`'s own units) in every bin, and what they need of each token.
/// `price` is the oracle's, times 2^64.
fn spread(p: &Pool, bins: &[i32], price: W, side: usize, per: W) -> Result<(Vec<W>, [W; 2]), String> {
    let px: W = (price * e18()) >> 64;
    if px.is_zero() || per.is_zero() {
        return Err("That amount is too small to spread over this range.".into());
    }
    // The value of one bin, in both tokens and in scaled units.
    let scaled = per * p.scale[side];
    let value = if side == 0 { [scaled, scaled * px / e18()] } else { [scaled * e18() / px, scaled] };
    let (mut out, mut need) = (Vec::new(), [W::ZERO; 2]);
    for &i in bins {
        let b = p.bin(i);
        let takes = p.takes(i);
        let part = [top() - p.at, p.at];
        let n = if !b.shares.is_zero() {
            let worth = match takes { [true, false] => b.held[0], [false, true] => b.held[1], _ => b.held[1] + b.held[0] * px / e18() };
            let want = if takes == [true, false] { value[0] } else { value[1] };
            if worth.is_zero() {
                return Err("One price step of this pool cannot be read right now. Try another range.".into());
            }
            if takes == [true, true] { want * b.shares / worth } else { up(want * b.shares, worth) }
        } else {
            match takes {
                [true, false] => up(value[0] * e18(), p.first[0]),
                [false, true] => up(value[1] * e18(), p.first[1]),
                _ => value[1] * e18() / ((p.first[1] * part[1] + p.first[0] * part[0] * px / e18()) / top()).max(w(1)),
            }
        }.max(w(1));
        for k in 0..2 {
            let x = if !b.shares.is_zero() { up(n * b.held[k], b.shares) } else {
                match (takes[k], takes[1 - k]) { (false, _) => W::ZERO, (true, false) => up(n * p.first[k], e18()), _ => up(n * p.first[k] * part[k], e18() * top()) }
            };
            need[k] += up(x, p.scale[k]);
        }
        out.push(n);
    }
    Ok((out, need))
}

/// How far the pool's own price may have moved against the oracle's when the deposit lands: the two ends, walked
/// `ppm` millionths each way through the bins. Outside of them the deposit is refused.
fn bounds(p: &Pool, ppm: u32) -> [(i32, W); 2] {
    let walk = |upward: bool| {
        let (mut i, mut at, mut left) = (p.cur, p.at, w(ppm as u128) * top());
        loop {
            let len = w(p.bin(i).width as u128);
            let room = len * if upward { top() - at } else { at };
            if left <= room && !len.is_zero() {
                return (i, if upward { at + left / len } else { at - left / len });
            }
            if i == if upward { p.high() } else { p.low } {
                return (i, if upward { top() } else { W::ZERO });
            }
            left -= room;
            (i, at) = if upward { (i + 1, W::ZERO) } else { (i - 1, top()) };
        }
    };
    [walk(false), walk(true)]
}

fn delta(bins: &[i32], shares: &[W]) -> T {
    let n = |x: &W| T::B32(x.to_be_bytes::<64>()[32..].try_into().unwrap());
    T::Tup(vec![T::Arr(bins.iter().map(|i| int(*i)).collect()), T::Arr(shares.iter().map(n).collect())])
}

#[allow(clippy::too_many_arguments)]
fn add_call(pool: &str, salt: u128, bins: &[i32], shares: &[W], max: [u128; 2], ends: [(i32, W); 2]) -> String {
    let ends = T::Tup(ends.iter().flat_map(|(i, at)| [int(*i), T::U(small(*at))]).collect());
    calldata("addLiquidityWeighted(address,uint80,(int256[],uint256[]),uint256,uint256,(int16,uint104,int16,uint104),bytes)", &[T::Addr(pool.into()), T::U(salt), delta(bins, shares), T::U(max[0]), T::U(max[1]), ends, T::Bytes(vec![])])
}

/// A new position's number: 80 random bits, as Metric's own app picks it.
fn new_number() -> Result<u128, ToolError> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b[6..]).map_err(|e| ToolError(e.to_string()))?;
    Ok(u128::from_be_bytes(b))
}

/// Raw units of an amount as people write it, and back.
fn raw(amount: &str, dec: u32) -> Option<u128> {
    crate::builders::is_decimal(amount.trim()).then(|| crate::builders::parse_units(amount.trim(), dec).ok()).flatten()
}
fn text(x: u128, dec: u32) -> String {
    crate::builders::units(x, dec)
}

/// `build_add_liquidity` for a Metric pool, answered like every other DEX.
pub async fn build_add(a: &Map<String, Value>, row: &Row, chain: i64, wallet: &str, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let http = ctx.http;
    let arg = |k: &str| a.get(k).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    if !BUILDS.contains(&chain) {
        return Err(ToolError(format!("BTB shows Metric's pools on {} but does not build deposits there yet.", row.chain)));
    }
    let p = read_pool(http, chain, &row.id).await.map_err(ToolError)?;
    if p.paused {
        return Err(ToolError("This pool is paused: it takes no deposits until it opens again.".into()));
    }
    let price = oracle(http, &p).await.ok_or_else(|| ToolError("This pool has no live price right now. Try again in a moment.".into()))?;
    let now = price_of(&p, price);

    let (token, pay) = (arg("token").to_lowercase(), arg("payWith").to_lowercase());
    let coin_sym = crate::swap::native_symbol(chain);
    let wrapped = p.token.iter().position(|t| wrapped_coin(chain) == Some(t.as_str()));
    let asked = crate::builders::is_native_name(&token);
    let (forced, auto) = (asked || crate::builders::is_native_name(&pay), pay == "auto");
    let told = forced || auto || pay == "wrapped";
    if forced && wrapped.is_none() {
        return Err(ToolError(format!("This pool has no wrapped {coin_sym} side, so it cannot be paid with {coin_sym}. Give one of its two tokens.")));
    }
    let names: Vec<String> = row.pair.split('-').map(|x| x.trim().to_lowercase()).collect();
    let side = if asked { wrapped } else { (0..2).find(|&i| token == p.token[i] || token == p.sym[i].to_lowercase() || row.tokens().iter().position(|t| t.eq_ignore_ascii_case(&p.token[i])).and_then(|k| names.get(k)) == Some(&token)) }
        .ok_or_else(|| ToolError(format!("token must be {} ({}) or {} ({}).", p.sym[0], p.token[0], p.sym[1], p.token[1])))?;
    let amount = raw(&arg("amount"), p.dec[side]).filter(|x| *x > 0).ok_or_else(|| bad("amount must be a plain number above zero, e.g. \"100\" or \"0.5\""))?;
    let (bins, pct, custom) = choose(a, &p, now).map_err(ToolError)?;
    if !bins.iter().any(|i| p.takes(*i)[side]) {
        return Err(ToolError("The range is entirely on the other side of the price: deposit the other token instead.".into()));
    }

    // First at the amount's own size, to see what part of it the range takes on this side; then at the size that takes all.
    let count = w(bins.len() as u128);
    let floor = { let px: W = (price * e18()) >> 64; let unit = [p.scale[0] * px, p.scale[1] * e18()]; up(unit[1 - side], unit[side].max(w(1))).max(w(1)) * w(1000) };
    let (_, seen) = spread(&p, &bins, price, side, (w(amount) / count).max(floor)).map_err(ToolError)?;
    let per = ((w(amount) / count).max(floor) * w(amount) / seen[side].max(w(1))).max(floor);
    let (shares, need) = spread(&p, &bins, price, side, per).map_err(ToolError)?;
    let mut takes = [0u128; 2];
    takes[side] = amount;
    takes[1 - side] = small(up(need[1 - side] * w(amount), need[side].max(w(1))));

    let bps = a.get("slippageBps").and_then(|v| v.as_u64()).map_or(50, |b| b.clamp(1, 1000) as u32);
    let reads: Vec<(String, Vec<u8>)> = p.token.iter().flat_map(|t| [(t.clone(), data("balanceOf(address)", &[T::Addr(wallet.into())])), (t.clone(), data("allowance(address,address)", &[T::Addr(wallet.into()), T::Addr(ADDER.into())]))]).collect();
    let (r, coin) = futures::join!(mc(http, chain, &reads), async { if told { crate::builders::native_balance(http, chain, wallet).await } else { 0 } });
    let g = |i: usize| r.get(i).and_then(|x| x.as_deref()).map_or(0, |b| small(W::from_be_slice(&b[..b.len().min(32)])));
    let (bals, allowed) = ([g(0), g(2)], [g(1), g(3)]);
    let keep: u128 = if chain == 1 { 2_000_000_000_000_000 } else { 300_000_000_000_000 };
    let native = wrapped.filter(|&i| takes[i] > 0 && (forced || auto && bals[i] < takes[i] && coin >= takes[i].saturating_add(keep)));
    // The most the deposit may take: the typed amount, and of the other token half a percent more than it needs now. The
    // adder fits the deposit into both, so a wallet that holds just what is needed is enough.
    let max: [u128; 2] = std::array::from_fn(|i| {
        if takes[i] == 0 || i == side { return takes[i] }
        let have = if native == Some(i) { coin.saturating_sub(keep) } else { bals[i] };
        let most = takes[i] + takes[i] / 200 + bins.len() as u128 + 1;
        if have >= takes[i] { most.min(have) } else { most }
    });

    let mut calls = Vec::new();
    for i in 0..2 {
        if native != Some(i) && max[i] > 0 && allowed[i] < max[i] {
            // Tether on Ethereum takes a new allowance only after the old one is set to zero.
            for x in if allowed[i] > 0 && chain == 1 && p.token[i] == "0xdac17f958d2ee523a2206206994597c13d831ec7" { vec![0, max[i]] } else { vec![max[i]] } {
                calls.push(Call { to: p.token[i].clone(), data: crate::builders::approve_data(ADDER, x), value: 0, gas: None, label: if x == 0 { format!("Clear the old {} allowance", p.sym[i]) } else { format!("Approve at most {} {} for Metric's deposit contract", text(x, p.dec[i]), p.sym[i]) } });
            }
        }
    }
    let salt = new_number()?;
    let add = add_call(&p.id, salt, &bins, &shares, max, bounds(&p, bps * 100));
    let (add, value) = match native {
        Some(i) => (calldata("multicall(bytes[])", &[T::Arr(vec![T::Bytes(unhex(&add)), T::Bytes(data("refundETH()", &[]))])]), max[i]),
        None => (add, 0),
    };
    let words = crate::builders::range_words(a, pct, custom).replace("tick", "bin");
    let paid = if native.is_some() { format!(", paid with {coin_sym}, any rest comes back") } else { String::new() };
    calls.push(Call { to: ADDER.into(), data: add, value, gas: None, label: format!("Open the {} position on Metric ({words}{paid})", row.pair) });
    let short: Vec<&str> = (0..2).filter_map(|i| if native == Some(i) { (coin < takes[i]).then_some(coin_sym) } else { (bals[i] < takes[i]).then_some(p.sym[i].as_str()) }).collect();
    let sim = if short.is_empty() { flow(http, chain, wallet, &calls).await } else {
        json!({ "status": "skipped", "reason": format!("The wallet does not hold enough {}. Swap for it first (build_swap).", short.join(" and ")) })
    };

    let mut deposit = Map::new();
    for i in 0..2 {
        let mut d = json!({ "address": p.token[i], "amount": text(takes[i], p.dec[i]), "max": text(max[i], p.dec[i]), "walletBalance": text(bals[i], p.dec[i]) });
        if told && wrapped == Some(i) {
            d["nativeSymbol"] = json!(coin_sym);
            d["nativeBalance"] = json!(text(coin, 18));
            d["paidWithNative"] = json!(native == Some(i));
        }
        deposit.insert(p.sym[i].clone(), d);
    }
    let (lo, hi) = (bins[0], *bins.last().unwrap_or(&bins[0]));
    let ends = [p.edges(lo).0, p.edges(hi).1].map(|x| now * (1.0 + x) / (1.0 + p.here()));
    let mut r = json!({
        "pool": format!("{}:{}", crate::pools::chain_slug(&row.chain), row.id), "poolAddress": p.id, "pair": row.pair, "dex": "Metric", "chainId": chain, "wallet": wallet, "price1Per0": now, "price0Per1": 1.0 / now,
        "deposit": deposit,
        "range": { "rangePct": pct, "binLower": lo, "binUpper": hi, "bins": bins.len(), "activeBin": p.cur, "tickSpacing": p.bin(p.cur).width as f64 / 100.0, "inRangeNow": (lo..=hi).contains(&p.cur), "priceLow": ends[0], "priceHigh": ends[1], "widestRangePct": p.widest_pct(), "followsPrice": true },
        "slippageBps": bps, "missingTokens": short, "warnings": p.token.iter().filter_map(|t| crate::rwa::holder_note(chain, t)).collect::<Vec<_>>(), "simulation": sim, "position": salt.to_string(), "transactions": tx_out(&calls, chain, wallet), "expiresInSeconds": 1200,
        "afterwards": "The position belongs to the wallet. wallet_positions shows it; build_manage_position takes out and closes.",
        "notes": [
            "Sign and send the transactions in step order from the wallet; wait for each to confirm.",
            "The range is set around an oracle's price and moves with it, so it does not have to be moved. What it earns stays inside the position.",
            "The deposit takes at most the amounts under max. It is refused when the pool's price moved too far from the oracle's before it lands.",
            "Traders can still trade at a better moment than the pool, and the mix of the two tokens changes with the price: both can cost more than the fees bring.",
            "Nothing was signed or sent. Not financial advice.",
        ],
    });
    crate::builders::describe_range(a, &mut r["range"], custom, now, format!("{} per {}", p.sym[1], p.sym[0]));
    if !short.is_empty() {
        r["signLinkWithheld"] = json!(format!("Wallet does not hold enough {}. Swap for it first, then rebuild to get a sign link.", short.join(" and ")));
        return Ok(r);
    }
    let sims: Vec<Option<Value>> = (1..=calls.len()).map(|i| (i == calls.len()).then(|| r["simulation"].clone())).collect();
    Ok(crate::signlink::with_sign_link(r, &format!("Add liquidity to {}", row.pair), wallet, &sims, None))
}

/// The chain's wrapped coin, as Metric's own address book has it.
fn wrapped_coin(chain: i64) -> Option<&'static str> {
    if chain == 4663 { Some("0x0bd7d308f8e1639fab988df18a8011f41eacad73") } else { crate::tokens::wrapped_native(chain) }
}

// ---- positions ----

/// What an owner holds of a pool under one number: (bin, shares), empty when nothing.
async fn holding(http: &reqwest::Client, p: &Pool, owner: &str, number: u128) -> Option<Vec<(i32, W)>> {
    let asks: Vec<(String, Vec<u8>)> = (p.low..=p.high()).map(|i| (LENS.to_string(), data("positionBinShares(address,address,uint80,int16)", &[T::Addr(p.id.clone()), T::Addr(owner.into()), T::U(number), int(i)]))).collect();
    let r = mc(http, p.chain, &asks).await;
    // One step that was not read would make the position look smaller than it is.
    let all: Vec<W> = r.into_iter().map(|b| b.filter(|b| b.len() >= 32).map(|b| W::from_be_slice(&b[..32]))).collect::<Option<_>>()?;
    Some((p.low..).zip(all).filter(|(_, n)| !n.is_zero()).collect())
}

/// What shares are worth in the two tokens' own units.
fn worth(p: &Pool, held: &[(i32, W)]) -> [u128; 2] {
    std::array::from_fn(|k| held.iter().map(|(i, n)| { let b = p.bin(*i); if b.shares.is_zero() { 0 } else { small(b.held[k] * *n / b.shares / p.scale[k]) } }).sum())
}

/// One position as `wallet_positions` shows it, and its value.
fn row_of(p: &Pool, owner: &str, number: u128, held: &[(i32, W)], now: Option<f64>, usd: [Option<f64>; 2], api: &Value) -> (Value, Option<f64>) {
    let a: [f64; 2] = { let x = worth(p, held); std::array::from_fn(|k| x[k] as f64 / 10f64.powi(p.dec[k] as i32)) };
    let value = usd[0].zip(usd[1]).map(|(x, y)| a[0] * x + a[1] * y);
    let (lo, hi) = (held.first().map_or(p.cur, |x| x.0), held.last().map_or(p.cur, |x| x.0));
    let ends = now.map(|x| (x * (1.0 + p.edges(lo).0) / (1.0 + p.here()), x * (1.0 + p.edges(hi).1) / (1.0 + p.here())));
    let market = usd[0].zip(usd[1]).filter(|(_, y)| *y > 0.0).map(|(x, y)| x / y);
    let mut price = price_json(now.unwrap_or(0.0), ends, market, format!("{} per {}", p.sym[1], p.sym[0]));
    price["followsPrice"] = json!(true);
    let cents = |x: f64| (x * 100.0).round() / 100.0;
    let v = json!({
        "chain": crate::portfolio::chain_label(p.chain), "chainId": p.chain, "pool": p.id, "token0": p.token[0], "token1": p.token[1], "dex": "Metric", "pair": format!("{}-{}", p.sym[0], p.sym[1]),
        "feePct": null, "tokenId": number.to_string(), "positionManager": p.id, "heldBy": "wallet", "owner": owner, "inRange": (lo..=hi).contains(&p.cur), "price": price,
        "amounts": { p.sym[0].clone(): round_sig(a[0]), p.sym[1].clone(): round_sig(a[1]) },
        // Fees go into the bins at every trade: the amounts above have them already.
        "uncollectedFees": { p.sym[0].clone(): 0, p.sym[1].clone(): 0 }, "valueUsd": value.map(cents), "uncollectedFeesUsd": value.map(|_| 0.0),
        "earnedInsideUsd": api["performance"]["feesEarnedFiat"].as_f64().map(cents), "openedAt": api["performance"]["openedAtTimestamp"],
        "staked": null, "closed": held.is_empty(), "autoManaged": null, "krystal": null,
    });
    (v, value)
}

/// The oracle's price and both tokens' USD prices, for showing.
async fn prices(http: &reqwest::Client, p: &Pool) -> (Option<f64>, [Option<f64>; 2]) {
    let keys: Vec<(i64, String)> = p.token.iter().map(|t| (p.chain, t.clone())).collect();
    let (x, usd) = futures::join!(oracle(http, p), crate::portfolio::prices(http, &keys));
    (x.map(|x| price_of(p, x)), std::array::from_fn(|k| usd.get(&keys[k]).copied()))
}

#[derive(Default)]
pub struct Held {
    pub rows: Vec<Value>,
    pub value: f64,
    pub unpriced: usize,
}

/// The chains Metric's API answers for: the ones BTB builds on, and any the pool list has since found there.
fn chains() -> Vec<i64> {
    let mut out = BUILDS.to_vec();
    if let Some((_, l)) = crate::poolsync::rows() {
        for c in l.iter().filter(|p| p["source"] == "metric").filter_map(|p| p["chainId"].as_i64()) {
            if !out.contains(&c) { out.push(c) }
        }
    }
    out
}

/// A wallet's Metric positions on the given chains.
pub async fn held(http: &reqwest::Client, wallet: &str, on: &[i64]) -> Held {
    let mut out = Held::default();
    let lists = futures::future::join_all(chains().into_iter().filter(|c| on.contains(c)).map(|c| async move {
        let get = async { http.get(format!("{API}/{c}/positions/{wallet}?contract_version=v1&periods=7d&fiat=USD")).timeout(Duration::from_secs(8)).send().await.ok()?.error_for_status().ok()?.json::<Value>().await.ok()?.as_array().cloned() };
        let l = get.await;
        if l.is_none() {
            crate::missed::note(c, "Metric positions");
        }
        l.unwrap_or_default().into_iter().map(move |v| (c, v))
    })).await;
    let mut seen = HashSet::new();
    let found: Vec<(i64, String, u128, Value)> = lists.into_iter().flatten().filter_map(|(c, v)| {
        let id = v["poolAddress"].as_str().filter(|x| crate::builders::is_addr(x))?.to_lowercase();
        let n: u128 = v["salt"].as_str().and_then(|s| s.parse().ok()).or_else(|| v["salt"].as_u64().map(u128::from))?;
        seen.insert((c, id.clone(), n)).then_some((c, id, n, v))
    }).collect();
    if found.len() > MOST_POSITIONS {
        crate::missed::note(found[0].0, &format!("{} of the {} Metric positions", found.len() - MOST_POSITIONS, found.len()));
    }
    let read = futures::future::join_all(found.iter().take(MOST_POSITIONS).map(|(c, id, n, v)| async move {
        let one = async {
            let p = read_pool(http, *c, id).await.ok()?;
            let (h, (now, usd)) = futures::join!(holding(http, &p, wallet, *n), prices(http, &p));
            let h = h?;
            Some((!h.is_empty()).then(|| row_of(&p, wallet, *n, &h, now, usd, v)))
        };
        let r = one.await;
        if r.is_none() {
            crate::missed::note(*c, "a Metric position");
        }
        r.flatten()
    })).await;
    for (row, value) in read.into_iter().flatten() {
        match value { Some(v) => out.value += v, None => out.unpriced += 1 }
        out.rows.push(row);
    }
    out
}

/// `position_details` for a Metric position.
pub async fn details(http: &reqwest::Client, chain: i64, wallet: &str, pool: &str, number: u128) -> Result<Value, ToolError> {
    let p = read_pool(http, chain, pool).await.map_err(ToolError)?;
    let (h, (now, usd)) = futures::join!(holding(http, &p, wallet, number), prices(http, &p));
    let h = h.ok_or_else(|| ToolError("Could not read this position. Try again in a moment.".into()))?;
    if h.is_empty() {
        return Err(ToolError("This wallet holds no such position in that Metric pool. It may be closed already.".into()));
    }
    let mut v = row_of(&p, wallet, number, &h, now, usd, &Value::Null).0;
    v["stakeable"] = Value::Null;
    v["payout"] = Value::Null;
    v["actions"] = if BUILDS.contains(&chain) { json!(["remove", "close"]) } else { json!([]) };
    v["note"] = json!("Read live from the chain. Fees stay inside the position, so there is nothing to collect. Build an action with build_manage_position.");
    Ok(v)
}

/// The shares to take out for a percent of a position. A bin that would keep less than the pool allows is emptied.
fn portion(p: &Pool, held: &[(i32, W)], pct: f64) -> Vec<(i32, W)> {
    held.iter().filter_map(|(i, have)| {
        let mut n = if pct >= 100.0 { *have } else { *have * w((pct * 10_000.0).round() as u128) / w(1_000_000) };
        if n < *have && (*have - n < p.least || n < p.least) {
            n = *have;
        }
        (!n.is_zero()).then_some((*i, n))
    }).collect()
}

/// `build_manage_position` for a Metric position: take a part out, or close it.
#[allow(clippy::too_many_arguments)]
pub async fn manage(http: &reqwest::Client, chain: i64, wallet: &str, pool: &str, number: u128, action: &str, pct: f64, coin: bool) -> Result<Value, ToolError> {
    let pct = match action {
        "close" => 100.0,
        "remove" => pct,
        "collect" => return Err(ToolError("Fees of a Metric position stay inside it and make it bigger, so there is nothing to collect. Take a part out instead (action remove).".into())),
        _ => return Err(ToolError("A Metric position can be taken out in part (remove) or closed (close).".into())),
    };
    if !BUILDS.contains(&chain) {
        return Err(ToolError("BTB does not build for Metric on this chain yet.".into()));
    }
    let p = read_pool(http, chain, pool).await.map_err(ToolError)?;
    let h = holding(http, &p, wallet, number).await.ok_or_else(|| ToolError("Could not read this position. Try again in a moment.".into()))?;
    let out = portion(&p, &h, pct);
    if out.is_empty() {
        return Err(ToolError("This wallet holds no such position in that Metric pool. It may be closed already.".into()));
    }
    let all = out == h;
    let (bins, shares): (Vec<i32>, Vec<W>) = out.iter().copied().unzip();
    let get = worth(&p, &out);
    let pair = format!("{}-{}", p.sym[0], p.sym[1]);
    let title = if all { format!("Close {pair}") } else { format!("Take {pct}% out of {pair}") };
    let call = calldata("removeLiquidity(address,uint80,(int256[],uint256[]),bytes)", &[T::Addr(wallet.into()), T::U(number), delta(&bins, &shares), T::Bytes(vec![])]);
    let calls = [Call { to: p.id.clone(), data: call, value: 0, gas: None, label: title.clone() }];
    let sims = crate::sim::steps(http, chain, wallet, &[crate::sim::Step { to: &calls[0].to, data: &calls[0].data, value: 0 }]).await;
    let mut txs = tx_out(&calls, chain, wallet);
    if let Some(g) = sims.first().and_then(|v| v["gasUsed"].as_u64()) {
        txs[0]["gas"] = json!(format!("0x{:x}", g * 13 / 10 + 21_000));
    }
    let mut warnings = Vec::new();
    if let Some(i) = p.token.iter().position(|t| wrapped_coin(chain) == Some(t.as_str())).filter(|_| coin) {
        warnings.push(format!("This one arrives as {}, not {}: Metric's pools pay out the wrapped token.", p.sym[i], crate::swap::native_symbol(chain)));
    }
    if all && pct < 100.0 {
        warnings.push("What would be left is less than the pool allows, so the whole position is taken out.".into());
    }
    let human = |k: usize| round_sig(get[k] as f64 / 10f64.powi(p.dec[k] as i32));
    let r = json!({
        "chainId": chain, "wallet": wallet, "action": action, "pair": pair, "dex": "Metric", "tokenId": number.to_string(), "positionManager": p.id, "reward": null,
        "heldBy": "wallet", "stakedIn": null, "warnings": warnings, "receive": { p.sym[0].clone(): human(0), p.sym[1].clone(): human(1) }, "receiveAs": "wrapped",
        "simulation": crate::sim::summary(&sims), "transactions": txs, "expiresInSeconds": 1200, "noXp": true,
        "notes": ["The step was dry run on the chain as it is now. Metric's pools take no least amount for a withdrawal, so the mix of the two tokens can differ a little when it lands.", "Nothing was signed or sent. Not financial advice."],
    });
    let per: Vec<Option<Value>> = sims.iter().map(|x| Some(x.clone())).collect();
    Ok(crate::signlink::with_sign_link(r, &title, wallet, &per, None))
}

#[cfg(test)]
mod tests;
