//! BTB's own lending, savings and staking rates, read from the contracts on public nodes and from each protocol's own
//! free API. It replaced DefiLlama's yields feed, whose free endpoints are closing; nothing here needs a key.
//!
//! Every protocol is one source. A source that fails keeps its last good answer for a day, so one protocol being down
//! never empties the others. Rows keep the field names the old feed had (project, chain, symbol, poolMeta, apy, apyBase,
//! apyReward, apyMean30d, tvlUsd, underlyingTokens), so the tools that read them answer as before.
//!
//! tvlUsd is what is deposited and not lent out, as it always was in lending_rates.

use crate::poolsync::{hexb, sel, symbols, u256_f, word_addr, word_u};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

/// What one protocol answered: rows to lend or stake in, and markets to borrow in (each with its assets).
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Out {
    pub rows: Vec<Value>,
    pub markets: Vec<Value>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
struct Kept {
    at: i64,
    out: Out,
}
type Read = anyhow::Result<Out>;

const KEEP_SECS: i64 = 24 * 3600;
const YEAR: f64 = 31_536_000.0;

/// Chain names as the lending tools have always answered them.
fn chain(id: i64) -> String {
    match id {
        -2 => "Sui", -1 => "Solana", 1 => "Ethereum", 10 => "OP Mainnet", 56 => "BSC", 100 => "Gnosis", 130 => "Unichain", 137 => "Polygon", 143 => "Monad",
        146 => "Sonic", 196 => "Xlayer", 324 => "ZKsync Era", 988 => "Stable", 999 => "Hyperliquid L1", 1088 => "Metis", 1868 => "Soneium",
        4217 => "Tempo", 4326 => "MegaETH", 4663 => "Robinhood Chain", 5000 => "Mantle", 5042 => "Arc", 8453 => "Base", 9745 => "Plasma",
        42161 => "Arbitrum", 42220 => "Celo", 43114 => "Avalanche", 57073 => "Ink", 59144 => "Linea", 534352 => "Scroll", 747474 => "Katana",
        _ => return crate::portfolio::chain_label(id),
    }
    .to_string()
}

struct Row<'a> {
    project: &'a str,
    chain: i64,
    /// Unique inside the project and chain; part of the row's id.
    key: String,
    symbol: &'a str,
    meta: Option<String>,
    tvl: f64,
    base: f64,
    reward: f64,
    underlying: &'a str,
    /// The contract a deposit goes into, when it is one contract.
    address: Option<String>,
    /// A contract read that only grows with interest: (contract, calldata, word). Its growth is the past average rate.
    probe: Option<(String, Vec<u8>, usize)>,
}

fn row(r: Row) -> Option<Value> {
    // Wrong decimals or a dead oracle show up as absurd numbers: such a row is left out, never shown.
    if !(0.0..1e11).contains(&r.tvl) || !(-1.0..300.0).contains(&r.base) || !(0.0..1000.0).contains(&r.reward) {
        return None;
    }
    Some(json!({
        "pool": format!("{}:{}:{}", r.project, r.chain, r.key.to_lowercase()), "project": r.project, "chain": chain(r.chain), "chainId": r.chain,
        "symbol": r.symbol, "poolMeta": r.meta, "tvlUsd": r.tvl, "apy": r.base + r.reward, "apyBase": r.base, "apyReward": r.reward,
        "underlyingTokens": [r.underlying], "stablecoin": crate::pools::is_usd_stable(r.symbol), "exposure": "single", "address": r.address,
        "probe": r.probe.map(|(to, data, w)| json!([to, format!("0x{}", hex(&data)), w])),
    }))
}

struct Asset<'a> {
    symbol: &'a str,
    address: &'a str,
    ltv: f64,
    /// The loan's share of this collateral at which it is sold off (0.83), where the protocol says it.
    liq: Option<f64>,
    borrowable: bool,
    borrow_apy: f64,
    borrow_reward: f64,
    available: f64,
    supplied: f64,
}
fn asset(a: Asset) -> Value {
    json!({ "symbol": a.symbol, "address": a.address, "ltv": a.ltv, "liqLtv": a.liq.filter(|x| a.ltv > 0.0 && (a.ltv..=1.0).contains(x)), "borrowable": a.borrowable, "borrowApy": a.borrow_apy, "borrowReward": a.borrow_reward, "availableUsd": a.available, "suppliedUsd": a.supplied })
}
fn market(project: &str, chain_id: i64, name: Option<&str>, assets: Vec<Value>) -> Value {
    json!({ "project": project, "chain": chain(chain_id), "chainId": chain_id, "market": name, "assets": assets })
}

// ---- small helpers ----

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
/// A number that an API may send as text.
fn n(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0.0)
}
fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}
fn with_addr(sig: &str, a: &str) -> Vec<u8> {
    let mut d = sel(sig);
    d.extend([0u8; 12]);
    d.extend(hexb(a));
    d
}
pub(crate) fn with_num(sig: &str, x: u128) -> Vec<u8> {
    let mut d = sel(sig);
    d.extend([0u8; 16]);
    d.extend(x.to_be_bytes());
    d
}
const ONE: u128 = 1_000_000_000_000_000_000;

pub(crate) type Answers = Vec<Option<Vec<u8>>>;
async fn mc(http: &reqwest::Client, chain: i64, calls: &[(String, Vec<u8>)]) -> Answers {
    if calls.is_empty() { vec![] } else { crate::positions::mc(http, chain, calls).await }
}
pub(crate) fn at(r: &Answers, i: usize, w: usize) -> Option<f64> {
    r.get(i)?.as_ref().filter(|b| b.len() >= (w + 1) * 32).map(|b| u256_f(b, w))
}
fn addr_at(r: &Answers, i: usize) -> Option<String> {
    r.get(i)?.as_ref().filter(|b| b.len() >= 32).map(|b| word_addr(b, 0))
}
fn apy_from_second(rate: f64) -> f64 {
    ((rate * YEAR).exp() - 1.0) * 100.0
}

async fn get(http: &reqwest::Client, url: &str) -> anyhow::Result<Value> {
    let r = http.get(url).timeout(Duration::from_secs(25)).send().await?;
    anyhow::ensure!(r.status().is_success(), "{url}: HTTP {}", r.status());
    Ok(r.json().await?)
}
async fn gql(http: &reqwest::Client, url: &str, query: &str) -> anyhow::Result<Value> {
    let r = http.post(url).json(&json!({ "query": query })).timeout(Duration::from_secs(30)).send().await?;
    anyhow::ensure!(r.status().is_success(), "{url}: HTTP {}", r.status());
    let v: Value = r.json().await?;
    anyhow::ensure!(!v["data"].is_null(), "{url}: {}", v["errors"][0]["message"]);
    Ok(v["data"].clone())
}

// ---- Aave V3 and V4: Aave's own API ----

/// What can still be borrowed: what lies there, or what is left under the cap. A cap of 0 is no cap.
fn under_cap(free: f64, lent: f64, cap: f64) -> f64 {
    if cap > 0.0 { free.min(cap - lent).max(0.0) } else { free }
}

async fn aave_v3(http: &reqwest::Client) -> Read {
    const URL: &str = "https://api.v3.aave.com/graphql";
    let ids: Vec<i64> = gql(http, URL, "{ chains { chainId } }").await?["chains"].as_array().into_iter().flatten().filter_map(|c| c["chainId"].as_i64()).filter(|c| *c != 84532).collect();
    let q = format!("{{ markets(request: {{ chainIds: {ids:?} }}) {{ name address chain {{ chainId }} reserves {{ underlyingToken {{ address symbol }} isFrozen isPaused size {{ usd }} supplyInfo {{ apy {{ value }} maxLTV {{ value }} liquidationThreshold {{ value }} supplyCapReached }} borrowInfo {{ apy {{ value }} borrowCap {{ usd }} total {{ usd }} availableLiquidity {{ usd }} borrowingState }} incentives {{ __typename ... on AaveSupplyIncentive {{ s: extraSupplyApr {{ value }} }} ... on MeritSupplyIncentive {{ s: extraSupplyApr {{ value }} }} ... on MerklSupplyIncentive {{ s: extraSupplyApr {{ value }} }} ... on AaveBorrowIncentive {{ b: borrowAprDiscount {{ value }} }} ... on MeritBorrowIncentive {{ b: borrowAprDiscount {{ value }} }} ... on MerklBorrowIncentive {{ b: borrowAprDiscount {{ value }} }} }} }} }} }}");
    let d = gql(http, URL, &q).await?;
    let mut out = Out::default();
    for m in d["markets"].as_array().into_iter().flatten() {
        let (cid, pool) = (m["chain"]["chainId"].as_i64().unwrap_or(0), s(&m["address"]));
        // "AaveV3EthereumLido" is Aave's Lido market on Ethereum; the main market has no name of its own.
        let special = ["EtherFi", "Horizon", "Lido"].into_iter().find(|x| s(&m["name"]).ends_with(x));
        let mut assets = Vec::new();
        for r in m["reserves"].as_array().into_iter().flatten() {
            if r["isPaused"] == true || r["isFrozen"] == true {
                continue;
            }
            let (sym, addr) = (s(&r["underlyingToken"]["symbol"]), s(&r["underlyingToken"]["address"]));
            let (size, lent) = (n(&r["size"]["usd"]), n(&r["borrowInfo"]["total"]["usd"]));
            let extra = |k: &str| r["incentives"].as_array().into_iter().flatten().map(|i| n(&i[k]["value"])).sum::<f64>() * 100.0;
            out.rows.extend(row(Row {
                project: "aave-v3", chain: cid, key: format!("{pool}:{addr}"), symbol: sym, meta: special.map(String::from), tvl: (size - lent).max(0.0),
                base: n(&r["supplyInfo"]["apy"]["value"]) * 100.0, reward: extra("s"), underlying: addr, address: None,
                probe: Some((pool.into(), with_addr("getReserveNormalizedIncome(address)", addr), 0)),
            }));
            // Aave lends up to a cap for each coin, often far less than what lies there.
            let cap = n(&r["borrowInfo"]["borrowCap"]["usd"]);
            let free = n(&r["borrowInfo"]["availableLiquidity"]["usd"]);
            let mut a = asset(Asset {
                symbol: sym, address: addr, ltv: n(&r["supplyInfo"]["maxLTV"]["value"]), liq: Some(n(&r["supplyInfo"]["liquidationThreshold"]["value"])), borrowable: r["borrowInfo"]["borrowingState"] == "ENABLED",
                borrow_apy: n(&r["borrowInfo"]["apy"]["value"]) * 100.0, borrow_reward: extra("b"), available: under_cap(free, lent, cap), supplied: size,
            });
            // No more of this coin is taken in: it cannot become new collateral.
            a["full"] = json!(r["supplyInfo"]["supplyCapReached"] == true);
            assets.push(a);
        }
        out.markets.push(market("aave-v3", cid, special, assets));
    }
    // Aave's own savings vault for GHO.
    if let Ok(d) = gql(http, URL, "{ sghoVault(request: { chainId: 1 }) { totalAssets { usd } targetRate { value } paused } }").await && d["sghoVault"]["paused"] == false {
        let v = &d["sghoVault"];
        out.rows.extend(row(Row { project: "aave-v3", chain: 1, key: "sgho".into(), symbol: "SGHO", meta: None, tvl: n(&v["totalAssets"]["usd"]), base: n(&v["targetRate"]["value"]) * 100.0, reward: 0.0, underlying: "0x40D16FC0246aD3160Ccc09B8D0D3A2cD28aE6C2f", address: None, probe: None }));
    }
    Ok(out)
}

/// Aave V4 rewards that run now and that everyone gets for supplying ("s") or borrowing ("b") alone, in percent.
/// One with a further condition (a health factor, a date, a second coin) is left out: most people would not get it.
fn v4_reward(rewards: &Value, side: &str, now: &str) -> f64 {
    let open = |r: &&Value| {
        let c = r["criteria"].as_array().map_or(&[][..], |c| c);
        c.len() == 1 && !s(&c[0]["text"]).trim_end_matches('.').contains(". ") && s(&r["startDate"]) <= now && now < s(&r["endDate"])
    };
    rewards.as_array().into_iter().flatten().filter(open).map(|r| n(&r[side]["normalized"])).sum()
}

