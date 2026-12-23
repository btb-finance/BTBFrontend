//! Background jobs that fill the yield index (src/store.rs): Morpho vaults and Aave V3 reserves read from their own
//! contracts, and the other lending, savings and staking markets from BTB's own rates (src/ownrates.rs).
//! Every job replaces its own source as a whole, so a market that disappears upstream disappears here too.

use crate::store::{Index, Market};
use serde_json::Value;
use std::time::Duration;

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn chain_name(id: i64) -> &'static str {
    match id {
        1 => "Ethereum", 8453 => "Base", 56 => "BNB Chain", 42161 => "Arbitrum", 10 => "Optimism", 137 => "Polygon",
        43114 => "Avalanche", 130 => "Unichain", 4663 => "Robinhood Chain", 999 => "HyperEVM", 143 => "Monad", 5042 => "Arc",
        196 => "X Layer", 747474 => "Katana", 988 => "Stable", 4217 => "Tempo",
        _ => "Other",
    }
}

/// Runs `job` now and then every `every`, logging how it went.
pub fn every<F, Fut>(name: &'static str, every: Duration, job: F)
where
    F: Fn() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = anyhow::Result<usize>> + Send,
{
    tokio::spawn(async move {
        loop {
            let started = std::time::Instant::now();
            crate::lastrun::job(name, "start");
            let res = job().await;
            crate::lastrun::job(name, "done");
            match res {
                Ok(n) => {
                    crate::feedgen::bump();
                    tracing::info!(job = name, markets = n, ms = started.elapsed().as_millis() as u64, "indexed")
                }
                Err(e) => tracing::warn!(job = name, error = %e, "index job failed; keeping the last markets"),
            }
            tokio::time::sleep(every).await;
        }
    });
}

async fn get_json(http: &reqwest::Client, url: &str) -> anyhow::Result<Value> {
    let r = http.get(url).timeout(Duration::from_secs(20)).send().await?;
    if !r.status().is_success() {
        anyhow::bail!("{url}: HTTP {}", r.status());
    }
    Ok(r.json().await?)
}

// ---- Morpho vaults (src/morpho_blue.rs) ----

/// Every listed vault (V1 and V2) on our chains, with its live size and what it earned over 1, 7 and 30 days.
pub async fn morpho(index: &Index, http: &reqwest::Client) -> anyhow::Result<usize> {
    crate::morpho_blue::seed(index.markets.read().await.values().filter(|m| m.source == "morpho").filter_map(|m| Some((m.chain_id, m.address.clone()?.to_lowercase()))).collect());
    let mut rates = Vec::new();
    let mut fresh = Vec::new();
    for v in crate::morpho_blue::vaults(http).await {
        // A young vault has no price from a week ago; one with no past at all has no rate to show.
        let Some(base) = v.apy[0].or(v.apy[1]).or(v.apy[2]) else { continue };
        if !(-1.0..300.0).contains(&base) {
            continue;
        }
        rates.extend(crate::ownrates::morpho_row(&v, base));
        fresh.push(Market {
            id: format!("vault:{}:{}", v.chain, v.address),
            kind: "vault".into(),
            chain_id: v.chain,
            chain: chain_name(v.chain).into(),
            protocol: "Morpho".into(),
            name: v.name,
            address: Some(v.address),
            asset_symbol: v.asset_symbol,
            asset_address: Some(v.asset),
            curator: v.curator,
            tvl_usd: v.tvl_usd,
            apy_base: base,
            apy_reward: 0.0,
            apy_1d: v.apy[0],
            apy_7d: v.apy[1],
            apy_30d: v.apy[2],
            listed: true,
            source: "morpho".into(),
            updated_at: now(),
        });
    }
    anyhow::ensure!(!fresh.is_empty(), "no Morpho vault could be read");
    let n = fresh.len();
    crate::ownrates::set_morpho(http, rates).await;
    index.replace_source("morpho", fresh).await;
    Ok(n)
}

// ---- Aave V3: reserves read from the Pool on each chain (public RPCs, no keys) ----

/// (chainId, Pool address from the BTB registry, DefiLlama price chain name). Reads go through the shared RPC pool.
const AAVE: &[(i64, &str, &str)] = &[
    (1, "0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2", "ethereum"),
    (8453, "0xA238Dd80C259a72e81d7e4664a9801593F98d1c5", "base"),
    (42161, "0x794a61358D6845594F94dc1DB02A252b5b4814aD", "arbitrum"),
    (10, "0x794a61358D6845594F94dc1DB02A252b5b4814aD", "optimism"),
    (137, "0x794a61358D6845594F94dc1DB02A252b5b4814aD", "polygon"),
    (43114, "0x794a61358D6845594F94dc1DB02A252b5b4814aD", "avax"),
    (56, "0x6807dc923806fE8Fd134338EABCA509979a7e0cB", "bsc"),
    (100, "0xb50201558B00496A145fE76f7424749556E326D8", "xdai"),
];

/// Many contract reads bundled into one call (Multicall3). A JSON-RPC batch is refused by several free nodes (some allow
/// three calls), which used to drop the whole chain. Returns each call's hex result (None when that call failed).
async fn eth_calls(http: &reqwest::Client, chain: i64, calls: &[(String, String)]) -> Vec<Option<String>> {
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let bytes = |h: &str| { let h = h.trim_prefix("0x"); (0..h.len() / 2).filter_map(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).ok()).collect::<Vec<u8>>() };
    let raw: Vec<(String, Vec<u8>)> = calls.iter().map(|(to, d)| (to.clone(), bytes(d))).collect();
    crate::positions::mc(http, chain, &raw).await.into_iter().map(|r| r.map(|b| format!("0x{}", hex(&b)))).collect()
}

