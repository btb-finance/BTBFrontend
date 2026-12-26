//! Loops on Aave V3 and Compound V3 as bundle recipes. `loop_open`: lend, then per round borrow, swap, lend. `loop_close`: take out as much
//! collateral as is safe, swap, repay, again, and at the end repay all and withdraw all.
//!
//! The amounts of a round depend on what the round before really brought in, so they are worked out while the bundle is
//! built (`step`), on top of the earlier steps, from the market's own oracle prices. What the whole list leaves behind is
//! read back from the market the same way (`end`) and a loop that would end too close to its liquidation gets no link.

use crate::builders::{is_addr, parse_units, units};
use crate::outcome::{say as short, Of};
use crate::poolsync::{hexb, sel, word_addr};
use crate::tools::{bad, opt_num, opt_str, Ctx, ToolError};
use alloy_primitives::U256;
use indexmap::IndexMap;
use serde_json::{json, Map, Value};

pub const RECIPES: [&str; 2] = ["loop_open", "loop_close"];
/// Actions only these recipes write.
pub const STEPS: [&str; 6] = ["loop_mode", "loop_collateral", "loop_lend", "loop_borrow", "loop_repay", "loop_withdraw"];

/// The least health factor a new loop may end with.
const END: f64 = 1.15;
/// The least one between two steps: a wallet without batches stands there for some seconds.
const LOW: f64 = 1.05;
/// The most the swaps of a new loop may lose, the BTB fee included.
const MOST_COST: f64 = 0.04;
const ROUNDS: usize = 3;
const ACTIONS: usize = 12;
/// Bought a little more than owed, for the interest until it is signed.
const CUSHION: f64 = 1.001;
/// Aave numbers its modes from 1; so many are looked at.
const MODES: u64 = 80;

