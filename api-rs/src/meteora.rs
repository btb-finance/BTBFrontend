//! Meteora DLMM on Solana: pools read from their account, deposits, positions with their uncollected fees, collecting,
//! taking part out and closing. Same shapes as `soldex` (Orca, Raydium), so tools and pages treat all of them alike.
//!
//! A DLMM pool holds its liquidity in price bins, each `binStep` hundredths of a percent apart. One bin holds the price
//! now; bins above it hold only the first token, bins below it only the second. A position is a run of bins next to
//! each other. Bins live in shared accounts of 70; the first deposit that touches a new one pays its rent, for good.
//!
//! Account layouts, instruction tags and argument orders are from Meteora's published interface (MeteoraAg/dlmm-sdk,
//! idls/dlmm.json, program version 0.13.1). The program keeps its address when it is upgraded.

use crate::soldex::{balance, disc, fmt_amt, i32_at, pk, rent_per_byte, short, sig, symbols, symbols_prices, u128_at, u16_at, u64_at};
use crate::solana::{ata, key, m, pda, rpc, Ix, Meta, SOL_MINT, SYSTEM_PROGRAM};
use crate::soltx::{self, read as accounts, HEAD, MEMO};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};

pub const DLMM: &str = "LBUZKhRxPF3XUpBCjp4YzTKgLccjZhTSDM9YuVaPwxo";
/// Meteora's own address lookup table (from its SDK): the token programs and other addresses every call names.
const LOOKUP: &str = "JA5F83HUK9L78Y12TRLCsJZbu3Tv8pCK1GfK8mVNp1sz";
const NONE: &str = "11111111111111111111111111111111";
/// Bins in one shared account, and in a position before it is made longer.
const PER_ARRAY: i32 = 70;
/// Bins one instruction can add to a position (Solana lets an account grow by 10,240 bytes at a time).
const GROW: i32 = 91;
/// The most bins one deposit opens here: more does not fit into a single transaction. Meteora's own limit is 1,400.
pub const MAX_BINS: i32 = 161;
/// The most bins one transaction takes liquidity out of.
const MAX_OUT: i32 = 140;
const POSITION_BYTES: u64 = 8_120;
const POSITION_BIN_BYTES: usize = 112;
const ARRAY_BYTES: u64 = 10_136;
const BITMAP_BYTES: u64 = 1_576;
/// Bin accounts from minus this to this minus one are noted in the pool itself; others in an extra account.
const BITMAP: i64 = 512;

fn is_kind(d: &[u8], name: &str) -> bool {
    d.get(..8) == Some(&Sha256::digest(format!("account:{name}").as_bytes())[..8])
}

/// A pool as its account says.
#[derive(Clone, Debug)]
pub struct Pool {
    pub id: String,
    pub mint: [String; 2],
    pub reserve: [String; 2],
    pub prog: [String; 2],
    /// Smallest units in one whole token as wallets show it.
    pub unit: [f64; 2],
    pub dec: [u32; 2],
    /// Why a token cannot be deposited with BTB, when it cannot.
    pub refuse: Option<String>,
    pub step: u16,
    pub active: i32,
    pub min_bin: i32,
    pub max_bin: i32,
    pub fee_pct: f64,
    pub open: bool,
    /// Tokens Meteora or the pool's owner pays on top of fees: mint, vault, token program.
    pub rewards: [Option<[String; 3]>; 2],
}

fn decode_pool(id: &str, d: &[u8]) -> Option<Pool> {
    if !is_kind(d, "LbPair") || d.len() < 904 {
        return None;
    }
    let step = u16_at(d, 80)?;
    let factor = u16_at(d, 8)? as f64 * 10f64.powi(*d.get(34)? as i32);
    let reward = |o: usize| pk(d, o).filter(|x| x != NONE).and_then(|x| Some([x, pk(d, o + 32)?, String::new()]));
    (step > 0).then_some(())?;
    Some(Pool {
        id: id.into(), mint: [pk(d, 88)?, pk(d, 120)?], reserve: [pk(d, 152)?, pk(d, 184)?], prog: [String::new(), String::new()], unit: [1.0; 2], dec: [0; 2], refuse: None,
        step, active: i32_at(d, 76)?, min_bin: i32_at(d, 24)?, max_bin: i32_at(d, 28)?, fee_pct: factor * step as f64 * 10.0 / 1e9 * 100.0, open: d[82] == 0,
        rewards: [reward(264), reward(408)],
    })
}

impl Pool {
    /// Raw second token per raw first token in a bin.
    fn raw(&self, bin: i32) -> f64 {
        (1.0 + self.step as f64 / 10_000.0).powi(bin)
    }
    /// Whole second tokens per whole first token in a bin.
    pub fn price_at(&self, bin: i32) -> f64 {
        self.raw(bin) * self.unit[0] / self.unit[1]
    }
    pub fn price(&self) -> f64 {
        self.price_at(self.active)
    }
    fn bin_of(&self, price: f64) -> f64 {
        (price * self.unit[1] / self.unit[0]).ln() / (1.0 + self.step as f64 / 10_000.0).ln()
    }
    /// The widest range each way, in percent, that one deposit here can cover (rounded down).
    pub fn widest_pct(&self) -> f64 {
        let k = 1.0 + self.step as f64 / 10_000.0;
        let side = (MAX_BINS - 1) / 2;
        // Below the price the same percent takes more bins, so that side decides.
        ((1.0 - k.powi(-side)) * 1_000.0).floor() / 10.0
    }
}

/// Pools by address, with their tokens' rules. Anything that is not a DLMM pool is left out.
async fn read_pools(http: &reqwest::Client, ids: &[String]) -> Result<HashMap<String, Pool>, String> {
    let list = accounts(http, ids).await?;
    let mut pools: Vec<Pool> = ids.iter().zip(list).filter_map(|(id, a)| a.filter(|(o, _)| o == DLMM).and_then(|(_, d)| decode_pool(id, &d))).collect();
    let mints: Vec<String> = pools.iter().flat_map(|p| p.mint.iter().cloned().chain(p.rewards.iter().flatten().map(|r| r[0].clone()))).collect::<BTreeSet<_>>().into_iter().collect();
    let info: HashMap<String, (String, Vec<u8>)> = mints.iter().cloned().zip(accounts(http, &mints).await?).filter_map(|(k, a)| Some((k, a?))).collect();
    let now = chrono::Utc::now().timestamp();
    for p in &mut pools {
        for i in 0..2 {
            let Some((owner, d)) = info.get(&p.mint[i]) else { continue };
            p.prog[i] = owner.clone();
            p.dec[i] = d.get(44).copied().unwrap_or(0) as u32;
            match soltx::mint_rules(owner, d, now) {
                Ok(r) => p.unit[i] = 10f64.powi(r.decimals as i32) / r.shown,
                Err(e) => {
                    p.unit[i] = 10f64.powi(p.dec[i] as i32);
                    p.refuse = Some(e);
                }
            }
        }
        for r in p.rewards.iter_mut().flatten() {
            r[2] = info.get(&r[0]).map(|x| x.0.clone()).unwrap_or_default();
        }
    }
    Ok(pools.into_iter().filter(|p| p.prog.iter().all(|x| !x.is_empty())).map(|p| (p.id.clone(), p)).collect())
}