fn words(hex: &str) -> Vec<&str> {
    let h = hex.trim_prefix("0x");
    (0..h.len() / 64).map(|i| &h[i * 64..(i + 1) * 64]).collect()
}
fn word_u128(w: &str) -> f64 {
    // Rates fit in 128 bits; f64 keeps enough precision for an APY.
    u128::from_str_radix(&w[w.len().saturating_sub(32)..], 16).map(|x| x as f64).unwrap_or(0.0)
}
fn word_addr(w: &str) -> String {
    format!("0x{}", &w[24..])
}
/// An ERC-20 symbol: an ABI string, or bytes32 for a few old tokens.
fn decode_symbol(hex: &str) -> String {
    let w = words(hex);
    let bytes = |h: &str| (0..h.len() / 2).filter_map(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).ok()).collect::<Vec<u8>>();
    if w.len() >= 3 {
        let len = u128::from_str_radix(w[1], 16).unwrap_or(0) as usize;
        let data: String = w[2..].concat();
        let b = bytes(&data);
        return String::from_utf8_lossy(&b[..len.min(b.len())]).to_string();
    }
    if let Some(first) = w.first() {
        return String::from_utf8_lossy(&bytes(first)).trim_end_matches('\0').to_string();
    }
    "?".into()
}
fn pad_addr(a: &str) -> String {
    format!("{:0>64}", a.trim_prefix("0x").to_lowercase())
}
const SECONDS_PER_YEAR: f64 = 31_536_000.0;
fn ray_apy_pct(rate: f64) -> f64 {
    ((1.0 + rate / 1e27 / SECONDS_PER_YEAR).powf(SECONDS_PER_YEAR) - 1.0) * 100.0
}

