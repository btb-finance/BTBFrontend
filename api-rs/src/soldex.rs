//! Solana concentrated liquidity: Orca Whirlpools and Raydium CLMM.
//!
//! Three things, in the same shapes as the EVM side so the tools, the site and agents treat both alike:
//! - `build_add`: `build_add_liquidity` for a Solana pool. One transaction opens a position (a fresh position NFT, its
//!   key made here, used once to sign, never kept) and deposits both tokens for a range around the price. SOL is
//!   wrapped for the deposit and the rest unwrapped after. Dry run on Solana before a sign link is made.
//! - `positions`: a wallet's Orca and Raydium positions with amounts, range, and fees not yet collected (from the
//!   fee growth counters, like the EVM positions).
//! - `pool_price`: a pool's live price both ways, read from the pool account.
//!
//! Both programs keep Uniswap V3's design (ticks, sqrt price in Q64.64, fee growth inside a range).
//! Meteora DLMM (price bins) is in `meteora`.

use crate::rangeyield::sol::{array_address, array_start, decode_ticks, Kind, ORCA, RAYDIUM};
use crate::solana::{ata, key, m, pda, rpc, Ix, ATA_PROGRAM, SOL_MINT, SYSTEM_PROGRAM, TOKEN_2022, TOKEN_PROGRAM};
use alloy_primitives::U256;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

const MEMO: &str = "MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr";
/// Orca's authority for position NFT metadata: an account the open instruction names even without metadata.
const ORCA_META_AUTH: &str = "3axbTs2z5GBy6usVbNVoqEgZMng3vZvMnAoX29BFfwhr";
const RENT_SYSVAR: &str = "SysvarRent111111111111111111111111111111111";
const COMPUTE_BUDGET: &str = "ComputeBudget111111111111111111111111111111";
const MIN_TICK: i32 = -443_636;
const MAX_TICK: i32 = 443_636;
/// SOL a Max button keeps back where the exact cost of the action is not known. Opening a position uses `open_cost`.
pub const SOL_RESERVE: f64 = 0.015;

/// What opening a position takes beyond the deposit, in lamports.
struct OpenCost {
    fee: u64,
    /// Rent of the position's own accounts; comes back when it is closed.
    position: u64,
    /// Rent of token accounts the wallet does not have yet; the wallet keeps them.
    tokens: u64,
    /// Rent of tick arrays the pool does not have yet; the pool keeps it.
    arrays: u64,
    /// Rent of the wrapped-SOL account made and closed inside the transaction, or the least a wallet may hold after it.
    passing: u64,
}

impl OpenCost {
    fn total(&self) -> u64 {
        self.fee + self.position + self.tokens + self.arrays + self.passing
    }
}

/// Sizes read from real transactions (dry runs of 2026-12-26: Orca 0.00561 SOL, Raydium 0.00271 SOL). An account also
/// pays for 128 bytes of its own; the fee is two signatures and the priority fee set below.
fn open_cost(kind: Kind, rent: u64, new_tokens: usize, wrap: bool, new_arrays: usize) -> OpenCost {
    const HEAD: u64 = 128;
    let nft = rent * (HEAD + 202 + HEAD + 170);
    let (position, array) = match kind {
        // Orca writes the NFT's name and picture into its mint, which costs this much more.
        Kind::Orca => (rent * (HEAD + 216) + nft + 3_070_000, 9_988),
        Kind::Raydium => (rent * (HEAD + 281) + nft, 10_240),
    };
    OpenCost {
        fee: 40_000 + 50_000,
        position,
        tokens: new_tokens as u64 * rent * (HEAD + 170),
        arrays: new_arrays as u64 * rent * (HEAD + array),
        passing: if wrap { rent * (HEAD + 165) } else { rent * HEAD },
    }
}

/// Lamports of rent per byte, which Solana lowered in 2026: read once an hour, the old higher price when it cannot be.
pub(crate) async fn rent_per_byte(http: &reqwest::Client) -> u64 {
    static SEEN: std::sync::Mutex<Option<(std::time::Instant, u64)>> = std::sync::Mutex::new(None);
    if let Some((at, v)) = *SEEN.lock().unwrap() && at.elapsed().as_secs() < 3600 {
        return v;
    }
    match rpc(http, "getMinimumBalanceForRentExemption", json!([0])).await.ok().and_then(|v| v.as_u64()).filter(|v| *v >= 128) {
        Some(v) => {
            *SEEN.lock().unwrap() = Some((std::time::Instant::now(), v.div_ceil(128)));
            v.div_ceil(128)
        }
        None => 6_960,
    }
}

/// Anchor's instruction tag: the first 8 bytes of sha256("global:<name>").
pub(crate) fn disc(name: &str) -> Vec<u8> {
    Sha256::digest(format!("global:{name}").as_bytes())[..8].to_vec()
}

pub(crate) fn b64(d: &str) -> Option<Vec<u8>> {
    base64::Engine::decode(&base64::engine::general_purpose::STANDARD, d).ok()
}

pub(crate) fn pk(d: &[u8], o: usize) -> Option<String> {
    d.get(o..o + 32).map(|b| bs58::encode(b).into_string())
}
pub(crate) fn u128_at(d: &[u8], o: usize) -> Option<u128> {
    Some(u128::from_le_bytes(d.get(o..o + 16)?.try_into().ok()?))
}
pub(crate) fn u64_at(d: &[u8], o: usize) -> Option<u64> {
    Some(u64::from_le_bytes(d.get(o..o + 8)?.try_into().ok()?))
}
pub(crate) fn i32_at(d: &[u8], o: usize) -> Option<i32> {
    Some(i32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?))
}
pub(crate) fn u16_at(d: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(o..o + 2)?.try_into().ok()?))
}

/// Many accounts in one go: (owner program, data) per address, None where it does not exist.
pub async fn accounts(http: &reqwest::Client, keys: &[String]) -> Vec<Option<(String, Vec<u8>)>> {
    let mut out = Vec::with_capacity(keys.len());
    for chunk in keys.chunks(100) {
        let r = rpc(http, "getMultipleAccounts", json!([chunk, { "encoding": "base64" }])).await;
        let vals = r.ok().and_then(|v| v["value"].as_array().cloned()).unwrap_or_default();
        for i in 0..chunk.len() {
            let v = vals.get(i).cloned().unwrap_or(Value::Null);
            out.push(if v.is_null() { None } else { v["data"][0].as_str().and_then(b64).map(|d| (v["owner"].as_str().unwrap_or("").to_string(), d)) });
        }
    }
    out
}

fn kind_of(owner: &str) -> Option<Kind> {
    match owner {
        ORCA => Some(Kind::Orca),
        RAYDIUM => Some(Kind::Raydium),
        _ => None,
    }
}

pub(crate) fn program(kind: Kind) -> &'static str {
    match kind {
        Kind::Orca => ORCA,
        Kind::Raydium => RAYDIUM,
    }
}

pub(crate) fn dex_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Orca => "Orca",
        Kind::Raydium => "Raydium",
    }
}

/// A pool as both programs keep it.
#[derive(Clone, Debug)]
pub struct Pool {
    pub kind: Kind,
    pub id: String,
    pub mint: [String; 2],
    pub vault: [String; 2],
    /// Token program of each mint (classic or Token-2022).
    pub prog: [String; 2],
    pub dec: [u32; 2],
    pub spacing: i32,
    pub tick: i32,
    pub sqrt: u128,
    pub growth: [u128; 2],
    /// Orca's fee in millionths; Raydium keeps it in a separate config account.
    pub fee_ppm: Option<u32>,
    /// Raydium's config account (holds its fee).
    pub config: Option<String>,
}

impl Pool {
    /// Raw token1 per raw token0.
    fn price_raw(&self) -> f64 {
        (self.sqrt as f64 / 2f64.powi(64)).powi(2)
    }
    /// Whole token1 per whole token0.
    pub fn price(&self) -> f64 {
        self.price_raw() * 10f64.powi(self.dec[0] as i32 - self.dec[1] as i32)
    }
}