async fn aave_v4(http: &reqwest::Client) -> Read {
    const URL: &str = "https://api.aave.com/graphql";
    let ids: Vec<i64> = gql(http, URL, "{ chains(request: { query: { filter: ALL } }) { chainId } }").await.ok().map(|d| d["chains"].as_array().into_iter().flatten().filter_map(|c| c["chainId"].as_i64()).collect::<Vec<_>>()).filter(|v| !v.is_empty()).unwrap_or_else(|| vec![1, 8453, 43114, 5042]);
    let d = gql(http, URL, &format!("{{ reserves(request: {{ query: {{ chainIds: {ids:?} }} }}) {{ chain {{ chainId }} canBorrow canSupply canUseAsCollateral spoke {{ name address }} asset {{ hub {{ address }} underlying {{ address info {{ symbol }} }} }} settings {{ collateralFactor {{ normalized }} }} status {{ frozen paused }} summary {{ supplied {{ exchange {{ value }} }} borrowed {{ exchange {{ value }} }} borrowable {{ exchange {{ value }} }} supplyApy {{ normalized }} borrowApy {{ normalized }} rewards {{ __typename ... on MerklSupplyReward {{ startDate endDate s: extraApy {{ normalized }} criteria {{ ... on MerklGenericCriteria {{ text }} }} }} ... on MerklBorrowReward {{ startDate endDate b: discountApy {{ normalized }} criteria {{ ... on MerklGenericCriteria {{ text }} }} }} }} }} }} }}")).await?;
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let mut out = Out::default();
    let mut spokes: indexmap::IndexMap<(i64, String, String), Vec<Value>> = indexmap::IndexMap::new();
    let mut times: HashMap<(&str, &str), usize> = HashMap::new();
    for r in d["reserves"].as_array().into_iter().flatten() {
        *times.entry((s(&r["spoke"]["address"]), s(&r["asset"]["underlying"]["address"]))).or_default() += 1;
    }
    for r in d["reserves"].as_array().into_iter().flatten() {
        if r["status"]["paused"] == true || r["status"]["frozen"] == true {
            continue;
        }
        let cid = r["chain"]["chainId"].as_i64().unwrap_or(0);
        let (sym, addr) = (s(&r["asset"]["underlying"]["info"]["symbol"]), s(&r["asset"]["underlying"]["address"]));
        let (name, spoke, m) = (s(&r["spoke"]["name"]), s(&r["spoke"]["address"]), &r["summary"]);
        let (size, lent) = (n(&m["supplied"]["exchange"]["value"]), n(&m["borrowed"]["exchange"]["value"]));
        if r["canSupply"] == true {
            out.rows.extend(row(Row {
                project: "aave-v4", chain: cid, key: crate::aavev4::market_key(spoke, addr, s(&r["asset"]["hub"]["address"]), times[&(spoke, addr)] > 1), symbol: sym, meta: Some(name.into()), tvl: (size - lent).max(0.0),
                base: n(&m["supplyApy"]["normalized"]), reward: v4_reward(&m["rewards"], "s", &now), underlying: addr, address: None, probe: None,
            }));
        }
        let mut a = asset(Asset {
            symbol: sym, address: addr, ltv: if r["canUseAsCollateral"] == true { n(&r["settings"]["collateralFactor"]["normalized"]) / 100.0 } else { 0.0 },
            // One number is both: the most that can be borrowed and the line at which it is sold off.
            liq: Some(n(&r["settings"]["collateralFactor"]["normalized"]) / 100.0),
            borrowable: r["canBorrow"] == true, borrow_apy: n(&m["borrowApy"]["normalized"]), borrow_reward: v4_reward(&m["rewards"], "b", &now),
            available: n(&m["borrowable"]["exchange"]["value"]), supplied: size,
        });
        a["hub"] = r["asset"]["hub"]["address"].clone();
        spokes.entry((cid, spoke.into(), name.into())).or_default().push(a);
    }
    out.markets = spokes.into_iter().map(|((c, spoke, name), a)| { let mut m = market("aave-v4", c, Some(&name), a); m["id"] = json!(spoke); m }).collect();
    Ok(out)
}

// ---- copies of Aave V3, read from their contracts: SparkLend and HyperLend ----

/// `prices` is the pool of another market on the chain whose prices size this one first: HypurrFi's own feed was 10% behind
/// the market on 2026-12-24.
async fn aave_copy(http: &reqwest::Client, project: &str, cid: i64, pool: &str, prices: Option<&str>) -> Read {
    let p = pool.to_string();
    let r = mc(http, cid, &[(p.clone(), sel("getReservesList()")), (p.clone(), sel("ADDRESSES_PROVIDER()"))]).await;
    let list = r.first().cloned().flatten().ok_or_else(|| anyhow::anyhow!("{project}: no reserves list"))?;
    let assets: Vec<String> = (0..word_u(&list, 1) as usize).map(|i| word_addr(&list, 2 + i)).collect();
    let provider = addr_at(&r, 1).ok_or_else(|| anyhow::anyhow!("{project}: no provider"))?;
    let oracle = addr_at(&mc(http, cid, &[(provider, sel("getPriceOracle()"))]).await, 0).ok_or_else(|| anyhow::anyhow!("{project}: no oracle"))?;
    let calls: Vec<_> = assets.iter().flat_map(|a| [(p.clone(), with_addr("getReserveData(address)", a)), (oracle.clone(), with_addr("getAssetPrice(address)", a)), (a.clone(), sel("decimals()"))]).collect();
    let other = async {
        let o = match prices { Some(p) => aave_oracle(http, cid, p).await, None => None };
        match o { Some(o) => mc(http, cid, &assets.iter().map(|a| (o.clone(), with_addr("getAssetPrice(address)", a))).collect::<Vec<_>>()).await, None => vec![] }
    };
    let (d, sym, other) = futures::join!(mc(http, cid, &calls), symbols(http, cid, &assets), other);
    // ReserveData: 0 configuration, 2 supply rate, 4 borrow rate, 8 aToken, 10 variable debt token.
    let tokens: Vec<_> = (0..assets.len()).flat_map(|i| { let b = d[i * 3].clone().unwrap_or_default(); [(word_addr(&b, 8), sel("totalSupply()")), (word_addr(&b, 10), sel("totalSupply()"))] }).collect();
    let t = mc(http, cid, &tokens).await;
    let mut out = Out::default();
    let mut list = Vec::new();
    for (i, a) in assets.iter().enumerate() {
        let (Some(b), Some(price), Some(dec)) = (d[i * 3].as_ref().filter(|b| b.len() >= 11 * 32), at(&d, i * 3 + 1, 0), at(&d, i * 3 + 2, 0)) else { continue };
        let (Some(size), Some(lent)) = (at(&t, i * 2, 0), at(&t, i * 2 + 1, 0)) else { continue };
        let cfg = word_u(b, 0);
        let bit = |k: u32| (cfg >> k) & 1 == 1;
        if !bit(56) || bit(57) || bit(60) {
            continue; // not active, frozen or paused
        }
        let price = at(&other, i, 0).filter(|p| *p > 0.0).unwrap_or(price);
        let usd = price / 1e8 / 10f64.powi(dec as i32);
        let name = sym.get(a).map(String::as_str).unwrap_or("?");
        out.rows.extend(row(Row {
            project, chain: cid, key: a.clone(), symbol: name, meta: None, tvl: ((size - lent) * usd).max(0.0), base: apy_from_second(u256_f(b, 2) / 1e27 / YEAR), reward: 0.0,
            underlying: a, address: None, probe: Some((p.clone(), with_addr("getReserveNormalizedIncome(address)", a), 0)),
        }));
        list.push(asset(Asset { symbol: name, address: a, ltv: (cfg & 0xffff) as f64 / 10_000.0, liq: Some(((cfg >> 16) & 0xffff) as f64 / 10_000.0), borrowable: bit(58), borrow_apy: apy_from_second(u256_f(b, 4) / 1e27 / YEAR), borrow_reward: 0.0, available: under_cap(((size - lent) * usd).max(0.0), lent * usd, borrow_cap(b) * price / 1e8), supplied: size * usd }));
    }
    anyhow::ensure!(!out.rows.is_empty(), "{project}: no reserve could be read");
    out.markets.push(market(project, cid, None, list));
    Ok(out)
}

/// The most a reserve lends in whole coins, from Aave's packed settings (bits 80 to 115). 0 is no cap.
fn borrow_cap(reserve: &[u8]) -> f64 {
    let low = reserve.get(16..32).map_or(0, |x| u128::from_be_bytes(x.try_into().unwrap()));
    ((low >> 80) & 0xf_ffff_ffff) as f64
}

async fn aave_oracle(http: &reqwest::Client, cid: i64, pool: &str) -> Option<String> {
    let provider = addr_at(&mc(http, cid, &[(pool.to_string(), sel("ADDRESSES_PROVIDER()"))]).await, 0)?;
    addr_at(&mc(http, cid, &[(provider, sel("getPriceOracle()"))]).await, 0)
}

// ---- HyperEVM: Felix, the HYPE staking tokens and Liminal, from their contracts ----

const HYPERLEND_POOL: &str = "0x00A89d7a5A02160f20150EbEA7a2b5E4879A1A8b";
const WHYPE: &str = "0x5555555555555555555555555555555555555555";
const KHYPE: &str = "0xfD739d4e423301CE9385c1fb8850539D657C296D";
const FEUSD: &str = "0x02c6a2fa58cc01a18b8d9e00ea48d65e4df26c70";

/// Felix's own dollar feUSD (a Liquity V2 copy): one market per collateral. Borrowers set their own rate, so the rate here
/// is what they pay on average, and feUSD is minted when it is borrowed: no pool can run empty. Three quarters of the
/// interest goes to the collateral's stability pool, which is the way to earn on feUSD. Felix's other markets are Morpho
/// markets and come with Morpho.
async fn felix(http: &reqwest::Client) -> Read {
    let registry = "0x9De1e57049c475736289Cb006212F3E1DCe4711B".to_string();
    let n = at(&mc(http, 999, &[(registry.clone(), sel("totalCollaterals()"))]).await, 0, 0).ok_or_else(|| anyhow::anyhow!("felix: no registry"))? as usize;
    anyhow::ensure!((1..=20).contains(&n), "felix: {n} collaterals");
    let r = mc(http, 999, &(0..n).map(|i| (registry.clone(), with_num("getTroveManager(uint256)", i as u128))).collect::<Vec<_>>()).await;
    let managers: Vec<String> = (0..n).filter_map(|i| addr_at(&r, i)).collect();
    let r = mc(http, 999, &managers.iter().flat_map(|m| ["activePool()", "stabilityPool()", "borrowerOperations()"].map(|f| (m.clone(), sel(f)))).collect::<Vec<_>>()).await;
    let parts: Vec<(String, String, String)> = (0..managers.len()).filter_map(|i| Some((addr_at(&r, i * 3)?, addr_at(&r, i * 3 + 1)?, addr_at(&r, i * 3 + 2)?))).collect();
    let mut avg = sel("getNewApproxAvgInterestRateFromTroveChange((uint256,uint256,uint256,uint256,uint256,uint256,uint256,uint256,uint256,uint256,uint256,uint256))");
    avg.extend([0u8; 12 * 32]);
    let calls: Vec<_> = parts
        .iter()
        .flat_map(|(active, stable, ops)| [(active.clone(), sel("collToken()")), (active.clone(), sel("getfeUSDDebt()")), (active.clone(), sel("getCollBalance()")), (active.clone(), avg.clone()), (stable.clone(), sel("getTotalfeUSDDeposits()")), (ops.clone(), sel("MCR()")), (ops.clone(), sel("hasBeenShutDown()"))])
        .collect();
    let (d, oracle) = futures::join!(mc(http, 999, &calls), aave_oracle(http, 999, HYPERLEND_POOL));
    let oracle = oracle.ok_or_else(|| anyhow::anyhow!("felix: no prices"))?;
    let coins: Vec<String> = (0..parts.len()).map(|i| addr_at(&d, i * 7).unwrap_or_default()).collect();
    let sym = symbols(http, 999, &coins).await;
    // feUBTC is Felix's own 18 decimal wrapper of UBTC: same price.
    let priced = |c: &String| if sym.get(c).is_some_and(|s| s == "feUBTC") { "0x9FDBdA0A5e284c32744D2f17Ee5c74B284993463".to_string() } else { c.clone() };
    let p = mc(http, 999, &coins.iter().flat_map(|c| [(oracle.clone(), with_addr("getAssetPrice(address)", &priced(c))), (c.clone(), sel("decimals()"))]).collect::<Vec<_>>()).await;
    let mut out = Out::default();
    for (i, coin) in coins.iter().enumerate() {
        let w = |k: usize| at(&d, i * 7 + k, 0);
        let (Some(debt), Some(coll), Some(rate), Some(pool), Some(mcr), Some(shut), Some(price), Some(dec)) = (w(1), w(2), w(3), w(4), w(5), w(6), at(&p, i * 2, 0), at(&p, i * 2 + 1, 0)) else { continue };
        if shut != 0.0 || mcr < 1e18 {
            continue;
        }
        let (debt, pool, rate, name) = (debt / 1e18, pool / 1e18, rate / 1e16, sym.get(coin).map(String::as_str).unwrap_or("?"));
        out.rows.extend(row(Row { project: "felix-cdp", chain: 999, key: parts[i].1.clone(), symbol: "feUSD", meta: Some(format!("Stability pool ({name})")), tvl: pool, base: if pool > 0.0 { rate * 0.75 * debt / pool } else { 0.0 }, reward: 0.0, underlying: FEUSD, address: Some(parts[i].1.clone()), probe: None }));
        let coll = asset(Asset { symbol: name, address: coin, ltv: 1e18 / mcr, liq: Some(1e18 / mcr), borrowable: false, borrow_apy: 0.0, borrow_reward: 0.0, available: 0.0, supplied: coll / 10f64.powi(dec as i32) * price / 1e8 });
        let mut usd = asset(Asset { symbol: "feUSD", address: FEUSD, ltv: 0.0, liq: None, borrowable: true, borrow_apy: rate, borrow_reward: 0.0, available: 0.0, supplied: 0.0 });
        usd["minted"] = json!(true);
        out.markets.push(market("felix-cdp", 999, Some(&format!("{name} collateral")), vec![coll, usd]));
    }
    anyhow::ensure!(!out.markets.is_empty(), "felix: no market could be read");
    Ok(out)
}

/// Free HyperEVM nodes that keep old state. Others answer an old block with today's numbers.
const HYPE_ARCHIVE: &[&str] = &["https://rpc.hyperlend.finance", "https://hyperliquid.drpc.org", "https://rpc.purroofgroup.com"];

