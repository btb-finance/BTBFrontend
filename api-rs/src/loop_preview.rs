//! `loop_preview`: what a loop would be before anything is signed. A loop lends a token, borrows another against it, swaps
//! that back into the first and lends it again, on Aave V3 or on Compound V3. Prices, limits and rates are the market's
//! own, read from the chain; the swaps are real quotes with the 1% BTB fee in them, for opening and closing.
//!
//! The rules are those of the recipes `loop_open` and `loop_close`: Aave first, Compound when Aave does not allow it; the
//! E-mode is switched when more is borrowed than the normal limits allow; a loop that ends too close to its liquidation
//! is refused. The sums stand apart from the reading, so they can be checked by hand (see the tests).

use crate::ownrates::{at, with_num, Answers, COMETS};
use crate::poolsync::{hexb, sel, word_addr};
use crate::tools::{bad, opt_bool, opt_num, opt_str, Ctx, ToolError};
use alloy_primitives::U256;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

const MOST_ROUNDS: usize = 3;
const FEE: f64 = crate::swap::BTB_SWAP_FEE_BPS as f64 / 10_000.0;
/// The least health factor a loop may end with, and the least on the way (the same as in the recipes).
const END: f64 = 1.15;
const LOW: f64 = 1.05;
/// Bought a little more than owed, for the interest until it is signed.
const CUSHION: f64 = 1.001;
/// Where a loop is looked for when the caller asks for all networks.
const CHAINS: [i64; 4] = [1, 8453, 42161, 10];

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum On { Aave, Compound }

impl On {
    fn name(self) -> &'static str { if self == On::Aave { "Aave" } else { "Compound" } }
    fn full(self) -> &'static str { if self == On::Aave { "Aave V3" } else { "Compound V3" } }
    fn arg(self) -> &'static str { if self == On::Aave { "aave" } else { "compound" } }
    /// Gas of supply, borrow, repay and withdraw, measured in dry runs on Ethereum and Base (2026-12-25), the higher of
    /// the two. The swap's own gas comes with its quote.
    fn gas(self) -> [f64; 4] { if self == On::Aave { [198_000.0, 278_000.0, 149_000.0, 242_000.0] } else { [197_000.0, 137_000.0, 80_000.0, 186_000.0] } }
}
const GAS_APPROVE: f64 = 50_000.0;

// ---- the sums ----

/// A loop's size in dollars at the market's prices.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Size { supplied: f64, owed: f64 }

/// `start` dollars lent, then in each round `share` of what was lent last is borrowed and swapped back; `kept` is what is
/// left of a dollar after a swap.
fn size(start: f64, share: f64, rounds: usize, kept: f64) -> Size {
    let (mut s, mut last) = (Size { supplied: start, owed: 0.0 }, start);
    for _ in 0..rounds {
        let borrowed = last * share;
        last = borrowed * kept;
        s.owed += borrowed;
        s.supplied += last;
    }
    s
}

/// What the market lends against the collateral and at which part of its value it sells it, 0 to 1. On Aave that part is
/// the liquidation threshold; on Compound the liquidation factor, and Compound then takes the whole collateral.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Limits { ltv: f64, lt: f64 }

/// What a wallet has there already, in dollars: collateral times what it counts for, and debt.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Account { weighted: f64, room: f64, debt: f64 }

/// Under 1 the collateral can be sold. The rule is the same sum on both markets, each with its own factor:
/// collateral x factor / debt.
fn health(s: Size, l: Limits) -> f64 { s.supplied * l.lt / s.owed }

/// (lowest health factor on the way, at the end, whether the market lends each step), with what is there already.
fn walk(mut a: Account, start: f64, share: f64, rounds: usize, kept: f64, l: Limits) -> (f64, f64, bool) {
    let (mut put, mut low, mut fits) = (start, f64::INFINITY, true);
    a.weighted += put * l.lt;
    a.room += put * l.ltv;
    for _ in 0..rounds {
        a.debt += put * share;
        low = low.min(a.weighted / a.debt);
        fits &= a.debt <= a.room * 1.000_001;
        put *= share * kept;
        a.weighted += put * l.lt;
        a.room += put * l.ltv;
    }
    (low, a.weighted / a.debt, fits)
}

/// What a swap of `input` dollars costs when `output` dollars arrive: (BTB fee, price impact). Impact is counted against
/// the market's prices, which can stand a little beside those of the pools: it may be below zero on one way and above on
/// the other, and is right for both ways together.
fn swap_cost(input: f64, output: f64) -> (f64, f64) {
    let fee = output / (1.0 - FEE) * FEE;
    (fee, input - output - fee)
}

/// Rounds of withdraw, swap, repay until nothing is owed. Compound lets collateral go only while the rest would still be
/// enough for a new loan; Aave looks at the health factor. None: more than 12.
fn close_rounds(on: On, s: Size, l: Limits, kept: f64) -> Option<usize> {
    let (mut held, mut debt) = (s.supplied, s.owed);
    for n in 1..=12 {
        let hf = held * l.lt / debt;
        let floor = if hf > 1.1 { LOW } else { 1.0 + (hf - 1.0) / 2.0 };
        let by_room = if on == On::Compound { (held * l.ltv - debt * CUSHION) / l.ltv } else { f64::INFINITY };
        let out = ((held * l.lt - floor * debt) / l.lt).min(by_room).clamp(0.0, held);
        if debt * CUSHION / kept <= out * 0.97 { return Some(n); }
        if out * kept < s.owed * 0.0005 { return None; }
        held -= out;
        debt -= out * kept;
    }
    None
}

/// Yearly rates in percent: what the market pays for the collateral, what the collateral grows by itself (staking, also
/// when it is only held), the borrow rate, and what the borrowed token grows by itself.
#[derive(Clone, Copy, Debug)]
struct Rates { supply: f64, grows: f64, borrow: f64, debt_grows: f64 }

/// The whole loop in dollars, before fees, and the same money only held.
#[derive(Clone, Copy, Debug)]
struct Year { all: f64, hold: f64 }

impl Rates {
    fn year(&self, start: f64, s: Size) -> Year {
        Year { all: (s.supplied * (self.supply + self.grows) - s.owed * (self.borrow + self.debt_grows)) / 100.0, hold: start * self.grows / 100.0 }
    }
    /// The borrow rate at which the loop makes no more than holding.
    fn borrow_limit(&self, start: f64, s: Size) -> f64 {
        (s.supplied * (self.supply + self.grows) - start * self.grows) / s.owed - self.debt_grows
    }
}

impl Year {
    fn extra(&self) -> f64 { self.all - self.hold }
    /// Days until the loop has made `fees` more than holding; None: never at these rates.
    fn days_back(&self, fees: f64) -> Option<f64> { (self.extra() > 0.0).then(|| (fees / self.extra() * 365.0).max(0.0)) }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    /// Both tokens follow the same coin.
    Staked,
    /// Dollars lent, a coin borrowed.
    Short,
    /// A coin lent, dollars borrowed.
    Long,
    Other,
}

fn is_dollar(sym: &str) -> bool {
    matches!(sym.to_uppercase().replace('₮', "T").as_str(), "USDC" | "USDT" | "USDT0" | "USDT.E" | "USDC.E" | "USDBC" | "DAI" | "DAI.E" | "USDS" | "GHO" | "PYUSD" | "USDE" | "USDG" | "RLUSD" | "FRAX" | "LUSD" | "AUSD" | "USDTB" | "XDAI" | "WXDAI")
}
/// The coin a token follows.
fn coin_of(sym: &str) -> String {
    let s = sym.to_uppercase();
    ["ETH", "BTC", "AVAX", "BNB", "HYPE", "POL"].iter().find(|c| s.contains(**c)).map_or(s.clone(), |c| c.to_string())
}
/// Tokens known to stand still by themselves: holding them earns nothing.
fn is_plain(sym: &str) -> bool {
    is_dollar(sym) || matches!(sym.to_uppercase().as_str(), "WETH" | "WETH.E" | "WBTC" | "WBTC.E" | "CBBTC" | "BTC.B" | "TBTC" | "WAVAX" | "WBNB" | "WPOL" | "EURC" | "LINK" | "AAVE" | "ARB" | "OP")
}
fn kind_of(coll: &str, debt: &str) -> Kind {
    match (is_dollar(coll), is_dollar(debt)) {
        (true, false) => Kind::Short,
        (false, true) => Kind::Long,
        (false, false) if coin_of(coll) == coin_of(debt) => Kind::Staked,
        _ => Kind::Other,
    }
}

// ---- reading the markets ----

fn with(sig: &str, a: &str) -> Vec<u8> {
    let mut d = sel(sig);
    d.extend([0u8; 12]);
    d.extend(hexb(a));
    d
}
fn big(r: &Answers, i: usize, w: usize) -> Option<U256> { r.get(i)?.as_ref()?.get(32 * w..32 * w + 32).map(U256::from_be_slice) }
fn address(r: &Answers, i: usize, w: usize) -> Option<String> { r.get(i)?.as_ref().filter(|b| b.len() >= 32 * (w + 1)).map(|b| word_addr(b, w)) }
fn apy(rate: f64) -> f64 { rate.exp_m1() * 100.0 }
const YEAR: f64 = 31_536_000.0;

