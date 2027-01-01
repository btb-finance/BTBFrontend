//! Aave V4: hubs hold the coins, spokes are the markets people use. This file finds every spoke of the known hubs on
//! chain, reads what a wallet has in them, and builds supply, borrow, repay and withdraw.
//!
//! Only the hubs are written here, from Aave's own address book (github.com/bgd-labs/aave-address-book, AaveV4*.sol). The
//! spokes, their coins and rules are asked from the hubs, so a market Aave adds later is found by itself. A spoke that
//! no known hub lists is never used, whatever an API says.

use crate::builders::{approve_data, balance_of, native_balance, pad_addr, pad_u, tx_out, units, wallet_arg, Call};
use crate::lend::MUST_REPAY;
use crate::loans::{f, Lent, Row};
use crate::ownrates::with_num;
use crate::pools::num;
use crate::poolsync::{sel, word_addr};
use crate::tools::{bad, opt_bool, opt_num, opt_str, Ctx, ToolError};
use alloy_primitives::U256;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

/// (chain, name, hub).
const HUBS: &[(i64, &str, &str)] = &[
    (1, "Core", "0xcca852bc40e560adc3b1cc58ca5b55638ce826c9"),
    (1, "Plus", "0x06002e9c4412cb7814a791ea3666d905871e536a"),
    (1, "Prime", "0x943827dca022d0f354a8a8c332da1e5eb9f9f931"),
    (1, "Global Dollar", "0x62d63197660c080236193ca60b70e49a08e90368"),
    (1, "Sentora", "0xd138fcb0e8c52fdbb2ac4573fa4d8925cf11e9c2"),
    (10, "EtherFi Cash", "0x66753c4e3fc84f1ed0e3c267c927284e9d90c572"),
    (8453, "Coinbase Stocks", "0xa4d5947eb727a052bae69c593ffc84247ec9864e"),
    (43114, "Core", "0xd07369fae4a5bb13c9ce446b052c7867b1abdf6e"),
    (5042, "Core", "0x17288dfc86205301064577b98b02b81017e6f79c"),
];
/// Chains where every action was dry run with real wallets (see the live test below).
const BUILT: &[i64] = &[1, 8453, 43114, 5042];
/// The chains read when no chain is named.
pub const CHAINS: &[i64] = &[1, 8453, 43114, 5042, 10];
const KEEP: Duration = Duration::from_hours(1);
/// Aave's amounts of value: a dollar is 1e26, and debts carry 27 more digits.
const DOLLAR: f64 = 1e26;
const RAY: f64 = 1e27;
const ARC_COIN: &str = "0x3600000000000000000000000000000000000000";
/// No limit on what a spoke may take in or lend.
const NO_CAP: u64 = (1 << 40) - 1;
/// The shares of a Coinbase stock and other tokens of Base's own kind can be held back by a list their maker keeps.
const BASE_POLICIES: &str = "0x8453000000000000000000000000000000000002";

