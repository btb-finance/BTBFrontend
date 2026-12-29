//! Kamino Lend on Solana, main market: lend, take back, borrow and repay, and every Kamino loan of a wallet with its
//! health (all of Kamino's markets).
//!
//! A market has one reserve per token. What a wallet lends and owes there is kept in one account, its obligation. Before
//! any move the program wants the reserves in that obligation and the obligation itself brought up to date in the same
//! transaction, so every build starts with those calls.
//!
//! Addresses, account layouts, seeds and the order of accounts are from Kamino's published interface
//! (Kamino-Finance/klend, libs/klend-interface and the program source). The program keeps its address when upgraded.

use crate::soldex::{balance, disc, fmt_amt, pk, rent_per_byte, sig, symbols_prices, u128_at, u16_at, u64_at};
use crate::solana::{ata, key, m, pda, rpc, Ix, Meta, SOL_MINT, SYSTEM_PROGRAM, TOKEN_PROGRAM};
use crate::soltx::{self, HEAD};
use alloy_primitives::U256;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};

pub const KLEND: &str = "KLend2g3cP87fffoy8q1mQqGKjrxjC8boSyAYavgmjD";
const FARMS: &str = "FarmsPZpWu9i7Kky8tPN37rs2TpmMrAZrC7S7vJa91Hr";
pub const MAIN: &str = "7u3HeHxYDLhnCoErrtycNokbQYbWGzLs6JSDqGAv5PfF";
/// The main market's address lookup table (api.kamino.finance/v2/kamino-market, field lookupTable). Only makes the
/// transaction smaller: without it a large one is refused.
const LOOKUP: &str = "FGMSBiyVE8TvZcdQnZETAAKw28tkQJ2ccZy6pyp95URb";
const NONE: &str = "11111111111111111111111111111111";
const RENT: &str = "SysvarRent111111111111111111111111111111111";
const CALLS: &str = "Sysvar1nstructions1111111111111111111111111";
const RESERVE_BYTES: usize = 8_624;
const OBLIGATION_BYTES: usize = 3_344;
/// Accounts made for a first deposit, in bytes: the wallet's Kamino profile and its place in a reward farm.
const PROFILE_BYTES: u64 = 1_032;
const FARM_BYTES: u64 = 920;
/// A borrow that would leave the health factor under this is refused unless the caller sets another floor.
const LEAST_HEALTH: f64 = 1.3;

fn is_kind(d: &[u8], name: &str) -> bool {
    d.get(..8) == Some(&Sha256::digest(format!("account:{name}").as_bytes())[..8])
}

/// A number kept with 60 binary places.
fn frac(d: &[u8], o: usize) -> Option<f64> {
    Some(u128_at(d, o)? as f64 / 2f64.powi(60))
}
fn wide(d: &[u8], o: usize) -> Option<U256> {
    Some(U256::from_le_slice(d.get(o..o + 32)?))
}
fn some_key(d: &[u8], o: usize) -> Option<String> {
    pk(d, o).filter(|x| x != NONE)
}

/// One token of a market.
#[derive(Clone, Debug)]
pub struct Reserve {
    pub id: String,
    pub market: String,
    pub mint: String,
    pub name: String,
    pub prog: String,
    pub dec: u32,
    /// 0 in use, 1 no longer used, 2 hidden (Kamino's fixed term tests).
    status: u8,
    emergency: bool,
    available: f64,
    borrowed: f64,
    /// All that belongs to lenders, in smallest units, and the receipts they hold for it.
    total: f64,
    receipts: f64,
    cumulative: U256,
    price: f64,
    price_at: u64,
    farm: [Option<String>; 2],
    ltv: f64,
    liq: f64,
    borrow_factor: f64,
    deposit_limit: f64,
    borrow_limit: f64,
    take: f64,
    host_rate: f64,
    curve: Vec<(f64, f64)>,
    prices: Option<String>,
    no_collateral: bool,
    block_above: f64,
    fee: f64,
    /// The reserve's own accounts: its tokens, its fees, the receipt token, the receipts kept as collateral. Read, not
    /// worked out: the oldest reserves have other addresses than the ones made today.
    vault: String,
    fees: String,
    receipt: String,
    held: String,
}

fn decode_reserve(id: &str, d: &[u8]) -> Option<Reserve> {
    if !is_kind(d, "Reserve") || d.len() != RESERVE_BYTES {
        return None;
    }
    let u32_at = |o: usize| d.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap_or_default()));
    let (available, borrowed) = (u64_at(d, 224)? as f64, frac(d, 232)?);
    let name = String::from_utf8_lossy(&d[5032..5064]).trim_end_matches('\0').to_string();
    Some(Reserve {
        id: id.into(), market: pk(d, 32)?, mint: pk(d, 128)?, name, prog: pk(d, 408)?, dec: u32::try_from(u64_at(d, 272)?).ok().filter(|x| *x <= 18)?,
        status: d[4856], emergency: d[4864] != 0, available, borrowed, total: available + borrowed - frac(d, 344)? - frac(d, 360)? - frac(d, 376)?, receipts: u64_at(d, 2592)? as f64,
        cumulative: wide(d, 296)?, price: frac(d, 248)?, price_at: u64_at(d, 264)?, farm: [some_key(d, 64), some_key(d, 96)],
        ltv: d[4872] as f64 / 100.0, liq: d[4873] as f64 / 100.0, borrow_factor: (u64_at(d, 5008)? as f64 / 100.0).max(1.0), deposit_limit: u64_at(d, 5016)? as f64, borrow_limit: u64_at(d, 5024)? as f64,
        take: d[4870] as f64 / 100.0, host_rate: u16_at(d, 4858)? as f64 / 10_000.0,
        curve: (0..11).map(|i| Some((u32_at(4920 + i * 8)? as f64 / 10_000.0, u32_at(4924 + i * 8)? as f64 / 10_000.0))).collect::<Option<_>>()?,
        prices: some_key(d, 5112), no_collateral: d[5500] != 0, block_above: d[5501] as f64 / 100.0, fee: u64_at(d, 4896)? as f64 / 2f64.powi(60),
        vault: some_key(d, 160)?, fees: some_key(d, 192)?, receipt: some_key(d, 2560)?, held: some_key(d, 2600)?,
    })
}

impl Reserve {
    fn unit(&self) -> f64 {
        10f64.powi(self.dec as i32)
    }
    /// As people write it: Kamino calls some tokens in capitals.
    pub fn symbol(&self) -> String {
        match self.name.as_str() { "JITOSOL" => "JitoSOL".into(), "MSOL" => "mSOL".into(), n => n.to_string() }
    }
    /// Smallest units of the token one receipt is worth.
    fn per_receipt(&self) -> f64 {
        if self.receipts <= 0.0 || self.total <= 0.0 { 1.0 } else { self.total / self.receipts }
    }
    fn rates(&self) -> (f64, f64) {
        let used = if self.total > 0.0 { (self.borrowed / (self.available + self.borrowed)).clamp(0.0, 1.0) } else { 0.0 };
        let mut r = self.curve.first().map_or(0.0, |x| x.1);
        for w in self.curve.windows(2) {
            let ((a, x), (b, y)) = (w[0], w[1]);
            if used >= a && b > a {
                r = x + (y - x) * ((used - a) / (b - a)).min(1.0);
            }
        }
        let year = |x: f64| (x.exp_m1() * 10_000.0).round() / 100.0;
        (year(r * used * (1.0 - self.take)), year(r + self.host_rate))
    }
}

/// What a wallet lends and owes in one market.
#[derive(Clone, Debug)]
pub struct Obligation {
    pub id: String,
    pub market: String,
    pub owner: String,
    /// 0 plain, 1 and 3 opened by Kamino's Multiply and Leverage, 2 a single pair.
    pub tag: u64,
    /// Reserve and receipts lent.
    pub lent: Vec<(String, u64)>,
    /// Reserve, amount in smallest units when last counted, and the interest index of that moment.
    pub owed: Vec<(String, f64, U256)>,
    pub group: u8,
    pub referrer: Option<String>,
}