#[derive(Clone, Debug)]
struct Mode { id: u64, label: String, limits: Limits, bonus: f64, collateral: U256, borrowable: U256, zero: U256 }

/// What hardly ever changes on Aave on a chain.
struct Place { pool: String, oracle: String, modes: Vec<Mode> }

async fn place(http: &reqwest::Client, chain: i64) -> Result<Arc<Place>, String> {
    static KEPT: LazyLock<Mutex<HashMap<i64, (Instant, Arc<Place>)>>> = LazyLock::new(Default::default);
    if let Some((t, p)) = KEPT.lock().unwrap().get(&chain) && t.elapsed() < Duration::from_mins(30) {
        return Ok(p.clone());
    }
    let label = crate::portfolio::chain_label(chain);
    let pool = crate::loans::pools(chain).into_iter().find(|(n, _)| n == "Aave V3").map(|x| x.1).ok_or_else(|| format!("Aave is not on {label}."))?;
    let unread = || format!("Aave on {label} could not be read right now. Try again.");
    const MODES: usize = 80;
    let mut calls = vec![(pool.clone(), sel("ADDRESSES_PROVIDER()"))];
    for i in 1..=MODES as u128 {
        calls.extend(["getEModeCategoryCollateralConfig(uint8)", "getEModeCategoryCollateralBitmap(uint8)", "getEModeCategoryBorrowableBitmap(uint8)", "getEModeCategoryLabel(uint8)", "getEModeCategoryLtvzeroBitmap(uint8)"].map(|s| (pool.clone(), with_num(s, i))));
    }
    let r = crate::positions::mc(http, chain, &calls).await;
    let provider = address(&r, 0, 0).ok_or_else(unread)?;
    let mode = |k: usize| {
        let i = 1 + 5 * k;
        let lt = at(&r, i, 1).filter(|x| *x > 0.0)? / 1e4;
        let label = r[i + 3].as_ref().and_then(|b| b.get(64..64 + crate::poolsync::word_u(b, 1) as usize)).map(|b| String::from_utf8_lossy(b).to_string()).unwrap_or_default();
        // Older Aave has no list of tokens that count for nothing in a mode: then none do.
        Some(Mode { id: k as u64 + 1, label, limits: Limits { ltv: at(&r, i, 0)? / 1e4, lt }, bonus: at(&r, i, 2)? / 1e4 - 1.0, collateral: big(&r, i + 1, 0)?, borrowable: big(&r, i + 2, 0)?, zero: big(&r, i + 4, 0).unwrap_or(U256::ZERO) })
    };
    let modes = (0..MODES).filter_map(mode).collect();
    let oracle = address(&crate::positions::mc(http, chain, &[(provider, sel("getPriceOracle()"))]).await, 0, 0).ok_or_else(unread)?;
    let p = Arc::new(Place { pool, oracle, modes });
    KEPT.lock().unwrap().insert(chain, (Instant::now(), p.clone()));
    Ok(p)
}

/// `price` in dollars, from the market's own price source.
#[derive(Clone, Debug)]
struct Token { sym: String, addr: String, dec: i32, price: f64 }

/// One lending market with this pair, live, and what the wallet has in it. Amounts are in tokens.
#[derive(Clone, Debug)]
struct Venue {
    on: On,
    c: Token,
    d: Token,
    /// Why this pair cannot be opened here, whatever the amount.
    shut: Option<String>,
    normal: Limits,
    /// What is lost of the collateral that is sold, 0 to 1.
    penalty: f64,
    /// Aave: the modes in which this loan is possible, and the wallet's own.
    modes: Vec<(u64, String, Limits, f64)>,
    mode: u64,
    supply_apy: f64,
    borrow_apy: f64,
    can_put: f64,
    can_owe: f64,
    least: f64,
    /// Compound: the contract, and all WETH lent and borrowed there, to ask for the rate after this loan.
    comet: Option<(String, f64, f64)>,
    account: Account,
    supplied: f64,
    owed: f64,
}

impl Venue {
    /// (limits, penalty, mode) for borrowing `share`: the wallet's own mode when it allows this much, else the one that
    /// sells the collateral last.
    fn limits(&self, share: f64) -> Result<(Limits, f64, u64), f64> {
        let mut all = vec![(0, self.normal, self.penalty)];
        all.extend(self.modes.iter().map(|m| (m.0, m.2, m.3)));
        let most = |l: &Limits| l.ltv.min(l.lt / LOW);
        all.sort_by(|a, b| (b.0 == self.mode).cmp(&(a.0 == self.mode)).then(b.1.lt.total_cmp(&a.1.lt)));
        // A wallet in a mode that does not allow this loan leaves it, or cannot stay in it.
        all.iter().find(|m| most(&m.1) + 1e-9 >= share).map(|m| (m.1, m.2, m.0)).ok_or_else(|| all.iter().map(|m| most(&m.1)).fold(0.0, f64::max))
    }
}

/// A token's address, symbol and decimals; the chain's own coin stands for its wrapped form.
async fn token(ctx: &Ctx<'_>, chain: i64, t: &str) -> Result<Token, ToolError> {
    let t = t.trim();
    let coin = t.eq_ignore_ascii_case("native") || t.eq_ignore_ascii_case(crate::swap::native_symbol(chain));
    let a = if coin { crate::tokens::wrapped_native(chain).unwrap_or("").to_string() } else { crate::swap::resolve_token(ctx.http, ctx.tokens, t, &chain.to_string()).await? };
    if !crate::poolsync::is_addr(&a) {
        return Err(ToolError(format!("BTB found no token \"{t}\" on {}.", crate::portfolio::chain_label(chain))));
    }
    let (sym, dec, _) = crate::swap::token_meta(ctx.http, ctx.tokens, chain, &a).await.map_err(ToolError)?;
    Ok(Token { sym, addr: a.to_lowercase(), dec: dec as i32, price: 0.0 })
}

const NOBODY: &str = "0x0000000000000000000000000000000000000001";

async fn aave(http: &reqwest::Client, chain: i64, mut c: Token, mut d: Token, wallet: Option<&str>) -> Result<Venue, String> {
    let label = crate::portfolio::chain_label(chain);
    let unread = || format!("Aave on {label} could not be read right now. Try again.");
    let p = place(http, chain).await?;
    let w = wallet.unwrap_or(NOBODY);
    let mut calls: Vec<(String, Vec<u8>)> = [&c, &d].iter().flat_map(|t| [(p.pool.clone(), with("getReserveData(address)", &t.addr)), (p.oracle.clone(), with("getAssetPrice(address)", &t.addr))]).collect();
    calls.extend(["getUserAccountData(address)", "getUserEMode(address)", "getUserConfiguration(address)"].map(|s| (p.pool.clone(), with(s, w))));
    let r = crate::positions::mc(http, chain, &calls).await;
    let cfg = [big(&r, 0, 0).ok_or_else(unread)?, big(&r, 2, 0).ok_or_else(unread)?];
    for (t, k) in [(&c, cfg[0]), (&d, cfg[1])] {
        if k.is_zero() { return Err(format!("{} is not on Aave on {label}.", t.sym)); }
    }
    let bits = |k: usize, from: usize, n: usize| ((cfg[k] >> from) & ((U256::from(1u8) << n) - U256::from(1u8))).saturating_to::<u64>();
    let mut more = Vec::new();
    for (i, t) in [(0, &c), (2, &d)] {
        let (a, v) = (address(&r, i, 8).ok_or_else(unread)?, address(&r, i, 10).ok_or_else(unread)?);
        more.extend([(a.clone(), sel("totalSupply()")), (v.clone(), sel("totalSupply()")), (t.addr.clone(), with("balanceOf(address)", &a)), (a, with("balanceOf(address)", w)), (v, with("balanceOf(address)", w))]);
    }
    let m = crate::positions::mc(http, chain, &more).await;
    let ten = |t: &Token| 10f64.powi(t.dec);
    let (cn, dn) = (|i: usize| at(&m, i, 0).map(|x| x / ten(&c)).ok_or_else(unread), |i: usize| at(&m, 5 + i, 0).map(|x| x / ten(&d)).ok_or_else(unread));
    let left = |cap: u64, used: f64| if cap > 0 { (cap as f64 - used).max(0.0) } else { f64::INFINITY };
    let (can_put, can_owe) = (left(bits(0, 116, 36), cn(0)?), left(bits(1, 80, 36), dn(1)?).min(dn(2)?).min((dn(0)? - dn(1)?).max(0.0)));
    let (supplied, owed) = (cn(3)?, dn(4)?);
    let price = |i: usize, t: &Token| at(&r, i, 0).filter(|x| *x > 0.0).map(|x| x / 1e8).ok_or_else(|| format!("Aave has no price for {} right now.", t.sym));
    (c.price, d.price) = (price(1, &c)?, price(3, &d)?);
    let id = |i: usize| crate::poolsync::word_u(r[i].as_deref().unwrap_or_default(), 7) as usize;
    let (ci, di) = (id(0), id(2));
    let acc = |k: usize| at(&r, 4, k).ok_or_else(unread);
    let (mode, uses) = (at(&r, 5, 0).ok_or_else(unread)? as u64, big(&r, 6, 0).ok_or_else(unread)?);
    let normal = Limits { ltv: bits(0, 0, 16) as f64 / 1e4, lt: bits(0, 16, 16) as f64 / 1e4 };
    // A mode must allow the new loan and every loan already there.
    let fits = |m: &&Mode| m.collateral.bit(ci) && !m.zero.bit(ci) && m.borrowable.bit(di) && (0..128).all(|i| !uses.bit(2 * i) || m.borrowable.bit(i));
    let modes: Vec<_> = p.modes.iter().filter(fits).map(|m| (m.id, m.label.clone(), m.limits, m.bonus)).collect();
    let flag = |k: usize, b: usize| bits(k, b, 1) == 1;
    let best = modes.iter().map(|m| m.2.ltv).fold(normal.ltv, f64::max);
    let shut = if !flag(0, 56) || flag(0, 57) || flag(0, 60) { Some(format!("Aave on {label} takes no new {} right now.", c.sym)) }
        else if !flag(1, 56) || flag(1, 57) || flag(1, 60) || !flag(1, 58) { Some(format!("{} cannot be borrowed on Aave on {label} right now.", d.sym)) }
        else if best < 0.01 { Some(format!("Aave on {label} does not lend against {} right now.", c.sym)) }
        else if bits(0, 212, 40) > 0 && !flag(1, 61) { Some(format!("Aave on {label} does not lend {} against {}.", d.sym, c.sym)) }
        else { None };
    // What stands there already, counted in the mode it is in now.
    let own = p.modes.iter().find(|m| m.id == mode && m.collateral.bit(ci)).map_or(normal, |m| m.limits);
    let idle = if uses.bit(2 * ci + 1) { 0.0 } else { supplied * c.price };
    let account = Account { weighted: acc(0)? / 1e8 * acc(3)? / 1e4 + idle * own.lt, room: acc(0)? / 1e8 * acc(4)? / 1e4 + idle * own.ltv, debt: acc(1)? / 1e8 };
    let rate = |i: usize, w: usize| at(&r, i, w).map(|x| apy(x / 1e27)).ok_or_else(unread);
    Ok(Venue {
        on: On::Aave, shut, normal, penalty: (bits(0, 32, 16) as f64 / 1e4 - 1.0).max(0.0), modes, mode, supply_apy: rate(0, 2)?, borrow_apy: rate(2, 4)?,
        can_put, can_owe, least: 0.0, comet: None, account, supplied, owed, c, d,
    })
}