/// The same calls some days ago from the first of `nodes` that really has that block, and how many seconds ago it was.
async fn past_from(http: &reqwest::Client, nodes: &[&str], days: f64, calls: &[(String, Vec<u8>)]) -> anyhow::Result<(Answers, f64)> {
    let ask = |url: String, method: &'static str, params: Value| async move {
        let r = http.post(url).json(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })).timeout(Duration::from_secs(12)).send().await.ok()?;
        r.json::<Value>().await.ok().map(|v| v["result"].clone()).filter(|v| !v.is_null())
    };
    let num = |v: &Value| u64::from_str_radix(s(v).trim_start_matches("0x"), 16).ok();
    for url in nodes {
        let block = |tag: String| async move { let b = ask(url.to_string(), "eth_getBlockByNumber", json!([tag, false])).await?; Some((num(&b["number"])?, num(&b["timestamp"])?)) };
        let Some((top, t1)) = block("latest".into()).await else { continue };
        let Some((b0, t0)) = block(format!("0x{:x}", top.saturating_sub(20_000))).await else { continue };
        let per = (t1.saturating_sub(t0)) as f64 / (top - b0).max(1) as f64;
        let tag = format!("0x{:x}", top.saturating_sub((days * 86400.0 / per.max(0.01)) as u64));
        let mut all = vec![(MULTICALL3.to_string(), sel("getCurrentBlockTimestamp()"))];
        all.extend_from_slice(calls);
        let mut asks = Vec::new();
        for (to, data) in &all {
            asks.push(ask(url.to_string(), "eth_call", json!([{ "to": to, "data": format!("0x{}", hex(data)) }, tag])));
        }
        let mut r: Answers = futures::future::join_all(asks).await.into_iter().map(|v| v.as_ref().and_then(Value::as_str).map(hexb)).collect();
        let secs = t1 as f64 - at(&r, 0, 0).unwrap_or(0.0);
        if (0.5..2.0).contains(&(secs / (days * 86400.0))) && r.iter().all(|x| x.is_some()) {
            r.remove(0);
            return Ok((r, secs));
        }
    }
    anyhow::bail!("no node with history")
}

/// (name, share token, net asset value contract). Liminal's tokens run funding and lending strategies on
/// Hyperliquid; the value of one is the net asset value over the supply.
const LIMINAL: &[(&str, &str, &str)] = &[
    ("limUSD", "0x1822bd335489d84abdd0779a7dCAeDa0625e83c8", "0x47f8d4847f528C18Ea5A6dcb9E0940F6b2977CA7"),
    ("xLEND", "0x95f6d66c09A22e6F2bB693306b3ed69663066cbB", "0xdbB4da0f1548F6237DF6960532563804A901C2AE"),
    ("xHYPE", "0xac962fa04bf91b7fd0dc0c5c32414e0ce3c51e03", "0xbF97a22B1229B3FfbA65003C01df8bA9e7bfF042"),
    ("xBTC", "0x97df58CE4489896F4eC7D16B59B64aD0a56243a8", "0x2A6448fc3A0FAde5811bb0087836a090EaA34715"),
];

/// kHYPE, stHYPE and Liminal: how much one token grew over 7 days, and over 30.
async fn hype_growth(http: &reqwest::Client) -> Read {
    const STHYPE: &str = "0xfFaa4a3D97fE9107Cef8a3F48c069F577Ff76cC1";
    let mut calls: Vec<(String, Vec<u8>)> = vec![
        ("0x9209648Ec9D448EF57116B73A2f081835643dc7A".into(), with_num("kHYPEToHYPE(uint256)", ONE)),
        (KHYPE.into(), sel("totalSupply()")),
        (STHYPE.into(), sel("balancePerShare()")),
        (STHYPE.into(), sel("totalSupply()")),
    ];
    calls.extend(LIMINAL.iter().flat_map(|l| [(l.2.to_string(), sel("getNAV()")), (l.1.to_string(), sel("totalSupply()"))]));
    let (now, week, month, oracle) = futures::join!(mc(http, 999, &calls), past_from(http, HYPE_ARCHIVE, 7.0, &calls), past_from(http, HYPE_ARCHIVE, 30.0, &calls), aave_oracle(http, 999, HYPERLEND_POOL));
    let oracle = oracle.ok_or_else(|| anyhow::anyhow!("no HYPE price"))?;
    let hype = at(&mc(http, 999, &[(oracle, with_addr("getAssetPrice(address)", WHYPE))]).await, 0, 0).filter(|p| *p > 0.0).ok_or_else(|| anyhow::anyhow!("no HYPE price"))? / 1e8;
    let (week, week_secs) = week?;
    let growth = |f: &dyn Fn(&Answers) -> Option<f64>, old: &Answers, secs: f64| Some(grown(f(&now)? / f(old).filter(|x| *x > 0.0)?, secs));
    let mut out = Out::default();
    let mut add = |project: &str, symbol: &str, token: &str, meta: Option<String>, usd: f64, supply: f64, worth: f64, underlying: &str, rate: &dyn Fn(&Answers) -> Option<f64>| {
        let Some(apy) = growth(rate, &week, week_secs) else { return };
        let Some(mut r) = row(Row { project, chain: 999, key: token.into(), symbol, meta, tvl: usd, base: apy, reward: 0.0, underlying, address: Some(token.into()), probe: None }) else { return };
        if let Ok((old, secs)) = &month {
            r["apyMean30d"] = json!(growth(rate, old, *secs));
        }
        r["supply"] = json!(supply);
        r["worth"] = json!(worth);
        out.rows.push(r);
    };
    if let (Some(rate), Some(supply)) = (at(&now, 0, 0), at(&now, 1, 0)) {
        let (rate, supply) = (rate / 1e18, supply / 1e18);
        add("kinetiq-khype", "KHYPE", KHYPE, None, supply * rate * hype, supply, rate, WHYPE, &|r| at(r, 0, 0));
    }
    if let Some(supply) = at(&now, 3, 0) {
        // One stHYPE stays one HYPE; the balance grows instead.
        add("staked-hype", "STHYPE", STHYPE, None, supply / 1e18 * hype, supply / 1e18, 1.0, WHYPE, &|r| at(r, 2, 0));
    }
    for (i, l) in LIMINAL.iter().enumerate() {
        let (a, b) = (4 + i * 2, 5 + i * 2);
        let (Some(nav), Some(supply)) = (at(&now, a, 0), at(&now, b, 0).filter(|x| *x > 0.0)) else { continue };
        add("liminal", "USDC", l.1, Some(l.0.into()), nav / 1e18, supply / 1e18, nav / supply, "0xb88339cb7199b77e23db6e890353e22632ba630f", &move |r| Some(at(r, a, 0)? / at(r, b, 0).filter(|x| *x > 0.0)?));
    }
    anyhow::ensure!(!out.rows.is_empty(), "no growth rate could be read");
    Ok(out)
}

// ---- Compound V3, from its contracts (addresses: compound-finance/comet deployments) ----

pub(crate) const COMETS: &[(i64, &str)] = &[
    (1, "0xc3d688B66703497DAA19211EEdff47f25384cdc3"), (1, "0x5D409e56D886231aDAf00c8775665AD0f9897b56"), (1, "0x3Afdc9BCA9213A35503b077a6072F3D0d5AB0840"),
    (1, "0xe85Dc543813B8c2CFEaAc371517b925a166a9293"), (1, "0xA17581A9E3356d9A858b789D68B4d866e593aE94"), (1, "0x3D0bb1ccaB520A66e607822fC55BC921738fAFE3"),
    (8453, "0xb125E6687d4313864e53df431d5425969c15Eb2F"), (8453, "0x9c4ec768c28520B50860ea7a15bd7213a9fF58bf"), (8453, "0x46e6b214b524310239732D51387075E0e70970bf"),
    (8453, "0x784efeB622244d2348d4F2522f8860B96fbEcE89"), (8453, "0x2c776041CCFe903071AF44aa147368a9c8EEA518"),
    (42161, "0x9c4ec768c28520B50860ea7a15bd7213a9fF58bf"), (42161, "0xA5EDBDD9646f8dFF606d7448e414884C7d905dCA"), (42161, "0xd98Be00b5D27fc98112BdE293e487f8D4cA57d07"),
    (42161, "0x6f7D514bbD4aFf3BcD1140B7344b32f063dEe486"),
    (10, "0x2e44e174f7D53F0212823acC11C01A11d58c5bCB"), (10, "0x995E394b8B2437aC8Ce61Ee0bC610D617962B214"), (10, "0xE36A30D249f7761327fd973001A32010b521b6Fd"),
    (137, "0xF25212E676D1F7F89Cd72fFEe66158f541246445"), (137, "0xaeB318360f27748Acb200CE616E389A6C9409a07"),
    (130, "0x2c7118c4C88B9841FCF839074c26Ae8f035f2921"), (130, "0x6C987dDE50dB1dcDd32Cd4175778C2a291978E2a"),
    (59144, "0x8D38A3d6B3c3B7d96D6536DA7Eef94A9d7dbC991"), (59144, "0x60F2058379716A64a7A5d29219397e79bC552194"),
    (5000, "0x606174f62cd968d8e684c645080fa694c1D7786E"), (534352, "0xB2f97c1Bd3bf02f5e74d13f02E3e26F93D77CE44"),
];

async fn compound_all(http: &reqwest::Client, chains: std::collections::BTreeSet<i64>, comp_usd: f64, majors: &HashMap<String, f64>) -> Vec<Out> {
    let mut jobs = Vec::new();
    for c in chains {
        jobs.push(comets_on(http, c, comp_usd, majors));
    }
    futures::future::join_all(jobs).await.into_iter().flatten().collect()
}

async fn comets_on(http: &reqwest::Client, cid: i64, comp_usd: f64, majors: &HashMap<String, f64>) -> anyhow::Result<Out> {
    let list: Vec<String> = COMETS.iter().filter(|c| c.0 == cid).map(|c| c.1.to_string()).collect();
    const HEAD: [&str; 12] = ["baseToken()", "getUtilization()", "totalSupply()", "totalBorrow()", "baseTokenPriceFeed()", "decimals()", "numAssets()", "baseTrackingSupplySpeed()", "baseTrackingBorrowSpeed()", "trackingIndexScale()", "isSupplyPaused()", "isWithdrawPaused()"];
    let calls: Vec<_> = list.iter().flat_map(|c| HEAD.iter().map(move |h| (c.clone(), sel(h)))).collect();
    let h = mc(http, cid, &calls).await;
    let g = |i: usize, k: usize| at(&h, i * HEAD.len() + k, 0);
    // Rates at the current use, the base price, and each collateral's settings.
    let mut calls = Vec::new();
    let mut slot = Vec::new();
    for (i, c) in list.iter().enumerate() {
        let feed = addr_at(&h, i * HEAD.len() + 4).unwrap_or_default();
        let util = g(i, 1).unwrap_or(0.0) as u128;
        slot.push(calls.len());
        calls.extend([(c.clone(), with_num("getSupplyRate(uint256)", util)), (c.clone(), with_num("getBorrowRate(uint256)", util)), (c.clone(), with_addr("getPrice(address)", &feed))]);
        for k in 0..g(i, 6).unwrap_or(0.0) as u128 {
            calls.push((c.clone(), with_num("getAssetInfo(uint8)", k)));
        }
    }
    let r = mc(http, cid, &calls).await;
    // AssetInfo: 1 asset, 2 price feed, 3 scale, 4 borrow collateral factor, 5 liquidate collateral factor.
    let mut calls = Vec::new();
    let mut colls: Vec<Vec<(String, f64, [f64; 2], usize)>> = Vec::new();
    for (i, c) in list.iter().enumerate() {
        let mut v = Vec::new();
        for k in 0..g(i, 6).unwrap_or(0.0) as usize {
            let Some(b) = r[slot[i] + 3 + k].as_ref().filter(|b| b.len() >= 8 * 32) else { continue };
            let a = word_addr(b, 1);
            v.push((a.clone(), u256_f(b, 3), [u256_f(b, 4) / 1e18, u256_f(b, 5) / 1e18], calls.len()));
            calls.extend([(c.clone(), with_addr("totalsCollateral(address)", &a)), (c.clone(), with_addr("getPrice(address)", &word_addr(b, 2)))]);
        }
        colls.push(v);
    }
    let bases: Vec<String> = (0..list.len()).filter_map(|i| addr_at(&h, i * HEAD.len())).collect();
    let names: Vec<String> = bases.iter().cloned().chain(colls.iter().flatten().map(|c| c.0.clone())).collect::<std::collections::HashSet<_>>().into_iter().collect();
    let (t, sym) = futures::join!(mc(http, cid, &calls), symbols(http, cid, &names));
    let name = |a: &str| sym.get(a).cloned().unwrap_or_else(|| "?".into());
    let mut out = Out::default();
    for (i, c) in list.iter().enumerate() {
        let (Some(base), Some(size), Some(lent), Some(dec), Some(raw)) = (addr_at(&h, i * HEAD.len()), g(i, 2), g(i, 3), g(i, 5), at(&r, slot[i] + 2, 0)) else { continue };
        let (Some(sr), Some(br)) = (at(&r, slot[i], 0), at(&r, slot[i] + 1, 0)) else { continue };
        let bsym = name(&base);
        // A comet lending ETH or BTC prices everything in that coin: scale by its dollar price from the USDC comet.
        let unit = majors.get(&bsym.to_uppercase()).map(|usd| usd / (raw / 1e8)).unwrap_or(1.0);
        let usd = raw / 1e8 * unit / 10f64.powi(dec as i32);
        let comp = |speed: Option<f64>, over: f64| if over > 0.0 { speed.unwrap_or(0.0) / g(i, 9).unwrap_or(1e15).max(1.0) * YEAR * comp_usd / over * 100.0 } else { 0.0 };
        let paused = g(i, 10) == Some(1.0);
        let market_name = format!("{bsym}-pool");
        if !paused {
            out.rows.extend(row(Row {
                project: "compound-v3", chain: cid, key: c.clone(), symbol: &bsym, meta: None, tvl: ((size - lent) * usd).max(0.0), base: apy_from_second(sr / 1e18), reward: comp(g(i, 7), size * usd),
                underlying: &base, address: Some(c.to_lowercase()), probe: Some((c.clone(), sel("totalsBasic()"), 0)),
            }));
        }
        let mut assets = vec![asset(Asset { symbol: &bsym, address: &base, ltv: 0.0, liq: None, borrowable: g(i, 11) != Some(1.0), borrow_apy: apy_from_second(br / 1e18), borrow_reward: comp(g(i, 8), lent * usd), available: ((size - lent) * usd).max(0.0), supplied: size * usd })];
        for (a, scale, cf, k) in &colls[i] {
            let (Some(total), Some(px)) = (at(&t, *k, 0), at(&t, k + 1, 0)) else { continue };
            assets.push(asset(Asset { symbol: &name(a), address: a, ltv: cf[0], liq: Some(cf[1]), borrowable: false, borrow_apy: 0.0, borrow_reward: 0.0, available: 0.0, supplied: total / scale.max(1.0) * px / 1e8 * unit }));
        }
        out.markets.push(market("compound-v3", cid, Some(&market_name), assets));
    }
    anyhow::ensure!(!out.rows.is_empty(), "compound-v3 on {cid}: nothing read");
    Ok(out)
}