fn decode_pool(kind: Kind, id: &str, d: &[u8]) -> Option<Pool> {
    let (m0, m1, v0, v1, sp, sq, tk, g0, g1) = match kind {
        Kind::Orca => (101, 181, 133, 213, 41, 65, 81, 165, 245),
        Kind::Raydium => (73, 105, 137, 169, 235, 253, 269, 277, 293),
    };
    let spacing = u16_at(d, sp)? as i32;
    let sqrt = u128_at(d, sq)?;
    if spacing <= 0 || sqrt == 0 {
        return None;
    }
    let dec = match kind {
        Kind::Raydium => [*d.get(233)? as u32, *d.get(234)? as u32],
        Kind::Orca => [0, 0],
    };
    Some(Pool {
        kind, id: id.to_string(), mint: [pk(d, m0)?, pk(d, m1)?], vault: [pk(d, v0)?, pk(d, v1)?], prog: [String::new(), String::new()], dec,
        spacing, tick: i32_at(d, tk)?, sqrt, growth: [u128_at(d, g0)?, u128_at(d, g1)?],
        fee_ppm: if kind == Kind::Orca { u16_at(d, 45).map(|f| f as u32) } else { None },
        config: if kind == Kind::Raydium { pk(d, 9) } else { None },
    })
}

/// Pools by address, with each mint's token program and decimals filled in.
pub async fn read_pools(http: &reqwest::Client, ids: &[String]) -> Result<HashMap<String, Pool>, String> {
    let accts = crate::soltx::read(http, ids).await?;
    let mut pools: Vec<Pool> = ids.iter().zip(accts).filter_map(|(id, a)| a.and_then(|(owner, d)| decode_pool(kind_of(&owner)?, id, &d))).collect();
    let mut mints: Vec<String> = pools.iter().flat_map(|p| p.mint.clone()).collect();
    mints.sort();
    mints.dedup();
    let ma = crate::soltx::read(http, &mints).await?;
    let info: HashMap<String, (String, u32)> = mints.into_iter().zip(ma).filter_map(|(k, a)| a.map(|(owner, d)| (k, (owner, d.get(44).copied().unwrap_or(0) as u32)))).collect();
    for p in pools.iter_mut() {
        for i in 0..2 {
            if let Some((owner, dec)) = info.get(&p.mint[i]) {
                p.prog[i] = owner.clone();
                if p.kind == Kind::Orca {
                    p.dec[i] = *dec;
                }
            }
        }
    }
    // Raydium keeps the fee in the pool's config account (trade fee in millionths, after an 8 byte tag, bump, index, owner, protocol fee).
    let mut cfgs: Vec<String> = pools.iter().filter(|p| p.kind == Kind::Raydium).filter_map(|p| p.config.clone()).collect();
    cfgs.sort();
    cfgs.dedup();
    if !cfgs.is_empty() {
        let ca = accounts(http, &cfgs).await;
        let fee: HashMap<String, u32> = cfgs.into_iter().zip(ca).filter_map(|(k, a)| a.and_then(|(_, d)| d.get(47..51).map(|b| (k, u32::from_le_bytes(b.try_into().unwrap_or([0; 4])))))).collect();
        for p in pools.iter_mut() {
            if let Some(f) = p.config.as_ref().and_then(|c| fee.get(c)) {
                p.fee_ppm = Some(*f);
            }
        }
    }
    Ok(pools.into_iter().filter(|p| !p.prog[0].is_empty() && !p.prog[1].is_empty()).map(|p| (p.id.clone(), p)).collect())
}

pub async fn read_pool(http: &reqwest::Client, id: &str) -> Result<Pool, String> {
    // Typing an amount rebuilds the deposit often: the pool read is kept for 10 seconds.
    static CACHE: std::sync::LazyLock<std::sync::Mutex<HashMap<String, (std::time::Instant, Pool)>>> = std::sync::LazyLock::new(Default::default);
    if let Some((at, p)) = CACHE.lock().unwrap().get(id) {
        if at.elapsed().as_secs() < 10 {
            return Ok(p.clone());
        }
    }
    let p = read_pools(http, &[id.to_string()]).await?.remove(id);
    if let Some(p) = &p {
        let mut c = CACHE.lock().unwrap();
        if c.len() > 500 {
            c.clear();
        }
        c.insert(id.to_string(), (std::time::Instant::now(), p.clone()));
    }
    p.ok_or_else(|| "Could not read this pool on Solana: it is not an Orca Whirlpool or a Raydium concentrated pool.".into())
}

// ---- liquidity math (Uniswap V3, prices as real sqrt of raw token1 per raw token0) ----

pub(crate) fn sqrt_at(t: i32) -> f64 {
    1.0001f64.powf(t as f64 / 2.0)
}

/// Token amounts (raw) for liquidity `l` at sqrt price `p` in the range [a, b].
pub(crate) fn amounts(l: f64, p: f64, a: f64, b: f64) -> (f64, f64) {
    if p <= a {
        (l * (b - a) / (a * b), 0.0)
    } else if p >= b {
        (0.0, l * (b - a))
    } else {
        (l * (b - p) / (p * b), l * (p - a))
    }
}

/// The liquidity an amount (raw) of one side buys, or None when that side is not used at this price.
fn liquidity_for(side: usize, amount: f64, p: f64, a: f64, b: f64) -> Option<f64> {
    let l = match side {
        0 if p < b => amount * p.max(a) * b / (b - p.max(a)),
        1 if p > a => amount / (p.min(b) - a),
        _ => return None,
    };
    (l.is_finite() && l > 0.0).then_some(l)
}

fn usable(t: i32, spacing: i32) -> i32 {
    let r = (t as f64 / spacing as f64).round() as i32 * spacing;
    if r < MIN_TICK { r + spacing } else if r > MAX_TICK { r - spacing } else { r }
}

fn range_ticks(tick: i32, spacing: i32, pct: Option<f64>) -> (i32, i32) {
    let Some(pct) = pct else { return (usable(MIN_TICK, spacing), usable(MAX_TICK, spacing)) };
    let ln = 1.0001f64.ln();
    let lower = usable(tick + ((1.0 - pct / 100.0).ln() / ln).round() as i32, spacing);
    let mut upper = usable(tick + ((1.0 + pct / 100.0).ln() / ln).round() as i32, spacing);
    if upper <= lower {
        upper = lower + spacing;
    }
    (lower, upper)
}

pub(crate) fn fmt_amt(raw: f64, dec: u32) -> String {
    let x = raw / 10f64.powi(dec as i32);
    let dp = dec.min(9) as usize;
    let s = format!("{x:.dp$}");
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}

pub(crate) fn sig(x: f64) -> Value {
    if !x.is_finite() || x == 0.0 {
        return json!(0);
    }
    let d = (6 - x.abs().log10().floor() as i32 - 1).clamp(0, 12);
    let f = 10f64.powi(d);
    crate::pools::num((x * f).round() / f)
}

// ---- symbols and prices ----

/// Token symbols, remembered once read (they do not change).
pub(crate) async fn symbols(http: &reqwest::Client, mints: &[String]) -> HashMap<String, String> {
    static KNOWN: std::sync::LazyLock<std::sync::Mutex<HashMap<String, String>>> = std::sync::LazyLock::new(Default::default);
    let have: HashMap<String, String> = { let k = KNOWN.lock().unwrap(); mints.iter().filter_map(|m| k.get(m).map(|s| (m.clone(), s.clone()))).collect() };
    if have.len() == mints.len() {
        return have;
    }
    let (sym, _) = symbols_prices(http, mints).await;
    let mut k = KNOWN.lock().unwrap();
    if k.len() > 20_000 {
        k.clear();
    }
    for (m, s) in &sym {
        k.insert(m.clone(), s.clone());
    }
    sym
}