pub fn has(chain: i64) -> bool {
    HUBS.iter().any(|h| h.0 == chain) && crate::rpcpool::has_chain(chain)
}
pub fn builds(chain: i64) -> bool {
    has(chain) && BUILT.contains(&chain) && crate::lite::token_chain_id(&chain.to_string()).is_some()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reserve {
    pub id: u64,
    pub token: String,
    pub hub: String,
    pub asset_id: u64,
    pub dec: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spoke {
    pub at: String,
    pub name: String,
    pub oracle: String,
    pub reserves: Vec<Reserve>,
}

fn word(b: &Option<Vec<u8>>, i: usize) -> Option<U256> {
    b.as_ref()?.get(32 * i..32 * i + 32).map(U256::from_be_slice)
}
fn low(x: U256) -> u64 {
    x.saturating_to()
}
fn big(x: U256) -> u128 {
    x.saturating_to()
}
fn call(sig: &str, args: &[String]) -> Vec<u8> {
    let mut d = sel(sig);
    d.extend(crate::poolsync::hexb(&args.concat()));
    d
}
fn n(x: u64) -> String {
    pad_u(x as u128)
}
fn hub_name(chain: i64, hub: &str) -> &'static str {
    HUBS.iter().find(|h| h.0 == chain && h.2.eq_ignore_ascii_case(hub)).map_or("?", |h| h.1)
}
fn cents(x: f64) -> Value {
    num((x * 100.0).round() / 100.0)
}
/// Lower case letters and digits only.
fn plain(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

// ---- the markets ----

/// Every market of a chain, asked from the hubs. Kept an hour; when a read fails the last one is used.
pub async fn spokes(http: &reqwest::Client, chain: i64) -> Result<Arc<Vec<Spoke>>, String> {
    type Kept = HashMap<i64, (Instant, Arc<Vec<Spoke>>)>;
    static KEPT: LazyLock<Mutex<Kept>> = LazyLock::new(Default::default);
    let had = KEPT.lock().unwrap().get(&chain).cloned();
    if let Some((_, v)) = had.as_ref().filter(|x| x.0.elapsed() < KEEP) {
        return Ok(v.clone());
    }
    match futures::join!(find(http, chain), names(http, chain)) {
        (Some(mut v), names) => {
            for s in v.iter_mut() {
                let old = || had.as_ref().and_then(|h| h.1.iter().find(|x| x.at == s.at)).map(|x| x.name.clone());
                s.name = names.get(&s.at).cloned().or_else(old).unwrap_or_else(|| if chain == 10 { "EtherFi Cash".into() } else { format!("{}...{}", &s.at[..6], &s.at[38..]) });
            }
            let v = Arc::new(v);
            KEPT.lock().unwrap().insert(chain, (Instant::now(), v.clone()));
            Ok(v)
        }
        _ => had.map(|h| h.1).ok_or_else(|| "Aave V4's markets could not be read right now. Try again in a minute.".to_string()),
    }
}

/// What Aave calls its markets, from its own API. Only names: no address is taken from there.
async fn names(http: &reqwest::Client, chain: i64) -> HashMap<String, String> {
    let q = json!({ "query": format!("{{ reserves(request: {{ query: {{ chainIds: [{chain}] }} }}) {{ spoke {{ name address }} }} }}") });
    let ask = async { http.post("https://api.aave.com/graphql").json(&q).timeout(Duration::from_secs(8)).send().await.ok()?.json::<Value>().await.ok() };
    let v = ask.await.unwrap_or(Value::Null);
    v["data"]["reserves"].as_array().into_iter().flatten().filter_map(|r| Some((r["spoke"]["address"].as_str()?.to_lowercase(), r["spoke"]["name"].as_str()?.chars().filter(|c| !c.is_control()).take(40).collect()))).collect()
}

async fn find(http: &reqwest::Client, chain: i64) -> Option<Vec<Spoke>> {
    let mc = |calls: Vec<(String, Vec<u8>)>| async move { crate::positions::mc(http, chain, &calls).await };
    let hubs: Vec<&str> = HUBS.iter().filter(|h| h.0 == chain).map(|h| h.2).collect();
    let counts = mc(hubs.iter().map(|h| (h.to_string(), sel("getAssetCount()"))).collect()).await;
    let mut assets: Vec<(&str, u64)> = Vec::new();
    for (h, c) in hubs.iter().zip(&counts) {
        assets.extend((0..low(word(c, 0)?).min(200)).map(|i| (*h, i)));
    }
    let many = mc(assets.iter().map(|(h, i)| (h.to_string(), with_num("getSpokeCount(uint256)", *i as u128))).collect()).await;
    let mut ask = Vec::new();
    for ((h, i), c) in assets.iter().zip(&many) {
        ask.extend((0..low(word(c, 0)?).min(100)).map(|k| (h.to_string(), call("getSpokeAddress(uint256,uint256)", &[n(*i), n(k)]))));
    }
    let mut found: Vec<String> = Vec::new();
    for a in mc(ask).await {
        let a = word_addr(a.as_ref().filter(|b| b.len() >= 32)?, 0);
        if !found.contains(&a) {
            found.push(a);
        }
    }
    // The treasury and the tokens that stand for a deposit are listed as spokes too: they have no reserves or no prices.
    let what = mc(found.iter().flat_map(|a| [(a.clone(), sel("getReserveCount()")), (a.clone(), sel("ORACLE()"))]).collect()).await;
    let mut out: Vec<Spoke> = found.iter().enumerate().filter_map(|(i, a)| {
        let (c, o) = (word(&what[2 * i], 0)?, what[2 * i + 1].as_ref().filter(|b| b.len() >= 32)?);
        Some((low(c).min(400), Spoke { at: a.clone(), name: String::new(), oracle: word_addr(o, 0), reserves: vec![] }))
    }).map(|(c, mut s)| { s.reserves = (0..c).map(|id| Reserve { id, token: String::new(), hub: String::new(), asset_id: 0, dec: 0 }).collect(); s }).collect();
    let got = mc(out.iter().flat_map(|s| s.reserves.iter().map(|r| (s.at.clone(), with_num("getReserve(uint256)", r.id as u128)))).collect()).await;
    let mut got = got.into_iter();
    for r in out.iter_mut().flat_map(|s| s.reserves.iter_mut()) {
        let b = got.next()?.filter(|b| b.len() >= 128)?;
        let w = |i: usize| U256::from_be_slice(&b[32 * i..32 * i + 32]);
        (r.token, r.hub, r.asset_id, r.dec) = (word_addr(&b, 0), word_addr(&b, 1), low(w(2)), low(w(3)) as u32);
    }
    // A coin of a spoke that comes from a hub not known here is not touched.
    out.iter_mut().for_each(|s| s.reserves.retain(|r| hubs.contains(&r.hub.as_str()) && r.dec <= 36));
    out.retain(|s| !s.reserves.is_empty());
    (!out.is_empty()).then_some(out)
}

// ---- what a wallet has ----

#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    pub r: Reserve,
    pub supplied: U256,
    pub debt: U256,
    pub collateral: bool,
    /// Dollars with 8 decimals, from the market's own oracle.
    pub price: U256,
    /// The share of its value that counts for this wallet, 0 to 1.
    pub factor: f64,
}
impl Held {
    fn usd(&self, raw: U256) -> f64 {
        f(raw) / 10f64.powi(self.r.dec as i32) * f(self.price) / 1e8
    }
}

/// A wallet's account in one market.
#[derive(Clone, Debug, PartialEq)]
pub struct Position {
    pub spoke: String,
    pub name: String,
    /// getUserAccountData: risk premium, average collateral factor, health factor, collateral, debt, how many of each.
    pub data: [U256; 7],
    pub held: Vec<Held>,
}

/// The wallet in every market of a chain; None when it could not be read whole. Two rounds: which coins it has, then those.
pub async fn positions(http: &reqwest::Client, chain: i64, wallet: &str) -> Option<Vec<Position>> {
    let all = spokes(http, chain).await.ok()?;
    let w = pad_addr(wallet);
    let mut calls = Vec::new();
    for s in all.iter() {
        calls.push((s.at.clone(), call("getUserAccountData(address)", std::slice::from_ref(&w))));
        calls.extend(s.reserves.iter().map(|r| (s.at.clone(), call("getUserPosition(uint256,address)", &[n(r.id), w.clone()]))));
    }
    let got = crate::positions::mc(http, chain, &calls).await;
    let mut out: Vec<Position> = Vec::new();
    let mut i = 0;
    let mut more = Vec::new();
    for s in all.iter() {
        let data: [U256; 7] = (0..7).map(|k| word(&got[i], k)).collect::<Option<Vec<_>>>()?.try_into().ok()?;
        i += 1;
        let mut held = Vec::new();
        for r in &s.reserves {
            let p = &got[i];
            i += 1;
            let key = low(word(p, 4)?);
            // Shares of a debt, the extra on it, and shares of a deposit.
            if [0, 1, 2, 3].iter().all(|k| word(p, *k).is_some_and(|x| x.is_zero())) {
                continue;
            }
            more.extend(["getUserSuppliedAssets(uint256,address)", "getUserTotalDebt(uint256,address)", "getUserReserveStatus(uint256,address)"].map(|x| (s.at.clone(), call(x, &[n(r.id), w.clone()]))));
            more.push((s.oracle.clone(), with_num("getReservePrice(uint256)", r.id as u128)));
            more.push((s.at.clone(), call("getDynamicReserveConfig(uint256,uint32)", &[n(r.id), n(key)])));
            held.push(Held { r: r.clone(), supplied: U256::ZERO, debt: U256::ZERO, collateral: false, price: U256::ZERO, factor: 0.0 });
        }
        if !held.is_empty() {
            out.push(Position { spoke: s.at.clone(), name: s.name.clone(), data, held });
        }
    }
    if out.is_empty() {
        return Some(out);
    }
    let got = crate::positions::mc(http, chain, &more).await;
    for (h, g) in out.iter_mut().flat_map(|p| p.held.iter_mut()).zip(got.chunks(5)) {
        (h.supplied, h.debt, h.collateral, h.price, h.factor) = (word(&g[0], 0)?, word(&g[1], 0)?, !word(&g[2], 0)?.is_zero(), word(&g[3], 0)?, f(word(&g[4], 0)?) / 10_000.0);
    }
    out.iter_mut().for_each(|p| p.held.retain(|h| !h.supplied.is_zero() || !h.debt.is_zero()));
    out.retain(|p| !p.held.is_empty());
    Some(out)
}

/// The price of a collateral at which the loan is sold off when only that coin falls. None when the other coins carry it.
fn sold_off_at(price: f64, value: f64, factor: f64, line: f64, debt: f64) -> Option<f64> {
    let own = value * factor;
    let need = debt - (line - own);
    (debt > 0.0 && own > 0.0 && need > 0.0).then(|| price * need / own)
}

impl Position {
    /// The coins of one side by name, the biggest first.
    fn named(&self, names: &HashMap<String, (String, u32)>, of: impl Fn(&Held) -> U256) -> Option<Value> {
        let mut l: Vec<(f64, &Held)> = self.held.iter().map(|h| (h.usd(of(h)), h)).filter(|x| x.0 > 0.0).collect();
        l.sort_by(|a, b| b.0.total_cmp(&a.0));
        let t: Vec<&str> = l.iter().filter_map(|x| names.get(&x.1.r.token).map(|n| n.0.as_str())).collect();
        Some(json!({ "symbol": t.join(", "), "address": l.first()?.1.r.token }))
    }
    fn row(&self, chain: i64, names: &HashMap<String, (String, u32)>) -> Option<Row> {
        let (coll, debt) = (f(self.data[3]) / DOLLAR, f(self.data[4]) / DOLLAR / RAY);
        if coll == 0.0 && debt == 0.0 {
            return None;
        }
        let line = coll * f(self.data[1]) / 1e18;
        let share = f(self.data[1]) / 1e16;
        let assets: Vec<Value> = self.held.iter().map(|h| {
            let d = 10f64.powi(h.r.dec as i32);
            let at = h.collateral.then(|| sold_off_at(f(h.price) / 1e8, h.usd(h.supplied), h.factor, line, debt)).flatten();
            json!({ "symbol": names.get(&h.r.token).map(|x| &x.0), "address": h.r.token, "hub": hub_name(chain, &h.r.hub), "supplied": f(h.supplied) / d, "suppliedUsd": cents(h.usd(h.supplied)), "borrowed": f(h.debt) / d, "borrowedUsd": cents(h.usd(h.debt)), "usedAsCollateral": h.collateral,
                "priceUsd": f(h.price) / 1e8, "soldOffAtPriceUsd": at.map(sig) })
        }).collect();
        Some(Row {
            protocol: "Aave V4".into(), market: Some(self.name.clone()), collateral: coll, debt, threshold: share, max_ltv: share, health: (debt > 0.0).then(|| f(self.data[2]) / 1e18), can_borrow: Some((line - debt).max(0.0)),
            details: json!({ "contract": self.spoke, "collateral": self.named(names, |h| if h.collateral { h.supplied } else { U256::ZERO }), "borrowed": self.named(names, |h| h.debt), "extraInterestPct": num(f(self.data[0]) / 100.0), "assets": assets, "soldOffNote": "soldOffAtPriceUsd is the price at which this coin alone brings the loan to liquidation, with the other coins as they are now." }),
        })
    }
}
/// Six digits that count.
fn sig(x: f64) -> Value {
    if x <= 0.0 || !x.is_finite() { return json!(0); }
    let k = 10f64.powi(5 - x.log10().floor() as i32);
    num((x * k).round() / k)
}

/// The wallet's loans in V4 and its deposits that carry no loan. The last answer names what was not read.
pub async fn rows(http: &reqwest::Client, chain: i64, wallet: &str) -> (Vec<Row>, Vec<Lent>, Vec<String>) {
    if !has(chain) {
        return Default::default();
    }
    let Some(p) = positions(http, chain, wallet).await else {
        crate::missed::note(chain, "Aave V4");
        return (vec![], vec![], vec!["Aave V4".into()]);
    };
    if p.is_empty() {
        return Default::default();
    }
    let toks: Vec<String> = p.iter().flat_map(|p| p.held.iter().map(|h| h.r.token.clone())).collect();
    let names = crate::loans::names(http, chain, &toks).await;
    let lent = p.iter().flat_map(|p| p.held.iter().filter(|h| !(h.collateral && h.factor > 0.0) && !h.supplied.is_zero()).map(move |h| (p, h))).filter_map(|(p, h)| {
        let usd = h.usd(h.supplied);
        (usd >= 0.01).then(|| Lent { protocol: "Aave V4", market: p.spoke.clone(), receipt: None, token: h.r.token.clone(), symbol: names.get(&h.r.token).map_or("?".into(), |x| x.0.clone()), amount: num((f(h.supplied) / 10f64.powi(h.r.dec as i32) * 1e8).round() / 1e8), usd })
    }).collect();
    (p.iter().filter_map(|p| p.row(chain, &names)).collect(), lent, vec![])
}

// ---- one market as a wallet sees it now ----

struct Live {
    r: Reserve,
    /// Dollars for one coin.
    price: f64,
    supplied: U256,
    debt: U256,
    using: bool,
    /// The share of its value a new loan may count, 0 to 1, and the extra interest it brings.
    factor: f64,
    risk: f64,
    paused: bool,
    frozen: bool,
    borrowable: bool,
}
impl Live {
    fn one(&self) -> f64 {
        10f64.powi(self.r.dec as i32)
    }
    fn usd(&self, raw: f64) -> f64 {
        raw / self.one() * self.price
    }
}

async fn live(http: &reqwest::Client, chain: i64, s: &Spoke, wallet: &str) -> Option<Vec<Live>> {
    let w = pad_addr(wallet);
    let calls: Vec<_> = s.reserves.iter().flat_map(|r| {
        let by = |x: &str| (s.at.clone(), call(x, &[n(r.id), w.clone()]));
        [(s.oracle.clone(), with_num("getReservePrice(uint256)", r.id as u128)), by("getUserSuppliedAssets(uint256,address)"), by("getUserTotalDebt(uint256,address)"), by("getUserReserveStatus(uint256,address)"), (s.at.clone(), with_num("getReserveConfig(uint256)", r.id as u128)), (s.at.clone(), with_num("getReserve(uint256)", r.id as u128))]
    }).collect();
    let got = crate::positions::mc(http, chain, &calls).await;
    let keys: Vec<u64> = (0..s.reserves.len()).map(|i| word(&got[6 * i + 5], 6).map(low)).collect::<Option<_>>()?;
    let rules = crate::positions::mc(http, chain, &s.reserves.iter().zip(&keys).map(|(r, k)| (s.at.clone(), call("getDynamicReserveConfig(uint256,uint32)", &[n(r.id), n(*k)]))).collect::<Vec<_>>()).await;
    s.reserves.iter().enumerate().map(|(i, r)| {
        let g = |k: usize, w: usize| word(&got[6 * i + k], w);
        let on = |w: usize| g(4, w).map(|x| !x.is_zero());
        Some(Live { r: r.clone(), price: f(g(0, 0)?) / 1e8, supplied: g(1, 0)?, debt: g(2, 0)?, using: !g(3, 0)?.is_zero(), factor: f(word(&rules[i], 0)?) / 10_000.0, risk: f(g(4, 0)?) / 10_000.0, paused: on(1)?, frozen: on(2)?, borrowable: on(3)? })
    }).collect()
}

/// A change to one coin of the market, in smallest units.
#[derive(Clone, Copy, Default)]
struct Move {
    at: usize,
    supply: f64,
    debt: f64,
    use_it: bool,
}
#[derive(Debug, PartialEq)]
struct After {
    collateral: f64,
    debt: f64,
    /// The debt at which it is sold off.
    line: f64,
    /// Extra interest from the kind of collateral, as a share of the rate.
    risk: f64,
}
impl After {
    fn health(&self) -> f64 {
        if self.debt > 0.0 { self.line / self.debt } else { f64::INFINITY }
    }
}

/// The account after some changes, counted as the Spoke counts it: only what is used as collateral, with today's rules,
/// and the extra interest taken from the least risky collateral that covers the debt.
fn after(l: &[Live], moves: &[Move]) -> After {
    let mut a = After { collateral: 0.0, debt: 0.0, line: 0.0, risk: 0.0 };
    let mut by_risk: Vec<(f64, f64)> = Vec::new();
    for (i, x) in l.iter().enumerate() {
        let m = || moves.iter().filter(|m| m.at == i);
        a.debt += x.usd((f(x.debt) + m().map(|m| m.debt).sum::<f64>()).max(0.0));
        if x.factor > 0.0 && (x.using || m().any(|m| m.use_it)) {
            let v = x.usd((f(x.supplied) + m().map(|m| m.supply).sum::<f64>()).max(0.0));
            a.collateral += v;
            a.line += v * x.factor;
            by_risk.push((x.risk, v));
        }
    }
    by_risk.sort_by(|x, y| x.0.total_cmp(&y.0).then(y.1.total_cmp(&x.1)));
    let (mut left, mut sum) = (a.debt, 0.0);
    for (r, v) in by_risk {
        let v = v.min(left);
        sum += v * r;
        left -= v;
    }
    if a.debt > left {
        a.risk = sum / (a.debt - left);
    }
    a
}

/// What the hub says about one coin for one spoke.
struct Hub {
    /// Coins that lie there now.
    free: U256,
    /// What the spoke may still take in and lend out; None without a limit.
    room_in: Option<U256>,
    room_out: Option<U256>,
    open: bool,
    /// Interest a year before the extra for the collateral, as a share.
    rate: f64,
}
async fn hub(http: &reqwest::Client, chain: i64, s: &Spoke, r: &Reserve) -> Option<Hub> {
    let by = |x: &str| (r.hub.clone(), call(x, &[n(r.asset_id), pad_addr(&s.at)]));
    let got = crate::positions::mc(http, chain, &[
        (r.hub.clone(), with_num("getAssetLiquidity(uint256)", r.asset_id as u128)), by("getSpokeConfig(uint256,address)"), by("getSpokeAddedAssets(uint256,address)"), by("getSpokeTotalOwed(uint256,address)"),
        (r.hub.clone(), with_num("getAssetDrawnRate(uint256)", r.asset_id as u128)), by("isSpokeListed(uint256,address)"),
    ]).await;
    if word(&got[5], 0)?.is_zero() {
        return None;
    }
    let room = |cap: U256, used: U256| (low(cap) < NO_CAP).then(|| (cap * U256::from(10u64).pow(U256::from(r.dec))).saturating_sub(used));
    Some(Hub {
        free: word(&got[0], 0)?, room_in: room(word(&got[1], 0)?, word(&got[2], 0)?), room_out: room(word(&got[1], 1)?, word(&got[3], 0)?),
        open: !word(&got[1], 3)?.is_zero() && word(&got[1], 4)?.is_zero(), rate: f(word(&got[4], 0)?) / RAY,
    })
}

// ---- which market and coin is meant ----

/// Whether an answer to "protocol" means V4.
pub fn asked(a: &Map<String, Value>) -> bool {
    a.get("protocol").and_then(|p| p.as_str()).is_some_and(|p| matches!(plain(p).as_str(), "aavev4" | "v4"))
}

type Place<'a> = (&'a Spoke, usize);