fn decode_obligation(id: &str, d: &[u8]) -> Option<Obligation> {
    if !is_kind(d, "Obligation") || d.len() != OBLIGATION_BYTES {
        return None;
    }
    Some(Obligation {
        id: id.into(), tag: u64_at(d, 8)?, market: pk(d, 32)?, owner: pk(d, 64)?,
        lent: (0..8).filter_map(|i| { let o = 96 + i * 136; Some((some_key(d, o)?, u64_at(d, o + 32)?)) }).collect(),
        owed: (0..5).filter_map(|i| { let o = 1208 + i * 200; Some((some_key(d, o)?, frac(d, o + 88)?, wide(d, o + 32)?)) }).collect(),
        group: d[2285], referrer: some_key(d, 2288),
    })
}

/// The parts of a market's own account that matter here.
#[derive(Clone, Debug)]
struct Market {
    name: String,
    stopped: bool,
    no_borrow: bool,
    /// Loan to value and liquidation line of each efficiency group, by its number.
    groups: Vec<(f64, f64)>,
}

fn decode_market(d: &[u8]) -> Option<Market> {
    if !is_kind(d, "LendingMarket") || d.len() < 3_280 {
        return None;
    }
    Some(Market {
        name: String::from_utf8_lossy(&d[3248..3280]).trim_end_matches('\0').trim().to_string(), stopped: d[122] != 0, no_borrow: d[124] != 0,
        groups: (0..32).map(|i| { let o = 200 + i * 72; (d[o + 3] as f64 / 100.0, d[o + 4] as f64 / 100.0) }).collect(),
    })
}

/// How a loan stands, in dollars. `line`: the debt at which it can be sold off; `counted`: the debt as Kamino counts it,
/// where some tokens weigh more than their value.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Standing {
    lent: f64,
    owed: f64,
    counted: f64,
    allowed: f64,
    line: f64,
}

impl Standing {
    fn health(&self) -> Option<f64> {
        (self.counted > 0.0).then(|| self.line / self.counted)
    }
    fn json(&self) -> Value {
        json!({ "collateralUsd": cents(self.lent), "debtUsd": cents(self.owed), "healthFactor": self.health().map(|h| crate::pools::num((h.min(1e6) * 100.0).round() / 100.0)),
            "collateralDropToLiquidationPct": self.health().map(|h| crate::pools::num(((1.0 - 1.0 / h).max(0.0) * 1000.0).round() / 10.0)), "canBorrowMoreUsd": cents((self.allowed - self.counted).max(0.0)) })
    }
}

fn cents(x: f64) -> Value {
    crate::pools::num((x * 100.0).round() / 100.0)
}

fn debt_now(r: &Reserve, amount: f64, index: U256) -> f64 {
    if index.is_zero() { return amount; }
    // Both are fixed point with the same scale, so their ratio needs none.
    let f = |x: U256| x.as_limbs().iter().rev().fold(0.0f64, |a, l| a * 2f64.powi(64) + *l as f64);
    amount * (f(r.cumulative) / f(index)).max(1.0)
}

/// None when a reserve or its price is not known: a sum with a hole in it would be a wrong number.
fn standing(o: &Obligation, r: &HashMap<String, Reserve>, group: Option<(f64, f64)>) -> Option<Standing> {
    let mut s = Standing::default();
    for (id, n) in &o.lent {
        let r = r.get(id)?;
        let usd = *n as f64 * r.per_receipt() / r.unit() * Some(r.price).filter(|p| *p > 0.0 || *n == 0)?;
        let (ltv, liq) = group.unwrap_or((r.ltv, r.liq));
        s.lent += usd;
        s.allowed += usd * ltv;
        s.line += usd * liq;
    }
    for (id, a, index) in &o.owed {
        let r = r.get(id)?;
        let usd = debt_now(r, *a, *index) / r.unit() * Some(r.price).filter(|p| *p > 0.0)?;
        s.owed += usd;
        s.counted += usd * if group.is_some() { 1.0 } else { r.borrow_factor };
    }
    Some(s)
}

// ---- reading ----

/// Every reserve of the main market. Which there are is kept for an hour, what they hold for 10 seconds.
async fn main_market(http: &reqwest::Client) -> Result<(Vec<Reserve>, Market), String> {
    type Kept<T> = std::sync::LazyLock<std::sync::Mutex<Option<(std::time::Instant, T)>>>;
    static IDS: Kept<Vec<String>> = std::sync::LazyLock::new(Default::default);
    static NOW: Kept<(Vec<Reserve>, Market)> = std::sync::LazyLock::new(Default::default);
    if let Some((at, v)) = NOW.lock().unwrap().as_ref() && at.elapsed().as_secs() < 10 {
        return Ok(v.clone());
    }
    let kept = IDS.lock().unwrap().as_ref().filter(|(at, _)| at.elapsed().as_secs() < 3600).map(|x| x.1.clone());
    let mut ids = match kept {
        Some(l) => l,
        None => {
            let l = reserves_of(http).await?;
            *IDS.lock().unwrap() = Some((std::time::Instant::now(), l.clone()));
            l
        }
    };
    ids.push(MAIN.into());
    let read = soltx::read(http, &ids).await?;
    let market = read.last().and_then(|x| x.as_ref()).filter(|x| x.0 == KLEND).and_then(|x| decode_market(&x.1)).ok_or("Could not read Kamino right now. Try again in a moment.")?;
    let list: Vec<Reserve> = ids.iter().zip(&read).filter_map(|(id, a)| a.as_ref().filter(|x| x.0 == KLEND).and_then(|x| decode_reserve(id, &x.1))).filter(|r| r.market == MAIN).collect();
    if list.is_empty() {
        return Err("Could not read Kamino right now. Try again in a moment.".into());
    }
    *NOW.lock().unwrap() = Some((std::time::Instant::now(), (list.clone(), market.clone())));
    Ok((list, market))
}

/// The main market's reserves: asked on chain, else from Kamino's own API (each is checked on chain after).
async fn reserves_of(http: &reqwest::Client) -> Result<Vec<String>, String> {
    let ask = rpc(http, "getProgramAccounts", json!([KLEND, { "encoding": "base64", "dataSlice": { "offset": 0, "length": 0 }, "filters": [{ "dataSize": RESERVE_BYTES }, { "memcmp": { "offset": 32, "bytes": MAIN } }] }])).await;
    let l: Vec<String> = ask.ok().and_then(|v| v.as_array().cloned()).unwrap_or_default().iter().filter_map(|x| x["pubkey"].as_str().map(String::from)).collect();
    if !l.is_empty() {
        return Ok(l);
    }
    let r = http.get(format!("https://api.kamino.finance/kamino-market/{MAIN}/reserves/metrics")).timeout(std::time::Duration::from_secs(8)).send().await.map_err(|_| "Could not read Kamino right now. Try again in a moment.")?;
    let l: Vec<String> = r.json::<Value>().await.ok().and_then(|v| v.as_array().cloned()).unwrap_or_default().iter().filter_map(|x| x["reserve"].as_str().filter(|x| crate::solana::is_address(x)).map(String::from)).take(200).collect();
    if l.is_empty() { Err("Could not read Kamino right now. Try again in a moment.".into()) } else { Ok(l) }
}

/// What Kamino's API leaves out about a token of the main market.
#[derive(Clone, Copy)]
pub struct Limits {
    /// Where a loan against it is sold off, as a share of its worth.
    pub line: Option<f64>,
    /// How many times its value it counts when it is borrowed.
    pub factor: f64,
    /// In use: not retired, nor one of the hidden fixed term reserves.
    pub open: bool,
}

/// The limits of each reserve of the main market. Empty when Solana does not answer.
pub async fn limits(http: &reqwest::Client) -> HashMap<String, Limits> {
    main_market(http).await.map(|x| x.0.into_iter().map(|r| (r.id, Limits { line: Some(r.liq).filter(|l| *l > 0.0), factor: r.borrow_factor, open: r.status == 0 })).collect()).unwrap_or_default()
}