async fn aave_chain(http: &reqwest::Client, chain: i64, pool: &str, price_chain: &str) -> anyhow::Result<Vec<Market>> {
    // getReservesList()
    let list = eth_calls(http, chain, &[(pool.to_string(), "0xd1946dbc".into())]).await;
    let list = list.first().cloned().flatten().ok_or_else(|| anyhow::anyhow!("getReservesList failed"))?;
    let w = words(&list);
    let n = w.get(1).map(|x| u128::from_str_radix(x, 16).unwrap_or(0) as usize).unwrap_or(0);
    let assets: Vec<String> = w.iter().skip(2).take(n).map(|x| word_addr(x)).collect();
    // getReserveData(asset), symbol(), decimals() for each asset.
    let mut calls = Vec::new();
    for a in &assets {
        calls.push((pool.to_string(), format!("0x35ea6a75{}", pad_addr(a))));
        calls.push((a.clone(), "0x95d89b41".into()));
        calls.push((a.clone(), "0x313ce567".into()));
    }
    let res = eth_calls(http, chain, &calls).await;
    // aToken totalSupply() for the size of each market.
    let mut reserves = Vec::new();
    for (i, a) in assets.iter().enumerate() {
        // Every listed reserve answers this, so a gap means the read is not whole.
        let rd = res[i * 3].clone().ok_or_else(|| anyhow::anyhow!("getReserveData({a}) did not answer"))?;
        let rw = words(&rd);
        if rw.len() < 9 {
            continue;
        }
        let cfg = u128::from_str_radix(&rw[0][rw[0].len() - 32..], 16).unwrap_or(0);
        let bit = |n: u32| (cfg >> n) & 1 == 1;
        let (active, frozen, paused) = (bit(56), bit(57), bit(60));
        let symbol = res[i * 3 + 1].as_deref().map(decode_symbol).unwrap_or_else(|| "?".into());
        let decimals = res[i * 3 + 2].as_deref().map(|h| word_u128(words(h).first().copied().unwrap_or("0")) as i32).unwrap_or(18);
        reserves.push((a.clone(), symbol, decimals, word_u128(rw[2]), word_addr(rw[8]), active && !frozen && !paused));
    }
    let supply = eth_calls(http, chain, &reserves.iter().map(|r| (r.4.clone(), "0x18160ddd".to_string())).collect::<Vec<_>>()).await;
    anyhow::ensure!(supply.iter().all(Option::is_some), "a market size did not answer");
    // USD prices from DefiLlama's price API, all assets in one call.
    let keys = reserves.iter().map(|r| format!("{price_chain}:{}", r.0)).collect::<Vec<_>>().join(",");
    let prices = get_json(http, &format!("https://coins.llama.fi/prices/current/{keys}")).await.unwrap_or(Value::Null);
    let mut out = Vec::new();
    for (i, (asset, symbol, decimals, rate, _atoken, open)) in reserves.into_iter().enumerate() {
        if !open {
            continue;
        }
        let total = supply[i].as_deref().map(|h| word_u128(words(h).first().copied().unwrap_or("0"))).unwrap_or(0.0);
        // The live on-chain price first (prices.rs), DefiLlama's otherwise.
        let price = crate::prices::usd_of(&[(chain, asset.to_lowercase())]).into_values().next().unwrap_or_else(|| prices["coins"][format!("{price_chain}:{asset}")]["price"].as_f64().unwrap_or(0.0));
        out.push(Market {
            id: format!("lend:{chain}:aave-v3:{asset}"),
            kind: "lend".into(),
            chain_id: chain,
            chain: chain_name(chain).into(),
            protocol: "Aave V3".into(),
            name: format!("Aave V3 {symbol}"),
            address: Some(pool.to_lowercase()),
            asset_symbol: symbol,
            asset_address: Some(asset),
            curator: None,
            tvl_usd: total / 10f64.powi(decimals) * price,
            apy_base: ray_apy_pct(rate),
            apy_reward: 0.0,
            apy_1d: None,
            apy_7d: None,
            apy_30d: None,
            listed: true,
            source: "aave".into(),
            updated_at: now(),
        });
    }
    Ok(out)
}

/// The Aave rows of one chain from the last good read, up to a day old.
fn kept_rows<'a>(rows: impl Iterator<Item = &'a Market>, chain: i64, now: i64) -> Vec<Market> {
    rows.filter(|m| m.source == "aave" && m.chain_id == chain && now - m.updated_at < 86_400).cloned().collect()
}

pub async fn aave(index: &Index, http: &reqwest::Client) -> anyhow::Result<usize> {
    let all = futures::future::join_all(AAVE.iter().map(|(c, p, pc)| aave_chain(http, *c, p, pc))).await;
    anyhow::ensure!(all.iter().any(|r| r.as_ref().is_ok_and(|m| !m.is_empty())), "no Aave reserves read");
    let mut fresh = Vec::new();
    for (res, (chain, ..)) in all.into_iter().zip(AAVE) {
        match res {
            Ok(m) if !m.is_empty() => fresh.extend(m),
            other => {
                // The chain's last good rates stay (their updatedAt says how old they are) instead of vanishing.
                let kept = kept_rows(index.markets.read().await.values(), *chain, now());
                tracing::warn!(chain, kept = kept.len(), error = %other.err().map(|e| e.to_string()).unwrap_or_else(|| "no reserves".into()), "aave chain not read");
                fresh.extend(kept);
            }
        }
    }
    let n = fresh.len();
    index.replace_source("aave", fresh).await;
    Ok(n)
}