pub(crate) async fn symbols_prices(http: &reqwest::Client, mints: &[String]) -> (HashMap<String, String>, HashMap<String, f64>) {
    let (mut px, info) = crate::solana::llama(http, mints).await;
    let mut sym: HashMap<String, String> = info.iter().filter_map(|(k, v)| v["symbol"].as_str().map(|s| (k.clone(), s.to_string()))).collect();
    let missing: Vec<String> = mints.iter().filter(|m| !px.contains_key(*m) || !sym.contains_key(*m)).cloned().collect();
    if !missing.is_empty() {
        let (jp, ji) = futures::join!(crate::solana::prices(http, &missing), crate::solana::token_info(http, &missing));
        for (k, v) in jp {
            px.entry(k).or_insert(v);
        }
        for (k, v) in ji {
            if let Some(s) = v["symbol"].as_str() {
                sym.entry(k).or_insert_with(|| s.to_string());
            }
        }
    }
    for (k, v) in sym.iter_mut() {
        if k == SOL_MINT || v == "WSOL" {
            *v = "SOL".into();
        }
    }
    (sym, px)
}

pub(crate) fn short(m: &str) -> String {
    format!("{}..{}", &m[..4.min(m.len())], &m[m.len().saturating_sub(4)..])
}

// ---- pool_price ----

pub async fn pool_price(http: &reqwest::Client, id: &str) -> Result<Value, String> {
    let p = read_pool(http, id).await?;
    let sym = symbols(http, &p.mint).await;
    let s = |i: usize| sym.get(&p.mint[i]).cloned().unwrap_or_else(|| short(&p.mint[i]));
    let price = p.price();
    Ok(json!({
        "chain": "Solana", "chainId": "solana", "pool": id, "dex": dex_name(p.kind), "pair": format!("{}-{}", s(0), s(1)),
        "token0": { "address": p.mint[0], "symbol": s(0), "decimals": p.dec[0] }, "token1": { "address": p.mint[1], "symbol": s(1), "decimals": p.dec[1] },
        "price1Per0": price, "price0Per1": if price > 0.0 { 1.0 / price } else { 0.0 }, "tick": p.tick, "tickSpacing": p.spacing,
        "source": "Read from the pool account on Solana just now.",
    }))
}

// ---- building the deposit ----

/// The range a tool call asks for: rangePct each way (default 5, null = full range) or minPrice/maxPrice as token1 per
/// token0. Returns (tickLower, tickUpper, rangePct, custom prices).
#[allow(clippy::type_complexity)]
fn range_of(a: &Map<String, Value>, p: &Pool) -> Result<(i32, i32, Option<f64>, Option<(f64, f64)>), String> {
    let pct = match a.get("rangePct") {
        Some(Value::Null) => None,
        // 0 also means full range: some clients cannot send null.
        Some(v) if v.as_f64() == Some(0.0) => None,
        Some(v) => Some(v.as_f64().unwrap_or(5.0).clamp(0.1, 500.0)),
        None => Some(5.0),
    };
    let num = |k: &str| a.get(k).and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|x| x.parse().ok()))).filter(|x: &f64| x.is_finite());
    let custom = match (num("minPrice"), num("maxPrice")) {
        (Some(lo), Some(hi)) if lo > 0.0 && hi > lo => Some((lo, hi)),
        (None, None) => None,
        _ => return Err("give both minPrice and maxPrice (minPrice above zero and below maxPrice), or neither".into()),
    };
    let (tl, tu) = match custom {
        Some((lo, hi)) => {
            let k = 10f64.powi(p.dec[1] as i32 - p.dec[0] as i32);
            let ln = 1.0001f64.ln();
            let lower = usable(((lo * k).ln() / ln + 1e-3).floor() as i32, p.spacing).max(usable(MIN_TICK, p.spacing));
            let mut upper = usable(((hi * k).ln() / ln - 1e-3).ceil() as i32, p.spacing).min(usable(MAX_TICK, p.spacing));
            if upper <= lower {
                upper = lower + p.spacing;
            }
            (lower, upper)
        }
        None => range_ticks(p.tick, p.spacing, pct),
    };
    let (tl, tu) = crate::builders::shape_range(a, p.tick, p.spacing, tl, tu)?;
    Ok((tl, tu, pct, custom))
}


/// A wallet's balance (raw) of a mint: native SOL for the SOL mint, else the token account.
pub(crate) async fn balance(http: &reqwest::Client, wallet: &str, mint: &str, prog: &str) -> f64 {
    if mint == SOL_MINT {
        return rpc(http, "getBalance", json!([wallet])).await.ok().and_then(|v| v["value"].as_u64()).unwrap_or(0) as f64;
    }
    let acct = ata(wallet, mint, prog);
    rpc(http, "getTokenAccountBalance", json!([acct])).await.ok().and_then(|v| v["value"]["amount"].as_str().and_then(|a| a.parse::<f64>().ok())).unwrap_or(0.0)
}

fn i32le(x: i32) -> [u8; 4] {
    x.to_le_bytes()
}