/// What a wallet can lend of a token: (symbol, balance, the most to use), for the deposit panel.
pub async fn payable(http: &reqwest::Client, mint: &str, sym: &str, wallet: &str) -> Vec<(String, String, String)> {
    let Ok(Some((prog, d))) = soltx::read(http, &[mint.to_string()]).await.map(|l| l.into_iter().next().flatten()) else { return vec![] };
    let Some(dec) = d.get(44).map(|x| *x as u32).filter(|x| *x <= 18) else { return vec![] };
    let bal = balance(http, wallet, mint, &prog).await;
    // A first deposit opens accounts, and every transaction costs a little.
    let max = if mint == SOL_MINT { (bal - 0.04e9).max(0.0) } else { bal };
    vec![(sym.to_string(), fmt_amt(bal, dec), fmt_amt(max, dec))]
}

/// Whether a lending market of BTB's rates feed ("kamino-lend:-1:market:reserve") is one the tools here work on.
pub fn builds(pool: &str) -> bool {
    pool.strip_prefix("kamino-lend:-1:").and_then(|x| x.split_once(':')).is_some_and(|x| x.0.eq_ignore_ascii_case(MAIN))
}

/// The reserve of a token, by symbol or address.
fn find<'a>(list: &'a [Reserve], want: &str) -> Result<&'a Reserve, String> {
    let w = want.trim();
    let w = if ["wsol", "native"].contains(&w.to_lowercase().as_str()) { "SOL" } else { w };
    let open = || list.iter().filter(|r| r.status == 0);
    open().find(|r| r.mint == w || r.id == w).or_else(|| open().find(|r| r.name.eq_ignore_ascii_case(w))).ok_or_else(|| {
        let mut l: Vec<&Reserve> = open().filter(|r| r.ltv > 0.0 || r.borrowed * r.price / r.unit() > 1e5).collect();
        l.sort_by(|a, b| (b.total * b.price / b.unit()).total_cmp(&(a.total * a.price / a.unit())));
        format!("Kamino's main market has no {}. The largest there are {}.", w.chars().take(44).collect::<String>(), l.iter().take(8).map(|r| r.symbol()).collect::<Vec<_>>().join(", "))
    })
}

/// The wallet's plain obligation in a market: what Kamino's own Lend page uses.
fn obligation_address(owner: &str, market: &str) -> String {
    pda(&[&[0], &[0], &key(owner), &key(market), &[0; 32], &[0; 32]], KLEND)
}

fn farm_place(farm: &str, obligation: &str) -> String {
    pda(&[b"user", &key(farm), &key(obligation)], FARMS)
}

// ---- instructions ----

fn ix(name: &str, args: &[&[u8]], accounts: Vec<Meta>) -> Ix {
    let mut data = disc(name);
    for a in args {
        data.extend_from_slice(a);
    }
    Ix { program: KLEND.into(), accounts, data }
}
/// Left out: the program's own address stands in its place.
fn none() -> Meta {
    m(KLEND, false, false)
}
fn authority(market: &str) -> String {
    pda(&[b"lma", &key(market)], KLEND)
}

fn refresh_reserve(r: &Reserve) -> Ix {
    ix("refresh_reserve", &[], vec![m(&r.id, false, true), m(&r.market, false, false), none(), none(), none(), r.prices.as_ref().map_or_else(none, |p| m(p, false, false))])
}

fn refresh_obligation(o: &Obligation, reserves: &HashMap<String, Reserve>) -> Ix {
    let mut a = vec![m(&o.market, false, false), m(&o.id, false, true)];
    a.extend(o.lent.iter().map(|x| &x.0).chain(o.owed.iter().map(|x| &x.0)).map(|r| m(r, false, true)));
    if let Some(who) = &o.referrer {
        // Loans whose reserve pays the protocol come first, the others after them.
        let place = |r: &String| m(&pda(&[b"referrer_acc", &key(who), &key(r)], KLEND), false, true);
        let pays = |r: &String| reserves.get(r).is_none_or(|x| x.take > 0.0);
        a.extend(o.owed.iter().map(|x| &x.0).filter(|r| pays(r)).map(place));
        a.extend(o.owed.iter().map(|x| &x.0).filter(|r| !pays(r)).map(place));
    }
    ix("refresh_obligation", &[], a)
}

/// Brings everything the obligation touches, and `also`, up to date.
fn refresh(o: &Obligation, reserves: &HashMap<String, Reserve>, also: &[&Reserve]) -> Result<Vec<Ix>, String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for id in o.lent.iter().map(|x| x.0.as_str()).chain(o.owed.iter().map(|x| x.0.as_str())).chain(also.iter().map(|r| r.id.as_str())) {
        if seen.insert(id) {
            out.push(refresh_reserve(reserves.get(id).ok_or("Could not read every token of this loan right now. Try again in a moment.")?));
        }
    }
    out.push(refresh_obligation(o, reserves));
    Ok(out)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Act {
    Lend,
    Withdraw,
    Borrow,
    Repay,
}

impl Act {
    /// Which of a reserve's two reward farms the move counts in: lending or borrowing.
    fn side(self) -> usize {
        matches!(self, Act::Borrow | Act::Repay) as usize
    }
}

fn farm_metas(r: &Reserve, o: &str, side: usize) -> [Meta; 2] {
    match &r.farm[side] { Some(f) => [m(&farm_place(f, o), false, true), m(f, false, true)], None => [none(), none()] }
}

fn act_ix(act: Act, wallet: &str, o: &Obligation, r: &Reserve, amount: u64) -> Ix {
    let (lma, user) = (authority(&r.market), ata(wallet, &r.mint, &r.prog));
    let (vault, receipt, held) = (&r.vault, &r.receipt, &r.held);
    let [place, farm] = farm_metas(r, &o.id, act.side());
    let w = |k: &str| m(k, false, true);
    let ro = |k: &str| m(k, false, false);
    let n = amount.to_le_bytes();
    match act {
        Act::Lend => ix("deposit_reserve_liquidity_and_obligation_collateral_v2", &[&n], vec![m(wallet, true, true), w(&o.id), ro(&r.market), ro(&lma), w(&r.id), ro(&r.mint), w(vault), w(receipt), w(held), w(&user), none(), ro(TOKEN_PROGRAM), ro(&r.prog), ro(CALLS), place, farm, ro(FARMS)]),
        Act::Withdraw => ix("withdraw_obligation_collateral_and_redeem_reserve_collateral_v2", &[&n], vec![m(wallet, true, true), w(&o.id), ro(&r.market), ro(&lma), w(&r.id), ro(&r.mint), w(held), w(receipt), w(vault), w(&user), none(), ro(TOKEN_PROGRAM), ro(&r.prog), ro(CALLS), place, farm, ro(FARMS)]),
        Act::Borrow => {
            let referrer = o.referrer.as_ref().map_or_else(none, |x| w(&pda(&[b"referrer_acc", &key(x), &key(&r.id)], KLEND)));
            let mut a = vec![m(wallet, true, false), w(&o.id), ro(&r.market), ro(&lma), w(&r.id), ro(&r.mint), w(vault), w(&r.fees), w(&user), referrer, ro(&r.prog), ro(CALLS), place, farm, ro(FARMS)];
            a.extend(o.lent.iter().map(|x| w(&x.0)));
            ix("borrow_obligation_liquidity_v2", &[&n], a)
        }
        Act::Repay => {
            let mut a = vec![m(wallet, true, false), w(&o.id), ro(&r.market), w(&r.id), ro(&r.mint), w(vault), w(&user), ro(&r.prog), ro(CALLS), place, farm, ro(&lma), ro(FARMS)];
            a.extend(o.lent.iter().map(|x| w(&x.0)));
            ix("repay_obligation_liquidity_v2", &[&n], a)
        }
    }
}

