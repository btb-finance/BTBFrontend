//! The token registry: one record per token address, kept on disk (BTB_DATA_DIR) and in memory, so every part of
//! BTB reads the same facts instead of each keeping its own copy.
//!
//! Step 1 (this file): every tokenized stock, ETF and real world asset in the RWA catalog (src/rwa.rs), on every chain
//! it lives on, with its pools on every DEX (DexScreener's per-token pool list, up to 30 pools a token, deepest
//! first), its live price from its deepest pool, its logo and the ticker it tracks. Built once a day, about 15
//! minutes at DexScreener's rate limit; a restart reads the last build from disk at once.
//!
//! The pools found here also feed the Discover pool list (src/poolsync.rs), so a stock pool shows on the site and
//! in search_pools even when it is too small for the top-100 lists other sources give.

use crate::tools::{bad, opt_num, opt_str, ToolError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, RwLock};
use std::time::Duration;

/// Pools below this TVL are not kept.
const MIN_POOL_TVL: f64 = 1_000.0;
/// Stock pools from this TVL go into the Discover pool list (they trade little, so no volume floor).
pub const LIST_TVL: f64 = 10_000.0;

#[derive(Clone, Serialize, Deserialize)]
pub struct Pool {
    pub chain_id: i64,
    pub id: String,
    /// DexScreener's DEX id with its version label: uniswap_v3, uniswap_v4, aero, aerodrome, pancakeswap_v3...
    pub dex: String,
    pub tokens: [String; 2],
    pub symbols: [String; 2],
    pub tvl: f64,
    pub volume24h: f64,
    pub txns24h: f64,
    pub change24h: Option<f64>,
    pub url: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Token {
    /// The catalog's chain key: base, robinhood, ethereum, bsc, solana...
    pub chain: String,
    pub chain_id: i64,
    pub address: String,
    pub symbol: String,
    pub name: String,
    /// stock, etf, gold, treasury, commodity...
    pub kind: String,
    /// The plain ticker a tokenized stock or ETF tracks (NVDA for NVDAc, NVDAX, NVDAON...).
    pub ticker: Option<String>,
    pub issuer: Option<String>,
    pub logo: Option<String>,
    /// From the token's deepest pool.
    pub price_usd: Option<f64>,
    /// TVL of all its pools.
    pub liquidity_usd: f64,
    /// Indexes into Registry::pools, deepest first.
    pub pools: Vec<usize>,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Registry {
    pub built_at: i64,
    pub tokens: Vec<Token>,
    pub pools: Vec<Pool>,
}

static REG: LazyLock<RwLock<Arc<Registry>>> = LazyLock::new(|| RwLock::new(Arc::new(crate::persist::load("assets").unwrap_or_default())));

pub fn get() -> Arc<Registry> {
    REG.read().unwrap().clone()
}

/// Where each (chain key, address) sits in the registry's token list, rebuilt when the registry changes.
fn index_of(chain: &str, address: &str) -> Option<usize> {
    static IDX: LazyLock<RwLock<((i64, usize), HashMap<(String, String), usize>)>> = LazyLock::new(Default::default);
    let reg = get();
    let stamp = (reg.built_at, reg.tokens.len());
    if IDX.read().unwrap().0 != stamp {
        let map = reg.tokens.iter().enumerate().map(|(i, t)| ((t.chain.clone(), t.address.clone()), i)).collect();
        *IDX.write().unwrap() = (stamp, map);
    }
    let a = if chain == "solana" { address.to_string() } else { address.to_lowercase() };
    IDX.read().unwrap().1.get(&(chain.to_string(), a)).copied()
}

/// The best price for one token address, shared by every tool: live from on-chain pools (src/prices.rs, read
/// every 10 seconds) when the price reader has it, else the registry's daily price from its deepest pool.
pub fn best_price(chain: &str, address: &str) -> Option<(f64, &'static str)> {
    if let Some((id, _)) = chain_of(chain).filter(|(id, _)| *id != 0)
        && let Some((_, _, t)) = crate::prices::by_address(&[(id, address.to_lowercase())]).into_iter().find(|x| x.2.live)
    {
        return Some((t.usd, "live on-chain pool, every 10 seconds"));
    }
    let reg = get();
    let t = &reg.tokens[index_of(chain, address)?];
    t.price_usd.map(|p| (p, "deepest pool, daily"))
}

/// What the registry knows about one address, for other tools to add to their rows: price (live when there is
/// one), liquidity of all its pools and how many pools it has. Null fields when the registry has not seen it.
pub fn chain_view(chain: &str, address: &str) -> Value {
    let reg = get();
    let Some(i) = index_of(chain, address) else { return json!({}) };
    let t = &reg.tokens[i];
    let price = best_price(chain, address);
    json!({ "priceUsd": price.map(|p| p.0), "priceSource": price.map(|p| p.1), "liquidityUsd": t.liquidity_usd.round(), "pools": t.pools.len() })
}

/// Catalog chain key to (chain id, DexScreener chain id). Chains DexScreener has no pools for are left out.
fn chain_of(key: &str) -> Option<(i64, &'static str)> {
    Some(match key {
        "ethereum" => (1, "ethereum"),
        "base" => (8453, "base"),
        "bsc" => (56, "bsc"),
        "arbitrum" => (42161, "arbitrum"),
        "robinhood" => (4663, "robinhood"),
        "avalanche" => (43114, "avalanche"),
        "hyperevm" => (999, "hyperevm"),
        "mantle" => (5000, "mantle"),
        "ink" => (57073, "ink"),
        "solana" => (0, "solana"),
        _ => return None,
    })
}

fn f(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0.0)
}

/// EVM addresses compare lowercase; Solana addresses keep their case.
fn key(chain_id: i64, a: &str) -> String {
    if chain_id == 0 { a.to_string() } else { a.to_lowercase() }
}

/// DexScreener's DEX id plus its version label, in the shape the pool list's brand rules read.
fn dex_id(p: &Value) -> String {
    let id = p["dexId"].as_str().unwrap_or("?").to_lowercase();
    let label = p["labels"].as_array().and_then(|l| l.iter().filter_map(Value::as_str).find(|x| x.len() == 2 && x.starts_with('v'))).map(str::to_lowercase);
    match (id.as_str(), label) {
        ("aero", _) => "aero_slipstream".into(),
        ("aerodrome", None) => "aerodrome_slipstream".into(),
        (_, Some(v)) => format!("{id}_{v}"),
        _ => id,
    }
}

async fn token_pairs(http: &reqwest::Client, ds_chain: &str, address: &str) -> Option<Vec<Value>> {
    for attempt in 0..3 {
        let r = http.get(format!("https://api.dexscreener.com/token-pairs/v1/{ds_chain}/{address}")).timeout(Duration::from_secs(20)).send().await.ok()?;
        if r.status().as_u16() == 429 {
            tokio::time::sleep(Duration::from_secs(20 * (attempt + 1))).await;
            continue;
        }
        return r.json::<Vec<Value>>().await.ok();
    }
    None
}

/// Rebuilds the registry from the RWA catalog and DexScreener, saves it to disk and publishes it.
pub async fn refresh(http: &reqwest::Client) -> anyhow::Result<usize> {
    let mut seed = crate::rwa::addresses();
    // Base and Robinhood Chain first (where most stock pools are), then the rest.
    let rank = |c: &str| match c { "base" => 0, "robinhood" => 1, _ => 2 };
    seed.sort_by_key(|x| rank(&x.0));
    let started = chrono::Utc::now().timestamp();
    let first_build = get().built_at == 0;
    if seed.is_empty() {
        anyhow::bail!("the RWA catalog is not loaded yet");
    }
    let mut pools: Vec<Pool> = Vec::new();
    let mut pool_at: HashMap<(i64, String), usize> = HashMap::new();
    let mut tokens: Vec<Token> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (chain, address, symbol, name, kind, ticker, issuer) in seed {
        let Some((chain_id, ds)) = chain_of(&chain) else { continue };
        if !seen.insert((chain_id, key(chain_id, &address))) {
            continue;
        }
        // DexScreener allows 300 calls a minute: one every 250 ms stays under it.
        tokio::time::sleep(Duration::from_millis(250)).await;
        let mut pairs = token_pairs(http, ds, &address).await.unwrap_or_default();
        crate::pairprice::drop_broken(&mut pairs, &address);
        let me = key(chain_id, &address);
        let (mut price, mut logo, mut best) = (None, None, 0.0);
        let mut mine: Vec<usize> = Vec::new();
        for p in &pairs {
            let tvl = crate::pairprice::believable_usd(p, &address);
            let (Some(id), Some(b), Some(q)) = (p["pairAddress"].as_str(), p["baseToken"]["address"].as_str(), p["quoteToken"]["address"].as_str()) else { continue };
            let is_base = key(chain_id, b) == me;
            if !is_base && key(chain_id, q) != me {
                continue;
            }
            // The token's price from its deepest pool: priceUsd is the base token's; the quote's is that over priceNative.
            if tvl > best && tvl >= MIN_POOL_TVL {
                let pu = f(&p["priceUsd"]);
                let pn = f(&p["priceNative"]);
                let px = if is_base { pu } else if pn > 0.0 { pu / pn } else { 0.0 };
                if px > 0.0 {
                    best = tvl;
                    price = Some(px);
                }
            }
            if is_base && logo.is_none() {
                logo = p["info"]["imageUrl"].as_str().map(String::from);
            }
            if tvl < MIN_POOL_TVL {
                continue;
            }
            let k = (chain_id, key(chain_id, id));
            let i = *pool_at.entry(k.clone()).or_insert_with(|| {
                pools.push(Pool {
                    chain_id,
                    id: k.1.clone(),
                    dex: dex_id(p),
                    tokens: [key(chain_id, b), key(chain_id, q)],
                    symbols: [p["baseToken"]["symbol"].as_str().unwrap_or("?").to_string(), p["quoteToken"]["symbol"].as_str().unwrap_or("?").to_string()],
                    tvl,
                    volume24h: f(&p["volume"]["h24"]),
                    txns24h: f(&p["txns"]["h24"]["buys"]) + f(&p["txns"]["h24"]["sells"]),
                    change24h: p["priceChange"]["h24"].as_f64(),
                    url: p["url"].as_str().unwrap_or("").to_string(),
                });
                pools.len() - 1
            });
            mine.push(i);
        }
        mine.sort_by(|a, b| pools[*b].tvl.total_cmp(&pools[*a].tvl));
        mine.dedup();
        let liquidity_usd = mine.iter().fold(0.0, |a, i| a + pools[*i].tvl);
        tokens.push(Token { chain, chain_id, address: me, symbol, name, kind, ticker, issuer, logo, price_usd: price, liquidity_usd, pools: mine });
        // Publish as it goes, so the token tool answers within minutes of a first start. On a rebuild the previous
        // full registry keeps answering until this one is complete.
        if first_build && tokens.len() % 100 == 0 {
            *REG.write().unwrap() = Arc::new(Registry { built_at: started, tokens: tokens.clone(), pools: pools.clone() });
            tracing::info!(tokens = tokens.len(), pools = pools.len(), "token registry: partial");
        }
    }
    let n = tokens.len();
    let reg = Registry { built_at: chrono::Utc::now().timestamp(), tokens, pools };
    crate::persist::save("assets", &reg);
    *REG.write().unwrap() = Arc::new(reg);
    Ok(n)
}

/// Starts the daily build: at once when the saved registry is missing or a day old, then every day.
pub fn start(http: reqwest::Client) {
    tokio::spawn(async move {
        loop {
            let age = chrono::Utc::now().timestamp() - get().built_at;
            if age < 86_400 {
                tokio::time::sleep(Duration::from_secs((86_400 - age) as u64)).await;
                continue;
            }
            // The RWA catalog loads from disk at start, or is built by its own job: wait for it.
            if crate::rwa::addresses().is_empty() {
                tokio::time::sleep(Duration::from_mins(2)).await;
                continue;
            }
            crate::lastrun::job("token registry", "start");
            match refresh(&http).await {
                Ok(n) => tracing::info!(tokens = n, "token registry built"),
                Err(e) => tracing::warn!(error = %e, "token registry failed"),
            }
            crate::lastrun::job("token registry", "done");
            tokio::time::sleep(Duration::from_hours(1)).await;
        }
    });
}

/// Stock pools for the Discover list on one EVM chain, as raw rows for poolsync::finish_rows_with.
pub fn list_rows(chain_id: i64) -> Vec<crate::poolsync::Raw> {
    get()
        .pools
        .iter()
        .filter(|p| p.chain_id == chain_id && p.tvl >= LIST_TVL)
        .map(|p| crate::poolsync::Raw {
            id: p.id.clone(),
            dex_id: p.dex.clone(),
            dex_name: String::new(),
            volume: p.volume24h,
            tvl: p.tvl,
            txns: p.txns24h,
            price_change: p.change24h,
            tokens: p.tokens.to_vec(),
            fee_pct: None,
            created: None,
        })
        .collect()
}

/// Brand labels for DexScreener's DEX ids, matching the rows other sources give (Add LP reads `project`).
pub fn brands() -> HashMap<String, (String, String)> {
    [
        ("uniswap_v3", "Uniswap", "uniswap"), ("uniswap_v4", "Uniswap", "uniswap"), ("uniswap", "Uniswap", "uniswap"),
        ("aero_slipstream", "Aero", "aero"), ("aerodrome_slipstream", "Aerodrome Slipstream", "aerodrome"),
        ("pancakeswap_v3", "Pancake", "pancakeswap"), ("pancakeswap_v2", "Pancake", "pancakeswap"), ("pancakeswap", "Pancake", "pancakeswap"),
    ]
    .into_iter()
    .map(|(k, l, p)| (k.to_string(), (l.to_string(), p.to_string())))
    .collect()
}

/// "Aero", "Uniswap V3", "Pancake V3": the brand and version people know, from a DexScreener id.
fn dex_label(id: &str) -> String {
    let (base, ver) = match id.rsplit_once('_') {
        Some((b, v)) if v.len() == 2 && v.starts_with('v') => (b, Some(v.to_uppercase())),
        _ => (id, None),
    };
    let name = brands().get(id).map(|x| x.0.clone()).unwrap_or_else(|| {
        let b = base.trim_end_matches("_slipstream");
        let mut c = b.chars();
        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
    });
    let name = crate::web::shown_dex(&name);
    match ver { Some(v) => format!("{name} {v}"), None => name }
}

pub fn definitions(read: &Value) -> Vec<Value> {
    vec![json!({ "name": "token", "title": "Everything about a token",
        "description": "Everything BTB knows about a token in one call: every chain it lives on with its address, who issues it, what it is (stock, ETF, gold, treasury...) and the ticker it tracks, its live price from its deepest pool, its logo, and its pools on every DEX with TVL, 24h volume and a link. Covers every tokenized stock, ETF and real world asset BTB tracks, on Base, Robinhood Chain, Ethereum, BNB Chain, Arbitrum, Solana and more. Pass a ticker (NVDA: every tokenized version), a token symbol (NVDAc) or an address.",
        "inputSchema": { "type": "object", "properties": {
            "query": { "type": "string", "description": "A ticker (NVDA), a token symbol (NVDAc, NVDAX) or a token address." },
            "chain": { "type": "string", "description": "Only this chain: base, robinhood, ethereum, bsc, arbitrum, solana..." },
            "pools": { "type": "integer", "minimum": 0, "maximum": 30, "description": "Pools to show per token, deepest first. Default 10." }
        }, "required": ["query"] }, "annotations": read })]
}

pub fn token(a: &Map<String, Value>) -> Result<Value, ToolError> {
    let q = opt_str(a, "query")?.ok_or_else(|| bad("query is required"))?;
    let q = q.trim().to_string();
    let chain = opt_str(a, "chain")?.map(|c| crate::rwa::chain_alias_pub(&c));
    let per = opt_num(a, "pools")?.map(|n| n.clamp(0.0, 30.0) as usize).unwrap_or(10);
    let reg = get();
    if reg.built_at == 0 {
        return Err(ToolError("The token registry is still being built. Try again in a few minutes.".into()));
    }
    let up = q.to_uppercase();
    let lower = q.to_lowercase();
    let mut hits: Vec<&Token> = reg
        .tokens
        .iter()
        .filter(|t| t.address == lower || t.address == q || t.symbol.eq_ignore_ascii_case(&q) || t.ticker.as_deref() == Some(up.as_str()))
        .filter(|t| chain.as_ref().is_none_or(|c| &t.chain == c))
        .collect();
    hits.sort_by(|a, b| b.liquidity_usd.total_cmp(&a.liquidity_usd));
    let rows: Vec<Value> = hits
        .iter()
        .take(60)
        .map(|t| {
            json!({
                "symbol": t.symbol, "name": t.name, "type": t.kind, "ticker": t.ticker, "issuer": t.issuer,
                "chain": t.chain, "address": t.address,
                "priceUsd": best_price(&t.chain, &t.address).map(|p| p.0), "priceSource": best_price(&t.chain, &t.address).map(|p| p.1), "logo": t.logo,
                "liquidityUsd": t.liquidity_usd.round(), "poolCount": t.pools.len(),
                "pools": t.pools.iter().take(per).map(|i| {
                    let p = &reg.pools[*i];
                    json!({ "pair": format!("{}/{}", p.symbols[0], p.symbols[1]), "dex": dex_label(&p.dex), "id": p.id, "tvlUsd": p.tvl.round(), "volume24hUsd": p.volume24h.round(), "link": p.url })
                }).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(json!({
        "query": q, "matched": hits.len(), "returned": rows.len(), "tokens": rows,
        "updatedAt": chrono::DateTime::from_timestamp(reg.built_at, 0).map(|d| d.to_rfc3339()),
        "note": if hits.is_empty() { "No token matched. Try the ticker (NVDA), the token's own symbol (NVDAc) or its address." } else { "Pools come from DexScreener, deepest first, refreshed daily. Prices are live from on-chain pools (every 10 seconds) where BTB reads the token's pools, else from its deepest pool once a day: priceSource says which." },
    }))
}