/// `build_add_liquidity` for a Solana pool. `a` holds the tool's arguments; `listed` is the pair as BTB's pool list shows it.
pub async fn build_add(http: &reqwest::Client, a: &Map<String, Value>, pool_id: &str, listed: &str) -> Result<Value, String> {
    let s = |k: &str| a.get(k).and_then(|v| v.as_str()).map(|x| x.trim().to_string());
    let wallet = s("wallet").filter(|w| crate::solana::is_address(w)).ok_or("wallet must be a Solana address for a Solana pool")?;
    let token_arg = s("token").ok_or("token is required: which of the pool's two tokens the amount is in")?;
    let amount_arg = s("amount").ok_or("amount is required")?;
    let amount: f64 = amount_arg.parse().ok().filter(|x: &f64| x.is_finite() && *x > 0.0).ok_or("amount must be a plain number above zero, e.g. \"100\" or \"0.5\"")?;
    let p = read_pool(http, pool_id).await?;
    let (sym, bals, blockhash, rent_byte) = futures::join!(
        symbols(http, &p.mint),
        futures::future::join(balance(http, &wallet, &p.mint[0], &p.prog[0]), balance(http, &wallet, &p.mint[1], &p.prog[1])),
        crate::solana::latest_blockhash(http),
        rent_per_byte(http),
    );
    let (bal0, bal1) = bals;
    let names: Vec<String> = listed.split('-').map(|x| x.trim().to_string()).collect();
    let symbol = |i: usize| sym.get(&p.mint[i]).cloned().or_else(|| names.get(i).cloned()).unwrap_or_else(|| short(&p.mint[i]));
    let (s0, s1) = (symbol(0), symbol(1));
    let want = token_arg.to_lowercase();
    let is = |i: usize, sy: &str| want == p.mint[i].to_lowercase() || want == sy.to_lowercase() || names.get(i).is_some_and(|n| n.to_lowercase() == want) || (want == "wsol" && p.mint[i] == SOL_MINT);
    let side = if is(0, &s0) { 0 } else if is(1, &s1) { 1 } else { return Err(format!("token must be {s0} ({}) or {s1} ({}).", p.mint[0], p.mint[1])) };

    let (tl, tu, pct, custom) = range_of(a, &p)?;
    let (sp, sa, sb) = (p.sqrt as f64 / 2f64.powi(64), sqrt_at(tl), sqrt_at(tu));
    let raw_in = amount * 10f64.powi(p.dec[side] as i32);
    let l = liquidity_for(side, raw_in, sp, sa, sb).ok_or("The range is entirely on the other side of the price: deposit the other token instead.")?;
    let (need0, need1) = amounts(l, sp, sa, sb);
    let bps = a.get("slippageBps").and_then(|v| v.as_u64()).map(|b| b.clamp(1, 3000)).unwrap_or(100) as f64;
    let max0 = (need0 * (1.0 + bps / 10_000.0)).ceil() + 1.0;
    let max1 = (need1 * (1.0 + bps / 10_000.0)).ceil() + 1.0;
    let (max0, max1) = (if need0 > 0.0 { max0 } else { 0.0 }, if need1 > 0.0 { max1 } else { 0.0 });

    let pool_key = key(&p.id);
    // The wallet's token accounts.
    let user: [String; 2] = [ata(&wallet, &p.mint[0], &p.prog[0]), ata(&wallet, &p.mint[1], &p.prog[1])];
    let start_l = array_start(p.kind, tl as i64, p.spacing as i64) as i32;
    let start_u = array_start(p.kind, tu as i64, p.spacing as i64) as i32;
    let arr_l = array_address(p.kind, &p.id, start_l as i64).ok_or("bad pool address")?;
    let arr_u = array_address(p.kind, &p.id, start_u as i64).ok_or("bad pool address")?;
    let bitmap = pda(&[b"pool_tick_array_bitmap_extension", &pool_key], RAYDIUM);
    // One read for everything that may or may not exist yet: the wallet's token accounts, both tick arrays, Raydium's bitmap.
    let pre = accounts(http, &[user[0].clone(), user[1].clone(), arr_l.clone(), arr_u.clone(), bitmap.clone()]).await;
    let exists = |i: usize| pre.get(i).cloned().flatten().is_some();
    // SOL also pays the fee and the rent of the new accounts, so exactly that much stays out of the deposit.
    let missing = |i: usize, sol: bool| (p.mint[i] == SOL_MINT) == sol && !exists(i);
    let cost = open_cost(p.kind, rent_byte, (0..2).filter(|i| missing(*i, false)).count(), (0..2).any(|i| missing(i, true)), (2..if arr_u == arr_l { 3 } else { 4 }).filter(|j| !exists(*j)).count());
    let spendable = |i: usize, b: f64| if p.mint[i] == SOL_MINT { (b - cost.total() as f64).max(0.0) } else { b };
    // The amount typed is exact: its cap stops at what the wallet can spend, so Max works. Only the other side needs the margin.
    let (max0, max1) = {
        let fit = |i: usize, need: f64, max: f64, bal: f64| if i == side && need <= spendable(i, bal) { max.min(spendable(i, bal)).max(need) } else { max };
        (fit(0, need0, max0, bal0), fit(1, need1, max1, bal1))
    };
    let short_of: Vec<String> = [(spendable(0, bal0) < max0).then(|| s0.clone()), (spendable(1, bal1) < max1).then(|| s1.clone())].into_iter().flatten().collect();

    // The position NFT's key. With positionMint the caller made it and signs after the wallet (Phantom flags a
    // transaction another key signed first); otherwise it is made here, used once to sign, and never stored.
    let given = s("positionMint").filter(|k| crate::solana::is_address(k));
    let nft_key = if given.is_some() {
        None
    } else {
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed).map_err(|e| e.to_string())?;
        Some(ed25519_dalek::SigningKey::from_bytes(&seed))
    };
    let nft = match (&given, &nft_key) {
        (Some(k), _) => k.clone(),
        (None, Some(k)) => bs58::encode(k.verifying_key().to_bytes()).into_string(),
        (None, None) => unreachable!(),
    };
    let nft_account = ata(&wallet, &nft, TOKEN_2022);

    let mut ixs: Vec<Ix> = Vec::new();
    let mut cu = vec![2u8];
    cu.extend_from_slice(&600_000u32.to_le_bytes());
    ixs.push(Ix { program: COMPUTE_BUDGET.into(), accounts: vec![], data: cu });
    let mut price = vec![3u8];
    price.extend_from_slice(&50_000u64.to_le_bytes());
    ixs.push(Ix { program: COMPUTE_BUDGET.into(), accounts: vec![], data: price });

    // SOL is wrapped into a temporary wrapped-SOL account and unwrapped after.
    let mut unwrap = None;
    for i in 0..2 {
        let lamports = if i == 0 { max0 } else { max1 } as u64;
        if p.mint[i] != SOL_MINT || lamports == 0 {
            continue;
        }
        let existed = exists(i);
        ixs.push(Ix { program: ATA_PROGRAM.into(), accounts: vec![m(&wallet, true, true), m(&user[i], false, true), m(&wallet, false, false), m(SOL_MINT, false, false), m(SYSTEM_PROGRAM, false, false), m(TOKEN_PROGRAM, false, false)], data: vec![1] });
        {
            let mut d = 2u32.to_le_bytes().to_vec();
            d.extend_from_slice(&lamports.to_le_bytes());
            ixs.push(Ix { program: SYSTEM_PROGRAM.into(), accounts: vec![m(&wallet, true, true), m(&user[i], false, true)], data: d });
            ixs.push(Ix { program: TOKEN_PROGRAM.into(), accounts: vec![m(&user[i], false, true)], data: vec![17] });
        }
        if !existed {
            unwrap = Some(user[i].clone());
        }
    }

    // The pool program touches both token accounts even when one side deposits nothing, so any that is missing is
    // created first (idempotent; a wrapped-SOL one made only for this is closed again at the end).
    for i in 0..2 {
        let wrapped = p.mint[i] == SOL_MINT && (if i == 0 { max0 } else { max1 }) > 0.0;
        if exists(i) || wrapped {
            continue;
        }
        ixs.push(Ix { program: ATA_PROGRAM.into(), accounts: vec![m(&wallet, true, true), m(&user[i], false, true), m(&wallet, false, false), m(&p.mint[i], false, false), m(SYSTEM_PROGRAM, false, false), m(&p.prog[i], false, false)], data: vec![1] });
        if p.mint[i] == SOL_MINT {
            unwrap = Some(user[i].clone());
        }
    }

    let liq = l as u128;
    let mut new_arrays = 0;
    match p.kind {
        Kind::Orca => {
            // Tick arrays must exist before a position can use them: create any that are missing (rent paid by the wallet).
            for (j, (start, addr)) in [(start_l, &arr_l), (start_u, &arr_u)].into_iter().enumerate() {
                if !exists(2 + j) && (j == 0 || arr_u != arr_l) {
                    let mut d = disc("initialize_tick_array");
                    d.extend_from_slice(&i32le(start));
                    ixs.push(Ix { program: ORCA.into(), accounts: vec![m(&p.id, false, false), m(&wallet, true, true), m(addr, false, true), m(SYSTEM_PROGRAM, false, false)], data: d });
                    new_arrays += 1;
                }
            }
            let position = pda(&[b"position", &key(&nft)], ORCA);
            let mut d = disc("open_position_with_token_extensions");
            d.extend_from_slice(&i32le(tl));
            d.extend_from_slice(&i32le(tu));
            d.push(0);
            ixs.push(Ix {
                program: ORCA.into(),
                accounts: vec![
                    m(&wallet, true, true), m(&wallet, false, false), m(&position, false, true), m(&nft, true, true), m(&nft_account, false, true),
                    m(&p.id, false, false), m(TOKEN_2022, false, false), m(SYSTEM_PROGRAM, false, false), m(ATA_PROGRAM, false, false), m(ORCA_META_AUTH, false, false),
                ],
                data: d,
            });
            let mut d = disc("increase_liquidity_v2");
            d.extend_from_slice(&liq.to_le_bytes());
            d.extend_from_slice(&(max0 as u64).to_le_bytes());
            d.extend_from_slice(&(max1 as u64).to_le_bytes());
            d.push(0);
            ixs.push(Ix {
                program: ORCA.into(),
                accounts: vec![
                    m(&p.id, false, true), m(&p.prog[0], false, false), m(&p.prog[1], false, false), m(MEMO, false, false),
                    m(&wallet, true, false), m(&position, false, true), m(&nft_account, false, false), m(&p.mint[0], false, false), m(&p.mint[1], false, false),
                    m(&user[0], false, true), m(&user[1], false, true), m(&p.vault[0], false, true), m(&p.vault[1], false, true), m(&arr_l, false, true), m(&arr_u, false, true),
                ],
                data: d,
            });
        }
        Kind::Raydium => {
            let personal = pda(&[b"position", &key(&nft)], RAYDIUM);
            let protocol = pda(&[b"position", &pool_key, &tl.to_be_bytes(), &tu.to_be_bytes()], RAYDIUM);
            new_arrays = (2..if arr_u == arr_l { 3 } else { 4 }).filter(|j| !exists(*j)).count();
            let mut d = disc("open_position_with_token22_nft");
            d.extend_from_slice(&i32le(tl));
            d.extend_from_slice(&i32le(tu));
            d.extend_from_slice(&i32le(start_l));
            d.extend_from_slice(&i32le(start_u));
            d.extend_from_slice(&liq.to_le_bytes());
            d.extend_from_slice(&(max0 as u64).to_le_bytes());
            d.extend_from_slice(&(max1 as u64).to_le_bytes());
            d.push(0);
            d.push(0);
            let mut accts = vec![
                m(&wallet, true, true), m(&wallet, false, false), m(&nft, true, true), m(&nft_account, false, true), m(&p.id, false, true), m(&protocol, false, true),
                m(&arr_l, false, true), m(&arr_u, false, true), m(&personal, false, true), m(&user[0], false, true), m(&user[1], false, true),
                m(&p.vault[0], false, true), m(&p.vault[1], false, true), m(RENT_SYSVAR, false, false), m(SYSTEM_PROGRAM, false, false), m(TOKEN_PROGRAM, false, false),
                m(ATA_PROGRAM, false, false), m(TOKEN_2022, false, false), m(&p.mint[0], false, false), m(&p.mint[1], false, false),
            ];
            if exists(4) {
                accts.push(m(&bitmap, false, true));
            }
            ixs.push(Ix { program: RAYDIUM.into(), accounts: accts, data: d });
        }
    }
    if let Some(w) = &unwrap {
        ixs.push(Ix { program: TOKEN_PROGRAM.into(), accounts: vec![m(w, false, true), m(&wallet, false, true), m(&wallet, true, false)], data: vec![9] });
    }

    let blockhash = blockhash?;
    let (msg, signers) = crate::solana::v0_message(&wallet, &ixs, &blockhash, None);
    use ed25519_dalek::Signer;
    let sigs: Vec<(String, [u8; 64])> = nft_key.iter().map(|k| (nft.clone(), k.sign(&msg).to_bytes())).collect();
    let tx = crate::solana::with_signatures(&msg, &signers, &sigs);
    let sim = if short_of.is_empty() { crate::solana::simulate(http, &tx).await } else { json!({ "status": "skipped", "reason": format!("The wallet does not hold enough {}. Swap for it first (build_swap with chain solana).", short_of.join(" and ")) }) };

    let sol = |x: u64| format!("{:.4}", (x as f64 / 1e5).ceil() / 1e4);
    let human = |raw: f64, i: usize| fmt_amt(raw, p.dec[i]);
    let k = 10f64.powi(p.dec[0] as i32 - p.dec[1] as i32);
    let full = pct.is_none() && custom.is_none();
    let range_label = crate::builders::range_words(a, pct, custom.is_some());
    let mut deposit = Map::new();
    deposit.insert(s0.clone(), json!({ "address": p.mint[0], "amount": human(need0, 0), "max": human(max0, 0), "walletBalance": human(bal0, 0) }));
    deposit.insert(s1.clone(), json!({ "address": p.mint[1], "amount": human(need1, 1), "max": human(max1, 1), "walletBalance": human(bal1, 1) }));
    let pair = format!("{s0}-{s1}");
    let mut steps = vec![];
    if new_arrays > 0 {
        steps.push(format!("Create {new_arrays} tick array account{} for this range (rent paid once; Raydium and Orca keep it for the pool)", if new_arrays == 1 { "" } else { "s" }));
    }
    if (0..2).any(|i| p.mint[i] == SOL_MINT && [max0, max1][i] > 0.0) {
        steps.push("Wrap the SOL for the deposit".into());
    }
    let parts: Vec<String> = [(need0, 0, &s0), (need1, 1, &s1)].iter().filter(|(n, _, _)| *n > 0.0).map(|(n, i, sy)| format!("{} {sy}", human(*n, *i))).collect();
    steps.push(format!("Open the {pair} position on {} ({range_label}) and deposit {}", dex_name(p.kind), parts.join(" and ")));
    if unwrap.is_some() {
        steps.push("Unwrap any SOL left over".into());
    }
    let mut r = json!({
        "pool": format!("solana:{}", p.id), "poolAddress": p.id, "pair": pair, "dex": dex_name(p.kind), "chain": "Solana", "chainId": "solana", "wallet": wallet,
        "deposit": deposit,
        "range": { "rangePct": pct, "tickLower": tl, "tickUpper": tu, "currentTick": p.tick, "tickSpacing": p.spacing, "inRangeNow": p.tick >= tl && p.tick < tu,
            "priceLow": if full { Value::Null } else { sig(sqrt_at(tl).powi(2) * k) }, "priceHigh": if full { Value::Null } else { sig(sqrt_at(tu).powi(2) * k) }, "priceNow": sig(p.price()), "unit": format!("{s1} per {s0}") },
        "slippageBps": bps, "missingTokens": short_of, "solToOpen": { "sol": cost.total() as f64 / 1e9, "backOnCloseSol": cost.position as f64 / 1e9, "newPriceRangeSol": cost.arrays as f64 / 1e9 }, "positionNft": nft, "steps": steps, "simulation": sim,
        "transaction": { "encoding": "base64", "format": "v0", "signer": wallet, "data": tx, "recentBlockhash": blockhash, "signedBy": if given.is_some() { json!([]) } else { json!([nft]) },
            "stillToSign": if given.is_some() { json!([wallet, nft]) } else { json!([wallet]) },
            "expires": "About 60 to 90 seconds after it was built: sign and send right away, or build again." },
        "afterwards": "The position NFT goes to the wallet. wallet_positions shows it with its fees.",
        "notes": [
            "One transaction. The position NFT's key was made here and used once to sign it; it is not kept.",
            format!("Opening takes about {} SOL beyond the deposit. {} SOL of it is rent for the position's accounts and comes back when it is closed.{}", sol(cost.total()), sol(cost.position), if cost.arrays > 0 { format!(" {} SOL opens a new price range in the pool and does not come back.", sol(cost.arrays)) } else { String::new() }),
            "Concentrated ranges earn more but leave the range when price moves; impermanent loss applies to non-stable pairs.",
            "Nothing was signed or sent. Not financial advice.",
        ],
    });
    crate::builders::describe_range(a, &mut r["range"], custom.is_some(), p.price(), format!("{s1} per {s0}"));
    if !short_of.is_empty() {
        let mut r = r;
        r["signLinkWithheld"] = json!(format!("Wallet does not hold enough {}. Swap for it first, then build again to get a sign link.", short_of.join(" and ")));
        if let Some(o) = r.as_object_mut() {
            o.remove("transaction");
        }
        return Ok(r);
    }
    let mut args = a.clone();
    args.insert("pool".into(), json!(format!("solana:{}", p.id)));
    Ok(crate::signlink::with_solana_sign_link(r, &format!("Add liquidity to {pair}"), &wallet, &format!("Open the {pair} position"), "build_add_liquidity", Value::Object(args)))
}