/// Where a loop runs: Aave V3, or one market of Compound V3 (the one that lends the debt token), by its address.
#[derive(Clone, Debug, Default, PartialEq)]
enum On { #[default] Aave, Compound(String) }

impl On {
    fn name(&self) -> &'static str { if *self == On::Aave { "Aave" } else { "Compound" } }
    /// As a step carries it. Only markets BTB knows: a step may come from a list written by anyone.
    fn of(a: &Map<String, Value>, chain: i64) -> Result<On, String> {
        let Some(m) = a.get("market").and_then(|v| v.as_str()) else { return Ok(On::Aave) };
        crate::ownrates::COMETS.iter().find(|c| c.0 == chain && c.1.eq_ignore_ascii_case(m)).map(|c| On::Compound(c.1.to_lowercase())).ok_or_else(|| format!("{m} is not a Compound market BTB knows on this chain"))
    }
    /// A step for this market.
    fn step(&self, name: &str, mut args: Value) -> Value {
        if let On::Compound(m) = self { args["market"] = json!(m); }
        json!({ "do": name, "args": args })
    }
}

// ---- reading the markets ----

/// One of the two tokens: its settings, its market, and what the wallet has in it.
#[derive(Clone, Debug, Default)]
struct Side {
    asset: String,
    sym: String,
    dec: u32,
    id: u64,
    cfg: U256,
    /// The market's own oracle, 8 decimals: dollars on Aave, the market's base token on Compound.
    price: U256,
    /// Dollars of one unit of that price: 1 on Aave.
    unit: f64,
    atoken: String,
    vdebt: String,
    liquidity: U256,
    supplied: U256,
    owed: U256,
}

impl Side {
    fn bits(&self, at: usize, n: usize) -> u64 { ((self.cfg >> at) & ((U256::from(1u8) << n) - U256::from(1u8))).saturating_to() }
    fn on(&self, at: usize) -> bool { self.bits(at, 1) == 1 }
    fn px(&self) -> f64 { f(self.price) / 1e8 * self.unit }
    fn human(&self, raw: U256) -> f64 { f(raw) / 10f64.powi(self.dec as i32) }
    fn usd(&self, raw: U256) -> f64 { self.human(raw) * self.px() }
    fn raw_of_usd(&self, usd: f64) -> u128 { (usd.max(0.0) / self.px() * 10f64.powi(self.dec as i32)) as u128 }
    fn dollar(&self) -> bool { (self.px() - 1.0).abs() < 0.05 }
}

/// A mode of Aave (E-mode): higher limits for tokens that move together.
#[derive(Clone, Debug, Default)]
struct Mode {
    id: u64,
    name: String,
    ltv: f64,
    lt: f64,
    collateral: U256,
    borrow: U256,
    zero: U256,
}

#[derive(Clone, Debug, Default)]
struct Book {
    on: On,
    /// Compound: the limits of the collateral, which has no modes.
    fixed: Option<(f64, f64)>,
    /// Tokens the market still takes and still lends, and the smallest loan it gives.
    can_put: f64,
    can_owe: f64,
    least: f64,
    /// Compound: what the wallet lends there of the debt token itself.
    lends_base: bool,
    paused: bool,
    /// Yearly, in percent, as they are now.
    borrow_apy: f64,
    supply_apy: f64,
    /// The whole account in dollars, and its average limits.
    coll: f64,
    debt: f64,
    lt: f64,
    ltv: f64,
    mode: u64,
    /// Two bits per token: borrowed, used as collateral.
    uses: U256,
    modes: Vec<Mode>,
    c: Side,
    d: Side,
}

fn f(x: U256) -> f64 { crate::loans::f(x) }
fn w(b: &Option<Vec<u8>>, i: usize) -> Option<U256> { b.as_ref()?.get(32 * i..32 * i + 32).map(U256::from_be_slice) }
fn call(sig: &str, args: &[&str]) -> Vec<u8> {
    let mut d = sel(sig);
    for a in args {
        let b = hexb(a);
        d.extend(std::iter::repeat_n(0u8, 32 - b.len().min(32)));
        d.extend(b);
    }
    d
}
fn num(n: u64) -> String { format!("0x{n:064x}") }
fn has(bits: U256, at: u64) -> bool { bits.bit(at as usize) }

impl Book {
    fn hf(&self) -> f64 { if self.debt > 0.0 { self.coll * self.lt / self.debt } else { f64::INFINITY } }
    /// What the market lends against the collateral in a mode, and where it sells it: (max LTV, liquidation threshold).
    fn limits(&self, mode: u64) -> (f64, f64) {
        if let Some(l) = self.fixed { return l; }
        match self.modes.iter().find(|m| m.id == mode && has(m.collateral, self.c.id)) {
            Some(m) => (if has(m.zero, self.c.id) { 0.0 } else { m.ltv }, m.lt),
            None => (self.c.bits(0, 16) as f64 / 1e4, self.c.bits(16, 16) as f64 / 1e4),
        }
    }
    /// Whether the debt token, and every loan already there, is allowed in a mode.
    fn lends(&self, mode: u64) -> bool {
        if mode == 0 { return true; }
        let Some(m) = self.modes.iter().find(|m| m.id == mode) else { return false };
        has(m.borrow, self.d.id) && (0..128).all(|i| !has(self.uses, 2 * i) || has(m.borrow, i))
    }
    fn mode_name(&self) -> String {
        if self.mode == 0 { return "Normal limits, no special mode".into(); }
        self.modes.iter().find(|m| m.id == self.mode).map(|m| m.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("number {}", self.mode))
    }
}

/// A token's address, symbol and decimals. The chain's own coin stands for its wrapped form: Aave only takes that.
async fn token(ctx: &Ctx<'_>, chain: i64, t: &str) -> Result<(String, String, u32), ToolError> {
    let a = if coin(chain, t) { crate::tokens::wrapped_native(chain).unwrap_or("").to_string() } else { crate::swap::resolve_token(ctx.http, ctx.tokens, t, &chain.to_string()).await? };
    if !is_addr(&a) { return Err(ToolError(format!("BTB found no token \"{t}\" on this chain."))); }
    let m = crate::swap::token_meta(ctx.http, ctx.tokens, chain, &a).await.map_err(ToolError)?;
    Ok((a.to_lowercase(), m.0, m.1))
}

fn coin(chain: i64, t: &str) -> bool {
    t.eq_ignore_ascii_case("native") || t.eq_ignore_ascii_case(crate::swap::native_symbol(chain)) || t.eq_ignore_ascii_case(crate::outcome::COIN)
}

/// `every`: read all modes, not only the wallet's own.
async fn book(ctx: &Ctx<'_>, chain: i64, wallet: &str, coll: &str, debt: &str, on: &On, every: bool) -> Result<Book, ToolError> {
    match on {
        On::Aave => Box::pin(aave(ctx, chain, wallet, coll, debt, every)).await,
        On::Compound(m) => Box::pin(comet(ctx, chain, wallet, coll, debt, m)).await,
    }
}

const YEAR: f64 = 31_536_000.0;
/// A yearly rate that compounds every second, in percent.
fn apy(rate: f64) -> f64 { rate.exp_m1() * 100.0 }

/// The Compound V3 market on a chain that lends a token.
async fn market_of(ctx: &Ctx<'_>, chain: i64, debt: &str) -> Result<On, ToolError> {
    let d = token(ctx, chain, debt).await?;
    let all: Vec<&str> = crate::ownrates::COMETS.iter().filter(|c| c.0 == chain).map(|c| c.1).collect();
    if all.is_empty() { return Err(ToolError("Compound V3 is not on this chain.".into())); }
    let r = crate::positions::mc(ctx.http, chain, &all.iter().map(|m| (m.to_string(), sel("baseToken()"))).collect::<Vec<_>>()).await;
    if r.iter().any(Option::is_none) { return Err(ToolError("Compound could not be read right now. Try again in a moment.".into())); }
    all.iter().zip(&r).find(|(_, b)| word_addr(b.as_ref().unwrap(), 0) == d.0).map(|(m, _)| On::Compound(m.to_lowercase())).ok_or_else(|| ToolError(format!("Compound has no market that lends {} on this chain.", d.1)))
}

/// Compound V3 counts the whole account: every collateral the wallet has in this market stands behind its one loan.
async fn comet(ctx: &Ctx<'_>, chain: i64, wallet: &str, coll: &str, debt: &str, market: &str) -> Result<Book, ToolError> {
    let http = ctx.http;
    let gone = || ToolError("Compound could not be read right now. Try again in a moment.".into());
    let (c, d) = (token(ctx, chain, coll).await?, token(ctx, chain, debt).await?);
    let of = |sig: &str, a: &[&str]| (market.to_string(), call(sig, a));
    let r = crate::positions::mc(http, chain, &[of("baseToken()", &[]), of("numAssets()", &[]), of("baseTokenPriceFeed()", &[]), of("baseBorrowMin()", &[]), of("isSupplyPaused()", &[]), of("isWithdrawPaused()", &[]), of("borrowBalanceOf(address)", &[wallet]), of("balanceOf(address)", &[wallet]), of("getUtilization()", &[]), (d.0.clone(), call("balanceOf(address)", &[market]))]).await;
    let g = |i: usize| w(&r[i], 0).ok_or_else(gone);
    if word_addr(r[0].as_ref().ok_or_else(gone)?, 0) != d.0 { return Err(ToolError(format!("This Compound market does not lend {}.", d.1))); }
    let n: u64 = g(1)?.saturating_to();
    let info = crate::positions::mc(http, chain, &(0..n).map(|i| of("getAssetInfo(uint8)", &[&num(i)])).collect::<Vec<_>>()).await;
    if info.iter().any(Option::is_none) { return Err(gone()); }
    let info: Vec<&Vec<u8>> = info.iter().flatten().collect();
    let Some(at) = info.iter().position(|b| word_addr(b, 1) == c.0) else { return Err(ToolError(format!("Compound does not take {} as collateral for {} on this chain.", c.1, d.1))) };
    let feed = word_addr(r[2].as_ref().ok_or_else(gone)?, 0);
    let mut q = vec![of("getPrice(address)", &[&feed]), of("getBorrowRate(uint256)", &[&format!("0x{:064x}", g(8)?)]), of("totalsCollateral(address)", &[&c.0])];
    for b in &info { q.push(of("userCollateral(address,address)", &[wallet, &word_addr(b, 1)])); q.push(of("getPrice(address)", &[&word_addr(b, 2)])); }
    let key = (chain, d.0.clone());
    let (p, usd) = futures::join!(crate::positions::mc(http, chain, &q), crate::portfolio::prices(http, std::slice::from_ref(&key)));
    let unit_of_base = *usd.get(&key).ok_or_else(|| ToolError(format!("The dollar price of {} could not be read right now. Try again in a moment.", d.1)))?;
    let g2 = |i: usize| w(&p[i], 0).ok_or_else(gone);
    let base = g2(0)?;
    if base.is_zero() { return Err(gone()); }
    let unit = unit_of_base / (f(base) / 1e8);
    let of_info = |i: usize, k: usize| w(&Some(info[i].clone()), k).ok_or_else(gone);
    let (mut value, mut weighted, mut room) = (0.0, 0.0, 0.0);
    for i in 0..info.len() {
        let held = g2(3 + 2 * i)?;
        if held.is_zero() { continue; }
        // A price that does not come is not zero.
        let v = f(held) / f(of_info(i, 3)?) * f(g2(4 + 2 * i)?) / 1e8 * unit;
        value += v;
        room += v * f(of_info(i, 4)?) / 1e18;
        weighted += v * f(of_info(i, 5)?) / 1e18;
    }
    let mut b = Book {
        on: On::Compound(market.to_string()), fixed: Some((f(of_info(at, 4)?) / 1e18, f(of_info(at, 5)?) / 1e18)),
        lends_base: !g(7)?.is_zero(), paused: !g(4)?.is_zero() || !g(5)?.is_zero(), borrow_apy: apy(f(g2(1)?) / 1e18 * YEAR), supply_apy: 0.0,
        coll: value, ..Default::default()
    };
    if value > 0.0 { (b.lt, b.ltv) = (weighted / value, room / value); }
    // The collateral lies in the market itself and is never lent out.
    b.c = Side { asset: c.0, sym: c.1, dec: c.2, price: g2(4 + 2 * at)?, unit, supplied: g2(3 + 2 * at)?, liquidity: U256::MAX >> 1, ..Default::default() };
    b.d = Side { asset: d.0, sym: d.1, dec: d.2, id: 1, price: base, unit, owed: g(6)?, liquidity: g(9)?, ..Default::default() };
    if b.c.price.is_zero() { return Err(ToolError(format!("Compound has no price for {} right now.", b.c.sym))); }
    b.debt = b.d.usd(b.d.owed);
    b.uses = U256::from(2u8) | if b.d.owed.is_zero() { U256::ZERO } else { U256::from(4u8) };
    b.can_put = (b.c.human(of_info(at, 7)?) - b.c.human(g2(2)?)).max(0.0);
    b.can_owe = b.d.human(b.d.liquidity);
    b.least = b.d.human(g(3)?);
    Ok(b)
}

async fn aave(ctx: &Ctx<'_>, chain: i64, wallet: &str, coll: &str, debt: &str, every: bool) -> Result<Book, ToolError> {
    let http = ctx.http;
    let gone = || ToolError("Aave could not be read right now. Try again in a moment.".into());
    let pool = crate::loans::pools(chain).into_iter().find(|p| p.0 == "Aave V3").ok_or_else(|| ToolError("Aave V3 is not on this chain.".into()))?.1;
    let (c, d) = (token(ctx, chain, coll).await?, token(ctx, chain, debt).await?);
    let of_pool = |sig: &str, a: &[&str]| (pool.clone(), call(sig, a));
    let r = crate::positions::mc(http, chain, &[
        of_pool("getUserAccountData(address)", &[wallet]), of_pool("getUserEMode(address)", &[wallet]), of_pool("getUserConfiguration(address)", &[wallet]), of_pool("ADDRESSES_PROVIDER()", &[]),
        of_pool("getReserveData(address)", &[&c.0]), of_pool("getReserveData(address)", &[&d.0]),
    ]).await;
    let g = |i: usize, j: usize| w(&r[i], j).ok_or_else(gone);
    let side = |t: &(String, String, u32), i: usize| -> Result<Side, ToolError> {
        let s = Side { asset: t.0.clone(), sym: t.1.clone(), dec: t.2, id: g(i, 7)?.saturating_to(), cfg: g(i, 0)?, unit: 1.0, atoken: word_addr(r[i].as_ref().unwrap(), 8), vdebt: word_addr(r[i].as_ref().unwrap(), 10), ..Default::default() };
        if g(i, 8)?.is_zero() { return Err(ToolError(format!("{} is not on Aave V3 on this chain.", s.sym))); }
        Ok(s)
    };
    let mut b = Book { coll: f(g(0, 0)?) / 1e8, debt: f(g(0, 1)?) / 1e8, lt: f(g(0, 3)?) / 1e4, ltv: f(g(0, 4)?) / 1e4, mode: g(1, 0)?.saturating_to(), uses: g(2, 0)?, c: side(&c, 4)?, d: side(&d, 5)?, supply_apy: apy(f(g(4, 2)?) / 1e27), borrow_apy: apy(f(g(5, 4)?) / 1e27), ..Default::default() };
    b.paused = b.c.on(60) || b.d.on(60);
    let provider = word_addr(r[3].as_ref().ok_or_else(gone)?, 0);
    let ids: Vec<u64> = if every { (1..=MODES).collect() } else { Some(b.mode).filter(|m| *m > 0).into_iter().collect() };
    let mut q = vec![(provider, call("getPriceOracle()", &[]))];
    for s in [&b.c, &b.d] {
        q.push((s.atoken.clone(), call("totalSupply()", &[])));
        q.push((s.vdebt.clone(), call("totalSupply()", &[])));
        q.push((s.asset.clone(), call("balanceOf(address)", &[&s.atoken])));
        q.push((s.atoken.clone(), call("balanceOf(address)", &[wallet])));
        q.push((s.vdebt.clone(), call("balanceOf(address)", &[wallet])));
    }
    let at = q.len();
    for id in &ids {
        let id = num(*id);
        for sig in ["getEModeCategoryCollateralConfig(uint8)", "getEModeCategoryCollateralBitmap(uint8)", "getEModeCategoryBorrowableBitmap(uint8)", "getEModeCategoryLtvzeroBitmap(uint8)", "getEModeCategoryLabel(uint8)"] { q.push(of_pool(sig, &[&id])); }
    }
    let r = crate::positions::mc(http, chain, &q).await;
    let g = |i: usize| w(&r[i], 0).ok_or_else(gone);
    for (s, i) in [(&mut b.c, 1), (&mut b.d, 6)] { (s.liquidity, s.supplied, s.owed) = (g(i + 2)?, g(i + 3)?, g(i + 4)?); }
    // Caps are in whole tokens; 0 is none.
    let room = |cap: u64, all: f64| if cap == 0 { f64::INFINITY } else { (cap as f64 - all).max(0.0) };
    b.can_put = room(b.c.bits(116, 36), b.c.human(g(1)?));
    b.can_owe = room(b.d.bits(80, 36), b.d.human(g(7)?)).min(b.d.human(b.d.liquidity));
    for (n, id) in ids.iter().enumerate() {
        let i = at + n * 5;
        let (Some(ltv), Some(lt), Some(collateral), Some(borrow)) = (w(&r[i], 0), w(&r[i], 1), w(&r[i + 1], 0), w(&r[i + 2], 0)) else { continue };
        if lt.is_zero() { continue; }
        let name = r[i + 4].as_ref().and_then(|x| crate::swap::decode_string(&format!("0x{}", x.iter().map(|y| format!("{y:02x}")).collect::<String>()))).unwrap_or_default();
        b.modes.push(Mode { id: *id, name, ltv: f(ltv) / 1e4, lt: f(lt) / 1e4, collateral, borrow, zero: w(&r[i + 3], 0).unwrap_or_default() });
    }
    // The wallet's own mode decides its limits: without it nothing here would be right.
    if b.mode > 0 && !b.modes.iter().any(|m| m.id == b.mode) { return Err(gone()); }
    let oracle = word_addr(r[0].as_ref().ok_or_else(gone)?, 0);
    let r = crate::positions::mc(http, chain, &[(oracle.clone(), call("getAssetPrice(address)", &[&b.c.asset])), (oracle, call("getAssetPrice(address)", &[&b.d.asset]))]).await;
    (b.c.price, b.d.price) = (w(&r[0], 0).ok_or_else(gone)?, w(&r[1], 0).ok_or_else(gone)?);
    if b.c.price.is_zero() || b.d.price.is_zero() { return Err(ToolError("Aave has no price for one of the two tokens right now.".into())); }
    Ok(b)
}

// ---- the arithmetic ----

/// A lending account in dollars: collateral times what it is sold at, collateral times what can be borrowed, debt.
#[derive(Clone, Copy, Debug)]
struct Account { weighted: f64, room: f64, debt: f64 }

#[derive(Debug, PartialEq)]
struct Forecast { supplied: f64, owed: f64, low: f64, end: f64, fits: bool }

/// What a loop adds up to: `part` is borrowed of each supply, `kept` is left of it after a swap.
fn forecast(mut a: Account, first: f64, part: f64, kept: f64, rounds: usize, (ltv, lt): (f64, f64)) -> Forecast {
    let mut o = Forecast { supplied: first, owed: 0.0, low: f64::INFINITY, end: 0.0, fits: true };
    let mut put = first;
    a.weighted += put * lt;
    a.room += put * ltv;
    for _ in 0..rounds {
        let more = put * part;
        a.debt += more;
        o.owed += more;
        o.low = o.low.min(a.weighted / a.debt);
        o.fits &= a.debt <= a.room * 1.000_001;
        put = more * kept;
        o.supplied += put;
        a.weighted += put * lt;
        a.room += put * ltv;
    }
    o.end = a.weighted / a.debt;
    o
}

/// The mode to loop in: the wallet's own when it allows this much, else the one that sells the collateral last.
fn pick(b: &Book, part: f64) -> Result<u64, String> {
    let most = |m: u64| if b.lends(m) { let (ltv, lt) = b.limits(m); ltv.min(lt / LOW) } else { 0.0 };
    if most(b.mode) + 1e-9 >= part { return Ok(b.mode); }
    let mut all: Vec<u64> = std::iter::once(0).chain(b.modes.iter().map(|m| m.id)).filter(|m| *m != b.mode).collect();
    all.sort_by(|x, y| b.limits(*y).1.total_cmp(&b.limits(*x).1));
    if let Some(m) = all.iter().find(|m| most(**m) + 1e-9 >= part) { return Ok(*m); }
    let best = all.iter().chain([&b.mode]).map(|m| most(*m)).fold(0.0, f64::max);
    Err(if best <= 0.0 { format!("{} lends nothing against {} here now (its limit is 0%), so a loop with {} is not possible.", b.on.name(), b.c.sym, b.d.sym) } else { format!("ltvPct {} is too much on {}: against {} at most {}% can be borrowed in {} here with a safe distance.", crate::pools::num_text(part * 100.0), b.on.name(), b.c.sym, (best * 1000.0).floor() / 10.0, b.d.sym) })
}

/// How low the health factor may go for a moment while a loop is closed. One that is lower already goes down half its rest.
fn floor(hf: f64) -> f64 { if hf > 1.1 { LOW } else { 1.0 + (hf - 1.0) / 2.0 } }

/// What a dollar of the collateral counts for: when it is sold, and, on Compound, for the loan too. Compound lets collateral
/// go only while the rest would still be enough for a new loan; Aave only looks at the health factor.
#[derive(Clone, Copy, Debug)]
struct Rule { lt: f64, ltv: Option<f64> }

/// Dollars of collateral that can leave at once.
fn free(a: &Account, held: f64, r: Rule) -> f64 {
    if a.debt <= 0.0 { return held; }
    let by_health = (a.weighted - floor(a.weighted / a.debt) * a.debt) / r.lt;
    let by_room = r.ltv.map_or(f64::INFINITY, |l| (a.room - a.debt * CUSHION) / l);
    by_health.min(by_room).clamp(0.0, held)
}

/// How many rounds of withdraw, swap, repay a loan takes, up to `most`, and whether it is closed then.
fn cycles(mut a: Account, mut held: f64, mut owed: f64, r: Rule, kept: f64, most: usize) -> (usize, bool) {
    for n in 0..most {
        let out = free(&a, held, r);
        if owed * CUSHION / kept <= out * 0.97 { return (n + 1, true); }
        if out * kept < owed * 0.0005 { return (n, false); }
        held -= out;
        owed -= out * kept;
        a.weighted -= out * r.lt;
        a.room -= out * r.ltv.unwrap_or(0.0);
        a.debt -= out * kept;
    }
    (most, false)
}

/// The loan for what was just supplied, in base units, rounded down.
fn loan_for(put: u128, c: &Side, d: &Side, part: f64) -> u128 {
    let ten = |n: u32| U256::from(10u8).pow(U256::from(n));
    let (up, down) = (U256::from(put) * c.price * ten(d.dec) * U256::from((part * 1e6).round() as u64), d.price * ten(c.dec) * U256::from(1_000_000u64));
    (up / down).saturating_to()
}

fn part_of(a: &Map<String, Value>) -> Result<f64, ToolError> {
    let p = opt_num(a, "ltvPct")?.ok_or_else(|| bad("ltvPct is required: how much to borrow of each supply, in percent"))?;
    if !(1.0..=97.0).contains(&p) { return Err(bad("ltvPct must be between 1 and 97")); }
    Ok(p / 100.0)
}

fn slip(a: &Map<String, Value>) -> Value { json!(a.get("slippageBps").and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok())).unwrap_or(50).clamp(1, 1000)) }
fn after_slip(s: &Value) -> f64 { 1.0 - s.as_f64().unwrap_or(50.0) / 1e4 }
const AFTER_FEE: f64 = 1.0 - crate::swap::BTB_SWAP_FEE_BPS as f64 / 1e4;