fn profile_ix(wallet: &str) -> Ix {
    ix("init_user_metadata", &[&[0; 32]], vec![m(wallet, true, false), m(wallet, true, true), m(&profile(wallet), false, true), none(), m(RENT, false, false), m(SYSTEM_PROGRAM, false, false)])
}
fn profile(wallet: &str) -> String {
    pda(&[b"user_meta", &key(wallet)], KLEND)
}
fn open_ix(wallet: &str, o: &Obligation) -> Ix {
    ix("init_obligation", &[&[0, 0]], vec![m(wallet, true, false), m(wallet, true, true), m(&o.id, false, true), m(&o.market, false, false), m(NONE, false, false), m(NONE, false, false), m(&profile(wallet), false, false), m(RENT, false, false), m(SYSTEM_PROGRAM, false, false)])
}
fn farm_ix(wallet: &str, o: &Obligation, r: &Reserve, farm: &str, side: usize) -> Ix {
    ix("init_obligation_farms_for_reserve", &[&[side as u8]], vec![m(wallet, true, true), m(wallet, false, false), m(&o.id, false, true), m(&authority(&r.market), false, false), m(&r.id, false, true), m(farm, false, true), m(&farm_place(farm, &o.id), false, true), m(&r.market, false, false), m(FARMS, false, false), m(RENT, false, false), m(SYSTEM_PROGRAM, false, false)])
}

// ---- building ----

/// Everything a build reads first.
struct Desk {
    wallet: String,
    reserves: HashMap<String, Reserve>,
    list: Vec<Reserve>,
    market: Market,
    ob: Obligation,
    /// The obligation, the wallet's profile.
    open: bool,
    known: bool,
}

async fn desk(http: &reqwest::Client, a: &Map<String, Value>) -> Result<Desk, String> {
    let wallet = arg(a, "wallet").filter(|w| crate::solana::is_address(w)).ok_or("wallet must be a Solana address for Kamino")?;
    let id = obligation_address(&wallet, MAIN);
    let keys = [id.clone(), profile(&wallet)];
    let (main, accts) = futures::join!(main_market(http), soltx::read(http, &keys));
    let ((list, market), accts) = (main?, accts?);
    if market.stopped {
        return Err("Kamino's main market is stopped right now, so nothing can be built there.".into());
    }
    let (open, known) = (accts[0].is_some(), accts[1].is_some());
    let ob = match &accts[0] {
        Some((_, d)) => decode_obligation(&id, d).filter(|o| o.owner == wallet).ok_or("Could not read this wallet's Kamino position.")?,
        None => Obligation { id, market: MAIN.into(), owner: wallet.clone(), tag: 0, lent: vec![], owed: vec![], group: 0, referrer: None },
    };
    Ok(Desk { wallet, reserves: list.iter().map(|r| (r.id.clone(), r.clone())).collect(), list, market, ob, open, known })
}

impl Desk {
    fn group(&self) -> Option<(f64, f64)> {
        group_of(&self.ob, &self.market)
    }
    fn now(&self) -> Standing {
        standing(&self.ob, &self.reserves, self.group()).unwrap_or_default()
    }
}

/// The rules of the efficiency group an obligation is in.
fn group_of(o: &Obligation, market: &Market) -> Option<(f64, f64)> {
    (o.group > 0).then(|| market.groups.get(o.group as usize - 1).copied()).flatten()
}

fn arg(a: &Map<String, Value>, k: &str) -> Option<String> {
    a.get(k).and_then(|v| v.as_str().map(|x| x.trim().to_string()).or_else(|| v.as_f64().map(|x| x.to_string()))).filter(|x| !x.is_empty())
}

/// Smallest units of a typed amount; `None` for "max".
fn amount_of(a: &Map<String, Value>, k: &str, dec: u32) -> Result<Option<u64>, String> {
    let x = arg(a, k).ok_or(format!("{k} is required"))?;
    if x.eq_ignore_ascii_case("max") {
        return Ok(None);
    }
    let plain = x.chars().all(|c| c.is_ascii_digit() || c == '.') && x.matches('.').count() <= 1 && x.chars().any(|c| c.is_ascii_digit());
    let n = crate::swap::to_base_units(&x, dec).parse::<u64>().ok().filter(|n| plain && *n > 0 && *n < u64::MAX);
    n.map(Some).ok_or(format!("{k} must be a plain number above zero, e.g. \"100\", or \"max\""))
}

/// One transaction being put together: the moves, with the token accounts they need.
struct Plan<'a> {
    d: &'a Desk,
    ixs: Vec<Ix>,
    rent: u64,
    unwrap: bool,
    touched: Vec<Reserve>,
    /// Token accounts that exist, and farm places that exist.
    have: BTreeSet<String>,
}