/// The coin a person named, among the coins of V4 markets: its address. "ETH" is the wrapped coin.
fn coin_named(names: &HashMap<String, (String, u32)>, q: &str) -> Result<String, ToolError> {
    let q = q.trim();
    if crate::builders::is_addr(q) {
        return names.keys().find(|k| k.eq_ignore_ascii_case(q)).cloned().ok_or_else(|| ToolError("Aave V4 does not list this token on this chain.".into()));
    }
    let exact: Vec<&String> = names.iter().filter(|(_, n)| n.0.eq_ignore_ascii_case(q)).map(|x| x.0).collect();
    let l = if exact.is_empty() { names.iter().filter(|(a, n)| crate::borrow::token_match(&n.0, Some(a), q)).map(|x| x.0).collect() } else { exact };
    match l[..] {
        [one] => Ok(one.clone()),
        [] => Err(ToolError(format!("Aave V4 does not list {q} on this chain. borrow_options and lending_rates show what it has."))),
        _ => Err(ToolError(format!("More than one token on Aave V4 fits \"{q}\": {}. Give the address.", l.iter().map(|a| format!("{} {a}", names[*a].0)).collect::<Vec<_>>().join(", ")))),
    }
}

/// The places left after `market` and `hub`, each a market and a place in its list.
fn places<'a>(all: &'a [Spoke], chain: i64, token: &str, market: Option<&str>, hub: Option<&str>) -> Vec<Place<'a>> {
    let is_market = |s: &Spoke| market.is_none_or(|m| s.at.eq_ignore_ascii_case(m.trim()) || plain(&s.name) == plain(m).trim_start_matches("aavev4"));
    let is_hub = |r: &Reserve| hub.is_none_or(|h| r.hub.eq_ignore_ascii_case(h.trim()) || plain(hub_name(chain, &r.hub)) == plain(h).trim_end_matches("hub"));
    all.iter().filter(|s| is_market(s)).flat_map(|s| s.reserves.iter().enumerate().filter(|(_, r)| r.token.eq_ignore_ascii_case(token) && is_hub(r)).map(move |(i, _)| (s, i))).collect()
}