// ---- the recipes ----

pub async fn recipe(name: &str, a: &Map<String, Value>, chain: i64, wallet: &str, ctx: &Ctx<'_>) -> Result<(String, Vec<Value>), ToolError> {
    let (Some(coll), Some(debt)) = (opt_str(a, "collateral")?, opt_str(a, "debt")?) else { return Err(bad("collateral and debt are required: the token to lend and the token to borrow")) };
    let want = opt_str(a, "protocol")?.map(|p| p.to_lowercase());
    let (aave, compound) = match want.as_deref() { None | Some("") => (true, true), Some(p) if p.starts_with("aave") => (true, false), Some(p) if p.starts_with("compound") => (false, true), _ => return Err(bad("protocol must be aave or compound")) };
    let opens = name == "loop_open";
    let one = async |compound: bool| -> Result<Option<(String, Vec<Value>)>, ToolError> {
        let on = if compound { market_of(ctx, chain, &debt).await? } else { On::Aave };
        let b = book(ctx, chain, wallet, &coll, &debt, &on, opens).await?;
        if b.c.asset == b.d.asset { return Err(bad("collateral and debt must be two different tokens")); }
        if !opens && (b.d.owed.is_zero() || b.c.supplied.is_zero()) { return Ok(None); }
        if b.paused { return Err(ToolError(format!("{} has paused this market right now.", on.name()))); }
        if opens { open(a, &b, coin(chain, &coll), chain, wallet, ctx).await.map(Some) } else { close(a, &b, chain, ctx).await.map(Some) }
    };
    let none = |on: &str| ToolError(format!("This wallet has no {coll} lent with a loan in {debt} on {on} on this chain: there is no such loop to close."));
    if !(aave && compound) {
        return one(compound).await?.ok_or_else(|| none(if compound { "Compound V3" } else { "Aave V3" }));
    }
    if opens {
        // Aave first; Compound when Aave cannot do it. A wrong argument is wrong on both.
        let first = match one(false).await { Ok(r) => return r.ok_or_else(|| none("Aave V3")), Err(e) => e };
        return match one(true).await { Ok(Some(r)) => Ok(r), Ok(None) => Err(first), Err(second) if second.0 == first.0 => Err(first), Err(second) => Err(ToolError(format!("{} {}", first.0, second.0))) };
    }
    match (one(false).await, one(true).await) {
        (Ok(Some(_)), Ok(Some(_))) => Err(bad("This wallet has such a loop on Aave and on Compound. Say which one to close with protocol: aave or compound")),
        (Ok(Some(r)), Ok(None)) | (Ok(None), Ok(Some(r))) => Ok(r),
        // One of them could not be looked at: the loop that was found is still the right one to close.
        (Ok(Some(r)), Err(_)) | (Err(_), Ok(Some(r))) => Ok(r),
        (Err(e), _) => Err(e),
        (Ok(None), Err(e)) if want.is_none() && !crate::ownrates::COMETS.iter().any(|c| c.0 == chain) => { let _ = e; Err(none("Aave V3")) }
        (Ok(None), Err(e)) if e.0.starts_with("Compound has no market") || e.0.starts_with("Compound does not take") => Err(none("Aave V3 or Compound V3")),
        (Ok(None), Err(e)) => Err(e),
        (Ok(None), Ok(None)) => Err(none("Aave V3 or Compound V3")),
    }
}