impl<'a> Plan<'a> {
    async fn new(http: &reqwest::Client, d: &'a Desk, moves: &[(Act, &Reserve)]) -> Result<Plan<'a>, String> {
        let keys: Vec<String> = moves.iter().flat_map(|(act, r)| [Some(ata(&d.wallet, &r.mint, &r.prog)), r.farm[act.side()].as_ref().map(|f| farm_place(f, &d.ob.id)), Some(r.mint.clone())]).flatten().collect();
        let read = soltx::read(http, &keys).await?;
        let now = chrono::Utc::now().timestamp();
        for (k, a) in keys.iter().zip(&read).filter(|(k, _)| moves.iter().any(|x| x.1.mint == **k)) {
            let (owner, data) = a.as_ref().ok_or(format!("Could not read the token {k}."))?;
            soltx::mint_rules(owner, data, now)?;
        }
        let have = keys.into_iter().zip(read).filter_map(|(k, a)| a.map(|_| k)).collect();
        Ok(Plan { d, ixs: vec![], rent: 0, unwrap: false, touched: vec![], have })
    }

    /// The token account of a move, and the accounts Kamino wants first. Rent is in bytes until `cost`.
    fn prepare(&mut self, act: Act, r: &Reserve, sol: Option<u64>) {
        let (d, w) = (self.d, &self.d.wallet);
        let acct = ata(w, &r.mint, &r.prog);
        if self.have.insert(acct) {
            self.ixs.push(soltx::make_account(w, w, &r.mint, &r.prog));
            if r.mint == SOL_MINT { self.unwrap = true; } else { self.rent += HEAD + 170; }
        }
        if let Some(n) = sol {
            self.ixs.extend(soltx::wrap(w, n));
        }
        if !d.open && act == Act::Lend {
            if !d.known {
                self.ixs.push(profile_ix(w));
                self.rent += HEAD + PROFILE_BYTES;
            }
            self.ixs.push(open_ix(w, &d.ob));
            self.rent += HEAD + OBLIGATION_BYTES as u64;
        }
        self.touched.push(r.clone());
    }

    fn farm(&mut self, act: Act, r: &Reserve) {
        if let Some(f) = &r.farm[act.side()] && self.have.insert(farm_place(f, &self.d.ob.id)) {
            self.ixs.push(farm_ix(&self.d.wallet, &self.d.ob, r, f, act.side()));
            self.rent += HEAD + FARM_BYTES;
        }
    }

    /// Refreshes and moves; `o` is the obligation as it is before this move.
    fn go(&mut self, act: Act, o: &Obligation, r: &Reserve, amount: u64) -> Result<(), String> {
        self.farm(act, r);
        self.ixs.extend(refresh(o, &self.d.reserves, &[r])?);
        self.ixs.push(act_ix(act, &self.d.wallet, o, r, amount));
        Ok(())
    }

    fn units(&self) -> u32 {
        let n = self.ixs.iter().filter(|x| x.program == KLEND).count() as u32;
        (120_000 + n * 75_000).min(1_400_000)
    }

    /// The transaction, its dry run, and how the loan stands after it.
    async fn run(mut self, http: &reqwest::Client, blockhash: &str, stop: Option<String>) -> Result<(Value, Value, Option<Standing>), String> {
        let w = self.d.wallet.clone();
        if self.unwrap {
            self.ixs.push(soltx::unwrap(&w));
        }
        let mut ixs: Vec<Ix> = soltx::budget(self.units()).into();
        ixs.append(&mut self.ixs);
        let (msg, signers) = soltx::message(http, &w, &ixs, blockhash, Some(LOOKUP)).await?;
        let tx = crate::solana::with_signatures(&msg, &signers, &[]);
        let part = json!({ "encoding": "base64", "format": "v0", "signer": w, "data": tx, "recentBlockhash": blockhash, "expires": "About 60 to 90 seconds after it was built: sign and send right away, or build again." });
        if let Some(why) = stop {
            return Ok((json!({ "status": "skipped", "reason": why }), part, None));
        }
        let watch: Vec<soltx::Watch> = self.touched.iter().map(|r| soltx::Watch { mint: r.mint.clone(), symbol: r.symbol(), account: ata(&w, &r.mint, &r.prog), unit: r.unit() }).collect();
        // The loan and its reserves as the dry run leaves them: the health after the move, not a guess.
        let mut also = vec![self.d.ob.id.clone()];
        for id in self.d.ob.lent.iter().map(|x| &x.0).chain(self.d.ob.owed.iter().map(|x| &x.0)).chain(self.touched.iter().map(|r| &r.id)) {
            if !also.contains(id) { also.push(id.clone()); }
        }
        let (sim, after) = soltx::dry_run_with(http, &tx, &w, &watch, &also).await;
        let left = after.first().and_then(|d| decode_obligation(&self.d.ob.id, d)).and_then(|o| {
            let r: HashMap<String, Reserve> = also.iter().zip(&after).skip(1).filter_map(|(id, d)| Some((id.clone(), decode_reserve(id, d)?))).collect();
            standing(&o, &r, group_of(&o, &self.d.market))
        });
        // An obligation left empty is closed by the program: nothing lent, nothing owed.
        let left = left.or_else(|| (sim["status"] == "passed").then(|| after.first().is_some_and(|d| d.is_empty()).then(Standing::default)).flatten());
        Ok((sim, part, left))
    }
}

fn out(d: &Desk, r: &Reserve, action: &str) -> Map<String, Value> {
    json!({ "chain": "Solana", "chainId": "solana", "wallet": d.wallet, "protocol": "Kamino", "market": "Main market", "action": action, "obligation": d.ob.id, "reserve": r.id,
        "token": { "address": r.mint, "symbol": r.symbol(), "decimals": r.dec } }).as_object().cloned().unwrap_or_default()
}

fn text(raw: f64, r: &Reserve) -> String {
    fmt_amt(raw, r.dec)
}

fn finish(mut o: Map<String, Value>, ran: (Value, Value, Option<Standing>), notes: &[String], title: &str, wallet: &str, a: &Map<String, Value>, tool: &str) -> Value {
    o.insert("simulation".into(), ran.0);
    o.insert("transaction".into(), ran.1);
    if let Some(s) = ran.2 {
        o.insert("after".into(), s.json());
    }
    let mut l: Vec<String> = notes.to_vec();
    l.push("Nothing was signed or sent. Not financial advice.".into());
    o.insert("notes".into(), json!(l));
    let mut args = a.clone();
    args.insert("chain".into(), json!("solana"));
    soltx::finish(Value::Object(o), title, wallet, vec![(title.to_string(), Value::Object(args))], tool)
}

const WRAPPED: &str = "SOL arrives as SOL, unless the wallet keeps a wrapped SOL account: then it arrives there.";

/// SOL a build may use: the balance without the network fee, rents and what a wallet must keep.
struct Purse {
    bal: f64,
    keep: u64,
}

async fn purse(http: &reqwest::Client, plan: &Plan<'_>, r: &Reserve, rent: u64) -> Purse {
    let bal = balance(http, &plan.d.wallet, &r.mint, &r.prog).await;
    // The passing rent of a new wrapped SOL account, the fee, and the least a wallet must hold.
    let keep = if r.mint == SOL_MINT { plan.rent * rent + (HEAD * 2 + 165) * rent + soltx::network_fee(1, 1_400_000) } else { 0 };
    Purse { bal, keep }
}

/// Whether a lending request is about Solana, where Kamino is the lender BTB builds for.
pub fn asked(a: &Map<String, Value>) -> bool {
    arg(a, "chain").is_some_and(|c| c.eq_ignore_ascii_case("solana"))
}

/// `build_lend` on Kamino.
pub async fn lend(http: &reqwest::Client, a: &Map<String, Value>) -> Result<Value, String> {
    let d = desk(http, a).await?;
    let r = find(&d.list, &arg(a, "token").ok_or("token is required")?)?.clone();
    let asked = amount_of(a, "amount", r.dec)?;
    let mut plan = Plan::new(http, &d, &[(Act::Lend, &r)]).await?;
    let (rent, blockhash) = futures::join!(rent_per_byte(http), crate::solana::latest_blockhash(http));
    // What making the accounts costs is known before the amount: a first pass counts it.
    let first = { let mut p = Plan { d: &d, ixs: vec![], rent: 0, unwrap: false, touched: vec![], have: plan.have.clone() }; p.prepare(Act::Lend, &r, None); p.farm(Act::Lend, &r); p };
    let p = purse(http, &first, &r, rent).await;
    let opening = first.rent * rent;
    let max = if r.mint == SOL_MINT { (p.bal - p.keep as f64 - crate::soldex::SOL_RESERVE * 1e9).max(0.0) } else { p.bal };
    let n = asked.unwrap_or(max as u64);
    if n == 0 {
        return Err(format!("This wallet has no {} to lend.", r.symbol()));
    }
    let room = r.deposit_limit - r.available - r.borrowed;
    if room < 1.0 {
        return Err(format!("Kamino takes no more {} right now: its limit for this token is reached.", r.symbol()));
    }
    if n as f64 > room {
        return Err(format!("Kamino takes at most {} more {} right now: that is its limit for this token.", text(room, &r), r.symbol()));
    }
    let need = n as f64 + p.keep as f64;
    let short = (p.bal < need).then(|| format!("Not enough {}: the wallet holds {}{}.", r.symbol(), text(p.bal, &r), if r.mint == SOL_MINT { format!(" and {} of it is needed for fees and rent", text(p.keep as f64, &r)) } else { String::new() }));
    plan.prepare(Act::Lend, &r, (r.mint == SOL_MINT).then_some(n));
    plan.go(Act::Lend, &d.ob, &r, n)?;
    let ran = plan.run(http, &blockhash?, short.clone()).await?;
    let (supply, _) = r.rates();
    let now = d.now();
    let sym = r.symbol();
    let human = text(n as f64, &r);
    let mut warnings: Vec<String> = short.into_iter().collect();
    if (r.ltv == 0.0 || r.no_collateral) && d.group().is_none() {
        warnings.push(if r.no_collateral { format!("{sym} earns interest here but is no collateral. While it is in the wallet's Kamino position, nothing can be borrowed there.") } else { format!("{sym} earns interest here, but nothing can be borrowed against it.") });
    }
    let mut o = out(&d, &r, "lend");
    o.insert("amount".into(), json!(human));
    o.insert("supplyApyPct".into(), sig(supply));
    o.insert("maxLtvPct".into(), sig(r.ltv * 100.0));
    o.insert("liquidationThresholdPct".into(), sig(r.liq * 100.0));
    o.insert("position".into(), json!({ "healthFactor": now.health().map(|h| crate::pools::num((h * 100.0).round() / 100.0)), "hasDebt": !d.ob.owed.is_empty(), "earnPerYearAtCurrentRate": format!("{} {sym}", crate::outcome::short(n as f64 / r.unit() * supply / 100.0)) }));
    o.insert("rentSol".into(), json!(opening as f64 / 1e9));
    o.insert("balance".into(), json!(text(p.bal, &r)));
    o.insert("max".into(), json!(text(max, &r)));
    o.insert("warnings".into(), json!(warnings));
    let mut notes = vec!["The rate changes with demand. Reward tokens Kamino may pay on top are not counted.".to_string()];
    if opening > 0 {
        notes.push(format!("The first time, about {} SOL is kept as rent for the accounts Kamino needs.", crate::outcome::short(opening as f64 / 1e9)));
    }
    let wallet = d.wallet.clone();
    Ok(finish(o, ran, &notes, &format!("Lend {human} {sym} on Kamino"), &wallet, a, "build_lend"))
}

/// `build_withdraw` on Kamino.
pub async fn withdraw(http: &reqwest::Client, a: &Map<String, Value>) -> Result<Value, String> {
    let d = desk(http, a).await?;
    let want = arg(a, "token").ok_or("token is required")?;
    let (r, receipts) = mine(&d, &want, d.ob.lent.iter().map(|x| (&x.0, x.1 as f64))).ok_or_else(|| format!("This wallet has no {} lent on Kamino's main market.", want.chars().take(44).collect::<String>()))?;
    let (sym, lent) = (r.symbol(), (receipts * r.per_receipt()).floor());
    let now = d.now();
    // What the loan lets go: every dollar taken out lowers what may be borrowed by its share.
    let ltv = d.group().map_or(r.ltv, |g| g.0);
    let free = if d.ob.owed.is_empty() || ltv == 0.0 { f64::INFINITY } else { (now.allowed - now.counted).max(0.0) / ltv / r.price * r.unit() };
    let line = d.group().map_or(r.liq, |g| g.1);
    let safe = if d.ob.owed.is_empty() || line == 0.0 { f64::INFINITY } else { (now.line - LEAST_HEALTH * now.counted).max(0.0) / line / r.price * r.unit() };
    let most = lent.min(r.available).min((free * 0.998).floor());
    // "max" leaves an open loan as safe as a new one must be; more has to be asked for as a number.
    let can = most.min(safe.floor());
    let asked = amount_of(a, "amount", r.dec)?;
    let all = asked.is_none() && can >= lent || asked.is_some_and(|n| n as f64 >= lent && n as f64 <= lent * 1.000_001);
    let n = asked.map_or(can, |n| n as f64);
    if n < 1.0 {
        return Err(if d.ob.owed.is_empty() { format!("Kamino has no {sym} left to pay out right now: all of it is lent. Try again later.") } else if most >= 1.0 { format!("Taking {sym} out would bring the health factor under {LEAST_HEALTH}. Repay some of the loan first, or ask for an exact amount: up to {} can leave.", text(most, &r)) } else { "Nothing can be taken out while this loan is open: repay some of it first.".into() });
    }
    if n > most * 1.002 && n <= r.available && !d.ob.owed.is_empty() {
        return Err(format!("Refused: the loan needs this collateral. At most {} {sym} can leave now; repay some of the loan first.", text(most, &r)));
    }
    if n > lent && !all {
        return Err(format!("This wallet has {} {sym} lent on Kamino, not {}.", text(lent, &r), text(n, &r)));
    }
    let amount = if all { u64::MAX } else { (n / r.per_receipt()).ceil().min(receipts) as u64 };
    let mut plan = Plan::new(http, &d, &[(Act::Withdraw, &r)]).await?;
    plan.prepare(Act::Withdraw, &r, None);
    plan.go(Act::Withdraw, &d.ob, &r, amount)?;
    let ran = plan.run(http, &crate::solana::latest_blockhash(http).await?, None).await?;
    let mut warnings = Vec::new();
    if n > r.available {
        warnings.push(format!("Kamino holds only {} {sym} right now (the rest is lent out); withdraw less, or wait for repayments.", text(r.available, &r)));
    }
    if !d.ob.owed.is_empty() {
        if asked.is_none() && can < lent {
            warnings.push(format!("Not all of it: this much keeps the health factor at {LEAST_HEALTH} or more."));
        }
        let h = |s: &Standing| s.health().map_or("not known".to_string(), |h| format!("{h:.2}"));
        warnings.push(format!("This wallet has borrowed on Kamino (health factor {} now{}). Below 1 its collateral can be sold.", h(&now), ran.2.as_ref().map(|s| format!(", {} after this", h(s))).unwrap_or_default()));
    }
    let human = text(n, &r);
    let mut o = out(&d, &r, "withdraw");
    // The last withdrawal closes the position's account, and its rent comes back.
    if ran.2 == Some(Standing::default()) {
        let sol: f64 = ran.0["changes"].as_array().into_iter().flatten().filter(|c| c["address"] == SOL_MINT).filter_map(|c| c["amount"].as_f64()).sum();
        let back = sol - if r.mint == SOL_MINT { n / 1e9 } else { 0.0 };
        if back > 0.0005 { o.insert("rentBackSol".into(), sig(back)); }
    }
    o.insert("amount".into(), json!(human));
    o.insert("supplyApyPct".into(), sig(r.rates().0));
    o.insert("position".into(), json!({ "suppliedNow": text(lent, &r), "withdrawableNow": text(can.max(0.0), &r), "mostWithdrawable": text(most.max(0.0), &r), "healthFactor": now.health().map(|h| crate::pools::num((h * 100.0).round() / 100.0)), "hasDebt": !d.ob.owed.is_empty() }));
    o.insert("warnings".into(), json!(warnings));
    let title = if all { format!("Withdraw all {sym} from Kamino") } else { format!("Withdraw {human} {sym} from Kamino") };
    let wallet = d.wallet.clone();
    Ok(finish(o, ran, &sol_note(&r), &title, &wallet, a, "build_withdraw"))
}

fn sol_note(r: &Reserve) -> Vec<String> {
    if r.mint == SOL_MINT { vec![WRAPPED.into()] } else { vec![] }
}

/// The reserve and amount of a token among what the wallet lends or owes.
fn mine<'a>(d: &Desk, want: &str, l: impl Iterator<Item = (&'a String, f64)>) -> Option<(Reserve, f64)> {
    let w = if ["wsol", "native"].contains(&want.to_lowercase().as_str()) { "SOL" } else { want };
    l.filter_map(|(id, n)| Some((d.reserves.get(id)?, n))).find(|(r, _)| r.mint == w || r.id == w || r.name.eq_ignore_ascii_case(w)).map(|(r, n)| (r.clone(), n))
}