/// The one place, or an error that lists them.
fn only<'a>(l: Vec<Place<'a>>, chain: i64, what: &str) -> Result<Place<'a>, ToolError> {
    match l[..] {
        [one] => Ok(one),
        [] => Err(ToolError(format!("No Aave V4 market on {} fits {what}. borrow_options with protocol \"Aave V4\" shows the markets.", crate::portfolio::chain_label(chain)))),
        _ => Err(ToolError(format!("Several Aave V4 markets fit {what}. Give market, and hub where one market has two: {}.", l.iter().map(|(s, i)| format!("market {} ({}) hub {}", s.name, s.at, hub_name(chain, &s.reserves[*i].hub))).collect::<Vec<_>>().join("; ")))),
    }
}

/// What every action starts with.
struct Start {
    chain: i64,
    wallet: String,
    all: Arc<Vec<Spoke>>,
    names: HashMap<String, (String, u32)>,
    market: Option<String>,
    hub: Option<String>,
}
impl Start {
    async fn new(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Start, ToolError> {
        let chain_in = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required"))?;
        let chain = crate::lite::token_chain_id(&chain_in).ok_or_else(|| ToolError(format!("Unknown chain \"{chain_in}\".")))?;
        if !builds(chain) {
            return Err(ToolError(format!("BTB builds Aave V4 on {}.", BUILT.iter().map(|c| crate::portfolio::chain_label(*c)).collect::<Vec<_>>().join(", "))));
        }
        let wallet = wallet_arg(a)?.to_lowercase();
        let all = spokes(http, chain).await.map_err(ToolError)?;
        let mut toks: Vec<String> = all.iter().flat_map(|s| s.reserves.iter().map(|r| r.token.clone())).collect();
        toks.sort_unstable();
        toks.dedup();
        let names = crate::loans::names(http, chain, &toks).await;
        let text = |k: &str| Ok::<_, ToolError>(opt_str(a, k)?.filter(|x| !x.trim().is_empty()));
        Ok(Start { chain, wallet, all, names, market: text("market")?, hub: text("hub")? })
    }
    fn sym(&self, r: &Reserve) -> &str {
        self.names.get(&r.token).map_or("?", |x| &x.0)
    }
    fn places(&self, token: &str) -> Vec<Place<'_>> {
        places(&self.all, self.chain, token, self.market.as_deref(), self.hub.as_deref())
    }
    /// The chain's own coin, when it was asked for: it is wrapped in a first step.
    fn own_coin(&self, q: &str) -> Option<(&'static str, String)> {
        let wrapped = crate::tokens::wrapped_native(self.chain)?;
        let sym = crate::swap::native_symbol(self.chain);
        (q.trim().eq_ignore_ascii_case("native") || q.trim().eq_ignore_ascii_case(sym)).then(|| (sym, wrapped.to_lowercase()))
    }
    fn token(&self, q: &str) -> Result<(String, Option<&'static str>), ToolError> {
        match self.own_coin(q) {
            Some((sym, t)) => coin_named(&self.names, &t).map(|t| (t, Some(sym))),
            None => coin_named(&self.names, q).map(|t| (t, None)),
        }
    }
}

// ---- who may hold it ----

/// Who a token is for, when its maker limits that: one sentence. `coinbase`: it is known to be a Coinbase stock.
pub fn limits(address: &str, symbol: &str, coinbase: bool) -> Option<String> {
    if coinbase {
        return Some(format!("{symbol} is a Coinbase tokenized stock: only for people in eligible places, not offered to US persons. Coinbase can block a wallet from moving it."));
    }
    let (issuer, access) = crate::rwa::access_of(address)?;
    (crate::rwa::us_allowed(&access) != "yes").then(|| format!("{symbol} is issued by {issuer}. To mint or redeem: {}. US persons: {}. Check its rules before you use it.", access["kyc"].as_str().unwrap_or("not known"), access["usPersons"].as_str().unwrap_or("not known")))
}
/// Whether an address on Base is of the kind Coinbase's stocks are.
pub fn stock_address(address: &str) -> bool {
    address.to_lowercase().starts_with("0xb20000000000000000")
}
/// A stock of Coinbase by its address: Base's own token kind, listed in Aave's market of Coinbase stocks.
pub fn is_coinbase_stock(chain: i64, address: &str, hub: &str) -> bool {
    chain == 8453 && stock_address(address) && hub_name(chain, hub) == "Coinbase Stocks"
}

/// Whether the maker's own list lets this wallet send (or receive) the token. Tokens without such a list always pass.
async fn may_move(http: &reqwest::Client, chain: i64, token: &str, sym: &str, wallet: &str, send: bool) -> Result<(), ToolError> {
    if chain != 8453 || !stock_address(token) {
        return Ok(());
    }
    let side = if send { "TRANSFER_SENDER_POLICY" } else { "TRANSFER_RECEIVER_POLICY" };
    let ask = [(token.to_string(), call("policyId(bytes32)", &[alloy_primitives::keccak256(side.as_bytes()).to_string().trim_start_matches("0x").to_string()]))];
    let id = crate::positions::mc(http, chain, &ask).await;
    let Some(id) = word(&id[0], 0) else { return Err(ToolError(format!("The rules of {sym} could not be read right now. Try again in a minute."))) };
    let ok = crate::positions::mc(http, chain, &[(BASE_POLICIES.to_string(), call("isAuthorized(uint64,address)", &[n(low(id)), pad_addr(wallet)]))]).await;
    match word(&ok[0], 0) {
        Some(x) if !x.is_zero() => Ok(()),
        Some(_) => Err(ToolError(format!("The maker of {sym} does not let this wallet move it, so BTB builds nothing with it."))),
        None => Err(ToolError(format!("The rules of {sym} could not be read right now. Try again in a minute."))),
    }
}

// ---- the actions ----

fn spoke_call(sig: &str, id: u64, amount: &str, wallet: &str) -> String {
    format!("{}{}{amount}{}", crate::launchpads::selector(sig), n(id), pad_addr(wallet))
}
const SUPPLY: &str = "supply(uint256,uint256,address)";
const BORROW: &str = "borrow(uint256,uint256,address)";
const REPAY: &str = "repay(uint256,uint256,address)";
const WITHDRAW: &str = "withdraw(uint256,uint256,address)";
fn use_as_collateral(id: u64, wallet: &str) -> String {
    spoke_call("setUsingAsCollateral(uint256,bool,address)", id, &pad_u(1), wallet)
}

/// One call, or several to the same Spoke in one transaction (its own multicall).
fn together(calls: &[String]) -> String {
    if let [one] = calls {
        return format!("0x{one}");
    }
    let mut heads = String::new();
    let mut tails = String::new();
    for c in calls {
        heads += &pad_u((32 * calls.len() + tails.len() / 2) as u128);
        tails += &pad_u(c.len() as u128 / 2);
        tails += &format!("{c:0<w$}", w = c.len().div_ceil(64) * 64);
    }
    format!("0x{}{}{}{heads}{tails}", crate::launchpads::selector("multicall(bytes[])"), pad_u(32), pad_u(calls.len() as u128))
}

/// The coins on their way in: wrap when the chain's own coin is given, then the exact approval.
struct Pay {
    calls: Vec<Call>,
    /// What the wallet holds, and whether that is enough.
    have: u128,
    raw: u128,
}
async fn pay(http: &reqwest::Client, s: &Start, spoke: &str, r: &Reserve, own: Option<&'static str>, amount: &str) -> Result<Pay, ToolError> {
    let sym = s.sym(r);
    let (bal, coin, allow) = futures::join!(balance_of(http, s.chain, &r.token, &s.wallet), async { if own.is_some() { native_balance(http, s.chain, &s.wallet).await } else { 0 } }, crate::builders::allowance(http, s.chain, &r.token, &s.wallet, spoke));
    let (bal, allow) = (bal?, allow?);
    let have = if own.is_some() { coin } else { bal };
    let raw = if amount == "max" { if own.is_some() { crate::builders::parse_units(&crate::builders::spend_max(&s.chain.to_string(), "native", &units(coin, 18)), 18)? } else if s.chain == 5042 && r.token == ARC_COIN {
        // USDC pays for gas there.
        bal.saturating_sub(500_000)
    } else { bal } } else { crate::builders::parse_units(amount, r.dec)? };
    if raw == 0 {
        return Err(ToolError(format!("{} is nothing to supply. The wallet holds {} {}.", if amount == "max" { "The balance" } else { "0" }, units(have, r.dec), own.unwrap_or(sym))));
    }
    let human = units(raw, r.dec);
    let mut calls = Vec::new();
    if let Some(own) = own {
        calls.push(Call { to: r.token.clone(), data: "0xd0e30db0".into(), value: raw, gas: None, label: format!("Wrap {human} {own} into {sym} (1:1, no fee)") });
    }
    calls.extend(approve(s.chain, r, sym, spoke, allow, raw));
    Ok(Pay { calls, have, raw })
}
/// USDT on Ethereum refuses a new approval while an old one is left.
fn approve(chain: i64, r: &Reserve, sym: &str, spoke: &str, allow: u128, raw: u128) -> Vec<Call> {
    let one = |x: u128, label: String| Call { to: r.token.clone(), data: approve_data(spoke, x), value: 0, gas: None, label };
    let mut v = Vec::new();
    if allow < raw {
        if allow > 0 && chain == 1 && r.token.eq_ignore_ascii_case("0xdac17f958d2ee523a2206206994597c13d831ec7") {
            v.push(one(0, format!("Clear the old {sym} approval")));
        }
        v.push(one(raw, format!("Approve exactly {} {sym} for Aave V4", units(raw, r.dec))));
    }
    v
}