/// COMP, ETH, BTC and wstETH in dollars, from the price feeds of Compound's own USDC market on Ethereum.
async fn comet_majors(http: &reqwest::Client) -> anyhow::Result<HashMap<String, f64>> {
    let c = COMETS[0].1.to_string();
    let r = mc(http, 1, &(0..20).map(|k| (c.clone(), with_num("getAssetInfo(uint8)", k))).collect::<Vec<_>>()).await;
    let info: Vec<(String, String)> = r.iter().flatten().filter(|b| b.len() >= 8 * 32).map(|b| (word_addr(b, 1), word_addr(b, 2))).collect();
    let toks: Vec<String> = info.iter().map(|x| x.0.clone()).collect();
    let calls: Vec<_> = info.iter().map(|x| (c.clone(), with_addr("getPrice(address)", &x.1))).collect();
    let (px, sym) = futures::join!(mc(http, 1, &calls), symbols(http, 1, &toks));
    let out: HashMap<String, f64> = toks.iter().enumerate().filter_map(|(i, a)| Some((sym.get(a)?.to_uppercase(), at(&px, i, 0)? / 1e8))).filter(|(k, _)| matches!(k.as_str(), "COMP" | "WETH" | "WBTC" | "WSTETH")).collect();
    anyhow::ensure!(out.contains_key("COMP") && out.contains_key("WETH"), "compound-v3: no COMP or ETH price");
    Ok(out)
}

// ---- Compound V2 and its copies: Compound V2 itself and Moonwell ----

async fn ctokens(http: &reqwest::Client, project: &str, cid: i64, comptroller: &str, per_block: Option<f64>) -> Read {
    let c = comptroller.to_string();
    let r = mc(http, cid, &[(c.clone(), sel("getAllMarkets()")), (c.clone(), sel("oracle()"))]).await;
    let list = r.first().cloned().flatten().ok_or_else(|| anyhow::anyhow!("{project}: no market list"))?;
    let oracle = addr_at(&r, 1).ok_or_else(|| anyhow::anyhow!("{project}: no oracle"))?;
    let ts: Vec<String> = (0..word_u(&list, 1) as usize).map(|i| word_addr(&list, 2 + i)).collect();
    // Compound counts blocks, Moonwell seconds.
    let (sr, br, per_year) = match per_block { Some(secs) => ("supplyRatePerBlock()", "borrowRatePerBlock()", YEAR / secs), None => ("supplyRatePerTimestamp()", "borrowRatePerTimestamp()", YEAR) };
    let calls: Vec<_> = ts.iter().flat_map(|t| [
        (t.clone(), sel("underlying()")), (t.clone(), sel(sr)), (t.clone(), sel(br)), (t.clone(), sel("getCash()")), (t.clone(), sel("totalBorrows()")),
        (oracle.clone(), with_addr("getUnderlyingPrice(address)", t)), (c.clone(), with_addr("markets(address)", t)),
        (c.clone(), with_addr("mintGuardianPaused(address)", t)), (c.clone(), with_addr("borrowGuardianPaused(address)", t)), (c.clone(), with_addr("borrowCaps(address)", t)),
    ]).collect();
    let d = mc(http, cid, &calls).await;
    let under: Vec<String> = (0..ts.len()).map(|i| addr_at(&d, i * 10).unwrap_or_else(|| "0x0000000000000000000000000000000000000000".into())).collect();
    let sym = symbols(http, cid, &under).await;
    let apy = |r: f64| ((r / 1e18 * per_year).exp() - 1.0) * 100.0;
    let mut out = Out::default();
    let mut assets = Vec::new();
    for (i, t) in ts.iter().enumerate() {
        let g = |k: usize| at(&d, i * 10 + k, 0);
        let (Some(s_rate), Some(b_rate), Some(cash), Some(lent), Some(px)) = (g(1), g(2), g(3), g(4), g(5)) else { continue };
        let name = sym.get(&under[i]).map(String::as_str).unwrap_or(if d[i * 10].is_none() { "ETH" } else { "?" });
        let usd = |x: f64| x * px / 1e36;
        if g(7) != Some(1.0) {
            out.rows.extend(row(Row { project, chain: cid, key: t.clone(), symbol: name, meta: None, tvl: usd(cash), base: apy(s_rate), reward: 0.0, underlying: &under[i], address: Some(t.clone()), probe: Some((t.clone(), sel("exchangeRateStored()"), 0)) }));
        }
        // Compound V2 and its copies have one number for both: the most to borrow and the line at which it is sold off.
        let factor = at(&d, i * 10 + 6, 1).unwrap_or(0.0) / 1e18;
        assets.push(asset(Asset { symbol: name, address: &under[i], ltv: factor, liq: Some(factor), borrowable: g(8) != Some(1.0), borrow_apy: apy(b_rate), borrow_reward: 0.0, available: under_cap(usd(cash), usd(lent), usd(g(9).unwrap_or(0.0))), supplied: usd(cash + lent) }));
    }
    anyhow::ensure!(!assets.is_empty(), "{project} on {cid}: nothing read");
    out.markets.push(market(project, cid, None, assets));
    Ok(out)
}

// ---- Venus: its own API ----

async fn venus(http: &reqwest::Client) -> Read {
    let mut out = Out::default();
    for cid in [56i64, 1, 42161, 8453] {
        let d = match get(http, &format!("https://api.venus.io/markets/core-pool?chainId={cid}&limit=200")).await { Ok(d) => d, Err(e) if cid == 56 => return Err(e), Err(_) => continue };
        let mut assets = Vec::new();
        for m in d["result"].as_array().into_iter().flatten().filter(|m| m["isListed"] == true) {
            let (sym, addr, v) = (s(&m["underlyingSymbol"]), s(&m["underlyingAddress"]), s(&m["address"]));
            let (free, size) = (n(&m["liquidityCents"]) / 100.0, n(&m["totalSupplyUnderlyingCents"]) / 100.0);
            out.rows.extend(row(Row { project: "venus-core-pool", chain: cid, key: v.into(), symbol: sym, meta: None, tvl: free, base: n(&m["supplyApy"]), reward: n(&m["supplyXvsApy"]), underlying: addr, address: Some(v.to_lowercase()), probe: Some((v.into(), sel("exchangeRateStored()"), 0)) }));
            assets.push(asset(Asset { symbol: sym, address: addr, ltv: if m["canBeCollateral"] == false { 0.0 } else { n(&m["collateralFactorMantissa"]) / 1e18 }, liq: m["liquidationThresholdMantissa"].as_str().and_then(|x| x.parse::<f64>().ok()).map(|x| x / 1e18), borrowable: m["isBorrowable"] != false, borrow_apy: n(&m["borrowApy"]), borrow_reward: n(&m["borrowXvsApy"]), available: under_cap(free, n(&m["totalBorrowCents"]) / 100.0, n(&m["borrowCapsMantissa"]) / 10f64.powf(n(&m["underlyingDecimal"])) * n(&m["tokenPriceCents"]) / 100.0), supplied: size }));
        }
        out.markets.push(market("venus-core-pool", cid, None, assets));
    }
    Ok(out)
}

// ---- Fluid and Jupiter Lend (Fluid on Solana): their own APIs ----

async fn fluid(http: &reqwest::Client) -> Read {
    let mut out = Out::default();
    for cid in [1i64, 42161, 8453, 9745, 137, 56] {
        let (lend, vaults) = futures::join!(async { get(http, &format!("https://api.fluid.instadapp.io/v2/lending/{cid}/tokens")).await }, async { get(http, &format!("https://api.fluid.instadapp.io/v2/{cid}/vaults")).await });
        let lend = match lend { Ok(l) => l, Err(e) if cid == 1 => return Err(e), Err(_) => continue };
        for t in lend["data"].as_array().into_iter().flatten() {
            let size = n(&t["totalAssets"]) / 10f64.powf(n(&t["decimals"])) * n(&t["asset"]["price"]);
            out.rows.extend(row(Row { project: "fluid-lending", chain: cid, key: s(&t["address"]).into(), symbol: s(&t["asset"]["symbol"]), meta: None, tvl: size, base: n(&t["supplyRate"]) / 100.0, reward: n(&t["rewardsRate"]) / 100.0, underlying: s(&t["assetAddress"]), address: Some(s(&t["address"]).to_lowercase()), probe: Some((s(&t["address"]).into(), with_num("convertToAssets(uint256)", crate::morpho_blue::SHARES), 0)) }));
        }
        // Type 1 vaults hold one collateral and lend one token; the smart types mix in a trading pair.
        for v in vaults.ok().iter().filter_map(Value::as_array).flatten().filter(|v| s(&v["type"]) == "1") {
            out.markets.push(fluid_vault("fluid-lending", cid, v, 10_000.0, None));
        }
    }
    Ok(out)
}

fn fluid_vault(project: &str, cid: i64, v: &Value, ltv_unit: f64, sol: Option<(f64, f64)>) -> Value {
    // On Solana the tokens sit one level up and the rates are plain numbers.
    let (a, b) = if sol.is_some() { (&v["supplyToken"], &v["borrowToken"]) } else { (&v["supplyToken"]["token0"], &v["borrowToken"]["token0"]) };
    let rate = sol.map(|x| x.0).unwrap_or_else(|| n(&v["borrowRate"]["vault"]["rate"]) / 100.0);
    let amount = |t: &Value, x: &Value| n(x) / 10f64.powf(n(&t["decimals"])) * n(&t["price"]);
    let name = |t: &Value| { let u = s(&t["uiSymbol"]); if u.is_empty() { s(&t["symbol"]).to_string() } else { u.to_string() } };
    market(project, cid, Some(&format!("{}/{} vault {}", name(a), name(b), v["id"].as_str().map(String::from).unwrap_or_else(|| v["id"].to_string()))), vec![
        asset(Asset { symbol: &name(a), address: s(&a["address"]), ltv: n(&v["collateralFactor"]) / ltv_unit, liq: Some(n(&v["liquidationThreshold"]) / ltv_unit), borrowable: false, borrow_apy: 0.0, borrow_reward: 0.0, available: 0.0, supplied: amount(a, &v["totalSupply"]) }),
        asset(Asset { symbol: &name(b), address: s(&b["address"]), ltv: 0.0, liq: None, borrowable: true, borrow_apy: rate, borrow_reward: 0.0, available: amount(b, &v["borrowable"]), supplied: 0.0 }),
    ])
}

async fn jupiter(http: &reqwest::Client) -> Read {
    let mut out = Out::default();
    let earn = get(http, "https://lite-api.jup.ag/lend/v1/earn/tokens").await?;
    let sym = |t: &Value| { let u = s(&t["uiSymbol"]); if u.is_empty() { s(&t["symbol"]).to_string() } else { u.to_string() } };
    for t in earn.as_array().into_iter().flatten() {
        let size = n(&t["totalAssets"]) / 10f64.powf(n(&t["decimals"])) * n(&t["asset"]["price"]);
        out.rows.extend(row(Row { project: "jupiter-lend", chain: -1, key: s(&t["address"]).into(), symbol: &sym(&t["asset"]), meta: Some("Earn".into()), tvl: size, base: n(&t["supplyRate"]) / 100.0, reward: n(&t["rewardsRate"]) / 100.0, underlying: s(&t["assetAddress"]), address: None, probe: None }));
    }
    if let Ok(v) = get(http, "https://lite-api.jup.ag/lend/v1/borrow/vaults").await {
        for v in v.as_array().into_iter().flatten().filter(|v| v["type"].as_i64().unwrap_or(0) == 0) {
            out.markets.push(fluid_vault("jupiter-lend", -1, v, 1_000.0, Some((n(&v["borrowRate"]) / 100.0, 0.0))));
        }
    }
    Ok(out)
}

// ---- Kamino: its own API ----