/// `build_borrow` on Kamino, with the collateral lent in the same transaction when `supplyToken` is given.
pub async fn borrow(http: &reqwest::Client, a: &Map<String, Value>) -> Result<Value, String> {
    let d = desk(http, a).await?;
    let r = find(&d.list, &arg(a, "token").ok_or("token is required (what to borrow, e.g. \"USDC\")")?)?.clone();
    let sym = r.symbol();
    let n = amount_of(a, "amount", r.dec)?.ok_or("Say how much to borrow: max is not offered, a loan at its limit can be sold off at once.")?;
    let least = a.get("minHealthFactor").and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|x| x.parse().ok()))).unwrap_or(LEAST_HEALTH);
    if !(1.05..=100.0).contains(&least) {
        return Err("minHealthFactor must be 1.05 or more".into());
    }
    if d.market.no_borrow {
        return Err("Kamino's main market lends nothing out right now.".into());
    }
    if r.borrow_limit <= 0.0 || r.emergency {
        return Err(format!("{sym} cannot be borrowed on Kamino's main market."));
    }
    // Collateral that goes in first.
    let supply = match (arg(a, "supplyToken"), arg(a, "supplyAmount")) {
        (Some(t), Some(_)) => { let s = find(&d.list, &t)?.clone(); let n = amount_of(a, "supplyAmount", s.dec)?.ok_or("supplyAmount must be a number")?; Some((s, n)) }
        (None, None) => None,
        _ => return Err("give both supplyToken and supplyAmount, or neither".into()),
    };
    if let Some((s, _)) = &supply {
        if s.id == r.id {
            return Err("The collateral and the borrowed token must be different.".into());
        }
        if (s.ltv == 0.0 || s.no_collateral) && d.group().is_none() {
            return Err(format!("Nothing can be borrowed against {} on Kamino's main market.", s.symbol()));
        }
    }
    if d.ob.lent.iter().any(|x| x.0 == r.id) {
        return Err(format!("This wallet lends {sym} on Kamino, and the same token cannot be lent and borrowed in one position. Withdraw it first."));
    }
    if d.group().is_none() && let Some(x) = d.ob.lent.iter().filter_map(|x| d.reserves.get(&x.0)).find(|x| x.no_collateral) {
        return Err(format!("While {} is in this wallet's Kamino position, Kamino lets it borrow nothing. Withdraw it first.", x.symbol()));
    }
    let mut after = d.now();
    let group = d.group();
    if let Some((s, n)) = &supply {
        let usd = *n as f64 / s.unit() * s.price;
        let (ltv, liq) = group.unwrap_or((s.ltv, s.liq));
        after.lent += usd;
        after.allowed += usd * ltv;
        after.line += usd * liq;
    }
    if after.line <= 0.0 {
        return Err("This wallet has no collateral on Kamino's main market. Add some in the same transaction with supplyToken and supplyAmount (e.g. SOL). borrow_options shows what counts as collateral.".into());
    }
    let factor = if group.is_some() { 1.0 } else { r.borrow_factor };
    let usd = n as f64 / r.unit() * r.price;
    let before = after.counted;
    after.owed += usd;
    after.counted += usd * factor;
    let health = after.health().unwrap_or(0.0);
    let limit = (after.line / least).min(after.allowed);
    if health < least || after.counted > after.allowed {
        let room = ((limit - before) / factor).max(0.0);
        return Err(format!("Refused: after this borrow the health factor would be {health:.2}, and it must stay at {least} or more and within what Kamino lends against this collateral. At most about ${room:.0} of {sym} fits. Borrow less or add more collateral (supplyToken and supplyAmount)."));
    }
    if n as f64 > r.available {
        return Err(format!("Kamino has only {} {sym} left to lend right now.", text(r.available, &r)));
    }
    if n as f64 > r.borrow_limit - r.borrowed {
        return Err(format!("Kamino lends out at most {} more {sym} right now: that is its limit for this token.", text((r.borrow_limit - r.borrowed).max(0.0), &r)));
    }
    if r.block_above > 0.0 && (r.borrowed + n as f64) / (r.available + r.borrowed) > r.block_above {
        return Err(format!("Too much of Kamino's {sym} is lent out already, so this much cannot be borrowed right now."));
    }
    let mut moves = vec![(Act::Borrow, &r)];
    if let Some((s, _)) = &supply { moves.push((Act::Lend, s)); }
    let mut plan = Plan::new(http, &d, &moves).await?;
    let mut ob = d.ob.clone();
    let mut short = None;
    let (rent, blockhash) = futures::join!(rent_per_byte(http), crate::solana::latest_blockhash(http));
    if let Some((s, n)) = &supply {
        plan.prepare(Act::Lend, s, (s.mint == SOL_MINT).then_some(*n));
        let p = purse(http, &plan, s, rent).await;
        short = (p.bal < *n as f64 + p.keep as f64).then(|| format!("Not enough {}: the wallet holds {}.", s.symbol(), text(p.bal, s)));
        plan.go(Act::Lend, &d.ob, s, *n)?;
        if !ob.lent.iter().any(|x| x.0 == s.id) { ob.lent.push((s.id.clone(), 0)); }
    }
    plan.prepare(Act::Borrow, &r, None);
    plan.go(Act::Borrow, &ob, &r, n)?;
    let opening = plan.rent * rent;
    let ran = plan.run(http, &blockhash?, short.clone()).await?;
    // The dry run knows better than the estimate; the floor holds for both.
    if let Some(h) = ran.2.as_ref().and_then(Standing::health) && h < least - 0.005 {
        return Err(format!("Refused: the dry run ends with a health factor of {h:.2}, under {least}. Borrow less or add more collateral."));
    }
    let shown = ran.2.unwrap_or(after);
    let drop = (1.0 - 1.0 / shown.health().unwrap_or(f64::INFINITY)) * 100.0;
    let human = text(n as f64, &r);
    let mut o = out(&d, &r, "borrow");
    o.insert("borrow".into(), json!({ "token": sym, "amount": human, "usd": cents(usd), "apyPct": sig(r.rates().1), "rate": "variable", "feePct": sig(r.fee * 100.0), "countsTimes": factor }));
    if let Some((s, n)) = &supply {
        o.insert("supply".into(), json!({ "token": s.symbol(), "amount": text(*n as f64, s), "maxLtvPct": sig(group.map_or(s.ltv, |g| g.0) * 100.0), "liquidationThresholdPct": sig(group.map_or(s.liq, |g| g.1) * 100.0) }));
    }
    o.insert("after".into(), shown.json());
    o.insert("rentSol".into(), json!(opening as f64 / 1e9));
    let mut warnings = vec![format!("{} If your collateral falls about {drop:.0}%, it can be sold.", crate::lend::MUST_REPAY)];
    warnings.splice(0..0, short);
    o.insert("warnings".into(), json!(warnings));
    let mut notes = vec!["Variable rate: the interest changes with demand. Repay with build_repay. Watch the health factor with loan_health; under 1 the collateral is sold at a discount.".to_string()];
    if factor > 1.0 {
        notes.push(format!("Kamino counts borrowed {sym} as {factor} times its value, and the health factor here does too."));
    }
    notes.extend(sol_note(&r));
    let wallet = d.wallet.clone();
    let title = match &supply { Some((s, n)) => format!("Lend {} {} and borrow {human} {sym} on Kamino", text(*n as f64, s), s.symbol()), None => format!("Borrow {human} {sym} on Kamino") };
    Ok(finish(o, ran, &notes, &title, &wallet, a, "build_borrow"))
}