async fn open(a: &Map<String, Value>, b: &Book, from_coin: bool, chain: i64, wallet: &str, ctx: &Ctx<'_>) -> Result<(String, Vec<Value>), ToolError> {
    let no = |t: String| Err(ToolError(t));
    let (c, d) = (&b.c, &b.d);
    let part = part_of(a)?;
    let asked = match opt_num(a, "rounds")? { None => 1, Some(n) if n.fract() == 0.0 && (1.0..=ROUNDS as f64).contains(&n) => n as usize, _ => return Err(bad(format!("rounds must be 1 to {ROUNDS}"))) };
    let amount = opt_str(a, "amount")?.ok_or_else(|| bad("amount is required: how much of the collateral to start with"))?;
    let put = if amount == "max" {
        if from_coin { return no("\"max\" is for tokens: the chain's own coin also pays gas, so give an amount.".into()); }
        crate::builders::balance_of(ctx.http, chain, &c.asset, wallet).await?
    } else if crate::builders::is_decimal(&amount) { parse_units(&amount, c.dec)? } else { return Err(bad("amount must be a plain number or \"max\"")) };
    if put == 0 { return no(format!("The amount is zero, or the wallet holds no {}.", c.sym)); }
    let aave = b.on == On::Aave;
    if b.lends_base { return no(format!("This wallet lends {} in this Compound market. Borrowing there would take that out first, so a loop would not add up. Withdraw it first.", d.sym)); }
    if aave && (!c.on(56) || c.on(57)) { return no(format!("Aave takes no new {} on this chain right now: this market is frozen.", c.sym)); }
    if aave && (!d.on(56) || d.on(57) || !d.on(58)) { return no(format!("{} cannot be borrowed on Aave on this chain right now.", d.sym)); }
    let others = |shift: u64, but: u64| (0..128).any(|i| i != but && has(b.uses, 2 * i + shift));
    // A token with a debt ceiling is taken alone, and only some dollars can be borrowed against it.
    if c.bits(212, 40) > 0 && (!d.on(61) || others(1, c.id)) { return no(format!("Aave takes {} only in isolation: alone, and not for a loan in {}. This loop is not possible.", c.sym, d.sym)); }
    if d.on(62) && others(0, d.id) { return no(format!("Aave lends {} only to wallets with no other loan, and this one has one.", d.sym)); }
    let mode = pick(b, part).map_err(ToolError)?;
    let (ltv, lt) = b.limits(mode);

    let mut l: Vec<Value> = vec![];
    if from_coin { l.push(json!({ "do": "swap", "args": { "tokenIn": "ETH", "tokenOut": c.asset, "amount": amount } })); }
    if mode != b.mode {
        let name = b.modes.iter().find(|m| m.id == mode).map(|m| m.name.clone()).unwrap_or_default();
        l.push(json!({ "do": "loop_mode", "args": { "mode": mode, "name": name, "limits": format!("borrow up to {}%, sold at {}%", crate::pools::num_text(ltv * 100.0), crate::pools::num_text(lt * 100.0)) } }));
    }
    let lend = |amount: String| b.on.step(if aave { "lend" } else { "loop_lend" }, json!({ "token": c.asset, "amount": amount }));
    l.push(lend(if from_coin { format!("$1.{}", c.asset) } else { amount.clone() }));
    // Aave turns a first deposit on as collateral by itself, but not one that was turned off, or that counts only in a mode.
    if aave && !has(b.uses, 2 * c.id + 1) && (!c.supplied.is_zero() || c.bits(0, 16) == 0) { l.push(json!({ "do": "loop_collateral", "args": { "token": c.asset } })); }
    let rounds = asked.min((ACTIONS - l.len()) / 3);

    // What is there already counts, in the mode the loop runs in.
    let mine = if has(b.uses, 2 * c.id + 1) { c.usd(c.supplied) } else { 0.0 };
    let (was_ltv, was_lt) = b.limits(b.mode);
    let idle = if mine == 0.0 { c.usd(c.supplied) } else { 0.0 };
    let have = Account { weighted: b.coll * b.lt + mine * (lt - was_lt) + idle * lt, room: b.coll * b.ltv + mine * (ltv - was_ltv) + idle * ltv, debt: b.debt };
    let s = slip(a);
    let o = forecast(have, c.usd(U256::from(put)), part, AFTER_FEE * after_slip(&s), rounds, (ltv, lt));
    let loan = if b.debt > 0.01 { format!(" This wallet already owes ${} on {}, and that counts.", short(b.debt), b.on.name()) } else { String::new() };
    if !o.fits { return no(format!("Refused: this is more than {} lends to this wallet.{loan} Use a lower ltvPct.", b.on.name())); }
    if o.low < LOW { return no(format!("Refused: on the way the health factor would fall to {:.2}, under {LOW}.{loan} Use a lower ltvPct.", o.low)); }
    if o.end < END { return no(format!("Refused: the loop would end with a health factor of {:.2}, under {END}.{loan} Use a lower ltvPct.", o.end)); }
    if o.supplied / c.px() > b.can_put { return no(format!("{} has room for only {} more {} on this chain, and this loop supplies about {}.", b.on.name(), short(b.can_put), c.sym, short(o.supplied / c.px()))); }
    if o.owed / d.px() > b.can_owe { return no(format!("{} can lend only {} more {} on this chain right now, and this loop borrows about {}.", b.on.name(), short(b.can_owe), d.sym, short(o.owed / d.px()))); }
    // The first loan is the smallest: later ones add to it.
    let first = d.human(d.owed) + c.usd(U256::from(put)) * part / d.px();
    if first < b.least { return no(format!("{} lends at least {} {} in this market, and the first loan would be {}. Start with about {} {} or more.", b.on.name(), short(b.least), d.sym, short(first), short((b.least - d.human(d.owed)) * d.px() / part / c.px() * 1.01), c.sym)); }

    for n in 1..=rounds {
        let mut x = json!({ "token": d.asset, "collateral": c.asset, "ltvPct": part * 100.0, "round": n });
        if rounds < asked { x["asked"] = json!(asked); }
        l.push(b.on.step("loop_borrow", x));
        l.push(json!({ "do": "swap", "args": { "tokenIn": d.asset, "tokenOut": c.asset, "amount": format!("${}.{}", l.len(), d.asset), "slippageBps": s } }));
        l.push(lend(format!("${}.{}", l.len(), c.asset)));
    }
    Ok((format!("Loop {} against {} on {}", c.sym, d.sym, b.on.name()), l))
}

/// The wallet's account now, in dollars, and how much of the collateral token stands behind it.
fn account(b: &Book) -> (Account, f64) {
    let a = Account { weighted: b.coll * b.lt, room: b.coll * b.ltv, debt: b.debt };
    (a, b.c.usd(b.c.supplied).min(b.c.usd(b.c.liquidity)))
}

fn rule(b: &Book) -> Rule {
    let (ltv, lt) = b.limits(b.mode);
    // Not counted as collateral: it can leave freely, and then nothing else is measured by it.
    if !has(b.uses, 2 * b.c.id + 1) { return Rule { lt: 1e-9, ltv: None }; }
    Rule { lt, ltv: b.fixed.map(|_| ltv.max(1e-9)) }
}

/// What a swap of so many dollars of collateral keeps for sure, by a real quote with all fees.
async fn keeps(ctx: &Ctx<'_>, chain: i64, b: &Book, usd: f64, s: &Value) -> Result<f64, String> {
    let n = b.c.raw_of_usd(usd).max(1);
    let raw = n.to_string();
    let ask = || crate::swap::kyber_quote(ctx.http, chain, &b.c.asset, &b.d.asset, &raw, b.d.dec, b.c.dec, Some(crate::swap::BTB_SWAP_FEE_BPS));
    let mut q = ask().await;
    for wait in [1500, 4000] {
        if !q.as_ref().err().is_some_and(|e| e.contains("429")) { break; }
        tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
        q = ask().await;
    }
    let q = q?;
    let out = q.amount_out.parse::<f64>().unwrap_or(0.0) / 10f64.powi(b.d.dec as i32) * b.d.px();
    let k = out / b.c.usd(U256::from(n)) * after_slip(s);
    if k > 0.0 { Ok(k) } else { Err(format!("no price for selling {} right now", b.c.sym)) }
}

