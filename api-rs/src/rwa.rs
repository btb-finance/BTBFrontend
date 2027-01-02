//! rwa_tokens: real world asset tokens (tokenized treasuries, money market funds, stocks, ETFs, gold, credit, real
//! estate...) with who issues them and their contract on every chain, from CoinGecko's RWA categories, Coinbase and the
//! projects read by rwasources.rs. Built in the
//! background and refreshed every 12 hours; calls read the built catalog.

use crate::tools::{opt_bool, opt_str, ToolError};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::{LazyLock, RwLock};
use std::time::Duration;

/// CoinGecko category -> the asset type we report.
const TYPES: &[(&str, &str)] = &[
    ("tokenized-treasuries", "treasury"),
    ("tokenized-t-bills", "treasury"),
    ("us-treasury-backed-stablecoin", "treasury"),
    ("tokenized-non-us-government-securities", "government-bond"),
    ("tokenized-money-market-fund-mmfs", "money-market-fund"),
    ("tokenized-stock", "stock"),
    ("tokenized-exchange-traded-funds-etfs", "etf"),
    ("tokenized-exchange-traded-product-etps", "etf"),
    ("tokenized-closed-end-funds-cefs", "fund"),
    ("tokenized-pre-ipo-stocks", "pre-ipo"),
    ("tokenized-gold", "gold"),
    ("tokenized-silver", "silver"),
    ("tokenized-commodities", "commodity"),
    ("tokenized-commodity-exchange-traded-products-etps", "commodity"),
    ("commodity-backed-stablecoin", "commodity"),
    ("tokenized-uranium", "commodity"),
    ("tokenized-credit", "credit"),
    ("tokenized-private-credit", "credit"),
    ("real-estate", "real-estate"),
    ("tokenized-bank-deposit", "bank-deposit"),
];

/// CoinGecko issuer ecosystems -> issuer name.
const ISSUER_CATEGORIES: &[(&str, &str)] = &[
    ("xstocks-ecosystem", "xStocks (Backed)"),
    ("bstocks-ecosystem", "bStocks"),
    ("ondo-tokenized-assets", "Ondo"),
    ("robinhood-chain-stocks-ecosystem", "Robinhood"),
    ("prestocks-ecosystem", "PreStocks"),
    ("remora-markets-tokenized-rstocks", "Remora"),
    ("republic-tokenized-pre-ipo-assets", "Republic"),
    ("tessera-tokenized-pre-ipo-assets", "Tessera"),
    ("openstock-ecosystem", "OpenStock"),
    ("vnx-commodities-ag-ecosystem", "VNX"),
];

/// Issuers recognised from a token's name when no ecosystem category says.
const ISSUER_NAMES: &[(&str, &str)] = &[
    // Wrappers first: "BlackRock ... (Dinari)" is Dinari's token, not BlackRock's.
    ("dinari", "Dinari"), ("st0x", "ST0x"), ("xstock", "xStocks (Backed)"), ("bstock", "bStocks"), ("prestocks", "PreStocks"),
    ("ondo tokenized", "Ondo"), ("ondo private", "Ondo"), ("coinbase tokenized", "Coinbase"), ("robinhood token", "Robinhood"), ("eqx", "EQX"),
    ("blackrock", "BlackRock (Securitize)"), ("buidl", "BlackRock (Securitize)"), ("franklin", "Franklin Templeton"),
    ("benji", "Franklin Templeton"), ("ondo", "Ondo"), ("paxos", "Paxos"), ("pax gold", "Paxos"), ("tether gold", "Tether"),
    ("midas", "Midas"), ("superstate", "Superstate"), ("spiko", "Spiko"), ("openeden", "OpenEden"), ("hashnote", "Circle (Hashnote)"),
    ("usyc", "Circle (Hashnote)"), ("wisdomtree", "WisdomTree"), ("matrixdock", "Matrixdock"), ("backed", "Backed"),
    ("centrifuge", "Centrifuge"), ("anemoy", "Centrifuge (Anemoy)"), ("janus henderson", "Janus Henderson"), ("vaneck", "VanEck"),
    ("apollo", "Apollo (Securitize)"), ("hamilton lane", "Hamilton Lane"), ("kinesis", "Kinesis"), ("comtech", "Comtech Gold"),
    ("fidelity", "Fidelity"), ("circle", "Circle"), ("securitize", "Securitize"), ("maple", "Maple"), ("libre", "Libre"),
    ("arca", "Arca"), ("dinari", "Dinari"), ("xstock", "xStocks (Backed)"), ("robinhood", "Robinhood"), ("theo", "Theo"),
    ("agora", "Agora"), ("mountain protocol", "Mountain Protocol"), ("usual", "Usual"), ("figure", "Figure"),
    ("coinbase tokenized", "Coinbase"), ("invesco", "Invesco"), ("eqx", "EQX"), ("state street", "State Street"),
    ("goldman", "Goldman Sachs"), ("jpmorgan", "JPMorgan"), ("kraken", "Kraken (xStocks)"), ("gemini", "Gemini"),
];

/// CoinGecko platform ids -> our chain names.
fn chain_name(platform: &str) -> String {
    match platform {
        "binance-smart-chain" => "bsc",
        "arbitrum-one" => "arbitrum",
        "polygon-pos" => "polygon",
        "optimistic-ethereum" => "optimism",
        "avalanche" => "avalanche",
        "xdc-network" => "xdc",
        "plume-network" => "plume",
        "robinhood-chain" | "robinhood" => "robinhood",
        "hyperevm" | "hyperliquid" => "hyperevm",
        other => other,
    }
    .to_string()
}

/// One chain address of a token, with what the token registry (src/assets.rs) knows of its market there: price,
/// liquidity and pool count. The same numbers the token and price tools give.
fn with_market(chain: &str, address: &str) -> Value {
    let mut o = json!({ "chain": chain, "address": address });
    if let (Some(m), Some(map)) = (crate::assets::chain_view(chain, address).as_object().cloned(), o.as_object_mut()) {
        map.extend(m);
    }
    o
}

/// chain_alias for other modules (the token registry).
pub fn chain_alias_pub(s: &str) -> String {
    chain_alias(s)
}

/// What a caller may type for a chain, normalised to our names.
fn chain_alias(s: &str) -> String {
    let s = s.trim().to_lowercase();
    match s.as_str() {
        "eth" | "mainnet" | "1" => "ethereum".into(),
        "bnb" | "bnb chain" | "binance" | "56" => "bsc".into(),
        "arb" | "42161" => "arbitrum".into(),
        "matic" | "137" => "polygon".into(),
        "op" | "10" => "optimism".into(),
        "8453" => "base".into(),
        "sol" => "solana".into(),
        "robinhood chain" | "4663" => "robinhood".into(),
        _ => chain_name(&s),
    }
}