/// One pool, kept for 10 seconds (at most 300 pools) while a person types amounts.
pub async fn read_pool(http: &reqwest::Client, id: &str) -> Result<Pool, String> {
    static SEEN: std::sync::LazyLock<std::sync::Mutex<HashMap<String, (std::time::Instant, Pool)>>> = std::sync::LazyLock::new(Default::default);
    if let Some((at, p)) = SEEN.lock().unwrap().get(id) && at.elapsed().as_secs() < 10 {
        return Ok(p.clone());
    }
    let p = read_pools(http, &[id.to_string()]).await?.remove(id).ok_or("Could not read this pool on Solana: it is not a Meteora DLMM pool.")?;
    let mut s = SEEN.lock().unwrap();
    if s.len() >= 300 {
        s.clear();
    }
    s.insert(id.into(), (std::time::Instant::now(), p.clone()));
    Ok(p)
}

pub async fn pool_price(http: &reqwest::Client, id: &str) -> Result<Value, String> {
    let p = read_pool(http, id).await?;
    let sym = symbols(http, &p.mint).await;
    let s = |i: usize| sym.get(&p.mint[i]).cloned().unwrap_or_else(|| short(&p.mint[i]));
    let price = p.price();
    Ok(json!({
        "chain": "Solana", "chainId": "solana", "pool": id, "dex": "Meteora", "pair": format!("{}-{}", s(0), s(1)),
        "token0": { "address": p.mint[0], "symbol": s(0), "decimals": p.dec[0] }, "token1": { "address": p.mint[1], "symbol": s(1), "decimals": p.dec[1] },
        "price1Per0": price, "price0Per1": if price > 0.0 { 1.0 / price } else { 0.0 }, "activeBin": p.active, "binStep": p.step, "tickSpacing": p.step, "feePct": sig(p.fee_pct), "widestRangePct": p.widest_pct(),
        "source": "Read from the pool account on Solana just now.",
    }))
}

// ---- bins ----

fn array_of(bin: i32) -> i64 {
    bin.div_euclid(PER_ARRAY) as i64
}

fn array_address(pool: &str, index: i64) -> String {
    pda(&[b"bin_array", &key(pool), &index.to_le_bytes()], DLMM)
}

fn arrays(pool: &str, lo: i32, hi: i32) -> Vec<(i64, String)> {
    (array_of(lo)..=array_of(hi)).map(|i| (i, array_address(pool, i))).collect()
}

/// The extra account that notes bins far from the start, when these bins need it.
fn bitmap(pool: &str, lo: i32, hi: i32) -> Option<String> {
    (array_of(lo) < -BITMAP || array_of(hi) >= BITMAP).then(|| pda(&[b"bitmap", &key(pool)], DLMM))
}

/// What a bin holds and has paid out so far.
#[derive(Clone, Copy, Default, Debug)]
struct Bin {
    x: u64,
    y: u64,
    supply: u128,
    fee: [u128; 2],
    reward: [u128; 2],
}

fn bin_in(d: &[u8], bin: i32) -> Option<Bin> {
    let o = 56 + bin.rem_euclid(PER_ARRAY) as usize * 144;
    Some(Bin { x: u64_at(d, o)?, y: u64_at(d, o + 8)?, supply: u128_at(d, o + 32)?, reward: [u128_at(d, o + 48)?, u128_at(d, o + 64)?], fee: [u128_at(d, o + 80)?, u128_at(d, o + 96)?] })
}

/// The bins a request asks for, lowest and highest, both included. `Err` says which width would work.
fn bins_of(a: &Map<String, Value>, p: &Pool) -> Result<(i32, i32, Option<f64>, bool), String> {
    let num = |k: &str| a.get(k).and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|x| x.parse().ok()))).filter(|x: &f64| x.is_finite());
    let pct = match a.get("rangePct") {
        Some(Value::Null) => None,
        Some(v) => match v.as_f64().or_else(|| v.as_str().and_then(|x| x.parse().ok())) { Some(0.0) => None, Some(x) if x.is_finite() && x > 0.0 => Some(x), _ => return Err("rangePct must be a number above zero.".into()) },
        None => Some(5f64.min(p.widest_pct())),
    };
    let one = a.get("oneSide").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let count = num("rangeTicks").filter(|n| *n != 0.0);
    let custom = match (num("minPrice"), num("maxPrice")) {
        (Some(lo), Some(hi)) if lo > 0.0 && hi > lo => Some((lo, hi)),
        (None, None) => None,
        _ => return Err("give both minPrice and maxPrice (minPrice above zero and below maxPrice), or neither".into()),
    };
    let (lo, hi) = match (count, custom, pct) {
        (Some(n), ..) if (1.0..=1000.0).contains(&n) => { let lo = p.active - (n as i32 - 1) / 2; (lo, lo + n as i32 - 1) }
        (Some(_), ..) => return Err("rangeTicks must be 1 to 1000".into()),
        (None, Some((lo, hi)), _) => { let (l, h) = ((p.bin_of(lo) - 1e-6).ceil(), (p.bin_of(hi) + 1e-6).floor()); let l = l.clamp(-500_000.0, 500_000.0) as i32; (l, (h.clamp(-500_000.0, 500_000.0) as i32).max(l)) }
        (None, None, Some(x)) => {
            let ln = (1.0 + p.step as f64 / 10_000.0).ln();
            let below = if x >= 100.0 { f64::INFINITY } else { -(1.0 - x / 100.0).ln() / ln };
            (p.active - below.round().min(500_000.0) as i32, p.active + ((1.0 + x / 100.0).ln() / ln).round().min(500_000.0) as i32)
        }
        (None, None, None) => return Err(format!("Meteora has no full range: a position is a row of price bins, and one deposit here covers at most {MAX_BINS} of them, about {}% each way in this pool.", p.widest_pct())),
    };
    let wide = hi - lo;
    let (lo, hi) = match one.as_str() {
        "" => (lo, hi),
        "above" => { let l = lo.max(p.active + 1); (l, if hi >= l { hi } else { l + wide }) }
        "below" => { let h = hi.min(p.active - 1); (if lo <= h { lo } else { h - wide }, h) }
        _ => return Err("oneSide must be above (first token only) or below (second token only)".into()),
    };
    let n = hi - lo + 1;
    if n > MAX_BINS {
        return Err(format!("This range needs {n} price bins and one deposit here covers at most {MAX_BINS}. In this pool that is about {}% each way: choose that or less, or a pool with a larger bin step.", p.widest_pct()));
    }
    if lo < p.min_bin || hi > p.max_bin {
        return Err("The price is at the edge of what this pool allows, so there is no range on that side.".into());
    }
    Ok((lo, hi, pct.filter(|_| custom.is_none() && count.is_none()), custom.is_some()))
}