async fn compound(http: &reqwest::Client, chain: i64, mut c: Token, mut d: Token, wallet: Option<&str>) -> Result<Venue, String> {
    let label = crate::portfolio::chain_label(chain);
    let unread = || format!("Compound on {label} could not be read right now. Try again.");
    let all: Vec<&str> = COMETS.iter().filter(|x| x.0 == chain).map(|x| x.1).collect();
    if all.is_empty() { return Err(format!("Compound is not on {label}.")); }
    let r = crate::positions::mc(http, chain, &all.iter().map(|m| (m.to_string(), sel("baseToken()"))).collect::<Vec<_>>()).await;
    if r.iter().any(Option::is_none) { return Err(unread()); }
    let m = (0..all.len()).find(|&i| address(&r, i, 0).as_deref() == Some(&d.addr)).map(|i| all[i].to_lowercase()).ok_or_else(|| format!("Compound on {label} does not lend {}.", d.sym))?;
    let w = wallet.unwrap_or(NOBODY);
    let of = |d: Vec<u8>| (m.clone(), d);
    let head = ["numAssets()", "baseTokenPriceFeed()", "baseBorrowMin()", "isSupplyPaused()", "isWithdrawPaused()", "getUtilization()", "totalSupply()", "totalBorrow()"];
    let mut calls: Vec<_> = head.iter().map(|s| of(sel(s))).collect();
    calls.extend([of(with("borrowBalanceOf(address)", w)), of(with("balanceOf(address)", w)), (d.addr.clone(), with("balanceOf(address)", &m))]);
    let r = crate::positions::mc(http, chain, &calls).await;
    let g = |i: usize| at(&r, i, 0).ok_or_else(unread);
    let info = crate::positions::mc(http, chain, &(0..g(0)? as u128).map(|i| of(with_num("getAssetInfo(uint8)", i))).collect::<Vec<_>>()).await;
    if info.iter().any(Option::is_none) { return Err(unread()); }
    // AssetInfo: 1 asset, 2 price feed, 3 scale, 4 borrow factor, 5 liquidation factor, 6 what is given for it then, 7 cap.
    let k = (0..info.len()).find(|&i| address(&info, i, 1).as_deref() == Some(&c.addr)).ok_or_else(|| format!("Compound on {label} does not take {} for a loan in {}.", c.sym, d.sym))?;
    let mut q = vec![of(with("getPrice(address)", &address(&r, 1, 0).ok_or_else(unread)?)), of(with_num("getBorrowRate(uint256)", g(5)? as u128)), of(with("totalsCollateral(address)", &c.addr))];
    // The whole account counts, so every collateral of the wallet is read; without a wallet only this one.
    let seen: Vec<usize> = if wallet.is_some() { (0..info.len()).collect() } else { vec![k] };
    for &i in &seen {
        q.extend([of(with("userCollateral(address,address)", w).into_iter().chain([0u8; 12]).chain(hexb(&address(&info, i, 1).unwrap_or_default())).collect()), of(with("getPrice(address)", &address(&info, i, 2).ok_or_else(unread)?))]);
    }
    let key = (chain, d.addr.clone());
    let (p, usd) = futures::join!(crate::positions::mc(http, chain, &q), crate::portfolio::prices(http, std::slice::from_ref(&key)));
    let g2 = |i: usize| at(&p, i, 0).ok_or_else(unread);
    // The market counts in the token it lends; its dollar price is only for showing.
    let base = g2(0)?;
    d.price = *usd.get(&key).ok_or_else(|| format!("The dollar price of {} could not be read right now. Try again.", d.sym))?;
    let mut account = Account { debt: g(8)? / 10f64.powi(d.dec) * d.price, ..Default::default() };
    let f = |i: usize, w: usize| at(&info, i, w).ok_or_else(unread);
    let mut supplied = 0.0;
    for (n, &i) in seen.iter().enumerate() {
        let (held, px) = (g2(3 + 2 * n)? / f(i, 3)?, g2(4 + 2 * n)? / base * d.price);
        if i == k { (supplied, c.price) = (held, px); }
        account.weighted += held * px * f(i, 5)? / 1e18;
        account.room += held * px * f(i, 4)? / 1e18;
    }
    if c.price <= 0.0 { return Err(format!("Compound has no price for {} right now.", c.sym)); }
    let normal = Limits { ltv: f(k, 4)? / 1e18, lt: f(k, 5)? / 1e18 };
    let shut = if g(3)? > 0.0 || g(4)? > 0.0 { Some(format!("Compound has paused this market on {label} right now.")) }
        else if g(9)? > 0.0 { Some(format!("Your wallet lends {} in this Compound market. Borrowing would take that out first, so withdraw it before you start.", d.sym)) }
        else if normal.ltv < 0.01 { Some(format!("Compound on {label} does not lend against {} right now.", c.sym)) }
        else { None };
    let ten = 10f64.powi(d.dec);
    Ok(Venue {
        on: On::Compound, shut, normal, penalty: 1.0 - f(k, 6)? / 1e18, modes: vec![], mode: 0,
        // Compound pays nothing for collateral.
        supply_apy: 0.0, borrow_apy: apy(g2(1)? / 1e18 * YEAR), can_put: (f(k, 7)? / f(k, 3)? - g2(2)? / f(k, 3)?).max(0.0), can_owe: g(10)? / ten, least: g(2)? / ten,
        comet: Some((m, g(6)?, g(7)?)), account, supplied, owed: g(8)? / ten, c, d,
    })
}

async fn venue(http: &reqwest::Client, on: On, chain: i64, c: Token, d: Token, wallet: Option<&str>) -> Result<Venue, String> {
    if on == On::Aave { Box::pin(aave(http, chain, c, d, wallet)).await } else { Box::pin(compound(http, chain, c, d, wallet)).await }
}

/// What a token grows by itself in a year, in percent. None: not known.
async fn growth(ctx: &Ctx<'_>, sym: &str) -> Option<f64> {
    if is_plain(sym) { return Some(0.0); }
    let a = json!({ "token": sym });
    let r = crate::rates::staking_rates(a.as_object()?, ctx.rates, ctx.http).await.ok()?;
    let is = |v: &Value| v.as_str().is_some_and(|x| x.eq_ignore_ascii_case(sym));
    r["staking"].as_array()?.iter().find(|x| is(&x["token"]) || x["alsoTradesAs"].as_array().is_some_and(|l| l.iter().any(is)))?["stakingApyPct"].as_f64()
}