/// Suilend and NAVI on Sui, from their contracts (src/sui/). A coin that is closed for deposits and loans, or has no
/// price, is left out.
async fn sui_lending(http: &reqwest::Client, p: crate::sui::lend::Project) -> Read {
    let (mut out, mut assets) = (Out::default(), Vec::new());
    for m in crate::sui::lend::read(http, p).await.map_err(anyhow::Error::msg)?.iter().filter(|m| m.open || m.lends) {
        let Some(usd) = m.own else { continue };
        let (project, sym, kind) = (p.rates_slug(), m.coin.symbol.as_str(), m.coin.kind.as_str());
        if m.open {
            out.rows.extend(row(Row { project, chain: crate::sui::CHAIN_ID, key: kind.into(), symbol: sym, meta: None, tvl: (m.supplied - m.borrowed).max(0.0) * usd, base: m.supply_apy, reward: m.supply_reward, underlying: kind, address: None, probe: None }));
        }
        let mut a = asset(Asset { symbol: sym, address: kind, ltv: if m.open { m.ltv } else { 0.0 }, liq: Some(m.liq), borrowable: m.lends, borrow_apy: m.borrow_apy, borrow_reward: m.borrow_reward, available: m.available * usd, supplied: m.supplied * usd });
        a["full"] = json!(m.room <= 0.0);
        assets.push(a);
    }
    anyhow::ensure!(!out.rows.is_empty(), "{}: no market has a price", p.name());
    out.markets.push(market(p.rates_slug(), crate::sui::CHAIN_ID, None, assets));
    Ok(out)
}

async fn kamino(http: &reqwest::Client) -> Read {
    let list = get(http, "https://api.kamino.finance/v2/kamino-market").await?;
    let markets: Vec<(String, String)> = list.as_array().into_iter().flatten().map(|m| (s(&m["lendingMarket"]).to_string(), s(&m["name"]).to_string())).collect();
    use futures::StreamExt;
    let read: Vec<(String, String, Option<Value>)> = futures::stream::iter(markets)
        .map(|(id, name)| async move {
            let mut v = None;
            for wait in [0u64, 1500] {
                tokio::time::sleep(Duration::from_millis(wait)).await;
                v = get(http, &format!("https://api.kamino.finance/kamino-market/{id}/reserves/metrics")).await.ok();
                if v.is_some() { break; }
            }
            (id, name, v)
        })
        .buffered(6)
        .collect()
        .await;
    let missed = read.iter().filter(|r| r.2.is_none()).count();
    anyhow::ensure!(missed * 5 <= read.len(), "kamino: {missed} of {} markets did not answer", read.len());
    let mut out = Out::default();
    let mut names: HashMap<String, String> = HashMap::new();
    // Its API leaves out where a loan is sold off; the main market says it on chain.
    let limits = crate::kamino::limits(http).await;
    for (id, name, v) in &read {
        let mut assets = Vec::new();
        for r in v.iter().filter_map(Value::as_array).flatten() {
            let limit = limits.get(s(&r["reserve"])).copied();
            if limit.is_some_and(|l| !l.open) {
                continue;
            }
            let (sym, mint) = (s(&r["liquidityToken"]), s(&r["liquidityTokenMint"]));
            names.insert(mint.to_string(), sym.to_string());
            let (size, lent) = (n(&r["totalSupplyUsd"]), n(&r["totalBorrowUsd"]));
            out.rows.extend(row(Row { project: "kamino-lend", chain: -1, key: format!("{id}:{}", s(&r["reserve"])), symbol: sym, meta: Some(name.clone()), tvl: (size - lent).max(0.0), base: n(&r["supplyApy"]) * 100.0, reward: 0.0, underlying: mint, address: None, probe: None }));
            assets.push(asset(Asset { symbol: sym, address: mint, ltv: n(&r["maxLtv"]), liq: limit.and_then(|l| l.line), borrowable: n(&r["borrowApy"]) > 0.0, borrow_apy: n(&r["borrowApy"]) * 100.0, borrow_reward: 0.0, available: (size - lent).max(0.0), supplied: size }));
        }
        // Some tokens count for more than their value when they are borrowed.
        for a in &mut assets {
            let of = v.iter().filter_map(Value::as_array).flatten().find(|r| r["liquidityTokenMint"] == a["address"] && limits.get(s(&r["reserve"])).is_some_and(|l| l.open));
            if let Some(l) = of.and_then(|r| limits.get(s(&r["reserve"]))) { a["borrowFactor"] = json!(l.factor); }
        }
        let mut m = market("kamino-lend", -1, Some(name), assets);
        m["id"] = json!(id);
        out.markets.push(m);
    }
    // Its curated vaults, which spread one coin over those markets. Without them the markets still stand.
    match kamino_vaults(http, &names).await {
        Ok(rows) => out.rows.extend(rows),
        Err(e) => tracing::warn!(error = %e, "kamino vaults"),
    }
    Ok(out)
}

async fn kamino_vaults(http: &reqwest::Client, names: &HashMap<String, String>) -> anyhow::Result<Vec<Value>> {
    const URL: &str = "https://api.kamino.finance/kvaults/vaults";
    let list = get(http, URL).await?;
    let about: HashMap<&str, &Value> = list.as_array().into_iter().flatten().map(|v| (s(&v["address"]), &v["state"])).collect();
    let (mut out, mut token) = (Vec::new(), String::new());
    for _ in 0..10 {
        let url = if token.is_empty() { format!("{URL}/metrics") } else { format!("{URL}/metrics?paginationToken={}", token.replace('+', "%2B").replace('/', "%2F").replace('=', "%3D")) };
        let page = get(http, &url).await?;
        for m in page["result"].as_array().into_iter().flatten() {
            let id = s(&m["kvault"]);
            let Some(state) = about.get(id) else { continue };
            let mint = s(&state["tokenMint"]);
            let Some(symbol) = names.get(mint) else { continue };
            let reward = (n(&m["apyFarmRewards"]) + n(&m["apyIncentives"]) + n(&m["apyReservesIncentives"])) * 100.0;
            let tvl = n(&m["tokensInvestedUsd"]) + n(&m["tokensAvailableUsd"]);
            let Some(mut r) = row(Row { project: "kamino-lend", chain: -1, key: format!("vault:{id}"), symbol, meta: Some(s(&state["name"]).to_string()), tvl, base: n(&m["apy"]) * 100.0, reward, underlying: mint, address: None, probe: None }) else { continue };
            r["apyMean30d"] = json!(n(&m["apy30d"]) * 100.0);
            out.push(r);
        }
        match page["paginationToken"].as_str() { Some(t) if !t.is_empty() => token = t.to_string(), _ => break }
    }
    Ok(out)
}

// ---- Euler: its own API ----

async fn euler(http: &reqwest::Client) -> Read {
    use futures::StreamExt;
    let jobs: Vec<(i64, bool)> = [1i64, 8453, 42161, 10, 56, 130, 137, 143, 146, 999, 43114, 9745, 59144].into_iter().flat_map(|c| [(c, true), (c, false)]).collect();
    let pages: Vec<(i64, bool, anyhow::Result<Vec<Value>>)> = futures::stream::iter(jobs)
        .map(|(cid, evk)| async move {
            let kind = if evk { "evk" } else { "earn" };
            let read = async {
                let mut all = Vec::new();
                for page in 0..12 {
                    let v = get(http, &format!("https://v3.euler.finance/v3/{kind}/vaults?chainId={cid}&limit=100&offset={}", page * 100)).await?;
                    let rows = v["data"].as_array().cloned().unwrap_or_default();
                    let n = rows.len();
                    all.extend(rows);
                    if n < 100 { break; }
                }
                Ok(all)
            };
            (cid, evk, read.await)
        })
        .buffered(4)
        .collect()
        .await;
    let mut out = Out::default();
    for (cid, evk, r) in pages {
        let rows = match r { Ok(r) => r, Err(e) if cid == 1 => return Err(e), Err(_) => continue };
        for v in rows.iter().filter(|v| v["visibility"]["explorableLend"] == true && v["isEscrow"] != true) {
            let addr = s(&v["address"]);
            let label = if evk { format!("EVK Vault {}", s(&v["symbol"])) } else { s(&v["name"]).to_string() };
            out.rows.extend(row(Row { project: "euler-v2", chain: cid, key: addr.into(), symbol: s(&v["asset"]["symbol"]), meta: Some(label), tvl: (n(&v["totalSupplyUsd"]) - n(&v["totalBorrowsUsd"])).max(0.0), base: n(&v["supplyApy"]), reward: 0.0, underlying: s(&v["asset"]["address"]), address: Some(addr.to_lowercase()), probe: Some((addr.into(), with_num("convertToAssets(uint256)", crate::morpho_blue::SHARES), 0)) }));
        }
    }
    anyhow::ensure!(!out.rows.is_empty(), "euler: no vaults");
    Ok(out)
}

// ---- Spark savings: sUSDS and Spark's own vaults, from the contracts (sparkdotfi/spark-address-registry) ----

const SPARK_VAULTS: &[(i64, &str)] = &[
    (1, "0x28B3a8fb53B741A8Fd78c0fb9A6B2393d896a43d"), (1, "0xe2e7a17dFf93280dec073C995595155283e3C372"), (1, "0xfE6eb3b609a7C8352A241f7F3A21CEA4e9209B8f"),
    (1, "0x80128DbB9f07b93DDE62A6daeadb69ED14a7D354"), (42161, "0x45d91340B3B7B96985A72b5c678F7D9e8D664b62"), (43114, "0x28B3a8fb53B741A8Fd78c0fb9A6B2393d896a43d"),
    (196, "0xf90E63079D97a0A1f479b2b168457F420CAFf6ba"), (196, "0x79fa5824C20a769639d5F80A0B16ad29fF226Dfc"), (196, "0xc358c90D32375721Cb3924320Fdc2F8B694347Ca"),
    (4663, "0xde770c84FE66E063336b31737cFE9790f18c4087"),
];
/// sUSDS on each chain. Off Ethereum it is a plain token that earns the rate set on Ethereum. Third: USDS there.
const SUSDS: &[(i64, &str, &str)] = &[
    (1, "0xa3931d71877C0E7a3148CB7Eb4463524FEc27fbD", "0xdC035D45d973E3EC169d2276DDab16f1e407384F"),
    (8453, "0x5875eEE11Cf8398102FdAd704C9E96607675467a", "0x820C137fa70C8691f0e44Dc420a5e53c168921Dc"),
    (42161, "0xdDb46999F8891663a8F2828d25298f70416d7610", "0x6491c05A82219b8D1479057361ff1654749b876b"),
    (10, "0xb5B2dc7fd34C249F4be7fB1fCea07950784229e0", "0x4F13a96EC5C4Cf34e442b46Bbd98a0791F20edC3"),
    (130, "0xA06b10Db9F390990364A3984C04FaDf1c13691b5", "0x7E10036Acc4B56d4dFCa3b77810356CE52313F9C"),
];

async fn spark_savings(http: &reqwest::Client) -> Read {
    let mut out = Out::default();
    let main = SUSDS[0].1.to_string();
    let r = mc(http, 1, &[(main.clone(), sel("ssr()")), (main.clone(), with_num("convertToAssets(uint256)", ONE))]).await;
    let (ssr, share) = (at(&r, 0, 0).ok_or_else(|| anyhow::anyhow!("sUSDS rate not read"))?, at(&r, 1, 0).unwrap_or(1e18) / 1e18);
    let rate = ((ssr / 1e27).powf(YEAR) - 1.0) * 100.0;
    let mut jobs = Vec::new();
    for x in SUSDS {
        jobs.push(async move { at(&mc(http, x.0, &[(x.1.to_string(), sel("totalSupply()"))]).await, 0, 0) });
    }
    let supplies = futures::future::join_all(jobs).await;
    for (x, total) in SUSDS.iter().zip(supplies) {
        let Some(total) = total else { continue };
        out.rows.extend(row(Row { project: "spark-savings", chain: x.0, key: x.1.into(), symbol: "USDS", meta: None, tvl: total / 1e18 * share, base: rate, reward: 0.0, underlying: x.2, address: Some(x.1.to_lowercase()), probe: (x.0 == 1).then(|| (main.clone(), with_num("convertToAssets(uint256)", ONE), 0)) }));
    }
    let chains: std::collections::BTreeSet<i64> = SPARK_VAULTS.iter().map(|v| v.0).collect();
    let eth = comet_majors(http).await.ok().and_then(|m| m.get("WETH").copied()).unwrap_or(0.0);
    for cid in chains {
        let list: Vec<String> = SPARK_VAULTS.iter().filter(|v| v.0 == cid).map(|v| v.1.to_string()).collect();
        let d = mc(http, cid, &list.iter().flat_map(|v| ["asset()", "vsr()", "totalAssets()", "decimals()"].map(|f| (v.clone(), sel(f)))).collect::<Vec<_>>()).await;
        let assets: Vec<String> = (0..list.len()).filter_map(|i| addr_at(&d, i * 4)).collect();
        let sym = symbols(http, cid, &assets).await;
        for (i, v) in list.iter().enumerate() {
            let (Some(a), Some(vsr), Some(total), Some(dec)) = (addr_at(&d, i * 4), at(&d, i * 4 + 1, 0), at(&d, i * 4 + 2, 0), at(&d, i * 4 + 3, 0)) else { continue };
            let name = sym.get(&a).cloned().unwrap_or_else(|| "?".into());
            let (name, px) = if name == "WETH" { ("ETH".to_string(), eth) } else { (name, 1.0) };
            out.rows.extend(row(Row { project: "spark-savings", chain: cid, key: v.clone(), symbol: &name, meta: None, tvl: total / 10f64.powi(dec as i32) * px, base: ((vsr / 1e27).powf(YEAR) - 1.0) * 100.0, reward: 0.0, underlying: &a, address: Some(v.to_lowercase()), probe: Some((v.clone(), with_num("convertToAssets(uint256)", ONE), 0)) }));
        }
    }
    Ok(out)
}

// ---- Yearn: its own API ----