/// How much of each token (smallest units) an even spread of value over the bins takes, for `amount` of one side. The bin
/// with the price in it is filled in the share it holds now, so nothing is swapped and no fee is paid on the way in.
fn spread(p: &Pool, lo: i32, hi: i32, now: Bin, side: usize, amount: f64) -> Option<[f64; 2]> {
    let mut w = [0.0f64; 2];
    for b in lo..=hi {
        if b > p.active {
            w[0] += 1.0 / p.raw(b);
        } else if b < p.active {
            w[1] += 1.0;
        } else {
            let price = p.raw(b);
            let (x, y) = if now.x == 0 && now.y == 0 { (1.0 / price, 1.0) } else { (now.x as f64, now.y as f64) };
            let worth = x * price + y;
            w[0] += x / worth;
            w[1] += y / worth;
        }
    }
    let k = amount / w[side];
    (k.is_finite() && k > 0.0).then(|| [w[0] * k, w[1] * k])
}

// ---- instructions ----

fn event_authority() -> String {
    static A: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    A.get_or_init(|| pda(&[b"__event_authority"], DLMM)).clone()
}

fn ix(name: &str, args: &[&[u8]], accounts: Vec<Meta>) -> Ix {
    let mut data = disc(name);
    for a in args {
        data.extend_from_slice(a);
    }
    Ix { program: DLMM.into(), accounts, data }
}

/// No extra accounts for token programs: tokens that need them are refused before.
const NO_EXTRA: [u8; 4] = [0; 4];

/// An account that may be left out: Anchor wants the program's own address in its place.
fn maybe(a: &Option<String>) -> Meta {
    match a { Some(x) => m(x, false, true), None => m(DLMM, false, false) }
}

fn user(wallet: &str, p: &Pool, i: usize) -> String {
    ata(wallet, &p.mint[i], &p.prog[i])
}

/// The program must be told where the price may have moved to, in bins: the slippage, at least one bin.
fn bins_of_slippage(bps: u64, step: u16) -> i32 {
    bps.div_ceil(step as u64).max(1) as i32
}

#[allow(clippy::too_many_arguments)]
fn deposit_ix(wallet: &str, position: &str, p: &Pool, lo: i32, hi: i32, max: [u64; 2], slip: i32, strategy: u8) -> Ix {
    let mut a = vec![
        m(position, false, true), m(&p.id, false, true), maybe(&bitmap(&p.id, lo, hi)), m(&user(wallet, p, 0), false, true), m(&user(wallet, p, 1), false, true),
        m(&p.reserve[0], false, true), m(&p.reserve[1], false, true), m(&p.mint[0], false, false), m(&p.mint[1], false, false), m(wallet, true, false),
        m(&p.prog[0], false, false), m(&p.prog[1], false, false), m(&event_authority(), false, false), m(DLMM, false, false),
    ];
    a.extend(arrays(&p.id, lo, hi).iter().map(|(_, k)| m(k, false, true)));
    ix("add_liquidity_by_strategy2", &[&max[0].to_le_bytes(), &max[1].to_le_bytes(), &p.active.to_le_bytes(), &slip.to_le_bytes(), &lo.to_le_bytes(), &hi.to_le_bytes(), &[strategy], &[0u8; 64], &NO_EXTRA], a)
}

fn remove_ix(wallet: &str, position: &str, p: &Pool, lo: i32, hi: i32, bps: u16) -> Ix {
    let mut a = vec![
        m(position, false, true), m(&p.id, false, true), maybe(&bitmap(&p.id, lo, hi)), m(&user(wallet, p, 0), false, true), m(&user(wallet, p, 1), false, true),
        m(&p.reserve[0], false, true), m(&p.reserve[1], false, true), m(&p.mint[0], false, false), m(&p.mint[1], false, false), m(wallet, true, false),
        m(&p.prog[0], false, false), m(&p.prog[1], false, false), m(MEMO, false, false), m(&event_authority(), false, false), m(DLMM, false, false),
    ];
    a.extend(arrays(&p.id, lo, hi).iter().map(|(_, k)| m(k, false, true)));
    ix("remove_liquidity_by_range2", &[&lo.to_le_bytes(), &hi.to_le_bytes(), &bps.to_le_bytes(), &NO_EXTRA], a)
}

fn claim_ix(wallet: &str, position: &str, p: &Pool, lo: i32, hi: i32) -> Ix {
    let mut a = vec![
        m(&p.id, false, true), m(position, false, true), m(wallet, true, false), m(&p.reserve[0], false, true), m(&p.reserve[1], false, true),
        m(&user(wallet, p, 0), false, true), m(&user(wallet, p, 1), false, true), m(&p.mint[0], false, false), m(&p.mint[1], false, false),
        m(&p.prog[0], false, false), m(&p.prog[1], false, false), m(MEMO, false, false), m(&event_authority(), false, false), m(DLMM, false, false),
    ];
    a.extend(arrays(&p.id, lo, hi).iter().map(|(_, k)| m(k, false, true)));
    ix("claim_fee2", &[&lo.to_le_bytes(), &hi.to_le_bytes(), &NO_EXTRA], a)
}

fn reward_ix(wallet: &str, position: &str, p: &Pool, i: usize, r: &[String; 3], lo: i32, hi: i32) -> Ix {
    let mut a = vec![
        m(&p.id, false, true), m(position, false, true), m(wallet, true, false), m(&r[1], false, true), m(&r[0], false, false), m(&ata(wallet, &r[0], &r[2]), false, true),
        m(&r[2], false, false), m(MEMO, false, false), m(&event_authority(), false, false), m(DLMM, false, false),
    ];
    a.extend(arrays(&p.id, lo, hi).iter().map(|(_, k)| m(k, false, true)));
    ix("claim_reward2", &[&(i as u64).to_le_bytes(), &lo.to_le_bytes(), &hi.to_le_bytes(), &NO_EXTRA], a)
}

/// Closes a position with nothing left in it; does nothing when something is.
fn close_ix(wallet: &str, position: &str) -> Ix {
    ix("close_position_if_empty", &[], vec![m(position, false, true), m(wallet, true, false), m(wallet, false, true), m(&event_authority(), false, false), m(DLMM, false, false)])
}

// ---- adding ----

/// Compute units a transaction over this many bins may use.
fn units(base: u32, per_bin: u32, bins: i32) -> u32 {
    (base + per_bin * bins as u32).min(1_400_000)
}