// ---- Everything else: BTB's own rates (src/ownrates.rs) ----

/// Project → (name, kind). Aave V3 and Morpho have their own jobs above.
fn rates_project(p: &str) -> Option<(&'static str, &'static str)> {
    Some(match p {
        "compound-v3" => ("Compound V3", "lend"),
        "sparklend" => ("SparkLend", "lend"),
        "spark-savings" => ("Spark Savings", "savings"),
        "euler-v2" => ("Euler", "lend"),
        "fluid-lending" => ("Fluid", "lend"),
        "moonwell-lending" => ("Moonwell", "lend"),
        "venus-core-pool" => ("Venus", "lend"),
        "silo-v2" => ("Silo", "lend"),
        "aave-v4" => ("Aave V4", "lend"),
        "lido" => ("Lido", "stake"),
        "ether.fi-stake" => ("ether.fi", "stake"),
        "rocket-pool" => ("Rocket Pool", "stake"),
        "coinbase-wrapped-staked-eth" => ("Coinbase", "stake"),
        "binance-staked-eth" => ("Binance", "stake"),
        "kelp" => ("Kelp", "stake"),
        "renzo" => ("Renzo", "stake"),
        "frax-ether" => ("Frax", "stake"),
        "stakewise-v3" => ("StakeWise", "stake"),
        "meth-protocol" => ("Mantle", "stake"),
        "liquid-collective" => ("Liquid Collective", "stake"),
        _ => return None,
    })
}

pub async fn rates(index: &Index, http: &reqwest::Client) -> anyhow::Result<usize> {
    let notes = crate::ownrates::refresh(http).await;
    let failed: Vec<&String> = notes.iter().filter(|(_, v)| !v["failed"].is_null()).map(|(k, _)| k).collect();
    if !failed.is_empty() {
        tracing::warn!(?failed, "rates sources that kept their last answer");
    }
    let mut fresh = Vec::new();
    for p in crate::ownrates::rows(http).await.iter() {
        let Some((name, kind)) = p["project"].as_str().and_then(rates_project) else { continue };
        let chain = p["chainId"].as_i64().unwrap_or(0);
        let tvl = p["tvlUsd"].as_f64().unwrap_or(0.0);
        if chain <= 0 || tvl < 100_000.0 {
            continue;
        }
        let symbol = p["symbol"].as_str().unwrap_or("?").to_string();
        let meta = p["poolMeta"].as_str();
        fresh.push(Market {
            id: format!("{kind}:{}", p["pool"].as_str().unwrap_or("")),
            kind: kind.into(),
            chain_id: chain,
            chain: crate::portfolio::chain_label(chain),
            protocol: name.into(),
            name: meta.map(|m| format!("{name} {symbol} ({m})")).unwrap_or_else(|| format!("{name} {symbol}")),
            address: p["address"].as_str().map(String::from),
            asset_symbol: symbol,
            asset_address: p["underlyingTokens"][0].as_str().map(|s| s.to_lowercase()),
            curator: None,
            tvl_usd: tvl,
            apy_base: p["apyBase"].as_f64().unwrap_or(0.0),
            apy_reward: p["apyReward"].as_f64().unwrap_or(0.0),
            apy_1d: None,
            apy_7d: None,
            apy_30d: p["apyMean30d"].as_f64(),
            listed: false,
            source: "btb".into(),
            updated_at: now(),
        });
    }
    anyhow::ensure!(!fresh.is_empty(), "no rates read");
    let n = fresh.len();
    index.replace_source("btb", fresh).await;
    // Rows the old DefiLlama job left behind.
    index.replace_source("llama", vec![]).await;
    Ok(n)
}