/// Dry runs the steps and makes the answer. `short`: why it cannot pass before it was tried.
async fn finish(http: &reqwest::Client, s: &Start, calls: &[Call], short: Option<String>, mut r: Value, title: &str) -> Value {
    let sims = if let Some(why) = &short {
        // A link would only fail in the person's wallet.
        vec![json!({ "status": "reverted", "reason": why }); calls.len()]
    } else {
        let steps: Vec<crate::sim::Step> = calls.iter().map(|c| crate::sim::Step { to: &c.to, data: &c.data, value: c.value }).collect();
        // A step that no node could try is not proven, and then there is no link.
        crate::sim::steps(http, s.chain, &s.wallet, &steps).await.into_iter().map(|x| if matches!(x["status"].as_str(), Some("skipped" | "unknown")) { json!({ "status": "reverted", "reason": "this step could not be checked right now, so there is no link. Try again in a minute" }) } else { x }).collect()
    };
    r["chainId"] = json!(s.chain);
    r["wallet"] = json!(s.wallet);
    r["protocol"] = json!("Aave V4");
    r["simulation"] = crate::sim::summary(&sims);
    r["transactions"] = tx_out(calls, s.chain, &s.wallet);
    let per: Vec<Option<Value>> = sims.into_iter().map(Some).collect();
    crate::signlink::with_sign_link(r, title, &s.wallet, &per, None)
}
fn add_rows(r: &mut Value, rows: Vec<(&str, String)>) {
    if let Some(l) = r["preview"]["rows"].as_array_mut() {
        l.extend(rows.into_iter().map(|(k, v)| json!({ "label": k, "value": v })));
    }
}
fn market_json(s: &Start, p: Place<'_>) -> Value {
    let r = &p.0.reserves[p.1];
    json!({ "market": p.0.name, "spoke": p.0.at, "hub": r.hub, "hubName": hub_name(s.chain, &r.hub), "reserveId": r.id.to_string() })
}
fn with(mut a: Value, b: Value) -> Value {
    if let (Some(x), Value::Object(y)) = (a.as_object_mut(), b) {
        x.extend(y);
    }
    a
}
const UNREAD: &str = "This Aave V4 market could not be read right now. Try again in a minute.";
const NOTHING_SENT: &str = "Nothing was signed or sent. Not financial advice.";
fn drop_pct(health: f64) -> f64 {
    ((1.0 - 1.0 / health) * 100.0).max(0.0)
}
/// A share a year that compounds all the time, in percent.
fn yearly(rate: f64) -> f64 {
    (rate.exp_m1() * 10_000.0).round() / 100.0
}

fn check_supply(l: &Live, h: &Hub, raw: u128, sym: &str) -> Result<(), ToolError> {
    if l.paused || l.frozen || !h.open {
        return Err(ToolError(format!("This Aave V4 market takes no new {sym} right now.")));
    }
    match h.room_in {
        Some(room) if U256::from(raw) > room => Err(ToolError(format!("This Aave V4 market has a limit for {sym}: only {} more fit right now.", units(big(room), l.r.dec)))),
        _ => Ok(()),
    }
}

/// `build_lend` on V4. With `asCollateral` the deposit also counts for a loan, in the same transaction.
pub async fn lend(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let http = ctx.http;
    let token_in = opt_str(a, "token")?.ok_or_else(|| bad("token is required"))?;
    let amount = opt_str(a, "amount")?.ok_or_else(|| bad("amount is required"))?;
    let s = Start::new(a, http).await?;
    let (token, own) = s.token(&token_in)?;
    let mut l = s.places(&token);
    // Nobody named a market: Aave's main one, where it has the coin.
    if s.market.is_none() && l.len() > 1 && let Some(m) = l.iter().find(|p| p.0.name == "Main") {
        l = vec![*m];
    }
    let p = only(l, s.chain, &format!("lending {token_in}"))?;
    let (spoke, r) = (p.0, &p.0.reserves[p.1]);
    let sym = s.sym(r).to_string();
    let as_coll = opt_bool(a, "asCollateral")? == Some(true);
    let (pay, now, h, ok) = futures::join!(pay(http, &s, &spoke.at, r, own, &amount), live(http, s.chain, spoke, &s.wallet), hub(http, s.chain, spoke, r), may_move(http, s.chain, &r.token, &sym, &s.wallet, true));
    ok?;
    let (pay, now, h) = (pay?, now.ok_or_else(|| ToolError(UNREAD.into()))?, h.ok_or_else(|| ToolError(UNREAD.into()))?);
    check_supply(&now[p.1], &h, pay.raw, &sym)?;
    if as_coll && now[p.1].factor == 0.0 {
        return Err(ToolError(format!("{sym} does not count as collateral in Aave V4's {} market. Lend it without asCollateral.", spoke.name)));
    }
    let human = units(pay.raw, r.dec);
    let mut calls = pay.calls;
    let mut acts = vec![spoke_call(SUPPLY, r.id, &pad_u(pay.raw), &s.wallet)];
    if as_coll && !now[p.1].using {
        acts.push(use_as_collateral(r.id, &s.wallet));
    }
    calls.push(Call { to: spoke.at.clone(), data: together(&acts), value: 0, gas: None, label: format!("Lend {human} {sym} on Aave V4{}", if as_coll { " and use it as collateral" } else { "" }) });
    let shown = own.unwrap_or(&sym);
    let short = (pay.have < pay.raw).then(|| format!("The wallet holds {} {shown}, less than {human}", units(pay.have, r.dec)));
    // Today's rate for this market, from the same feed as lending_rates.
    let key = market_key(&spoke.at, &r.token, &r.hub, spoke.reserves.iter().filter(|x| x.token == r.token).count() > 1);
    let apy = crate::ownrates::rows(http).await.iter().find(|x| x["project"] == "aave-v4" && x["pool"].as_str().is_some_and(|k| k.ends_with(&key))).and_then(|x| x["apy"].as_f64());
    let to = after(&now, &[Move { at: p.1, supply: pay.raw as f64, debt: 0.0, use_it: as_coll }]);
    let limit = limits(&r.token, &sym, is_coinbase_stock(s.chain, &r.token, &r.hub));
    let out = with(json!({
        "action": "lend", "token": { "address": r.token, "symbol": sym, "decimals": r.dec }, "amount": human, "supplyApyPct": apy.map(|x| num((x * 100.0).round() / 100.0)),
        "position": { "healthFactor": to.health().is_finite().then(|| cents(to.health())), "hasDebt": to.debt > 0.0, "usedAsCollateral": as_coll || now[p.1].using, "earnPerYearAtCurrentRate": apy.map(|x| format!("{} {sym}", sig(human.parse::<f64>().unwrap_or(0.0) * x / 100.0))) },
        "warnings": short.iter().map(|x| format!("{x}.")).chain(limit).collect::<Vec<_>>(),
        "notes": [if as_coll || now[p.1].using { "It counts as collateral: if you borrow against it and its price falls too far, it can be sold." } else { "It earns interest and is not used as collateral. asCollateral true makes it count for a loan." }, NOTHING_SENT],
    }), market_json(&s, p));
    Ok(finish(http, &s, &calls, short, out, &format!("Lend {human} {shown} on Aave V4")).await)
}
/// How a deposit is named in BTB's own rates: the spoke and the coin, and the hub where a spoke has the coin from two.
pub fn market_key(spoke: &str, token: &str, hub: &str, twice: bool) -> String {
    if twice { format!("{spoke}:{token}:{hub}") } else { format!("{spoke}:{token}") }.to_lowercase()
}
/// The spoke and the hub in such a name ("lend:aave-v4:1:0x...:0x...").
pub fn market_of(id: &str) -> Option<(String, Option<String>)> {
    let mut p = id.split_once("aave-v4:")?.1.split(':').skip(1);
    let (spoke, _, hub) = (p.next()?, p.next()?, p.next());
    crate::builders::is_addr(spoke).then(|| (spoke.to_string(), hub.map(String::from)))
}