pub async fn build_add(http: &reqwest::Client, a: &Map<String, Value>, pool_id: &str, listed: &str) -> Result<Value, String> {
    let s = |k: &str| a.get(k).and_then(|v| v.as_str()).map(|x| x.trim().to_string());
    let wallet = s("wallet").filter(|w| crate::solana::is_address(w)).ok_or("wallet must be a Solana address for a Solana pool")?;
    let want = s("token").ok_or("token is required: which of the pool's two tokens the amount is in")?.to_lowercase();
    let amount: f64 = s("amount").ok_or("amount is required")?.parse().ok().filter(|x: &f64| x.is_finite() && *x > 0.0).ok_or("amount must be a plain number above zero, e.g. \"100\" or \"0.5\"")?;
    let p = read_pool(http, pool_id).await?;
    if let Some(why) = &p.refuse {
        return Err(why.clone());
    }
    if !p.open {
        return Err("This Meteora pool is closed for now.".into());
    }
    let (lo, hi, pct, custom) = bins_of(a, &p)?;
    let bins = hi - lo + 1;
    let need_arrays = arrays(&p.id, lo, hi);
    let far = bitmap(&p.id, lo, hi);
    // One read for all that may or may not be there: the wallet's token accounts, the price's bins, the range's bins.
    let mut keys = vec![user(&wallet, &p, 0), user(&wallet, &p, 1), array_address(&p.id, array_of(p.active)), far.clone().unwrap_or_else(|| p.id.clone())];
    keys.extend(need_arrays.iter().map(|x| x.1.clone()));
    let ((sym, px), bals, blockhash, rent, pre) = futures::join!(
        symbols_prices(http, &p.mint),
        futures::future::join(balance(http, &wallet, &p.mint[0], &p.prog[0]), balance(http, &wallet, &p.mint[1], &p.prog[1])),
        crate::solana::latest_blockhash(http),
        rent_per_byte(http),
        accounts(http, &keys),
    );
    let pre = pre?;
    // A deposit at a price far from the market is lost to the first trader who evens it out.
    let off = match (px.get(&p.mint[0]), px.get(&p.mint[1])) {
        (Some(x), Some(y)) if *x > 0.0 && *y > 0.0 => { let r = p.price() / (x / y); (r.max(1.0 / r) - 1.0) * 100.0 }
        _ => 0.0,
    };
    if off > 10.0 {
        return Err(format!("This pool trades {off:.0}% away from the market price. A deposit there would lose money at once, so no link was made. Choose another pool."));
    }
    let bals = [bals.0, bals.1];
    let names: Vec<String> = listed.split('-').map(|x| x.trim().to_string()).collect();
    let syms: [String; 2] = [0, 1].map(|i| sym.get(&p.mint[i]).cloned().or_else(|| names.get(i).filter(|n| !n.is_empty()).cloned()).unwrap_or_else(|| short(&p.mint[i])));
    let side = (0..2).find(|i| want == p.mint[*i].to_lowercase() || want == syms[*i].to_lowercase() || names.get(*i).is_some_and(|n| n.to_lowercase() == want) || (want == "wsol" && p.mint[*i] == SOL_MINT))
        .ok_or_else(|| format!("token must be {} ({}) or {} ({}).", syms[0], p.mint[0], syms[1], p.mint[1]))?;
    let now = pre[2].as_ref().and_then(|(_, d)| bin_in(d, p.active)).unwrap_or_default();
    let need = spread(&p, lo, hi, now, side, (amount * p.unit[side]).floor()).ok_or("The range is entirely on the other side of the price: deposit the other token instead.")?;
    let need = need.map(|x| x.round());
    if need[side] < 1.0 {
        return Err("That amount is too small for this pool.".into());
    }
    let bps = a.get("slippageBps").and_then(|v| v.as_u64()).map(|b| b.clamp(1, 3000)).unwrap_or(100);
    let slip = bins_of_slippage(bps, p.step);

    let is_sol = |i: usize| p.mint[i] == SOL_MINT;
    let exists = |i: usize| pre.get(i).is_some_and(|x| x.is_some());
    let missing: Vec<i64> = need_arrays.iter().enumerate().filter(|(j, _)| !exists(4 + j)).map(|(_, x)| x.0).collect();
    let new_bitmap = far.is_some() && !exists(3);
    let limit = units(250_000, 4_500, bins);
    let fee = soltx::network_fee(2, limit);
    let own = rent * (HEAD + POSITION_BYTES + (bins - PER_ARRAY).max(0) as u64 * POSITION_BIN_BYTES as u64);
    let tokens = (0..2).filter(|i| !is_sol(*i) && !exists(*i)).count() as u64 * rent * (HEAD + 170);
    let pool_rent = missing.len() as u64 * rent * (HEAD + ARRAY_BYTES) + if new_bitmap { rent * (HEAD + BITMAP_BYTES) } else { 0 };
    let passing = if (0..2).any(|i| is_sol(i) && !exists(i)) { rent * (HEAD + 165) } else { rent * HEAD };
    let to_open = fee + own + tokens + pool_rent + passing;
    let spendable = |i: usize| if is_sol(i) { (bals[i] - to_open as f64).max(0.0) } else { bals[i] };
    // The amount typed is exact. The other side gets the slippage as room, as far as the wallet has it: the program
    // takes only what the bins need, never more than this.
    let max: [f64; 2] = [0, 1].map(|i| if need[i] <= 0.0 { 0.0 } else if i == side { need[i] } else { (need[i] * (1.0 + bps as f64 / 10_000.0)).ceil().min(spendable(i)).max(need[i]) });
    let short_of: Vec<String> = (0..2).filter(|i| spendable(*i) < max[*i] || is_sol(*i) && bals[*i] < to_open as f64).map(|i| syms[i].clone()).collect();

    let given = s("positionMint").filter(|k| crate::solana::is_address(k));
    let made = if given.is_some() { None } else {
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed).map_err(|e| e.to_string())?;
        Some(ed25519_dalek::SigningKey::from_bytes(&seed))
    };
    let position = given.clone().or_else(|| made.as_ref().map(|k| bs58::encode(k.verifying_key().to_bytes()).into_string())).ok_or("no position key")?;

    let mut ixs: Vec<Ix> = soltx::budget(limit).into();
    let mut unwrap = false;
    for i in 0..2 {
        if !exists(i) {
            ixs.push(soltx::make_account(&wallet, &wallet, &p.mint[i], &p.prog[i]));
            unwrap |= is_sol(i);
        }
        if is_sol(i) && max[i] > 0.0 {
            ixs.extend(soltx::wrap(&wallet, max[i] as u64));
        }
    }
    if new_bitmap && let Some(b) = &far {
        ixs.push(ix("initialize_bin_array_bitmap_extension", &[], vec![m(&p.id, false, false), m(b, false, true), m(&wallet, true, true), m(SYSTEM_PROGRAM, false, false), m("SysvarRent111111111111111111111111111111111", false, false)]));
    }
    for i in &missing {
        ixs.push(ix("initialize_bin_array", &[&i.to_le_bytes()], vec![m(&p.id, false, false), m(&array_address(&p.id, *i), false, true), m(&wallet, true, true), m(SYSTEM_PROGRAM, false, false)]));
    }
    let mut top = hi.min(lo + PER_ARRAY - 1);
    ixs.push(ix("initialize_position2", &[&lo.to_le_bytes(), &(top - lo + 1).to_le_bytes()], vec![m(&wallet, true, true), m(&position, true, true), m(&p.id, false, false), m(&wallet, true, false), m(SYSTEM_PROGRAM, false, false), m(&event_authority(), false, false), m(DLMM, false, false)]));
    while top < hi {
        top = hi.min(top + GROW);
        ixs.push(ix("increase_position_length2", &[&top.to_le_bytes()], vec![m(&wallet, true, true), m(&p.id, false, false), m(&position, false, true), m(&wallet, true, false), m(SYSTEM_PROGRAM, false, false), m(&event_authority(), false, false), m(DLMM, false, false)]));
    }
    // Strategy 3: the same value in every bin, the price's own bin in the share it holds.
    ixs.push(deposit_ix(&wallet, &position, &p, lo, hi, max.map(|x| x as u64), slip, 3));
    if unwrap {
        ixs.push(soltx::unwrap(&wallet));
    }

    let blockhash = blockhash?;
    let (msg, signers) = soltx::message(http, &wallet, &ixs, &blockhash, Some(LOOKUP)).await?;
    use ed25519_dalek::Signer;
    let sigs: Vec<(String, [u8; 64])> = made.iter().map(|k| (position.clone(), k.sign(&msg).to_bytes())).collect();
    let tx = crate::solana::with_signatures(&msg, &signers, &sigs);
    let sim = if short_of.is_empty() {
        soltx::dry_run(http, &tx, &wallet, &watch(&wallet, &p, &syms)).await
    } else {
        json!({ "status": "skipped", "reason": format!("Wallet does not hold enough {}. Swap for it first, then build again to get a sign link.", short_of.join(" and ")) })
    };

    let human = |raw: f64, i: usize| fmt_amt(raw / p.unit[i] * 10f64.powi(p.dec[i] as i32), p.dec[i]);
    let pair = format!("{}-{}", syms[0], syms[1]);
    let unit = format!("{} per {}", syms[1], syms[0]);
    let label = crate::builders::range_words(a, pct, custom).replace("tick", "bin");
    let sol = |x: u64| format!("{:.4}", (x as f64 / 1e5).ceil() / 1e4);
    let mut steps = vec![];
    if !missing.is_empty() {
        steps.push(format!("Open {} new price range{} in the pool ({} SOL, paid once, it does not come back)", missing.len(), if missing.len() == 1 { "" } else { "s" }, sol(pool_rent)));
    }
    if (0..2).any(|i| is_sol(i) && max[i] > 0.0) {
        steps.push("Wrap the SOL for the deposit".into());
    }
    let parts: Vec<String> = (0..2).filter(|i| need[*i] > 0.0).map(|i| format!("{} {}", human(need[i], i), syms[i])).collect();
    steps.push(format!("Open the {pair} position on Meteora ({label}, {bins} price bins) and deposit {}", parts.join(" and ")));
    if unwrap {
        steps.push("Unwrap any SOL left over".into());
    }
    let mut deposit = Map::new();
    for i in 0..2 {
        deposit.insert(syms[i].clone(), json!({ "address": p.mint[i], "amount": human(need[i], i), "max": human(max[i], i), "walletBalance": human(bals[i], i) }));
    }
    let mut r = json!({
        "pool": format!("solana:{}", p.id), "poolAddress": p.id, "pair": pair, "dex": "Meteora", "chain": "Solana", "chainId": "solana", "wallet": wallet,
        "deposit": deposit,
        "range": { "rangePct": pct, "binLower": lo, "binUpper": hi, "bins": bins, "activeBin": p.active, "binStep": p.step, "tickSpacing": p.step, "inRangeNow": p.active >= lo && p.active <= hi,
            "priceLow": sig(p.price_at(lo)), "priceHigh": sig(p.price_at(hi)), "priceNow": sig(p.price()), "widestRangePct": p.widest_pct() },
        "slippageBps": bps, "slippageBins": slip, "missingTokens": short_of,
        "solToOpen": { "sol": to_open as f64 / 1e9, "backOnCloseSol": own as f64 / 1e9, "newPriceRangeSol": pool_rent as f64 / 1e9, "newPriceRanges": missing.len() },
        "rentSol": (own + tokens + pool_rent) as f64 / 1e9, "position": position, "steps": steps, "simulation": sim,
        "transaction": { "encoding": "base64", "format": "v0", "signer": wallet, "data": tx, "recentBlockhash": blockhash, "signedBy": if given.is_some() { json!([]) } else { json!([position]) },
            "stillToSign": if given.is_some() { json!([wallet, position]) } else { json!([wallet]) },
            "expires": "About 60 to 90 seconds after it was built: sign and send right away, or build again." },
        "afterwards": "The position belongs to the wallet. wallet_positions shows it with its fees; build_manage_position collects, takes out and closes.",
        "notes": [
            "One transaction. The value is spread evenly over the price bins. The position's own key was used once to sign it and is not kept.",
            format!("Opening takes about {} SOL beyond the deposit. {} SOL of it is rent for the position and comes back when it is closed.{}", sol(to_open), sol(own), if pool_rent > 0 { format!(" {} SOL opens {} new price range{} in the pool and does not come back.", sol(pool_rent), missing.len(), if missing.len() == 1 { "" } else { "s" }) } else { String::new() }),
            "It earns only while the price is inside the range; impermanent loss applies to non-stable pairs.",
            "Nothing was signed or sent. Not financial advice.",
        ],
    });
    crate::builders::describe_range(a, &mut r["range"], custom, p.price(), unit);
    if off > 3.0 {
        r["warnings"] = json!([format!("This pool trades {off:.1}% away from the market price, which can cost you part of the deposit.")]);
    }
    let mut args = a.clone();
    args.insert("pool".into(), json!(format!("solana:{}", p.id)));
    args.remove("positionMint");
    Ok(soltx::finish(r, &format!("Add liquidity to {pair}"), &wallet, vec![(format!("Open the {pair} position"), Value::Object(args))], "build_add_liquidity"))
}