/// Why this loop cannot be opened here, in one plain sentence. `s` is its size at a kept share a little under the real one.
fn refused(v: &Venue, label: &str, start: f64, share: f64, rounds: usize, kept: f64) -> Option<String> {
    if let Some(x) = &v.shut { return Some(x.clone()); }
    let (cs, ds, on) = (&v.c.sym, &v.d.sym, v.on.name());
    let (l, _, mode) = match v.limits(share) {
        Ok(x) => x,
        Err(most) => return Some(format!("{on} on {label} safely lends at most {}% of {cs} in {ds}. Borrow less each round.", text_pct((most * 1000.0).floor() / 10.0))),
    };
    let loan = if v.account.debt > 0.01 { format!(" You already owe {} on {on}, and that counts.", crate::preview::usd(v.account.debt)) } else { String::new() };
    let mut a = v.account;
    // What is there already counts by the limits of the mode the loop runs in.
    let was = v.modes.iter().find(|m| m.0 == v.mode).map_or(v.normal, |m| m.2);
    if mode != v.mode { a.weighted += v.supplied * v.c.price * (l.lt - was.lt); a.room += v.supplied * v.c.price * (l.ltv - was.ltv); }
    let (low, end, fits) = walk(a, start, share, rounds, kept, l);
    if !fits { return Some(format!("This is more than {on} lends.{loan} Borrow less each round.")); }
    if low < LOW || end < END { return Some(format!("Too close to being liquidated.{loan} Borrow less each round.")); }
    let s = size(start, share, rounds, kept);
    let (put, owe) = (s.supplied / v.c.price, s.owed / v.d.price);
    if put > v.can_put { return Some(format!("{on} on {label} takes only {} more {cs}, and this loop lends {}.", text(v.can_put), text(put))); }
    if owe > v.can_owe { return Some(format!("{on} on {label} has only {} {ds} left to lend, and this loop borrows {}.", text(v.can_owe), text(owe))); }
    let first = v.owed + start * share / v.d.price;
    if first < v.least { return Some(format!("{on} on {label} lends at least {} {ds}. Start with about {} {cs} or more.", text(v.least), text((v.least - v.owed) * v.d.price / share / v.c.price * 1.01))); }
    None
}

/// The networks where this loop can be opened with this amount, each with its market or the reason. Kept 30 seconds.
async fn networks(ctx: &Ctx<'_>, coll: &str, debt: &str, amount: f64, share: f64, rounds: usize, kept: f64, ons: &[On]) -> Vec<Value> {
    type Kept = HashMap<(i64, On, String), (Instant, Result<Venue, String>)>;
    static KEPT: LazyLock<Mutex<Kept>> = LazyLock::new(Default::default);
    let one = async |chain: i64| {
        let label = crate::portfolio::chain_label(chain);
        let mut out = json!({ "chain": crate::tokens::chain_name(chain), "chainName": label, "possible": false, "protocol": null, "reason": null });
        let (Ok(c), Ok(d)) = futures::join!(token(ctx, chain, coll), token(ctx, chain, debt)) else { out["reason"] = json!(format!("{coll} or {debt} is not on {label}.")); return out };
        for &on in ons {
            let key = (chain, on, format!("{}{}", c.addr, d.addr));
            let had = KEPT.lock().unwrap().get(&key).filter(|x| x.0.elapsed() < Duration::from_secs(30)).map(|x| x.1.clone());
            let v = match had {
                Some(v) => v,
                None => {
                    let v = venue(ctx.http, on, chain, c.clone(), d.clone(), None).await;
                    let mut k = KEPT.lock().unwrap();
                    k.retain(|_, x| x.0.elapsed() < Duration::from_secs(30));
                    k.insert(key, (Instant::now(), v.clone()));
                    v
                }
            };
            match v.map(|v| refused(&v, &label, amount * v.c.price, share, rounds, kept)) {
                Ok(None) => { out["possible"] = json!(true); out["protocol"] = json!(on.full()); out["reason"] = Value::Null; return out }
                // The last market looked at is the one that came closest.
                Ok(Some(why)) | Err(why) => out["reason"] = json!(why),
            }
        }
        out
    };
    futures::future::join_all(CHAINS.map(one)).await
}

// ---- the answer ----

fn n(x: f64, places: i32) -> Value {
    let p = 10f64.powi(places);
    crate::pools::num((x * p).round() / p)
}
fn r1(x: f64) -> Value { n(x, 1) }
fn r2(x: f64) -> Value { n(x, 2) }
/// Six digits that count: 0.000123457, 1.23457, 2176.
fn sig(x: f64) -> Value {
    if x == 0.0 || !x.is_finite() { crate::pools::num(x) } else { n(x, (5 - x.abs().log10().floor() as i32).clamp(0, 12)) }
}
fn text(x: f64) -> String {
    if x == 0.0 { return "0".into(); }
    crate::pools::num_text(n(x, (3 - x.abs().log10().floor() as i32).clamp(0, 12)).as_f64().unwrap_or(0.0))
}
fn text_pct(x: f64) -> String { crate::pools::num_text((x * 100.0).round() / 100.0) }
fn days_text(d: f64) -> String {
    let d = d.ceil().max(1.0);
    if d < 1.5 { "About 1 day".into() } else if d < 730.0 { format!("About {d:.0} days") } else { format!("About {:.0} years", d / 365.0) }
}

/// One way through a swap, from a real quote: what is left of a dollar, and its gas.
#[derive(Clone, Copy, Debug)]
struct Leg { kept: f64, gas: f64 }

/// Kept for 30 seconds, so changing the rounds asks nothing again. Asked again, `tries` times in all, when the quote service is busy.
async fn leg(http: &reqwest::Client, chain: i64, from: &Token, to: &Token, usd: f64, tries: u64) -> Option<Leg> {
    type Kept = HashMap<(i64, String, String), (Instant, f64, f64)>;
    static KEPT: LazyLock<Mutex<Kept>> = LazyLock::new(Default::default);
    /// When the quote service last said it was asked too often: it allows 20 questions in 10 seconds, for all of BTB.
    static BUSY: Mutex<Option<Instant>> = Mutex::new(None);
    // Six digits that count are enough of an amount, and the same question then has the same name.
    let tokens = sig(usd / from.price).as_f64().unwrap_or(0.0);
    let raw = format!("{:.0}", tokens * 10f64.powi(from.dec));
    if raw == "0" { return None; }
    let price = to.price / from.price / tokens;
    let key = (chain, format!("{}{}", from.addr, to.addr), raw.clone());
    if let Some((t, out, gas)) = KEPT.lock().unwrap().get(&key).copied() && t.elapsed() < Duration::from_secs(30) {
        return Some(Leg { kept: out * price, gas });
    }
    // Rounds that are only compared leave the room to those who need a price now.
    if tries == 1 && BUSY.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_secs(10)) { return None; }
    for go in 0..tries {
        if go > 0 { tokio::time::sleep(Duration::from_secs(go)).await; }
        // Routes as the real loop uses them: without market maker quotes, which do not hold for several steps in a row.
        let q = match crate::swap::steady(String::new(), crate::swap::kyber_quote(http, chain, &from.addr, &to.addr, &raw, to.dec as u32, from.dec as u32, Some(crate::swap::BTB_SWAP_FEE_BPS))).await {
            Ok(q) => q,
            Err(e) => {
                if e.contains("429") { *BUSY.lock().unwrap() = Some(Instant::now()); }
                tracing::warn!(chain, from = %from.sym, to = %to.sym, "loop quote: {e}");
                continue;
            }
        };
        let out = q.amount_out.parse::<f64>().ok()? / 10f64.powi(to.dec);
        let gas = q.route_summary["gas"].as_str().and_then(|x| x.parse().ok()).or_else(|| q.route_summary["gas"].as_f64())?;
        if out <= 0.0 { return None; }
        let mut k = KEPT.lock().unwrap();
        k.retain(|_, x| x.0.elapsed() < Duration::from_secs(30));
        k.insert(key, (Instant::now(), out, gas));
        return Some(Leg { kept: out * price, gas });
    }
    None
}

/// Everything the sums need, once read.
struct Terms {
    on: On,
    kind: Kind,
    start: f64,
    share: f64,
    limits: Limits,
    coll: (String, f64),
    debt: (String, f64),
    /// By rounds: more borrowed can mean a higher rate. None: the growth of a token is not known.
    rates: Option<[Rates; MOST_ROUNDS]>,
    /// Dollars for one unit of gas.
    gas: Option<f64>,
    slip: f64,
}

struct Loop { rounds: usize, s: Size, health: f64, year: Option<Year>, open: Option<(f64, f64)>, close: Option<(f64, f64)>, open_gas: Option<f64>, close_gas: Option<f64>, close_rounds: Option<usize> }

impl Loop {
    fn fees(&self) -> Option<f64> {
        let (a, b) = (self.open?, self.close?);
        Some(a.0 + b.0 + (a.1 + b.1).max(0.0) + self.open_gas? + self.close_gas?)
    }
}