async fn yearn(http: &reqwest::Client) -> Read {
    let v = get(http, "https://kong.yearn.fi/api/rest/list/vaults?origin=yearn").await?;
    let mut out = Out::default();
    for v in v.as_array().into_iter().flatten().filter(|v| v["isRetired"] != true && v["isHidden"] != true && s(&v["origin"]) == "yearn") {
        let (h, o) = (&v["performance"]["historical"], &v["performance"]["oracle"]);
        let Some(base) = h["weeklyNet"].as_f64().or(h["net"].as_f64()).or(o["netAPY"].as_f64()).map(|x| x * 100.0) else { continue };
        let addr = s(&v["address"]);
        let mut r = row(Row { project: "yearn-finance", chain: v["chainId"].as_i64().unwrap_or(0), key: addr.into(), symbol: s(&v["asset"]["symbol"]), meta: v["name"].as_str().map(String::from), tvl: n(&v["tvl"]), base, reward: 0.0, underlying: s(&v["asset"]["address"]), address: Some(addr.to_lowercase()), probe: None });
        if let (Some(r), Some(m)) = (r.as_mut(), h["monthlyNet"].as_f64()) {
            r["apyMean30d"] = json!(m * 100.0);
        }
        out.rows.extend(r);
    }
    Ok(out)
}

// ---- Morpho vaults: filled by the Morpho job (src/indexers.rs), which reads every listed vault ----

/// One listed Morpho vault as a rates row.
pub fn morpho_row(v: &crate::morpho_blue::Vault, apy: f64) -> Option<Value> {
    let mut r = row(Row { project: "morpho-blue", chain: v.chain, key: v.address.clone(), symbol: &v.symbol, meta: None, tvl: v.tvl_usd, base: apy, reward: 0.0, underlying: &v.asset, address: Some(v.address.clone()), probe: None })?;
    r["apyMean30d"] = json!(v.apy[2]);
    Some(r)
}
pub async fn set_morpho(http: &reqwest::Client, rows: Vec<Value>) {
    keep("morpho", Out { rows, markets: vec![] });
    // Shown at once, not at the next round of the other sources.
    if BUILT.lock().unwrap().is_some() {
        let merkl = crate::merkl::opportunities(http).await;
        *BUILT.lock().unwrap() = Some(build(&merkl));
        crate::feedgen::bump();
    }
}

// ---- staking: how much each token really grew over the last week ----

/// (project, symbol, token, rate contract, rate call, call takes one share). TVL is the supply times the rate.
const ETH_STAKING: &[(&str, &str, &str, &str, &str, bool)] = &[
    ("lido", "STETH", "0xae7ab96520DE3A18E5e111B5EaAb095312D7fE84", "0x7f39C581F595B53c5cb19bD0b3f8dA6c935E2Ca0", "stEthPerToken()", false),
    ("ether.fi-stake", "WEETH", "0xCd5fE23C85820F7B72D0926FC9b05b43E359b7ee", "0xCd5fE23C85820F7B72D0926FC9b05b43E359b7ee", "getRate()", false),
    ("binance-staked-eth", "WBETH", "0xa2E3356610840701BDf5611a53974510Ae27E2e1", "0xa2E3356610840701BDf5611a53974510Ae27E2e1", "exchangeRate()", false),
    ("rocket-pool", "RETH", "0xae78736Cd615f374D3085123A210448E74Fc6393", "0xae78736Cd615f374D3085123A210448E74Fc6393", "getExchangeRate()", false),
    ("coinbase-wrapped-staked-eth", "CBETH", "0xBe9895146f7AF43049ca1c1AE358B0541Ea49704", "0xBe9895146f7AF43049ca1c1AE358B0541Ea49704", "exchangeRate()", false),
    ("kelp", "RSETH", "0xA1290d69c65A6Fe4DF752f95823fae25cB99e5A7", "0x349A73444b1a310BAe67ef67973022020d70020d", "rsETHPrice()", false),
    ("liquid-collective", "LSETH", "0x8c1BEd5b9a0928467c9B1341Da1D7BD5e10b6549", "0x8c1BEd5b9a0928467c9B1341Da1D7BD5e10b6549", "underlyingBalanceFromShares(uint256)", true),
    ("meth-protocol", "METH", "0xd5F7838F5C461fefF7FE49ea5ebaF7728bB0ADfa", "0xe3cBd06D7dadB3F4e6557bAb7EdD924CD1489E8f", "mETHToETH(uint256)", true),
    ("stakewise-v3", "OSETH", "0xf1C9acDc66974dFB6dEcB12aA385b9cD01190E38", "0x2A261e60FB14586B474C208b1B7AC6D0f5000306", "convertToAssets(uint256)", true),
    ("renzo", "EZETH", "0xbf5495Efe5DB9ce00f80364C8B423567e58d2110", "0x387dBc0fB00b26fb085aa658527D5BE98302c84C", "getRate()", false),
    ("frax-ether", "SFRXETH", "0xac3E018457B222d93114458476f3E3416Abbe38F", "0xac3E018457B222d93114458476f3E3416Abbe38F", "pricePerShare()", false),
    ("swell-liquid-staking", "SWETH", "0xf951E335afb289353dc249e82926178EaC7DEd78", "0xf951E335afb289353dc249e82926178EaC7DEd78", "swETHToETHRate()", false),
    ("stader", "ETHX", "0xA35b1B31Ce002FBF2058D22F30f95D405200A15b", "0xcf5EA1b38380f6aF39068375516Daf40Ed70D299", "getExchangeRate()", false),
];

async fn eth_staking(http: &reqwest::Client) -> Read {
    let calls: Vec<_> = ETH_STAKING.iter().map(|t| (t.3.to_string(), if t.5 { with_num(t.4, ONE) } else { sel(t.4) })).collect();
    let supply: Vec<_> = ETH_STAKING.iter().map(|t| (t.2.to_string(), sel("totalSupply()"))).collect();
    let (now, week, supply, majors) = futures::join!(mc(http, 1, &calls), past(http, 1, 7.0, &calls), mc(http, 1, &supply), comet_majors(http));
    let ((old, secs), eth) = (week?, majors?["WETH"]);
    let mut out = Out::default();
    for (i, t) in ETH_STAKING.iter().enumerate() {
        let (Some(a), Some(b), Some(total)) = (at(&now, i, 0), at(&old, i, 0).filter(|b| *b > 0.0), at(&supply, i, 0)) else { continue };
        // stETH is already counted in ETH; the others grow in price.
        let size = total / 1e18 * if t.0 == "lido" { 1.0 } else { a / 1e18 } * eth;
        out.rows.extend(row(Row { project: t.0, chain: 1, key: t.2.into(), symbol: t.1, meta: None, tvl: size, base: grown(a / b, secs), reward: 0.0, underlying: "0x0000000000000000000000000000000000000000", address: Some(t.2.to_lowercase()), probe: Some((calls[i].0.clone(), calls[i].1.clone(), 0)) }));
        if let Some(r) = out.rows.last_mut().filter(|r| r["project"] == t.0) {
            r["supply"] = json!(total / 1e18);
            r["worth"] = json!(if t.0 == "lido" { 1.0 } else { a / 1e18 });
        }
    }
    // The same tokens bridged elsewhere earn the same rate.
    for (project, symbol, cid, token) in [("binance-staked-eth", "WBETH", 56i64, "0xa2E3356610840701BDf5611a53974510Ae27E2e1"), ("ether.fi-stake", "WEETH", 8453, "0x04C0599Ae5A44757c0af6F9eC3b93da8976c150A")] {
        let Some(i) = ETH_STAKING.iter().position(|t| t.0 == project) else { continue };
        let Some(home) = out.rows.iter().find(|r| r["project"] == project).cloned() else { continue };
        let there = mc(http, cid, &[(token.to_string(), sel("totalSupply()"))]).await;
        let (Some(total), Some(rate)) = (at(&there, 0, 0), at(&now, i, 0)) else { continue };
        out.rows.extend(row(Row { project, chain: cid, key: token.into(), symbol, meta: None, tvl: total / 1e18 * rate / 1e18 * eth, base: n(&home["apyBase"]), reward: 0.0, underlying: "0x0000000000000000000000000000000000000000", address: Some(token.to_lowercase()), probe: None }));
    }
    anyhow::ensure!(out.rows.len() * 2 > ETH_STAKING.len(), "only {} of {} ETH staking rates read", out.rows.len(), ETH_STAKING.len());
    Ok(out)
}

/// Solana stake pools: (project, symbol, stake pool account). The account keeps the rate of the epoch before, so one
/// read gives the last epoch's growth.
const SOL_POOLS: &[(&str, &str, &str)] = &[
    ("jito-liquid-staking", "JITOSOL", "Jito4APyf642JPZPx3hGc6WWJ8zPKtRbRs4P815Awbb"),
    ("binance-staked-sol", "BNSOL", "Hr9pzexrBge3vgmBNRR8u42CNQgBXdHm4UkUN2DH4a7r"),
    ("jupiter-staked-sol", "JUPSOL", "8VpRhuxa7sUUepdY3kQiTmX9rS5vx4WgaXiAnXq4KCtr"),
    ("drift-staked-sol", "DSOL", "9mhGNSPArRMHpLDMSmxAvuoizBqtBGqYdT8WGuqgxNdn"),
    ("phantom-sol", "PSOL", "pSPcvR8GmG9aKDUbn9nbKYjkxt9hxMS7kF1qqKJaPqJ"),
    ("the-vault-liquid-staking", "VSOL", "Fu9BYC6tWBo1KMKaP3CFoKfRhqv9akmy3DuYwnCyWiyC"),
    ("jpool", "JSOL", "CtMyWsrUtAwXWiGr9WjHT5fC3p3fgV8cyGpLTo2LJzG1"),
    ("bybit-staked-sol", "BBSOL", "2aMLkB5p5gVvCwKkdSo5eZAL1WwhZbxezQr1wxiynRhq"),
    ("blazestake", "BSOL", "stk9ApL5HeVAwPLr3TLhDXdZS8ptVu7zp6ov8HFDuMi"),
    ("helius-staked-sol", "HSOL", "3wK2g8ZdzAH8FJ7PKr2RcvGh7V9VYson5hrVsJM5Lmws"),
];
const SOL_MINT: &str = "So11111111111111111111111111111111111111112";

fn u64_at(b: &[u8], i: usize) -> Option<f64> {
    b.get(i..i + 8).map(|x| u64::from_le_bytes(x.try_into().unwrap()) as f64)
}
/// SPL stake pool account: (lamports, token supply, lamports an epoch ago, supply an epoch ago).
fn stake_pool(b: &[u8]) -> Option<(f64, f64, f64, f64)> {
    let (lam, sup) = (u64_at(b, 258)?, u64_at(b, 266)?);
    // The tail has optional parts: a flag byte, then the value when the flag is set.
    let skip = |o: usize, len: usize| b.get(o).map(|f| o + 1 + if *f == 0 { 0 } else { len });
    let mut o = skip(274 + 8 + 48 + 16, 16)?;
    o = skip(o, 32)?;
    o = skip(o, 32)? + 32;
    o = skip(o, 16)? + 1;
    o = skip(o, 32)? + 17;
    o = skip(o, 32)? + 16;
    o = skip(o, 16)?;
    let (sup0, lam0) = (u64_at(b, o)?, u64_at(b, o + 8)?);
    (sup > 0.0 && sup0 > 0.0 && lam0 > 0.0).then_some((lam, sup, lam0, sup0))
}

/// The token a stake pool gives out, as the pool account itself names it.
fn pool_mint(b: &[u8]) -> Option<String> {
    b.get(162..194).filter(|x| x.iter().any(|c| *c != 0)).map(|x| bs58::encode(x).into_string())
}