// ---- zap: any token into a position ----

fn amount_str(x: f64, dec: u32) -> String {
    let dp = dec.min(9) as usize;
    let s = format!("{:.*}", dp, (x * 10f64.powi(dp as i32)).floor() / 10f64.powi(dp as i32));
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}

/// A sign link that turns `amount` of any token into a position: Jupiter swaps into the pool's two tokens in the share
/// the range needs at live prices, then the deposit. Each step is built fresh when signed, after the one before it
/// confirmed, so the deposit uses what the swaps really returned (a small margin is left for price impact).
pub async fn zap_link(http: &reqwest::Client, a: &Map<String, Value>, pool_id: &str, from: &str, amount: f64) -> Result<Value, String> {
    let wallet = a.get("wallet").and_then(|v| v.as_str()).filter(|w| crate::solana::is_address(w)).ok_or("Connect a Solana wallet first.")?.to_string();
    if !(amount.is_finite() && amount > 0.0) {
        return Err("Enter an amount.".into());
    }
    // What a deposit of any size takes of each token in this range now, in whole tokens.
    let (pmint, pdec, mix, dex) = match crate::meteora::read_pool(http, pool_id).await {
        Ok(p) => (p.mint.clone(), p.dec, crate::meteora::mix(a, &p)?, "Meteora"),
        Err(_) => {
            let p = read_pool(http, pool_id).await?;
            let (tl, tu, _, _) = range_of(a, &p)?;
            let (r0, r1) = amounts(1e12, p.sqrt as f64 / 2f64.powi(64), sqrt_at(tl), sqrt_at(tu));
            (p.mint.clone(), p.dec, [r0 / 10f64.powi(p.dec[0] as i32), r1 / 10f64.powi(p.dec[1] as i32)], dex_name(p.kind))
        }
    };
    let mut mints = vec![pmint[0].clone(), pmint[1].clone()];
    if !mints.contains(&from.to_string()) {
        mints.push(from.to_string());
    }
    let (sym, px) = symbols_prices(http, &mints).await;
    let price = |m: &str| px.get(m).copied().filter(|x| *x > 0.0);
    let (p0, p1, pf) = (price(&pmint[0]).ok_or("No price for the pool's first token.")?, price(&pmint[1]).ok_or("No price for the pool's second token.")?, price(from).ok_or("No price for the token to zap from.")?);
    // The value share of token0 it needs.
    let (v0, v1) = (mix[0] * p0, mix[1] * p1);
    let share0 = if v0 + v1 > 0.0 { v0 / (v0 + v1) } else { 0.5 };
    let s = |m: &str| sym.get(m).cloned().unwrap_or_else(|| short(m));
    let from_dec = if from == pmint[0] { pdec[0] } else if from == pmint[1] { pdec[1] } else {
        accounts(http, &[from.to_string()]).await.first().cloned().flatten().and_then(|(_, d)| d.get(44).copied()).unwrap_or(6) as u32
    };
    let mut steps = Vec::new();
    let swap_step = |to: &str, amt: f64| json!({
        "label": format!("Swap {} {} for {} (Jupiter)", amount_str(amt, from_dec), s(from), s(to)), "to": "", "data": "", "value": "0",
        "solana": { "tool": "build_swap", "args": { "chain": "solana", "tokenIn": from, "tokenOut": to, "amount": amount_str(amt, from_dec), "wallet": wallet } },
    });
    // What each side ends up with (in whole tokens), before the margin.
    let mut have = [0.0f64; 2];
    for i in 0..2 {
        let part = if i == 0 { share0 } else { 1.0 - share0 };
        let amt = amount * part;
        if amt * pf < 0.01 {
            continue;
        }
        if from == pmint[i] {
            have[i] = amt;
        } else {
            steps.push(swap_step(&pmint[i], amt));
            have[i] = amt * pf / [p0, p1][i];
        }
    }
    // Deposit on the side that is used, sized under what will be there so the other side always fits.
    let side = if have[0] * p0 >= have[1] * p1 && share0 > 0.0 { 0 } else { 1 };
    let dep = have[side] * 0.97;
    if dep <= 0.0 {
        return Err("That amount is too small to zap.".into());
    }
    let mut dargs = a.clone();
    dargs.insert("pool".into(), json!(format!("solana:{pool_id}")));
    dargs.insert("token".into(), json!(pmint[side]));
    dargs.insert("amount".into(), json!(amount_str(dep, pdec[side])));
    dargs.remove("from");
    let pair = format!("{}-{}", s(&pmint[0]), s(&pmint[1]));
    steps.push(json!({ "label": format!("Open the {pair} position on {} with what the swaps returned", dex), "to": "", "data": "", "value": "0", "solana": { "tool": "build_add_liquidity", "args": Value::Object(dargs) } }));
    let (link, _) = crate::signlink::seal_solana(&format!("Zap {} {} into {pair}", amount_str(amount, from_dec), s(from)), &wallet, steps.clone()).ok_or("No sign link could be made on this server.")?;
    Ok(json!({ "signLink": link, "steps": steps.iter().map(|x| x["label"].clone()).collect::<Vec<_>>(), "share0": share0 }))
}