impl Terms {
    fn work(&self, rounds: usize, open: Option<Leg>, close: Option<Leg>) -> Loop {
        // Without a quote the size is shown with the fee alone, and the costs as not known.
        let s = size(self.start, self.share, rounds, open.map_or(1.0 - FEE, |l| l.kept));
        let k = rounds as f64;
        let back = close_rounds(self.on, s, self.limits, close.map_or(1.0 - FEE, |l| l.kept) * (1.0 - self.slip));
        let [supply, borrow, repay, withdraw] = self.on.gas();
        Loop {
            rounds, s, health: health(s, self.limits),
            year: self.rates.map(|r| r[rounds - 1].year(self.start, s)),
            open: open.map(|l| swap_cost(s.owed, s.owed * l.kept)),
            close: close.map(|l| swap_cost(s.owed / l.kept, s.owed)),
            open_gas: self.gas.zip(open).map(|(g, l)| g * (GAS_APPROVE + supply + k * (borrow + 2.0 * GAS_APPROVE + l.gas + supply))),
            close_gas: self.gas.zip(close).zip(back).map(|((g, l), k)| g * (withdraw + k as f64 * (withdraw + 2.0 * GAS_APPROVE + l.gas + repay))),
            close_rounds: back,
        }
    }

    /// (price now, price at which the collateral is sold, its unit, whether it is reached by rising).
    fn line(&self, health: f64) -> (f64, f64, String, bool) {
        match self.kind {
            Kind::Short => (self.debt.1, self.debt.1 * health, format!("USD per {}", self.debt.0), true),
            Kind::Long => (self.coll.1, self.coll.1 / health, format!("USD per {}", self.coll.0), false),
            _ => { let now = self.coll.1 / self.debt.1; (now, now / health, format!("{} per {}", self.debt.0, self.coll.0), false) }
        }
    }
    fn distance(&self, health: f64) -> f64 {
        let (now, then, _, _) = self.line(health);
        (then / now - 1.0).abs() * 100.0
    }

    /// The coin whose dollar price moves, what a move of `by` (0.1: up 10%) does by the price alone, and the health then.
    fn moved(&self, s: Size, by: f64) -> (String, f64, f64) {
        let (c, d) = match self.kind { Kind::Staked => (1.0, 1.0), Kind::Short => (0.0, 1.0), _ => (1.0, 0.0) };
        let coin = coin_of(if self.kind == Kind::Short { &self.debt.0 } else { &self.coll.0 });
        let then = Size { supplied: s.supplied * (1.0 + c * by), owed: s.owed * (1.0 + d * by) };
        (coin, (then.supplied - then.owed) - (s.supplied - s.owed), health(then, self.limits))
    }
    fn move_json(&self, l: &Loop, by: f64) -> Value {
        let (coin, usd, h) = self.moved(l.s, by);
        json!({ "coin": coin, "movePct": r1(by * 100.0), "resultUsd": r2(usd), "resultPct": r1(usd / self.start * 100.0), "healthFactor": r2(h), "liquidated": h < 1.0 })
    }

    fn row(&self, l: &Loop, allowed: bool) -> Value {
        let fees = l.fees();
        json!({
            "rounds": l.rounds, "possible": allowed, "suppliedUsd": r2(l.s.supplied), "owedUsd": r2(l.s.owed), "leverage": r2(l.s.supplied / self.start), "healthFactor": r2(l.health),
            "liquidationPrice": sig(self.line(l.health).1), "liquidationDistancePct": r1(self.distance(l.health)),
            "netApyPct": l.year.map(|y| r2(y.all / self.start * 100.0)), "feesUsd": fees.map(r2),
            "firstYearAfterFeesUsd": l.year.zip(fees).map(|(y, f)| r2(y.extra() - f)), "daysToEarnBackFees": l.year.zip(fees).and_then(|(y, f)| y.days_back(f)).map(|d| n(d.ceil(), 0)),
        })
    }

    /// One short sentence on what really ends this loop.
    fn risk(&self, l: &Loop, penalty: f64) -> String {
        let (c, d, on) = (&self.coll.0, &self.debt.0, self.on.name());
        let sold = if self.on == On::Compound { format!("{on} sells all your {c} and about {}% of its value is lost", text_pct(penalty * 100.0)) } else { format!("{on} sells part of your {c} at a loss of about {}%", text_pct(penalty * 100.0)) };
        match self.kind {
            Kind::Staked => {
                // Aave's source for wstETH is "wstETH / stETH(ETH) / USD": Lido's rate times the ETH price.
                let why = if c.eq_ignore_ascii_case("wstETH") && self.on == On::Aave { "Aave uses Lido's own rate for wstETH, so a market dip does not liquidate you. ".to_string() } else { String::new() };
                match self.rates.map(|r| (r[l.rounds - 1].borrow, r[l.rounds - 1].borrow_limit(self.start, l.s))) {
                    Some((now, max)) if max > now => format!("{why}Watch the {d} borrow rate: {}% now. Above {}%, just holding {c} pays more.", text_pct(now), text_pct(max)),
                    Some((now, max)) => format!("{why}The real risk is the {d} borrow rate: at {}% it is already above the {}% this loop can bear.", text_pct(now), text_pct(max.max(0.0))),
                    None => format!("{why}The real risk is the {d} borrow rate, which can rise at any time."),
                }
            }
            Kind::Short => format!("If {} rises to the liquidation price, {sold}.", coin_of(d)),
            Kind::Long => format!("If {} falls to the liquidation price, {sold}.", coin_of(c)),
            Kind::Other => format!("If {c} falls to the liquidation price, {sold}."),
        }
    }
}

struct Ask { chain: i64, coll: String, debt: String, amount_in: Option<String>, amount: Option<f64>, rounds: usize, ltv_pct: f64, slippage: f64, wallet: Option<String>, ons: Vec<On>, everywhere: bool }

fn ask(a: &Map<String, Value>) -> Result<Ask, ToolError> {
    let chain_in = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required"))?;
    let chain = crate::lite::token_chain_id(&chain_in).ok_or_else(|| ToolError(format!("Unknown chain \"{chain_in}\".")))?;
    let wallet = opt_str(a, "wallet")?.map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty());
    if wallet.as_ref().is_some_and(|w| !crate::poolsync::is_addr(w)) { return Err(bad("wallet must be a 0x address.")); }
    let need = |k: &str, hint: &str| opt_str(a, k).and_then(|x| x.filter(|x| !x.trim().is_empty()).ok_or_else(|| bad(format!("{k} is required ({hint})"))));
    let (coll, debt) = (need("collateral", "what to lend, e.g. \"wstETH\"")?, need("debt", "what to borrow, e.g. \"WETH\"")?);
    let amount_in = opt_str(a, "amount")?.map(|x| x.trim().to_string());
    if amount_in.is_none() && wallet.is_none() { return Err(bad("amount is required (of the collateral)")); }
    let amount = match &amount_in {
        Some(x) if crate::builders::is_decimal(x) => Some(x.parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| bad("amount must be above 0"))?),
        Some(_) => return Err(bad("amount must be a plain number")),
        None => None,
    };
    let rounds = opt_num(a, "rounds")?.unwrap_or(1.0);
    if rounds.fract() != 0.0 || !(1.0..=MOST_ROUNDS as f64).contains(&rounds) { return Err(bad(format!("rounds must be 1 to {MOST_ROUNDS}"))); }
    let ltv_pct = opt_num(a, "ltvPct")?.unwrap_or(50.0);
    if !(1.0..=97.0).contains(&ltv_pct) { return Err(bad("ltvPct (how much to borrow each round) must be between 1 and 97")); }
    let slippage = opt_num(a, "slippageBps")?.unwrap_or(50.0);
    if !(1.0..=1000.0).contains(&slippage) { return Err(bad("slippageBps must be 1 to 1000")); }
    let ons = match opt_str(a, "protocol")?.map(|p| p.trim().to_lowercase()).as_deref() {
        None | Some("") => vec![On::Aave, On::Compound],
        Some(p) if p.starts_with("aave") => vec![On::Aave],
        Some(p) if p.starts_with("compound") => vec![On::Compound],
        _ => return Err(bad("protocol must be aave or compound")),
    };
    Ok(Ask { chain, coll, debt, amount_in, amount, rounds: rounds as usize, ltv_pct, slippage, wallet, ons, everywhere: opt_bool(a, "allNetworks")? == Some(true) })
}