pub fn chain_id_of(chain: &str) -> Option<i64> {
    match chain {
        "ethereum" => Some(1),
        "optimism" => Some(10),
        "bsc" => Some(56),
        "gnosis" => Some(100),
        "unichain" => Some(130),
        "polygon" => Some(137),
        "sonic" => Some(146),
        "hyperevm" => Some(999),
        "base" => Some(8453),
        "arbitrum" => Some(42161),
        "avalanche" => Some(43114),
        "linea" => Some(59144),
        "berachain" => Some(80094),
        "scroll" => Some(534352),
        "monad" => Some(143),
        "x-layer" => Some(196),
        "arc" => Some(5042),
        "ink" => Some(57073),
        "plume" => Some(98866),
        "robinhood" => Some(4663),
        "mantle" => Some(5000),
        "etherlink" => Some(42793),
        _ => None,
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Token {
    pub id: String,
    pub name: String,
    pub symbol: String,
    pub types: Vec<String>,
    pub issuer: Option<String>,
    pub market_cap: f64,
    pub price: Option<f64>,
    #[serde(default)]
    pub nav_price: Option<f64>,
    #[serde(default)]
    pub total_supply: Option<f64>,
    #[serde(default)]
    pub isin: Option<String>,
    #[serde(default)]
    pub nav_feed_address: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    pub change_30d: Option<f64>,
    pub chains: BTreeMap<String, String>,
    /// What the project itself says and what BTB read of it (rwasources.rs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own: Option<Own>,
}

/// None in kyc, us or how: not known.
#[derive(Clone, Default, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Own {
    pub source: String,
    pub link: String,
    /// Tokens on each chain; a chain that is not here was not read.
    pub supplies: BTreeMap<String, f64>,
    /// A price only the issuer names and nobody can check: never used for a size.
    pub claimed: Option<f64>,
    pub note: Option<String>,
    pub kyc: Option<String>,
    pub us: Option<String>,
    pub how: Option<String>,
    /// From the issuer's own public list (issuers.rs): the share behind it, its picture and the dollars for one token.
    pub ticker: Option<String>,
    pub logo: Option<String>,
    pub quote: Option<f64>,
    pub listed: bool,
}

/// Joins what the projects say to the catalog, by address on a chain. What the catalog has already stays; gaps are filled.
fn join_own(tokens: &mut HashMap<String, Token>, found: Vec<Token>) {
    let mut at: HashMap<(String, String), String> = tokens.iter().flat_map(|(id, t)| t.chains.iter().map(move |(c, a)| ((c.clone(), a.to_lowercase()), id.clone()))).collect();
    for f in found {
        let keys: Vec<(String, String)> = f.chains.iter().map(|(c, a)| (c.clone(), a.to_lowercase())).collect();
        let id = keys.iter().find_map(|k| at.get(k)).cloned().unwrap_or_else(|| f.id.clone());
        keys.into_iter().for_each(|k| { at.insert(k, id.clone()); });
        match tokens.get_mut(&id).filter(|t| t.id != f.id) {
            None => { tokens.insert(id, f); }
            Some(t) => {
                f.chains.into_iter().for_each(|(c, a)| { t.chains.entry(c).or_insert(a); });
                t.issuer = t.issuer.take().or(f.issuer);
                t.nav_price = t.nav_price.or(f.nav_price);
                t.total_supply = f.total_supply.or(t.total_supply);
                if t.market_cap <= 0.0 {
                    t.market_cap = f.market_cap;
                }
                t.isin = t.isin.take().or(f.isin);
                t.own = f.own;
            }
        }
    }
}

/// Snapshot of the current RWA catalog for other modules (such as the tokenized stocks tracker).
pub fn catalog_snapshot() -> Option<(i64, Vec<Token>)> {
    let g = CATALOG.read().unwrap();
    g.as_ref().map(|c| (c.built_at, c.tokens.clone()))
}

/// Resolved underlying ticker and plain name helpers for other modules.
pub fn underlying_of(t: &Token) -> Option<String> {
    underlying(t)
}

pub fn plain_name_of(t: &Token) -> String {
    plain_name(t)
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Catalog {
    built_at: i64,
    tokens: Vec<Token>,
}

fn cache_file() -> std::path::PathBuf {
    crate::persist::data_dir().join("btb-rwa-catalog.json")
}

/// The last built catalog from disk (up to a week old), so a restart answers at once instead of after minutes of
/// CoinGecko calls; the background refresh replaces it.
pub fn load_saved() {
    let Ok(text) = std::fs::read_to_string(cache_file()) else { return };
    if let Ok(c) = serde_json::from_str::<Catalog>(&text) && chrono::Utc::now().timestamp() - c.built_at < 7 * 24 * 3600 {
        let mut g = CATALOG.write().unwrap();
        if g.is_none() {
            *g = Some(c);
        }
    }
}

static CATALOG: LazyLock<RwLock<Option<Catalog>>> = LazyLock::new(|| RwLock::new(None));

/// Which RWA a pool token is: matched by contract address on any chain, else by exact symbol (3+ characters, and not
/// a crypto symbol the catalog shares by chance). Some((symbol, type, issuer)).
pub fn match_token(address: Option<&str>, symbol: &str) -> Option<(String, String, Option<String>)> {
    static INDEX: LazyLock<RwLock<(i64, HashMap<String, usize>, HashMap<String, usize>)>> = LazyLock::new(Default::default);
    let guard = CATALOG.read().unwrap();
    let cat = guard.as_ref()?;
    if INDEX.read().unwrap().0 != cat.built_at {
        let mut by_addr = HashMap::new();
        let mut by_sym: HashMap<String, usize> = HashMap::new();
        for (i, t) in cat.tokens.iter().enumerate() {
            for a in t.chains.values() {
                by_addr.insert(a.to_lowercase(), i);
            }
            let k = t.symbol.to_uppercase();
            // The biggest token wins a shared symbol.
            if k.len() >= 3 && by_sym.get(&k).is_none_or(|j| cat.tokens[*j].market_cap < t.market_cap) {
                by_sym.insert(k, i);
            }
        }
        *INDEX.write().unwrap() = (cat.built_at, by_addr, by_sym);
    }
    let idx = INDEX.read().unwrap();
    const CRYPTO: &[&str] = &["ETH", "WETH", "BTC", "WBTC", "USDC", "USDT", "DAI", "SOL", "BNB", "AERO", "CAKE", "UNI", "LINK", "USDG", "USDE"];
    let i = address.and_then(|a| idx.1.get(&a.to_lowercase())).or_else(|| {
        let k = symbol.to_uppercase();
        if CRYPTO.contains(&k.as_str()) { None } else { idx.2.get(&k) }
    })?;
    let t = &cat.tokens[*i];
    Some((t.symbol.clone(), t.types.first().cloned().unwrap_or_default(), t.issuer.clone()))
}

/// After CoinGecko refused us it is left alone for the rest of the round: it only fills gaps.
static CG_REFUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

async fn cg(http: &reqwest::Client, path: &str) -> Option<Value> {
    use std::sync::atomic::Ordering::Relaxed;
    for attempt in 0..3 {
        if CG_REFUSED.load(Relaxed) {
            return None;
        }
        match http.get(format!("https://api.coingecko.com/api/v3/{path}")).timeout(Duration::from_secs(30)).header("accept", "application/json").send().await {
            Ok(r) if r.status().is_success() => return r.json().await.ok(),
            Ok(r) if r.status().as_u16() != 429 && r.status().is_client_error() => return None,
            _ => tokio::time::sleep(Duration::from_secs(30 * (attempt + 1))).await,
        }
    }
    CG_REFUSED.store(true, Relaxed);
    None
}

const COINBASE_STOCKS_URL: &str = "https://api.coinbase.com/v1/tokenized-stocks";
const COINBASE_NAV_FEEDS_URL: &str = "https://api.coinbase.com/v1/tokenized-stocks/nav-feeds";

#[derive(Clone)]
struct CoinbaseToken {
    contract_address: String,
    symbol: String,
    name: String,
    total_supply: f64,
    isin: Option<String>,
    asset_type: String,
}

fn json_f64(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
}

/// Fetches all Coinbase tokenized stocks on Base using page_token pagination (no API key required).
async fn fetch_coinbase_stocks(http: &reqwest::Client) -> Vec<CoinbaseToken> {
    let mut out = Vec::new();
    let mut page_token: Option<String> = None;
    for _ in 0..20 {
        let mut url = format!("{COINBASE_STOCKS_URL}?page_size=500&include_zero_supply=true");
        if let Some(ref pt) = page_token {
            url.push_str(&format!("&page_token={pt}"));
        }
        let Ok(resp) = http.get(&url).timeout(Duration::from_secs(30)).header("accept", "application/json").send().await else {
            break;
        };
        if !resp.status().is_success() {
            break;
        }
        let Ok(v) = resp.json::<Value>().await else { break };
        let Some(rows) = v["tokens"].as_array() else { break };
        for r in rows {
            let Some(addr) = r["contract_address"].as_str().filter(|s| !s.is_empty()) else { continue };
            let Some(sym) = r["symbol"].as_str().filter(|s| !s.is_empty()) else { continue };
            let name = r["name"].as_str().unwrap_or(sym).to_string();
            let total_supply = json_f64(&r["total_supply"]).unwrap_or(0.0);
            let isin = r["isin"].as_str().filter(|s| !s.is_empty()).map(String::from);
            let inst = r["underlying_instrument_type"].as_str().unwrap_or("").to_lowercase();
            let asset_type = if inst.contains("etf") || inst.contains("etp") { "etf" } else { "stock" }.to_string();
            out.push(CoinbaseToken {
                contract_address: addr.to_string(),
                symbol: sym.to_uppercase(),
                name,
                total_supply,
                isin,
                asset_type,
            });
        }
        page_token = v["next_page_token"].as_str().filter(|s| !s.is_empty()).map(String::from);
        if page_token.is_none() {
            break;
        }
    }
    out
}

/// Fetches Coinbase NAV feeds (contract_address -> (nav_feed_address, optional nav_price)).
/// When nav_price is absent from the JSON, reads latestRoundData() from the Base NAV feed contracts in batches.
async fn fetch_coinbase_nav_feeds(http: &reqwest::Client) -> HashMap<String, (Option<String>, Option<f64>)> {
    let mut feeds: HashMap<String, (Option<String>, Option<f64>)> = HashMap::new();
    let mut page_token: Option<String> = None;
    for _ in 0..20 {
        let mut url = format!("{COINBASE_NAV_FEEDS_URL}?page_size=500");
        if let Some(ref pt) = page_token {
            url.push_str(&format!("&page_token={pt}"));
        }
        let Ok(resp) = http.get(&url).timeout(Duration::from_secs(30)).header("accept", "application/json").send().await else {
            break;
        };
        if !resp.status().is_success() {
            break;
        }
        let Ok(v) = resp.json::<Value>().await else { break };
        let Some(rows) = v["nav_feeds"].as_array() else { break };
        for r in rows {
            let Some(addr) = r["contract_address"].as_str().filter(|s| !s.is_empty()) else { continue };
            let feed_addr = r["nav_feed_address"].as_str().filter(|s| !s.is_empty()).map(String::from);
            let nav_price = json_f64(&r["nav_price"]).filter(|p| p.is_finite() && *p > 0.0);
            feeds.insert(addr.to_lowercase(), (feed_addr, nav_price));
        }
        page_token = v["next_page_token"].as_str().filter(|s| !s.is_empty()).map(String::from);
        if page_token.is_none() {
            break;
        }
    }
    // For feeds that returned an on-chain Chainlink-style nav_feed_address without a JSON nav_price,
    // batch-query latestRoundData() (0xfeaf968c) on Base (chain 8453) via rpcpool.
    let to_query: Vec<(String, String)> = feeds
        .iter()
        .filter_map(|(tok, (fa, px))| if px.is_none() { fa.as_ref().map(|f| (tok.clone(), f.clone())) } else { None })
        .collect();
    for chunk in to_query.chunks(50) {
        let batch: Vec<Value> = chunk
            .iter()
            .enumerate()
            .map(|(i, (_, feed))| json!({
                "jsonrpc": "2.0", "id": i, "method": "eth_call",
                "params": [{ "to": feed, "data": "0xfeaf968c" }, "latest"]
            }))
            .collect();
        if let Ok(Value::Array(resps)) = crate::rpcpool::post(http, 8453, &Value::Array(batch), Duration::from_secs(12)).await {
            for r in resps {
                let Some(idx) = r["id"].as_u64().map(|x| x as usize) else { continue };
                let Some((tok, _)) = chunk.get(idx) else { continue };
                let Some(hex) = r["result"].as_str().and_then(|s| s.strip_prefix("0x")) else { continue };
                // latestRoundData returns (uint80 roundId, int256 answer, uint256 startedAt, uint256 updatedAt, uint80 answeredInRound)
                // Word 1 (bytes 32..64, hex chars 64..128) is answer (8 decimals for USD Chainlink feeds).
                if hex.len() >= 128 {
                    if let Ok(raw) = u128::from_str_radix(&hex[96..128], 16) {
                        let px = (raw as f64) / 1e8;
                        if px.is_finite() && px > 0.0 && px < 1_000_000.0 {
                            if let Some(entry) = feeds.get_mut(tok) {
                                entry.1 = Some((px * 10_000.0).round() / 10_000.0);
                            }
                        }
                    }
                }
            }
        }
    }
    feeds
}

/// Fast Coinbase-only merge into the loaded catalog so Coinbase tokenized stocks appear within seconds of startup
/// without waiting for CoinGecko's 20-category loop.
pub async fn refresh_coinbase(http: &reqwest::Client) -> usize {
    let (cb_tokens, cb_nav) = tokio::join!(fetch_coinbase_stocks(http), fetch_coinbase_nav_feeds(http));
    if cb_tokens.is_empty() {
        return 0;
    }
    let mut tokens = {
        let g = CATALOG.read().unwrap();
        g.as_ref().map(|c| c.tokens.clone()).unwrap_or_default()
    };
    let mut by_chain_addr: HashMap<(String, String), usize> = HashMap::new();
    for (idx, t) in tokens.iter().enumerate() {
        for (c, a) in &t.chains {
            by_chain_addr.insert((c.clone(), a.to_lowercase()), idx);
        }
    }
    let mut added = 0usize;
    for cb in cb_tokens {
        let addr_lc = cb.contract_address.to_lowercase();
        let (nav_feed_addr, nav_price) = cb_nav.get(&addr_lc).cloned().unwrap_or((None, None));
        if let Some(&idx) = by_chain_addr.get(&("base".to_string(), addr_lc.clone())) {
            let t = &mut tokens[idx];
            if t.issuer.is_none() {
                t.issuer = Some("Coinbase".into());
            }
            if t.nav_price.is_none() {
                t.nav_price = nav_price;
            }
            if t.nav_feed_address.is_none() {
                t.nav_feed_address = nav_feed_addr;
            }
            t.total_supply = Some(cb.total_supply);
            if t.isin.is_none() {
                t.isin = cb.isin;
            }
            if !t.types.iter().any(|x| x == &cb.asset_type) {
                t.types.push(cb.asset_type);
            }
            if t.market_cap <= 0.0 {
                if let Some(px) = t.price.or(t.nav_price) {
                    t.market_cap = px * cb.total_supply;
                }
            }
            t.source = Some("coingecko+coinbase".into());
        } else {
            let id = format!("coinbase-{addr_lc}");
            let market_cap = nav_price.map(|p| p * cb.total_supply).unwrap_or(0.0);
            let mut chains = BTreeMap::new();
            chains.insert("base".to_string(), cb.contract_address);
            by_chain_addr.insert(("base".to_string(), addr_lc), tokens.len());
            tokens.push(Token {
                id,
                name: cb.name,
                symbol: cb.symbol,
                types: vec![cb.asset_type],
                issuer: Some("Coinbase".into()),
                market_cap,
                price: None,
                nav_price,
                total_supply: Some(cb.total_supply),
                isin: cb.isin,
                nav_feed_address: nav_feed_addr,
                source: Some("coinbase".into()),
                change_30d: None,
                chains,
                own: None,
            });
            added += 1;
        }
    }
    tokens.sort_by(|a, b| b.market_cap.total_cmp(&a.market_cap));
    let n = tokens.len();
    let cat = Catalog { built_at: chrono::Utc::now().timestamp(), tokens };
    if let Ok(text) = serde_json::to_string(&cat) {
        let _ = std::fs::write(cache_file(), text);
    }
    *CATALOG.write().unwrap() = Some(cat);
    tracing::info!(total = n, added, "Coinbase tokenized stocks merged into RWA catalog");
    n
}

/// Builds the catalog: every coin in the RWA type and issuer categories, plus Coinbase tokenized stocks on Base.
pub async fn refresh(http: &reqwest::Client) -> anyhow::Result<usize> {
    let mut by_id: HashMap<String, Token> = HashMap::new();
    let mut failed: Vec<&str> = vec![];
    CG_REFUSED.store(false, std::sync::atomic::Ordering::Relaxed);
    let pace = || tokio::time::sleep(Duration::from_millis(2_500));
    for (cat, ty) in TYPES {
        for page in 1..=4 {
            let Some(v) = cg(http, &format!("coins/markets?vs_currency=usd&category={cat}&per_page=250&page={page}&price_change_percentage=30d")).await else { failed.push(ty); break };
            let rows = v.as_array().cloned().unwrap_or_default();
            for c in &rows {
                let Some(id) = c["id"].as_str() else { continue };
                let t = by_id.entry(id.to_string()).or_insert_with(|| Token {
                    id: id.to_string(),
                    name: c["name"].as_str().unwrap_or("").to_string(),
                    symbol: c["symbol"].as_str().unwrap_or("").to_uppercase(),
                    types: vec![],
                    issuer: None,
                    market_cap: c["market_cap"].as_f64().unwrap_or(0.0),
                    price: c["current_price"].as_f64(),
                    nav_price: None,
                    total_supply: None,
                    isin: None,
                    nav_feed_address: None,
                    source: Some("coingecko".into()),
                    change_30d: c["price_change_percentage_30d_in_currency"].as_f64(),
                    chains: BTreeMap::new(),
                    own: None,
                });
                if !t.types.iter().any(|x| x == ty) {
                    t.types.push(ty.to_string());
                }
            }
            pace().await;
            if rows.len() < 250 {
                break;
            }
        }
    }
    // Well-known funds missing from CoinGecko's categories, found by name.
    if !by_id.is_empty() {
        for (q, ty) in [("franklin onchain", "money-market-fund"), ("benji", "money-market-fund"), ("wisdomtree government money market", "money-market-fund"), ("superstate", "treasury")] {
            let Some(v) = cg(http, &format!("search?query={}", q.replace(' ', "%20"))).await else { continue };
            let ids: Vec<String> = v["coins"].as_array().into_iter().flatten().filter(|c| c["name"].as_str().is_some_and(|n| q.split(' ').all(|w| n.to_lowercase().contains(w)) || n.to_lowercase().contains("franklin") || n.to_lowercase().contains("wisdomtree"))).filter_map(|c| c["id"].as_str().map(String::from)).filter(|id| !by_id.contains_key(id)).take(5).collect();
            pace().await;
            if ids.is_empty() {
                continue;
            }
            let Some(rows) = cg(http, &format!("coins/markets?vs_currency=usd&ids={}&price_change_percentage=30d", ids.join(","))).await else { continue };
            for c in rows.as_array().into_iter().flatten() {
                let Some(id) = c["id"].as_str() else { continue };
                by_id.entry(id.to_string()).or_insert_with(|| Token {
                    id: id.to_string(), name: c["name"].as_str().unwrap_or("").to_string(), symbol: c["symbol"].as_str().unwrap_or("").to_uppercase(),
                    types: vec![ty.to_string()], issuer: None, market_cap: c["market_cap"].as_f64().unwrap_or(0.0), price: c["current_price"].as_f64(),
                    nav_price: None, total_supply: None, isin: None, nav_feed_address: None, source: Some("coingecko".into()),
                    change_30d: c["price_change_percentage_30d_in_currency"].as_f64(), chains: BTreeMap::new(), own: None,
                });
            }
            pace().await;
        }
        for (cat, issuer) in ISSUER_CATEGORIES {
            for page in 1..=4 {
                let Some(v) = cg(http, &format!("coins/markets?vs_currency=usd&category={cat}&per_page=250&page={page}")).await else { break };
                let rows = v.as_array().cloned().unwrap_or_default();
                for c in &rows {
                    if let Some(t) = c["id"].as_str().and_then(|id| by_id.get_mut(id)) {
                        t.issuer = Some(issuer.to_string());
                    }
                }
                pace().await;
                if rows.len() < 250 {
                    break;
                }
            }
        }
        // Contracts per chain, from the full coin list in one call.
        if let Some(list) = cg(http, "coins/list?include_platform=true").await {
            for c in list.as_array().into_iter().flatten() {
                let Some(t) = c["id"].as_str().and_then(|id| by_id.get_mut(id)) else { continue };
                for (platform, addr) in c["platforms"].as_object().into_iter().flatten() {
                    if let Some(a) = addr.as_str().filter(|a| !a.is_empty()) {
                        t.chains.insert(chain_name(platform), a.to_string());
                    }
                }
            }
        }
    }
    for t in by_id.values_mut() {
        if matches!(t.symbol.as_str(), "USTB" | "USCC") {
            t.issuer = Some("Superstate".into());
        }
        if t.issuer.is_none() {
            let hay = format!("{} {}", t.name, t.symbol).to_lowercase();
            t.issuer = ISSUER_NAMES.iter().find(|(k, _)| hay.contains(k)).map(|(_, v)| v.to_string());
        }
    }

    // Merge Coinbase tokenized stocks on Base (by chain + lowercased contract address).
    let (cb_tokens, cb_nav) = tokio::join!(fetch_coinbase_stocks(http), fetch_coinbase_nav_feeds(http));
    if !cb_tokens.is_empty() {
        let mut by_chain_addr: HashMap<(String, String), String> = HashMap::new();
        for (id, t) in &by_id {
            for (c, a) in &t.chains {
                by_chain_addr.insert((c.clone(), a.to_lowercase()), id.clone());
            }
        }
        for cb in cb_tokens {
            let addr_lc = cb.contract_address.to_lowercase();
            let (nav_feed_addr, nav_price) = cb_nav.get(&addr_lc).cloned().unwrap_or((None, None));
            if let Some(existing_id) = by_chain_addr.get(&("base".to_string(), addr_lc.clone())).cloned() {
                if let Some(t) = by_id.get_mut(&existing_id) {
                    // CoinGecko wins for market data; Coinbase fills gaps and adds issuer/supply/NAV.
                    if t.issuer.is_none() {
                        t.issuer = Some("Coinbase".into());
                    }
                    if t.nav_price.is_none() {
                        t.nav_price = nav_price;
                    }
                    if t.nav_feed_address.is_none() {
                        t.nav_feed_address = nav_feed_addr;
                    }
                    t.total_supply = Some(cb.total_supply);
                    if t.isin.is_none() {
                        t.isin = cb.isin;
                    }
                    if !t.types.iter().any(|x| x == &cb.asset_type) {
                        t.types.push(cb.asset_type);
                    }
                    if t.market_cap <= 0.0 {
                        if let Some(px) = t.price.or(t.nav_price) {
                            t.market_cap = px * cb.total_supply;
                        }
                    }
                    t.source = Some("coingecko+coinbase".into());
                }
            } else {
                let id = format!("coinbase-{addr_lc}");
                let market_cap = nav_price.map(|p| p * cb.total_supply).unwrap_or(0.0);
                let mut chains = BTreeMap::new();
                chains.insert("base".to_string(), cb.contract_address);
                by_chain_addr.insert(("base".to_string(), addr_lc), id.clone());
                by_id.insert(id.clone(), Token {
                    id,
                    name: cb.name,
                    symbol: cb.symbol,
                    types: vec![cb.asset_type],
                    issuer: Some("Coinbase".into()),
                    market_cap,
                    price: None,
                    nav_price,
                    total_supply: Some(cb.total_supply),
                    isin: cb.isin,
                    nav_feed_address: nav_feed_addr,
                    source: Some("coinbase".into()),
                    change_30d: None,
                    chains,
                    own: None,
                });
            }
        }
    }

    // CoinGecko refused: the last catalog is the ground, and the issuers' own lists renew it.
    let refused = CG_REFUSED.load(std::sync::atomic::Ordering::Relaxed);
    if let Some(old) = CATALOG.read().unwrap().as_ref() {
        keep_unread(&mut by_id, &old.tokens, &failed);
        if refused {
            stand_on(&mut by_id, &old.tokens);
        }
    }
    join_own(&mut by_id, crate::rwasources::all(http).await);
    for (name, list) in crate::issuers::all(http).await {
        match list {
            Some(l) => join_own(&mut by_id, l),
            None => tracing::warn!(source = name, "issuers: not read, keeping the last list"),
        }
    }
    // After joining, so a token is also counted on the chains only the catalog knew.
    let mut listed: Vec<&mut Token> = by_id.values_mut().filter(|t| t.own.as_ref().is_some_and(|o| o.listed)).collect();
    crate::issuers::measure(http, &mut listed).await;

    if by_id.is_empty() {
        anyhow::bail!("No source answered");
    }
    if let Some(old) = CATALOG.read().unwrap().as_ref() {
        keep_own(&mut by_id, &old.tokens);
    }
    let mut tokens: Vec<Token> = by_id.into_values().collect();
    tokens.sort_by(|a, b| b.market_cap.total_cmp(&a.market_cap));
    let n = tokens.len();
    let cat = Catalog { built_at: chrono::Utc::now().timestamp(), tokens };
    if let Ok(text) = serde_json::to_string(&cat) {
        let _ = std::fs::write(cache_file(), text);
    }
    *CATALOG.write().unwrap() = Some(cat);
    if !failed.is_empty() {
        failed.dedup();
        tracing::warn!(kinds = failed.join(", "), "rwa: CoinGecko did not answer for these; the issuers' lists and the last catalog stand in");
    }
    Ok(n)
}

/// The list again every 12 hours. Never sooner because an outside service refused: asking more only makes that worse.
pub fn start(http: reqwest::Client, db: Option<sqlx::PgPool>, snap: crate::snapshot::Shared) {
    tokio::spawn(async move {
        loop {
            crate::lastrun::job("rwa", "start");
            let r = refresh(&http).await;
            crate::lastrun::job("rwa", "done");
            let hours = match r {
                Ok(n) => {
                    crate::feedgen::bump();
                    tracing::info!(job = "rwa", markets = n, "indexed");
                    if let Some(db) = &db {
                        // Right after a start the pools may not be there yet: a day without them would lack its volume.
                        let mut pools = snap.read().await.clone();
                        for _ in 0..60 {
                            if pools.is_some() {
                                break;
                            }
                            tokio::time::sleep(Duration::from_secs(30)).await;
                            pools = snap.read().await.clone();
                        }
                        match pools {
                            Some(s) => if let Err(e) = crate::assetstore::save(db, &s).await {
                                tracing::warn!(error = %e, "asset store: not saved");
                            },
                            None => tracing::warn!("asset store: not saved, no pools"),
                        }
                    }
                    12.0
                }
                Err(e) => {
                    tracing::warn!(job = "rwa", error = %e, "index job not complete; what was not read stays as it was");
                    2.0
                }
            };
            tokio::time::sleep(Duration::from_secs_f64(hours * 3600.0)).await;
        }
    });
}

/// A project that did not answer this time (none of its tokens came) keeps the ones it had.
fn keep_own(new: &mut HashMap<String, Token>, old: &[Token]) {
    let came: std::collections::HashSet<String> = new.values().filter_map(|t| t.own.as_ref().map(|o| o.source.clone())).collect();
    for t in old.iter().filter(|t| t.own.as_ref().is_some_and(|o| !came.contains(&o.source))) {
        match new.get_mut(&t.id) {
            Some(n) => n.own = t.own.clone(),
            None => { new.insert(t.id.clone(), t.clone()); }
        }
    }
}

/// Everything of the last catalog, under what was read this time.
fn stand_on(new: &mut HashMap<String, Token>, old: &[Token]) {
    for o in old {
        match new.get_mut(&o.id) {
            None => { new.insert(o.id.clone(), o.clone()); }
            Some(t) => {
                t.issuer = t.issuer.take().or_else(|| o.issuer.clone());
                o.chains.iter().for_each(|(c, a)| { t.chains.entry(c.clone()).or_insert_with(|| a.clone()); });
            }
        }
    }
}

/// The picture an issuer's own list gives for the token at this address.
pub fn issuer_logo(chain: i64, address: &str) -> Option<String> {
    let g = CATALOG.read().unwrap();
    g.as_ref()?.tokens.iter().filter(|t| t.own.as_ref().is_some_and(|o| o.logo.is_some())).find(|t| t.chains.iter().any(|(c, a)| a.eq_ignore_ascii_case(address) && chain_id_of(c) == Some(chain)))?.own.as_ref()?.logo.clone()
}

/// A kind that could not be read keeps its tokens from the last list. Without this a restart at a busy moment left the
/// pages for gold and bonds empty (2026-12-30).
fn keep_unread(new: &mut HashMap<String, Token>, old: &[Token], failed: &[&str]) {
    for t in old.iter().filter(|t| t.types.iter().any(|x| failed.contains(&x.as_str()))) {
        new.entry(t.id.clone()).or_insert_with(|| t.clone());
    }
}

#[cfg(test)]
mod keep_test {
    use super::*;

    #[test]
    fn what_a_project_says_fills_gaps_only() {
        let t = |id: &str, cap: f64, at: &[(&str, &str)]| Token { id: id.into(), name: id.into(), symbol: id.into(), types: vec!["credit".into()], issuer: None, market_cap: cap, price: None, nav_price: None, total_supply: None, isin: None, nav_feed_address: None, source: None, change_30d: None, chains: at.iter().map(|(c, a)| (c.to_string(), a.to_string())).collect(), own: None };
        let mut have = HashMap::from([("jaaa".to_string(), t("jaaa", 600.0, &[("ethereum", "0xAB")]))]);
        let mut f = t("own-jaaa-0xab", 687.0, &[("ethereum", "0xab"), ("arc", "0xcd")]);
        (f.issuer, f.nav_price, f.total_supply) = (Some("Centrifuge".into()), Some(1.06), Some(648.0));
        f.own = Some(Own { source: "Centrifuge".into(), claimed: Some(100.0), ..Default::default() });
        let mut alone = t("own-town-0xee", 0.0, &[("base", "0xee")]);
        (alone.own, alone.total_supply) = (f.own.clone(), Some(5.0));
        join_own(&mut have, vec![f, alone.clone()]);
        let j = &have["jaaa"];
        assert_eq!((have.len(), j.market_cap, j.nav_price, j.chains.len(), j.issuer.as_deref()), (2, 600.0, Some(1.06), 2, Some("Centrifuge")));
        // Joined again (the list is refreshed on top of itself): still one.
        join_own(&mut have, vec![alone]);
        assert_eq!(have.len(), 2);
        // The project does not answer the next time: its token stays. When it answers, what it dropped goes.
        let old: Vec<Token> = have.values().cloned().collect();
        let mut next = HashMap::new();
        keep_own(&mut next, &old);
        assert_eq!(next.len(), 2);
        let mut next = HashMap::from([("jaaa".to_string(), have["jaaa"].clone())]);
        keep_own(&mut next, &old);
        assert_eq!(next.len(), 1);
        // No price anyone can check: none is given.
        assert_eq!(resolve_price(&have["own-town-0xee"], None), (None, None));
    }

    /// The projects joined to Coinbase's list, kept in BTB_DATA_DIR for a server started there.
    #[tokio::test]
    #[ignore = "asks public nodes, Coinbase and Centrifuge"]
    async fn joined_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::rank(&http).await;
        assert!(refresh_coinbase(&http).await > 0);
        let mut m: HashMap<String, Token> = catalog_snapshot().unwrap().1.into_iter().map(|t| (t.id.clone(), t)).collect();
        let before = m.len();
        join_own(&mut m, crate::rwasources::all(&http).await);
        let mut tokens: Vec<Token> = m.into_values().collect();
        tokens.sort_by(|a, b| b.market_cap.total_cmp(&a.market_cap));
        println!("{before} tokens before, {} after", tokens.len());
        let c = Catalog { built_at: chrono::Utc::now().timestamp(), tokens };
        std::fs::write(cache_file(), serde_json::to_string(&c).unwrap()).unwrap();
        *CATALOG.write().unwrap() = Some(c);
        for q in ["townREIT", "deSPXA", "PRIME"] {
            let v = rwa_tokens(json!({ "query": q }).as_object().unwrap(), &PoolMoney::new()).ok().unwrap();
            println!("{}", serde_json::to_string_pretty(&v["tokens"][0]).unwrap());
        }
    }

    #[test]
    fn a_refused_service_takes_nothing_away() {
        let t = |id: &str, issuer: Option<&str>, at: &[&str]| Token { id: id.into(), name: id.into(), symbol: id.into(), types: vec!["stock".into()], issuer: issuer.map(String::from), market_cap: 1.0, price: Some(9.0), nav_price: None, total_supply: None, isin: None, nav_feed_address: None, source: None, change_30d: None, chains: at.iter().map(|c| (c.to_string(), "0xab".to_string())).collect(), own: None };
        let old = [t("a", Some("Ondo"), &["ethereum"]), t("b", None, &["bsc"])];
        let mut new = HashMap::from([("a".to_string(), t("a", None, &["base"]))]);
        stand_on(&mut new, &old);
        assert!(new.len() == 2 && new["a"].issuer.as_deref() == Some("Ondo") && new["a"].chains.len() == 2);
        // The issuer's price goes before the one of an outside service.
        let mut f = t("own-b", Some("Ondo"), &["bsc"]);
        f.market_cap = 50.0;
        f.own = Some(Own { source: "Ondo".into(), quote: Some(10.0), listed: true, supplies: BTreeMap::from([("bsc".to_string(), 5.0)]), ..Default::default() });
        join_own(&mut new, vec![f]);
        assert_eq!((new["b"].market_cap, resolve_price(&new["b"], None)), (1.0, (Some(10.0), Some("issuer"))));
        // A catalog saved before these fields existed still loads.
        assert!(!serde_json::from_str::<Own>(r#"{"source":"x","link":"y","supplies":{},"claimed":null,"note":null,"kyc":null,"us":null,"how":null}"#).unwrap().listed);
    }

    #[test]
    fn a_kind_that_was_not_read_stays() {
        let t = |id: &str, ty: &str| Token { id: id.into(), name: id.into(), symbol: id.into(), types: vec![ty.into()], issuer: None, market_cap: 1.0, price: None, nav_price: None, total_supply: None, isin: None, nav_feed_address: None, source: None, change_30d: None, chains: BTreeMap::new(), own: None };
        let old = [t("xaut", "gold"), t("gone", "stock"), t("nvda", "stock")];
        let mut new = HashMap::from([("nvda".to_string(), t("nvda", "stock"))]);
        keep_unread(&mut new, &old, &["gold"]);
        assert!(new.contains_key("xaut") && !new.contains_key("gone") && new.len() == 2);
    }
}

/// Annualised from the 30-day price change, for tokens whose price grows with the yield (USDY, OUSG, USYC...).
/// Tokens held at $1 that pay in new tokens show nothing here.
fn yield_30d(t: &Token) -> Value {
    let income = t.types.iter().any(|x| matches!(x.as_str(), "treasury" | "money-market-fund" | "government-bond" | "credit"));
    match (income, t.change_30d, t.price) {
        (true, Some(c), Some(p)) if (p - 1.0).abs() > 0.002 && c > -2.0 && c < 3.0 => {
            let y = ((1.0 + c / 100.0).powf(365.0 / 30.0) - 1.0) * 100.0;
            json!((y * 100.0).round() / 100.0)
        }
        (true, _, Some(p)) if (p - 1.0).abs() <= 0.002 => json!("paid as new tokens or off-chain (price stays at $1): see the issuer"),
        _ => Value::Null,
    }
}

/// Who can buy it and how, by issuer. Terms change: always point to the issuer's own pages.
fn access(t: &Token) -> Value {
    if let Some(o) = t.own.as_ref().filter(|o| o.kyc.is_some() || o.us.is_some()) {
        return json!({ "kyc": o.kyc, "usPersons": o.us, "howToBuy": o.how, "note": format!("From {}; what is null is not known. Check its own pages before buying: {}", o.source, o.link) });
    }
    let i = t.issuer.as_deref().unwrap_or("").to_lowercase();
    let (kyc, us, how) = if i.contains("blackrock") || i.contains("apollo") || i.contains("hamilton") {
        ("qualified purchasers only, through Securitize; high minimum investment", "restricted", "Mint and redeem with the issuer after onboarding; transfers only between approved wallets")
    } else if i.contains("ondo") {
        ("KYC with Ondo to mint or redeem", "US persons excluded for most Ondo products", "Mint and redeem with Ondo; some trade on DEXes")
    } else if i.contains("xstocks") || i.contains("bstocks") || i.contains("kraken") {
        ("none to trade on DEXes; KYC to mint or redeem with the issuer", "not offered to US persons", "Trade on DEXes and exchanges")
    } else if i.contains("coinbase") {
        ("KYC to mint or redeem with Coinbase Onchain SPV Ltd; permissionless on Base DEXes", "not offered to US persons", "Trade on Base DEXes or mint/redeem as an eligible holder through Coinbase")
    } else if i.contains("robinhood") {
        ("a Robinhood account (EU customers) to buy; on-chain transfers on Robinhood Chain", "not offered to US persons", "Robinhood app; DEX pools on Robinhood Chain")
    } else if i.contains("paxos") || i.contains("tether") || i.contains("matrixdock") {
        ("KYC to mint or redeem with the issuer", "allowed by the issuer for most products", "Trade on DEXes and exchanges; redeem for metal or cash with the issuer")
    } else if i.contains("superstate") || i.contains("franklin") || i.contains("wisdomtree") || i.contains("fidelity") || i.contains("circle") || i.contains("spiko") || i.contains("openeden") || i.contains("midas") {
        ("KYC (often accredited or professional investors) to mint or redeem with the issuer", "depends on the fund", "Subscribe and redeem with the issuer; some trade on DEXes")
    } else if i.contains("prestocks") || i.contains("republic") || i.contains("tessera") {
        ("depends on the platform", "often restricted", "Platform only, sometimes DEXes on Solana; no claim on the company's shares unless the platform says so")
    } else {
        return json!({ "note": "Unknown: check the issuer's terms before buying." });
    };
    json!({ "kyc": kyc, "usPersons": us, "howToBuy": how, "note": "Summary of the issuer's usual terms; check its own pages before buying." })
}

/// Who may hold a listed real world asset, in one sentence; None for any other token or an issuer we have no terms of.
pub fn holder_note(chain: i64, address: &str) -> Option<String> {
    let g = CATALOG.read().unwrap();
    let t = g.as_ref()?.tokens.iter().find(|t| t.chains.iter().any(|(c, a)| a.eq_ignore_ascii_case(address) && chain_id_of(c) == Some(chain)))?;
    says_who(t)
}

fn says_who(t: &Token) -> Option<String> {
    let a = access(t);
    Some(format!("{} is a token of {}: {}; {}. Check the issuer's own terms before you hold it.", t.symbol, t.issuer.as_deref()?, a["kyc"].as_str()?, a["usPersons"].as_str()?))
}

/// Resolve token price in order: live on-chain pool price (prices.rs), the issuer's own price, CoinGecko, Coinbase NAV feed.
pub fn resolve_price(t: &Token, chain_filter: Option<&str>) -> (Option<f64>, Option<&'static str>) {
    let keys: Vec<(i64, String)> = t
        .chains
        .iter()
        .filter(|(c, _)| chain_filter.is_none_or(|f| c.as_str() == f))
        .filter_map(|(c, a)| chain_id_of(c).map(|cid| (cid, a.to_lowercase())))
        .collect();
    if !keys.is_empty() {
        let live = crate::prices::by_address(&keys);
        if let Some((_, _, best)) = live.iter().filter(|x| x.2.live).max_by(|a, b| a.2.pool_tvl.total_cmp(&b.2.pool_tvl)) {
            if best.usd.is_finite() && best.usd > 0.0 {
                return (Some((best.usd * 10_000.0).round() / 10_000.0), Some("pool"));
            }
        }
    }
    if let Some((p, o)) = t.own.as_ref().and_then(|o| Some((o.quote.filter(|p| p.is_finite() && *p > 0.0)?, o))) {
        return (Some((p * 10_000.0).round() / 10_000.0), Some(if o.source == "xStocks" { "share_price" } else { "issuer" }));
    }
    if let Some(p) = t.price.filter(|p| p.is_finite() && *p > 0.0) {
        return (Some(p), Some("coingecko"));
    }
    if let Some(p) = t.nav_price.filter(|p| p.is_finite() && *p > 0.0) {
        return (Some(p), Some(if t.own.is_some() { "issuer_nav" } else { "nav_feed" }));
    }
    (None, None)
}

/// Money in the pools BTB tracks, by (chain, lowercase address): the pool list's own TVL, so a pool with a made up
/// amount is not counted.
/// Each pool with its place in the list, so a pool of two versions of one asset is counted once for the asset.
pub type PoolMoney = HashMap<(String, String), Vec<(usize, f64)>>;
pub fn pool_money(snap: &crate::snapshot::Snapshot) -> PoolMoney {
    let mut m = PoolMoney::new();
    for (i, p) in snap.pools.iter().enumerate().filter(|(_, p)| p.tvl() > 0.0) {
        let chain = chain_alias(&p.chain);
        for a in p.tokens() {
            m.entry((chain.clone(), a.to_lowercase())).or_default().push((i, p.tvl()));
        }
    }
    m
}

/// "no", "yes", "depends" or "unknown": may people in the US buy it, from the issuer's usual terms above.
/// Who a token at this address is for: its issuer and the issuer's usual terms. None when BTB's list does not know it.
pub fn access_of(address: &str) -> Option<(String, Value)> {
    let guard = CATALOG.read().unwrap();
    let t = guard.as_ref()?.tokens.iter().find(|t| t.chains.values().any(|a| a.eq_ignore_ascii_case(address)))?;
    let a = access(t);
    Some((t.issuer.clone().filter(|_| a["kyc"].is_string())?, a))
}

pub(crate) fn us_allowed(access: &Value) -> &'static str {
    match access["usPersons"].as_str() {
        None => "unknown",
        Some(x) if x.starts_with("allowed") => "yes",
        Some(x) if x.starts_with("depends") || x.starts_with("often") => "depends",
        Some(_) => "no",
    }
}

/// Issuers whose symbols name the ticker in a way `underlying` reads for certain.
const TICKER_ISSUERS: [&str; 9] = ["xStocks (Backed)", "Ondo", "bStocks", "Coinbase", "EQX", "Remora", "Robinhood", "Dinari", "Securitize"];
/// Versions of one stock cost nearly the same. A token further than this from the main one is not surely the same share.
const SAME_ASSET_OFF: f64 = 0.25;

/// What a token is a version of, when that is certain: its ticker and class ("stock" or "etf"). Never guessed from a name.
fn sure_asset(t: &Token) -> Option<(String, &'static str)> {
    let class = if t.types.iter().any(|x| x == "etf") { "etf" } else { "stock" };
    t.issuer.as_deref().filter(|i| TICKER_ISSUERS.contains(i)).and_then(|_| underlying(t)).map(|u| (u, class))
}

/// Which version's logo shows the company: the best place in this list. Robinhood's tokens all carry Robinhood's own mark
/// and those of bStocks often a stranger's picture, so they give none.
fn logo_rank(issuer: Option<&str>) -> Option<usize> {
    match issuer {
        Some("Robinhood" | "bStocks") => None,
        Some(i) => Some(["Ondo", "Coinbase", "xStocks (Backed)"].iter().position(|x| *x == i).unwrap_or(9)),
        None => Some(9),
    }
}

/// What an asset says about itself comes from one version, the main one (first): its price, its rule for who may buy and
/// the token a Swap buys always belong together. rulesDiffer: another version has another rule.
pub fn main_version(versions: &[Value]) -> Value {
    let m = versions.first().unwrap_or(&Value::Null);
    json!({
        "plainName": m["plainName"], "priceUsd": m["priceUsd"], "usAllowed": m["access"]["usAllowed"], "mainChain": m["mainChain"], "canSwapOnBtb": m["canSwapOnBtb"],
        "rulesDiffer": versions.iter().any(|v| v["access"]["usAllowed"] != m["access"]["usAllowed"]),
    })
}

/// Tokens grouped into assets, each with its main version first. `money` is what the token has in pools. Groups keep the
/// order of their first token; a token whose asset or price is in doubt stays alone.
fn group_assets<'a>(tokens: &[&'a Token], money: impl Fn(&Token) -> f64, price: impl Fn(&Token) -> Option<f64>) -> Vec<(Option<String>, Vec<&'a Token>)> {
    let mut at: HashMap<(String, &'static str), usize> = HashMap::new();
    let mut groups: Vec<(Option<String>, Vec<&Token>)> = Vec::new();
    for t in tokens {
        match sure_asset(t) {
            Some(k) => match at.get(&k) {
                Some(i) => groups[*i].1.push(t),
                None => {
                    at.insert(k.clone(), groups.len());
                    groups.push((Some(k.0), vec![t]));
                }
            },
            None => groups.push((None, vec![t])),
        }
    }
    let mut out = Vec::new();
    for (ticker, mut list) in groups {
        list.sort_by(|a, b| money(b).total_cmp(&money(a)));
        let main = price(list[0]);
        let (same, other): (Vec<&Token>, Vec<&Token>) = list.into_iter().partition(|t| match (main, price(t)) {
            (Some(m), Some(p)) => (p / m - 1.0).abs() <= SAME_ASSET_OFF,
            _ => true,
        });
        out.push((ticker.clone(), same));
        out.extend(other.into_iter().map(|t| (ticker.clone(), vec![t])));
    }
    out
}

/// Chains whose tokens can be bought on BTB's swap page.
const SWAP_CHAINS: [&str; 9] = ["base", "ethereum", "solana", "arbitrum", "optimism", "polygon", "bsc", "avalanche", "robinhood"];

pub fn rwa_tokens(a: &Map<String, Value>, money: &PoolMoney) -> Result<Value, ToolError> {
    let chain = opt_str(a, "chain")?.map(|c| chain_alias(&c)).filter(|c| c != "all" && !c.is_empty());
    let ty = opt_str(a, "type")?.map(|t| t.trim().to_lowercase());
    let issuer = opt_str(a, "issuer")?.map(|t| t.trim().to_lowercase());
    let q = opt_str(a, "query")?.map(|t| t.trim().to_lowercase());
    let min_cap = a.get("minMarketCapUsd").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let include_zero_supply = opt_bool(a, "include_zero_supply")?.unwrap_or(false);
    let limit = a.get("limit").and_then(|v| v.as_u64()).unwrap_or(50).clamp(1, 500) as usize;
    let by_pools = opt_str(a, "sortBy")?.is_some_and(|s| s.eq_ignore_ascii_case("pools"));
    let grouped = opt_str(a, "groupBy")?.is_some_and(|s| s.eq_ignore_ascii_case("asset"));
    let guard = CATALOG.read().unwrap();
    let Some(cat) = guard.as_ref() else {
        return Err(ToolError("The RWA catalog is still being built (it takes a few minutes after the server starts). Try again shortly.".into()));
    };
    let mut matches: Vec<&Token> = cat
        .tokens
        .iter()
        .filter(|t| include_zero_supply || t.total_supply.is_none_or(|s| s > 0.0))
        .filter(|t| chain.as_ref().is_none_or(|c| t.chains.contains_key(c)))
        .filter(|t| ty.as_ref().is_none_or(|x| x.split(',').map(str::trim).filter(|x| !x.is_empty()).any(|x| t.types.iter().any(|y| y.contains(x)))))
        .filter(|t| issuer.as_ref().is_none_or(|x| t.issuer.as_deref().is_some_and(|i| i.to_lowercase().contains(x.as_str()))))
        .filter(|t| q.as_ref().is_none_or(|x| {
            let sym = t.symbol.to_lowercase();
            // "NVDA" also finds NVDAX, NVDAON, NVDAB, NVDAC (each issuer's version); "superstate" finds USTB.
            t.name.to_lowercase().contains(x.as_str()) || sym == *x || ["x", "on", "b", "c", ".m", "pon"].iter().any(|s| sym == format!("{x}{s}"))
                || t.issuer.as_deref().is_some_and(|i| i.to_lowercase().contains(x.as_str()))
                || grouped && sure_asset(t).is_some_and(|(u, _)| u.eq_ignore_ascii_case(x))
        }))
        .filter(|t| t.market_cap >= min_cap)
        .collect();
    let in_pools = |t: &Token| -> (f64, usize, Option<(String, f64)>) {
        let mut sum = (0.0, 0, None::<(String, f64)>);
        for (c, addr) in t.chains.iter().filter(|(c, _)| chain.as_ref().is_none_or(|x| *c == x)) {
            let Some(l) = money.get(&(c.clone(), addr.to_lowercase())) else { continue };
            let usd: f64 = l.iter().map(|p| p.1).sum();
            sum.0 += usd;
            sum.1 += l.len();
            if sum.2.as_ref().is_none_or(|b| usd > b.1) {
                sum.2 = Some((c.clone(), usd));
            }
        }
        sum
    };
    if by_pools {
        // The catalog is largest first, so tokens without a pool stay in that order.
        matches.sort_by_cached_key(|t| std::cmp::Reverse(in_pools(t).0.round() as u64));
    }
    // Totals over everything that matched, before the limit.
    let mut by_type: BTreeMap<&str, (usize, f64)> = BTreeMap::new();
    let mut by_chain: HashMap<&str, (usize, f64)> = HashMap::new();
    for t in &matches {
        for ty in &t.types {
            let e = by_type.entry(ty.as_str()).or_default();
            e.0 += 1;
            e.1 += t.market_cap;
        }
        for c in t.chains.keys() {
            let e = by_chain.entry(c.as_str()).or_default();
            e.0 += 1;
            e.1 += t.market_cap;
        }
    }
    let mut chains: Vec<(&&str, &(usize, f64))> = by_chain.iter().collect();
    chains.sort_by(|a, b| b.1.1.total_cmp(&a.1.1));
    let round = |x: f64| (x * 100.0).round() / 100.0;
    let mut asset_count = 0;
    let row = |t: &Token| -> Value {
            let shown: Vec<Value> = t.chains.iter().filter(|(c, _)| chain.as_ref().is_none_or(|x| *c == x)).map(|(c, addr)| with_market(c, addr)).collect();
            let (price_usd, price_source) = resolve_price(t, chain.as_deref());
            let (pools_usd, pool_count, main) = in_pools(t);
            let main = main.map(|m| m.0).or_else(|| shown.iter().find(|c| c["chain"] == "ethereum").or(shown.first()).map(|c| c["chain"].as_str().unwrap_or("").to_string()));
            let mut access = access(t);
            access["usAllowed"] = json!(us_allowed(&access));
            let mut row = json!({
                "plainName": plain_name(t), "inPoolsUsd": round(pools_usd), "poolCount": pool_count,
                "mainChain": main.as_ref().map(|c| json!({ "chain": c, "address": t.chains.get(c) })),
                "canSwapOnBtb": pool_count > 0 && main.as_deref().is_some_and(|c| SWAP_CHAINS.contains(&c)),
                "name": t.name, "symbol": t.symbol, "types": t.types, "issuer": t.issuer, "wrapped": t.name.starts_with("Wrapped "),
                "marketCapUsdAllChains": if t.market_cap <= 0.0 && t.own.is_some() { Value::Null } else { json!(round(t.market_cap)) },
                "priceUsd": price_usd,
                "priceSource": price_source,
                "yieldFromPrice30dPct": yield_30d(t), "access": access,
                "chains": shown, "otherChains": if chain.is_some() { t.chains.len().saturating_sub(1) } else { 0 },
            });
            if let Some(m) = row.as_object_mut() {
                if let Some(sup) = t.total_supply {
                    m.insert("totalSupply".into(), json!(sup));
                }
                if let Some(isin) = &t.isin {
                    m.insert("isin".into(), json!(isin));
                }
                if let Some(o) = &t.own {
                    m.insert("supplyByChain".into(), json!(o.supplies));
                    m.insert("aboutThisToken".into(), json!(o.note));
                    m.insert("readFrom".into(), json!({ "project": o.source, "link": o.link }));
                    if let Some(p) = o.claimed {
                        m.insert("priceTheIssuerNamesUsd".into(), json!(p));
                    }
                }
                if !t.id.starts_with("coinbase-") && !t.id.starts_with("own-") {
                    m.insert("coingecko".into(), json!(format!("https://www.coingecko.com/en/coins/{}", t.id)));
                }
            }
            row
    };
    let assets: Option<Vec<Value>> = grouped.then(|| {
        let mut groups: Vec<_> = group_assets(&matches, |t| in_pools(t).0, |t| resolve_price(t, chain.as_deref()).0).into_iter().map(|(ticker, list)| {
            // Each pool once, also when it holds two versions.
            let pools: HashMap<usize, f64> = list.iter().flat_map(|t| t.chains.iter()).filter(|(c, _)| chain.as_ref().is_none_or(|x| *c == x)).filter_map(|(c, addr)| money.get(&(c.clone(), addr.to_lowercase()))).flatten().copied().collect();
            (ticker, list, pools.values().sum::<f64>(), pools.len())
        }).collect();
        groups.sort_by(|a, b| if by_pools { b.2.round().total_cmp(&a.2.round()) } else { b.1.iter().map(|t| t.market_cap).sum::<f64>().total_cmp(&a.1.iter().map(|t| t.market_cap).sum()) });
        asset_count = groups.len();
        groups.into_iter().take(limit).map(|(ticker, list, usd, n)| {
            let versions: Vec<Value> = list.iter().map(|t| row(t)).collect();
            let logo = versions.iter().filter_map(|v| Some((logo_rank(v["issuer"].as_str())?, &v["mainChain"]))).min_by_key(|x| x.0).map(|x| x.1.clone());
            let chains: std::collections::BTreeSet<&String> = list.iter().flat_map(|t| t.chains.keys()).filter(|c| chain.as_ref().is_none_or(|x| *c == x)).collect();
            let mut out = main_version(&versions);
            let more = json!({
                "ticker": ticker, "logoToken": logo, "versionCount": versions.len(),
                "inPoolsUsd": round(usd), "poolCount": n, "chains": chains, "marketCapUsd": round(list.iter().map(|t| t.market_cap).sum()),
                "versions": versions,
            });
            if let (Some(o), Value::Object(more)) = (out.as_object_mut(), more) {
                o.extend(more);
            }
            out
        }).collect()
    });
    let tokens: Vec<Value> = if grouped { Vec::new() } else { matches.iter().take(limit).map(|t| row(t)).collect() };
    let mut out = json!({
        "updatedAt": chrono::DateTime::from_timestamp(cat.built_at, 0).map(|d| d.to_rfc3339()),
        "filters": { "chain": chain, "type": ty, "issuer": issuer, "query": q, "minMarketCapUsd": min_cap, "include_zero_supply": include_zero_supply },
        "matched": matches.len(), "returned": tokens.len(),
        "totalMarketCapUsd": round(matches.iter().map(|t| t.market_cap).sum()),
        "byType": by_type.iter().map(|(k, (n, m))| json!({ "type": k, "tokens": n, "marketCapUsd": round(*m) })).collect::<Vec<_>>(),
        "byChain": chains.iter().take(20).map(|(k, (n, m))| json!({ "chain": k, "tokens": n, "marketCapOfTheseTokensAllChainsUsd": round(*m) })).collect::<Vec<_>>(),
        "marketCapNote": "Market caps are each token's total across every chain (CoinGecko has no per-chain supply), so a token on five chains counts in each chain's row; use them to rank tokens, not to size one chain.",
        "tokens": tokens,
        "note": "Read from the issuers themselves (xStocks, Ondo, Robinhood, Coinbase, Spiko, Centrifuge, Hastra, TownSquare), with supplies counted on the chains, and CoinGecko's RWA categories for the rest, refreshed every 12 hours. Zero supply tokens are hidden unless include_zero_supply is true. Price priority is live pool price, then the issuer's own token price (issuer) or the price of the share behind it (share_price), then CoinGecko, then NAV feed, then the fund's own value (issuer_nav). A size of null is not known.",
    });
    if let Some(list) = assets {
        out["matchedAssets"] = json!(asset_count);
        out["returned"] = json!(list.len());
        out["assets"] = json!(list);
        out["groupNote"] = json!("One entry per stock or ETF, by the ticker its issuer names, the class and a price close to the main version. versions has the one with the most money in pools first; priceUsd, usAllowed, mainChain and canSwapOnBtb are of that version; rulesDiffer says another version has another rule for who may buy. What is not certain stays an entry of its own. tokens is empty.");
    }
    Ok(out)
}

pub fn definitions(read: &Value) -> Vec<Value> {
    vec![json!({
        "name": "rwa_tokens",
        "title": "Real world asset tokens by chain, type and issuer",
        "description": "Tokenized real world assets: treasuries and T-bills, money market funds, stocks, ETFs, pre-IPO shares, gold, silver, commodities, private credit, real estate and bank deposits. Each token comes with its issuer (BlackRock, Ondo, Franklin Templeton, Paxos, Midas, xStocks, Robinhood...), market cap, price and contract address on each chain it lives on, Solana included. Each also says who can buy it (KYC, US persons, how) and, for treasury and fund tokens whose price grows, the yield over the last 30 days. Filter by chain (\"ethereum\", \"solana\", \"base\", \"robinhood\", or all), type, issuer or name (\"NVDA\" finds every issuer's NVDA token); totals by type and by chain come with every answer. Read only.",
        "inputSchema": { "type": "object", "properties": {
            "chain": { "type": "string", "description": "Only tokens deployed on this chain: ethereum, solana, base, arbitrum, bsc, polygon, avalanche, optimism, robinhood, plume, stellar... Leave out (or \"all\") for every chain." },
            "type": { "type": "string", "description": "treasury, money-market-fund, government-bond, stock, etf, index-fund, fund, pre-ipo, gold, silver, commodity, credit, real-estate, bank-deposit or other (nobody checked what it is). Several with commas: \"gold,silver\"." },
            "issuer": { "type": "string", "description": "Part of the issuer's name, e.g. \"Ondo\", \"BlackRock\", \"Robinhood\", \"xStocks\"." },
            "query": { "type": "string", "description": "Part of the token name, or its exact symbol (e.g. \"BUIDL\", \"PAXG\")." },
            "minMarketCapUsd": { "type": "number", "minimum": 0, "description": "Skip tokens smaller than this. Default 0." },
            "include_zero_supply": { "type": "boolean", "description": "Include tokenized stocks whose on-chain supply is currently 0. Default false." },
            "groupBy": { "type": "string", "enum": ["asset"], "description": "asset: one entry per stock or ETF in assets, with every issuer's version inside (tokens is then empty, and limit counts assets)." },
            "sortBy": { "type": "string", "enum": ["marketCap", "pools"], "description": "Largest market cap first (default), or most money in the pools BTB tracks first." },
            "limit": { "type": "integer", "minimum": 1, "maximum": 500, "description": "Tokens to return, largest first. Default 50." }
        } },
        "annotations": read,
    })]
}

/// Treasury and fund tokens matching a symbol, with the yield their price shows: for compare_yield.
pub fn yield_rows(symbol: &str) -> Vec<Value> {
    let guard = CATALOG.read().unwrap();
    let Some(cat) = guard.as_ref() else { return vec![] };
    let q = symbol.to_lowercase();
    cat.tokens
        .iter()
        .filter(|t| t.symbol.to_lowercase() == q)
        .filter_map(|t| {
            let y = yield_30d(t);
            let pct = y.as_f64()?;
            Some(json!({
                "kind": "rwa", "protocol": t.issuer.clone().unwrap_or_else(|| "issuer".into()), "name": t.name, "chain": "several",
                "token": t.symbol, "baseApyPct": pct, "rewardApyPct": 0, "tvlUsd": (t.market_cap).round(),
                "howToDeposit": "Hold the token: its price grows with the yield. Buy with build_swap where a pool exists, or subscribe with the issuer (see access).",
                "access": access(t), "source": "price change over 30 days (CoinGecko)",
            }))
        })
        .collect()
}

// ---- the world price API (src/worldprice.rs) ----

/// The plain ticker a tokenized stock or ETF tracks, from its issuer's naming: AAPLX and WAAPLX (xStocks), AAPLON
/// (Ondo), AAPLB (bStocks), AAPLC (Coinbase), EQAAPL (EQX), RAAPL (Reality); Robinhood, Dinari, Securitize and others
/// keep the ticker itself.
fn underlying(t: &Token) -> Option<String> {
    if !t.types.iter().any(|x| x == "stock" || x == "etf") {
        return None;
    }
    let s = t.symbol.to_uppercase();
    let issuer = t.issuer.as_deref().unwrap_or("").to_lowercase();
    let name = t.name.to_lowercase();
    let cut = |s: &str, pre: &str, suf: &str| -> Option<String> {
        let x = s.strip_prefix(pre)?.strip_suffix(suf)?;
        (x.len() >= 1).then(|| x.to_string())
    };
    let u = if issuer.contains("xstocks") {
        if s.starts_with('W') && name.starts_with("wrapped") { cut(&s, "W", "X") } else { cut(&s, "", "X") }
    } else if issuer == "ondo" {
        cut(&s, "", "ON")
    } else if issuer == "bstocks" {
        cut(&s, "", "B")
    } else if issuer == "coinbase" {
        cut(&s, "", "C")
    } else if issuer == "eqx" {
        cut(&s, "EQ", "")
    } else if name.contains("(reality)") {
        cut(&s, "R", "")
    } else {
        Some(s.trim_end_matches(".D").to_string())
    }?;
    u.chars().all(|c| c.is_ascii_alphanumeric() || c == '.').then_some(u)
}

/// The company or fund a tokenized stock's name points at: "Apple xStock", "Apple (Ondo Tokenized Stock)" and
/// "Apple • Robinhood Token" are all "Apple".
fn plain_name(t: &Token) -> String {
    let n = t.name.split(['(', '•']).next().unwrap_or(&t.name).trim();
    let n = n.strip_prefix("Wrapped ").unwrap_or(n);
    n.trim_end_matches(" xStock").trim_end_matches(" Tokenized Stock").trim().to_string()
}

/// Every tokenized version of a stock or ETF ticker (or a token whose own symbol is `q`), biggest first:
/// (ticker, plain name, rows with symbol, issuer, catalog price, market cap, chains and who can buy).
pub fn stock_versions(q: &str) -> Option<(String, String, Vec<Value>, i64)> {
    let q = q.trim().to_uppercase();
    let g = CATALOG.read().unwrap();
    let cat = g.as_ref()?;
    let mut hit: Vec<&Token> = cat.tokens.iter().filter(|t| underlying(t).as_deref() == Some(q.as_str())).collect();
    if hit.is_empty() {
        // A version's own symbol (AAPLX): its ticker's other versions come with it.
        let Some(u) = cat.tokens.iter().find(|t| t.symbol.eq_ignore_ascii_case(&q)).and_then(underlying) else { return None };
        hit = cat.tokens.iter().filter(|t| underlying(t).as_deref() == Some(u.as_str())).collect();
        return Some((u.clone(), plain_name(hit.first()?), rows_of(&hit), cat.built_at));
    }
    Some((q, plain_name(hit[0]), rows_of(&hit), cat.built_at))
}

fn rows_of(hit: &[&Token]) -> Vec<Value> {
    hit.iter()
        .map(|t| json!({
            "symbol": t.symbol, "name": t.name, "issuer": t.issuer, "type": t.types.first(),
            "catalogPriceUsd": t.price, "marketCapUsdAllChains": t.market_cap.round(),
            "chains": t.chains.iter().map(|(c, a)| with_market(c, a)).collect::<Vec<_>>(),
            "access": access(t),
        }))
        .collect()
}

/// Every token address in the catalog, for the token registry (src/assets.rs): (chain key, address, symbol, name,
/// type, ticker it tracks, issuer).
pub fn addresses() -> Vec<(String, String, String, String, String, Option<String>, Option<String>)> {
    let g = CATALOG.read().unwrap();
    let Some(cat) = g.as_ref() else { return vec![] };
    cat.tokens
        .iter()
        .flat_map(|t| {
            let ticker = underlying(t);
            t.chains.iter().map(move |(c, a)| (c.clone(), a.clone(), t.symbol.clone(), t.name.clone(), t.types.first().cloned().unwrap_or_default(), ticker.clone(), t.issuer.clone()))
        })
        .collect()
}

/// Every tokenized stock and ETF ticker covered: (ticker, plain name, versions, market cap of all versions).
pub fn stock_tickers() -> Vec<(String, String, usize, f64)> {
    let g = CATALOG.read().unwrap();
    let Some(cat) = g.as_ref() else { return vec![] };
    let mut m: BTreeMap<String, (String, usize, f64)> = BTreeMap::new();
    for t in &cat.tokens {
        if let Some(u) = underlying(t) {
            let e = m.entry(u).or_insert_with(|| (plain_name(t), 0, 0.0));
            e.1 += 1;
            e.2 += t.market_cap;
        }
    }
    let mut v: Vec<_> = m.into_iter().map(|(k, (n, c, mc))| (k, n, c, mc)).collect();
    v.sort_by(|a, b| b.3.total_cmp(&a.3));
    v
}

#[cfg(test)]
mod underlying_test {
    use super::*;
    fn tok(sym: &str, name: &str, issuer: Option<&str>) -> Token {
        Token { id: sym.into(), name: name.into(), symbol: sym.into(), types: vec!["stock".into()], issuer: issuer.map(String::from), market_cap: 1.0, price: Some(1.0), nav_price: None, total_supply: None, isin: None, nav_feed_address: None, source: None, change_30d: None, chains: BTreeMap::new(), own: None }
    }
    /// NVIDIA of three issuers is one asset; a look-alike, another class, an unknown issuer or a far price is not.
    #[test]
    fn versions_group_only_when_certain() {
        let mut l = vec![tok("NVDAX", "NVIDIA xStock", Some("xStocks (Backed)")), tok("NVDA", "NVIDIA • Robinhood Token", Some("Robinhood")), tok("NVDAON", "NVIDIA (Ondo Tokenized Stock)", Some("Ondo")),
            tok("NVDA", "NVIDIA", None), tok("NVDA", "NVIDIA (Dinari Tokenized Stock)", Some("Dinari")), tok("NVDAC", "NVIDIA", Some("Coinbase")), tok("PAXG", "PAX Gold", Some("Paxos"))];
        l[4].price = Some(9.0);
        l[5].types = vec!["etf".into()];
        l[6].types = vec!["gold".into()];
        let g = group_assets(&l.iter().collect::<Vec<_>>(), |t| if t.symbol == "NVDAON" { 5.0 } else { 1.0 }, |t| t.price);
        let shape: Vec<(Option<&str>, Vec<&str>)> = g.iter().map(|(k, v)| (k.as_deref(), v.iter().map(|t| t.symbol.as_str()).collect())).collect();
        assert_eq!(shape, [(Some("NVDA"), vec!["NVDAON", "NVDAX", "NVDA"]), (Some("NVDA"), vec!["NVDA"]), (None, vec!["NVDA"]), (Some("NVDA"), vec!["NVDAC"]), (None, vec!["PAXG"])]);
    }
    #[test]
    fn a_logo_is_the_companys() {
        assert!(logo_rank(Some("Robinhood")).is_none() && logo_rank(Some("bStocks")).is_none());
        assert!(logo_rank(Some("Ondo")) < logo_rank(Some("Coinbase")) && logo_rank(Some("Coinbase")) < logo_rank(Some("Dinari")) && logo_rank(None).is_some());
    }
    #[test]
    fn holder_words() {
        let say = |issuer: Option<&str>| says_who(&tok("NVDAc", "NVIDIA", issuer));
        assert!(say(Some("Coinbase")).unwrap().contains("not offered to US persons"));
        assert!(say(Some("Nobody we know")).is_none() && say(None).is_none());
    }
    /// Who may not buy is never shown as "yes" or left blank.
    #[test]
    fn us_buyers() {
        let us = |issuer: Option<&str>| us_allowed(&access(&tok("X", "X", issuer)));
        assert_eq!([us(Some("Coinbase")), us(Some("Ondo")), us(Some("BlackRock (Securitize)")), us(Some("xStocks (Backed)")), us(Some("Robinhood"))], ["no"; 5]);
        assert_eq!((us(Some("Paxos")), us(Some("Superstate")), us(Some("PreStocks")), us(None)), ("yes", "depends", "depends", "unknown"));
    }
    #[test]
    fn tickers() {
        assert_eq!(underlying(&tok("AAPLX", "Apple xStock", Some("xStocks (Backed)"))).as_deref(), Some("AAPL"));
        assert_eq!(underlying(&tok("WAAPLX", "Wrapped Apple xStock", Some("xStocks (Backed)"))).as_deref(), Some("AAPL"));
        assert_eq!(underlying(&tok("WMTX", "Walmart xStock", Some("xStocks (Backed)"))).as_deref(), Some("WMT"));
        assert_eq!(underlying(&tok("AAPLON", "Apple (Ondo Tokenized Stock)", Some("Ondo"))).as_deref(), Some("AAPL"));
        assert_eq!(underlying(&tok("AAPLB", "Apple (bStocks Tokenized Stock)", Some("bStocks"))).as_deref(), Some("AAPL"));
        assert_eq!(underlying(&tok("AAPLC", "Apple (Coinbase Tokenized Stock)", Some("Coinbase"))).as_deref(), Some("AAPL"));
        assert_eq!(underlying(&tok("EQAAPL", "Apple (EQX Tokenized Stock)", Some("EQX"))).as_deref(), Some("AAPL"));
        assert_eq!(underlying(&tok("RAAPL", "Apple Tokenized Stock (Reality)", None)).as_deref(), Some("AAPL"));
        assert_eq!(underlying(&tok("AAPL", "Apple • Robinhood Token", Some("Robinhood"))).as_deref(), Some("AAPL"));
        assert_eq!(plain_name(&tok("AAPL", "Apple • Robinhood Token", None)), "Apple");
        assert_eq!(plain_name(&tok("WAAPLX", "Wrapped Apple xStock", None)), "Apple");
    }
}