/// `build_borrow` on V4: supply, use as collateral and borrow go in one transaction after the approval.
pub async fn borrow(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let http = ctx.http;
    let token_in = opt_str(a, "token")?.ok_or_else(|| bad("token is required (what to borrow, e.g. \"USDC\")"))?;
    let amount = opt_str(a, "amount")?.ok_or_else(|| bad("amount is required (of the token to borrow)"))?;
    let (give_in, give_amount) = (opt_str(a, "supplyToken")?, opt_str(a, "supplyAmount")?.filter(|x| x.parse::<f64>().is_ok_and(|v| v > 0.0) || x == "max"));
    let s = Start::new(a, http).await?;
    let (token, _) = s.token(&token_in)?;
    let give = give_in.as_deref().map(|g| s.token(g)).transpose()?;
    let mut l = s.places(&token);
    if let Some((g, _)) = &give {
        l.retain(|p| p.0.reserves.iter().any(|r| r.token == *g));
    }
    if give.is_none() && l.len() > 1 {
        // The markets where this wallet already has collateral.
        let held = positions(http, s.chain, &s.wallet).await.ok_or_else(|| ToolError(UNREAD.into()))?;
        let with: Vec<Place> = l.iter().filter(|p| held.iter().any(|h| h.spoke == p.0.at && !h.data[3].is_zero())).copied().collect();
        if !with.is_empty() { l = with; }
    }
    let what = match &give_in { Some(g) => format!("borrowing {token_in} against {g}"), None => format!("borrowing {token_in}") };
    let p = only(l, s.chain, &what)?;
    let (spoke, r) = (p.0, &p.0.reserves[p.1]);
    let sym = s.sym(r).to_string();
    // The same coin can be in a market twice, from two hubs: the one that counts as collateral.
    let (now, h) = futures::join!(live(http, s.chain, spoke, &s.wallet), hub(http, s.chain, spoke, r));
    let (now, h) = (now.ok_or_else(|| ToolError(UNREAD.into()))?, h.ok_or_else(|| ToolError(UNREAD.into()))?);
    let raw = crate::builders::parse_units(&amount, r.dec)?;
    if raw == 0 {
        return Err(bad("amount must be more than 0"));
    }
    let x = &now[p.1];
    if !x.borrowable || x.paused || x.frozen || !h.open {
        return Err(ToolError(format!("{sym} cannot be borrowed in Aave V4's {} market right now.", spoke.name)));
    }
    let left = h.room_out.map_or(h.free, |o| o.min(h.free));
    if U256::from(raw) > left {
        return Err(ToolError(format!("Aave V4's {} market has only {} {sym} left to lend right now.", spoke.name, units(big(left), r.dec))));
    }
    let mut moves = vec![Move { at: p.1, debt: raw as f64, ..Default::default() }];
    let (mut calls, mut acts, mut warnings, mut short) = (vec![], vec![], vec![], None);
    let mut given = Value::Null;
    if let Some((g, own)) = &give {
        let i = now.iter().position(|x| x.r.token == *g && x.factor > 0.0).ok_or_else(|| ToolError(format!("{} does not count as collateral in Aave V4's {} market.", give_in.clone().unwrap_or_default(), spoke.name)))?;
        let gr = &now[i].r;
        let gsym = s.sym(gr).to_string();
        let mut supply = 0.0;
        if let Some(ga) = &give_amount {
            let (paid, gh, ok) = futures::join!(pay(http, &s, &spoke.at, gr, *own, ga), hub(http, s.chain, spoke, gr), may_move(http, s.chain, &gr.token, &gsym, &s.wallet, true));
            ok?;
            let paid = paid?;
            check_supply(&now[i], &gh.ok_or_else(|| ToolError(UNREAD.into()))?, paid.raw, &gsym)?;
            let human = units(paid.raw, gr.dec);
            short = (paid.have < paid.raw).then(|| format!("The wallet holds {} {}, less than {human}", units(paid.have, gr.dec), own.unwrap_or(&gsym)));
            supply = paid.raw as f64;
            calls = paid.calls;
            acts.push(spoke_call(SUPPLY, gr.id, &pad_u(paid.raw), &s.wallet));
            given = json!({ "token": gsym, "address": gr.token, "amount": human, "usd": cents(now[i].usd(supply)) });
        } else if now[i].supplied.is_zero() {
            return Err(ToolError(format!("This wallet has no {gsym} in Aave V4's {} market. Give supplyAmount to supply some.", spoke.name)));
        }
        if !now[i].using {
            acts.push(use_as_collateral(gr.id, &s.wallet));
        }
        moves.push(Move { at: i, supply, debt: 0.0, use_it: true });
        warnings.extend(limits(&gr.token, &gsym, is_coinbase_stock(s.chain, &gr.token, &gr.hub)));
    }
    let to = after(&now, &moves);
    if to.line <= 0.0 {
        let idle: Vec<&str> = now.iter().filter(|x| !x.supplied.is_zero() && x.factor > 0.0 && !x.using).map(|x| s.sym(&x.r)).collect();
        return Err(ToolError(if idle.is_empty() {
            format!("This wallet has no collateral in Aave V4's {} market. Supply some in the same link: add supplyToken and supplyAmount. borrow_options shows what counts as collateral.", spoke.name)
        } else {
            format!("This wallet has {} in Aave V4's {} market, but not used as collateral. Give supplyToken without supplyAmount to use what is already there.", idle.join(" and "), spoke.name)
        }));
    }
    let hf = to.health();
    let least = opt_num(a, "minHealthFactor")?.unwrap_or(1.3).max(1.05);
    if hf < least {
        let room = (to.line / least - (to.debt - x.usd(raw as f64))).max(0.0);
        return Err(ToolError(format!("Refused: after this borrow the health factor would be {hf:.2}, under {least} ({}). At most about ${room:.0} of {sym} keeps it at {least}. Borrow less or supply more collateral (supplyToken and supplyAmount).", drop_pct(hf.max(1.0)))));
    }
    acts.push(spoke_call(BORROW, r.id, &pad_u(raw), &s.wallet));
    let human = units(raw, r.dec);
    let label = match &given { Value::Null => format!("Borrow {human} {sym} from Aave V4 (variable rate)"), g => format!("Supply {} {} as collateral and borrow {human} {sym} on Aave V4 (variable rate)", g["amount"].as_str().unwrap_or(""), g["token"].as_str().unwrap_or("")) };
    calls.push(Call { to: spoke.at.clone(), data: together(&acts), value: 0, gas: None, label });
    let apy = yearly(h.rate * (1.0 + to.risk));
    let drop = drop_pct(hf);
    let one: Vec<&Live> = now.iter().enumerate().filter(|(i, x)| x.factor > 0.0 && (x.using && !x.supplied.is_zero() || moves.iter().any(|m| m.at == *i && m.use_it))).map(|x| x.1).collect();
    let sold = if let [x] = one[..] { Some((s.sym(&x.r).to_string(), x.price / hf)) } else { None };
    warnings.insert(0, format!("{MUST_REPAY} If your collateral falls about {drop:.0}%, it can be sold."));
    warnings.extend(short.iter().map(|x| format!("{x}.")));
    let out = with(json!({
        "borrow": { "token": sym, "address": r.token, "amount": human, "usd": cents(x.usd(raw as f64)), "apyPct": num(apy), "rate": "variable", "extraForCollateralPct": num((to.risk * 10_000.0).round() / 100.0) },
        "supply": given,
        "after": { "collateralUsd": cents(to.collateral), "debtUsd": cents(to.debt), "healthFactor": cents(hf), "collateralDropToLiquidationPct": num((drop * 10.0).round() / 10.0), "liquidationPriceUsd": sold.as_ref().map(|x| sig(x.1)), "liquidationPriceOf": sold.as_ref().map(|x| &x.0) },
        "warnings": warnings,
        "notes": ["Variable rate: the interest changes with demand. Repay with build_repay and protocol aave-v4. Watch the health factor with loan_health; under 1 the collateral is sold at a discount.", NOTHING_SENT],
    }), market_json(&s, p));
    let mut out = finish(http, &s, &calls, short, out, &format!("Borrow {human} {sym} on Aave V4")).await;
    let mut rows = vec![("Borrow rate", format!("{apy}% a year now. It is variable, so it can change")), ("Health factor after", format!("{hf:.2}. Under 1, the collateral can be sold")), ("Room before that", format!("Your collateral can fall {drop:.1}%"))];
    if let Some((c, at)) = sold {
        rows.push(("Sold off at", format!("{c} at ${}", crate::pools::num_text(sig(at).as_f64().unwrap_or(at)))));
    }
    add_rows(&mut out, rows);
    Ok(out)
}

/// The one place where the wallet has this coin supplied, or owes it.
async fn mine<'a>(http: &reqwest::Client, s: &'a Start, token: &str, debt: bool) -> Result<Place<'a>, ToolError> {
    let mut l = s.places(token);
    let held = positions(http, s.chain, &s.wallet).await.ok_or_else(|| ToolError(UNREAD.into()))?;
    l.retain(|(k, i)| held.iter().any(|p| p.spoke == k.at && p.held.iter().any(|h| h.r.id == k.reserves[*i].id && !(if debt { h.debt } else { h.supplied }).is_zero())));
    let (sym, on) = (s.names.get(token).map_or("?", |x| &x.0), crate::portfolio::chain_label(s.chain));
    let here = s.market.as_ref().map_or(String::new(), |m| format!(" in the {m} market"));
    if l.is_empty() {
        return Err(ToolError(if debt { format!("This wallet owes no {sym} on Aave V4 on {on}{here}: nothing to repay.") } else { format!("This wallet has no {sym} on Aave V4 on {on}{here}.") }));
    }
    only(l, s.chain, &format!("this wallet's {sym}"))
}