pub async fn loop_preview(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let http = ctx.http;
    let q = ask(a)?;
    let (chain, label, share, wallet) = (q.chain, crate::portfolio::chain_label(q.chain), q.ltv_pct / 100.0, q.wallet.as_deref());
    let (c, d) = futures::join!(token(ctx, chain, &q.coll), token(ctx, chain, &q.debt));
    let (c, d) = (c?, d?);
    if c.addr == d.addr { return Err(bad("collateral and debt must be two different tokens")); }
    let kind = kind_of(&c.sym, &d.sym);
    // A little less than the fee alone leaves, for the price impact; the recipes count with the slippage in the same place.
    let kept = (1.0 - FEE) * (1.0 - q.slippage / 10_000.0);
    // The wallet's loans are looked up in both markets, so a loop can be closed whichever it is in.
    let look: &[On] = if wallet.is_some() { &[On::Aave, On::Compound] } else { &q.ons };
    let seen = futures::future::join_all(look.iter().map(|&on| { let (c, d) = (c.clone(), d.clone()); async move { (on, venue(http, on, chain, c, d, wallet).await) } }));
    let held = async { match wallet { Some(w) => at(&crate::positions::mc(http, chain, &[(c.addr.clone(), with("balanceOf(address)", w))]).await, 0, 0).map(|x| x / 10f64.powi(c.dec)), None => None } };
    let all = async { match q.amount { Some(x) if q.everywhere => networks(ctx, &c.sym, &d.sym, x, share, q.rounds, kept, &q.ons).await, _ => vec![] } };
    let (seen, held, all) = futures::join!(seen, held, all);

    let mut r = json!({
        "possible": true, "chain": crate::tokens::chain_name(chain), "chainId": chain, "chainName": label, "protocol": null,
        "kind": match kind { Kind::Staked => "staked", Kind::Short => "short", Kind::Long => "long", Kind::Other => "other" },
        "args": { "collateral": c.sym, "debt": d.sym, "amount": q.amount_in, "rounds": q.rounds, "ltvPct": crate::pools::num(q.ltv_pct), "slippageBps": crate::pools::num(q.slippage) },
        "dataAsOf": crate::tools::iso(chrono::Utc::now().timestamp_millis() as f64),
    });
    if !all.is_empty() { r["networks"] = json!(all); }
    if let Some(w) = wallet {
        // Only where this collateral covers this debt: a little of a token beside a large loan is not a loop.
        let loans: Vec<Value> = seen.iter().filter_map(|(on, v)| v.as_ref().ok().map(|v| (on, v))).filter(|(_, v)| v.owed > 0.0 && v.supplied * v.c.price >= v.owed * v.d.price).map(|(on, v)| json!({
            "protocol": on.full(), "supplied": sig(v.supplied), "owed": sig(v.owed), "healthFactor": r2(v.account.weighted / v.account.debt),
            "closeArgs": { "collateral": c.sym, "debt": d.sym, "protocol": on.arg() },
        })).collect();
        let missing: Vec<&str> = seen.iter().filter_map(|(_, v)| v.as_ref().err()).filter(|e| e.contains("could not be read")).map(String::as_str).collect();
        r["wallet"] = json!({ "address": w, "holds": held.map(sig), "loops": loans, "notRead": missing });
    }
    let Some(amount) = q.amount else { return Ok(r) };

    // Aave first, Compound when Aave does not allow it.
    let (mut why, mut closed): (Vec<String>, Vec<String>) = Default::default();
    let mut found = None;
    for (_, v) in seen.into_iter().filter(|x| q.ons.contains(&x.0)) {
        match v.map(|v| (refused(&v, &label, amount * v.c.price, share, q.rounds, kept), v)) {
            Ok((None, v)) => { found = Some(v); break }
            Ok((Some(x), v)) if v.shut.is_none() => why.push(x),
            Ok((Some(x), _)) | Err(x) => closed.push(x),
        }
    }
    let Some(v) = found else {
        // A market that takes the pair but not this amount is what the person can act on.
        r["possible"] = json!(false);
        r["reason"] = json!(if why.is_empty() { closed } else { why }.join(" "));
        return Ok(r);
    };
    let (limits, penalty, mode) = v.limits(share).map_err(|_| ToolError("This loop is not possible.".into()))?;
    let start = amount * v.c.price;
    r["protocol"] = json!(v.on.full());
    r["args"]["protocol"] = json!(v.on.arg());

    // The swaps of all rounds hit the same pools right after one another, so each way is asked as one swap of the whole.
    let coin = crate::tokens::wrapped_native(chain).map(|w| (chain, w.to_lowercase()));
    let coins: Vec<_> = coin.iter().cloned().collect();
    let owes = move |k: usize| size(start, share, k, 1.0 - FEE).owed;
    let (vc, vd) = (&v.c, &v.d);
    // The chosen rounds first: the quote service allows few questions at once, and the other two are only to compare.
    let both = |k: usize, tries: u64| async move { let o = owes(k); futures::join!(leg(http, chain, vd, vc, o, tries), leg(http, chain, vc, vd, o / (1.0 - FEE), tries)) };
    let legs = async {
        let first = both(q.rounds, 4).await;
        futures::future::join_all((1..=MOST_ROUNDS).map(|k| async move { if k == q.rounds { first } else { both(k, 1).await } })).await
    };
    // Compound says itself what the rate is once this much more is borrowed.
    let after = async {
        let Some((m, lent, out)) = &v.comet else { return [Some(v.borrow_apy); MOST_ROUNDS] };
        let ten = 10f64.powi(v.d.dec);
        let calls: Vec<_> = (1..=MOST_ROUNDS).map(|k| (m.clone(), with_num("getBorrowRate(uint256)", ((out + owes(k) / v.d.price * ten) / lent * 1e18) as u128))).collect();
        let r = crate::positions::mc(http, chain, &calls).await;
        std::array::from_fn(|i| at(&r, i, 0).map(|x| apy(x / 1e18 * YEAR)))
    };
    let (legs, gp, px, gc, gd, after) = futures::join!(legs, crate::bundle::gas_price(http, chain), crate::portfolio::prices(http, &coins), growth(ctx, &c.sym), growth(ctx, &d.sym), after);
    let rates = gc.zip(gd).filter(|_| after.iter().all(Option::is_some)).map(|(g, dg)| after.map(|b| Rates { supply: v.supply_apy, grows: g, borrow: b.unwrap_or(v.borrow_apy), debt_grows: dg }));
    let t = Terms {
        on: v.on, kind, start, share, limits, coll: (v.c.sym.clone(), v.c.price), debt: (v.d.sym.clone(), v.d.price), rates,
        gas: gp.filter(|g| *g > 0.0).zip(coin.and_then(|k| px.get(&k).copied())).map(|(g, p)| g / 1e18 * p), slip: q.slippage / 10_000.0,
    };
    let loops: Vec<Loop> = (1..=MOST_ROUNDS).map(|k| t.work(k, legs[k - 1].0, legs[k - 1].1)).collect();
    let l = &loops[q.rounds - 1];

    let (now, price, unit, rises) = t.line(l.health);
    let fees = l.fees();
    let extra = l.year.zip(fees).map(|(y, f)| y.extra() - f);
    let back = l.year.zip(fees).map(|(y, f)| y.days_back(f));
    let than = format!("than just holding {}", c.sym);
    let mut warnings: Vec<String> = Vec::new();
    // One line that says it all, and the first year in a sentence of its own.
    let coin = coin_of(if kind == Kind::Short { &d.sym } else { &c.sym });
    let headline = match (kind, extra) {
        (Kind::Short, _) => format!("Loses money when {coin} rises"),
        (Kind::Long, _) => format!("Loses money when {coin} falls"),
        (Kind::Other, _) => format!("Loses money when {} falls against {}", c.sym, d.sym),
        (_, Some(_)) if back == Some(None) => "Never earns its fees back".into(),
        (_, Some(x)) if x < 0.0 => format!("Makes less than holding {}", c.sym),
        (_, Some(_)) => format!("Makes more than holding {}", c.sym),
        _ => "The result is not known right now".into(),
    };
    let verdict = extra.map(|x| {
        let (usd, less) = (crate::preview::usd(x), x < 0.0);
        if kind == Kind::Staked { format!("{usd} {} {than} in the first year, fees included.", if less { "less" } else { "more" }) }
        else if less { format!("If the price stays where it is, this costs {usd} in the first year, fees included.") }
        else { format!("If the price stays where it is, this makes {usd} in the first year, after fees.") }
    });
    if l.health < 1.25 { warnings.push(format!("Very little room: a move of {}% liquidates it.", text_pct((t.distance(l.health) * 10.0).round() / 10.0))); }
    if fees.is_none() { warnings.push("Not every fee could be read right now, so the full cost is not known. Try again in a moment.".into()); }
    if l.year.is_none() { warnings.push("The yearly rates could not be read right now, so the yearly result is not known.".into()); }
    if l.close_rounds.is_none_or(|k| k > MOST_ROUNDS) { warnings.push("Closing this takes many steps, because little can be taken out at a time. Borrow less each round.".into()); }
    let owe = l.s.owed / v.d.price;
    if owe > v.can_owe * 0.05 { warnings.push(format!("This borrows {}% of the {} that is left, so the borrow rate goes up.", text_pct((owe / v.can_owe * 1000.0).round() / 10.0), d.sym)); }
    if held.is_some_and(|h| h < amount) { warnings.push(if held == Some(0.0) { format!("You have no {} on this network yet.", c.sym) } else { format!("You have {} {}, less than this loop needs.", text(held.unwrap_or(0.0)), c.sym) }); }
    if wallet.is_some() {
        let after = (v.account.weighted + l.s.supplied * limits.lt) / (v.account.debt + l.s.owed);
        r["wallet"]["healthFactorAfter"] = r2(after);
        if v.account.debt > 0.01 { warnings.push(format!("You already have a loan on {} here. Both count as one: the health factor together would be about {}, and under 1 collateral is sold.", v.on.name(), text_pct(after))); }
    }
    let part = |x: Option<(f64, f64)>, gas: Option<f64>, k: Option<usize>| json!({ "btbFeeUsd": x.map(|x| r2(x.0)), "priceImpactUsd": x.map(|x| r2(x.1)), "networkUsd": gas.map(r2), "swaps": k });
    let mode_label = v.modes.iter().find(|m| m.0 == mode).map(|m| m.1.clone());
    let used = t.rates.map(|x| x[q.rounds - 1]);
    let more = json!({
        "supplied": { "token": c.sym, "amount": sig(l.s.supplied / v.c.price), "usd": r2(l.s.supplied) },
        "owed": { "token": d.sym, "amount": sig(owe), "usd": r2(l.s.owed) },
        "startUsd": r2(start), "leverage": r2(l.s.supplied / start), "healthFactor": r2(l.health),
        "liquidationPrice": sig(price), "liquidationDistancePct": r1(t.distance(l.health)),
        "liquidation": { "price": sig(price), "priceNow": sig(now), "unit": unit, "when": if rises { "rises" } else { "falls" }, "distancePct": r1(t.distance(l.health)), "penaltyPct": r2(penalty * 100.0), "allCollateralSold": v.on == On::Compound },
        "limits": { "maxLtvPct": r2(limits.ltv * 100.0), "liquidationThresholdPct": r2(limits.lt * 100.0), "eMode": mode_label, "switchesEMode": mode != v.mode, "canStillSupply": sig(v.can_put), "canStillBorrow": sig(v.can_owe), "smallestLoan": sig(v.least) },
        "netApyPct": l.year.map(|y| r2(y.all / start * 100.0)),
        "rates": { "supplyApyPct": r2(v.supply_apy), "supplyNote": (v.on == On::Compound).then(|| format!("Compound pays nothing for {} that is used as collateral.", c.sym)), "stakingApyPct": gc.map(r2), "borrowApyPct": r2(v.borrow_apy), "borrowApyAfterPct": used.map(|x| r2(x.borrow)), "borrowApyLimitPct": used.map(|x| r2(x.borrow_limit(start, l.s))) },
        "year": { "loopUsd": l.year.map(|y| r2(y.all)), "holdingUsd": l.year.map(|y| r2(y.hold)), "moreThanHoldingUsd": l.year.map(|y| r2(y.extra())), "firstYearAfterFeesUsd": extra.map(r2) },
        "ifUp10": t.move_json(l, 0.1), "ifDown10": t.move_json(l, -0.1),
        "fees": {
            "open": part(l.open, l.open_gas, Some(q.rounds)), "close": part(l.close, l.close_gas, l.close_rounds), "btbFeePct": r2(FEE * 100.0),
            "btbFeeUsd": l.open.zip(l.close).map(|(a, b)| r2(a.0 + b.0)), "priceImpactUsd": l.open.zip(l.close).map(|(a, b)| r2((a.1 + b.1).max(0.0))),
            "networkUsd": l.open_gas.zip(l.close_gas).map(|(a, b)| r2(a + b)), "totalUsd": fees.map(r2), "totalPct": fees.map(|f| r2(f / start * 100.0)),
            "slippageAtMostUsd": r2(l.s.owed * q.slippage / 10_000.0),
        },
        "earnsBack": { "days": back.flatten().map(|x| n(x.ceil(), 0)), "never": back.map(|x| x.is_none()), "words": match back { Some(Some(x)) => days_text(x), Some(None) => "Never at today's rates".into(), None => "Not known right now".into() } },
        "byRounds": loops.iter().map(|x| t.row(x, refused(&v, &label, start, share, x.rounds, kept).is_none())).collect::<Vec<_>>(),
        "headline": headline, "verdict": verdict, "risk": t.risk(l, penalty), "warnings": warnings,
        "notes": [
            format!("Prices, rates and limits are {}'s own, read from the chain now. The yearly figures hold only while the rates stay as they are; extra reward tokens are not counted.", v.on.name()),
            "Fees cover opening and closing. Each swap pays the 1% BTB fee. Price impact comes from a real quote, over both ways. slippageAtMostUsd is not in the total: it is the most the opening swaps may lose on top.",
            "firstYearAfterFeesUsd and earnsBack compare with only holding the collateral token. ifUp10 and ifDown10 count the price alone, without interest and fees.",
            "Not financial advice.",
        ],
    });
    if let (Some(r), Value::Object(more)) = (r.as_object_mut(), more) { r.extend(more); }
    Ok(r)
}