// ---- reading a wallet's positions ----

/// One position as both programs keep it.
pub(crate) struct Pos {
    pub kind: Kind,
    pub nft: String,
    pool: String,
    pub lower: i32,
    pub upper: i32,
    pub liquidity: u128,
    checkpoint: [u128; 2],
    owed: [u64; 2],
}

fn decode_position(kind: Kind, nft: &str, d: &[u8]) -> Option<Pos> {
    Some(match kind {
        Kind::Orca => Pos {
            kind, nft: nft.into(), pool: pk(d, 8)?, liquidity: u128_at(d, 72)?, lower: i32_at(d, 88)?, upper: i32_at(d, 92)?,
            checkpoint: [u128_at(d, 96)?, u128_at(d, 120)?], owed: [u64_at(d, 112)?, u64_at(d, 136)?],
        },
        Kind::Raydium => Pos {
            kind, nft: nft.into(), pool: pk(d, 41)?, lower: i32_at(d, 73)?, upper: i32_at(d, 77)?, liquidity: u128_at(d, 81)?,
            checkpoint: [u128_at(d, 97)?, u128_at(d, 113)?], owed: [u64_at(d, 129)?, u64_at(d, 137)?],
        },
    })
}

/// Fees earned since the position's last update: liquidity times the growth inside its range since then (Q64.64).
fn pending(liq: u128, inside: u128, checkpoint: u128) -> f64 {
    let d = inside.wrapping_sub(checkpoint);
    let v: U256 = (U256::from(liq) * U256::from(d)) >> 64usize;
    let x: u128 = v.try_into().unwrap_or(u128::MAX);
    x as f64
}

/// The NFTs a wallet holds (amount 1, no decimals), in both token programs.
async fn nfts(http: &reqwest::Client, wallet: &str) -> Result<Vec<String>, String> {
    let (a, b) = futures::join!(
        rpc(http, "getTokenAccountsByOwner", json!([wallet, { "programId": TOKEN_PROGRAM }, { "encoding": "jsonParsed" }])),
        rpc(http, "getTokenAccountsByOwner", json!([wallet, { "programId": TOKEN_2022 }, { "encoding": "jsonParsed" }])),
    );
    let (a, b) = (a?, b?);
    let mut out = Vec::new();
    for acct in a["value"].as_array().into_iter().flatten().chain(b["value"].as_array().into_iter().flatten()) {
        let info = &acct["account"]["data"]["parsed"]["info"];
        if info["tokenAmount"]["amount"] == "1" && info["tokenAmount"]["decimals"] == 0 {
            if let Some(mint) = info["mint"].as_str() {
                out.push(mint.to_string());
            }
        }
    }
    out.truncate(300);
    Ok(out)
}

/// A position with its pool: what it holds and has earned (smallest units), the tokens' names, and its row.
pub struct Found {
    pub(crate) pos: Pos,
    pub(crate) pool: Pool,
    pub(crate) held: [f64; 2],
    pub(crate) fees: [f64; 2],
    pub(crate) sym: [String; 2],
    pub(crate) row: Value,
}