async fn sol_staking(http: &reqwest::Client) -> Read {
    use base64::Engine;
    let keys: Vec<&str> = SOL_POOLS.iter().map(|p| p.2).chain([INF_POOL, INF_MINT, MSOL_MINT]).collect();
    let perf = crate::solana::rpc(http, "getRecentPerformanceSamples", json!([60])).await.map_err(anyhow::Error::msg)?;
    let sum = |k: &str| perf.as_array().into_iter().flatten().map(|x| n(&x[k])).sum::<f64>();
    let slot_secs = sum("samplePeriodSecs") / sum("numSlots").max(1.0);
    anyhow::ensure!((0.05..1.0).contains(&slot_secs), "Solana slot time {slot_secs}");
    let epoch_secs = 432_000.0 * slot_secs;
    let r = crate::solana::rpc(http, "getMultipleAccounts", json!([keys, { "encoding": "base64" }])).await.map_err(anyhow::Error::msg)?;
    let accounts: Vec<Vec<u8>> = r["value"].as_array().into_iter().flatten().map(|a| base64::engine::general_purpose::STANDARD.decode(s(&a["data"][0])).unwrap_or_default()).collect();
    anyhow::ensure!(accounts.len() == keys.len(), "Solana stake pools not read");
    let (marinade, month, sol) = futures::join!(get(http, "https://api.marinade.finance/msol/apy/7d"), get(http, "https://api.marinade.finance/msol/apy/30d"), sol_usd(http));
    let (sol, mut out) = (sol?, Out::default());
    let add = |out: &mut Out, project: &str, sym: &str, key: &str, size: f64, apy: f64| out.rows.extend(row(Row { project, chain: -1, key: key.into(), symbol: sym, meta: None, tvl: size, base: apy, reward: 0.0, underlying: SOL_MINT, address: None, probe: None }));
    for (p, b) in SOL_POOLS.iter().zip(&accounts) {
        let Some((lam, sup, lam0, sup0)) = stake_pool(b) else { continue };
        add(&mut out, p.0, p.1, p.2, lam / 1e9 * sol, grown((lam / sup) / (lam0 / sup0), epoch_secs));
        if let Some(r) = out.rows.last_mut().filter(|r| r["project"] == p.0) {
            r["supply"] = json!(sup / 1e9);
            r["worth"] = json!(lam / sup);
            r["mint"] = json!(pool_mint(b));
            r["apyMean30d"] = json!(month_growth(p.1, lam / sup));
        }
    }
    if let Ok(m) = marinade {
        let supply = u64_at(&accounts[SOL_POOLS.len() + 2], 36).unwrap_or(0.0) / 1e9;
        add(&mut out, "marinade-liquid-staking", "MSOL", "msol", supply * n(&m["end_price"]) * sol, n(&m["value"]) * 100.0);
        if let Some(r) = out.rows.last_mut().filter(|r| r["symbol"] == "MSOL") {
            r["mint"] = json!(MSOL_MINT);
        }
        if let (Some(r), Some(x)) = (out.rows.last_mut().filter(|r| r["symbol"] == "MSOL"), month.ok().and_then(|v| v["value"].as_f64())) {
            r["apyMean30d"] = json!(x * 100.0);
        }
    }
    // Sanctum's Infinity keeps no older rate on chain: BTB keeps its own, so its rate starts after two days of them.
    let (pool, mint) = (&accounts[SOL_POOLS.len()], &accounts[SOL_POOLS.len() + 1]);
    if let (Some(lam), Some(sup)) = (u64_at(pool, 0), u64_at(mint, 36).filter(|x| *x > 0.0)) && let Some(apy) = own_growth("inf", lam / sup) {
        add(&mut out, "sanctum-infinity", "INF", INF_MINT, lam / 1e9 * sol, apy);
        if let Some(r) = out.rows.last_mut().filter(|r| r["symbol"] == "INF") {
            r["mint"] = json!(INF_MINT);
        }
    }
    anyhow::ensure!(out.rows.len() >= 6, "only {} Solana staking rates read", out.rows.len());
    Ok(out)
}
const INF_POOL: &str = "AYhux5gJzCoeoc1PoJ1VxwPDe22RwcvpHviLDD1oCGvW";
const INF_MINT: &str = "5oVNBeEEQvYi1cX3ir8Dx5n1P7pdxydbGF2X4TxVusJm";

const MSOL_MINT: &str = "mSoLzYCxHdYgdzU16g5QSh3i5K3z3KZK7ytfqcJm7So";

async fn sol_usd(http: &reqwest::Client) -> anyhow::Result<f64> {
    let v = get(http, &format!("https://lite-api.jup.ag/price/v3?ids={SOL_MINT}")).await?;
    let p = n(&v[SOL_MINT]["usdPrice"]);
    anyhow::ensure!(p > 1.0, "no SOL price");
    Ok(p)
}

/// The yearly growth of a rate BTB notes down itself, once at least two days of it are kept (30 at most).
fn own_growth(name: &str, rate: f64) -> Option<f64> {
    let file = format!("ownrates_{name}");
    let now = chrono::Utc::now().timestamp();
    let mut v: Vec<(i64, f64)> = crate::persist::load(&file).unwrap_or_default();
    if v.last().is_none_or(|l| now - l.0 >= 20 * 3600) {
        v.push((now, rate));
        v.retain(|x| now - x.0 <= 30 * 86400);
        crate::persist::save(&file, &v);
    }
    let old = v.iter().rfind(|x| now - x.0 >= 7 * 86400).or(v.first())?;
    (now - old.0 >= 2 * 86400).then(|| grown(rate / old.1, (now - old.0) as f64))
}

/// What one token was worth in SOL on past days, read from the deposits made on chain then: (symbol, time, rate).
/// They carry the 30 day rate until BTB's own daily notes reach that far back (end of January 2027).
const SOL_BEFORE: &[(&str, i64, f64)] = &[
    ("BBSOL", 1795234714, 1.180362923),
    ("BBSOL", 1795674815, 1.181165860),
    ("BBSOL", 1796322215, 1.182382980),
    ("BBSOL", 1796963914, 1.183514509),
    ("BBSOL", 1797478725, 1.184480550),
    ("BNSOL", 1795112890, 1.140973224),
    ("BNSOL", 1795737954, 1.142063046),
    ("BNSOL", 1796245121, 1.142843750),
    ("BNSOL", 1796947550, 1.144112793),
    ("BNSOL", 1797477505, 1.144924752),
    ("BSOL", 1795211089, 1.326933302),
    ("BSOL", 1795725021, 1.327889692),
    ("BSOL", 1796329938, 1.329140287),
    ("BSOL", 1797465368, 1.331452739),
    ("DSOL", 1795587070, 1.226511069),
    ("DSOL", 1796375986, 1.227923923),
    ("DSOL", 1797481199, 1.230134111),
    ("HSOL", 1795232864, 1.197172714),
    ("HSOL", 1795743710, 1.198199657),
    ("HSOL", 1796346319, 1.199241149),
    ("HSOL", 1796644896, 1.199772929),
    ("HSOL", 1797068004, 1.200660566),
    ("JITOSOL", 1795235219, 1.312611530),
    ("JITOSOL", 1795721635, 1.313533514),
    ("JITOSOL", 1796353072, 1.314808254),
    ("JITOSOL", 1796961456, 1.316158502),
    ("JITOSOL", 1797449483, 1.317104499),
    ("JSOL", 1795168183, 1.387394611),
    ("JSOL", 1795746510, 1.388751704),
    ("JSOL", 1796335850, 1.389921197),
    ("JSOL", 1796958298, 1.391305730),
    ("JSOL", 1797447760, 1.392297772),
    ("JUPSOL", 1795222568, 1.220609079),
    ("JUPSOL", 1795752404, 1.221686432),
    ("JUPSOL", 1796358062, 1.222765579),
    ("JUPSOL", 1796963582, 1.224075546),
    ("JUPSOL", 1797480841, 1.224996144),
    ("PSOL", 1795235164, 1.107744859),
    ("PSOL", 1795742336, 1.108792941),
    ("PSOL", 1796358064, 1.109825660),
    ("PSOL", 1796941610, 1.111085457),
    ("PSOL", 1797481046, 1.111953133),
    ("VSOL", 1795131682, 1.181289325),
    ("VSOL", 1795711097, 1.182281286),
    ("VSOL", 1796293777, 1.183436516),
    ("VSOL", 1796566857, 1.183765327),
    ("VSOL", 1797339843, 1.185280603),
];

/// The yearly growth over the last 30 days (up to 38), from BTB's daily notes and SOL_BEFORE.
fn month_growth(symbol: &str, rate: f64) -> Option<f64> {
    let file = format!("ownrates_sol_{}", symbol.to_lowercase());
    let now = chrono::Utc::now().timestamp();
    let mut v: Vec<(i64, f64)> = crate::persist::load(&file).unwrap_or_default();
    if v.last().is_none_or(|l| now - l.0 >= 20 * 3600) {
        v.push((now, rate));
        v.retain(|x| now - x.0 <= 38 * 86400);
        crate::persist::save(&file, &v);
    }
    v.extend(SOL_BEFORE.iter().filter(|x| x.0 == symbol).map(|x| (x.1, x.2)));
    since(&v, now, rate)
}
fn since(notes: &[(i64, f64)], now: i64, rate: f64) -> Option<f64> {
    let old = notes.iter().filter(|x| (30 * 86400..=38 * 86400).contains(&(now - x.0))).max_by_key(|x| x.0)?;
    Some(grown(rate / old.1, (now - old.0) as f64)).filter(|x| (0.0..50.0).contains(x))
}

// ---- the past, from the contracts themselves ----

pub(crate) fn grown(ratio: f64, secs: f64) -> f64 {
    (ratio.powf(YEAR / secs.max(1.0)) - 1.0) * 100.0
}

const MULTICALL3: &str = "0xcA11bde05977b3631167028862bE2a173976CA11";

/// The same calls about `days` ago, and how many seconds ago that block really was.
pub(crate) async fn past(http: &reqwest::Client, cid: i64, days: f64, calls: &[(String, Vec<u8>)]) -> anyhow::Result<(Answers, f64)> {
    let block = |tag: String| async move {
        let v = crate::rpcpool::post(http, cid, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getBlockByNumber", "params": [tag, false] }), Duration::from_secs(12)).await.map_err(anyhow::Error::msg)?;
        let h = |k: &str| v["result"][k].as_str().and_then(|x| u64::from_str_radix(x.trim_start_matches("0x"), 16).ok()).ok_or_else(|| anyhow::anyhow!("no block on {cid}"));
        anyhow::Ok((h("number")?, h("timestamp")?))
    };
    let (top, t1) = block("latest".into()).await?;
    let (b0, t0) = block(format!("0x{:x}", top.saturating_sub(20_000))).await?;
    let per = (t1 - t0) as f64 / (top - b0).max(1) as f64;
    let want = top.saturating_sub((days * 86400.0 / per.max(0.01)) as u64);
    let mut with_time = vec![(MULTICALL3.to_string(), sel("getCurrentBlockTimestamp()"))];
    with_time.extend_from_slice(calls);
    let mut r = crate::positions::mc_at(http, cid, &with_time, Some(want)).await;
    let then = at(&r, 0, 0).filter(|t| *t > 0.0).ok_or_else(|| anyhow::anyhow!("no node with history on {cid}"))?;
    // Some nodes answer an old block with today's state: then this is no history at all.
    let secs = t1 as f64 - then;
    anyhow::ensure!((0.5..2.0).contains(&(secs / (days * 86400.0))), "no node with history on {cid}");
    r.remove(0);
    Ok((r, secs))
}

/// 30 day averages by row id: from contract history where a free node has it, otherwise from the daily rates BTB keeps
/// itself once 20 days of them exist. Renewed once a day.
#[derive(Default, Serialize, Deserialize, Clone)]
struct Means {
    at: i64,
    chain: HashMap<String, f64>,
    days: HashMap<String, Vec<(i64, f32)>>,
}
static MEANS: LazyLock<Mutex<Means>> = LazyLock::new(|| Mutex::new(crate::persist::load("ownrates_means").unwrap_or_default()));

async fn renew_means(http: &reqwest::Client, rows: &[Value]) {
    let now = chrono::Utc::now().timestamp();
    let mut m = MEANS.lock().unwrap().clone();
    if now - m.at < 20 * 3600 {
        return;
    }
    let mut by_chain: HashMap<i64, Vec<(String, (String, Vec<u8>), usize)>> = HashMap::new();
    for r in rows.iter().filter(|r| r["probe"].is_array() && n(&r["tvlUsd"]) >= 100_000.0) {
        by_chain.entry(r["chainId"].as_i64().unwrap_or(0)).or_default().push((s(&r["pool"]).into(), (s(&r["probe"][0]).into(), hexb(s(&r["probe"][1]))), r["probe"][2].as_u64().unwrap_or(0) as usize));
    }
    let read = futures::future::join_all(by_chain.into_iter().map(|(cid, list)| async move {
        let calls: Vec<_> = list.iter().map(|x| x.1.clone()).collect();
        let (now, old) = futures::join!(mc(http, cid, &calls), past(http, cid, 30.0, &calls));
        let Ok((old, secs)) = old else { return vec![] };
        list.iter().enumerate().filter_map(|(i, x)| { let (a, b) = (at(&now, i, x.2)?, at(&old, i, x.2)?); (b > 0.0 && a >= b).then(|| (x.0.clone(), grown(a / b, secs))) }).filter(|x| x.1 < 300.0).collect::<Vec<_>>()
    }))
    .await;
    // Averages of a chain whose history did not answer today stay as they were.
    m.chain.extend(read.into_iter().flatten());
    let live: HashMap<&str, f64> = rows.iter().map(|r| (s(&r["pool"]), n(&r["apy"]))).collect();
    m.chain.retain(|k, _| live.contains_key(k.as_str()));
    m.days.retain(|_, v| v.last().is_some_and(|l| now - l.0 < 30 * 86400));
    for (id, apy) in live {
        let v = m.days.entry(id.to_string()).or_default();
        v.push((now, apy as f32));
        v.retain(|x| now - x.0 <= 30 * 86400);
    }
    m.at = now;
    crate::persist::save("ownrates_means", &m);
    *MEANS.lock().unwrap() = m;
}

// ---- the store ----

static KEPT: LazyLock<Mutex<HashMap<String, Kept>>> = LazyLock::new(|| Mutex::new(crate::persist::load("ownrates").unwrap_or_default()));
type Built = (Arc<Vec<Value>>, Arc<Vec<Value>>);
static BUILT: LazyLock<Mutex<Option<Built>>> = LazyLock::new(Default::default);
static RUN: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(Default::default);

fn keep(name: &str, out: Out) {
    KEPT.lock().unwrap().insert(name.into(), Kept { at: chrono::Utc::now().timestamp(), out });
}

fn build(merkl: &[crate::merkl::Opp]) -> Built {
    let now = chrono::Utc::now().timestamp();
    let extra: HashMap<(i64, &str), f64> = merkl.iter().filter(|o| !o.restricted).map(|o| ((o.chain, o.address.as_str()), o.apr)).collect();
    let means = MEANS.lock().unwrap();
    let (mut rows, mut markets) = (Vec::new(), Vec::new());
    for k in KEPT.lock().unwrap().values().filter(|k| now - k.at < KEEP_SECS) {
        for r in &k.out.rows {
            let mut r = r.clone();
            let id = s(&r["pool"]).to_string();
            // Rewards paid through Merkl on the deposit contract itself, where the protocol did not name any.
            if n(&r["apyReward"]) == 0.0 && let Some(apr) = r["address"].as_str().and_then(|a| extra.get(&(r["chainId"].as_i64()?, a))).copied() {
                r["apyReward"] = json!(apr);
                r["apy"] = json!(n(&r["apyBase"]) + apr);
            }
            if r["apyMean30d"].is_null() {
                let own = means.days.get(&id).filter(|v| v.first().is_some_and(|f| now - f.0 >= 20 * 86400)).map(|v| v.iter().map(|x| x.1 as f64).sum::<f64>() / v.len() as f64);
                r["apyMean30d"] = json!(means.chain.get(&id).copied().or(own));
            }
            r["asOf"] = json!(chrono::DateTime::from_timestamp(k.at, 0).map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)));
            if let Some(o) = r.as_object_mut() {
                o.remove("probe");
            }
            rows.push(r);
        }
        markets.extend(k.out.markets.iter().cloned());
    }
    rows.sort_by(|a, b| n(&b["tvlUsd"]).total_cmp(&n(&a["tvlUsd"])).then_with(|| s(&a["pool"]).cmp(s(&b["pool"]))));
    (Arc::new(rows), Arc::new(markets))
}