async fn close(a: &Map<String, Value>, b: &Book, chain: i64, ctx: &Ctx<'_>) -> Result<(String, Vec<Value>), ToolError> {
    let no = |t: String| Err(ToolError(t));
    let (c, d) = (&b.c, &b.d);
    let (acc, held) = account(b);
    let (hf, ru) = (b.hf(), rule(b));
    if hf <= 1.002 { return no(format!("The health factor is {hf:.3}: nothing can be withdrawn. Repay some {} from the wallet first.", d.sym)); }
    let s = slip(a);
    let owed = d.usd(d.owed);
    let k = keeps(ctx, chain, b, free(&acc, held, ru).min(owed * 1.02), &s).await.map_err(|e| ToolError(format!("The loop cannot be closed now: {e}.")))?;
    let (n, whole) = cycles(acc, held, owed, ru, k, 3);
    let (n, whole) = if whole { (n, true) } else { cycles(acc, held, owed, ru, k, ACTIONS / 3) };
    if n == 0 { return no(format!("Too little {} can be withdrawn safely at a health factor of {hf:.3} to repay anything. Repay some {} from the wallet first.", c.sym, d.sym)); }
    let mut l: Vec<Value> = vec![];
    for i in 1..=n {
        let last = whole && i == n;
        l.push(b.on.step("loop_withdraw", json!({ "token": c.asset, "debt": d.asset, "part": if last { "last" } else { "most" }, "slippageBps": s })));
        l.push(json!({ "do": "swap", "args": { "tokenIn": c.asset, "tokenOut": d.asset, "amount": format!("${}.{}", l.len(), c.asset), "slippageBps": s } }));
        l.push(b.on.step(if b.on == On::Aave { "repay" } else { "loop_repay" }, json!({ "token": d.asset, "amount": if last { "max".to_string() } else { format!("${}.{}", l.len(), d.asset) } })));
    }
    // Another loan of this wallet stays: the rest may only leave as far as that one is as safe as now.
    let (other, keep) = (b.debt - owed, (hf * 1000.0).ceil() / 1000.0);
    let rest = if other < 0.01 { held } else { (acc.weighted - owed / k * ru.lt - keep.max(END) * other) / ru.lt };
    if whole && rest > 1.0 { l.push(b.on.step("loop_withdraw", json!({ "token": c.asset, "debt": d.asset, "part": "rest", "keepHealth": keep }))); }
    Ok((format!("Close the {} and {} loop on {}{}", c.sym, d.sym, b.on.name(), if whole { "" } else { ", first part" }), l))
}

// ---- single steps, built on what the steps before leave ----

pub enum Next {
    /// Another builder does it.
    Build(&'static str, Map<String, Value>),
    /// A transaction of its own, and its label.
    Sign(Value, String),
}

fn arg<'a>(a: &'a Map<String, Value>, k: &str) -> Result<&'a str, String> { a.get(k).and_then(|v| v.as_str()).ok_or_else(|| format!("{k} is missing")) }

/// Called on top of the earlier steps; `done` is what each of them moved.
pub async fn step(name: &str, a: &Map<String, Value>, done: &[&IndexMap<String, i128>], chain: i64, wallet: &str, ctx: &Ctx<'_>) -> Result<Next, String> {
    let sign = |to: &str, data: Vec<u8>, label: String| Next::Sign(json!({ "transactions": [{ "label": label, "to": to, "data": format!("0x{}", data.iter().map(|x| format!("{x:02x}")).collect::<String>()), "value": "0x0" }] }), label.clone());
    let pool = || crate::loans::pools(chain).into_iter().find(|p| p.0 == "Aave V3").map(|p| p.1).ok_or("Aave V3 is not on this chain");
    let of = |t: ToolError| t.0;
    let on = On::of(a, chain)?;
    // Compound: one function puts a token in, be it collateral or a repayment, and one takes it out, be it collateral or a loan.
    let word = |x: U256| format!("0x{x:064x}");
    match name {
        "loop_lend" | "loop_repay" => {
            let On::Compound(m) = &on else { return Err("market is missing".into()) };
            let (t, sym, dec) = token(ctx, chain, arg(a, "token")?).await.map_err(of)?;
            let want = arg(a, "amount")?;
            let r = crate::positions::mc(ctx.http, chain, &[(m.clone(), call("borrowBalanceOf(address)", &[wallet])), (t.clone(), call("balanceOf(address)", &[wallet])), (t.clone(), call("allowance(address,address)", &[wallet, m]))]).await;
            let n = |i: usize| w(&r[i], 0).map(|x| x.saturating_to::<u128>()).ok_or("Compound could not be read right now. Try again in a moment.");
            let (owed, held, allowed) = (n(0)?, n(1)?, n(2)?);
            let (repay, all) = (name == "loop_repay", want == "max");
            if repay && owed == 0 { return Err(format!("this wallet owes no {sym} in this market")); }
            // Interest runs until it is signed: "max" approves a little more and pays what is owed then.
            let pay = if all && repay { owed + owed / 1000 + 1 } else if all { held } else { let x = parse_units(want, dec).map_err(of)?; if repay { x.min(owed) } else { x } };
            if pay == 0 { return Err(format!("there is no {sym} to put in")); }
            if held < if repay { pay.min(owed) } else { pay } { return Err(format!("the wallet holds {} {sym}, less than {}", units(held, dec), units(pay, dec))); }
            let hex = |d: Vec<u8>| format!("0x{}", d.iter().map(|x| format!("{x:02x}")).collect::<String>());
            let label = match (repay, all) { (true, true) => format!("Repay all {sym} debt on Compound (about {})", units(owed, dec)), (true, false) => format!("Repay {} {sym} on Compound", units(pay, dec)), _ => format!("Lend {} {sym} on Compound", units(pay, dec)) };
            let mut txs = vec![];
            if allowed < pay { txs.push(json!({ "label": format!("Approve exactly {} {sym} for Compound", units(pay, dec)), "to": t, "data": crate::builders::approve_data(m, pay), "value": "0x0" })); }
            txs.push(json!({ "label": label, "to": m, "data": hex(call("supply(address,uint256)", &[&t, &word(if repay && all { U256::MAX } else { U256::from(pay) })])), "value": "0x0" }));
            Ok(Next::Sign(json!({ "transactions": txs }), label))
        }
        "loop_mode" => {
            let id = a.get("mode").and_then(|v| v.as_u64()).filter(|m| *m < 256).ok_or("mode must be a number")?;
            let label = if id == 0 { "Set Aave back to its normal limits".to_string() } else { format!("Turn on Aave's mode {}{}", a.get("name").and_then(|v| v.as_str()).filter(|n| !n.is_empty()).unwrap_or(&id.to_string()), a.get("limits").and_then(|v| v.as_str()).map(|l| format!(" ({l})")).unwrap_or_default()) };
            Ok(sign(&pool()?, call("setUserEMode(uint8)", &[&num(id)]), label))
        }
        "loop_collateral" => {
            let t = token(ctx, chain, arg(a, "token")?).await.map_err(of)?;
            Ok(sign(&pool()?, call("setUserUseReserveAsCollateral(address,bool)", &[&t.0, &num(1)]), format!("Use {} as collateral on Aave", t.1)))
        }
        "loop_borrow" => {
            let b = book(ctx, chain, wallet, arg(a, "collateral")?, arg(a, "token")?, &on, false).await.map_err(of)?;
            // The last supply before this step.
            let put = done.iter().rev().filter_map(|m| m.get(&b.c.asset)).find(|v| **v < 0).ok_or_else(|| format!("no step before this one supplies {}", b.c.sym))?.unsigned_abs();
            let raw = loan_for(put, &b.c, &b.d, part_of(a).map_err(of)?);
            if raw == 0 { return Err("the amount is too small to borrow anything".into()); }
            if let On::Compound(m) = &on {
                let hf = b.coll * b.lt / (b.debt + b.d.usd(U256::from(raw)));
                if hf < LOW { return Err(format!("after this loan the health factor would be {hf:.2}, under {LOW}. Use a lower ltvPct")); }
                let Next::Sign(mut r, label) = sign(m, call("withdraw(address,uint256)", &[&b.d.asset, &word(U256::from(raw))]), format!("Borrow {} {} from Compound", units(raw, b.d.dec), b.d.sym)) else { unreachable!() };
                r["after"] = json!({ "healthFactor": (hf * 100.0).round() / 100.0 });
                return Ok(Next::Sign(r, label));
            }
            Ok(Next::Build("build_borrow", json!({ "token": b.d.asset, "amount": units(raw, b.d.dec), "minHealthFactor": LOW }).as_object().cloned().unwrap_or_default()))
        }
        "loop_withdraw" => {
            let b = book(ctx, chain, wallet, arg(a, "token")?, arg(a, "debt")?, &on, false).await.map_err(of)?;
            let (acc, held) = account(&b);
            if b.c.supplied.is_zero() { return Err(format!("there is no {} left on {}", b.c.sym, on.name())); }
            let ru = rule(&b);
            let out = free(&acc, held, ru);
            let usd = match arg(a, "part")? {
                "last" => {
                    let s = slip(a);
                    let owed = b.d.usd(b.d.owed) * CUSHION;
                    // Asked twice: the price of the amount itself, not of a guess.
                    let mut k = AFTER_FEE * after_slip(&s);
                    for _ in 0..2 { k = keeps(ctx, chain, &b, owed / k, &s).await?; }
                    if owed / k > out { return Err(format!("the price moved: the loan no longer closes in this many steps (it takes ${} of {}, and only ${} can leave now). Build the close again", short(owed / k), b.c.sym, short(out))); }
                    owed / k
                }
                "rest" => {
                    // Under a cent is interest of this second.
                    if b.debt < 0.01 { f64::INFINITY } else { ((acc.weighted - a.get("keepHealth").and_then(|v| v.as_f64()).unwrap_or(END).max(END) * acc.debt) / ru.lt).clamp(0.0, free(&acc, held, ru)) }
                }
                _ => out,
            };
            let amount = if usd >= b.c.usd(b.c.supplied) && b.debt < 0.01 { "max".to_string() } else { units(b.c.raw_of_usd(usd).min(b.c.supplied.saturating_to()), b.c.dec) };
            if amount != "max" && usd < 0.01 { return Err(format!("no more {} can be withdrawn safely now", b.c.sym)); }
            if let On::Compound(m) = &on {
                let raw = if amount == "max" { b.c.supplied.saturating_to() } else { parse_units(&amount, b.c.dec).map_err(of)? };
                return Ok(sign(m, call("withdraw(address,uint256)", &[&b.c.asset, &word(U256::from(raw))]), format!("Withdraw {}{} {} from Compound", if amount == "max" { "all " } else { "" }, units(raw, b.c.dec), b.c.sym)));
            }
            Ok(Next::Build("build_withdraw", json!({ "token": b.c.asset, "amount": amount }).as_object().cloned().unwrap_or_default()))
        }
        _ => Err(format!("\"{name}\" is not a step of a loop")),
    }
}

