//! The loans of one wallet on one chain in one request: every Aave V3 type market (each asset, deposits, loans, account
//! data), Morpho Blue (many market ids at once) and Compound V3. A small program (onecall.rs) asks all of it inside the
//! node. What it does not bring back whole is asked again in the usual rounds of calls (`usual`), and what those do
//! not answer either is told as not read, never shown as no loan.

use crate::onecall::{asm, AT};
use crate::ownrates::with_num;
use crate::poolsync::{hexb, sel, word_addr};
use alloy_primitives::U256;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Copies of Aave V3 and its smaller markets that the registry does not list as Aave (the same list as in portfolio.rs,
/// with names).
const MORE_POOLS: &[(i64, &str, &str)] = &[
    (1, "Aave V3 Horizon", "0xae05cd22df81871bc7cc2a04becfb516bfe332c8"),
    (1, "Aave V3 EtherFi", "0x0aa97c284e98396202b6a04024f5e2c65026f3c0"),
    (1, "SparkLend", "0xc13e21b648a5ee794902342038ff3adab66be987"),
    (143, "Aave V3", "0x69a5f9ad4f96ebf0a0c792dd42a01cc5c0102fef"),
    (146, "Aave V3", "0x5362dbb1e601abf3a4c14c22ffeda64042e5eaa3"),
    (196, "Aave V3", "0xe3f3caefdd7180f884c01e57f65df979af84f116"),
    (324, "Aave V3", "0x78e30497a3c7527d953c6b1e3541b021a98ac43c"),
    (999, "HyperLend", "0x00a89d7a5a02160f20150ebea7a2b5e4879a1a8b"),
    (999, "HypurrFi", "0xcecce0eb9dd2ef7996e01e25dd70e461f918a14b"),
    (1868, "Aave V3", "0xdd3d7a7d03d9fd9ef45f3e587287922ef65ca38b"),
    (4326, "Aave V3", "0x7e324abc5de01d112afc03a584966ff199741c28"),
    (5000, "Aave V3", "0x458f293454fe0d67ec0655f3672301301dd51422"),
    (9745, "Aave V3", "0x925a2a7214ed92428b5b1b090f80b25700095e12"),
    (42220, "Aave V3", "0x3e59a31363e2ad014dcbc521c4a0d5757d9f3402"),
    (57073, "Aave V3", "0x2816cf15f6d2a220e789aa011d5ee4eb6c47feba"),
    (59144, "Aave V3", "0xc47b8c00b0f69a36fa203ffeac0334874574a8ac"),
    (534352, "Aave V3", "0x11fcfe756c05ad438e312a7fd934381537d3cffe"),
    (99901, "HyperLend", "0xdd254b2ebabd203684f04f085ca147a038bcb025"),
];

/// The chains read when none is named: those with most of the lending.
pub const MAIN_CHAINS: &[i64] = &[1, 8453, 42161, 10, 137, 56, 43114];

/// Where to look on one chain.
#[derive(Clone, Default, Debug)]
pub struct Places {
    /// Name and pool address, lower case.
    pub pools: Vec<(String, String)>,
    pub comets: Vec<String>,
    /// Morpho Blue market ids; the contract cannot list a wallet's markets.
    pub ids: Vec<String>,
    /// Morpho is on this chain but its list of markets could not be had.
    pub no_ids: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    pub asset: String,
    pub supplied: U256,
    pub debt: U256,
    /// Dollars with 8 decimals, from the market's own oracle; 0 when it gave none.
    pub price: U256,
    pub config: U256,
    /// The contract the oracle reads this price from.
    pub source: String,
    pub id: u64,
    pub atoken: String,
    pub debt_token: String,
}

/// An Aave V3 type market: the wallet's account there and every asset it supplied or borrowed.
#[derive(Clone, Debug, PartialEq)]
pub struct Aave {
    pub name: String,
    pub pool: String,
    /// getUserAccountData: collateral, debt, can still borrow (dollars, 8 decimals), liquidation threshold, max LTV, health factor.
    pub account: [U256; 6],
    pub oracle: String,
    /// Two bits per asset id: borrowed, used as collateral.
    pub uses: U256,
    pub emode: u64,
    pub assets: Vec<Asset>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Morpho {
    pub id: String,
    pub supply_shares: U256,
    pub borrow_shares: U256,
    pub collateral: U256,
    pub loan_token: String,
    pub collateral_token: String,
    pub oracle: String,
    pub lltv: U256,
    /// Loan tokens per collateral token, with 36 more decimals; 0 when the oracle gave none.
    pub price: U256,
    /// market(): supplied, supply shares, borrowed, borrow shares, last update, fee.
    pub totals: [U256; 6],
    /// Interest per second, 18 decimals.
    pub rate: U256,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Coll {
    pub asset: String,
    pub amount: U256,
    pub feed: String,
    pub scale: U256,
    pub borrow_factor: U256,
    pub liquidate_factor: U256,
    pub price: U256,
}

/// A Compound V3 market.
#[derive(Clone, Debug, PartialEq)]
pub struct Comet {
    pub comet: String,
    pub debt: U256,
    pub supplied: U256,
    pub base: String,
    pub base_feed: String,
    pub base_price: U256,
    pub decimals: u64,
    pub liquidatable: bool,
    pub collateral: Vec<Coll>,
}

/// None stands for a market that was not read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Loans {
    pub aave: Vec<Option<Aave>>,
    pub comets: Vec<Option<Comet>>,
    pub morpho: Option<Vec<Morpho>>,
    /// Time of the block, to add Morpho's interest since its last update.
    pub now: u64,
}

/// The Aave V3 type markets of a chain.
pub fn pools(chain: i64) -> Vec<(String, String)> {
    let mut a = serde_json::Map::new();
    a.insert("protocol".into(), json!("aave-v3"));
    a.insert("chain".into(), json!(crate::tokens::chain_name(chain)));
    let listed = crate::registry::detail(&a).unwrap_or(Value::Null);
    let mut out: Vec<(String, String)> = listed["contracts"].as_array().into_iter().flatten().filter(|c| c["chainId"].as_i64() == Some(chain) && c["role"] == "pool")
        .filter_map(|c| Some((if c["name"].as_str().is_some_and(|n| n.contains("Prime")) { "Aave V3 Prime" } else { "Aave V3" }.to_string(), c["address"].as_str()?.to_lowercase()))).collect();
    for (_, name, a) in MORE_POOLS.iter().filter(|p| p.0 == chain) {
        if !out.iter().any(|(_, x)| x == a) {
            out.push((name.to_string(), a.to_string()));
        }
    }
    out
}

pub async fn places(http: &reqwest::Client, chain: i64) -> Places {
    let comets = crate::ownrates::COMETS.iter().filter(|c| c.0 == chain).map(|c| c.1.to_lowercase()).collect();
    let ids = crate::morpho_blue::ids(http, chain).await;
    Places { pools: pools(chain), comets, no_ids: ids.is_empty() && crate::morpho_blue::blue(chain).is_some(), ids }
}

// ---- the program ----

const W: usize = 0x80;
const I: usize = 0xa0;
const K: usize = 0xc0;
const P: usize = 0xe0;
const BAD: usize = 0x100;
const ASSET: usize = 0x120;
const POOL: usize = 0x140;
const ORACLE: usize = 0x160;
const N: usize = 0x180;
const G0: usize = 0x1a0;
const G1: usize = 0x1c0;
const PRICE: usize = 0x1e0;
const SOURCE: usize = 0x200;
const USES: usize = 0x220;
const EMODE: usize = 0x240;
const G2: usize = 0x260;
const G3: usize = 0x280;
const G4: usize = 0x2a0;
const ACCOUNT: usize = 0x300;
const RESERVE: usize = 0x400;
const POSITION: usize = 0x600;
const PARAMS: usize = 0x680;
const TOTALS: usize = PARAMS + 160; // right behind the settings: together they are what the rate contract is asked with
const RATE: usize = 0x800;
const INFO: usize = 0x840;
const LIST: usize = 0x1000;
/// Most assets of one Aave market that are looked at. A longer list counts as not read.
const MOST_ASSETS: usize = 128;
const IN: usize = 0x2100;

fn m(at: usize) -> String {
    format!("{at} MLOAD ")
}
fn set(at: usize, e: &str) -> String {
    format!("{e} {at} MSTORE ")
}
fn add_one(at: usize) -> String {
    format!("{at} MLOAD 1 ADD {at} MSTORE ")
}
fn emit(e: &str) -> String {
    format!("{e} {P} MLOAD MSTORE {P} MLOAD 32 ADD {P} MSTORE ")
}
fn emit_words(at: usize, n: usize) -> String {
    (0..n).map(|i| emit(&m(at + 32 * i))).collect()
}
/// Leaves 1 when the call worked and answered at least `min` bytes.
fn call(to: &str, sig: &str, args: &[String], out: usize, size: usize, min: usize) -> String {
    let put: String = args.iter().enumerate().map(|(i, a)| format!("{a} {} MSTORE ", 4 + 32 * i)).collect();
    format!("0x{} 224 SHL 0 MSTORE {put} {size} {out} {} 0 {to} 5000000 STATICCALL {} RETURNDATASIZE GT AND ", crate::launchpads::selector(sig), 4 + 32 * args.len(), min - 1)
}
/// A call this part cannot do without: a failure is counted, and the part is then not believed.
fn must(c: String) -> String {
    format!("{c} ISZERO {BAD} MLOAD ADD {BAD} MSTORE ")
}
fn tag(kind: u8, more: &str) -> String {
    format!("{kind} 248 SHL {I} MLOAD 232 SHL OR {more} ")
}
const GAS_LEFT: &str = "2500000 GAS LT @out JUMPI ";

fn aave_part(n: usize, at: usize) -> String {
    let (w, asset, pool) = (m(W), m(ASSET), m(POOL));
    let bal = |word: usize, out: usize| must(call(&m(RESERVE + 32 * word), "balanceOf(address)", &[w.clone()], out, 32, 32));
    [
        set(I, "0"),
        "aavenext: ".into(),
        format!("{n} {I} MLOAD LT ISZERO @aavedone JUMPI "),
        set(BAD, "0"),
        set(POOL, &format!("{I} MLOAD 20 MUL {at} ADD MLOAD 96 SHR")),
        must(call(&pool, "getUserAccountData(address)", &[w.clone()], ACCOUNT, 192, 192)),
        must(call(&pool, "ADDRESSES_PROVIDER()", &[], ORACLE, 32, 32)),
        must(call(&m(ORACLE), "getPriceOracle()", &[], ORACLE, 32, 32)),
        must(call(&pool, "getUserConfiguration(address)", &[w.clone()], USES, 32, 32)),
        must(call(&pool, "getUserEMode(address)", &[w.clone()], EMODE, 32, 32)),
        set(LIST + 32, "0"),
        must(call(&pool, "getReservesList()", &[], LIST, 64 + 32 * MOST_ASSETS, 64)),
        set(N, &m(LIST + 32)),
        format!("{MOST_ASSETS} {N} MLOAD GT {BAD} MLOAD ADD {BAD} MSTORE {BAD} MLOAD @aaveend JUMPI "),
        set(K, "0"),
        "asset: ".into(),
        format!("{N} MLOAD {K} MLOAD LT ISZERO @aaveend JUMPI {GAS_LEFT}"),
        set(ASSET, &format!("{K} MLOAD 32 MUL {} ADD MLOAD", LIST + 64)),
        must(call(&pool, "getReserveData(address)", &[asset.clone()], RESERVE, 480, 352)),
        bal(8, G0),
        bal(10, G1),
        format!("{G0} MLOAD {G1} MLOAD OR ISZERO @assetdone JUMPI "),
        set(PRICE, "0"),
        set(SOURCE, "0"),
        format!("{} POP ", call(&m(ORACLE), "getAssetPrice(address)", &[asset.clone()], PRICE, 32, 32)),
        format!("{} POP ", call(&m(ORACLE), "getSourceOfAsset(address)", &[asset], SOURCE, 32, 32)),
        emit(&tag(1, &format!("{ASSET} MLOAD OR"))),
        [G0, G1, PRICE, RESERVE, SOURCE, RESERVE + 7 * 32, RESERVE + 8 * 32, RESERVE + 10 * 32].iter().map(|x| emit(&m(*x))).collect(),
        "assetdone: ".into(),
        add_one(K),
        "@asset JUMP aaveend: ".into(),
        emit(&tag(2, "")),
        emit(&m(BAD)),
        emit_words(ACCOUNT, 6),
        [ORACLE, USES, EMODE].iter().map(|x| emit(&m(*x))).collect(),
        add_one(I),
        "@aavenext JUMP aavedone: ".into(),
    ]
    .concat()
}

fn comet_part(n: usize, at: usize) -> String {
    let (w, c) = (m(W), m(POOL));
    [
        set(I, "0"),
        "cometnext: ".into(),
        format!("{n} {I} MLOAD LT ISZERO @cometdone JUMPI {GAS_LEFT}"),
        set(BAD, "0"),
        set(POOL, &format!("{I} MLOAD 20 MUL {at} ADD MLOAD 96 SHR")),
        must(call(&c, "borrowBalanceOf(address)", &[w.clone()], G0, 32, 32)),
        must(call(&c, "balanceOf(address)", &[w.clone()], G1, 32, 32)),
        must(call(&c, "numAssets()", &[], N, 32, 32)),
        format!("{BAD} MLOAD @cometend JUMPI "),
        set(K, "0"),
        "coll: ".into(),
        format!("{N} MLOAD {K} MLOAD LT ISZERO @cometend JUMPI {GAS_LEFT}"),
        must(call(&c, "getAssetInfo(uint8)", &[m(K)], INFO, 256, 256)),
        must(call(&c, "userCollateral(address,address)", &[w.clone(), m(INFO + 32)], G2, 32, 32)),
        format!("{G2} MLOAD ISZERO @colldone JUMPI "),
        set(PRICE, "0"),
        format!("{} POP ", call(&c, "getPrice(address)", &[m(INFO + 64)], PRICE, 32, 32)),
        emit(&tag(3, &format!("{INFO} 32 ADD MLOAD OR"))),
        [G2, INFO + 64, INFO + 96, INFO + 128, INFO + 160, PRICE].iter().map(|x| emit(&m(*x))).collect(),
        "colldone: ".into(),
        add_one(K),
        "@coll JUMP cometend: ".into(),
        must(call(&c, "baseToken()", &[], ASSET, 32, 32)),
        must(call(&c, "baseTokenPriceFeed()", &[], SOURCE, 32, 32)),
        must(call(&c, "getPrice(address)", &[m(SOURCE)], PRICE, 32, 32)),
        must(call(&c, "isLiquidatable(address)", &[w], G3, 32, 32)),
        must(call(&c, "decimals()", &[], G4, 32, 32)),
        emit(&tag(4, "")),
        [BAD, G0, G1, ASSET, SOURCE, PRICE, G4, G3].iter().map(|x| emit(&m(*x))).collect(),
        add_one(I),
        "@cometnext JUMP cometdone: ".into(),
    ]
    .concat()
}

fn morpho_part(blue: &str, n: usize, at: usize) -> String {
    let id = m(ASSET);
    [
        set(I, "0"),
        set(BAD, "0"),
        "market: ".into(),
        format!("{n} {I} MLOAD LT ISZERO @morphodone JUMPI {GAS_LEFT}"),
        set(ASSET, &format!("{I} MLOAD 32 MUL {at} ADD MLOAD")),
        must(call(blue, "position(bytes32,address)", &[id.clone(), m(W)], POSITION, 96, 96)),
        format!("{} {} OR {} OR ISZERO @marketdone JUMPI ", m(POSITION), m(POSITION + 32), m(POSITION + 64)),
        must(call(blue, "market(bytes32)", &[id.clone()], TOTALS, 192, 192)),
        must(call(blue, "idToMarketParams(bytes32)", &[id], PARAMS, 160, 160)),
        set(PRICE, "0"),
        set(RATE, "0"),
        format!("{} POP ", call(&m(PARAMS + 64), "price()", &[], PRICE, 32, 32)),
        // No rate contract: a market without interest.
        format!("{} ISZERO @norate JUMPI ", m(PARAMS + 96)),
        set(PARAMS - 32, &format!("0x{}", crate::launchpads::selector("borrowRateView((address,address,address,address,uint256),(uint128,uint128,uint128,uint128,uint128,uint128))"))),
        must(format!("32 {RATE} 356 {} {} 5000000 STATICCALL 31 RETURNDATASIZE GT AND ", PARAMS - 4, m(PARAMS + 96))),
        "norate: ".into(),
        emit(&tag(5, "")),
        emit_words(POSITION, 3),
        emit_words(PARAMS, 3),
        [PARAMS + 128, PRICE].iter().map(|x| emit(&m(*x))).collect(),
        emit_words(TOTALS, 6),
        emit(&m(RATE)),
        "marketdone: ".into(),
        add_one(I),
        "@market JUMP morphodone: ".into(),
        emit("6 248 SHL"),
        emit(&m(BAD)),
    ]
    .concat()
}

/// Code and data for one wallet. The answer is a row of words per finding (the first byte of a row says which kind);
/// the last row, kind 7, is missing when the gas ran low.
fn program(blue: &str, wallet: &str, p: &Places) -> Vec<u8> {
    let (pools, comets) = (IN + 20, IN + 20 + 20 * p.pools.len());
    let ids = comets + 20 * p.comets.len();
    let mut data = hexb(wallet);
    p.pools.iter().map(|x| &x.1).chain(&p.comets).chain(&p.ids).for_each(|a| data.extend(hexb(a)));
    let out = (IN + data.len()).div_ceil(32) * 32 + 64;
    let mut src = format!("{} @END {IN} CODECOPY {out} {P} MSTORE {}", data.len(), set(W, &format!("{IN} MLOAD 96 SHR")));
    if !p.pools.is_empty() {
        src += &aave_part(p.pools.len(), pools);
    }
    if !p.comets.is_empty() {
        src += &comet_part(p.comets.len(), comets);
    }
    if !p.ids.is_empty() {
        src += &morpho_part(blue, p.ids.len(), ids);
    }
    src += &format!("{}{} out: {out} {P} MLOAD SUB {out} RETURN", emit("7 248 SHL"), emit("TIMESTAMP"));
    let mut code = asm(&src);
    code.extend(data);
    code
}

fn word(b: &[u8], i: usize) -> Option<U256> {
    b.get(32 * i..32 * i + 32).map(U256::from_be_slice)
}
fn low(x: U256) -> u64 {
    x.saturating_to()
}
fn address(x: U256) -> String {
    word_addr(&x.to_be_bytes::<32>(), 0)
}

/// None when the answer is cut or not in the expected shape.
fn unpack(b: &[u8], p: &Places) -> Option<Loans> {
    let mut l = Loans { aave: vec![None; p.pools.len()], comets: vec![None; p.comets.len()], morpho: None, now: 0 };
    let (mut assets, mut colls, mut morpho): (Vec<Asset>, Vec<Coll>, Vec<Morpho>) = Default::default();
    let mut i = 0;
    loop {
        let t = word(b, i)?;
        let index = low((t >> 232usize) & U256::from(0xffffu64)) as usize;
        let len = [0usize, 9, 11, 7, 9, 16, 2, 2][usize::from(t.byte(31)).min(8) % 8];
        let w: Vec<U256> = (i..i + len).map(|k| word(b, k)).collect::<Option<_>>()?;
        match t.byte(31) {
            1 => assets.push(Asset { asset: address(t), supplied: w[1], debt: w[2], price: w[3], config: w[4], source: address(w[5]), id: low(w[6]), atoken: address(w[7]), debt_token: address(w[8]) }),
            2 => {
                let assets = std::mem::take(&mut assets);
                let (name, pool) = p.pools.get(index)?.clone();
                l.aave[index] = w[1].is_zero().then(|| Aave { name, pool, account: std::array::from_fn(|k| w[2 + k]), oracle: address(w[8]), uses: w[9], emode: low(w[10]), assets });
            }
            3 => colls.push(Coll { asset: address(t), amount: w[1], feed: address(w[2]), scale: w[3], borrow_factor: w[4], liquidate_factor: w[5], price: w[6] }),
            4 => {
                let collateral = std::mem::take(&mut colls);
                l.comets.get(index)?;
                l.comets[index] = w[1].is_zero().then(|| Comet { comet: p.comets[index].clone(), debt: w[2], supplied: w[3], base: address(w[4]), base_feed: address(w[5]), base_price: w[6], decimals: low(w[7]), liquidatable: !w[8].is_zero(), collateral });
            }
            5 => morpho.push(Morpho {
                id: p.ids.get(index)?.clone(), supply_shares: w[1], borrow_shares: w[2], collateral: w[3], loan_token: address(w[4]), collateral_token: address(w[5]), oracle: address(w[6]),
                lltv: w[7], price: w[8], totals: std::array::from_fn(|k| w[9 + k]), rate: w[15],
            }),
            6 => l.morpho = w[1].is_zero().then(|| std::mem::take(&mut morpho)),
            7 => {
                l.now = low(w[1]);
                return (32 * (i + 2) == b.len()).then_some(l);
            }
            _ => return None,
        }
        i += len;
    }
}

async fn one(http: &reqwest::Client, chain: i64, wallet: &str, p: &Places, block: Option<u64>) -> Result<Loans, crate::onecall::Fail> {
    let code = program(crate::morpho_blue::blue(chain).unwrap_or(AT), wallet, p);
    let b = crate::onecall::run(http, chain, AT, &code, Value::Null, block, Duration::from_secs(8)).await?;
    unpack(&b, p).ok_or(crate::onecall::Fail::TooMuch)
}

// ---- the usual way: rounds of calls ----

async fn ask(http: &reqwest::Client, chain: i64, calls: &[(String, Vec<u8>)], block: Option<u64>, _plain: bool) -> Vec<Option<Vec<u8>>> {
    #[cfg(test)]
    if _plain {
        return crate::positions::mc_usual(http, chain, calls, block).await;
    }
    crate::positions::mc_at(http, chain, calls, block).await
}

fn with(sig: &str, args: &[&str]) -> Vec<u8> {
    let mut d = sel(sig);
    for a in args {
        let b = hexb(a);
        d.extend(std::iter::repeat_n(0u8, 32 - b.len().min(32)));
        d.extend(b);
    }
    d
}

/// The same reading in four rounds. `_plain` leaves programs out altogether (for comparing).
async fn usual(http: &reqwest::Client, chain: i64, wallet: &str, p: &Places, block: Option<u64>, plain: bool) -> Loans {
    type Got = Vec<Option<Vec<u8>>>;
    let blue = crate::morpho_blue::blue(chain).unwrap_or(AT).to_string();
    let g = |r: &Got, i: usize, w: usize| r.get(i).and_then(|x| word(x.as_deref()?, w));
    let mut calls: Vec<(String, Vec<u8>)> = vec![("0xca11bde05977b3631167028862be2a173976ca11".into(), sel("getCurrentBlockTimestamp()"))];
    const A: usize = 5;
    const C: usize = 7;
    for (_, x) in &p.pools {
        calls.extend([with("getUserAccountData(address)", &[wallet]), sel("ADDRESSES_PROVIDER()"), with("getUserConfiguration(address)", &[wallet]), with("getUserEMode(address)", &[wallet]), sel("getReservesList()")].map(|d| (x.clone(), d)));
    }
    let c0 = calls.len();
    for x in &p.comets {
        calls.extend([with("borrowBalanceOf(address)", &[wallet]), with("balanceOf(address)", &[wallet]), sel("numAssets()"), sel("baseToken()"), sel("baseTokenPriceFeed()"), with("isLiquidatable(address)", &[wallet]), sel("decimals()")].map(|d| (x.clone(), d)));
    }
    let m0 = calls.len();
    calls.extend(p.ids.iter().map(|id| (blue.clone(), with("position(bytes32,address)", &[id, wallet]))));
    let r1 = ask(http, chain, &calls, block, plain).await;

    let lists: Vec<Vec<String>> = (0..p.pools.len()).map(|i| r1[1 + i * A + 4].as_ref().map(|b| (0..word(b, 1).map_or(0, low).min(MOST_ASSETS as u64 + 1) as usize).map(|k| word_addr(b, 2 + k)).collect()).unwrap_or_default()).collect();
    let open: Vec<usize> = (0..p.ids.len()).filter(|&i| (0..3).any(|w| g(&r1, m0 + i, w).is_some_and(|x| !x.is_zero()))).collect();
    let sizes: Vec<usize> = (0..p.comets.len()).map(|i| g(&r1, c0 + i * C + 2, 0).map_or(0, low).min(64) as usize).collect();
    let mut calls = Vec::new();
    let mut at_pool = Vec::new();
    for (i, (_, x)) in p.pools.iter().enumerate() {
        at_pool.push(calls.len());
        calls.push((g(&r1, 1 + i * A + 1, 0).map(address).unwrap_or_else(|| AT.into()), sel("getPriceOracle()")));
        calls.extend(lists[i].iter().map(|a| (x.clone(), with("getReserveData(address)", &[a]))));
    }
    let mut at_comet = Vec::new();
    for (i, x) in p.comets.iter().enumerate() {
        at_comet.push(calls.len());
        calls.push((x.clone(), with("getPrice(address)", &[&g(&r1, c0 + i * C + 4, 0).map(address).unwrap_or_else(|| AT.into())])));
        calls.extend((0..sizes[i]).map(|k| (x.clone(), with_num("getAssetInfo(uint8)", k as u128))));
    }
    let at_open = calls.len();
    calls.extend(open.iter().flat_map(|&i| [with("market(bytes32)", &[&p.ids[i]]), with("idToMarketParams(bytes32)", &[&p.ids[i]])].map(|d| (blue.clone(), d))));
    let r2 = ask(http, chain, &calls, block, plain).await;

    let mut calls = Vec::new();
    let mut bals = Vec::new();
    for (i, l) in lists.iter().enumerate() {
        bals.push(calls.len());
        for k in 0..l.len() {
            calls.extend([8, 10].map(|w| (g(&r2, at_pool[i] + 1 + k, w).map(address).unwrap_or_else(|| AT.into()), with("balanceOf(address)", &[wallet]))));
        }
    }
    let mut held = Vec::new();
    for (i, x) in p.comets.iter().enumerate() {
        held.push(calls.len());
        calls.extend((0..sizes[i]).map(|k| (x.clone(), with("userCollateral(address,address)", &[wallet, &g(&r2, at_comet[i] + 1 + k, 1).map(address).unwrap_or_else(|| AT.into())]))));
    }
    let at_rate = calls.len();
    for k in 0..open.len() {
        let (t, s) = (r2[at_open + 2 * k].clone().unwrap_or_default(), r2[at_open + 2 * k + 1].clone().unwrap_or_default());
        let mut d = sel("borrowRateView((address,address,address,address,uint256),(uint128,uint128,uint128,uint128,uint128,uint128))");
        let (oracle, irm) = (word_addr(&s, 2), word_addr(&s, 3));
        d.extend(s);
        d.extend(t);
        calls.extend([(if oracle.is_empty() { AT.into() } else { oracle }, sel("price()")), (if irm.is_empty() { AT.into() } else { irm }, d)]);
    }
    let r3 = ask(http, chain, &calls, block, plain).await;

    let mut calls = Vec::new();
    let mut slot: HashMap<(usize, usize), usize> = HashMap::new();
    for (i, l) in lists.iter().enumerate() {
        let oracle = g(&r2, at_pool[i], 0).map(address).unwrap_or_else(|| AT.into());
        for (k, a) in l.iter().enumerate().filter(|(k, _)| (0..2).any(|j| g(&r3, bals[i] + 2 * k + j, 0).is_some_and(|x| !x.is_zero()))) {
            slot.insert((i, k), calls.len());
            calls.extend(["getAssetPrice(address)", "getSourceOfAsset(address)"].map(|f| (oracle.clone(), with(f, &[a]))));
        }
    }
    let mut slot_c: HashMap<(usize, usize), usize> = HashMap::new();
    for (i, x) in p.comets.iter().enumerate() {
        for k in (0..sizes[i]).filter(|k| g(&r3, held[i] + k, 0).is_some_and(|x| !x.is_zero())) {
            slot_c.insert((i, k), calls.len());
            calls.push((x.clone(), with("getPrice(address)", &[&g(&r2, at_comet[i] + 1 + k, 2).map(address).unwrap_or_else(|| AT.into())])));
        }
    }
    let r4 = if calls.is_empty() { vec![] } else { ask(http, chain, &calls, block, plain).await };

    let zero = |x: Option<U256>| x.unwrap_or(U256::ZERO);
    let aave = p.pools.iter().enumerate().map(|(i, (name, pool))| {
        let a = 1 + i * A;
        g(&r1, a, 5)?;
        g(&r1, a + 4, 1)?;
        if lists[i].len() > MOST_ASSETS {
            return None;
        }
        let assets = lists[i].iter().enumerate().map(|(k, asset)| {
            let d = |w: usize| g(&r2, at_pool[i] + 1 + k, w);
            let (supplied, debt) = (g(&r3, bals[i] + 2 * k, 0)?, g(&r3, bals[i] + 2 * k + 1, 0)?);
            d(10)?;
            Some(slot.get(&(i, k)).map(|&s| Asset { asset: asset.clone(), supplied, debt, price: zero(g(&r4, s, 0)), config: zero(d(0)), source: address(zero(g(&r4, s + 1, 0))), id: low(zero(d(7))), atoken: address(zero(d(8))), debt_token: address(zero(d(10))) }))
        }).collect::<Option<Vec<_>>>()?;
        Some(Aave { name: name.clone(), pool: pool.clone(), account: std::array::from_fn(|k| zero(g(&r1, a, k))), oracle: address(g(&r2, at_pool[i], 0)?), uses: g(&r1, a + 2, 0)?, emode: low(g(&r1, a + 3, 0)?), assets: assets.into_iter().flatten().collect() })
    }).collect();
    let comets = p.comets.iter().enumerate().map(|(i, x)| {
        let v = |k: usize| g(&r1, c0 + i * C + k, 0);
        v(2)?;
        let collateral = (0..sizes[i]).map(|k| {
            let d = |w: usize| g(&r2, at_comet[i] + 1 + k, w);
            d(7)?;
            let amount = g(&r3, held[i] + k, 0)?;
            Some(slot_c.get(&(i, k)).map(|&s| Coll { asset: address(zero(d(1))), amount, feed: address(zero(d(2))), scale: zero(d(3)), borrow_factor: zero(d(4)), liquidate_factor: zero(d(5)), price: zero(g(&r4, s, 0)) }))
        }).collect::<Option<Vec<_>>>()?;
        Some(Comet { comet: x.clone(), debt: v(0)?, supplied: v(1)?, base: address(v(3)?), base_feed: address(v(4)?), base_price: g(&r2, at_comet[i], 0)?, decimals: low(v(6)?), liquidatable: !v(5)?.is_zero(), collateral: collateral.into_iter().flatten().collect() })
    }).collect();
    let morpho = (0..p.ids.len()).all(|i| g(&r1, m0 + i, 2).is_some()).then(|| {
        open.iter().enumerate().map(|(k, &i)| {
            let (t, s) = (|w: usize| g(&r2, at_open + 2 * k, w), |w: usize| g(&r2, at_open + 2 * k + 1, w));
            t(5)?;
            let rate = if s(3)?.is_zero() { U256::ZERO } else { g(&r3, at_rate + 2 * k + 1, 0)? };
            let v = |w: usize| zero(g(&r1, m0 + i, w));
            Some(Morpho { id: p.ids[i].clone(), supply_shares: v(0), borrow_shares: v(1), collateral: v(2), loan_token: address(s(0)?), collateral_token: address(s(1)?), oracle: address(s(2)?), lltv: s(4)?, price: zero(g(&r3, at_rate + 2 * k, 0)), totals: std::array::from_fn(|w| zero(t(w))), rate })
        }).collect::<Option<Vec<_>>>()
    }).flatten();
    Loans { aave, comets, morpho: if p.ids.is_empty() { None } else { morpho }, now: g(&r1, 0, 0).map_or(0, low) }
}

/// The loans of `wallet` at these places: one request, in three when a node finds that too much, and the usual rounds
/// for whatever is still missing. What stays None after that was not read (also told to missed.rs).
pub async fn read(http: &reqwest::Client, chain: i64, wallet: &str, p: &Places, block: Option<u64>) -> Loans {
    let mut l = Loans { aave: vec![None; p.pools.len()], comets: vec![None; p.comets.len()], morpho: None, now: 0 };
    if crate::onecall::on(chain) {
        match one(http, chain, wallet, p, block).await {
            Ok(x) => l = x,
            Err(crate::onecall::Fail::TooMuch) => {
                let parts = [Places { pools: p.pools.clone(), ..Default::default() }, Places { comets: p.comets.clone(), ..Default::default() }, Places { ids: p.ids.clone(), ..Default::default() }];
                let part = |q| async move { one(http, chain, wallet, q, block).await.ok() };
                let (a, c, i) = futures::join!(part(&parts[0]), part(&parts[1]), part(&parts[2]));
                l.now = [&a, &c, &i].iter().filter_map(|x| x.as_ref().map(|x| x.now)).max().unwrap_or(0);
                if let Some(a) = a { l.aave = a.aave }
                if let Some(c) = c { l.comets = c.comets }
                if let Some(i) = i { l.morpho = i.morpho }
            }
            Err(_) => {}
        }
    }
    let left = Places {
        pools: p.pools.iter().zip(&l.aave).filter(|(_, x)| x.is_none()).map(|(a, _)| a.clone()).collect(),
        comets: p.comets.iter().zip(&l.comets).filter(|(_, x)| x.is_none()).map(|(a, _)| a.clone()).collect(),
        ids: if l.morpho.is_none() { p.ids.clone() } else { vec![] },
        no_ids: false,
    };
    if left.pools.is_empty() && left.comets.is_empty() && left.ids.is_empty() {
        if p.no_ids {
            crate::missed::note(chain, "Morpho");
        }
        return l;
    }
    crate::onecall::fell_back();
    let u = usual(http, chain, wallet, &left, block, false).await;
    l.now = l.now.max(u.now);
    let (mut a, mut c) = (u.aave.into_iter(), u.comets.into_iter());
    l.aave.iter_mut().filter(|x| x.is_none()).for_each(|x| *x = a.next().flatten());
    l.comets.iter_mut().filter(|x| x.is_none()).for_each(|x| *x = c.next().flatten());
    if l.morpho.is_none() {
        l.morpho = u.morpho;
    }
    for what in not_read(p, &l) {
        crate::missed::note(chain, &what);
    }
    l
}

/// Names of the markets that gave no answer.
pub fn not_read(p: &Places, l: &Loans) -> Vec<String> {
    let mut v: Vec<String> = p.pools.iter().zip(&l.aave).filter(|(_, x)| x.is_none()).map(|(a, _)| a.0.clone()).collect();
    if l.comets.iter().any(Option::is_none) {
        v.push("Compound V3".into());
    }
    if p.no_ids || l.morpho.is_none() && !p.ids.is_empty() {
        v.push("Morpho".into());
    }
    v
}

// ---- sizes ----

pub fn f(x: U256) -> f64 {
    x.to_string().parse().unwrap_or(0.0)
}

impl Morpho {
    /// Loan tokens owed, in smallest units, with the interest up to `now`.
    pub fn owed(&self, now: u64) -> f64 {
        let secs = now.saturating_sub(low(self.totals[4])) as f64;
        let x = f(self.rate) / 1e18 * secs;
        // As Morpho counts it: three terms of the compound interest, and one virtual token to a million virtual shares.
        let total = f(self.totals[2]) * (1.0 + x + x * x / 2.0 + x * x * x / 6.0);
        if self.borrow_shares.is_zero() { 0.0 } else { f(self.borrow_shares) * (total + 1.0) / (f(self.totals[3]) + 1e6) }
    }
    /// Most loan tokens this collateral carries before it can be sold, at the given oracle price.
    pub fn line(&self, price: f64) -> f64 {
        f(self.collateral) * price / 1e36 * f(self.lltv) / 1e18
    }
}

impl Comet {
    /// Collateral, borrow line and liquidation line in the market's own unit, for the given collateral prices.
    pub fn lines(&self, prices: &[f64]) -> (f64, f64, f64) {
        self.collateral.iter().zip(prices).fold((0.0, 0.0, 0.0), |s, (c, p)| {
            let v = f(c.amount) / f(c.scale).max(1.0) * p / 1e8;
            (s.0 + v, s.1 + v * f(c.borrow_factor) / 1e18, s.2 + v * f(c.liquidate_factor) / 1e18)
        })
    }
    pub fn owed(&self, base_price: f64) -> f64 {
        f(self.debt) / 10f64.powi(self.decimals as i32) * base_price / 1e8
    }
}

/// Symbol and decimals of tokens, kept: they do not change. At most 6,000 are kept.
pub async fn names(http: &reqwest::Client, chain: i64, tokens: &[String]) -> HashMap<String, (String, u32)> {
    static KEPT: LazyLock<Mutex<HashMap<(i64, String), (String, u32)>>> = LazyLock::new(Default::default);
    let mut out: HashMap<String, (String, u32)> = HashMap::new();
    let mut ask: Vec<String> = Vec::new();
    {
        let k = KEPT.lock().unwrap();
        for t in tokens {
            match k.get(&(chain, t.clone())) {
                Some(x) => { out.insert(t.clone(), x.clone()); }
                None if !ask.contains(t) => ask.push(t.clone()),
                None => {}
            }
        }
    }
    if ask.is_empty() {
        return out;
    }
    let calls: Vec<_> = ask.iter().map(|t| (t.clone(), sel("decimals()"))).collect();
    let (sym, dec) = futures::join!(crate::poolsync::symbols(http, chain, &ask), crate::positions::mc(http, chain, &calls));
    let mut k = KEPT.lock().unwrap();
    for (t, d) in ask.into_iter().zip(dec) {
        let (Some(s), Some(d)) = (sym.get(&t), d.as_deref().and_then(|b| word(b, 0)).filter(|d| *d < U256::from(78u64))) else { continue };
        if k.len() >= 6_000 {
            k.clear();
        }
        k.insert((chain, t.clone()), (s.clone(), low(d) as u32));
        out.insert(t, (s.clone(), low(d) as u32));
    }
    out
}

/// One loan in plain numbers, whatever the protocol.
pub struct Row {
    pub protocol: String,
    pub market: Option<String>,
    pub collateral: f64,
    pub debt: f64,
    /// Percent of the collateral's value at which it can be sold, and up to which can be borrowed.
    pub threshold: f64,
    pub max_ltv: f64,
    pub health: Option<f64>,
    pub can_borrow: Option<f64>,
    pub details: Value,
}

fn amount(raw: U256, dec: u32) -> Value {
    let x = f(raw) / 10f64.powi(dec as i32);
    let d = if x == 0.0 { 0 } else { (6 - x.log10().floor() as i32).clamp(0, 18) };
    json!((x * 10f64.powi(d)).round() / 10f64.powi(d))
}
fn cents(x: f64) -> Value {
    crate::pools::num((x * 100.0).round() / 100.0)
}

impl Aave {
    fn row(&self, names: &HashMap<String, (String, u32)>) -> Option<Row> {
        let a = |i: usize| f(self.account[i]);
        if self.assets.is_empty() && a(1) == 0.0 && a(0) == 0.0 {
            return None;
        }
        let assets: Vec<Value> = self.assets.iter().map(|x| {
            let dec = x.config.as_limbs()[0] >> 48 & 0xff;
            let usd = |raw: U256| cents(f(raw) / 10f64.powi(dec as i32) * f(x.price) / 1e8);
            json!({ "symbol": names.get(&x.asset).map(|n| &n.0), "address": x.asset, "supplied": amount(x.supplied, dec as u32), "suppliedUsd": usd(x.supplied), "borrowed": amount(x.debt, dec as u32), "borrowedUsd": usd(x.debt), "usedAsCollateral": self.uses.bit(2 * x.id as usize + 1) })
        }).collect();
        let debt = a(1) / 1e8;
        Some(Row { protocol: self.name.clone(), market: None, collateral: a(0) / 1e8, debt, threshold: a(3) / 100.0, max_ltv: a(4) / 100.0, health: (debt > 0.0).then(|| a(5) / 1e18), can_borrow: Some(a(2) / 1e8), details: json!({ "assets": assets, "eMode": (self.emode > 0).then_some(self.emode) }) })
    }
}

/// Every loan and every deposit used as collateral, as plain rows, Aave type markets first. A market whose dollar price
/// is not known gives its amounts and no dollar value, so it is left out here and named in the second list.
pub async fn rows(http: &reqwest::Client, chain: i64, l: &Loans) -> (Vec<Row>, Vec<String>) {
    let mut toks: Vec<String> = l.aave.iter().flatten().flat_map(|a| a.assets.iter().map(|x| x.asset.clone())).collect();
    let morpho: Vec<&Morpho> = l.morpho.iter().flatten().filter(|m| !m.borrow_shares.is_zero() || !m.collateral.is_zero()).collect();
    toks.extend(morpho.iter().flat_map(|m| [m.loan_token.clone(), m.collateral_token.clone()]));
    let comets: Vec<&Comet> = l.comets.iter().flatten().filter(|c| !c.debt.is_zero() || !c.collateral.is_empty()).collect();
    toks.extend(comets.iter().flat_map(|c| c.collateral.iter().map(|x| x.asset.clone()).chain([c.base.clone()])));
    let ask: Vec<(i64, String)> = morpho.iter().map(|m| &m.loan_token).chain(comets.iter().map(|c| &c.base)).map(|t| (chain, t.clone())).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let (names, usd) = futures::join!(names(http, chain, &toks), async { if ask.is_empty() { HashMap::new() } else { crate::portfolio::prices(http, &ask).await } });
    let mut out: Vec<Row> = l.aave.iter().flatten().filter_map(|a| a.row(&names)).collect();
    let mut unpriced = Vec::new();
    let sym = |t: &String| names.get(t).map_or("?", |n| n.0.as_str());
    for m in morpho {
        let market = format!("{} / {}", sym(&m.collateral_token), sym(&m.loan_token));
        let (Some((_, dec)), Some(px)) = (names.get(&m.loan_token), usd.get(&(chain, m.loan_token.clone()))) else {
            unpriced.push(format!("Morpho {market}: no dollar price for the loan token"));
            continue;
        };
        if m.price.is_zero() && !m.collateral.is_zero() {
            unpriced.push(format!("Morpho {market}: its price feed gave no answer"));
            continue;
        }
        let unit = px / 10f64.powi(*dec as i32);
        let (owed, line, lltv) = (m.owed(l.now), m.line(f(m.price)), f(m.lltv) / 1e16);
        out.push(Row {
            protocol: "Morpho".into(), market: Some(market), collateral: f(m.collateral) * f(m.price) / 1e36 * unit, debt: owed * unit, threshold: lltv, max_ltv: lltv,
            health: (owed > 0.0).then(|| line / owed), can_borrow: None,
            details: json!({ "marketId": m.id, "collateral": { "symbol": sym(&m.collateral_token), "address": m.collateral_token, "amount": names.get(&m.collateral_token).map(|n| amount(m.collateral, n.1)) }, "borrowed": { "symbol": sym(&m.loan_token), "address": m.loan_token, "amount": amount(U256::from(owed as u128), *dec) } }),
        });
    }
    for c in comets {
        let prices: Vec<f64> = c.collateral.iter().map(|x| f(x.price)).collect();
        let market = format!("{} market", sym(&c.base));
        let Some(px) = usd.get(&(chain, c.base.clone())).filter(|_| prices.iter().all(|p| *p > 0.0)) else {
            unpriced.push(format!("Compound V3 {market}: a price is missing"));
            continue;
        };
        let unit = px / (f(c.base_price) / 1e8); // a market that lends ETH counts in ETH
        let ((all, can, line), owed) = (c.lines(&prices), c.owed(f(c.base_price)));
        out.push(Row {
            protocol: "Compound V3".into(), market: Some(market), collateral: all * unit, debt: owed * unit, threshold: if all > 0.0 { line / all * 100.0 } else { 0.0 }, max_ltv: if all > 0.0 { can / all * 100.0 } else { 0.0 },
            health: (owed > 0.0).then(|| line / owed), can_borrow: Some((can - owed).max(0.0) * unit),
            details: json!({ "contract": c.comet, "collateral": c.collateral.iter().map(|x| json!({ "symbol": sym(&x.asset), "address": x.asset, "amount": names.get(&x.asset).map(|n| amount(x.amount, n.1)) })).collect::<Vec<_>>(), "borrowed": { "symbol": sym(&c.base), "address": c.base, "amount": amount(c.debt, c.decimals as u32) } }),
        });
    }
    (out, unpriced)
}

/// Money lent out: a deposit of the coin a market lends, not used as collateral.
pub struct Lent {
    pub protocol: &'static str,
    pub market: String,
    /// Compound's market is itself the token the lender holds; Morpho gives none.
    pub receipt: Option<String>,
    pub token: String,
    pub symbol: String,
    pub amount: Value,
    pub usd: f64,
}

pub async fn lent(http: &reqwest::Client, chain: i64, l: &Loans) -> Vec<Lent> {
    let mut raw: Vec<(&'static str, String, Option<String>, String, f64)> = Vec::new();
    for c in l.comets.iter().flatten().filter(|c| !c.supplied.is_zero()) {
        raw.push(("Compound V3", c.comet.clone(), Some(c.comet.clone()), c.base.clone(), f(c.supplied)));
    }
    for m in l.morpho.iter().flatten().filter(|m| !m.supply_shares.is_zero()) {
        // Morpho's own way: one virtual token to a million virtual shares.
        raw.push(("Morpho", m.id.clone(), None, m.loan_token.clone(), f(m.supply_shares) * (f(m.totals[0]) + 1.0) / (f(m.totals[1]) + 1e6)));
    }
    if raw.is_empty() {
        return vec![];
    }
    let toks: Vec<String> = raw.iter().map(|r| r.3.clone()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let keys: Vec<(i64, String)> = toks.iter().map(|t| (chain, t.clone())).collect();
    let (names, usd) = futures::join!(names(http, chain, &toks), crate::portfolio::prices(http, &keys));
    raw.into_iter().filter_map(|(protocol, market, receipt, token, x)| {
        let ((symbol, dec), px) = (names.get(&token)?.clone(), usd.get(&(chain, token.clone()))?);
        let n = x / 10f64.powi(dec as i32);
        (n * px >= 0.01).then(|| Lent { protocol, market, receipt, token, symbol, amount: crate::pools::num((n * 1e8).round() / 1e8), usd: n * px })
    }).collect()
}

/// Kept 20 seconds, so a crash test right after a health check does not read again. At most 200 wallets.
pub async fn recent(http: &reqwest::Client, chain: i64, wallet: &str) -> (Places, Loans) {
    type Kept = HashMap<(i64, String), (Instant, Places, Loans)>;
    static KEPT: LazyLock<Mutex<Kept>> = LazyLock::new(Default::default);
    let key = (chain, wallet.to_lowercase());
    // Inside a bundle the chain stands as after its steps: never from here.
    let keep = !crate::rpcpool::is_after();
    if keep && let Some((_, p, l)) = KEPT.lock().unwrap().get(&key).filter(|x| x.0.elapsed() < Duration::from_secs(20)) {
        return (p.clone(), l.clone());
    }
    let p = places(http, chain).await;
    let l = read(http, chain, &key.1, &p, None).await;
    if keep && not_read(&p, &l).is_empty() {
        let mut k = KEPT.lock().unwrap();
        k.retain(|_, x| x.0.elapsed() < Duration::from_secs(20));
        if k.len() < 200 {
            k.insert(key, (Instant::now(), p.clone(), l.clone()));
        }
    }
    (p, l)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn the_program_builds_with_every_mix_of_places() {
        let a = "0x1111111111111111111111111111111111111111".to_string();
        let all = Places { pools: vec![("x".into(), a.clone()); 3], comets: vec![a.clone(); 2], ids: vec![format!("0x{}", "22".repeat(32)); 400], no_ids: false };
        let n = program(AT, &a, &all).len();
        assert!((14_000..18_000).contains(&n), "{n}");
        for p in [Places { pools: all.pools.clone(), ..Default::default() }, Places { comets: all.comets.clone(), ..Default::default() }, Places { ids: all.ids.clone(), ..Default::default() }, Places::default()] {
            program(AT, &a, &p);
        }
    }

    #[test]
    fn a_cut_answer_is_not_believed() {
        let p = Places { pools: vec![("x".into(), "0x11".into())], ..Default::default() };
        let row = |w: &[U256]| w.iter().flat_map(|x| x.to_be_bytes::<32>()).collect::<Vec<u8>>();
        let k = |k: u8| U256::from(k) << 248usize;
        let mut head = vec![k(2)];
        head.extend([0u64, 5, 4, 3, 2, 1, 9, 7, 1, 0].map(U256::from));
        let end = [k(7), U256::from(77u64)];
        let mut b = row(&head);
        assert_eq!(unpack(&b, &p), None, "no last row");
        b.extend(row(&end));
        let l = unpack(&b, &p).unwrap();
        assert_eq!((l.now, l.aave[0].as_ref().unwrap().account[1]), (77, U256::from(4u64)));
        // A call that failed inside: the market counts as not read.
        head[1] = U256::from(1u64);
        let mut b = row(&head);
        b.extend(row(&end));
        assert_eq!(unpack(&b, &p).unwrap().aave, vec![None]);
    }

    pub async fn top(http: &reqwest::Client, chain: i64) -> u64 {
        let v = crate::rpcpool::post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_blockNumber", "params": [] }), Duration::from_secs(8)).await.unwrap();
        u64::from_str_radix(v["result"].as_str().unwrap().trim_start_matches("0x"), 16).unwrap()
    }

    /// Wallets that borrowed lately, newest first: topic `t` of the event names them.
    pub async fn borrowers(http: &reqwest::Client, chain: i64, at: &str, event: &str, t: usize, top: u64, most: usize) -> Vec<String> {
        use alloy_primitives::keccak256;
        let topic = keccak256(event.as_bytes()).to_string();
        let mut out: Vec<String> = Vec::new();
        for i in 0..40 {
            let to = top - i * 900;
            let q = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getLogs", "params": [{ "address": at, "topics": [topic], "fromBlock": format!("0x{:x}", to - 899), "toBlock": format!("0x{to:x}") }] });
            let v = crate::rpcpool::post(http, chain, &q, Duration::from_secs(8)).await.unwrap_or(Value::Null);
            for l in v["result"].as_array().into_iter().flatten().rev() {
                let w = format!("0x{}", &l["topics"][t].as_str().unwrap_or(&"0".repeat(66))[26..]);
                if !out.contains(&w) && out.len() < most {
                    out.push(w);
                }
            }
            if out.len() >= most {
                break;
            }
        }
        out
    }

    pub const AAVE_EVENT: &str = "Borrow(address,address,address,uint256,uint8,uint256,uint16)";
    pub const MORPHO_EVENT: &str = "Borrow(bytes32,address,address,address,uint256,uint256)";
    pub const COMET_EVENT: &str = "Withdraw(address,address,uint256)";

    pub async fn real(http: &reqwest::Client, chain: i64, top: u64) -> Vec<String> {
        let p = pools(chain);
        let c = crate::ownrates::COMETS.iter().find(|c| c.0 == chain).unwrap().1;
        let (a, m, c) = futures::join!(borrowers(http, chain, &p[0].1, AAVE_EVENT, 2, top, 10), borrowers(http, chain, crate::morpho_blue::blue(chain).unwrap(), MORPHO_EVENT, 2, top, 6), borrowers(http, chain, c, COMET_EVENT, 1, top, 4));
        println!("{chain}: borrowers from Aave {}, Morpho {}, Compound {}", a.len(), m.len(), c.len());
        a.into_iter().chain(m).chain(c).collect()
    }

    /// One request against the usual rounds through Multicall3, at one block, for wallets that borrowed lately.
    /// cargo test loans_same_live -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "asks public nodes"]
    async fn loans_same_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::refresh(&http).await;
        crate::rpcpool::rank(&http).await;
        let one_chain = |chain: i64| { let http = http.clone(); async move {
            let block = top(&http, chain).await - 4;
            let p = places(&http, chain).await;
            println!("{chain}: {} pools, {} comets, {} Morpho markets", p.pools.len(), p.comets.len(), p.ids.len());
            let (mut same, mut other, mut none, mut t_new, mut t_old, mut found) = (0, 0, 0, vec![], vec![], [0usize; 4]);
            for w in real(&http, chain, block).await {
                let t = Instant::now();
                let new = one(&http, chain, &w, &p, Some(block)).await;
                t_new.push(t.elapsed().as_millis());
                let t = Instant::now();
                let old = usual(&http, chain, &w, &p, Some(block), true).await;
                t_old.push(t.elapsed().as_millis());
                match new {
                    Ok(n) if n == old => {
                        same += 1;
                        found[0] += n.aave.iter().flatten().filter(|a| !a.account[1].is_zero()).count();
                        found[1] += n.aave.iter().flatten().map(|a| a.assets.len()).sum::<usize>();
                        found[2] += n.morpho.iter().flatten().filter(|m| !m.borrow_shares.is_zero()).count();
                        found[3] += n.comets.iter().flatten().filter(|m| !m.debt.is_zero()).count();
                        assert!(not_read(&p, &n).is_empty(), "{:?}", not_read(&p, &n));
                    }
                    Ok(n) => {
                        other += 1;
                        println!("{chain} {w} differs: not read new {:?} old {:?}; aave same {} comets same {} morpho same {} time {} {}", not_read(&p, &n), not_read(&p, &old), n.aave == old.aave, n.comets == old.comets, n.morpho == old.morpho, n.now, old.now);
                    }
                    Err(e) => { none += 1; println!("{chain} {w}: {e:?}"); }
                }
            }
            t_new.sort();
            t_old.sort();
            println!("{chain}: same {same}, different {other}, not run {none}; one request {} ms, usual {} ms (middle); Aave loans {}, assets {}, Morpho loans {}, Compound loans {}", t_new[t_new.len() / 2], t_old[t_old.len() / 2], found[0], found[1], found[2], found[3]);
            other
        }};
        let r = futures::future::join_all([8453, 1, 42161].map(one_chain)).await;
        assert_eq!(r.iter().sum::<i32>(), 0);
    }

    /// How much gas each part of the program takes: nodes allow very different amounts.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "asks public nodes"]
    async fn loans_gas_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        for (chain, node, w) in [(1, "https://ethereum-rpc.publicnode.com", "0x35bf2338a38f9cbd1b0222087274f88da0c1a46e"), (8453, "https://base-rpc.publicnode.com", "0x35bf2338a38f9cbd1b0222087274f88da0c1a46e"), (42161, "https://arb1.arbitrum.io/rpc", "0x35bf2338a38f9cbd1b0222087274f88da0c1a46e")] {
            let p = places(&http, chain).await;
            for (name, q) in [("all", p.clone()), ("pools", Places { pools: p.pools.clone(), ..Default::default() }), ("comets", Places { comets: p.comets.clone(), ..Default::default() }), ("Morpho", Places { ids: p.ids.clone(), ..Default::default() })] {
                let code = program(crate::morpho_blue::blue(chain).unwrap(), w, &q);
                let over = json!({ AT: { "code": format!("0x{}", code.iter().map(|x| format!("{x:02x}")).collect::<String>()) } });
                let (mut lo, mut hi) = (1u64, 400u64);
                let mut why = String::new();
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    let v: Value = http.post(node).json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_call", "params": [{ "to": AT, "data": "0x", "gas": format!("0x{:x}", mid * 1_000_000) }, "latest", over] })).send().await.unwrap().json().await.unwrap();
                    let b = crate::launchpads::unhex(v["result"].as_str().unwrap_or("0x"));
                    if unpack(&b, &q).is_some() { hi = mid } else { lo = mid + 1; why = v["error"].to_string() }
                }
                println!("{chain} {name}: {hi}M gas ({why})");
            }
        }
    }
}