/// For /health: what each source said last, and the lists made of it.
pub fn mem_stats() -> Value {
    let of = |l: &[Value]| l.iter().map(crate::memreport::value_bytes).sum::<usize>();
    let (n, kept) = KEPT.lock().unwrap().values().fold((0, 0), |a, k| (a.0 + k.out.rows.len() + k.out.markets.len(), a.1 + of(&k.out.rows) + of(&k.out.markets)));
    let built = BUILT.lock().unwrap().clone().map_or(0, |b| of(&b.0) + of(&b.1));
    crate::memreport::line(n, kept + built)
}

async fn timed<'a>(name: &'static str, f: futures::future::BoxFuture<'a, Read>) -> (&'static str, Read, u64) {
    let t = std::time::Instant::now();
    let r = tokio::time::timeout(Duration::from_mins(2), f).await.unwrap_or_else(|_| Err(anyhow::anyhow!("took over 2 minutes")));
    (name, r, t.elapsed().as_millis() as u64)
}

/// Reads every protocol. Answers how each one went.
pub async fn refresh(http: &reqwest::Client) -> Map<String, Value> {
    let _one = RUN.lock().await;
    let compound = async {
        let majors = comet_majors(http).await?;
        let comp = majors["COMP"];
        // The base coins a comet can be priced in; COMP itself is never one.
        let units: HashMap<String, f64> = majors.into_iter().filter(|(k, _)| k != "COMP").collect();
        let chains: std::collections::BTreeSet<i64> = COMETS.iter().map(|c| c.0).collect();
        let mut out = Out::default();
        for o in compound_all(http, chains, comp, &units).await {
            out.rows.extend(o.rows);
            out.markets.extend(o.markets);
        }
        anyhow::ensure!(!out.rows.is_empty(), "compound-v3: no chain read");
        anyhow::Ok(out)
    };
    use futures::future::BoxFuture;
    let jobs: Vec<(&'static str, BoxFuture<Read>)> = vec![
        ("aave-v3", Box::pin(aave_v3(http))),
        ("aave-v4", Box::pin(aave_v4(http))),
        ("sparklend", Box::pin(aave_copy(http, "sparklend", 1, "0xC13e21B648A5Ee794902342038FF3aDAB66BE987", None))),
        ("hyperlend", Box::pin(aave_copy(http, "hyperlend-pooled", 999, HYPERLEND_POOL, None))),
        ("hypurrfi", Box::pin(aave_copy(http, "hypurrfi-pooled", 999, "0xcecce0eb9dd2ef7996e01e25dd70e461f918a14b", Some(HYPERLEND_POOL)))),
        ("felix", Box::pin(felix(http))),
        ("hype-growth", Box::pin(hype_growth(http))),
        ("spark-savings", Box::pin(spark_savings(http))),
        ("compound-v3", Box::pin(compound)),
        ("compound-v2", Box::pin(ctokens(http, "compound-v2", 1, "0x3d9819210A31b4961b30EF54bE2aeD79B9c9Cd3B", Some(12.0)))),
        ("moonwell-base", Box::pin(ctokens(http, "moonwell-lending", 8453, "0xfBb21d0380beE3312B33c4353c8936a0F13EF26C", None))),
        ("moonwell-optimism", Box::pin(ctokens(http, "moonwell-lending", 10, "0xCa889f40aae37FFf165BccF69aeF1E82b5C511B9", None))),
        ("venus", Box::pin(venus(http))),
        ("fluid", Box::pin(fluid(http))),
        ("jupiter", Box::pin(jupiter(http))),
        ("kamino", Box::pin(kamino(http))),
        ("euler", Box::pin(euler(http))),
        ("suilend", Box::pin(sui_lending(http, crate::sui::lend::Project::Suilend))),
        ("navi", Box::pin(sui_lending(http, crate::sui::lend::Project::Navi))),
        ("yearn", Box::pin(yearn(http))),
        ("eth-staking", Box::pin(eth_staking(http))),
        ("sol-staking", Box::pin(sol_staking(http))),
    ];
    let mut notes = Map::new();
    let done = futures::future::join_all(jobs.into_iter().map(|(name, f)| timed(name, f))).await;
    for (name, r, ms) in done {
        match r {
            Ok(o) if !(o.rows.is_empty() && o.markets.is_empty()) => {
                notes.insert(name.into(), json!({ "rows": o.rows.len(), "markets": o.markets.len(), "ms": ms }));
                keep(name, o);
            }
            Ok(_) => { notes.insert(name.into(), json!({ "failed": "no rows", "ms": ms })); }
            Err(e) => {
                tracing::warn!(source = name, error = %e, "rates source failed; keeping its last answer");
                notes.insert(name.into(), json!({ "failed": e.to_string(), "ms": ms }));
            }
        }
    }
    let all: Vec<Value> = KEPT.lock().unwrap().values().flat_map(|k| k.out.rows.clone()).collect();
    renew_means(http, &all).await;
    let merkl = crate::merkl::opportunities(http).await;
    let kept = KEPT.lock().unwrap().clone();
    crate::persist::save("ownrates", &kept);
    *BUILT.lock().unwrap() = Some(build(&merkl));
    crate::feedgen::bump();
    notes
}

async fn current(http: &reqwest::Client) -> Built {
    if let Some(b) = BUILT.lock().unwrap().as_ref() {
        return b.clone();
    }
    // Right after a start: what the last run kept on disk, or the first read when there is none.
    if KEPT.lock().unwrap().values().any(|k| !k.out.markets.is_empty()) {
        let b = build(&[]);
        if !b.0.is_empty() {
            return b;
        }
    }
    refresh(http).await;
    BUILT.lock().unwrap().clone().unwrap_or_default()
}

/// Every place to lend or stake, largest first.
pub async fn rows(http: &reqwest::Client) -> Arc<Vec<Value>> {
    current(http).await.0
}
/// Every pooled lending market with what it lends and what it takes as collateral.
pub async fn markets(http: &reqwest::Client) -> Arc<Vec<Value>> {
    current(http).await.1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cap_limits_what_can_be_borrowed() {
        assert_eq!(under_cap(350e6, 90e6, 100e6), 10e6);
        assert_eq!((under_cap(5e6, 90e6, 100e6), under_cap(5e6, 120e6, 100e6), under_cap(5e6, 90e6, 0.0)), (5e6, 0.0, 5e6));
    }

    #[test]
    fn a_v4_reward_counts_only_when_everyone_gets_it() {
        let w = |side: &str, pct: &str, texts: &[&str], end: &str| json!({ "startDate": "2026-12-01T00:00:00Z", "endDate": end, side: { "normalized": pct }, "criteria": texts.iter().map(|t| json!({ "text": t })).collect::<Vec<_>>() });
        let (now, end) = ("2026-12-30T04:00:00Z", "2026-12-31T19:00:00Z");
        let base_usdc = json!([
            w("s", "1.5135", &["Supply USDC on Coinbase Stocks Hub"], end),
            w("b", "0.86", &["Borrow USDC on Coinbase Stocks Hub"], end),
            w("b", "1.11", &["Borrow USDC on the Coinbase Stocks Spoke. Only positions opened after October 20, 2026, at 19:00 UTC are eligible."], end),
            w("b", "0.7", &["Borrow USDC on Coinbase Stocks Hub"], end),
        ]);
        assert!((v4_reward(&base_usdc, "s", now) - 1.5135).abs() < 1e-9);
        assert!((v4_reward(&base_usdc, "b", now) - 1.56).abs() < 1e-9);
        assert_eq!(v4_reward(&json!([w("s", "5.38", &["Supply USDe on Plus Hub", "Keep health factor below 2 on the Ethena Ecosystem Spoke."], end)]), "s", now), 0.0);
        assert_eq!(v4_reward(&json!([w("s", "2.5", &["Supply AAPLc on Coinbase Stocks Hub"], "2026-12-29T00:00:00Z")]), "s", now), 0.0);
        assert_eq!((v4_reward(&json!([]), "s", now), v4_reward(&Value::Null, "s", now)), (0.0, 0.0));
    }

    #[test]
    fn the_cap_is_read_from_the_packed_settings() {
        let mut b = [0u8; 32];
        b[16..].copy_from_slice(&((7u128 << 116) | (1_234_567u128 << 80) | 0xffff).to_be_bytes());
        assert_eq!((borrow_cap(&b), borrow_cap(&[])), (1_234_567.0, 0.0));
    }

    #[test]
    fn a_line_under_the_most_to_borrow_is_not_believed() {
        let a = |ltv: f64, liq: Option<f64>| asset(Asset { symbol: "WETH", address: "0x1", ltv, liq, borrowable: false, borrow_apy: 0.0, borrow_reward: 0.0, available: 0.0, supplied: 0.0 })["liqLtv"].clone();
        assert_eq!((a(0.8, Some(0.83)), a(0.8, Some(0.8))), (json!(0.83), json!(0.8)));
        assert!(a(0.8, Some(0.0)).is_null() && a(0.8, Some(8.3)).is_null() && a(0.8, None).is_null() && a(0.0, Some(0.5)).is_null());
    }

    #[test]
    fn absurd_rows_are_left_out() {
        let r = |tvl: f64, base: f64| row(Row { project: "x", chain: 1, key: "k".into(), symbol: "USDC", meta: None, tvl, base, reward: 0.0, underlying: "0x", address: None, probe: None });
        assert!(r(1e6, 4.0).is_some());
        assert!(r(4.7e31, 4.0).is_none());
        assert!(r(1e6, 9e9).is_none());
        assert!(r(f64::NAN, 4.0).is_none());
    }

    #[test]
    fn a_month_needs_a_note_that_old() {
        let day = 86400;
        let now = 100 * day;
        assert_eq!(since(&[(now - 29 * day, 1.0)], now, 1.01), None);
        assert_eq!(since(&[(now - 45 * day, 1.0)], now, 1.01), None);
        // The nearest one past 30 days counts.
        let x = since(&[(now - 36 * day, 1.0), (now - 31 * day, 1.005), (now - 5 * day, 1.009)], now, 1.01).unwrap();
        assert!((x - grown(1.01 / 1.005, 31.0 * day as f64)).abs() < 1e-9);
    }

    #[test]
    fn growth_is_yearly() {
        // 1% in 73 days, five times a year.
        assert!((grown(1.01, YEAR / 5.0) - 5.101).abs() < 0.001);
    }

    #[test]
    fn stake_pool_tail_with_and_without_options() {
        let mut b = vec![0u8; 611];
        b[258..266].copy_from_slice(&1_100u64.to_le_bytes());
        b[266..274].copy_from_slice(&1_000u64.to_le_bytes());
        // No optional part set: eight flags and the fixed parts between them.
        let end = 346 + 1 + 1 + 1 + 32 + 1 + 1 + 1 + 17 + 1 + 16 + 1;
        b[end..end + 8].copy_from_slice(&1_000u64.to_le_bytes());
        b[end + 8..end + 16].copy_from_slice(&1_090u64.to_le_bytes());
        assert_eq!(stake_pool(&b), Some((1_100.0, 1_000.0, 1_090.0, 1_000.0)));
        assert_eq!(stake_pool(&b[..200]), None);
        // The pool names its own token; an empty or cut account names none.
        let jup = "jupSoLaHXQiZZTSfEWMTRRgpnyFm8f6sZdosWBjx93v";
        let mut named = vec![0u8; 400];
        assert_eq!(pool_mint(&named), None);
        named[162..194].copy_from_slice(&bs58::decode(jup).into_vec().unwrap());
        assert_eq!((pool_mint(&named).as_deref(), pool_mint(&named[..190])), (Some(jup), None));
    }

    /// Live: reads every source and writes the rows to OWNRATES_OUT for the comparison script.
    /// cargo test ownrates_live -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn ownrates_live() {
        let http = reqwest::Client::builder().user_agent("btb-rates").build().unwrap();
        crate::rpcpool::refresh(&http).await;
        crate::rpcpool::rank(&http).await;
        let t = std::time::Instant::now();
        let notes = refresh(&http).await;
        println!("{}", serde_json::to_string_pretty(&notes).unwrap());
        let (r, m) = (rows(&http).await, markets(&http).await);
        println!("rows {} markets {} means {} in {:?}", r.len(), m.len(), r.iter().filter(|x| !x["apyMean30d"].is_null()).count(), t.elapsed());
        if let Ok(p) = std::env::var("OWNRATES_OUT") {
            std::fs::write(p, serde_json::to_vec(&json!({ "rows": *r, "markets": *m })).unwrap()).unwrap();
        }
    }
}