/// `build_repay` on Kamino.
pub async fn repay(http: &reqwest::Client, a: &Map<String, Value>) -> Result<Value, String> {
    let d = desk(http, a).await?;
    let want = arg(a, "token").ok_or("token is required")?;
    let owed: Vec<(&String, f64)> = d.ob.owed.iter().filter_map(|x| Some((&x.0, debt_now(d.reserves.get(&x.0)?, x.1, x.2)))).collect();
    let (r, debt) = mine(&d, &want, owed.into_iter()).ok_or_else(|| format!("This wallet owes no {} on Kamino's main market.", want.chars().take(44).collect::<String>()))?;
    let sym = r.symbol();
    let mut args = a.clone();
    args.entry("amount").or_insert(json!("max"));
    let asked = amount_of(&args, "amount", r.dec)?;
    let all = asked.is_none_or(|n| n as f64 >= debt);
    // Interest goes on until the transaction lands: a little more is set ready when all of it is paid back.
    let n = if all { (debt * 1.0002).ceil() + 2.0 } else { asked.unwrap_or(0) as f64 };
    let mut plan = Plan::new(http, &d, &[(Act::Repay, &r)]).await?;
    let (rent, blockhash) = futures::join!(rent_per_byte(http), crate::solana::latest_blockhash(http));
    plan.prepare(Act::Repay, &r, (r.mint == SOL_MINT).then_some(n as u64));
    let p = purse(http, &plan, &r, rent).await;
    let short = (p.bal < n + p.keep as f64).then(|| format!("Not enough {sym}: {} is needed and the wallet holds {}. Repay less with amount.", text(n + p.keep as f64, &r), text(p.bal, &r)));
    plan.go(Act::Repay, &d.ob, &r, if all { u64::MAX } else { n as u64 })?;
    let ran = plan.run(http, &blockhash?, short.clone()).await?;
    let mut o = out(&d, &r, "repay");
    o.insert("debtNow".into(), json!(format!("{} {sym}", text(debt.ceil(), &r))));
    o.insert("repay".into(), if all { json!("all") } else { json!(text(n, &r)) });
    o.insert("before".into(), d.now().json());
    o.insert("position".into(), json!({ "owedNow": text(debt.ceil(), &r), "walletHas": text(p.bal, &r), "canRepayNow": text((p.bal - p.keep as f64).clamp(0.0, debt.ceil()), &r), "coversAll": p.bal >= (debt * 1.0002).ceil() + 2.0 + p.keep as f64 }));
    o.insert("warnings".into(), json!(short.into_iter().collect::<Vec<_>>()));
    let title = if all { format!("Repay all {sym} on Kamino") } else { format!("Repay {} {sym} on Kamino", text(n, &r)) };
    let wallet = d.wallet.clone();
    let mut notes = vec!["Repaying raises the health factor. Collateral stays lent: take it back with build_withdraw.".to_string()];
    if all { notes.push("A little more than the debt is set ready, for the interest until it lands. What is not needed stays in the wallet.".into()); }
    Ok(finish(o, ran, &notes, &title, &wallet, &args, "build_repay"))
}