/// `build_repay` on V4.
pub async fn repay(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let http = ctx.http;
    let token_in = opt_str(a, "token")?.ok_or_else(|| bad("token is required (the borrowed token)"))?;
    let amount = opt_str(a, "amount")?.unwrap_or_else(|| "max".into());
    let s = Start::new(a, http).await?;
    let (token, _) = s.token(&token_in)?;
    let p = mine(http, &s, &token, true).await?;
    let (spoke, r) = (p.0, &p.0.reserves[p.1]);
    let sym = s.sym(r).to_string();
    let (now, bal, allow) = futures::join!(live(http, s.chain, spoke, &s.wallet), balance_of(http, s.chain, &r.token, &s.wallet), crate::builders::allowance(http, s.chain, &r.token, &s.wallet, &spoke.at));
    let (now, bal, allow) = (now.ok_or_else(|| ToolError(UNREAD.into()))?, bal?, allow?);
    if now[p.1].paused {
        return Err(ToolError(format!("Aave V4's {} market is paused: nothing can be repaid right now.", spoke.name)));
    }
    let debt = big(now[p.1].debt);
    let part = if amount == "max" { debt } else { crate::builders::parse_units(&amount, r.dec)? };
    if part == 0 {
        return Err(bad("amount must be more than 0"));
    }
    let all = part >= debt;
    // Interest keeps adding up between building and signing: all of it approves a little extra, and Aave takes what is owed.
    let most = if all { debt + debt / 1000 + 1 } else { part };
    let need = part.min(debt);
    if bal < need {
        return Err(ToolError(format!("The wallet holds {} {sym}, less than the {} to repay. Repay that much with amount, or get more {sym} first (build_swap).", units(bal, r.dec), units(need, r.dec))));
    }
    let mut calls = approve(s.chain, r, &sym, &spoke.at, allow, most);
    let label = if all { format!("Repay all {sym} debt on Aave V4 (about {})", units(debt, r.dec)) } else { format!("Repay {} {sym} on Aave V4", units(part, r.dec)) };
    calls.push(Call { to: spoke.at.clone(), data: together(&[spoke_call(REPAY, r.id, &pad_u(most), &s.wallet)]), value: 0, gas: None, label });
    let to = after(&now, &[Move { at: p.1, debt: -(need as f64), ..Default::default() }]);
    let out = with(json!({
        "token": { "address": r.token, "symbol": sym, "decimals": r.dec }, "amount": units(need, r.dec), "debtNow": format!("{} {sym}", units(debt, r.dec)), "repay": if all { "all".to_string() } else { units(part, r.dec) },
        "after": { "collateralUsd": cents(to.collateral), "debtUsd": cents(to.debt), "healthFactor": if to.debt >= 0.005 { cents(to.health()) } else { json!("no debt") } },
        "notes": ["Repaying raises the health factor. Collateral stays supplied: take it back with build_withdraw and protocol aave-v4.", NOTHING_SENT],
    }), market_json(&s, p));
    Ok(finish(http, &s, &calls, None, out, &format!("Repay {sym} on Aave V4")).await)
}

/// `build_withdraw` on V4.
pub async fn withdraw(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let http = ctx.http;
    let token_in = opt_str(a, "token")?.ok_or_else(|| bad("token is required"))?;
    let amount = opt_str(a, "amount")?.ok_or_else(|| bad("amount is required"))?;
    let s = Start::new(a, http).await?;
    let (token, _) = s.token(&token_in)?;
    let p = mine(http, &s, &token, false).await?;
    let (spoke, r) = (p.0, &p.0.reserves[p.1]);
    let sym = s.sym(r).to_string();
    let (now, h, ok) = futures::join!(live(http, s.chain, spoke, &s.wallet), hub(http, s.chain, spoke, r), may_move(http, s.chain, &r.token, &sym, &s.wallet, false));
    ok?;
    let (now, h) = (now.ok_or_else(|| ToolError(UNREAD.into()))?, h.ok_or_else(|| ToolError(UNREAD.into()))?);
    if now[p.1].paused {
        return Err(ToolError(format!("Aave V4's {} market is paused: nothing can be taken out right now.", spoke.name)));
    }
    let (supplied, free) = (big(now[p.1].supplied), big(h.free));
    let part = if amount == "max" { supplied } else { crate::builders::parse_units(&amount, r.dec)? };
    if part == 0 {
        return Err(bad("amount must be more than 0"));
    }
    let all = part >= supplied;
    let raw = part.min(supplied);
    let human = units(raw, r.dec);
    let to = after(&now, &[Move { at: p.1, supply: -(raw as f64), ..Default::default() }]);
    let counts = now[p.1].using && now[p.1].factor > 0.0 && to.debt > 0.0;
    if counts && to.health() < 1.0 {
        return Err(ToolError(format!("Refused: this {sym} carries a loan. Taking out {human} would leave the health factor at {:.2}, under 1. Repay first (build_repay with protocol aave-v4), or take less.", to.health())));
    }
    if raw > free {
        return Err(ToolError(format!("Aave V4 holds only {} {sym} right now (the rest is lent out). Take that much or less, or wait for repayments.", units(free, r.dec))));
    }
    let word = if all { "f".repeat(64) } else { pad_u(raw) };
    let calls = [Call { to: spoke.at.clone(), data: together(&[spoke_call(WITHDRAW, r.id, &word, &s.wallet)]), value: 0, gas: None, label: if all { format!("Withdraw all {sym} from Aave V4 (about {human})") } else { format!("Withdraw {human} {sym} from Aave V4") } }];
    let mut warnings: Vec<String> = Vec::new();
    if counts && to.health() < 1.5 {
        warnings.push(format!("This collateral carries a loan: the health factor falls to {:.2}. Under 1 the collateral can be sold.", to.health()));
    }
    warnings.extend(limits(&r.token, &sym, is_coinbase_stock(s.chain, &r.token, &r.hub)));
    let out = with(json!({
        "action": "withdraw", "token": { "address": r.token, "symbol": sym, "decimals": r.dec }, "amount": human,
        "position": { "suppliedNow": units(supplied, r.dec), "withdrawableNow": units(supplied.min(free), r.dec), "healthFactor": to.health().is_finite().then(|| cents(to.health())), "hasDebt": to.debt > 0.0 },
        "warnings": warnings, "notes": [NOTHING_SENT],
    }), market_json(&s, p));
    Ok(finish(http, &s, &calls, None, out, &format!("Withdraw {sym} from Aave V4")).await)
}