// ---- what the whole list leaves ----

/// The last loop step in a list: (collateral, debt, opens, its arguments).
fn pair(l: &[Value]) -> Option<(&str, &str, bool, &Map<String, Value>)> {
    l.iter().rev().find_map(|x| { let a = x["args"].as_object()?; match x["do"].as_str()? {
        "loop_borrow" => Some((x["args"]["collateral"].as_str()?, x["args"]["token"].as_str()?, true, a)),
        "loop_withdraw" => Some((x["args"]["token"].as_str()?, x["args"]["debt"].as_str()?, false, a)),
        _ => None,
    } })
}

pub fn is_loop(l: &[Value]) -> bool { pair(l).is_some() }

/// Where the collateral starts to be sold when only the pair's price moves.
#[derive(Debug)]
struct Sold { of: String, price: f64, now: f64, unit: String, move_pct: f64 }

fn sold_at(b: &Book) -> Option<Sold> {
    let lt = b.limits(b.mode).1;
    let (vc, vd) = (b.c.usd(b.c.supplied), b.d.usd(b.d.owed));
    if vd < 0.01 || vc <= 0.0 { return None; }
    let weighted = b.coll * b.lt;
    let row = |of: &str, now: f64, unit: &str, x: f64| Some(Sold { of: of.into(), price: now * x, now, unit: unit.into(), move_pct: (x - 1.0) * 100.0 });
    if b.c.dollar() && !b.d.dollar() { return row(&b.d.sym, b.d.px(), "USD", (weighted - (b.debt - vd)) / vd); }
    let x = (b.debt - (weighted - vc * lt)) / (vc * lt);
    if x <= 0.0 { return None; }
    if b.d.dollar() { row(&b.c.sym, b.c.px(), "USD", x) } else { row(&b.c.sym, b.c.px() / b.d.px(), &b.d.sym, x) }
}

/// Read on top of the whole list. Err when a new loop would end too close to its liquidation, or a close makes a loan worse.
pub async fn end(l: &[Value], results: &[&Value], before: Option<f64>, chain: i64, wallet: &str, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let Some((c, d, opens, a)) = pair(l) else { return Ok(Value::Null) };
    let b = book(ctx, chain, wallet, c, d, &On::of(a, chain).map_err(ToolError)?, false).await?;
    let hf = b.hf();
    if opens && hf < END { return Err(ToolError(format!("Refused, so no link was made: the loop would end with a health factor of {hf:.2}, under {END}. Use a lower ltvPct."))); }
    if !opens && before.is_some_and(|x| hf < x) { return Err(ToolError(format!("Refused, so no link was made: selling {} costs so much now that the loan would be less safe than before (health factor {hf:.3}).", b.c.sym))); }
    let r2 = |x: f64| crate::pools::num((x * 100.0).round() / 100.0);
    let (vc, vd) = (b.c.usd(b.c.supplied), b.d.usd(b.d.owed));
    // Both in the market's own prices: what went into the swaps less what came out, and BTB's share of it.
    let (mut cost, mut fee, mut swaps, mut sold_usd) = (0.0, 0.0, 0, 0.0);
    for q in results.iter().map(|r| &r["quote"]).filter(|q| q["btbFeePct"].as_f64().unwrap_or(0.0) > 0.0) {
        let n = |k: &str| q[k].as_str().and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.0);
        let px = |k: &str| if q[k].as_str() == Some(b.c.sym.as_str()) { b.c.px() } else { b.d.px() };
        let got = n("amountOutExact") * px("symbolOut");
        sold_usd += n("amountIn") * px("symbolIn");
        cost += n("amountIn") * px("symbolIn") - got;
        fee += got / AFTER_FEE * (1.0 - AFTER_FEE);
        swaps += 1;
    }
    // A thin pool eats a loop round after round. A close may be worth it all the same: it only warns, as every swap does.
    if opens && cost > sold_usd * MOST_COST { return Err(ToolError(format!("Refused, so no link was made: the swaps would lose {:.1}% of what goes through them, the BTB fee included. The pools are too thin for this amount.", cost / sold_usd * 100.0))); }
    let low = if opens { results.iter().filter_map(|r| r["after"]["healthFactor"].as_f64()).fold(f64::INFINITY, f64::min) } else { before.filter(|x| x.is_finite()).map_or(f64::INFINITY, floor) };
    let sold = sold_at(&b);
    let has_debt = b.debt >= 0.01;
    let lev = (vc > vd && vd >= 0.01).then(|| vc / (vc - vd));
    let row = |k: &str, v: String| json!({ "label": k, "value": v });
    let mut rows = vec![
        row("Supplied after", format!("{} {}", short(b.c.human(b.c.supplied)), b.c.sym)),
        row("Owed after", format!("{} {}", short(b.d.human(b.d.owed)), b.d.sym)),
    ];
    let mut warnings: Vec<String> = vec![];
    let when = sold.as_ref().map(|s| {
        let at = if s.unit == "USD" { format!("${}", short(s.price)) } else { format!("{} {}", short(s.price), s.unit) };
        (format!("{} {} about {:.0}%, to {at}", s.of, if s.move_pct > 0.0 { "rises" } else { "falls" }, s.move_pct.abs()), s.move_pct > 0.0)
    });
    if has_debt {
        rows.push(row("Health factor after", format!("{hf:.2}. Under 1, the collateral can be sold")));
        if let Some((t, _)) = &when { rows.push(row("Collateral is sold if", t.clone())); }
        rows.push(row("Borrow rate", format!("{:.2}% a year now. It is variable, so it can change", b.borrow_apy)));
        if b.on == On::Aave { rows.push(row("Aave mode", b.mode_name())); }
        warnings.push(match &when { Some((t, _)) => format!("{} If {t}, your {} can be sold.", crate::lend::MUST_REPAY, b.c.sym), None => crate::lend::MUST_REPAY.to_string() });
    }
    if opens && b.c.dollar() && !b.d.dollar() { warnings.push(format!("This is a bet that {} falls. You lose money when it rises.", b.d.sym)); }
    if low < 1.2 { warnings.push(format!("Between two steps the health factor is as low as {low:.2}. If your wallet asks for each step alone, sign them without a break.")); }
    if swaps > 0 { 
        // A swap can beat the market's own price; then the fee is all there is to tell.
        if cost > fee { rows.push(row("Cost of the swaps", format!("about {}, the BTB fee included", crate::preview::usd(cost)))); }
        rows.push(row("BTB fee in all", format!("about {}", crate::preview::usd(fee))));
    }
    let mut o = json!({
        "kind": if opens { "open" } else { "close" }, "protocol": format!("{} V3", b.on.name()),
        "supplied": { "symbol": b.c.sym, "amount": units(b.c.supplied.saturating_to(), b.c.dec), "usd": r2(vc) },
        "owed": { "symbol": b.d.sym, "amount": units(b.d.owed.saturating_to(), b.d.dec), "usd": r2(vd) },
        "account": { "collateralUsd": r2(b.coll), "debtUsd": r2(b.debt) },
        "healthFactor": if has_debt { json!((hf * 1000.0).floor() / 1000.0) } else { json!("no debt") },
        "lowestHealthFactorOnTheWay": if low.is_finite() { json!(low) } else { Value::Null },
        "leverage": lev.map(r2), "mode": (b.on == On::Aave).then(|| b.mode_name()), "borrowApyPct": r2(b.borrow_apy), "supplyApyPct": r2(b.supply_apy),
        "liquidation": sold.map(|s| json!({ "token": s.of, "price": s.price, "priceNow": s.now, "unit": s.unit, "movePct": r2(s.move_pct) })),
        "fees": { "swaps": swaps, "btbUsd": r2(fee), "swapCostUsd": r2(cost), "note": "swapCostUsd is what the swaps lose against the prices the market itself uses, the BTB fee included." },
    });
    if opens {
        let ran = l.iter().filter(|x| x["do"] == "loop_borrow").count();
        if let Some(n) = l.iter().find_map(|x| x["args"]["asked"].as_u64()) { warnings.push(format!("Only {ran} of {n} rounds fit into one list.")); }
        o["rounds"] = json!(ran);
    } else if vd >= 0.01 {
        let (acc, held) = account(&b);
        let k = if swaps > 0 { results.iter().rev().find(|r| r["quote"]["amountOutExact"].is_string()).and_then(|r| Some(r["quote"]["minReceived"].as_str()?.parse::<f64>().ok()? * b.d.px() / (r["quote"]["amountIn"].as_str()?.parse::<f64>().ok()? * b.c.px()))).unwrap_or(AFTER_FEE) } else { AFTER_FEE };
        // One link carries four rounds, or the last three with the withdrawal of the rest.
        let (n, whole) = cycles(acc, held, vd, rule(&b), k, 100);
        let more = whole.then(|| 1 + n.saturating_sub(3).div_ceil(4));
        let text = format!("Not finished: {} {} is still owed and {} {} is still on {}.", short(b.d.human(b.d.owed)), b.d.sym, short(b.c.human(b.c.supplied)), b.c.sym, b.on.name());
        warnings.insert(0, format!("{text} {}", match more { Some(1) => "Close it again after this one is confirmed: one more signature.".to_string(), Some(m) => format!("Close it again after this one is confirmed: about {m} more signatures."), None => format!("Selling {} alone will not repay it all.", b.c.sym) }));
        o["unfinished"] = json!({ "owed": o["owed"], "supplied": o["supplied"], "signaturesLeft": more, "healthFactorBefore": before.filter(|x| x.is_finite()).map(|x| (x * 1000.0).floor() / 1000.0), "next": "After this link is confirmed, call the same recipe loop_close again." });
    } else {
        if b.debt >= 0.01 { warnings.push("Another loan of this wallet stays open there, so some collateral may stay there.".into()); }
        warnings.push(format!("A little {} can be left over in the wallet: the last swap buys slightly more than is owed.", b.d.sym));
    }
    o["rows"] = json!(rows);
    o["warnings"] = json!(warnings);
    Ok(o)
}