// ---- a wallet's loans ----

fn kind(tag: u64) -> &'static str {
    match tag { 1 => "Multiply", 3 => "Leverage", _ => "Lending" }
}

/// Every Kamino position of a wallet, in all of Kamino's markets.
pub async fn loans(http: &reqwest::Client, wallet: &str) -> Result<Vec<Value>, String> {
    let r = rpc(http, "getProgramAccounts", json!([KLEND, { "encoding": "base64", "filters": [{ "dataSize": OBLIGATION_BYTES }, { "memcmp": { "offset": 64, "bytes": wallet } }] }])).await?;
    let list: Vec<Obligation> = r.as_array().into_iter().flatten().take(50).filter_map(|x| {
        let d = x["account"]["data"][0].as_str().and_then(|b| base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b).ok())?;
        decode_obligation(x["pubkey"].as_str()?, &d)
    }).filter(|o| o.lent.iter().any(|x| x.1 > 0) || !o.owed.is_empty()).collect();
    if list.is_empty() {
        return Ok(vec![]);
    }
    let ids: Vec<String> = list.iter().flat_map(|o| o.lent.iter().map(|x| x.0.clone()).chain(o.owed.iter().map(|x| x.0.clone()))).collect::<BTreeSet<_>>().into_iter().collect();
    let places: Vec<String> = list.iter().map(|o| o.market.clone()).collect::<BTreeSet<_>>().into_iter().collect();
    let (reserves, markets) = futures::join!(soltx::read(http, &ids), soltx::read(http, &places));
    let mut reserves: HashMap<String, Reserve> = ids.iter().zip(reserves?).filter_map(|(id, a)| Some((id.clone(), decode_reserve(id, &a?.1)?))).collect();
    let markets: HashMap<String, Market> = places.iter().zip(markets?).filter_map(|(id, a)| Some((id.clone(), decode_market(&a?.1)?))).collect();
    // A reserve nobody touched for an hour has an old price: the market's price is taken, or none.
    let now = chrono::Utc::now().timestamp() as u64;
    let old: Vec<String> = reserves.values().filter(|r| r.price_at + 3600 < now).map(|r| r.mint.clone()).collect::<BTreeSet<_>>().into_iter().collect();
    if !old.is_empty() {
        let (_, px) = symbols_prices(http, &old).await;
        for r in reserves.values_mut().filter(|r| r.price_at + 3600 < now) {
            r.price = px.get(&r.mint).copied().unwrap_or(0.0);
        }
    }
    let mut out: Vec<Value> = list.iter().map(|o| loan_row(o, &reserves, markets.get(&o.market))).collect();
    out.retain(|r| r["suppliedUsd"].is_null() || r["suppliedUsd"].as_f64().unwrap_or(0.0) + r["borrowedUsd"].as_f64().unwrap_or(0.0) >= 0.01);
    out.sort_by(|x, y| y["suppliedUsd"].as_f64().unwrap_or(-1.0).total_cmp(&x["suppliedUsd"].as_f64().unwrap_or(-1.0)));
    Ok(out)
}

fn loan_row(o: &Obligation, reserves: &HashMap<String, Reserve>, market: Option<&Market>) -> Value {
    let group = market.and_then(|m| group_of(o, m));
    let s = standing(o, reserves, group);
    let line = |id: &String, raw: Option<f64>, rate: fn(&Reserve) -> f64| match reserves.get(id) {
        Some(r) => { let a = raw.unwrap_or(0.0) / r.unit(); json!({ "symbol": r.symbol(), "address": r.mint, "amount": sig(a), "usd": (r.price > 0.0).then(|| cents(a * r.price)), "apyPct": sig(rate(r)) }) }
        None => json!({ "reserve": id, "note": "not read right now" }),
    };
    // Plain positions of the main market are the ones the build tools work on.
    let here = o.market == MAIN && o.tag == 0 && obligation_address(&o.owner, MAIN) == o.id;
    json!({
        "chain": "Solana", "chainId": "solana", "kind": "lent", "protocol": "Kamino", "name": format!("{} {}", if o.market == MAIN { "Main market" } else { market.map_or("Kamino", |m| m.name.as_str()) }, kind(o.tag).to_lowercase()), "position": o.id, "market": o.market,
        "suppliedUsd": s.map(|s| cents(s.lent)), "borrowedUsd": s.map(|s| cents(s.owed)), "usd": s.map(|s| cents(s.lent - s.owed)),
        "healthFactor": s.and_then(|s| s.health()).map(|h| crate::pools::num((h.min(1e6) * 100.0).round() / 100.0)),
        "liquidationDropPct": s.and_then(|s| s.health()).map(|h| crate::pools::num(((1.0 - 1.0 / h).max(0.0) * 1000.0).round() / 10.0)),
        "supplied": o.lent.iter().filter(|x| x.1 > 0).map(|x| line(&x.0, reserves.get(&x.0).map(|r| x.1 as f64 * r.per_receipt()), |r| r.rates().0)).collect::<Vec<_>>(),
        "borrowed": o.owed.iter().map(|x| line(&x.0, reserves.get(&x.0).map(|r| debt_now(r, x.1, x.2)), |r| r.rates().1)).collect::<Vec<_>>(),
        "canBuild": here, "state": s.and_then(|s| s.health()).map(|h| if h < 1.0 { "can be sold off now" } else if h < 1.25 { "close to being sold off" } else { "covered" }),
    })
}

/// One row per token lent or owed, where BTB can build its withdrawal or repayment. Their worth is already in the position's own row, so it
/// is `valueUsd` here and never counted again.
pub fn receipts(loan: &Value) -> Vec<Value> {
    if loan["canBuild"] != true {
        return vec![];
    }
    let owed = loan["borrowed"].as_array().into_iter().flatten().filter(|x| x["address"].is_string()).map(|x| json!({
        "chain": "Solana", "chainId": "solana", "kind": "debt", "name": format!("{} (borrowed)", x["symbol"].as_str().unwrap_or("")), "address": x["address"], "valueUsd": x["usd"], "usd": null, "apyPct": x["apyPct"],
        "underlying": { "symbol": x["symbol"], "amount": x["amount"], "address": x["address"] },
    }));
    loan["supplied"].as_array().into_iter().flatten().filter(|x| x["address"].is_string()).map(|x| json!({
        "chain": "Solana", "chainId": "solana", "kind": "aToken", "name": format!("{} (supplied)", x["symbol"].as_str().unwrap_or("")), "address": x["address"], "valueUsd": x["usd"], "usd": null, "apyPct": x["apyPct"],
        "underlying": { "symbol": x["symbol"], "amount": x["amount"], "address": x["address"] },
    })).chain(owed).collect()
}

/// `loan_health` for a Solana wallet.
pub async fn health(http: &reqwest::Client, wallet: &str) -> Result<Value, String> {
    let l = loans(http, wallet).await?;
    let sum = |k: &str| l.iter().map(|r| r[k].as_f64()).sum::<Option<f64>>().map(cents);
    let worst = l.iter().filter_map(|r| r["healthFactor"].as_f64()).min_by(f64::total_cmp);
    Ok(json!({ "wallet": wallet, "chain": "Solana", "chainId": "solana", "protocol": "Kamino", "positions": l.len(), "collateralUsd": sum("suppliedUsd"), "debtUsd": sum("borrowedUsd"), "healthFactor": worst.map(crate::pools::num), "loans": l,
        "note": if l.is_empty() { "Nothing lent or borrowed on Kamino. Other Solana lenders are not read here." } else { "Each position stands on its own; healthFactor is the lowest of them. Under 1 the collateral can be sold. Other Solana lenders are not read here." } }))
}

#[cfg(test)]
#[path = "kamino/tests.rs"]
mod tests;