/// What a range takes of each token per unit of value, for the zap: whole tokens of a deposit of any size.
pub fn mix(a: &Map<String, Value>, p: &Pool) -> Result<[f64; 2], String> {
    let (lo, hi, ..) = bins_of(a, p)?;
    let side = if lo > p.active { 0 } else { 1 };
    let r = spread(p, lo, hi, Bin::default(), side, 1e12).ok_or("This range takes nothing at this price.")?;
    Ok([r[0] / p.unit[0], r[1] / p.unit[1]])
}

fn watch(wallet: &str, p: &Pool, syms: &[String; 2]) -> Vec<soltx::Watch> {
    (0..2).map(|i| soltx::Watch { mint: p.mint[i].clone(), symbol: syms[i].clone(), account: user(wallet, p, i), unit: p.unit[i] }).collect()
}

// ---- positions ----

/// What a position owns of one bin.
#[derive(Clone, Copy, Debug, Default)]
struct Share {
    liquidity: u128,
    reward_at: [u128; 2],
    reward_kept: [u64; 2],
    fee_at: [u128; 2],
    fee_kept: [u64; 2],
}

#[derive(Clone, Debug)]
struct Pos {
    id: String,
    pool: String,
    owner: String,
    lo: i32,
    hi: i32,
    /// The slot or second until which it is locked.
    lock: u64,
    fee_owner: Option<String>,
    shares: Vec<Share>,
}