/// What the build tools say about the arguments only V4 has.
pub fn arg(name: &str) -> Value {
    json!({ "type": "string", "description": match name {
        "market" => "Aave V4 only: the market (spoke) by name or address, as borrow_options and compare_yield give it. Needed when several markets have the token.",
        _ => "Aave V4 only: the hub by name or address, where one market has the token from two hubs.",
    } })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coin(price: f64, supplied: u64, debt: u64, using: bool, factor: f64, risk: f64) -> Live {
        Live { r: Reserve { id: 0, token: String::new(), hub: String::new(), asset_id: 0, dec: 6 }, price, supplied: U256::from(supplied * 1_000_000), debt: U256::from(debt * 1_000_000), using, factor, risk, paused: false, frozen: false, borrowable: true }
    }

    #[test]
    fn health_after_counts_only_what_is_used_as_collateral() {
        let l = [coin(200.0, 10, 0, true, 0.65, 0.0), coin(1.0, 5_000, 0, false, 0.8, 0.0), coin(1.0, 0, 500, false, 0.0, 0.0)];
        let now = after(&l, &[]);
        assert_eq!((now.collateral, now.debt, now.line), (2000.0, 500.0, 1300.0));
        assert!((now.health() - 2.6).abs() < 1e-9);
        // The idle coin counts once it is switched on, a coin without a factor never does.
        let on = after(&l, &[Move { at: 1, use_it: true, ..Default::default() }, Move { at: 2, supply: 1e9, use_it: true, ..Default::default() }]);
        assert_eq!((on.collateral, on.line), (7000.0, 5300.0));
        let less = after(&l, &[Move { at: 0, supply: -5e6, ..Default::default() }]);
        assert!((less.health() - 1.3).abs() < 1e-9);
        // Taking or paying back more than there is leaves nothing, never less.
        let none = after(&l, &[Move { at: 2, debt: -9e9, ..Default::default() }, Move { at: 0, supply: -9e9, ..Default::default() }]);
        assert_eq!((none.debt, none.collateral, none.health()), (0.0, 0.0, f64::INFINITY));
    }

    #[test]
    fn extra_interest_comes_from_the_safest_collateral_first() {
        let l = [coin(1.0, 600, 0, true, 0.8, 0.5), coin(1.0, 400, 0, true, 0.8, 0.0), coin(1.0, 0, 500, false, 0.0, 0.0)];
        // 400 at nothing extra, 100 at half.
        assert!((after(&l, &[]).risk - 0.1).abs() < 1e-9);
        assert_eq!(after(&l[..2], &[]).risk, 0.0);
    }

    #[test]
    fn sold_off_price() {
        // 10 shares at 200, 65%, 1,000 owed: 1,000 / 6.5.
        assert!((sold_off_at(200.0, 2000.0, 0.65, 1300.0, 1000.0).unwrap() - 153.846).abs() < 0.001);
        // Another coin carries it all; no debt; a coin that does not count.
        assert_eq!(sold_off_at(200.0, 2000.0, 0.65, 3300.0, 1000.0), None);
        assert_eq!(sold_off_at(200.0, 2000.0, 0.65, 1300.0, 0.0), None);
        assert_eq!(sold_off_at(200.0, 2000.0, 0.0, 1300.0, 1000.0), None);
    }

    #[test]
    fn several_calls_are_written_as_the_abi_wants() {
        use alloy_dyn_abi::{DynSolValue, JsonAbiExt};
        let w = "0x9221a960277fe388b899f58117aa9bd298463002";
        let one = spoke_call(SUPPLY, 5, &pad_u(7), w);
        assert_eq!(one.len(), 8 + 64 * 3);
        assert_eq!(together(std::slice::from_ref(&one)), format!("0x{one}"));
        let two = vec![one, use_as_collateral(5, w), spoke_call(BORROW, 7, &pad_u(9), w)];
        let f = alloy_json_abi::Function::parse("multicall(bytes[])").unwrap();
        let want = f.abi_encode_input(&[DynSolValue::Array(two.iter().map(|x| DynSolValue::Bytes(crate::poolsync::hexb(x))).collect())]).unwrap();
        assert_eq!(crate::poolsync::hexb(&together(&two)), want);
    }

    #[test]
    fn picks_the_market_or_lists_them() {
        let r = |id, token: &str, hub: &str| Reserve { id, token: token.into(), hub: hub.into(), asset_id: id, dec: 6 };
        let (core, prime) = (HUBS[0].2, HUBS[2].2);
        let all = vec![
            Spoke { at: format!("0x{}", "1".repeat(40)), name: "Main".into(), oracle: String::new(), reserves: vec![r(0, "0xa", core), r(1, "0xb", core)] },
            Spoke { at: format!("0x{}", "2".repeat(40)), name: "Bluechip".into(), oracle: String::new(), reserves: vec![r(4, "0xa", prime), r(7, "0xa", core)] },
        ];
        assert_eq!(places(&all, 1, "0xA", None, None).len(), 3);
        assert_eq!(places(&all, 1, "0xa", Some("aave v4 bluechip"), None).len(), 2);
        let l = places(&all, 1, "0xa", Some(&all[1].at.to_uppercase().replace("0X", "0x")), Some("Core Hub"));
        assert_eq!(only(l, 1, "x").ok().unwrap().0.reserves[1].id, 7);
        let e = only(places(&all, 1, "0xa", Some("Bluechip"), None), 1, "borrowing USDC").err().unwrap().0;
        assert!(e.contains("hub Prime") && e.contains("hub Core") && !e.contains("Main"), "{e}");
        assert!(only(places(&all, 1, "0xc", None, None), 1, "x").is_err() && places(&all, 1, "0xa", Some("nothing"), None).is_empty());
    }

    #[test]
    fn names_of_tokens_and_markets() {
        let names = HashMap::from([("0xb20000000000000000000078ee7ce2fe4908108c".to_string(), ("NVDAc".to_string(), 8)), ("0x4200000000000000000000000000000000000006".to_string(), ("WETH".to_string(), 18))]);
        assert!(coin_named(&names, "nvda").ok().unwrap().starts_with("0xb2"));
        assert!(coin_named(&names, "0xB20000000000000000000078ee7ce2fE4908108C").is_ok() && coin_named(&names, "DOGE").is_err() && coin_named(&names, "").is_err());
        let (spoke, hub) = (format!("0x{}", "1".repeat(40)), HUBS[2].2);
        assert_eq!(market_of(&format!("lend:aave-v4:1:{}", market_key(&spoke, "0xA", hub, true))), Some((spoke.clone(), Some(hub.into()))));
        assert_eq!(market_of(&format!("lend:aave-v4:1:{}", market_key(&spoke, "0xA", hub, false))), Some((spoke, None)));
        assert!(market_of("lend:aave-v3:1:0x1:0x2").is_none() && market_of("lend:aave-v4:1:x").is_none());
        assert!(asked(json!({ "protocol": "Aave V4" }).as_object().unwrap()) && asked(json!({ "protocol": "aave_v4" }).as_object().unwrap()) && !asked(json!({ "protocol": "aave-v3" }).as_object().unwrap()) && !asked(&Map::new()));
    }

    #[test]
    fn a_coinbase_stock_says_who_it_is_for() {
        let nvda = "0xb20000000000000000000078ee7ce2fE4908108C";
        assert!(is_coinbase_stock(8453, nvda, "0xa4d5947Eb727A052bae69C593FfC84247EC9864E") && !is_coinbase_stock(1, nvda, HUBS[0].2) && !is_coinbase_stock(8453, "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913", "0xa4d5947Eb727A052bae69C593FfC84247EC9864E"));
        assert!(limits(nvda, "NVDAc", true).unwrap().contains("not offered to US persons"));
    }

    async fn ready() -> reqwest::Client {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::refresh(&http).await;
        crate::rpcpool::rank(&http).await;
        http
    }

    /// Every market of every chain, with its coins.  cargo test v4_markets_live -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "asks public nodes"]
    async fn v4_markets_live() {
        let http = ready().await;
        for c in CHAINS {
            let t = Instant::now();
            let v = spokes(&http, *c).await.unwrap();
            println!("{c} builds {} {} ms", builds(*c), t.elapsed().as_millis());
            for s in v.iter() {
                let names = crate::loans::names(&http, *c, &s.reserves.iter().map(|r| r.token.clone()).collect::<Vec<_>>()).await;
                println!("  {} {}: {}", s.name, s.at, s.reserves.iter().map(|r| format!("{} {} {}", r.id, names.get(&r.token).map_or("?", |x| &x.0), hub_name(*c, &r.hub))).collect::<Vec<_>>().join(", "));
            }
        }
    }

    /// BTB's own count of an account against the Spoke's, for wallets that used V4 lately.
    /// cargo test v4_accounts_live -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "asks public nodes"]
    async fn v4_accounts_live() {
        let http = ready().await;
        for (c, w) in [
            (8453, "0x9221a960277fe388b899f58117aa9bd298463002"), (8453, "0x4be51c6704676cba87c0d2858d320d77a2013776"), (8453, "0x3c698d1e054a921dcf46bc213ca407e39ae4db8d"),
            (1, "0xa4229e0bf12f0040867faf3cb202099836ea2266"), (1, "0x9819c367a31d45e89299ca94de19ee4d638dec27"), (1, "0x4f62f8ec9120b9e0f0b4de76ed8f225e199c2709"),
            (43114, "0x2b0d7d2cec234b7fa1a46d2d107b56765de699b7"), (43114, "0xe08af7283607f7884012c79fc585763eae5de506"), (43114, "0x74c6d1f0447cffb3f761b439a5d894ea23e1e38a"),
            (5042, "0xc9bc5cab29dc93a9d2ea16ef38620598fad5ca66"), (5042, "0xb5dc5bf5b0a20f5a89afa5b5bded05ccd780a0a1"), (10, "0x010c3519a458a662a1a1ac0761ef7c6e16b34572"),
        ] {
            let all = spokes(&http, c).await.unwrap();
            let t = Instant::now();
            let p = positions(&http, c, w).await.unwrap();
            println!("{c} {w}: {} markets, {} ms", p.len(), t.elapsed().as_millis());
            for x in &p {
                let l = live(&http, c, all.iter().find(|s| s.at == x.spoke).unwrap(), w).await.unwrap();
                let mine = after(&l, &[]);
                let (coll, debt, hf, risk) = (f(x.data[3]) / DOLLAR, f(x.data[4]) / DOLLAR / RAY, f(x.data[2]) / 1e18, f(x.data[0]) / 1e4);
                println!("  {}: collateral {coll:.2} / {:.2}, debt {debt:.2} / {:.2}, health {hf:.4} / {:.4}, extra {risk:.4} / {:.4}", x.name, mine.collateral, mine.debt, mine.health(), mine.risk);
                assert!((coll - mine.collateral).abs() <= 0.02 + coll * 0.003 && (debt - mine.debt).abs() <= 0.02 + debt * 0.003);
            }
            let (rows, lent, missing) = rows(&http, c, w).await;
            for r in rows { println!("  row {:?} {:?} {}", r.market, r.health, r.details); }
            for l in lent { println!("  lent {} {} ${:.2}", l.symbol, l.amount, l.usd); }
            assert!(missing.is_empty());
        }
    }
}