/// The Orca and Raydium positions among these NFTs, as rows shaped like the EVM `wallet_positions` rows.
async fn find_positions(http: &reqwest::Client, wallet: &str, mints: &[String]) -> Result<Vec<Found>, String> {
    if mints.is_empty() {
        return Ok(vec![]);
    }
    let keys: Vec<String> = mints.iter().flat_map(|mi| [pda(&[b"position", &key(mi)], ORCA), pda(&[b"position", &key(mi)], RAYDIUM)]).collect();
    let accts = crate::soltx::read(http, &keys).await?;
    let mut list: Vec<Pos> = Vec::new();
    for (i, a) in accts.into_iter().enumerate() {
        let Some((owner, d)) = a else { continue };
        if let Some(kind) = kind_of(&owner) {
            if let Some(p) = decode_position(kind, &mints[i / 2], &d) {
                list.push(p);
            }
        }
    }
    if list.is_empty() {
        return Ok(vec![]);
    }
    let mut ids: Vec<String> = list.iter().map(|p| p.pool.clone()).collect();
    ids.sort();
    ids.dedup();
    let pools = read_pools(http, &ids).await?;
    // The tick arrays holding each position's two edges, for the fee growth outside them.
    let mut arrays: Vec<String> = Vec::new();
    for p in &list {
        if let Some(pl) = pools.get(&p.pool) {
            for t in [p.lower, p.upper] {
                if let Some(addr) = array_address(p.kind, &p.pool, array_start(p.kind, t as i64, pl.spacing as i64)) {
                    if !arrays.contains(&addr) {
                        arrays.push(addr);
                    }
                }
            }
        }
    }
    let arr_data: HashMap<String, Vec<u8>> = arrays.iter().cloned().zip(crate::soltx::read(http, &arrays).await?).filter_map(|(k, a)| a.map(|(_, d)| (k, d))).collect();
    let mut all_mints: Vec<String> = pools.values().flat_map(|p| p.mint.clone()).collect();
    all_mints.sort();
    all_mints.dedup();
    let (sym, px) = symbols_prices(http, &all_mints).await;

    let mut rows: Vec<Found> = Vec::new();
    for p in list {
        let Some(pl) = pools.get(&p.pool) else { continue };
        let outside = |t: i32| -> Option<(u128, u128)> {
            let addr = array_address(p.kind, &p.pool, array_start(p.kind, t as i64, pl.spacing as i64))?;
            decode_ticks(p.kind, arr_data.get(&addr)?, pl.spacing as i64).get(&(t as i64)).copied()
        };
        let fees_raw: [f64; 2] = match (outside(p.lower), outside(p.upper)) {
            (Some(lo), Some(hi)) if p.liquidity > 0 => {
                let mut f = [0.0; 2];
                for i in 0..2 {
                    let (ol, ou) = if i == 0 { (lo.0, hi.0) } else { (lo.1, hi.1) };
                    let g = pl.growth[i];
                    let below = if pl.tick >= p.lower { ol } else { g.wrapping_sub(ol) };
                    let above = if pl.tick < p.upper { ou } else { g.wrapping_sub(ou) };
                    let inside = g.wrapping_sub(below).wrapping_sub(above);
                    f[i] = p.owed[i] as f64 + pending(p.liquidity, inside, p.checkpoint[i]);
                }
                f
            }
            _ => [p.owed[0] as f64, p.owed[1] as f64],
        };
        let (a0, a1) = amounts(p.liquidity as f64, pl.sqrt as f64 / 2f64.powi(64), sqrt_at(p.lower), sqrt_at(p.upper));
        let scale = |i: usize| 10f64.powi(pl.dec[i] as i32);
        let (h0, h1, f0, f1) = (a0 / scale(0), a1 / scale(1), fees_raw[0] / scale(0), fees_raw[1] / scale(1));
        let s = |i: usize| sym.get(&pl.mint[i]).cloned().unwrap_or_else(|| short(&pl.mint[i]));
        let (s0, s1) = (s(0), s(1));
        let price = |i: usize| px.get(&pl.mint[i]).copied();
        let (vu, fu) = match (price(0), price(1)) {
            (Some(x), Some(y)) => (Some(h0 * x + h1 * y), Some(f0 * x + f1 * y)),
            _ => (None, None),
        };
        let k = 10f64.powi(pl.dec[0] as i32 - pl.dec[1] as i32);
        let full = p.lower <= MIN_TICK + pl.spacing && p.upper >= MAX_TICK - pl.spacing;
        let unit = format!("{s1} per {s0}");
        let mut amts = Map::new();
        amts.insert(s0.clone(), sig(h0));
        amts.insert(s1.clone(), sig(h1));
        let mut fees = Map::new();
        fees.insert(s0.clone(), sig(f0));
        fees.insert(s1.clone(), sig(f1));
        let row = json!({
            "chain": "Solana", "chainId": "solana", "dex": dex_name(p.kind), "pair": format!("{s0}-{s1}"), "pool": format!("solana:{}", p.pool),
            "feePct": pl.fee_ppm.map(|f| f as f64 / 10_000.0), "tokenId": p.nft, "positionManager": program(p.kind), "heldBy": "wallet", "owner": wallet,
            "inRange": p.liquidity > 0 && pl.tick >= p.lower && pl.tick < p.upper,
            "price": crate::positions::price_json(pl.price(), (!full).then(|| (sqrt_at(p.lower).powi(2) * k, sqrt_at(p.upper).powi(2) * k)), None, unit),
            "amounts": amts, "uncollectedFees": fees,
            "valueUsd": vu.map(|v| (v * 100.0).round() / 100.0), "uncollectedFeesUsd": fu.map(|v| (v * 100.0).round() / 100.0),
            "closed": p.liquidity == 0,
        });
        rows.push(Found { held: [a0, a1], fees: fees_raw, sym: [s0, s1], pool: pl.clone(), pos: p, row });
    }
    Ok(rows)
}

/// The Orca and Raydium positions among a wallet's NFTs, largest first.
async fn positions(http: &reqwest::Client, wallet: &str, mints: &[String]) -> Result<Vec<Value>, String> {
    let mut rows: Vec<Value> = find_positions(http, wallet, mints).await?.into_iter().map(|f| f.row).collect();
    // Dust (left over from ranges long gone) is not worth a row; unpriced ones stay so nothing real is hidden.
    rows.retain(|r| r["valueUsd"].is_null() || r["valueUsd"].as_f64().unwrap_or(0.0) + r["uncollectedFeesUsd"].as_f64().unwrap_or(0.0) >= 0.01);
    rows.sort_by(|x, y| y["valueUsd"].as_f64().unwrap_or(-1.0).total_cmp(&x["valueUsd"].as_f64().unwrap_or(-1.0)));
    Ok(rows)
}

/// Every position BTB reads on Solana: Orca, Raydium and Meteora, largest first. An error only when none of them answers.
pub async fn all_positions(http: &reqwest::Client, wallet: &str) -> Result<(Vec<Value>, Vec<String>), String> {
    let nft = async {
        match nfts(http, wallet).await {
            Ok(l) => futures::join!(positions(http, wallet, &l), crate::damm::positions(http, wallet, &l)),
            Err(e) => (Err(e.clone()), Err(e)),
        }
    };
    let ((a, c), b) = futures::join!(nft, crate::meteora::positions(http, wallet));
    let mut missed = Vec::new();
    if c.is_err() { missed.push("Meteora DAMM v2".to_string()); }
    if a.is_err() { missed.push("Orca and Raydium".to_string()); }
    if b.is_err() { missed.push("Meteora DLMM".to_string()); }
    if let (Err(e), Err(_)) = (&a, &b) {
        return Err(e.clone());
    }
    let (b, more) = b.unwrap_or_default();
    if more > 0 { missed.push(format!("{more} more Meteora positions")); }
    let mut rows: Vec<Value> = a.unwrap_or_default().into_iter().chain(b).chain(c.unwrap_or_default()).collect();
    rows.sort_by(|x, y| y["valueUsd"].as_f64().unwrap_or(-1.0).total_cmp(&x["valueUsd"].as_f64().unwrap_or(-1.0)));
    Ok((rows, missed))
}

/// Which exchange a position is on: its own address (Meteora's price bins), or its NFT.
async fn where_is(http: &reqwest::Client, id: &str) -> Result<&'static str, String> {
    let keys = [id.to_string(), pda(&[b"position", &key(id)], ORCA), pda(&[b"position", &key(id)], RAYDIUM), pda(&[b"position", &key(id)], crate::damm::DAMM)];
    let l = crate::soltx::read(http, &keys).await?;
    let is = |i: usize, p: &str| l[i].as_ref().is_some_and(|x| x.0 == p);
    Ok(if is(1, ORCA) || is(2, RAYDIUM) { "range" } else if is(3, crate::damm::DAMM) { "damm" } else { "bins" })
}