fn decode_position(id: &str, d: &[u8]) -> Option<Pos> {
    if !is_kind(d, "PositionV2") || d.len() < POSITION_BYTES as usize {
        return None;
    }
    let (lo, hi) = (i32_at(d, 7912)?, i32_at(d, 7916)?);
    let n = hi.checked_sub(lo)?.checked_add(1).filter(|n| (1..=1400).contains(n))? as usize;
    let mut shares = Vec::with_capacity(n);
    for i in 0..n {
        // The first 70 bins are kept in three lists; the ones added later one after the other at the end.
        let (l, r, f) = if i < 70 { (72 + i * 16, 1192 + i * 48, 4552 + i * 48) } else { let o = POSITION_BYTES as usize + (i - 70) * POSITION_BIN_BYTES; (o, o + 16, o + 64) };
        shares.push(Share {
            liquidity: u128_at(d, l)?, reward_at: [u128_at(d, r)?, u128_at(d, r + 16)?], reward_kept: [u64_at(d, r + 32)?, u64_at(d, r + 40)?],
            fee_at: [u128_at(d, f)?, u128_at(d, f + 16)?], fee_kept: [u64_at(d, f + 32)?, u64_at(d, f + 40)?],
        });
    }
    Some(Pos { id: id.into(), pool: pk(d, 8)?, owner: pk(d, 40)?, lo, hi, lock: u64_at(d, 7992)?, fee_owner: pk(d, 8001).filter(|x| x != NONE), shares })
}

/// a * b / 2^64 without losing the top.
fn mul_shr(a: u128, b: u128) -> f64 {
    let v: alloy_primitives::U256 = (alloy_primitives::U256::from(a) * alloy_primitives::U256::from(b)) >> 64usize;
    u64::try_from(v).map(|x| x as f64).unwrap_or(0.0)
}

/// A position's tokens and what it has earned and not collected, in smallest units.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Held {
    amount: [f64; 2],
    fee: [f64; 2],
    reward: [f64; 2],
}

fn hold(pos: &Pos, bins: &HashMap<i64, Vec<u8>>) -> Held {
    let mut h = Held::default();
    for (i, s) in pos.shares.iter().enumerate() {
        let bin = pos.lo + i as i32;
        let b = bins.get(&array_of(bin)).and_then(|d| bin_in(d, bin)).unwrap_or_default();
        for k in 0..2 {
            h.fee[k] += s.fee_kept[k] as f64;
            h.reward[k] += s.reward_kept[k] as f64;
            if s.liquidity > 0 {
                h.fee[k] += mul_shr(s.liquidity >> 64, b.fee[k].wrapping_sub(s.fee_at[k]));
                h.reward[k] += mul_shr(s.liquidity >> 64, b.reward[k].wrapping_sub(s.reward_at[k]));
            }
        }
        if s.liquidity > 0 && b.supply > 0 {
            let part = s.liquidity as f64 / b.supply as f64;
            h.amount[0] += (b.x as f64 * part).floor();
            h.amount[1] += (b.y as f64 * part).floor();
        }
    }
    h
}

/// The bins of these positions, read together: (pool, index) to the account's bytes.
async fn read_bins(http: &reqwest::Client, list: &[Pos]) -> Result<HashMap<String, HashMap<i64, Vec<u8>>>, String> {
    let mut want: Vec<(String, i64, String)> = Vec::new();
    let mut seen = BTreeSet::new();
    for p in list {
        for i in array_of(p.lo)..=array_of(p.hi) {
            if seen.insert((p.pool.clone(), i)) {
                want.push((p.pool.clone(), i, array_address(&p.pool, i)));
            }
        }
    }
    let keys: Vec<String> = want.iter().map(|x| x.2.clone()).collect();
    let mut out: HashMap<String, HashMap<i64, Vec<u8>>> = HashMap::new();
    for ((pool, i, _), a) in want.into_iter().zip(accounts(http, &keys).await?) {
        if let Some((_, d)) = a {
            out.entry(pool).or_default().insert(i, d);
        }
    }
    Ok(out)
}

/// One row, in the shape `wallet_positions` has on every chain.
fn row(pos: &Pos, p: &Pool, h: &Held, sym: &HashMap<String, String>, px: &HashMap<String, f64>) -> Value {
    let name = |mint: &String| sym.get(mint).cloned().unwrap_or_else(|| short(mint));
    let s = [name(&p.mint[0]), name(&p.mint[1])];
    let shown = |x: [f64; 2], i: usize| x[i] / p.unit[i];
    let usd = |x: [f64; 2]| Some(shown(x, 0) * px.get(&p.mint[0])? + shown(x, 1) * px.get(&p.mint[1])?);
    let cents = |v: Option<f64>| v.map(|v| (v * 100.0).round() / 100.0);
    let two = |x: [f64; 2]| { let mut o = Map::new(); for i in 0..2 { o.insert(s[i].clone(), sig(shown(x, i))); } o };
    let empty = pos.shares.iter().all(|x| x.liquidity == 0);
    json!({
        "chain": "Solana", "chainId": "solana", "dex": "Meteora", "pair": format!("{}-{}", s[0], s[1]), "pool": format!("solana:{}", p.id), "token0": p.mint[0], "token1": p.mint[1],
        "feePct": sig(p.fee_pct), "tokenId": pos.id, "positionManager": DLMM, "heldBy": "wallet", "owner": pos.owner,
        "inRange": !empty && p.active >= pos.lo && p.active <= pos.hi,
        "price": crate::positions::price_json(p.price(), Some((p.price_at(pos.lo), p.price_at(pos.hi))), None, format!("{} per {}", s[1], s[0])),
        "bins": { "lower": pos.lo, "upper": pos.hi, "active": p.active, "step": p.step },
        "amounts": two(h.amount), "uncollectedFees": two(h.fee), "valueUsd": cents(usd(h.amount)), "uncollectedFeesUsd": cents(usd(h.fee)), "closed": empty,
    })
}