/// The health factor now, before a close; None for a new loop, which is not measured by it.
pub async fn health(l: &[Value], chain: i64, wallet: &str, ctx: &Ctx<'_>) -> Option<f64> {
    let (c, d, opens, a) = pair(l)?;
    if opens { return None; }
    Some(book(ctx, chain, wallet, c, d, &On::of(a, chain).ok()?, false).await.ok()?.hf())
}

// ---- said in one sentence ----

/// One action: its name, whether it is for the full amount, and what it moved: (symbol, amount, what a lender's token is).
pub struct Did { pub name: String, pub all: bool, pub moved: Vec<(String, f64, Option<Of>)> }

/// A loop told as one: also one written out by hand from lend, borrow and swap. None for every other list.
pub fn say(l: &[Did]) -> Option<String> {
    let act = |d: &Did| match d.name.as_str() { "loop_lend" => "lend", "loop_borrow" => "borrow", "loop_repay" => "repay", "loop_withdraw" => "withdraw", "loop_mode" | "loop_collateral" => "", x => match x { "lend" => "lend", "borrow" => "borrow", "swap" => "swap", "repay" => "repay", "withdraw" => "withdraw", _ => "other" } };
    let names: Vec<&str> = l.iter().map(act).filter(|x| !x.is_empty()).collect();
    if names.contains(&"other") { return None; }
    // The sum an action moves in or out, of one token only.
    let sum = |name: &str, out: bool| -> Option<(String, f64, usize)> {
        let mut o: Option<(String, f64, usize)> = None;
        for d in l.iter().filter(|d| act(d) == name) {
            let m = d.moved.iter().find(|m| m.2.is_none() && m.1 != 0.0 && (m.1 < 0.0) == out)?;
            match &mut o { None => o = Some((m.0.clone(), m.1.abs(), 1)), Some(x) if x.0 == m.0 => { x.1 += m.1.abs(); x.2 += 1; } _ => return None }
        }
        o
    };
    let first = names.iter().position(|x| *x != "swap")?;
    match names[first] {
        "lend" if names[first..].windows(3).any(|w| w == ["borrow", "swap", "lend"]) && !names.iter().any(|x| matches!(*x, "repay" | "withdraw")) => {
            let (lent, owed) = (sum("lend", true)?, sum("borrow", false)?);
            let start = l.iter().find(|d| act(d) == "lend")?.moved.iter().find(|m| m.2.is_none() && m.1 < 0.0)?.1.abs();
            Some(format!("Start with {} {}, borrow {} {} in {} round{}, and supply {} {} in all.", short(start), lent.0, short(owed.1), owed.0, owed.2, if owed.2 == 1 { "" } else { "s" }, short(lent.1), lent.0))
        }
        "withdraw" if names.windows(3).any(|w| w == ["withdraw", "swap", "repay"]) && !names.iter().any(|x| matches!(*x, "lend" | "borrow")) => {
            let (out, paid, sold) = (sum("withdraw", false)?, sum("repay", true)?, sum("swap", true)?);
            if sold.0 != out.0 { return None; }
            let rest = out.1 - sold.1;
            if !l.iter().any(|d| act(d) == "repay" && d.all) { return Some(format!("Sell {} {} to repay {} {}. Part of the loan stays open.", short(sold.1), sold.0, short(paid.1), paid.0)); }
            Some(format!("Sell {} {} to repay your {} {} loan in full{}.", short(sold.1), sold.0, short(paid.1), paid.0, if rest > out.1 * 0.001 { format!(", and withdraw {} {}", short(rest), out.0) } else { String::new() }))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aave_wsteth() -> Book {
        let b = |i: u64| U256::from(1u8) << (i as usize);
        let cfg = |ltv: u64, lt: u64| U256::from(ltv | (lt << 16) | (1 << 56) | (1 << 58));
        Book {
            modes: vec![
                Mode { id: 1, name: "ETH correlated".into(), ltv: 0.90, lt: 0.93, collateral: b(3), borrow: b(0), zero: U256::ZERO },
                Mode { id: 8, name: "wstETH/WETH".into(), ltv: 0.93, lt: 0.95, collateral: b(3), borrow: b(0), zero: U256::ZERO },
            ],
            c: Side { id: 3, sym: "wstETH".into(), dec: 18, cfg: cfg(7500, 7900), price: U256::from(400_000_000_000u64), unit: 1.0, ..Default::default() },
            d: Side { id: 0, sym: "WETH".into(), dec: 18, cfg: cfg(8100, 8400), price: U256::from(320_000_000_000u64), unit: 1.0, ..Default::default() },
            ..Default::default()
        }
    }

    #[test]
    fn a_mode_is_changed_only_when_needed() {
        let mut b = aave_wsteth();
        assert_eq!(pick(&b, 0.60).unwrap(), 0);
        // 0.79 / 0.75 is 1.053: just safe. Over the normal limit it takes the mode that sells last.
        assert_eq!(pick(&b, 0.75).unwrap(), 0);
        assert_eq!(pick(&b, 0.80).unwrap(), 8);
        assert!(pick(&b, 0.92).unwrap_err().contains("at most 90.4%"));
        // A loan in another token keeps the wallet out of modes that do not lend it.
        b.uses = U256::from(1u8) << 8;
        assert!(pick(&b, 0.80).is_err());
        // USDC on Aave today: a liquidation threshold, but nothing can be borrowed.
        let mut b = aave_wsteth();
        b.modes.clear();
        b.c.cfg = U256::from(7800u64 << 16);
        assert!(pick(&b, 0.10).unwrap_err().contains("lends nothing"));
    }

    #[test]
    fn a_loop_adds_up() {
        let none = Account { weighted: 0.0, room: 0.0, debt: 0.0 };
        let o = forecast(none, 1000.0, 0.6, 1.0, 3, (0.75, 0.79));
        // 1000 + 600 + 360 + 216 supplied, 600 + 360 + 216 owed.
        assert!((o.supplied - 2176.0).abs() < 1e-9 && (o.owed - 1176.0).abs() < 1e-9 && o.fits);
        assert!((o.end - 2176.0 * 0.79 / 1176.0).abs() < 1e-9 && (o.low - 0.79 / 0.6).abs() < 1e-9);
        // An old loan counts.
        let old = Account { weighted: 790.0, room: 750.0, debt: 740.0 };
        let o = forecast(old, 100.0, 0.7, 0.985, 1, (0.75, 0.79));
        assert!(o.fits && o.low < 1.08 && o.end < 1.16);
        assert!(!forecast(old, 100.0, 0.9, 0.985, 1, (0.75, 0.79)).fits);
    }

    #[test]
    fn a_loan_is_a_share_of_what_was_supplied() {
        let mut b = aave_wsteth();
        assert_eq!(loan_for(10u128.pow(18), &b.c, &b.d, 0.6), 750_000_000_000_000_000);
        b.c.dec = 6;
        assert_eq!(loan_for(1_000_000, &b.c, &b.d, 0.6), 750_000_000_000_000_000);
    }

    #[test]
    fn a_close_counts_its_rounds() {
        let aave = Rule { lt: 0.79, ltv: None };
        let a = |c: f64, d: f64, r: Rule| Account { weighted: c * r.lt, room: c * r.ltv.unwrap_or(0.0), debt: d };
        assert_eq!(cycles(a(2176.0, 1176.0, aave), 2176.0, 1176.0, aave, 0.985, 4), (2, true));
        // Very high leverage takes many; it is never said to be closed when it is not.
        let tight = Rule { lt: 0.95, ltv: None };
        let (n, whole) = cycles(a(1000.0, 930.0, tight), 1000.0, 930.0, tight, 0.985, 4);
        assert!(n == 4 && !whole);
        assert!(cycles(a(1000.0, 930.0, tight), 1000.0, 930.0, tight, 0.985, 100).1);
        // Compound: what leaves is measured by the loan limit, not only by the health.
        let comp = Rule { lt: 0.85, ltv: Some(0.8) };
        let x = a(1000.0, 700.0, comp);
        assert!((free(&x, 1000.0, comp) - (800.0 - 700.7) / 0.8).abs() < 1e-6);
        assert_eq!(free(&a(1000.0, 820.0, comp), 1000.0, comp), 0.0);
        assert_eq!(free(&a(1000.0, 0.0, comp), 1000.0, comp), 1000.0);
        // Health never goes under the floor.
        let left = 2176.0 - free(&a(2176.0, 1176.0, aave), 2176.0, aave);
        assert!((left * 0.79 / 1176.0 - LOW).abs() < 1e-9);
        assert!(floor(1.02) > 1.0 && floor(1.02) < 1.02);
    }

    #[test]
    fn a_loop_is_said_in_one_sentence() {
        let d = |n: &str, all: bool, m: &[(&str, f64)]| Did { name: n.into(), all, moved: m.iter().map(|x| (x.0.to_string(), x.1, None)).collect() };
        let open = [d("lend", false, &[("wstETH", -1.0)]), d("loop_borrow", false, &[("WETH", 0.75)]), d("swap", false, &[("WETH", -0.75), ("wstETH", 0.59)]), d("lend", false, &[("wstETH", -0.59)])];
        assert_eq!(say(&open).unwrap(), "Start with 1 wstETH, borrow 0.75 WETH in 1 round, and supply 1.59 wstETH in all.");
        let close = |all| [d("loop_withdraw", false, &[("USDC", 700.0)]), d("swap", false, &[("USDC", -700.0), ("WETH", 0.2)]), d("loop_repay", all, &[("WETH", -0.2)]), d("loop_withdraw", false, &[("USDC", 500.0)])];
        assert_eq!(say(&close(true)).unwrap(), "Sell 700 USDC to repay your 0.2 WETH loan in full, and withdraw 500 USDC.");
        assert!(say(&close(false)).unwrap().ends_with("Part of the loan stays open."));
        for t in [say(&open), say(&close(true)), say(&close(false))] { assert!(t.unwrap().split_whitespace().count() <= 20); }
        // Not loops.
        assert!(say(&[d("lend", false, &[("WETH", -1.0)]), d("borrow", false, &[("USDC", 5.0)])]).is_none());
        assert!(say(&[d("repay", true, &[("USDC", -5.0)]), d("withdraw", true, &[("WETH", 1.0)])]).is_none());
        assert!(say(&[d("add_liquidity", false, &[])]).is_none());
    }

    #[test]
    fn a_step_only_goes_to_a_known_market() {
        let a = |m: &str| json!({ "market": m }).as_object().cloned().unwrap();
        assert_eq!(On::of(&Map::new(), 1).unwrap(), On::Aave);
        assert_eq!(On::of(&a("0xA17581A9E3356d9A858b789D68B4d866e593aE94"), 1).unwrap().name(), "Compound");
        assert!(On::of(&a("0xA17581A9E3356d9A858b789D68B4d866e593aE94"), 8453).is_err() && On::of(&a("0x000000000000000000000000000000000000dead"), 1).is_err());
    }

    /// Opens a loop on a local copy of Base, then closes it from what is really there. Nothing leaves this machine.
    /// anvil --fork-url <a Base node> --port 8543, then
    /// AUTOLP_FORK=http://127.0.0.1:8543 WALLET=0x... C=wstETH D=WETH AMOUNT=1 ROUNDS=3 LTV=60 cargo test open_then_close -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn open_then_close_on_a_fork() {
        let http = reqwest::Client::builder().user_agent("btb-api/0.1").build().unwrap();
        let env = |k: &str, or: &str| std::env::var(k).unwrap_or(or.into());
        let url = std::env::var("AUTOLP_FORK").expect("only on a local copy");
        assert!(url.starts_with("http://127.0.0.1:"));
        let (wallet, c, d) = (env("WALLET", "").to_lowercase(), env("C", "wstETH"), env("D", "WETH"));
        let index = crate::store::Index::default();
        let (snap, feed, catalog, tokens, signed) = (crate::snapshot::Snapshot { pools: Default::default(), updated_at: Default::default(), chains: Default::default() }, crate::rates::Feed, Default::default(), Default::default(), Default::default());
        let ctx = Ctx { snap: &snap, http: &http, convex: "", index: &index, rates: &feed, catalog: &catalog, tokens: &tokens, signed: &signed };
        let rpc = async |m: &str, p: Value| -> Value { http.post(&url).json(&json!({ "jsonrpc": "2.0", "id": 1, "method": m, "params": p })).send().await.unwrap().json::<Value>().await.unwrap() };
        rpc("anvil_impersonateAccount", json!([wallet])).await;
        rpc("anvil_setBalance", json!([wallet, "0x8ac7230489e80000"])).await;
        let held = async |t: &str| crate::builders::balance_of(&http, 8453, &token(&ctx, 8453, t).await.ok().unwrap().0, &wallet).await.ok().unwrap();
        let start = (held(&c).await, held(&d).await);
        let mut closed = false;
        for (n, recipe) in ["loop_open", "loop_close", "loop_close", "loop_close", "loop_close", "loop_close"].iter().enumerate() {
            if n > 0 && closed { break; }
            let a = json!({ "chain": "base", "wallet": wallet, "recipe": recipe, "collateral": c, "debt": d, "amount": env("AMOUNT", "1"), "rounds": env("ROUNDS", "3").parse::<u64>().unwrap(), "ltvPct": env("LTV", "60").parse::<f64>().unwrap() });
            // A bundle is read two blocks behind the newest, and here every transaction is a block.
            rpc("anvil_mine", json!(["0x3"])).await;
            let r = match crate::bundle::build(a.as_object().unwrap(), &ctx).await { Ok(r) => r, Err(e) => panic!("{recipe}: {}", e.0) };
            println!("{recipe}: {}\n  {}", r["summary"], json!({ "p": r["loop"]["protocol"], "s": r["loop"]["supplied"], "o": r["loop"]["owed"], "hf": r["loop"]["healthFactor"], "left": r["loop"]["unfinished"]["signaturesLeft"] }));
            // HALF=4: stop after four transactions and go on the way the sign page does, from what is on chain then.
            let half = env("HALF", "0").parse::<usize>().unwrap();
            let mut left = r["transactions"].as_array().unwrap().clone();
            let (total, mut hashes) = (left.len(), vec![]);
            while !left.is_empty() {
                let t = left.remove(0);
                let h = rpc("eth_sendTransaction", json!([{ "from": wallet, "to": t["to"], "data": t["data"], "value": t["value"], "gas": "0x7a1200" }])).await;
                // The copy fetches state from a public node, so a block can take a while.
                let mut got = Value::Null;
                for _ in 0..240 {
                    got = rpc("eth_getTransactionReceipt", json!([h["result"]])).await;
                    if !got["result"].is_null() { break; }
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                }
                assert_eq!(got["result"]["status"], "0x1", "{} {h}", t["label"]);
                hashes.push(h["result"].clone());
                if hashes.len() == half && !left.is_empty() {
                    let steps: Vec<Value> = (0..total).map(|i| hashes.get(i).map_or(json!({ "status": "not_signed_yet" }), |h| json!({ "status": "confirmed", "hash": h }))).collect();
                    let link = r["signLink"].as_str().unwrap();
                    let again = match crate::bundle::refresh(link.rsplit('/').next().unwrap(), &json!({ "steps": steps }), &ctx).await { Ok(x) => x, Err(e) => panic!("going on: {}", e.0) };
                    left = again["steps"].as_array().unwrap().clone();
                    println!("  stopped after {half} of {total}, went on with {}", left.len());
                }
            }
            closed = n > 0 && r["loop"]["unfinished"].is_null();
            let on = if r["loop"]["protocol"] == "Aave V3" { On::Aave } else { market_of(&ctx, 8453, &d).await.ok().unwrap() };
            let b = book(&ctx, 8453, &wallet, &c, &d, &on, false).await.ok().unwrap();
            println!("  on chain: supplied {} owed {} health {:.4}", units(b.c.supplied.saturating_to(), b.c.dec), units(b.d.owed.saturating_to(), b.d.dec), b.hf());
            if closed { assert!(b.d.owed.is_zero() && b.c.supplied.is_zero()); }
        }
        assert!(closed);
        println!("{c} {} -> {}, {d} {} -> {}", start.0, held(&c).await, start.1, held(&d).await);
    }
}