async fn one(http: &reqwest::Client, wallet: &str, id: &str) -> Result<Found, String> {
    find_positions(http, wallet, &[id.to_string()]).await?.into_iter().next().ok_or("Could not read this position's pool right now. Try again in a moment.".into())
}

/// One position with what can be done with it.
pub async fn details(http: &reqwest::Client, wallet: &str, id: &str) -> Result<Value, String> {
    match where_is(http, id).await? {
        "bins" => crate::meteora::details(http, wallet, id).await,
        "damm" => crate::damm::details(http, wallet, id).await,
        _ => {
            let (f, own) = futures::join!(one(http, wallet, id), crate::solpos::nft_account(http, wallet, id));
            let f = f?;
            let mut v = f.row.clone();
            match own {
                Ok(_) => v["actions"] = json!(crate::solpos::actions(f.pos.liquidity, f.fees)),
                Err(e) if e.contains("locked") => { v["actions"] = json!([]); v["warnings"] = json!([e]); }
                Err(e) => return Err(e),
            }
            v["note"] = json!("Read live from Solana. Build an action with build_manage_position.");
            Ok(v)
        }
    }
}

/// One action on a position.
pub async fn manage(http: &reqwest::Client, a: &Map<String, Value>, wallet: &str, id: &str, action: &str, pct: f64) -> Result<Value, String> {
    match where_is(http, id).await? {
        "bins" => crate::meteora::manage(http, a, wallet, id, action, pct).await,
        "damm" => crate::damm::manage(http, a, wallet, id, action, pct).await,
        _ => crate::solpos::manage(http, a, wallet, one(http, wallet, id).await?, action, pct).await,
    }
}

/// `wallet_positions` for a Solana wallet.
pub async fn positions_tool(http: &reqwest::Client, wallet: &str) -> Result<Value, String> {
    let (rows, missed) = all_positions(http, wallet).await?;
    let n = rows.len();
    let priced: Vec<&Value> = rows.iter().filter(|r| r["valueUsd"].is_number()).collect();
    let value: f64 = priced.iter().filter_map(|r| r["valueUsd"].as_f64()).sum();
    let fees: f64 = priced.iter().filter_map(|r| r["uncollectedFeesUsd"].as_f64()).sum();
    Ok(json!({
        "address": wallet, "chain": "Solana",
        "totals": { "positions": n, "inRange": rows.iter().filter(|r| r["inRange"] == true).count(), "outOfRange": crate::positions::idle(&rows).0, "outOfRangeUsd": crate::positions::idle(&rows).1, "valueUsd": (value * 100.0).round() / 100.0, "uncollectedFeesUsd": (fees * 100.0).round() / 100.0, "unpriced": n - priced.len() },
        "positions": rows, "notRead": missed,
        "sources": ["On-chain reads of the wallet's positions on Orca Whirlpools, Raydium CLMM, Meteora DLMM and Meteora DAMM v2. Fees not yet collected come from the pools' own counters."],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The numbers of the dry runs of 2026-12-26, at 2,575 lamports of rent a byte.
    #[test]
    fn opening_costs_what_the_chain_takes() {
        let c = open_cost(Kind::Orca, 2_575, 0, true, 0);
        assert!(c.position >= 885_800 + 849_750 + 767_350 + 3_067_480 && c.position < 5_600_000, "{}", c.position);
        assert!(c.total() < 7_491_640 - 1_000_000, "0.001 SOL fits into a wallet with 0.00749 SOL: {}", c.total());
        assert_eq!(open_cost(Kind::Raydium, 2_575, 0, false, 0).position, 1_053_175 + 849_750 + 767_350);
        let new = open_cost(Kind::Orca, 2_575, 1, false, 1);
        assert!(new.arrays == 26_048_700 && new.tokens > 0 && new.total() > new.arrays + new.position);
    }

    /// Live: finds wallets holding positions in the busiest Orca and Raydium SOL-USDC pools and reads them.
    #[tokio::test]
    #[ignore]
    async fn live_positions() {
        let http = reqwest::Client::new();
        for (prog, pool, off, size) in [(ORCA, "Czfq3xZZDmsdGdUyrNLtRhGc47cXcZtLG4crryfu44zE", 8, 216), (RAYDIUM, "3ucNos4NbumPLZNWztqGHNFFgkHeRMBQAVemeeomsUxv", 41, 0)] {
            let mint_off = if prog == ORCA { 40 } else { 9 };
            let mut filters = vec![json!({ "memcmp": { "offset": off, "bytes": pool } })];
            if size > 0 {
                filters.push(json!({ "dataSize": size }));
            } else {
                filters.push(json!({ "dataSize": 281 }));
            }
            let r = rpc(&http, "getProgramAccounts", json!([prog, { "encoding": "base64", "filters": filters, "dataSlice": { "offset": mint_off, "length": 32 } }])).await;
            let list = match r { Ok(v) => v.as_array().cloned().unwrap_or_default(), Err(e) => { println!("{prog}: {e}"); continue } };
            println!("{} positions in {pool}", list.len());
            let mut seen = 0;
            for it in list.iter().rev().take(25) {
                let Some(d) = it["account"]["data"][0].as_str().and_then(b64) else { continue };
                let mint = bs58::encode(&d).into_string();
                let posacct = pda(&[b"position", &key(&mint)], prog);
                let sigs = match rpc(&http, "getSignaturesForAddress", json!([posacct, { "limit": 1 }])).await { Ok(v) => v, Err(e) => { println!("sigs: {e}"); continue } };
                let Some(sg) = sigs[0]["signature"].as_str() else { continue };
                let tx = match rpc(&http, "getTransaction", json!([sg, { "encoding": "json", "maxSupportedTransactionVersion": 0 }])).await { Ok(v) => v, Err(e) => { println!("tx: {e}"); continue } };
                let Some(owner) = tx["transaction"]["message"]["accountKeys"][0].as_str() else { continue };
                let n = nfts(&http, owner).await.map(|v| v.len());
                let rows = async { positions(&http, owner, &nfts(&http, owner).await?).await }.await;
                println!("mint {mint} owner {owner} nfts {n:?} rows {:?}", rows.as_ref().map(|r| r.len()));
                let rows = rows.unwrap_or_default();
                if rows.iter().any(|r| r["closed"] == false) {
                    println!("OWNER {owner}");
                    for r in rows.iter().take(3) {
                        println!("{}", r);
                    }
                    seen += 1;
                    if seen >= 2 {
                        break;
                    }
                }
            }
        }
    }

    #[test]
    fn tags_match_anchor() {
        // Orca's published tag for increase_liquidity (sha256 of "global:increase_liquidity", first 8 bytes).
        assert_eq!(disc("increase_liquidity"), vec![46, 156, 243, 118, 13, 205, 251, 178]);
    }

    #[test]
    fn liquidity_round_trip() {
        let (p, a, b) = (sqrt_at(100), sqrt_at(-500), sqrt_at(700));
        let l = liquidity_for(0, 1_000_000.0, p, a, b).unwrap();
        let (x, y) = amounts(l, p, a, b);
        assert!((x - 1_000_000.0).abs() < 1.0);
        assert!(y > 0.0);
        let l1 = liquidity_for(1, y, p, a, b).unwrap();
        assert!((l1 / l - 1.0).abs() < 1e-9);
        // Out of range: only one side is used.
        assert!(liquidity_for(1, 5.0, sqrt_at(-1000), a, b).is_none());
        assert!(liquidity_for(0, 5.0, sqrt_at(-1000), a, b).is_some());
    }

    #[test]
    fn pending_fees_wrap() {
        // Growth counters wrap around u128; the difference still counts.
        let x = pending(1u128 << 64, 5, u128::MAX - 4);
        assert_eq!(x, 10.0);
    }
}