pub fn definition(read: &Value) -> Value {
    json!({ "name": "loop_preview", "title": "Preview a loop on Aave or Compound",
        "description": "What a loop would look like before opening it: lend a token, borrow another, swap it back and lend again, up to 3 rounds, on Aave V3 or Compound V3. Gives what is supplied and owed, health factor, the price where it is liquidated and how far away that is, the yearly result, what a 10% move up or down does, every fee for opening and closing (1% BTB fee per swap, price impact from a real quote, network), the days to earn the fees back or that it never does, and the same for 1, 2 and 3 rounds. Staked ETH loop: collateral wstETH, debt WETH. Short ETH: collateral USDC, debt WETH; it loses money when ETH rises. Says possible: false with the reason when no market allows it. With a wallet and no amount: that wallet's open loops in this pair. Open and close with build_bundle (loop_open, loop_close).",
        "inputSchema": { "type": "object", "properties": {
            "chain": { "type": "string", "description": "Chain name or id, e.g. \"base\"." },
            "collateral": { "type": "string", "description": "What to lend: symbol or address, e.g. \"wstETH\"." },
            "debt": { "type": "string", "description": "What to borrow, e.g. \"WETH\"." },
            "amount": { "type": "string", "pattern": "^\\d+(\\.\\d+)?$", "description": "How much of the collateral to start with, in whole units." },
            "rounds": { "type": "integer", "minimum": 1, "maximum": MOST_ROUNDS, "description": "Default 1." },
            "ltvPct": { "type": "number", "minimum": 1, "maximum": 97, "description": "How much to borrow each round, in percent of what was lent last. Default 50." },
            "slippageBps": { "type": "number", "minimum": 1, "maximum": 1000, "description": "Default 50." },
            "protocol": { "type": "string", "enum": ["aave", "compound"], "description": "Leave out to use the one that allows it, Aave first." },
            "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$", "description": "Counts what this wallet has there already in." },
            "allNetworks": { "type": "boolean", "description": "Also say on which networks this loop can be opened with this amount." }
        }, "required": ["chain", "collateral", "debt"] }, "annotations": read })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f64, b: f64, by: f64) { assert!((a - b).abs() <= by, "{a} is not {b}"); }
    fn terms(on: On, kind: Kind, start: f64, share: f64, limits: Limits, coll: (&str, f64), debt: (&str, f64), rates: Rates) -> Terms {
        Terms { on, kind, start, share, limits, coll: (coll.0.into(), coll.1), debt: (debt.0.into(), debt.1), rates: Some([rates; 3]), gas: Some(0.0), slip: 0.005 }
    }
    fn tok(sym: &str, price: f64) -> Token { Token { sym: sym.into(), addr: String::new(), dec: 18, price } }
    fn market(on: On, c: Token, d: Token, l: Limits) -> Venue {
        Venue { on, c, d, shut: None, normal: l, penalty: 0.05, modes: vec![], mode: 0, supply_apy: 0.0, borrow_apy: 1.5, can_put: 1e9, can_owe: 300.0, least: 0.0, comet: None, account: Account::default(), supplied: 0.0, owed: 0.0 }
    }

    /// By hand: 1,000 lent, 600 + 360 + 216 = 1,176 borrowed and lent again, 2,176 in all. 2,176 x 78% = 1,697.28 is what may
    /// be owed; 1,697.28 / 1,176 = 1.4433, so ETH may rise 44.3%.
    #[test]
    fn short_eth_by_hand() {
        let s = size(1000.0, 0.6, 3, 1.0);
        near(s.supplied, 2176.0, 1e-9);
        near(s.owed, 1176.0, 1e-9);
        let r = Rates { supply: 4.0, grows: 0.0, borrow: 2.5, debt_grows: 0.0 };
        let t = terms(On::Aave, Kind::Short, 1000.0, 0.6, Limits { ltv: 0.75, lt: 0.78 }, ("USDC", 1.0), ("WETH", 2000.0), r);
        let h = health(s, t.limits);
        near(h, 1.4433, 1e-4);
        let (now, then, unit, rises) = t.line(h);
        assert_eq!((now, unit.as_str(), rises), (2000.0, "USD per WETH", true));
        near(then, 2886.53, 0.01);
        near(t.distance(h), 44.33, 0.01);
        // ETH up 10%: 117.60 more is owed, and 1,697.28 / 1,293.60 = 1.312.
        let (coin, usd, h) = t.moved(s, 0.1);
        assert_eq!(coin, "ETH");
        near(usd, -117.6, 1e-9);
        near(h, 1.31206, 1e-4);
        near(t.moved(s, -0.1).1, 117.6, 1e-9);
        // A year with ETH where it is: 2,176 x 4% - 1,176 x 2.5% = 87.04 - 29.40.
        let y = r.year(1000.0, s);
        near(y.all, 57.64, 1e-9);
        near(y.days_back(24.0).unwrap(), 24.0 / 57.64 * 365.0, 1e-9);
    }

    /// Compound's own rule, by hand. It counts in WETH: USDC is worth 0.0005 WETH each, borrow factor 80%, liquidation
    /// factor 85%. 1,000 USDC at 50%, 2 rounds, nothing lost: 1,000 + 500 + 250 = 1,750 USDC held = 0.875 WETH, owed 750 USDC
    /// worth = 0.375 WETH. isLiquidatable: 0.875 x 0.85 = 0.74375 < debt. The debt is fixed in WETH, so USDC per WETH must go
    /// from 2,000 to 1,750 x 0.85 / 0.375 = 3,966.67, which is 98.33% up.
    #[test]
    fn compound_by_its_own_rule() {
        let s = size(1000.0, 0.5, 2, 1.0);
        assert_eq!((s.supplied, s.owed), (1750.0, 750.0));
        // USDC used as collateral earns nothing there: the year only costs interest.
        let r = Rates { supply: 0.0, grows: 0.0, borrow: 1.5, debt_grows: 0.0 };
        let t = terms(On::Compound, Kind::Short, 1000.0, 0.5, Limits { ltv: 0.8, lt: 0.85 }, ("USDC", 1.0), ("WETH", 2000.0), r);
        let (_, then, _, _) = t.line(health(s, t.limits));
        let debt_in_weth = 750.0 / 2000.0;
        near(then, 1750.0 * 0.85 / debt_in_weth, 1e-6);
        near(then, 3966.667, 0.001);
        near(t.distance(health(s, t.limits)), 98.333, 0.001);
        // At that price the contract's own comparison tips over.
        let line = |usdc_per_weth: f64| 1750.0 / usdc_per_weth * 0.85 < debt_in_weth;
        assert!(!line(then - 1.0) && line(then + 1.0));
        near(r.year(1000.0, s).all, -11.25, 1e-9);
        assert!(r.year(1000.0, s).days_back(20.0).is_none(), "it can never earn its fees back");
        // What it lends is another limit, 80%: 85% is refused there, although it would not be sold yet.
        assert!(!walk(Account::default(), 1000.0, 0.82, 1, 0.985, t.limits).2);
        let v = market(On::Compound, tok("USDC", 1.0), tok("WETH", 2000.0), t.limits);
        assert!(refused(&v, "Base", 1000.0, 0.82, 1, 0.985).unwrap().contains("at most 80%"));
        let l = t.work(2, Some(Leg { kept: 0.985, gas: 1.0 }), Some(Leg { kept: 0.985, gas: 1.0 }));
        assert!(t.risk(&l, 0.05).contains("Compound sells all your USDC and about 5%"));
    }

    /// By hand: 10 wstETH at 2,500 (WETH 2,000: 1.25 each), 50%, 2 rounds, 1% lost in each swap. 25,000 lent; 12,500 borrowed
    /// gives 12,375; 6,187.50 borrowed gives 6,125.625. Supplied 43,500.625, owed 18,687.50.
    #[test]
    fn staked_eth_by_hand() {
        let s = size(25_000.0, 0.5, 2, 0.99);
        near(s.supplied, 43_500.625, 1e-6);
        near(s.owed, 18_687.5, 1e-6);
        let r = Rates { supply: 0.1, grows: 2.9, borrow: 2.4, debt_grows: 0.0 };
        let t = terms(On::Aave, Kind::Staked, 25_000.0, 0.5, Limits { ltv: 0.75, lt: 0.79 }, ("wstETH", 2500.0), ("WETH", 2000.0), r);
        // 43,500.625 x 79% / 18,687.50 = 1.83895; 1.25 / 1.83895 = 0.67974, 45.62% lower.
        let h = health(s, t.limits);
        near(h, 1.83895, 1e-4);
        let (now, then, unit, rises) = t.line(h);
        assert_eq!((now, unit.as_str(), rises), (1.25, "WETH per wstETH", false));
        near(then, 0.67974, 1e-4);
        near(t.distance(h), 45.62, 0.01);
        // The dollar price of ETH does not change the loan's health.
        let (_, usd, after) = t.moved(s, 0.1);
        near(after, h, 1e-9);
        near(usd, (43_500.625 - 18_687.5) * 0.1, 1e-6);
        // 43,500.625 x 3% - 18,687.50 x 2.4% = 1,305.02 - 448.50 = 856.52; holding makes 725.
        let y = r.year(25_000.0, s);
        near(y.all, 856.52, 0.01);
        near(y.extra(), 131.52, 0.01);
        // At the limit rate the loop makes exactly what holding makes.
        let at = Rates { borrow: r.borrow_limit(25_000.0, s), ..r };
        near(at.year(25_000.0, s).extra(), 0.0, 1e-6);
        assert!(Rates { borrow: at.borrow + 0.1, ..r }.year(25_000.0, s).days_back(10.0).is_none());
    }

    #[test]
    fn the_parts_of_the_fees_add_up() {
        // 1,000 in, 0.5% lost to the market, then 1% to BTB: 985.05 out.
        let (fee, impact) = swap_cost(1000.0, 995.0 * 0.99);
        near(fee, 9.95, 1e-9);
        near(impact, 5.0, 1e-9);
        let r = Rates { supply: 4.0, grows: 0.0, borrow: 2.5, debt_grows: 0.0 };
        let t = terms(On::Compound, Kind::Short, 1000.0, 0.6, Limits { ltv: 0.8, lt: 0.85 }, ("USDC", 1.0), ("WETH", 2000.0), r);
        let k = Leg { kept: 0.995 * 0.99, gas: 500_000.0 };
        let l = t.work(3, Some(k), Some(k));
        // What opening costs is exactly what is missing in the loan.
        let (f, i) = l.open.unwrap();
        near(1000.0 - (l.s.supplied - l.s.owed), f + i, 1e-9);
        // Closing: enough is sold that all of the debt comes back.
        let (f, i) = l.close.unwrap();
        near((l.s.owed + f + i) * k.kept, l.s.owed, 1e-9);
        assert!(t.work(3, None, Some(k)).fees().is_none(), "a missing quote is not a zero");
        assert!(Terms { gas: None, ..t }.work(1, Some(k), Some(k)).fees().is_none(), "nor is a missing gas price");
    }

    /// The same cases as in the recipe's own test.
    #[test]
    fn closing_takes_rounds() {
        let aave = Limits { ltv: 0.75, lt: 0.79 };
        assert_eq!(close_rounds(On::Aave, Size { supplied: 2176.0, owed: 1176.0 }, aave, 0.985), Some(2));
        assert!(close_rounds(On::Aave, Size { supplied: 1000.0, owed: 930.0 }, Limits { ltv: 0.93, lt: 0.95 }, 0.985).is_none_or(|n| n > 4));
        // Compound holds back more: 1,000 at 80% with 820 owed lets nothing go.
        assert_eq!(close_rounds(On::Compound, Size { supplied: 1000.0, owed: 820.0 }, Limits { ltv: 0.8, lt: 0.85 }, 0.985), None);
    }

    #[test]
    fn pairs_are_told_apart() {
        for (c, d, k) in [("wstETH", "WETH", Kind::Staked), ("USDC", "WETH", Kind::Short), ("USD₮0", "WETH", Kind::Short), ("WETH", "USDC", Kind::Long), ("cbBTC", "WETH", Kind::Other)] {
            assert_eq!(kind_of(c, d), k, "{c} {d}");
        }
        // Tokens that may grow by themselves are never taken for plain ones.
        assert!(!is_plain("wstETH") && !is_plain("sUSDe") && is_plain("WETH"));
    }

    #[test]
    fn a_refusal_says_why() {
        let l = Limits { ltv: 0.8, lt: 0.85 };
        let v = market(On::Compound, tok("USDC", 1.0), tok("WETH", 2000.0), l);
        let no = |v: &Venue, start: f64, share: f64, rounds: usize| refused(v, "Base", start, share, rounds, 0.985);
        assert!(no(&v, 1000.0, 0.6, 3).is_none());
        // 300 WETH are free: a million dollars at 60% asks for 300 and more.
        assert!(no(&v, 1_100_000.0, 0.6, 1).unwrap().contains("only 300 WETH left"));
        // Ethereum's market lends 0.1 WETH at least: 200 dollars, so 400 to start with at 50%.
        let big = Venue { least: 0.1, ..v.clone() };
        assert!(no(&big, 300.0, 0.5, 1).unwrap().contains("Start with about 404 USDC"));
        assert!(no(&big, 410.0, 0.5, 1).is_none());
        // What the wallet owes already counts.
        let owing = Venue { account: Account { weighted: 850.0, room: 800.0, debt: 798.0 }, ..v.clone() };
        assert!(no(&owing, 100.0, 0.78, 1).unwrap().contains("You already owe $798"));
        assert!(no(&Venue { shut: Some("Aave on Base does not lend against USDC right now.".into()), ..v }, 1000.0, 0.5, 1).unwrap().contains("does not lend"));
    }

    #[test]
    fn a_mode_is_used_only_when_needed() {
        let mut v = market(On::Aave, tok("wstETH", 2500.0), tok("WETH", 2000.0), Limits { ltv: 0.75, lt: 0.79 });
        v.modes = vec![(1, "ETH correlated".into(), Limits { ltv: 0.9, lt: 0.93 }, 0.02), (8, "wstETH/WETH".into(), Limits { ltv: 0.93, lt: 0.95 }, 0.01)];
        assert_eq!(v.limits(0.6).unwrap().2, 0);
        assert_eq!(v.limits(0.8).unwrap().2, 8);
        assert!((v.limits(0.95).unwrap_err() - 0.95 / 1.05).abs() < 1e-9);
        v.mode = 1;
        assert_eq!(v.limits(0.8).unwrap().2, 1);
    }
}