/// The DLMM positions of a wallet, and how many more there are than the 100 read here.
pub async fn positions(http: &reqwest::Client, wallet: &str) -> Result<(Vec<Value>, usize), String> {
    let tag = bs58::encode(&Sha256::digest(b"account:PositionV2")[..8]).into_string();
    let r = rpc(http, "getProgramAccounts", json!([DLMM, { "encoding": "base64", "filters": [{ "memcmp": { "offset": 0, "bytes": tag } }, { "memcmp": { "offset": 40, "bytes": wallet } }], "dataSlice": { "offset": 0, "length": 0 } }])).await?;
    let mut ids: Vec<String> = r.as_array().into_iter().flatten().filter_map(|x| x["pubkey"].as_str().map(String::from)).collect();
    let more = ids.len().saturating_sub(100);
    ids.truncate(100);
    if ids.is_empty() {
        return Ok((vec![], 0));
    }
    let list: Vec<Pos> = ids.iter().zip(accounts(http, &ids).await?).filter_map(|(id, a)| a.and_then(|(_, d)| decode_position(id, &d))).collect();
    let pool_ids: Vec<String> = list.iter().map(|p| p.pool.clone()).collect::<BTreeSet<_>>().into_iter().collect();
    let (pools, bins) = futures::join!(read_pools(http, &pool_ids), read_bins(http, &list));
    let (pools, bins) = (pools?, bins?);
    let mints: Vec<String> = pools.values().flat_map(|p| p.mint.clone()).collect::<BTreeSet<_>>().into_iter().collect();
    let (sym, px) = symbols_prices(http, &mints).await;
    let none = HashMap::new();
    let mut rows: Vec<Value> = list.iter().filter_map(|pos| { let p = pools.get(&pos.pool)?; Some(row(pos, p, &hold(pos, bins.get(&pos.pool).unwrap_or(&none)), &sym, &px)) }).collect();
    rows.retain(|r| r["valueUsd"].is_null() || r["valueUsd"].as_f64().unwrap_or(0.0) + r["uncollectedFeesUsd"].as_f64().unwrap_or(0.0) >= 0.01);
    rows.sort_by(|x, y| y["valueUsd"].as_f64().unwrap_or(-1.0).total_cmp(&x["valueUsd"].as_f64().unwrap_or(-1.0)));
    Ok((rows, more))
}

struct Read {
    pos: Pos,
    pool: Pool,
    held: Held,
    sym: HashMap<String, String>,
    px: HashMap<String, f64>,
}

async fn one(http: &reqwest::Client, wallet: &str, id: &str) -> Result<Read, String> {
    let (_, d) = accounts(http, &[id.to_string()]).await?.into_iter().next().flatten().filter(|(o, _)| o == DLMM).ok_or("There is no Meteora position at this address any more: it was closed, or the address is not a position.")?;
    let pos = decode_position(id, &d).ok_or("This is not a Meteora position BTB can read.")?;
    if pos.owner != wallet {
        return Err("This position does not belong to this wallet.".into());
    }
    let list = std::slice::from_ref(&pos);
    let (pool, bins) = futures::join!(read_pools(http, std::slice::from_ref(&pos.pool)), read_bins(http, list));
    let (pool, bins) = (pool?, bins?);
    let pool = pool.into_values().next().ok_or("Could not read this position's pool right now. Try again in a moment.")?;
    let mints: Vec<String> = pool.mint.iter().cloned().chain(pool.rewards.iter().flatten().map(|r| r[0].clone())).collect();
    let (sym, px) = symbols_prices(http, &mints).await;
    let held = hold(&pos, bins.get(&pos.pool).unwrap_or(&HashMap::new()));
    Ok(Read { pos, pool, held, sym, px })
}

fn actions(r: &Read) -> Vec<&'static str> {
    let live = r.pos.shares.iter().any(|s| s.liquidity > 0);
    let mut out = Vec::new();
    if r.held.fee.iter().chain(&r.held.reward).any(|x| *x >= 1.0) {
        out.push("collect");
    }
    if live {
        out.push("remove");
    }
    out.push("close");
    out
}

/// `position_details` for a Meteora position.
pub async fn details(http: &reqwest::Client, wallet: &str, id: &str) -> Result<Value, String> {
    let r = one(http, wallet, id).await?;
    let mut v = row(&r.pos, &r.pool, &r.held, &r.sym, &r.px);
    v["actions"] = json!(if r.pool.refuse.is_some() || r.pos.fee_owner.is_some() { vec![] } else { actions(&r) });
    v["note"] = json!("Read live from Solana. Build an action with build_manage_position.");
    Ok(v)
}

/// Decimals of the pool's two reward tokens; 0 for none.
async fn decimals(http: &reqwest::Client, rewards: &[Option<[String; 3]>; 2]) -> Result<Vec<u8>, String> {
    let keys: Vec<String> = rewards.iter().flatten().map(|r| r[0].clone()).collect();
    let mut got = (if keys.is_empty() { vec![] } else { accounts(http, &keys).await? }).into_iter();
    Ok(rewards.iter().map(|r| if r.is_some() { got.next().flatten().and_then(|(_, d)| d.get(44).copied()).unwrap_or(0) } else { 0 }).collect())
}

/// The parts one action is done in: up to `MAX_OUT` bins each, from the first to the last bin that holds something.
fn parts(pos: &Pos, live_only: bool) -> Vec<(i32, i32)> {
    let filled = |s: &Share| s.liquidity > 0 || !live_only && s.fee_kept.iter().chain(&s.reward_kept).any(|x| *x > 0);
    let (Some(a), Some(b)) = (pos.shares.iter().position(filled), pos.shares.iter().rposition(filled)) else { return vec![] };
    let (mut lo, hi) = (pos.lo + a as i32, pos.lo + b as i32);
    let mut out = Vec::new();
    while lo <= hi {
        let top = hi.min(lo + MAX_OUT - 1);
        out.push((lo, top));
        lo = top + 1;
    }
    out
}

/// `build_manage_position` for a Meteora position: collect, remove (a percent) and close.
pub async fn manage(http: &reqwest::Client, a: &Map<String, Value>, wallet: &str, id: &str, action: &str, pct: f64) -> Result<Value, String> {
    if !["collect", "remove", "close"].contains(&action) {
        return Err("A Meteora position takes collect, remove or close.".into());
    }
    let r = one(http, wallet, id).await?;
    let p = &r.pool;
    if let Some(why) = &p.refuse {
        return Err(why.clone());
    }
    if r.pos.fee_owner.as_ref().is_some_and(|f| f != wallet) {
        return Err("The fees of this position belong to another wallet. Manage it on Meteora's own site.".into());
    }
    if r.pos.lock > 0 && action != "collect" {
        // Counted in slots or in seconds: a small number is a slot.
        let now = if r.pos.lock > 1_500_000_000 { chrono::Utc::now().timestamp() as u64 } else { rpc(http, "getSlot", json!([])).await.ok().and_then(|v| v.as_u64()).unwrap_or(0) };
        if now < r.pos.lock {
            return Err("This position is locked, so nothing can be taken out yet.".into());
        }
    }
    let all = action == "close" || action == "remove" && pct >= 100.0;
    let list = parts(&r.pos, action == "remove" && !all);
    if list.is_empty() && !all {
        return Err("There is nothing left in this position.".into());
    }
    // A long position takes several transactions; each step of the link names its own bins.
    let int = |k: &str| a.get(k).and_then(|v| v.as_i64()).map(|x| x as i32);
    let here = match (int("fromBin"), int("toBin")) {
        (Some(x), Some(y)) if x <= y && y - x < MAX_OUT && x >= r.pos.lo && y <= r.pos.hi => vec![(x, y)],
        (None, None) => list,
        _ => return Err("fromBin and toBin must be bins of this position.".into()),
    };
    let here = if here.is_empty() { vec![(0, -1)] } else { here };
    let syms = [0, 1].map(|i| r.sym.get(&p.mint[i]).cloned().unwrap_or_else(|| short(&p.mint[i])));
    let pair = format!("{}-{}", syms[0], syms[1]);
    let bps = if all { 10_000 } else { (pct * 100.0).round() as u16 };
    let mut need: Vec<(String, String)> = (0..2).map(|i| (p.mint[i].clone(), p.prog[i].clone())).collect();
    let rewards: Vec<(usize, &[String; 3])> = p.rewards.iter().enumerate().filter_map(|(i, x)| Some((i, x.as_ref()?))).filter(|(i, x)| !x[2].is_empty() && r.held.reward[*i] >= 1.0).collect();
    need.extend(rewards.iter().map(|(_, x)| (x[0].clone(), x[2].clone())));
    let keys: Vec<String> = need.iter().map(|(mint, prog)| ata(wallet, mint, prog)).collect();
    let (have, blockhash) = futures::join!(accounts(http, &keys), crate::solana::latest_blockhash(http));
    let (have, blockhash) = (have?, blockhash?);
    let reward_dec: Vec<u8> = decimals(http, &p.rewards).await?;
    let mut extra: Vec<soltx::Watch> = Vec::new();
    let share = match action { "collect" => 0.0, _ if all => 1.0, _ => pct / 100.0 };
    let mut receive = Map::new();
    for i in 0..2 {
        receive.insert(syms[i].clone(), sig((r.held.amount[i] * share + r.held.fee[i]) / p.unit[i]));
    }
    for (i, x) in &rewards {
        let sym = r.sym.get(&x[0]).cloned().unwrap_or_else(|| short(&x[0]));
        let got = r.held.reward[*i] / 10f64.powi(reward_dec[*i] as i32);
        receive.insert(sym.clone(), sig(got + receive.get(&sym).and_then(Value::as_f64).unwrap_or(0.0)));
        extra.push(soltx::Watch { mint: x[0].clone(), symbol: sym, account: ata(wallet, &x[0], &x[2]), unit: 10f64.powi(reward_dec[*i] as i32) });
    }
    extra.retain(|w| !p.mint.contains(&w.mint));
    let mut seen = watch(wallet, p, &syms);
    seen.extend(extra);
    let mut runs = Vec::new();
    let mut txs = Vec::new();
    for (lo, hi) in &here {
        let (lo, hi) = (*lo, *hi);
        let limit = units(250_000, 5_000, hi - lo + 1);
        let mut ixs: Vec<Ix> = soltx::budget(limit).into();
        let mut unwrap = false;
        for (i, (mint, prog)) in need.iter().enumerate() {
            if have.get(i).is_none_or(|x| x.is_none()) && hi >= lo {
                ixs.push(soltx::make_account(wallet, wallet, mint, prog));
                unwrap |= mint == SOL_MINT;
            }
        }
        if hi >= lo {
            if action != "collect" && r.pos.shares[(lo - r.pos.lo) as usize..=(hi - r.pos.lo) as usize].iter().any(|s| s.liquidity > 0) {
                ixs.push(remove_ix(wallet, id, p, lo, hi, bps));
            }
            ixs.push(claim_ix(wallet, id, p, lo, hi));
            for (i, x) in &rewards {
                ixs.push(reward_ix(wallet, id, p, *i, x, lo, hi));
            }
        }
        if all {
            ixs.push(close_ix(wallet, id));
        }
        if unwrap {
            ixs.push(soltx::unwrap(wallet));
        }
        let (msg, signers) = soltx::message(http, wallet, &ixs, &blockhash, Some(LOOKUP)).await?;
        let tx = crate::solana::with_signatures(&msg, &signers, &[]);
        runs.push(soltx::dry_run(http, &tx, wallet, &seen).await);
        txs.push(tx);
    }
    let mut sim = runs.iter().find(|x| x["status"] != "passed").cloned().unwrap_or_else(|| runs[0].clone());
    if runs.len() > 1 {
        sim["transactions"] = json!(runs);
    }
    let title = match action { "collect" => format!("Collect fees from {pair}"), _ if all => format!("Close {pair}"), _ => format!("Take {}% out of {pair}", sig(pct)) };
    let n = here.len();
    let steps: Vec<(String, Value)> = here.iter().enumerate().map(|(i, (lo, hi))| {
        let mut args = json!({ "chain": "solana", "wallet": wallet, "tokenId": id, "positionManager": DLMM, "action": action });
        if action == "remove" {
            args["percent"] = json!(pct);
        }
        if n > 1 {
            args["fromBin"] = json!(lo);
            args["toBin"] = json!(hi);
        }
        (if n > 1 { format!("{title}, part {} of {n}", i + 1) } else { title.clone() }, args)
    }).collect();
    let out = json!({
        "chain": "Solana", "chainId": "solana", "wallet": wallet, "action": action, "pair": pair, "dex": "Meteora", "tokenId": id, "positionManager": DLMM, "heldBy": "wallet",
        "receive": receive, "receiveAs": "native", "steps": steps.iter().map(|x| x.0.clone()).collect::<Vec<_>>(), "warnings": [], "simulation": sim,
        "transaction": { "encoding": "base64", "format": "v0", "signer": wallet, "data": txs[0], "recentBlockhash": blockhash, "part": if n > 1 { json!({ "number": 1, "of": n }) } else { Value::Null },
            "expires": "About 60 to 90 seconds after it was built: sign and send right away, or build again." },
        "notes": [if n > 1 { format!("This position is long, so it takes {n} transactions, one after the other.") } else { "One transaction.".to_string() }, "SOL arrives as SOL unless the wallet keeps a wrapped SOL account.".to_string(), "Nothing was signed or sent. Not financial advice.".to_string()],
    });
    Ok(soltx::finish(out, &title, wallet, steps, "build_manage_position"))
}

#[cfg(test)]
#[path = "meteora/tests.rs"]
mod tests;
