//! The Discover pool pipeline: builds the pool list the API serves, on a schedule. A brand new
//! server gets a quick first list (`first_list`) while the first full one is built.
//!
//! Stage 1: the busiest range pools of every chain (TOP_POOLS), then the deeper per-chain discovery, Solana's DEXes, the
//! stock tokens' pools, Aero and Metric. At least $50k TVL, the 0.5% daily turnover rule, concentrated liquidity only,
//! ranked by 24h volume.

use crate::pools::Pool;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::Duration;

const MIN_TVL: f64 = 50_000.0;
const MIN_TURNOVER: f64 = 0.005;
const MAX_TVL: f64 = 5e9;

fn normalize_chain(name: &str) -> String {
    match name.trim().to_lowercase().as_str() {
        "bsc" | "binance smart chain" | "bnb smart chain" => "BNB Chain".into(),
        "op mainnet" => "Optimism".into(),
        "arbitrum one" => "Arbitrum".into(),
        "avalanche c-chain" => "Avalanche".into(),
        "ethereum mainnet" => "Ethereum".into(),
        "hyperliquid l1" => "HyperEVM".into(),
        _ => name.to_string(),
    }
}

/// src/lib/pools.ts isConcentratedPool.
fn concentrated(p: &Pool) -> bool {
    static NO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:^|[-_])v2(?:$|[-_])|aerodrome-v1|-amm$|^sushiswap$|^curve|^balancer|^blackhole$|wombat|woofi|fluid-dex|raydium|skate|hx-finance|hyperbrick|spinup|gliquid|nest-amm|kyberswap|quickswap-dex|^project-x$").unwrap());
    static YES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)v3|v4|(?:^|[-_])cl(?:$|[-_])|clmm|slipstream|concentrated|bluefin-spot|turbos|orca|hybra|pharaoh|nest-cl").unwrap());
    match p.version.as_deref() {
        Some("V2") => return false,
        Some("V3") | Some("V4") => return true,
        _ => {}
    }
    if matches!(p.liquidity_model.as_deref(), Some("CLMM") | Some("DLMM")) {
        return true;
    }
    let no = &*NO;
    if no.is_match(&p.project) {
        return false;
    }
    YES.is_match(&p.project)
}

fn pool_of(v: &Value) -> Option<Pool> {
    serde_json::from_value(v.clone()).ok()
}
fn f(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or(0.0)
}

/// Stage 1: the busiest pools of each chain that has no per-chain discovery of its own, and the top of the three big
/// ones, whose native coin V4 pools the discovery misses. (chain id, GeckoTerminal network, chain name, pages of 20).
const TOP_POOLS: &[(i64, &str, &str, u32)] = &[
    (1, "eth", "Ethereum", 3), (8453, "base", "Base", 3), (56, "bsc", "BNB Chain", 3), (42161, "arbitrum", "Arbitrum", 3), (10, "optimism", "Optimism", 3),
    (43114, "avax", "Avalanche", 3), (137, "polygon_pos", "Polygon", 3), (130, "unichain", "Unichain", 3), (196, "x-layer", "Xlayer", 3),
    (999, "hyperevm", "HyperEVM", 3), (143, "monad", "Monad", 3),
];

const NATIVE: &str = "0x0000000000000000000000000000000000000000";

/// GeckoTerminal's DEX ids on their way to (label, project, dex id in the discovery's spelling). None: not a venue with
/// price ranges, or one BTB does not know.
fn range_dex(id: &str, network: &str) -> Option<(String, String, String)> {
    let plain = id.replace('_', "-");
    let net = network.replace('_', "-");
    let short = plain.trim_suffix(net.as_str()).trim_suffix("avalanche").trim_suffix("polygon").trim_suffix("bsc").trim_suffix("ethereum").trim_matches('-');
    let (label, project) = match short {
        "uniswap-v3" => ("Uniswap", "uniswap-v3"), "uniswap-v4" => ("Uniswap", "uniswap-v4"),
        "pancakeswap-v3" => ("PancakeSwap", "pancakeswap-amm-v3"), "sushiswap-v3" => ("SushiSwap", "sushiswap-v3"),
        "pharaoh-exchange-v3" => ("Pharaoh", "pharaoh-v3"), "blackhole-v3" => ("Blackhole", "blackhole-clmm"),
        "ramses-v3" => ("Ramses", "ramses-cl-v2"), "camelot-v3" => ("Camelot", "camelot-v3"), "quickswap-v3" => ("QuickSwap", "quickswap-v3"),
        "quickswap-v4" => ("QuickSwap", "quickswap-v4"),
        "hyperswap-v3" => ("HyperSwap", "hyperswap-v3"), "nest" => ("Nest", "nest-cl"), "project-x" => ("Project X", "project-x-v3"),
        "kittenswap-algebra" => ("Kittenswap", "kittenswap-v3"), "velodrome-finance-slipstream" => ("Velodrome", "velodrome-v3"),
        _ => return None,
    };
    Some((label.into(), project.into(), short.replace('-', "_")))
}

/// The top pools of every chain in TOP_POOLS, with fees and symbols read on chain like any discovered pool.
pub async fn top_pools(http: &reqwest::Client, notes: &mut Map<String, Value>) -> Vec<Value> {
    let mut out = Vec::new();
    for (chain_id, network, chain, pages) in TOP_POOLS {
        let mut raw = Vec::new();
        let mut brands = HashMap::new();
        let mut seen = HashSet::new();
        // The busiest pools, then on the chains with big native coin V4 pools those that hold the coin itself.
        let native = if matches!(chain_id, 1 | 56 | 130 | 8453 | 42161) { 2 } else { 0 };
        let lists = (1..=*pages).map(|p| (p, "pools".to_string())).chain((1..=native).map(|p| (p, format!("tokens/{NATIVE}/pools"))));
        for (page, list) in lists {
            for (mut r, _) in gecko_pools(http, &format!("networks/{network}/{list}?page={page}&sort=h24_volume_usd_desc"), "").await {
                if !seen.insert(r.id.clone()) { continue }
                let Some((label, project, dex_id)) = range_dex(&r.dex_id, network) else { continue };
                r.dex_name = label.clone();
                r.dex_id = dex_id.clone();
                brands.insert(dex_id, (label, project));
                raw.push(r);
            }
        }
        let n = raw.len();
        let rows = finish_rows(http, *chain_id, chain, raw, &brands).await;
        tracing::info!(chain, found = n, kept = rows.len(), "top pools");
        notes.insert(format!("top {chain}"), json!(format!("{} of {n}", rows.len())));
        out.extend(rows);
    }
    out.extend(sui_pools(http).await);
    out
}

/// Sui's range pools (Cetus, Bluefin, Turbos). Sui is not an EVM chain, so the row is built from the listing alone.
async fn sui_pools(http: &reqwest::Client) -> Vec<Value> {
    let mut out = Vec::new();
    for page in 1..=3 {
        for (r, name) in gecko_pools(http, &format!("networks/sui-network/pools?page={page}&sort=h24_volume_usd_desc"), "").await {
            let (dex, project) = match r.dex_id.as_str() { "cetus" => ("Cetus", "cetus-clmm"), "bluefin" => ("Bluefin", "bluefin-spot"), "turbos-finance" => ("Turbos", "turbos"), _ => continue };
            let (Some(fee), true) = (r.fee_pct, r.tvl >= MIN_TVL && r.txns >= MIN_TXNS_24H && r.volume / r.tvl >= MIN_TURNOVER) else { continue };
            let Some((a, b)) = name.split_once(" / ") else { continue };
            let (a, b) = (a.trim(), b.split_whitespace().next().unwrap_or("?"));
            let fees = r.volume * fee / 100.0;
            let apy = fees * 365.0 / r.tvl * 100.0;
            let stable = stable_pair(a, b);
            out.push(json!({
                "id": r.id, "project": project, "dex": dex, "chain": "Sui", "pair": format!("{a}-{b}"), "feeTier": (fee * 10_000.0).round(), "tvlUsd": r.tvl,
                "apy": apy, "apyBase": apy, "apyReward": 0, "volume24hUsd": r.volume, "fees24hUsd": fees, "liquidityModel": "CLMM",
                "stablecoin": stable, "ilRisk": if stable { "no" } else { "yes" }, "underlyingTokens": r.tokens, "source": "geckoterminal",
            }));
        }
    }
    out
}

// ---- shared on-chain helpers ----

const STABLES: &[&str] = &["USDC", "USDT", "DAI", "USDS", "USDE", "FRAX", "GHO", "LUSD", "PYUSD", "TUSD", "USDP", "FDUSD"];
const DYNAMIC_FEE_FLAG: u64 = 0x80_0000;
const MAX_PLAUSIBLE_FEE: u64 = 100_000;

pub(crate) fn stable_pair(a: &str, b: &str) -> bool {
    STABLES.contains(&a.to_uppercase().as_str()) && STABLES.contains(&b.to_uppercase().as_str())
}
pub(crate) fn word_u(b: &[u8], i: usize) -> u64 {
    b.get(i * 32 + 24..i * 32 + 32).map(|x| u64::from_be_bytes(x.try_into().unwrap())).unwrap_or(0)
}
pub(crate) fn hexb(s: &str) -> Vec<u8> {
    crate::launchpads::unhex(s)
}
pub(crate) fn sel(sig: &str) -> Vec<u8> {
    hexb(&crate::launchpads::selector(sig))
}
pub(crate) fn is_addr(s: &str) -> bool {
    s.len() == 42 && s.starts_with("0x") && s[2..].chars().all(|c| c.is_ascii_hexdigit())
}
fn is_id64(s: &str) -> bool {
    s.len() == 66 && s.starts_with("0x") && s[2..].chars().all(|c| c.is_ascii_hexdigit())
}
/// Uniswap V4 StateView per discovery chain (src/protocols/dexs/uniswap/v4/addresses.ts).
fn state_view(chain: i64) -> Option<&'static str> {
    Some(match chain {
        1 => "0x7fFE42C4a5DEeA5b0feC41C94C136Cf115597227",
        56 => "0xd13Dd3D6E93f276FAfc9Db9E6BB47C1180aeE0c4",
        8453 => "0xA3c0c9b65baD0b08107Aa264b0f3dB444b867A71",
        4663 => "0xf3334192d15450cdd385c8b70e03f9a6bd9e673b",
        5042 => "0xF3334192D15450CdD385c8B70e03f9A6bD9E673b",
        // docs.uniswap.org/contracts/v4/deployments, read 2026-12-23.
        10 => "0xc18a3169788f4f75a170290584eca6395c75ecdb",
        130 => "0x86e8631a016f9068c3f085faf484ee3f5fdee8f2",
        137 => "0x5ea1bd7974c8a611cbab0bdcafcb1d9cc9b3ba5a",
        143 => "0x77395f3b2e73ae90843717371294fa97cc419d64",
        196 | 42161 => "0x76fd297e2d437cd7f76d50f01afe6160f86e9990",
        999 => "0x1656326235cb9E34Cb58CaDe53AE30789AB32A1A",
        43114 => "0xc3c9e198c735a4b97e3e683f391ccbdd60b69286",
        _ => return None,
    })
}

/// ERC-20 symbols in one Multicall3 round (string or bytes32 answers).
pub(crate) async fn symbols(http: &reqwest::Client, chain: i64, addrs: &[String]) -> HashMap<String, String> {
    let calls: Vec<(String, Vec<u8>)> = addrs.iter().map(|a| (a.clone(), sel("symbol()"))).collect();
    let res = crate::positions::mc(http, chain, &calls).await;
    let mut out = HashMap::new();
    for (a, r) in addrs.iter().zip(res) {
        let Some(b) = r else { continue };
        let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
        let s = crate::swap::decode_string(&format!("0x{hex}")).or_else(|| (b.len() == 32).then(|| String::from_utf8_lossy(&b).trim_end_matches('\0').to_string()));
        if let Some(s) = s.filter(|s| !s.is_empty()) {
            out.insert(a.to_lowercase(), s);
        }
    }
    out
}

// ---- stage 2: Robinhood Chain (DexScreener) ----

/// Robinhood's biggest ERC-20s (Blockscout PRO, up to 250). The list hardly changes and five pages cost 150 of 100,000 free
/// credits a day, so it is read once a day; when that fails, yesterday's list still serves.
async fn robinhood_tokens(http: &reqwest::Client) -> anyhow::Result<Vec<String>> {
    let now = chrono::Utc::now().timestamp();
    let kept = crate::persist::load::<(i64, Vec<String>)>("robinhood_tokens").filter(|k| !k.1.is_empty());
    if let Some((at, l)) = &kept && now - at < 24 * 3600 {
        return Ok(l.clone());
    }
    match robinhood_tokens_now(http).await {
        Ok(l) => {
            crate::persist::save("robinhood_tokens", &(now, &l));
            Ok(l)
        }
        Err(e) => kept.map(|k| k.1).ok_or(e),
    }
}

async fn robinhood_tokens_now(http: &reqwest::Client) -> anyhow::Result<Vec<String>> {
    let key = crate::keys::get("BLOCKSCOUT_API_KEY").ok_or_else(|| anyhow::anyhow!("no Blockscout key"))?;
    let mut tokens: Vec<String> = Vec::new();
    let mut next = String::new();
    for _ in 0..5 {
        let url = format!("https://api.blockscout.com/4663/api/v2/tokens?type=ERC-20&apikey={key}{next}");
        let v: Value = http.get(url).timeout(Duration::from_secs(15)).send().await?.json().await?;
        for t in v["items"].as_array().into_iter().flatten() {
            if let Some(a) = t["address_hash"].as_str().filter(|a| is_addr(a)) && t["reputation"].as_str().map(|r| r.to_lowercase()) != Some("spam".into()) {
                tokens.push(a.to_string());
            }
        }
        match v["next_page_params"].as_object() {
            Some(p) if !p.is_empty() => next = p.iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| format!("&{k}={}", v.as_str().map(String::from).unwrap_or_else(|| v.to_string()))).collect(),
            _ => break,
        }
    }
    if tokens.is_empty() {
        anyhow::bail!("Robinhood token registry unavailable");
    }
    Ok(tokens)
}

/// Robinhood's ERC-20s, their pairs from DexScreener, each pool's fee read on chain.
pub async fn robinhood_pools(http: &reqwest::Client) -> anyhow::Result<Vec<Value>> {
    let tokens = robinhood_tokens(http).await?;
    let pages = futures::future::join_all(tokens.chunks(30).map(|b| {
        let url = format!("https://api.dexscreener.com/tokens/v1/robinhood/{}", b.join(","));
        async move { http.get(url).timeout(Duration::from_secs(15)).send().await.ok()?.json::<Vec<Value>>().await.ok() }
    }))
    .await;
    let mut rows: Vec<Value> = Vec::new();
    let mut seen = HashSet::new();
    for r in pages.into_iter().flatten().flatten() {
        let Some(id) = r["pairAddress"].as_str().map(str::to_lowercase) else { continue };
        if seen.insert(id) {
            rows.push(r);
        }
    }
    // Fees: V3-style pools answer fee(); V4 pools (bytes32 ids) through the StateView's getSlot0 lpFee.
    let probe: Vec<&Value> = rows.iter().filter(|r| {
        let id = r["pairAddress"].as_str().unwrap_or("");
        let v4 = r["labels"].as_array().is_some_and(|l| l.iter().any(|x| x.as_str().map(str::to_lowercase).as_deref() == Some("v4")));
        is_id64(id) || (is_addr(id) && !v4)
    }).collect();
    let calls: Vec<(String, Vec<u8>)> = probe.iter().map(|r| {
        let id = r["pairAddress"].as_str().unwrap_or("");
        if is_id64(id) {
            let mut d = sel("getSlot0(bytes32)");
            d.extend(hexb(id));
            (state_view(4663).unwrap().to_string(), d)
        } else {
            (id.to_string(), sel("fee()"))
        }
    }).collect();
    let res = crate::positions::mc(http, 4663, &calls).await;
    let mut fee_of: HashMap<String, u64> = HashMap::new();
    for (r, b) in probe.iter().zip(res) {
        let Some(b) = b else { continue };
        let id = r["pairAddress"].as_str().unwrap_or("").to_lowercase();
        let fee = if is_id64(&id) { word_u(&b, 3) } else { word_u(&b, 0) };
        if fee > 0 && fee < 1_000_000 {
            fee_of.insert(id, fee);
        }
    }
    let floor = 1_000.0f64.min(MIN_TVL);
    Ok(rows.iter().filter_map(|r| {
        let id = r["pairAddress"].as_str()?;
        let (t0, t1) = (&r["baseToken"], &r["quoteToken"]);
        let (a0, a1, s0, s1) = (t0["address"].as_str()?, t1["address"].as_str()?, t0["symbol"].as_str()?, t1["symbol"].as_str()?);
        let tvl = r["liquidity"]["usd"].as_f64().unwrap_or(0.0);
        if r["chainId"].as_str() != Some("robinhood") || tvl < floor {
            return None;
        }
        let labels: Vec<String> = r["labels"].as_array().map(|l| l.iter().filter_map(|x| x.as_str().map(str::to_lowercase)).collect()).unwrap_or_default();
        let version = if labels.iter().any(|l| l == "v4") { "V4" } else if labels.iter().any(|l| l == "v2") { "V2" } else { "V3" };
        let fee = fee_of.get(&id.to_lowercase()).copied();
        let volume = r["volume"]["h24"].as_f64();
        let fees = match (fee, volume) { (Some(fe), Some(v)) => Some(v * fe as f64 / 1_000_000.0), _ => None };
        let apr = fees.filter(|_| tvl > 0.0).map(|x| x * 365.0 / tvl * 100.0).unwrap_or(0.0);
        let stable = stable_pair(s0, s1);
        let base_usd: f64 = r["priceUsd"].as_str().and_then(|x| x.parse().ok()).unwrap_or(0.0);
        let base_in_quote: f64 = r["priceNative"].as_str().and_then(|x| x.parse().ok()).unwrap_or(0.0);
        let quote_usd = if base_usd > 0.0 && base_in_quote > 0.0 { base_usd / base_in_quote } else { 0.0 };
        let mut prices = Map::new();
        if base_usd > 0.0 { prices.insert(a0.to_lowercase(), json!(base_usd)); }
        if quote_usd > 0.0 { prices.insert(a1.to_lowercase(), json!(quote_usd)); }
        let mut o = json!({
            "id": id, "project": format!("uniswap-{}", version.to_lowercase()),
            "dex": if r["dexId"].as_str() == Some("uniswap") { "Uniswap".to_string() } else { r["dexId"].as_str().filter(|x| !x.is_empty()).unwrap_or("DEX").to_string() },
            "version": version, "chain": "Robinhood Chain", "chainId": 4663, "pair": format!("{s0}-{s1}"),
            "tvlUsd": tvl, "apy": apr, "apyBase": apr, "apyReward": 0,
            "stablecoin": stable, "ilRisk": if stable { "no" } else { "yes" },
            "underlyingTokens": [a0, a1], "tokenPricesUsd": prices, "source": "dexscreener",
        });
        if let Some(fe) = fee { o["feeTier"] = json!(fe); }
        if let Some(v) = volume { o["volume24hUsd"] = json!(v); }
        if let Some(x) = fees { o["fees24hUsd"] = json!(x); }
        if let Some(c) = r["priceChange"]["h24"].as_f64() { o["apyChange1d"] = json!(c); }
        if let Some(u) = r["url"].as_str() { o["externalUrl"] = json!(u); }
        Some(o)
    }).collect())
}

// ---- stage 3: volume-ranked discovery per chain (DexPaprika + on-chain fees) ----

pub const DISCOVERY_CHAINS: &[(i64, &str, &str)] = &[(1, "ethereum", "Ethereum"), (8453, "base", "Base"), (56, "bsc", "BNB Chain"), (4663, "robinhood", "Robinhood Chain"), (5042, "arc", "Arc")];
const MIN_TXNS_24H: f64 = 10.0;

fn paprika_get(http: &reqwest::Client, url: String) -> reqwest::RequestBuilder {
    let rb = http.get(url).timeout(Duration::from_secs(20));
    match crate::keys::get("DEXPAPRIKA_API_KEY") { Some(k) => rb.header("Authorization", k), None => rb }
}

fn strip_version(name: &str) -> String {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\s+v?\d+(\.\d+)?$").unwrap());
    RE.replace(name, "").trim().to_string()
}
fn brand_key(protocol: &str) -> String {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)v\d+(\.\d+)?$").unwrap());
    RE.replace(protocol, "").to_string()
}
fn dex_version(dex_id: &str) -> Option<&'static str> {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)_v(\d)").unwrap());
    static CL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)slipstream|clmm|_cl$").unwrap());
    if let Some(c) = RE.captures(dex_id) {
        return match &c[1] { "4" => Some("V4"), "3" => Some("V3"), "2" => Some("V2"), _ => None };
    }
    CL.is_match(dex_id).then_some("V3")
}

/// One provider row, shaped like DexPaprikaPoolRow.
pub struct Raw {
    pub id: String,
    pub dex_id: String,
    pub dex_name: String,
    pub volume: f64,
    pub tvl: f64,
    pub txns: f64,
    pub price_change: Option<f64>,
    pub tokens: Vec<String>,
    pub fee_pct: Option<f64>,
    /// When the pool was created (unix seconds), where the source says it.
    pub created: Option<i64>,
}

/// A time as the sources write it, in unix seconds: ISO text, seconds or milliseconds. None for a missing or empty one.
fn born(v: &Value) -> Option<i64> {
    let n = |x: i64| if x > 100_000_000_000 { x / 1000 } else { x };
    let t = match v {
        Value::String(s) => s.parse::<i64>().ok().map(n).or_else(|| chrono::DateTime::parse_from_rfc3339(s).ok().map(|d| d.timestamp())),
        _ => v.as_i64().map(n),
    };
    // Before the first pools with price ranges: not a date.
    t.filter(|t| *t > 1_500_000_000)
}

/// Rows that say when a pool was created, for the rows of the same pool that do not.
fn births(rows: &[Value], into: &mut HashMap<String, i64>) {
    into.extend(rows.iter().filter_map(|p| Some((born_key(p), p["createdAt"].as_i64()?))));
}
fn born_key(p: &Value) -> String {
    format!("{}:{}", p["chain"].as_str().unwrap_or(""), p["id"].as_str().unwrap_or("").to_lowercase())
}
fn with_births(rows: &mut [Value], known: &HashMap<String, i64>) {
    for p in rows.iter_mut().filter(|p| p["createdAt"].is_null()) {
        if let Some(t) = known.get(&born_key(p)) {
            p["createdAt"] = json!(t);
        }
    }
}

/// DexPaprika: the network's top pools by 24h volume (pages of 100), and its DEX registry for brand labels.
async fn paprika_top(http: &reqwest::Client, network: &str, limit: usize) -> Vec<Raw> {
    let mut out = Vec::new();
    let mut cursor: Option<String> = None;
    while out.len() < limit {
        let page = 100.min(limit - out.len());
        let mut url = format!("https://api.dexpaprika.com/networks/{network}/pools/search?limit={page}");
        if let Some(c) = &cursor { url.push_str(&format!("&cursor={c}")); }
        let Ok(r) = paprika_get(http, url).send().await else { break };
        let Ok(body) = r.json::<Value>().await else { break };
        let rows = body["results"].as_array().cloned().unwrap_or_default();
        if rows.is_empty() { break; }
        for row in rows {
            let tokens: Vec<String> = row["tokens"].as_array().map(|t| t.iter().filter_map(|x| x["id"].as_str().map(String::from)).collect()).unwrap_or_default();
            let Some(id) = row["id"].as_str() else { continue };
            if tokens.len() < 2 { continue; }
            out.push(Raw {
                id: id.to_string(),
                dex_id: row["dex_id"].as_str().unwrap_or("unknown").to_string(),
                dex_name: row["dex_name"].as_str().or(row["dex_id"].as_str()).unwrap_or("DEX").to_string(),
                volume: row["volume_usd_24h"].as_f64().unwrap_or(0.0),
                tvl: row["liquidity_usd"].as_f64().unwrap_or(0.0),
                txns: row["transactions_24h"].as_f64().unwrap_or(0.0),
                price_change: row["price_change_percentage_24h"].as_f64(),
                tokens,
                fee_pct: row["fee"].as_f64().filter(|x| *x > 0.0),
                created: born(&row["created_at"]),
            });
        }
        match (body["has_next_page"].as_bool(), body["next_cursor"].as_str()) {
            (Some(true), Some(c)) => cursor = Some(c.to_string()),
            _ => break,
        }
    }
    out
}

/// DexPaprika's DEX registry: dexId -> (brand label, protocol) as src/lib/pools.ts brandLabels builds it.
pub async fn paprika_brands(http: &reqwest::Client, network: &str) -> (HashMap<String, (String, String)>, Vec<(String, String, f64)>) {
    let v: Value = match paprika_get(http, format!("https://api.dexpaprika.com/networks/{network}/dexes?limit=100")).send().await {
        Ok(r) => r.json().await.unwrap_or(Value::Null),
        Err(_) => Value::Null,
    };
    let rows = v["dexes"].as_array().or(v["results"].as_array()).or(v.as_array()).cloned().unwrap_or_default();
    let dexes: Vec<(String, String, String, f64)> = rows.iter().filter_map(|d| {
        let id = d["dex_id"].as_str()?.to_string();
        Some((id.clone(), d["dex_name"].as_str().unwrap_or(&id).to_string(), d["protocol"].as_str().unwrap_or(&id).to_string(), d["volume_usd_24h"].as_f64().unwrap_or(0.0)))
    }).collect();
    let mut by_brand: HashMap<String, String> = HashMap::new();
    for (_, name, protocol, _) in &dexes {
        let k = brand_key(protocol);
        let cand = { let s = strip_version(name); if s.is_empty() { name.clone() } else { s } };
        if by_brand.get(&k).is_none_or(|cur| cand.len() < cur.len()) {
            by_brand.insert(k, cand);
        }
    }
    let map = dexes.iter().map(|(id, name, protocol, _)| {
        let k = brand_key(protocol);
        (id.clone(), (by_brand.get(&k).cloned().unwrap_or_else(|| strip_version(name)), k))
    }).collect();
    (map, dexes.into_iter().map(|(id, name, _, vol)| (id, name, vol)).collect())
}

/// src/lib/pools.ts finishRows: live pools only, fee read on chain from venues whose units we know, symbols on chain.
pub async fn finish_rows(http: &reqwest::Client, chain_id: i64, chain_name: &str, rows: Vec<Raw>, brands: &HashMap<String, (String, String)>) -> Vec<Value> {
    finish_rows_with(http, chain_id, chain_name, rows, brands, (MIN_TVL, MIN_TXNS_24H, MIN_TURNOVER)).await
}

/// finish_rows with its own floor (TVL, trades a day, daily turnover): tokenized stock pools trade little but are
/// listed from a smaller TVL (src/assets.rs).
pub async fn finish_rows_with(http: &reqwest::Client, chain_id: i64, chain_name: &str, rows: Vec<Raw>, brands: &HashMap<String, (String, String)>, floor: (f64, f64, f64)) -> Vec<Value> {
    let (min_tvl, min_txns, min_turnover) = floor;
    static FIXED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:^|[_-])v2$|sushiswap|solidly").unwrap());
    static UNI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)uniswap|pancakeswap|slipstream|velodrome|aerodrome|sushiswap_v3|quickswap|thena|ramses|pharaoh|blackhole|algebra|camelot").unwrap());
    static V4: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)uniswap[_-]?v4").unwrap());
    let fixed = &*FIXED;
    let uni = &*UNI;
    let v4re = &*V4;
    let live: Vec<Raw> = rows.into_iter().filter(|r| r.tvl >= min_tvl && r.txns >= min_txns && r.volume / r.tvl.max(1.0) >= min_turnover).collect();
    if live.is_empty() {
        return vec![];
    }
    let mut fee_of: HashMap<String, u64> = HashMap::new();
    // Round 1: fee() and Algebra's globalState() for pool contracts on known venues; V4 through the StateView.
    let probes: Vec<&Raw> = live.iter().filter(|r| is_addr(&r.id) && !fixed.is_match(&r.dex_id) && uni.is_match(&r.dex_id) && r.fee_pct.is_none()).collect();
    let calls: Vec<(String, Vec<u8>)> = probes.iter().flat_map(|r| [(r.id.clone(), sel("fee()")), (r.id.clone(), sel("globalState()"))]).collect();
    let res = crate::positions::mc(http, chain_id, &calls).await;
    for (i, r) in probes.iter().enumerate() {
        let fee = res[i * 2].as_ref().map(|b| word_u(b, 0)).or_else(|| res[i * 2 + 1].as_ref().map(|b| word_u(b, 2)));
        if let Some(fe) = fee.filter(|fe| *fe > 0 && *fe <= MAX_PLAUSIBLE_FEE && fe & DYNAMIC_FEE_FLAG == 0) {
            fee_of.insert(r.id.to_lowercase(), fe);
        }
    }
    if let Some(sv) = state_view(chain_id) {
        let v4: Vec<&Raw> = live.iter().filter(|r| v4re.is_match(&r.dex_id) && is_id64(&r.id) && r.fee_pct.is_none()).collect();
        let calls: Vec<(String, Vec<u8>)> = v4.iter().map(|r| { let mut d = sel("getSlot0(bytes32)"); d.extend(hexb(&r.id)); (sv.to_string(), d) }).collect();
        for (r, b) in v4.iter().zip(crate::positions::mc(http, chain_id, &calls).await) {
            if let Some(fe) = b.map(|b| word_u(&b, 3)).filter(|fe| *fe > 0 && *fe <= MAX_PLAUSIBLE_FEE && fe & DYNAMIC_FEE_FLAG == 0) {
                fee_of.insert(r.id.to_lowercase(), fe);
            }
        }
    }
    for r in &live {
        let k = r.id.to_lowercase();
        if fee_of.contains_key(&k) {
            continue;
        }
        if let Some(p) = r.fee_pct {
            let tier = (p * 10_000.0).round() as u64;
            if tier > 0 && tier <= MAX_PLAUSIBLE_FEE {
                fee_of.insert(k, tier);
            }
        } else if fixed.is_match(&r.dex_id) {
            fee_of.insert(k, 3_000);
        }
    }
    let priced: Vec<&Raw> = live.iter().filter(|r| fee_of.contains_key(&r.id.to_lowercase())).collect();
    let addrs: Vec<String> = priced.iter().flat_map(|r| r.tokens.iter().take(2).map(|a| a.to_lowercase())).filter(|a| is_addr(a)).collect::<HashSet<_>>().into_iter().collect();
    let mut sym = symbols(http, chain_id, &addrs).await;
    // A V4 pool can hold the chain's own coin, which has no contract to ask.
    sym.insert(NATIVE.into(), native_symbol(chain_id).into());
    priced.iter().filter_map(|r| {
        let fee = fee_of[&r.id.to_lowercase()];
        let (a, b) = (&r.tokens[0], &r.tokens[1]);
        let (s0, s1) = (sym.get(&a.to_lowercase())?, sym.get(&b.to_lowercase())?);
        let fees = r.volume * fee as f64 / 1_000_000.0;
        let apy = if r.tvl > 0.0 { fees * 365.0 / r.tvl * 100.0 } else { 0.0 };
        let stable = stable_pair(s0, s1);
        let version = dex_version(&r.dex_id);
        let (label, protocol) = brands.get(&r.dex_id).cloned().unwrap_or_else(|| (strip_version(&r.dex_name), r.dex_id.clone()));
        let mut o = json!({
            "id": r.id, "project": protocol, "dex": label, "chain": normalize_chain(chain_name), "chainId": chain_id,
            "pair": format!("{s0}-{s1}"), "feeTier": fee, "tvlUsd": r.tvl, "apy": apy, "apyBase": apy, "apyReward": 0,
            "volume24hUsd": r.volume, "fees24hUsd": fees, "liquidityModel": if version == Some("V2") { "AMM" } else { "CLMM" },
            "stablecoin": stable, "ilRisk": if stable { "no" } else { "yes" }, "underlyingTokens": [a, b], "source": "dexscreener",
        });
        if let Some(v) = version { o["version"] = json!(v); }
        if let Some(c) = r.price_change { o["apyChange1d"] = json!(c); }
        if let Some(t) = r.created { o["createdAt"] = json!(t); }
        Some(o)
    }).collect()
}

pub async fn discover_chain(http: &reqwest::Client, chain_id: i64, network: &str, chain: &str, limit: usize) -> Vec<Value> {
    let (top, (brands, _)) = futures::join!(paprika_top(http, network, limit), paprika_brands(http, network));
    finish_rows(http, chain_id, chain, top, &brands).await
}

// ---- Solana: concentrated pools straight from Raydium, Orca and Meteora ----

/// A Solana address (base58, 32 to 44 characters). Case matters: never lowercase one for a request.
fn is_b58(s: &str) -> bool {
    (32..=44).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphanumeric() && !matches!(c, '0' | 'O' | 'I' | 'l'))
}

async fn get_json(http: &reqwest::Client, url: &str) -> Option<Value> {
    let r = http.get(url).timeout(Duration::from_secs(30)).send().await.ok()?;
    if !r.status().is_success() {
        return None;
    }
    r.json::<Value>().await.ok()
}

/// One Solana pool row in the same shape as the EVM rows. `fees` is the DEX's own 24h fee figure when it has one
/// (dynamic fees included); otherwise volume times the fee tier. Add-liquidity is EVM only for now.
#[allow(clippy::too_many_arguments)]
pub(crate) fn native_symbol(chain: i64) -> &'static str {
    match chain { 56 => "BNB", 137 => "POL", 43114 => "AVAX", 999 => "HYPE", 143 => "MON", 196 => "OKB", 5000 => "MNT", 5042 => "USDC", _ => "ETH" }
}

fn solana_row(id: &str, project: &str, dex: &str, model: &str, mints: [&str; 2], syms: [&str; 2], logos: [Option<&str>; 2], fee_tier: f64, tvl: f64, volume: f64, fees: Option<f64>, reward_apr: f64) -> Option<Value> {
    if !is_b58(id) || tvl < MIN_TVL || volume / tvl.max(1.0) < MIN_TURNOVER || fee_tier <= 0.0 {
        return None;
    }
    let sym = |s: &str| if s == "WSOL" { "SOL".to_string() } else { s.to_string() };
    let (s0, s1) = (sym(syms[0]), sym(syms[1]));
    if s0.is_empty() || s1.is_empty() {
        return None;
    }
    let fees = fees.unwrap_or(volume * fee_tier / 1_000_000.0);
    let base = fees * 365.0 / tvl * 100.0;
    let stable = stable_pair(&s0, &s1);
    let mut o = json!({
        "id": id, "project": project, "dex": dex, "chain": "Solana", "pair": format!("{s0}-{s1}"), "feeTier": fee_tier,
        "tvlUsd": tvl, "apy": base + reward_apr, "apyBase": base, "apyReward": reward_apr, "volume24hUsd": volume, "fees24hUsd": fees,
        "liquidityModel": model, "stablecoin": stable, "ilRisk": if stable { "no" } else { "yes" }, "underlyingTokens": mints, "source": project,
    });
    if logos.iter().any(Option::is_some) {
        o["tokenLogos"] = json!(logos);
    }
    Some(o)
}

/// The busiest concentrated pools on Solana from each DEX's own API: Raydium CLMM, Orca Whirlpools, Meteora DLMM.
pub async fn solana_pools(http: &reqwest::Client, notes: &mut Map<String, Value>) -> Vec<Value> {
    let n = |v: &Value| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()));
    let mut out = Vec::new();
    // Raydium CLMM: feeRate is a fraction (0.0004 = 0.04%).
    let mut ray = 0;
    if let Some(v) = get_json(http, "https://api-v3.raydium.io/pools/info/list?poolType=concentrated&poolSortField=volume24h&sortType=desc&pageSize=300&page=1").await {
        for r in v["data"]["data"].as_array().into_iter().flatten() {
            let (a, b) = (&r["mintA"], &r["mintB"]);
            let reward: f64 = r["day"]["rewardApr"].as_array().into_iter().flatten().filter_map(|x| x.as_f64()).sum();
            if let Some(mut row) = solana_row(
                r["id"].as_str().unwrap_or(""), "raydium-clmm", "Raydium", "CLMM",
                [a["address"].as_str().unwrap_or(""), b["address"].as_str().unwrap_or("")],
                [a["symbol"].as_str().unwrap_or(""), b["symbol"].as_str().unwrap_or("")],
                [a["logoURI"].as_str(), b["logoURI"].as_str()],
                n(&r["feeRate"]).unwrap_or(0.0) * 1_000_000.0, n(&r["tvl"]).unwrap_or(0.0), n(&r["day"]["volume"]).unwrap_or(0.0), n(&r["day"]["volumeFee"]), reward,
            ) {
                if let Some(t) = born(&r["openTime"]) { row["createdAt"] = json!(t); }
                out.push(row);
                ray += 1;
            }
        }
        notes.insert("solana raydium".into(), json!(ray));
    } else {
        notes.insert("solana raydium".into(), json!("failed"));
    }
    // Orca Whirlpools: feeRate in millionths (400 = 0.04%), the same unit as feeTier. Two pages of 100.
    let (mut orca, mut cursor, mut ok) = (0, String::new(), false);
    for _ in 0..2 {
        let url = format!("https://api.orca.so/v2/solana/pools?sortBy=volume24h&sortDirection=desc&size=100{}", if cursor.is_empty() { String::new() } else { format!("&next={cursor}") });
        let Some(v) = get_json(http, &url).await else { break };
        ok = true;
        for r in v["data"].as_array().into_iter().flatten() {
            let (a, b) = (&r["tokenA"], &r["tokenB"]);
            let day = &r["stats"]["24h"];
            if let Some(row) = solana_row(
                r["address"].as_str().unwrap_or(""), "orca-whirlpools", "Orca", "CLMM",
                [a["address"].as_str().unwrap_or(""), b["address"].as_str().unwrap_or("")],
                [a["symbol"].as_str().unwrap_or(""), b["symbol"].as_str().unwrap_or("")],
                [a["imageUrl"].as_str(), b["imageUrl"].as_str()],
                n(&r["feeRate"]).unwrap_or(0.0), n(&r["tvlUsdc"]).unwrap_or(0.0), n(&day["volume"]).unwrap_or(0.0), n(&day["fees"]), 0.0,
            ) {
                out.push(row);
                orca += 1;
            }
        }
        match v["meta"]["cursor"]["next"].as_str() {
            Some(c) => cursor = c.to_string(),
            None => break,
        }
    }
    notes.insert("solana orca".into(), if ok { json!(orca) } else { json!("failed") });
    // Meteora DLMM: base_fee_pct in percent (0.03 = 0.03%); its 24h fees include the dynamic fee.
    let (mut met, mut ok) = (0, false);
    for page in 1..=2 {
        let Some(v) = get_json(http, &format!("https://dlmm.datapi.meteora.ag/pools?page={page}&page_size=100&sort_by=volume_24h:desc")).await else { break };
        ok = true;
        for r in v["data"].as_array().into_iter().flatten() {
            if r["is_blacklisted"] == true {
                continue;
            }
            let (a, b) = (&r["token_x"], &r["token_y"]);
            if let Some(mut row) = solana_row(
                r["address"].as_str().unwrap_or(""), "meteora-dlmm", "Meteora", "DLMM",
                [a["address"].as_str().unwrap_or(""), b["address"].as_str().unwrap_or("")],
                [a["symbol"].as_str().unwrap_or(""), b["symbol"].as_str().unwrap_or("")],
                [a["icon"].as_str(), b["icon"].as_str()],
                n(&r["pool_config"]["base_fee_pct"]).unwrap_or(0.0) * 10_000.0, n(&r["tvl"]).unwrap_or(0.0), n(&r["volume"]["24h"]).unwrap_or(0.0), n(&r["fees"]["24h"]), 0.0,
            ) {
                if let Some(t) = born(&r["created_at"]) { row["createdAt"] = json!(t); }
                out.push(row);
                met += 1;
            }
        }
    }
    notes.insert("solana meteora".into(), if ok { json!(met) } else { json!("failed") });
    // Fake tokens can claim any price, so a pool's TVL means nothing unless both tokens are known: only pools whose
    // two tokens Jupiter verifies are kept. If Jupiter cannot be read, no Solana pools this round (the last ones carry).
    let mints: Vec<String> = out.iter().flat_map(|p| p["underlyingTokens"].as_array().cloned().unwrap_or_default()).filter_map(|m| m.as_str().map(String::from)).collect::<HashSet<_>>().into_iter().collect();
    let Some(verified) = crate::jup::verified_mints(http, &mints).await else {
        notes.insert("solana verified".into(), json!("failed: Jupiter not reachable"));
        return vec![];
    };
    let before = out.len();
    out.retain(|p| p["underlyingTokens"].as_array().is_some_and(|t| t.len() == 2 && t.iter().all(|m| m.as_str().is_some_and(|m| verified.contains_key(m)))));
    // Logos the DEX did not give (Meteora gives none): Jupiter's icons.
    for p in out.iter_mut() {
        let has = p["tokenLogos"].as_array().is_some_and(|l| l.iter().all(|x| x.is_string()));
        if has {
            continue;
        }
        let logos: Vec<Value> = p["underlyingTokens"].as_array().cloned().unwrap_or_default().iter().enumerate().map(|(i, m)| {
            p["tokenLogos"].get(i).filter(|x| x.is_string()).cloned().or_else(|| m.as_str().and_then(|m| verified.get(m).cloned().flatten()).map(Value::from)).unwrap_or(Value::Null)
        }).collect();
        p["tokenLogos"] = json!(logos);
    }
    notes.insert("solana unverified dropped".into(), json!(before - out.len()));
    out
}

// ---- stage 4: extra DEXes per chain, Aero, Metric (GeckoTerminal paced like src/lib/geckoterminal.ts) ----

/// GeckoTerminal's public API: one call every 2.5 s across the server, a 429 honoured with Retry-After, twice.
async fn gecko(http: &reqwest::Client, path: &str) -> Option<Value> {
    static GATE: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    let _g = GATE.get_or_init(|| tokio::sync::Mutex::new(())).lock().await;
    let url = format!("https://api.geckoterminal.com/api/v2/{path}");
    let mut out = None;
    for _ in 0..3 {
        let Ok(r) = http.get(&url).timeout(Duration::from_secs(12)).send().await else { break };
        if r.status().as_u16() == 429 {
            let wait = r.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok()).filter(|w| *w > 0).map(|w| w.min(20)).unwrap_or(8);
            tokio::time::sleep(Duration::from_secs(wait)).await;
            continue;
        }
        if r.status().is_success() {
            out = r.json::<Value>().await.ok();
        }
        break;
    }
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    out
}

/// One page (20) of a DEX's top pools by 24h volume, shaped like DexPoolRow (name kept for Aero symbols).
async fn gecko_dex_pools(http: &reqwest::Client, network: &str, dex_id: &str, page: u32) -> Vec<(Raw, String)> {
    gecko_dex_page(http, network, dex_id, page).await.map(|x| x.0).unwrap_or_default()
}

/// One page of a DEX's pools and whether more follow. None: the page could not be read, which is not an empty page.
async fn gecko_dex_page(http: &reqwest::Client, network: &str, dex_id: &str, page: u32) -> Option<(Vec<(Raw, String)>, bool)> {
    let v = gecko(http, &format!("networks/{network}/dexes/{dex_id}/pools?page={page}&sort=h24_volume_usd_desc")).await?;
    let n = v["data"].as_array()?.len();
    Some((raw_pools(&v, dex_id), n >= 20))
}

/// A GeckoTerminal pool listing as rows, with each pool's shown name.
async fn gecko_pools(http: &reqwest::Client, path: &str, dex_id: &str) -> Vec<(Raw, String)> {
    gecko(http, path).await.map(|v| raw_pools(&v, dex_id)).unwrap_or_default()
}

fn raw_pools(v: &Value, dex_id: &str) -> Vec<(Raw, String)> {
    static FEE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([\d.]+)%\s*$").unwrap());
    let fee_re = &*FEE;
    v["data"].as_array().into_iter().flatten().filter_map(|row| {
        let a = &row["attributes"];
        let address = a["address"].as_str()?.to_lowercase();
        // "network_0xaddress"; a Sui coin's own name can hold an underscore, so the cut is at the address.
        let tok = |k: &str| row["relationships"][k]["data"]["id"].as_str().map(|x| {
            let a = x.find("_0x").map_or_else(|| x.split('_').next_back().unwrap_or(x), |i| &x[i + 1..]);
            // A Sui coin type is case sensitive.
            if a.contains("::") { a.to_string() } else { a.to_lowercase() }
        });
        let (base, quote) = (tok("base_token")?, tok("quote_token")?);
        let name = a["name"].as_str().unwrap_or("").to_string();
        let tx = &a["transactions"]["h24"];
        let num = |x: &Value| x.as_str().and_then(|s| s.parse::<f64>().ok()).or(x.as_f64());
        Some((Raw {
            id: address,
            dex_id: row["relationships"]["dex"]["data"]["id"].as_str().unwrap_or(dex_id).to_string(),
            dex_name: String::new(),
            volume: num(&a["volume_usd"]["h24"]).unwrap_or(0.0),
            tvl: num(&a["reserve_in_usd"]).unwrap_or(0.0),
            txns: tx["buys"].as_f64().unwrap_or(0.0) + tx["sells"].as_f64().unwrap_or(0.0),
            price_change: num(&a["price_change_percentage"]["h24"]),
            tokens: vec![base, quote],
            fee_pct: fee_re.captures(&name).and_then(|c| c[1].parse().ok()),
            created: born(&a["pool_created_at"]),
        }, name))
    }).collect()
}

fn gecko_network(chain_id: i64) -> Option<&'static str> {
    Some(match chain_id {
        1 => "eth", 56 => "bsc", 137 => "polygon_pos", 42161 => "arbitrum", 10 => "optimism", 8453 => "base", 43114 => "avax",
        59144 => "linea", 80094 => "berachain", 2020 => "ronin", 130 => "unichain", 999 => "hyperevm", 9745 => "plasma",
        42793 => "etherlink", 143 => "monad", 4326 => "megaeth", 4663 => "robinhood", 5042 => "arc", 57073 => "ink", 196 => "x-layer",
        _ => return None,
    })
}

/// src/lib/pools.ts ingestChainExtras: the top pools of up to 25 concentrated venues the snapshot does not cover
/// yet on one chain, ranked by DexPaprika's per-DEX volume, inside a 5 minute budget.
pub async fn chain_extras(http: &reqwest::Client, chain_id: i64, network: &str, chain: &str, existing: &[Value]) -> Vec<Value> {
    let Some(g) = gecko_network(chain_id) else { return vec![] };
    let covered: HashSet<String> = existing.iter().filter_map(|p| p["project"].as_str().map(brand_key)).collect();
    let mut registry: Vec<(String, String)> = Vec::new();
    for page in 1..=5 {
        let Some(v) = gecko(http, &format!("networks/{g}/dexes?page={page}")).await else { break };
        let rows = v["data"].as_array().cloned().unwrap_or_default();
        for r in &rows {
            if let Some(id) = r["id"].as_str() {
                registry.push((id.to_string(), r["attributes"]["name"].as_str().unwrap_or(id).to_string()));
            }
        }
        if rows.len() < 20 { break; }
    }
    let suffix = format!("-{g}");
    let gecko_brand = |id: &str| brand_key(&id.trim_suffix(suffix.as_str()).replace('-', "_"));
    static NOT_CL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:^|[_-])v2(?:$|[_-])|launchpad|bankr|virtuals|clanker|mint-club|curve|kickstart|legacy|dlmm|family|abyss|parityswap|robinswap|hoodit").unwrap());
    static CL_HINT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)v3|v4|(?:^|[-_])cl(?:$|[-_])|clmm|slipstream|concentrated|maverick|hydrex|thena|ramses|giga|ekubo").unwrap());
    let not_cl = &*NOT_CL;
    let cl_hint = &*CL_HINT;
    let (_, paprika) = paprika_brands(http, network).await;
    let squash = |s: &str| s.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>();
    let volume_of = |gid: &str| {
        let k = squash(gid.trim_suffix(suffix.as_str()));
        paprika.iter().find(|(id, name, _)| squash(id) == k || squash(name) == k).map(|x| x.2).unwrap_or(0.0)
    };
    let mut uncovered: Vec<(String, String, f64, u8)> = registry.into_iter().filter(|(id, _)| !covered.contains(&gecko_brand(id)) && !not_cl.is_match(id)).map(|(id, name)| { let v = volume_of(&id); let cl = cl_hint.is_match(&id) as u8; (id, name, v, cl) }).collect();
    uncovered.sort_by(|a, b| b.2.total_cmp(&a.2).then(b.3.cmp(&a.3)));
    uncovered.truncate(25);
    eprintln!("extras debug: covered {} uncovered {:?}", covered.len(), uncovered.iter().map(|u| &u.0).collect::<Vec<_>>());
    let seen: HashSet<String> = existing.iter().filter_map(|p| p["id"].as_str().map(str::to_lowercase)).collect();
    let deadline = std::time::Instant::now() + Duration::from_mins(5);
    let mut rows = Vec::new();
    let mut taken = HashSet::new();
    for (id, name, _, _) in uncovered {
        if std::time::Instant::now() > deadline { break; }
        for (mut r, _) in gecko_dex_pools(http, g, &id, 1).await {
            if seen.contains(&r.id) || !taken.insert(r.id.clone()) { continue; }
            r.dex_id = id.trim_suffix(suffix.as_str()).replace('-', "_");
            static PAREN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*\([^)]*\)\s*$").unwrap());
            r.dex_name = PAREN.replace(&name, "").to_string();
            rows.push(r);
        }
    }
    eprintln!("extras debug: raw rows {}", rows.len());
    finish_rows(http, chain_id, chain, rows, &HashMap::new()).await
}

/// src/lib/aeroPools.ts: Aero's pools on every chain it runs on, from GeckoTerminal, with spacing and fee read on chain.
/// Also returns the chains whose lists were read to the end.
pub async fn aero_pools(http: &reqwest::Client) -> (Vec<Value>, HashSet<i64>) {
    const NETS: &[(i64, &str, &str, &[&str])] = &[
        (8453, "Base", "base", &["aero-slipstream-base", "aero-volatile-base"]),
        (10, "Optimism", "optimism", &["aero-slipstream-optimism"]),
        (1, "Ethereum", "eth", &["aero-slipstream-ethereum"]),
        (42161, "Arbitrum", "arbitrum", &["aero-slipstream-arbitrum"]),
        (57073, "Ink", "ink", &["aero-slipstream-ink"]),
        (4663, "Robinhood Chain", "robinhood", &["aero-slipstream-robinhood"]),
    ];
    let (mut out, mut whole) = (Vec::new(), HashSet::new());
    for (chain_id, chain, g, dex_ids) in NETS {
        let mut rows = Vec::new();
        let mut all = true;
        for d in *dex_ids {
            for page in 1..=5 {
                let Some((batch, more)) = gecko_dex_page(http, g, d, page).await else { all = false; break };
                rows.extend(batch);
                if !more { break; }
            }
        }
        let listed: Vec<(Raw, String)> = rows.into_iter().filter(|(r, _)| r.tvl >= 10_000.0 && r.fee_pct.is_some()).collect();
        if listed.is_empty() { continue; }
        if all { whole.insert(*chain_id); }
        let calls: Vec<(String, Vec<u8>)> = listed.iter().flat_map(|(r, _)| [(r.id.clone(), sel("tickSpacing()")), (r.id.clone(), sel("fee()"))]).collect();
        let reads = if crate::swap::rpc_url(*chain_id).is_some() { crate::positions::mc(http, *chain_id, &calls).await } else { vec![None; calls.len()] };
        static PCT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*[\d.]+%\s*$").unwrap());
        let pct = &*PCT;
        for (i, (r, name)) in listed.iter().enumerate() {
            let spacing_ok = reads.get(2 * i).cloned().flatten();
            let fee_pct = spacing_ok.as_ref().and(reads.get(2 * i + 1).cloned().flatten()).map(|b| word_u(&b, 0) as f64 / 10_000.0).unwrap_or(r.fee_pct.unwrap_or(0.0));
            let fee = fee_pct / 100.0;
            let apy = if r.tvl > 0.0 { r.volume * fee * 365.0 / r.tvl * 100.0 } else { 0.0 };
            let syms: Vec<String> = pct.replace(name, "").split('/').map(|x| x.trim().to_string()).collect();
            let stable = syms.len() == 2 && stable_pair(&syms[0], &syms[1]);
            let mut o = json!({
                "id": r.id, "project": "aero", "dex": "Aero", "chain": chain, "chainId": chain_id, "pair": syms.join("-"),
                "feeTier": (fee_pct * 10_000.0).round(), "tvlUsd": r.tvl, "apy": apy, "apyBase": apy, "apyReward": 0, "yieldMode": "stake-or-fees",
                "underlyingTokens": r.tokens, "volume24hUsd": r.volume, "fees24hUsd": r.volume * fee, "stablecoin": stable, "ilRisk": if stable { "no" } else { "yes" },
                "externalUrl": format!("https://www.geckoterminal.com/{g}/pools/{}", r.id), "source": "dexscreener",
            });
            if let Some(t) = r.created { o["createdAt"] = json!(t); }
            // CLMM when tickSpacing() answers, AMM when it reverts, unknown when the read did not happen.
            if reads.len() > 2 * i { o["liquidityModel"] = json!(if spacing_ok.is_some() { "CLMM" } else { "AMM" }); }
            out.push(o);
        }
    }
    (out, whole)
}

/// Puts the fresh Aero rows in. An earlier Aero row only goes when its chain was read to the end: a list that broke off
/// (the source limits how often it is asked) says nothing about the pools after that point.
fn replace_aero(pools: &mut Vec<Value>, aero: Vec<Value>, whole: &HashSet<i64>) {
    let fresh: HashSet<(i64, String)> = aero.iter().filter_map(|p| Some((p["chainId"].as_i64()?, p["id"].as_str()?.to_lowercase()))).collect();
    pools.retain(|p| {
        let same = chain_of(p).zip(p["id"].as_str()).is_some_and(|(c, id)| fresh.contains(&(c, id.to_lowercase())));
        !same && (p["project"] != "aero" || !p["chainId"].as_i64().is_some_and(|c| whole.contains(&c)))
    });
    pools.extend(aero);
}

/// The name a chain has in the lists above, else the site's own.
fn list_chain(id: i64) -> String {
    let name = TOP_POOLS.iter().map(|(i, _, c, _)| (*i, *c)).chain(DISCOVERY_CHAINS.iter().map(|(i, _, c)| (*i, *c))).find(|(i, _)| *i == id).map(|(_, c)| c.to_string());
    name.unwrap_or_else(|| crate::portfolio::chain_label(id))
}

/// Metric's oracle priced pools on every chain its API lists and BTB knows, and how many pools were left out for a chain
/// BTB does not know, by Metric's own name of that chain.
pub async fn metric_pools(http: &reqwest::Client) -> anyhow::Result<(Vec<Value>, std::collections::BTreeMap<String, usize>)> {
    let mut rows: Vec<Value> = Vec::new();
    let mut offset = 0;
    loop {
        let v: Value = http.get(format!("https://api.metric.xyz/public/v1/evm/metadata?count=500&offset={offset}&sortBy=tvl&include24h=true")).timeout(Duration::from_secs(20)).send().await?.error_for_status()?.json().await?;
        let data = v["data"].as_array().cloned().unwrap_or_default();
        let n = data.len();
        rows.extend(data);
        if v["nextOffset"].is_null() || n < 500 { break; }
        offset += 500;
    }
    Ok(metric_rows(&rows))
}

fn metric_rows(rows: &[Value]) -> (Vec<Value>, std::collections::BTreeMap<String, usize>) {
    let mut unknown = std::collections::BTreeMap::new();
    let out = rows.iter().filter_map(|p| {
        let tvl = p["tvlFiat"].as_f64().unwrap_or(0.0);
        if tvl < 10_000.0 || p["pauseLevel"].as_f64().unwrap_or(0.0) > 0.0 || p["depositWhitelistingEnabled"].as_bool() == Some(true) || p["classificationSummary"]["tierQualification"].as_str() == Some("red") {
            return None;
        }
        // Any chain BTB can read, so one Metric adds later is listed without a change here.
        let named = p["chain"].as_str().unwrap_or("no name");
        let Some(chain_id) = crate::lite::rpc_chain_id(named).filter(|c| crate::rpcpool::has_chain(*c)) else {
            *unknown.entry(named.to_string()).or_insert(0) += 1;
            return None;
        };
        let chain = list_chain(chain_id);
        let apr = p["aprBps7d"].as_f64().unwrap_or(0.0) / 100.0;
        let (s0, s1) = (p["token0Symbol"].as_str()?, p["token1Symbol"].as_str()?);
        let stable = stable_pair(s0, s1);
        let addr = p["poolAddress"].as_str()?.to_lowercase();
        let mut o = json!({
            "id": addr, "project": "metric", "dex": "Metric", "chain": chain, "chainId": chain_id, "pair": format!("{s0}-{s1}"),
            "tvlUsd": tvl, "apy": apr, "apyBase": apr, "apyReward": 0, "liquidityModel": "DLMM", "poolMeta": "Oracle priced",
            "underlyingTokens": [p["token0"].as_str()?.to_lowercase(), p["token1"].as_str()?.to_lowercase()],
            "tokenLogos": [p["token0LogoUrl"].clone(), p["token1LogoUrl"].clone()], "dexLogo": "https://app.metric.xyz/favicon.svg",
            "stablecoin": stable, "ilRisk": if stable { "no" } else { "yes" },
            "externalUrl": format!("https://app.metric.xyz/pool/{chain_id}/{}", p["poolAddress"].as_str()?), "source": "metric",
        });
        if let Some(v) = p["analytics24h"]["volumeFiat"].as_f64() { o["volume24hUsd"] = json!(v); }
        if let Some(v) = p["analytics24h"]["feesFiat"].as_f64() { o["fees24hUsd"] = json!(v); }
        if let Some(t) = born(&p["createdTimestamp"]) { o["createdAt"] = json!(t); }
        Some(o)
    }).collect();
    (out, unknown)
}

// ---- carry-forward ----

/// The first list of a brand new server, before the first full build (which takes minutes): what the DEXes and the
/// per-chain lists answer at once, with the same checks. Only snapshot.rs reads it; the measuring jobs wait for the build.
static FIRST: Mutex<Option<(i64, Arc<Vec<Value>>)>> = Mutex::new(None);

/// The first list, until a full one is built.
pub fn first() -> Option<(i64, Arc<Vec<Value>>)> {
    FIRST.lock().unwrap().clone()
}

async fn first_list(http: &reqwest::Client) {
    let t0 = std::time::Instant::now();
    let mut notes = Map::new();
    let chains = futures::future::join_all(DISCOVERY_CHAINS.iter().map(|(id, network, chain)| discover_chain(http, *id, network, chain, 400)));
    let mut on_sui = Map::new();
    let (solana, robin, aero, metric, found, sui) = futures::join!(solana_pools(http, &mut notes), robinhood_pools(http), aero_pools(http), metric_pools(http), chains, crate::sui::cetus::pools(http, &mut on_sui, MIN_TVL, MIN_TURNOVER));
    let mut pools: Vec<Value> = robin.unwrap_or_default();
    pools.extend(found.into_iter().flatten().chain(solana).chain(sui));
    pools.retain(is_concentrated);
    pools.extend(aero.0.into_iter().chain(metric.unwrap_or_default().0));
    let mut seen = HashSet::new();
    let mut pools: Vec<Value> = pools.into_iter().rev().filter(|p| (0.0..MAX_TVL).contains(&f(p, "tvlUsd")) && seen.insert((p["chain"].as_str().unwrap_or("").to_string(), p["id"].as_str().unwrap_or("").to_lowercase()))).collect();
    stamp(&mut pools, chrono::Utc::now().timestamp());
    let mut pools = drop_unbacked(http, pools).await;
    pools.sort_by(|a, b| f(b, "volume24hUsd").total_cmp(&f(a, "volume24hUsd")));
    tracing::info!(pools = pools.len(), seconds = t0.elapsed().as_secs(), "first pool list of a new server");
    if !pools.is_empty() {
        *FIRST.lock().unwrap() = Some((chrono::Utc::now().timestamp(), Arc::new(pools)));
    }
}

// ---- stage 5: unbacked TVL check (src/lib/tvlCheck.ts) and measured range yields ----

fn wrapped_native(chain: i64) -> &'static str {
    match chain {
        4663 => "0x0bd7d308f8e1639fab988df18a8011f41eacad73",
        5042 => "0x8bceaa40b9acdfaedf85adf4ff01f5ad6517937f",
        8453 => "0x4200000000000000000000000000000000000006",
        56 => "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c",
        _ => "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2",
    }
}

/// DefiLlama coin prices for `chain:address` keys, 80 per call.
async fn llama_coins(http: &reqwest::Client, keys: &[String]) -> (HashMap<String, (f64, u32, f64)>, HashSet<String>) {
    let pages = futures::future::join_all(keys.chunks(80).map(|b| {
        let url = format!("https://coins.llama.fi/prices/current/{}", b.join(","));
        async move {
            for wait in [0, 3] {
                tokio::time::sleep(Duration::from_secs(wait)).await;
                let Ok(r) = http.get(&url).timeout(Duration::from_secs(20)).send().await else { continue };
                if let Ok(v) = r.json::<Value>().await && v["coins"].is_object() {
                    return Ok(v);
                }
            }
            Err(b)
        }
    }))
    .await;
    let (mut out, mut unread) = (HashMap::new(), HashSet::new());
    for v in pages {
        match v {
            Ok(v) => for (k, c) in v["coins"].as_object().into_iter().flatten() {
                out.insert(k.to_lowercase(), (c["price"].as_f64().unwrap_or(0.0), c["decimals"].as_u64().unwrap_or(18) as u32, c["confidence"].as_f64().unwrap_or(0.0)));
            },
            Err(b) => unread.extend(b.iter().map(|k| k.to_lowercase())),
        }
    }
    (out, unread)
}

/// The pools of the last list that passed the backing check, with their size then.
fn passed_before() -> HashMap<String, f64> {
    rows_or_saved().iter().flat_map(|l| l.iter()).filter(|p| p["tvlChecked"] == true).filter_map(|p| Some((p["id"].as_str()?.to_lowercase(), f(p, "tvlUsd")))).collect()
}

/// Whether a pool that cannot be checked now stays: only one that passed before and did not jump in size since.
fn trusted(p: &Value, passed: &HashMap<String, f64>) -> bool {
    p["id"].as_str().and_then(|id| passed.get(&id.to_lowercase())).is_some_and(|was| f(p, "tvlUsd") <= 5.0 * was)
}

pub(crate) fn u256_f(b: &[u8], i: usize) -> f64 {
    b.get(i * 32..i * 32 + 32).map(|w| w.iter().fold(0f64, |a, x| a * 256.0 + *x as f64)).unwrap_or(0.0)
}
pub(crate) fn word_addr(b: &[u8], i: usize) -> String {
    b.get(i * 32 + 12..i * 32 + 32).map(|x| format!("0x{}", x.iter().map(|y| format!("{y:02x}")).collect::<String>())).unwrap_or_default()
}

/// Drops pools of $250k+ whose TVL is a token priced only from its own pool: both tokens unpriced by DefiLlama, or the
/// one priced side holds under a quarter of the claimed TVL. Rows checked once carry tvlChecked and are skipped later.
pub async fn drop_unbacked(http: &reqwest::Client, pools: Vec<Value>) -> Vec<Value> {
    const ZERO: &str = "0x0000000000000000000000000000000000000000";
    let slug = |p: &Value| p["chainId"].as_i64().and_then(crate::portfolio::llama_chain);
    let toks = |p: &Value| -> Vec<String> { p["underlyingTokens"].as_array().map(|a| a.iter().take(2).filter_map(|x| x.as_str().map(str::to_lowercase)).collect()).unwrap_or_default() };
    let due: Vec<usize> = pools.iter().enumerate().filter(|(_, p)| p["tvlChecked"] != true && f(p, "tvlUsd") >= 250_000.0 && slug(p).is_some() && { let t = toks(p); t.len() == 2 && t.iter().all(|a| is_addr(a)) }).map(|(i, _)| i).collect();
    if due.is_empty() {
        return pools;
    }
    let keys: Vec<String> = due.iter().flat_map(|i| { let p = &pools[*i]; let s = slug(p).unwrap(); toks(p).into_iter().map(move |t| format!("{s}:{t}")) }).collect::<HashSet<_>>().into_iter().collect();
    let (prices, unread) = llama_coins(http, &keys).await;
    let passed = passed_before();
    let priced = |p: &Value, t: &str| prices.get(&format!("{}:{t}", slug(p).unwrap())).copied().filter(|c| c.0 > 0.0 && c.2 >= 0.8);
    let mut drop: HashSet<usize> = HashSet::new();
    let mut one_sided: HashMap<i64, Vec<(usize, String, (f64, u32, f64))>> = HashMap::new();
    let mut unsure: HashSet<usize> = HashSet::new();
    for &i in &due {
        let p = &pools[i];
        let t = toks(p);
        // No answer about a price is not the same as no price: an outage must not empty the list.
        if t.iter().any(|t| unread.contains(&format!("{}:{t}", slug(p).unwrap()))) {
            if trusted(p, &passed) { unsure.insert(i); } else { drop.insert(i); }
            continue;
        }
        match (priced(p, &t[0]), priced(p, &t[1])) {
            (Some(_), Some(_)) => {}
            (None, None) => { drop.insert(i); }
            (a, b) => one_sided.entry(p["chainId"].as_i64().unwrap()).or_default().push((i, if a.is_some() { t[0].clone() } else { t[1].clone() }, a.or(b).unwrap())),
        }
    }
    for (chain, list) in one_sided {
        let v4 = V4S_TVL.iter().find(|v| v.0 == chain);
        let mut calls: Vec<(String, Vec<u8>)> = Vec::new();
        for (i, token, _) in &list {
            let id = pools[*i]["id"].as_str().unwrap_or("");
            if is_addr(id) {
                let mut d = sel("balanceOf(address)");
                d.extend([0u8; 12]);
                d.extend(hexb(id));
                calls.push((token.clone(), d));
            } else if let (Some(v), true) = (v4, is_id64(id)) {
                let mut k = sel("poolKeys(bytes25)");
                let mut w = hexb(&id[..52]);
                w.resize(32, 0);
                k.extend(w);
                let mut s0 = sel("getSlot0(bytes32)");
                s0.extend(hexb(id));
                let mut l = sel("getLiquidity(bytes32)");
                l.extend(hexb(id));
                calls.extend([(v.1.to_string(), k), (v.2.to_string(), s0), (v.2.to_string(), l)]);
            }
        }
        let res = if calls.is_empty() || crate::swap::rpc_url(chain).is_none() { vec![] } else { crate::positions::mc(http, chain, &calls).await };
        let mut j = 0;
        for (i, token, coin) in &list {
            let p = &pools[*i];
            let tvl = f(p, "tvlUsd");
            let id = p["id"].as_str().unwrap_or("");
            let mut raw: Option<f64> = None;
            if res.is_empty() {
                // Nothing measured: only very large claims are dropped.
            } else if is_addr(id) {
                raw = res[j].as_ref().map(|b| u256_f(b, 0));
                j += 1;
            } else if v4.is_some() && is_id64(id) {
                let (k, s, l) = (res[j].clone(), res[j + 1].clone(), res[j + 2].clone());
                j += 3;
                if let (Some(s), Some(l)) = (s, l) {
                    let sqrt = u256_f(&s, 0) / 2f64.powi(96);
                    let liq = u256_f(&l, 0);
                    let reserve = |side: u8| if side == 0 { liq / sqrt } else { liq * sqrt };
                    let (c0, c1) = k.map(|k| (word_addr(&k, 0), word_addr(&k, 1))).unwrap_or((ZERO.into(), ZERO.into()));
                    let known = c0 != ZERO || c1 != ZERO;
                    if sqrt > 0.0 && known {
                        let side = if c0 == *token || (c0 == ZERO && c1 != *token) { Some(0) } else if c1 == *token || c1 == ZERO { Some(1) } else { None };
                        raw = side.map(reserve);
                    } else if sqrt > 0.0 {
                        let mut t = toks(p);
                        t.sort();
                        let mut sides = vec![if *token == t[0] { 0 } else { 1 }];
                        if token == wrapped_native(chain) { sides.push(0); }
                        raw = sides.into_iter().map(reserve).filter(|r| r / 10f64.powi(coin.1 as i32) * coin.0 <= tvl * 20.0).reduce(f64::max);
                    }
                }
            }
            match raw {
                None if trusted(p, &passed) => { unsure.insert(*i); }
                None => { if tvl > 5_000_000.0 { drop.insert(*i); } }
                Some(r) => {
                    let backed = r / 10f64.powi(coin.1 as i32) * coin.0;
                    if 2.0 * backed < tvl * 0.25 || (!is_addr(id) && tvl > 5_000_000.0) { drop.insert(*i); }
                }
            }
        }
    }
    // What could not be checked is looked at again next time.
    let due: HashSet<usize> = due.into_iter().filter(|i| !unsure.contains(i)).collect();
    pools.into_iter().enumerate().filter(|(i, _)| !drop.contains(i)).map(|(i, mut p)| { if due.contains(&i) { p["tvlChecked"] = json!(true); } p }).collect()
}

/// (chain, PositionManager, StateView) for the V4 reserve reads above.
const V4S_TVL: &[(i64, &str, &str)] = &[
    (1, "0xbD216513d74C8cf14cf4747E6AaA6420FF64ee9e", "0x7fFE42C4a5DEeA5b0feC41C94C136Cf115597227"),
    (56, "0x7A4a5c919aE2541AeD11041A1AEeE68f1287f95b", "0xd13Dd3D6E93f276FAfc9Db9E6BB47C1180aeE0c4"),
    (130, "0x4529A01c7A0410167c5740C487A8DE60232617bf", "0x86e8631A016F9068C3f085fAF484Ee3F5fDee8f2"),
    (4663, "0x58daec3116aae6d93017baaea7749052e8a04fa7", "0xf3334192d15450cdd385c8b70e03f9a6bd9e673b"),
    (5042, "0x6049c9a0e26405C0985f9E3685C87d0aE917f82B", "0xF3334192D15450CdD385c8B70e03f9A6bD9E673b"),
    (8453, "0x7C5f5A4bBd8fD63184577525326123B519429bDc", "0xA3c0c9b65baD0b08107Aa264b0f3dB444b867A71"),
];

/// Measured ±5% range APRs and each pool's LP fee share (rangeyield.rs), as convex/discoverStore.ts applyRangeYields
/// puts them on rows: aprRange and rangeYield, and gross fee figures lowered to the share LPs keep.
fn apply_range_yields(pools: &mut [Value]) {
    let (yields, shares) = crate::rangeyield::results();
    let solana = crate::rangeyield::sol::results();
    let real = crate::realapr::results();
    for p in pools.iter_mut() {
        // Solana pools: keyed by their exact (case sensitive) address, no LP cut.
        if p["chain"] == "Solana" {
            let y = p["id"].as_str().and_then(|id| solana.get(id)).copied();
            match y {
                Some(y) => {
                    p["aprRange"] = json!(y[0]);
                    let mut ry = json!({ "days": y[2], "netPct": y[1] });
                    if y[4] == 1.0 { ry["scaled"] = json!(true); }
                    p["rangeYield"] = ry;
                }
                None => {
                    if let Some(o) = p.as_object_mut() { o.remove("rangeYield"); o.remove("aprRange"); }
                }
            }
            continue;
        }
        let (Some(c), Some(id)) = (chain_of(p), p["id"].as_str().map(str::to_lowercase)) else { continue };
        // Fixed ranges over 30 days (src/realapr.rs).
        match real.get(&c).and_then(|m| m.get(&id)) {
            Some(m) => p["measured"] = m.clone(),
            None => {
                if let Some(o) = p.as_object_mut() { o.remove("measured"); }
            }
        }
        match yields.get(&c).and_then(|m| m.get(&id)) {
            Some(y) => {
                p["aprRange"] = json!(y[0]);
                let mut ry = json!({ "days": y[2], "netPct": y[1] });
                if y[3] >= 0.0 { ry["inRangePct"] = json!(y[3]); }
                if y[4] == 1.0 { ry["scaled"] = json!(true); }
                p["rangeYield"] = ry;
            }
            None => {
                if let Some(o) = p.as_object_mut() { o.remove("rangeYield"); o.remove("aprRange"); }
            }
        }
        let Some(share) = shares.get(&c).and_then(|m| m.get(&id)).copied() else { continue };
        if p["lpCutPct"].is_null() { keep_lp_share(p, share); }
    }
}

/// Fee figures made from volume times the fee tier, lowered to the part LPs keep. The protocol's part (the fee switch
/// on Uniswap V3 and Pancake, the fee on unstaked liquidity on Slipstream) never reaches them. On Uniswap V4 the fee
/// tier is already the LPs' own fee and the protocol's comes on top, so the share there is 1.
fn keep_lp_share(p: &mut Value, share: f64) {
    if !(0.0..=1.0).contains(&share) { return; }
    p["lpCutPct"] = json!(((1.0 - share) * 1000.0).round() / 10.0);
    if share == 1.0 { return; }
    let base = f(p, "apyBase");
    p["apyBase"] = json!(base * share);
    // With rewards the total is fees plus rewards: only the fee part shrinks.
    p["apy"] = json!(if f(p, "apyReward") > 0.0 { f(p, "apy") - base * (1.0 - share) } else { f(p, "apy") * share });
    if let Some(x) = p["fees24hUsd"].as_f64() { p["fees24hUsd"] = json!(x * share); }
    if p["rangeYield"].is_null() && let Some(a) = p["aprRange"].as_f64() { p["aprRange"] = json!(a * share); }
}

// ---- stage 6: DEX and chain logos, token logos, Merkl rewards ----

fn norm(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

/// DefiLlama's DEX logos, shortest name per normalised key (src/lib/pools.ts fetchDexLogos), then applyLogos.
async fn apply_dex_logos(http: &reqwest::Client, pools: &mut [Value]) {
    static DEX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)dex").unwrap());
    let dex = &*DEX;
    let mut rows: Vec<(String, String)> = crate::bigjson::fetch(http.get("https://api.llama.fi/protocols").timeout(Duration::from_secs(30)), None, |p| {
        let (n, l) = (p["name"].as_str()?, p["logo"].as_str()?);
        dex.is_match(p["category"].as_str().unwrap_or("")).then(|| (n.to_string(), l.to_string()))
    }).await.unwrap_or_default();
    rows.sort_by_key(|(n, _)| n.len());
    let mut logos: Vec<(String, String)> = Vec::new();
    let mut seen = HashSet::new();
    for (n, l) in rows {
        let k = norm(&n);
        if seen.insert(k.clone()) { logos.push((k, l)); }
    }
    let mut cache: HashMap<String, Option<String>> = HashMap::new();
    for p in pools.iter_mut() {
        let brand = norm(p["dex"].as_str().unwrap_or(""));
        let hit = cache.entry(brand.clone()).or_insert_with(|| {
            logos.iter().find(|(k, _)| *k == brand).or_else(|| logos.iter().find(|(k, _)| k.starts_with(&brand))).map(|(_, l)| l.clone())
        }).clone();
        if !logos.is_empty() {
            match hit { Some(l) => { p["dexLogo"] = json!(l); } None => { if let Some(m) = p.as_object_mut() { if m.get("project").and_then(|x| x.as_str()) != Some("metric") { m.remove("dexLogo"); } } } }
        }
        let chain = norm(p["chain"].as_str().unwrap_or(""));
        p["chainLogo"] = json!(format!("https://icons.llamao.fi/icons/chains/rsz_{chain}?w=48&h=48"));
    }
}

/// Token logo cache: "chain:address" to a URL, or None with the time GeckoTerminal said it has none (asked again after a week).
fn logo_cache() -> &'static Mutex<HashMap<String, (Option<String>, i64)>> {
    static C: OnceLock<Mutex<HashMap<String, (Option<String>, i64)>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The cached logo entry of a token: the URL (or None for "none found") and when it was looked up.
pub fn logo_lookup(chain: i64, addr: &str) -> Option<(Option<String>, i64)> {
    let mut c = logo_cache().lock().unwrap();
    if c.is_empty() && let Some(saved) = crate::persist::load::<HashMap<String, (Option<String>, i64)>>("logos") {
        *c = saved;
    }
    c.get(&format!("{chain}:{}", addr.to_lowercase())).cloned()
}

pub fn logo_store(chain: i64, addr: &str, logo: Option<String>, at: i64) {
    let mut c = logo_cache().lock().unwrap();
    let k = format!("{chain}:{}", addr.to_lowercase());
    if logo.is_none() && matches!(c.get(&k), Some((Some(_), _))) {
        return;
    }
    c.insert(k, (logo, at));
}

/// Saves the logo cache to disk.
pub fn logo_save() {
    let c = logo_cache().lock().unwrap().clone();
    crate::persist::save("logos", &c);
}

fn chain_of(p: &Value) -> Option<i64> {
    p["chainId"].as_i64().or_else(|| p["chainId"].as_f64().map(|x| x as i64)).or_else(|| DISCOVERY_CHAINS.iter().find(|c| Some(c.2) == p["chain"].as_str()).map(|c| c.0))
}

/// Both token logos on every row: from the cache, the rest from GeckoTerminal, 30 per
/// call, inside a 7 minute budget.
async fn apply_token_logos(http: &reqwest::Client, pools: &mut [Value]) {
    let now = chrono::Utc::now().timestamp();
    {
        let mut c = logo_cache().lock().unwrap();
        if c.is_empty() && let Some(saved) = crate::persist::load::<HashMap<String, (Option<String>, i64)>>("logos") {
            *c = saved;
        }
    }
    let mut missing: HashMap<&'static str, Vec<(i64, String)>> = HashMap::new();
    {
        let c = logo_cache().lock().unwrap();
        let mut seen = HashSet::new();
        for p in pools.iter() {
            let Some(cid) = chain_of(p) else { continue };
            let Some(net) = gecko_network(cid) else { continue };
            for t in p["underlyingTokens"].as_array().into_iter().flatten().filter_map(|x| x.as_str()) {
                let a = t.to_lowercase();
                if !is_addr(&a) { continue; }
                let k = format!("{cid}:{a}");
                let fresh = match c.get(&k) { Some((Some(_), _)) => true, Some((None, at)) => now - at < 7 * 86_400, None => false };
                if !fresh && seen.insert(k) { missing.entry(net).or_default().push((cid, a)); }
            }
        }
    }
    let deadline = std::time::Instant::now() + Duration::from_mins(7);
    'nets: for (net, addrs) in missing {
        for batch in addrs.chunks(30) {
            if std::time::Instant::now() > deadline { break 'nets; }
            let list: Vec<&str> = batch.iter().map(|(_, a)| a.as_str()).collect();
            let Some(v) = gecko(http, &format!("networks/{net}/tokens/multi/{}", list.join(","))).await else { continue };
            let mut got: HashMap<String, String> = HashMap::new();
            for t in v["data"].as_array().into_iter().flatten() {
                if let (Some(a), Some(u)) = (t["attributes"]["address"].as_str(), t["attributes"]["image_url"].as_str()) {
                    if !u.to_lowercase().contains("missing") { got.insert(a.to_lowercase(), u.to_string()); }
                }
            }
            let mut c = logo_cache().lock().unwrap();
            for (cid, a) in batch {
                if let Some(u) = got.get(a) {
                    c.insert(format!("{cid}:{a}"), (Some(u.clone()), now));
                }
            }
        }
    }
    // What GeckoTerminal did not know (or does not cover): DEX Screener, up to 40 calls a sync; the rest fills in over the next syncs.
    {
        let mut by: HashMap<i64, Vec<String>> = HashMap::new();
        {
            let c = logo_cache().lock().unwrap();
            let mut seen = HashSet::new();
            for p in pools.iter() {
                let Some(cid) = chain_of(p) else { continue };
                for t in p["underlyingTokens"].as_array().into_iter().flatten().filter_map(|x| x.as_str()) {
                    let a = t.to_lowercase();
                    let k = format!("{cid}:{a}");
                    let fresh = match c.get(&k) { Some((Some(_), _)) => true, Some((None, at)) => now - at < 7 * 86_400, None => false };
                    if is_addr(&a) && !fresh && seen.insert((cid, a.clone())) { by.entry(cid).or_default().push(a); }
                }
            }
        }
        let mut budget = 1200usize;
        for (cid, mut addrs) in by {
            addrs.truncate(budget);
            budget = budget.saturating_sub(addrs.len());
            let _ = crate::logos::token_logos(http, cid, &addrs).await;
            if budget == 0 { break; }
        }
    }
    for p in pools.iter_mut() {
        let Some(cid) = chain_of(p) else { continue };
        let logos: Vec<Value> = p["underlyingTokens"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| t.as_str().and_then(|a| crate::tokens::logo(cid, a)).map(Value::from).unwrap_or(Value::Null))
            .collect();
        if logos.iter().any(|l| !l.is_null()) { p["tokenLogos"] = json!(logos); }
    }
}

/// Merkl reward APRs by pool address or V4 id (src/lib/merkl.ts fetchMerklPoolRewards), summed per pool.
async fn apply_merkl(http: &reqwest::Client, pools: &mut [Value]) -> usize {
    const CHAINS: &[i64] = &[1, 8453, 56, 4663, 5042, 42161, 10];
    let wanted: HashSet<i64> = pools.iter().filter_map(chain_of).filter(|c| CHAINS.contains(c)).collect();
    let mut by: HashMap<(i64, String), (f64, f64, Vec<String>, Option<i64>)> = HashMap::new();
    for c in wanted {
        for page in 0..5 {
            let Ok(r) = http.get(format!("https://api.merkl.xyz/v4/opportunities?chainId={c}&action=POOL&status=LIVE&items=100&page={page}")).timeout(Duration::from_secs(15)).send().await else { break };
            let Ok(rows) = r.json::<Vec<Value>>().await else { break };
            for o in &rows {
                let apr = o["apr"].as_f64().unwrap_or(0.0);
                let Some(id) = o["identifier"].as_str() else { continue };
                if !(apr > 0.0) { continue; }
                let e = by.entry((c, id.to_lowercase())).or_insert((0.0, 0.0, vec![], None));
                e.0 += apr;
                e.1 += o["dailyRewards"].as_f64().unwrap_or(0.0);
                for b in o["rewardsRecord"]["breakdowns"].as_array().into_iter().flatten() {
                    if let Some(sym) = b["token"]["symbol"].as_str() { if !e.2.iter().any(|x| x == sym) { e.2.push(sym.to_string()); } }
                }
                if let Some(end) = o["latestCampaignEnd"].as_i64() { e.3 = Some(end * 1000); }
            }
            if rows.len() < 100 { break; }
        }
    }
    let mut hits = 0;
    for p in pools.iter_mut() {
        let m = chain_of(p).and_then(|c| by.get(&(c, p["id"].as_str().unwrap_or("").to_lowercase())));
        match m {
            Some((apr, daily, syms, end)) => {
                let mut v = json!({ "apr": apr, "rewardSymbols": syms, "dailyRewardsUsd": daily });
                if let Some(e) = end { v["endsAt"] = json!(e); }
                p["merkl"] = v;
                hits += 1;
            }
            None => { if let Some(o) = p.as_object_mut() { o.remove("merkl"); } }
        }
    }
    hits
}

// ---- merge, as getEarnPools does ----

fn shape_key(p: &Value) -> String {
    let mut parts: Vec<String> = p["pair"].as_str().unwrap_or("").split('-').map(|s| s.trim().to_uppercase()).collect();
    parts.sort();
    format!("{}|{}|{}|{}", normalize_chain(p["chain"].as_str().unwrap_or("")).to_lowercase(), parts.join("-"), p["dex"].as_str().unwrap_or("").to_lowercase(), p["feeTier"].as_f64().map(|x| x.to_string()).unwrap_or_else(|| "?".into()))
}

fn is_concentrated(p: &Value) -> bool {
    pool_of(p).is_some_and(|x| concentrated(&x))
}

/// Builds the pool list from the stages ported so far, in the order convex/discoverRefresh.ts runs them: the base
/// list (top pools per chain, Robinhood, per-chain discovery), carried-forward pools, then extra DEXes per chain, Aero, Metric.
pub async fn build(http: &reqwest::Client) -> (Vec<Value>, Value) {
    let mut notes = Map::new();
    // The last list built here, kept on disk. Without one nothing is served yet, so a quick first list comes before.
    let prev = rows_or_saved().unwrap_or_default();
    if prev.is_empty() && first().is_none() {
        first_list(http).await;
    }
    let (top, robin) = futures::join!(top_pools(http, &mut notes), robinhood_pools(http));
    let mut born_at = HashMap::new();
    births(&prev, &mut born_at);
    births(&top, &mut born_at);
    let mut pools: Vec<Value> = Vec::new();
    match robin {
        Ok(r) => { notes.insert("robinhood".into(), json!(r.len())); pools.extend(r); }
        Err(e) => { notes.insert("robinhood".into(), json!(format!("failed: {e}"))); }
    }
    pools.extend(top);
    for (chain_id, network, chain) in DISCOVERY_CHAINS {
        let found = discover_chain(http, *chain_id, network, chain, 400).await;
        notes.insert(format!("discovery {chain}"), json!(found.len()));
        if found.is_empty() {
            continue;
        }
        // Discovery rows are authoritative: they replace the same pool from another source, by id or by shape.
        let ids: HashSet<String> = found.iter().filter_map(|p| p["id"].as_str().map(str::to_lowercase)).collect();
        let shapes: HashSet<String> = found.iter().map(shape_key).collect();
        pools.retain(|p| !ids.contains(&p["id"].as_str().unwrap_or("").to_lowercase()) && !shapes.contains(&shape_key(p)));
        pools.extend(found);
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    let solana = solana_pools(http, &mut notes).await;
    let solana_ok = !solana.is_empty();
    let fresh_sol: HashSet<String> = solana.iter().filter_map(|p| p["id"].as_str().map(String::from)).collect();
    pools.retain(|p| !fresh_sol.contains(p["id"].as_str().unwrap_or("")));
    pools.extend(solana);
    // Sui: the pools read now replace the same ones; the rest is carried like every other pool.
    let sui = crate::sui::cetus::pools(http, &mut notes, MIN_TVL, MIN_TURNOVER).await;
    let fresh_sui: HashSet<String> = sui.iter().filter_map(|p| p["id"].as_str().map(String::from)).collect();
    pools.retain(|p| !fresh_sui.contains(p["id"].as_str().unwrap_or("")));
    pools.extend(sui);
    // Tokenized stock pools from the token registry (src/assets.rs): every pool of every stock token, not only the
    // top-100 lists, with a lighter floor since stock pools trade little. Later passes (Aero, Metric) replace a row
    // for the same pool.
    let brands = crate::assets::brands();
    let mut stock_n = 0;
    for chain_id in [8453, 4663, 1, 56, 42161, 43114, 999, 5000, 57073] {
        let raw = crate::assets::list_rows(chain_id);
        if raw.is_empty() {
            continue;
        }
        let rows = finish_rows_with(http, chain_id, &crate::portfolio::chain_label(chain_id), raw, &brands, (crate::assets::LIST_TVL, 0.0, 0.0)).await;
        let ids: HashSet<String> = rows.iter().filter_map(|p| p["id"].as_str().map(str::to_lowercase)).collect();
        pools.retain(|p| !ids.contains(&p["id"].as_str().unwrap_or("").to_lowercase()));
        stock_n += rows.len();
        pools.extend(rows);
    }
    notes.insert("stockPools".into(), json!(stock_n));
    pools.retain(is_concentrated);

    // Carry forward concentrated, Aero and Metric pools the base list no longer ranks.
    let base: HashSet<String> = pools.iter().filter_map(|p| p["id"].as_str().map(str::to_lowercase)).collect();
    // Rows of the old DefiLlama stage (no pool address) go: the same pools come under their address now.
    let carried: Vec<Value> = prev.iter().filter(|p| p["source"] != "defillama" && (is_concentrated(p) || p["project"] == "aero" || p["project"] == "metric") && !base.contains(&p["id"].as_str().unwrap_or("").to_lowercase())).cloned().collect();
    drop(prev);
    notes.insert("carried".into(), json!(carried.len()));
    let now = chrono::Utc::now().timestamp();
    stamp(&mut pools, now);
    let carried = refresh_carried(http, carried, now, &mut notes).await;
    pools.extend(carried);
    // With the DEXes' own Solana pools in hand, any Solana row without a pool address goes.
    if solana_ok {
        pools.retain(|p| p["chain"] != "Solana" || is_b58(p["id"].as_str().unwrap_or("")));
    }

    // Aero: replaces the previous Aero rows on every chain read to the end.
    let (mut aero, whole) = aero_pools(http).await;
    stamp(&mut aero, now);
    notes.insert("aero".into(), json!(aero.len()));
    if !aero.is_empty() {
        replace_aero(&mut pools, aero, &whole);
    }
    // Metric: replaces all Metric rows.
    match metric_pools(http).await {
        Ok((mut m, unknown)) if !m.is_empty() => {
            stamp(&mut m, now);
            notes.insert("metric".into(), json!(m.len()));
            if !unknown.is_empty() { notes.insert("metricChainsNotKnown".into(), json!(unknown)); }
            let fresh: HashSet<String> = m.iter().filter_map(|p| p["id"].as_str().map(str::to_lowercase)).collect();
            pools.retain(|p| p["project"] != "metric" && !fresh.contains(&p["id"].as_str().unwrap_or("").to_lowercase()));
            pools.extend(m);
        }
        Ok(_) => { notes.insert("metric".into(), json!(0)); }
        Err(e) => { notes.insert("metric".into(), json!(format!("failed: {e}"))); }
    }
    with_births(&mut pools, &born_at);
    let mut pools = finalize(http, pools, &mut notes).await;
    // Extra DEXes per chain: slow (GeckoTerminal, one call every 2.5 s) and they rarely change, so once a day. In
    // between, the pools they found are carried and refreshed like any other. The list built so far is served first.
    let last = crate::persist::load::<i64>("extras_at").unwrap_or(0);
    if now - last >= EXTRAS_EVERY_SECS {
        publish(&pools, &notes);
        for (chain_id, network, chain) in DISCOVERY_CHAINS {
            let existing: Vec<Value> = pools.iter().filter(|p| p["chain"].as_str() == Some(chain)).cloned().collect();
            let mut extras: Vec<Value> = chain_extras(http, *chain_id, network, chain, &existing).await.into_iter().filter(is_concentrated).collect();
            stamp(&mut extras, chrono::Utc::now().timestamp());
            notes.insert(format!("extras {chain}"), json!(extras.len()));
            let fresh: HashSet<String> = extras.iter().filter_map(|p| p["id"].as_str().map(str::to_lowercase)).collect();
            pools.retain(|p| !fresh.contains(&p["id"].as_str().unwrap_or("").to_lowercase()));
            pools.extend(extras);
        }
        crate::persist::save("extras_at", &now);
        pools = finalize(http, pools, &mut notes).await;
    } else {
        notes.insert("extras".into(), json!(format!("skipped: they run once a day, next in {} h", (EXTRAS_EVERY_SECS - (now - last)) / 3600)));
    }
    (pools, Value::Object(notes))
}

/// The last steps of a build: one row per pool, unbacked pools dropped, range yields, logos, Merkl, sorted, and saved.
async fn finalize(http: &reqwest::Client, pools: Vec<Value>, notes: &mut Map<String, Value>) -> Vec<Value> {
    // One row per pool: a later pass is fresher, so the last row for a (chain, id) wins.
    let mut seen = HashSet::new();
    let n0 = pools.len();
    let mut pools: Vec<Value> = pools.into_iter().rev().filter(|p| seen.insert((p["chain"].as_str().unwrap_or("").to_string(), p["id"].as_str().unwrap_or("").to_lowercase()))).collect();
    pools.reverse();
    notes.insert("duplicatesRemoved".into(), json!(n0 - pools.len()));
    let before = pools.len();
    // No pool is this big: a broken price made one Ethereum pool read as 4.7e31 dollars.
    pools.retain(|p| (0.0..MAX_TVL).contains(&f(p, "tvlUsd")));
    let mut pools = drop_unbacked(http, pools).await;
    notes.insert("droppedUnbacked".into(), json!(before - pools.len()));
    // Pools listed since the last daily measurement have no known LP share yet: read it now.
    notes.insert("lpSharesRead".into(), json!(crate::rangeyield::fill_shares(http, &pools).await));
    apply_range_yields(&mut pools);
    apply_dex_logos(http, &mut pools).await;
    apply_token_logos(http, &mut pools).await;
    let merkl = apply_merkl(http, &mut pools).await;
    notes.insert("merkl".into(), json!(merkl));
    pools.sort_by(|a, b| f(b, "volume24hUsd").total_cmp(&f(a, "volume24hUsd")).then(f(b, "tvlUsd").total_cmp(&f(a, "tvlUsd"))));
    crate::persist::save("pools", &pools);
    let logos: HashMap<String, (Option<String>, i64)> = logo_cache().lock().unwrap().clone();
    crate::persist::save("logos", &logos);
    pools
}

/// Serve a build before it is finished (the slow daily steps come after).
fn publish(pools: &[Value], notes: &Map<String, Value>) {
    *shadow().lock().unwrap() = Some((chrono::Utc::now().timestamp(), Arc::new(pools.to_vec()), Value::Object(notes.clone())));
}

const EXTRAS_EVERY_SECS: i64 = 24 * 3600;
/// A pool no source has confirmed for this long is dropped.
const STALE_AFTER_SECS: i64 = 3 * 24 * 3600;
/// Below this TVL a refreshed pool is treated as dead and dropped.
const DEAD_TVL: f64 = 10_000.0;

/// Marks rows as confirmed by a live source now: `statsAt` is when their TVL, volume and APR were last read.
fn stamp(rows: &mut [Value], now: i64) {
    for p in rows.iter_mut() {
        if let Some(o) = p.as_object_mut() {
            o.insert("statsAt".into(), json!(now));
            o.remove("missingSince");
        }
    }
}

/// Fee figures of a row from fresh TVL and volume. These start as whole fees, so the protocol's part comes off again:
/// by the pool's share as last read, else by the one the row carried.
fn fees_from_volume(p: &mut Value, tvl: f64, volume: f64, share: Option<f64>) {
    let Some(fee) = p["feeTier"].as_f64().filter(|f| *f > 0.0) else { return };
    let share = share.or(p["lpCutPct"].as_f64().map(|c| 1.0 - c / 100.0));
    let fees = volume * fee / 1_000_000.0;
    let base = fees * 365.0 / tvl * 100.0;
    let reward = p["apyReward"].as_f64().unwrap_or(0.0);
    p["fees24hUsd"] = json!(fees);
    p["apyBase"] = json!(base);
    p["apy"] = json!(base + reward);
    if let Some(o) = p.as_object_mut() { o.remove("lpCutPct"); }
    if let Some(s) = share { keep_lp_share(p, s); }
}

/// Carried pools (ones this round's sources did not list) get their TVL, volume and fee APR read again from
/// GeckoTerminal, 30 pools a call. A pool that cannot be read keeps its last numbers and its old `statsAt`, and is
/// dropped once no source has confirmed it for STALE_AFTER_SECS; a refreshed pool under DEAD_TVL is dropped.
async fn refresh_carried(http: &reqwest::Client, mut rows: Vec<Value>, now: i64, notes: &mut Map<String, Value>) -> Vec<Value> {
    let mut by_net: HashMap<&'static str, Vec<usize>> = HashMap::new();
    for (i, p) in rows.iter().enumerate() {
        let id = p["id"].as_str().unwrap_or("");
        if p["chain"] == "Solana" {
            if is_b58(id) {
                by_net.entry("solana").or_default().push(i);
            }
            continue;
        }
        if !(is_addr(id) || is_id64(id)) {
            continue;
        }
        if let Some(net) = chain_of(p).and_then(gecko_network) {
            by_net.entry(net).or_default().push(i);
        }
    }
    // GeckoTerminal's free tier throttles hard, so one build may not reach every pool: the least recently confirmed
    // go first (never-confirmed rows before all), in batches of 30 from one network, and later builds take the rest.
    let age = |p: &Value| p["statsAt"].as_i64().unwrap_or(i64::MIN);
    let mut order: Vec<(&'static str, usize)> = by_net.iter().flat_map(|(n, idx)| idx.iter().map(move |i| (*n, *i))).collect();
    order.sort_by_key(|(_, i)| age(&rows[*i]));
    let mut batches: Vec<(&'static str, Vec<usize>)> = Vec::new();
    let mut open: HashMap<&'static str, usize> = HashMap::new();
    for (net, i) in order {
        match open.get(net) {
            Some(&b) if batches[b].1.len() < 30 => batches[b].1.push(i),
            _ => {
                open.insert(net, batches.len());
                batches.push((net, vec![i]));
            }
        }
    }
    let deadline = std::time::Instant::now() + Duration::from_mins(15);
    let (_, shares) = crate::rangeyield::results();
    let (mut refreshed, mut dead) = (0usize, HashSet::new());
    let num = |x: &Value| x.as_str().and_then(|s| s.parse::<f64>().ok()).or(x.as_f64());
    {
        for (net, chunk) in &batches {
            let (net, chunk) = (*net, chunk.as_slice());
            if std::time::Instant::now() > deadline {
                notes.insert("carriedRefreshStopped".into(), json!("time budget reached; the rest go first next build"));
                break;
            }
            // Solana addresses are case sensitive: sent as they are, matched lowercased.
            let ids: Vec<String> = chunk.iter().map(|i| rows[*i]["id"].as_str().unwrap_or("").to_string()).collect();
            let Some(v) = gecko(http, &format!("networks/{net}/pools/multi/{}", ids.join(","))).await else { continue };
            let got: HashMap<String, &Value> = v["data"].as_array().into_iter().flatten().filter_map(|r| Some((r["attributes"]["address"].as_str()?.to_lowercase(), &r["attributes"]))).collect();
            for &i in chunk {
                let id = rows[i]["id"].as_str().unwrap_or("").to_lowercase();
                let Some(a) = got.get(&id) else { continue };
                let (Some(tvl), Some(vol)) = (num(&a["reserve_in_usd"]), num(&a["volume_usd"]["h24"])) else { continue };
                // GeckoTerminal reports some V4 pools it cannot price as exactly 0: unread, not dead.
                if tvl == 0.0 && is_id64(&id) {
                    continue;
                }
                if tvl < DEAD_TVL {
                    dead.insert(i);
                    continue;
                }
                let p = &mut rows[i];
                // A size that jumped has to pass the backing check again.
                if tvl > 5.0 * f(p, "tvlUsd") && let Some(o) = p.as_object_mut() {
                    o.remove("tvlChecked");
                }
                p["tvlUsd"] = json!(tvl);
                p["volume24hUsd"] = json!(vol);
                if let Some(t) = born(&a["pool_created_at"]) { p["createdAt"] = json!(t); }
                fees_from_volume(p, tvl, vol, chain_of(p).and_then(|c| shares.get(&c)?.get(&id).copied()));
                if let Some(o) = p.as_object_mut() {
                    o.insert("statsAt".into(), json!(now));
                    o.remove("missingSince");
                }
                refreshed += 1;
            }
        }
    }
    let n0 = rows.len();
    let mut stale = 0usize;
    let rows: Vec<Value> = rows
        .into_iter()
        .enumerate()
        .filter(|(i, _)| !dead.contains(i))
        .filter_map(|(_, mut p)| {
            let since = match p["statsAt"].as_i64() {
                Some(t) => t,
                None => {
                    // Rows from before per-pool times: start counting from the first round that could not read them.
                    let m = p["missingSince"].as_i64().unwrap_or(now);
                    p["missingSince"] = json!(m);
                    m
                }
            };
            if now - since > STALE_AFTER_SECS {
                stale += 1;
                None
            } else {
                Some(p)
            }
        })
        .collect();
    notes.insert("carriedRefreshed".into(), json!(refreshed));
    notes.insert("carriedDead".into(), json!(dead.len()));
    notes.insert("carriedStaleDropped".into(), json!(stale));
    notes.insert("carriedKept".into(), json!(rows.len()));
    debug_assert!(rows.len() <= n0);
    rows
}

// ---- shadow ----

fn shadow() -> &'static Mutex<Option<(i64, Arc<Vec<Value>>, Value)>> {
    static S: OnceLock<Mutex<Option<(i64, Arc<Vec<Value>>, Value)>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(None))
}

pub async fn refresh(http: &reqwest::Client) -> anyhow::Result<usize> {
    let (mut pools, notes) = build(http).await;
    pools.iter_mut().for_each(crate::bigjson::trim);
    let n = pools.len();
    if n == 0 {
        anyhow::bail!("no pools built: {notes}");
    }
    *shadow().lock().unwrap() = Some((chrono::Utc::now().timestamp(), Arc::new(pools), notes));
    Ok(n)
}

/// How the built list compares with the served one, per source and per chain.
pub fn compare(live: &[Pool], live_sources: &HashMap<String, String>) -> Value {
    let guard = shadow().lock().unwrap();
    let Some((at, mine, notes)) = guard.as_ref() else { return json!({ "status": "not built yet" }) };
    let mine_pools: Vec<Pool> = mine.iter().filter_map(pool_of).collect();
    let live_by_id: HashMap<String, &Pool> = live.iter().map(|p| (p.id.to_lowercase(), p)).collect();
    let mine_ids: HashSet<String> = mine_pools.iter().map(|p| p.id.to_lowercase()).collect();
    let both: Vec<(&Pool, &Pool)> = mine_pools.iter().filter_map(|p| live_by_id.get(&p.id.to_lowercase()).map(|l| (p, *l))).collect();
    let close = |a: Option<f64>, b: Option<f64>, tol: f64| match (a, b) { (Some(x), Some(y)) => (x - y).abs() <= tol * x.abs().max(y.abs()).max(1.0), (None, None) => true, _ => false };
    let mut by_source: HashMap<String, (usize, usize)> = HashMap::new();
    for p in live {
        let s = live_sources.get(&p.id.to_lowercase()).cloned().unwrap_or_else(|| "?".into());
        let e = by_source.entry(s).or_default();
        e.0 += 1;
        if mine_ids.contains(&p.id.to_lowercase()) { e.1 += 1; }
    }
    let mut by_chain: HashMap<String, (usize, usize)> = HashMap::new();
    for p in live { by_chain.entry(p.chain.clone()).or_default().0 += 1; }
    for p in &mine_pools { by_chain.entry(p.chain.clone()).or_default().1 += 1; }
    let differ: Vec<Value> = both.iter().filter(|(m, l)| !close(m.apy, l.apy, 0.10)).take(8).map(|(m, l)| json!({ "id": m.id, "pair": m.pair, "chain": m.chain, "apyRust": m.apy, "apyLive": l.apy, "tvlRust": m.tvl_usd, "tvlLive": l.tvl_usd })).collect();
    json!({
        "stage": "7 of 7: built and measured in Rust (range yields included) and served",
        "builtAt": at, "sources": notes,
        "rustPools": mine.len(), "livePools": live.len(), "inBoth": both.len(),
        "rustOnly": mine_pools.iter().filter(|p| !live_by_id.contains_key(&p.id.to_lowercase())).count(),
        "liveBySourceFoundInRust": by_source.iter().map(|(k, (n, hit))| (k.clone(), json!(format!("{hit} of {n}")))).collect::<Map<_, _>>(),
        "byChainLiveVsRust": by_chain.iter().map(|(k, (l, r))| (k.clone(), json!(format!("{l} live / {r} rust")))).collect::<Map<_, _>>(),
        "tvlWithin5Pct": both.iter().filter(|(m, l)| close(m.tvl_usd, l.tvl_usd, 0.05)).count(),
        "apyWithin10Pct": both.iter().filter(|(m, l)| close(m.apy, l.apy, 0.10)).count(),
        "examplesApyDiffers": differ,
    })
}

/// The built rows, as served: one list for everybody (a copy is over 20 MB).
pub fn rows() -> Option<(i64, Arc<Vec<Value>>)> {
    shadow().lock().unwrap().as_ref().map(|(a, r, _)| (*a, r.clone()))
}

/// The built rows, else the list saved on disk. The jobs that want it at the start share one copy, which goes with the last of them.
pub fn rows_or_saved() -> Option<Arc<Vec<Value>>> {
    static SAVED: Mutex<std::sync::Weak<Vec<Value>>> = Mutex::new(std::sync::Weak::new());
    if let Some((_, r)) = rows() {
        return Some(r);
    }
    let mut g = SAVED.lock().unwrap();
    if let Some(r) = g.upgrade() {
        return Some(r);
    }
    let r = Arc::new(crate::persist::load::<Vec<Value>>("pools")?);
    *g = Arc::downgrade(&r);
    Some(r)
}

/// Timestamp of the latest in-memory Rust pool build without cloning rows.
pub fn built_at() -> Option<i64> {
    shadow().lock().unwrap().as_ref().map(|(a, _, _)| *a)
}

#[cfg(test)]
mod fee_share_test {
    use serde_json::json;

    /// WETH-USDC 1% on Base, 2026-12-25: Uniswap keeps a sixth (fee switch 6/6). The list said $457 a day, the pool's
    /// own counters gave its LPs $382. Reading the row again after the first cut brought the whole fees back.
    #[test]
    fn a_row_read_again_keeps_the_protocols_part_off() {
        let near = |v: &serde_json::Value, x: f64| assert!((v.as_f64().unwrap() - x).abs() < x * 0.002, "{v} {x}");
        let mut p = json!({ "feeTier": 10_000.0, "apyReward": 0, "lpCutPct": 16.7 });
        for share in [Some(5.0 / 6.0), None] {
            super::fees_from_volume(&mut p, 100_000.0, 45_700.0, share);
            near(&p["fees24hUsd"], 380.8);
            near(&p["apyBase"], 380.8 * 365.0 / 1000.0);
            assert_eq!((&p["apy"], &p["lpCutPct"]), (&p["apyBase"], &json!(16.7)));
        }
        // Rewards stay whole. Uniswap V4 names the LPs' own fee, so nothing comes off; nor does it for an unread pool.
        let mut p = json!({ "feeTier": 10_000.0, "apyReward": 50.0 });
        super::fees_from_volume(&mut p, 100_000.0, 45_700.0, Some(0.75));
        near(&p["apy"], 457.0 * 0.365 * 0.75 + 50.0);
        super::fees_from_volume(&mut p, 100_000.0, 45_700.0, Some(1.0));
        near(&p["fees24hUsd"], 457.0);
    }
}

#[cfg(test)]
mod extras_test {
    /// Live: what the extra-DEX pass finds on Base with nothing covered yet. cargo test extras_live -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn extras_live() {
        let http = reqwest::Client::new();
        let rows = super::chain_extras(&http, 8453, "base", "Base", &[]).await;
        println!("extras: {}", rows.len());
    }
}

// ---- the website's Discover snapshot, in the shape Convex's discover.index served ----

/// (built at, index JSON without urls, chain -> gzip file bytes), rebuilt once per pipeline build.
type Packed = (i64, Value, HashMap<String, bytes::Bytes>);
static PACKED: LazyLock<Mutex<Option<std::sync::Arc<Packed>>>> = LazyLock::new(Default::default);

fn gz(bytes: &[u8]) -> bytes::Bytes {
    use std::io::Write;
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let _ = e.write_all(bytes);
    bytes::Bytes::from(e.finish().unwrap_or_default())
}

/// Rounded as the table shows them (convex/discoverStore.ts slim).
fn slim(p: &Value) -> Value {
    let mut p = p.clone();
    let round = |p: &mut Value, k: &str, d: i32| {
        if let Some(x) = p[k].as_f64().filter(|x| x.is_finite()) {
            p[k] = json!((x * 10f64.powi(d)).round() / 10f64.powi(d));
        }
    };
    for (k, d) in [("tvlUsd", 0), ("apy", 2), ("apyBase", 2), ("apyReward", 2), ("volume24hUsd", 0), ("fees24hUsd", 0), ("apyChange1d", 2), ("aprRange", 2)] {
        round(&mut p, k, d);
    }
    p
}

fn packed() -> Option<std::sync::Arc<Packed>> {
    let cur_built = built_at().unwrap_or(-1);
    if let Some(p) = PACKED.lock().unwrap().as_ref() && p.0 == cur_built {
        return Some(std::sync::Arc::clone(p));
    }
    let (built, rows) = rows().or_else(|| {
        Some((-1, rows_or_saved()?))
    })?;
    let pools: Vec<Value> = rows.iter().map(slim).collect();
    let mut by_chain: indexmap::IndexMap<String, Vec<Value>> = indexmap::IndexMap::new();
    for p in &pools {
        by_chain.entry(p["chain"].as_str().unwrap_or("").to_string()).or_default().push(p.clone());
    }
    let files: HashMap<String, bytes::Bytes> = by_chain.iter().map(|(c, list)| (c.clone(), gz(json!({ "pools": list }).to_string().as_bytes()))).collect();
    let busy = |p: &Value| p["volume24hUsd"].as_f64().unwrap_or_else(|| f(p, "tvlUsd") / 100.0);
    let mut top = pools.clone();
    top.sort_by(|a, b| busy(b).total_cmp(&busy(a)));
    top.truncate(300);
    use base64::Engine;
    let packed_top = format!("gz:{}", base64::engine::general_purpose::STANDARD.encode(gz(json!({ "version": 2, "pools": top, "priceChange": {} }).to_string().as_bytes())));
    let updated = if built > 0 { built * 1000 } else { chrono::Utc::now().timestamp_millis() };
    let index = json!({ "top": packed_top, "total": pools.len(), "updatedAt": updated, "chains": by_chain.iter().map(|(c, l)| json!({ "chain": c, "count": l.len() })).collect::<Vec<_>>() });
    let p = std::sync::Arc::new((built, index, files));
    *PACKED.lock().unwrap() = Some(std::sync::Arc::clone(&p));
    Some(p)
}

/// GET /api/v1/discover/index: the first screen and one URL per chain file, like Convex's discover.index.
pub fn discover_index(base: &str) -> Option<Value> {
    let p = packed()?;
    let built = p.0.max(0);
    let mut index = p.1.clone();
    if let Some(chains) = index["chains"].as_array_mut() {
        for c in chains.iter_mut() {
            let name = c["chain"].as_str().unwrap_or("").to_string();
            c["url"] = json!(format!("{base}/api/v1/discover/chain/{}?v={built}", name.replace(' ', "%20")));
        }
    }
    Some(index)
}

/// GET /api/v1/discover/chain/{chain}: that chain's full pool list, gzip JSON {pools}.
pub fn discover_chain_file(chain: &str) -> Option<bytes::Bytes> {
    packed()?.2.get(chain).cloned()
}

#[cfg(test)]
mod carried_test {
    /// Live: re-reads a sample of saved pools from GeckoTerminal. cargo test carried_live -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn carried_live() {
        let http = reqwest::Client::new();
        let all = crate::persist::load::<Vec<serde_json::Value>>("pools").expect("a saved pool list");
        let mut sample: Vec<serde_json::Value> = all.iter().filter(|p| p["chainId"] == 8453 && p["id"].as_str().is_some_and(|i| i.len() == 42)).take(40).cloned().collect();
        sample.extend(all.iter().filter(|p| p["chainId"] == 1 && p["id"].as_str().is_some_and(|i| i.len() == 66)).take(20).cloned());
        sample.extend(all.iter().filter(|p| p["chainId"] == 56).take(30).cloned());
        let ids: Vec<(String, String, f64)> = sample.iter().map(|p| (p["id"].as_str().unwrap_or("").to_lowercase(), p["pair"].as_str().unwrap_or("").to_string(), p["tvlUsd"].as_f64().unwrap_or(0.0))).collect();
        let mut notes = serde_json::Map::new();
        let t = std::time::Instant::now();
        let out = super::refresh_carried(&http, sample, chrono::Utc::now().timestamp(), &mut notes).await;
        println!("secs {} notes {}", t.elapsed().as_secs(), serde_json::Value::Object(notes));
        let by: std::collections::HashMap<String, &serde_json::Value> = out.iter().filter_map(|p| Some((p["id"].as_str()?.to_lowercase(), p))).collect();
        for (id, pair, tvl) in ids.iter().take(12) {
            match by.get(id) {
                Some(p) => println!("{pair:<18} tvl {tvl:>12.0} -> {:>12.0} statsAt {}", p["tvlUsd"].as_f64().unwrap_or(0.0), p["statsAt"]),
                None => println!("{pair:<18} tvl {tvl:>12.0} -> dropped"),
            }
        }
        let v4: Vec<_> = out.iter().filter(|p| p["id"].as_str().is_some_and(|i| i.len() == 66)).collect();
        println!("v4 rows {} refreshed {}", v4.len(), v4.iter().filter(|p| p["statsAt"].is_i64()).count());
    }
}

#[cfg(test)]
mod solana_test {
    /// Live: Solana pools from Raydium, Orca and Meteora. cargo test solana_live -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn solana_live() {
        let http = reqwest::Client::new();
        let mut notes = serde_json::Map::new();
        let rows = super::solana_pools(&http, &mut notes).await;
        println!("notes {}", serde_json::Value::Object(notes));
        let conc = rows.iter().filter(|p| super::is_concentrated(p)).count();
        println!("rows {} concentrated {}", rows.len(), conc);
        let mut top = rows.clone();
        top.sort_by(|a, b| b["tvlUsd"].as_f64().unwrap_or(0.0).total_cmp(&a["tvlUsd"].as_f64().unwrap_or(0.0)));
        for p in top.iter().take(10) {
            println!("{:<8} {:<16} fee {:>6} tvl {:>12.0} vol {:>12.0} apy {:>7.2} logos {}", p["dex"].as_str().unwrap(), p["pair"].as_str().unwrap(), p["feeTier"], p["tvlUsd"].as_f64().unwrap(), p["volume24hUsd"].as_f64().unwrap(), p["apy"].as_f64().unwrap(), p["tokenLogos"].is_array());
        }
        let mut apy: Vec<f64> = rows.iter().filter_map(|p| p["apy"].as_f64()).collect();
        apy.sort_by(f64::total_cmp);
        println!("apy median {:.1} p90 {:.1} max {:.1}", apy[apy.len() / 2], apy[apy.len() * 9 / 10], apy[apy.len() - 1]);
    }
}

#[cfg(test)]
mod top_test {
    use super::*;

    /// A list that broke off keeps the pools it did not get to; one read to the end replaces them.
    #[test]
    fn a_broken_off_list_removes_nothing() {
        let row = |id: &str, chain: i64, tvl: f64| json!({ "id": id, "project": "aero", "chainId": chain, "chain": if chain == 1 { "Ethereum" } else { "Base" }, "tvlUsd": tvl });
        let mut pools = vec![row("0xaa", 8453, 1.0), row("0xbb", 8453, 1.0), row("0xcc", 1, 1.0)];
        replace_aero(&mut pools, vec![row("0xAA", 8453, 2.0), row("0xdd", 1, 2.0)], &HashSet::from([1]));
        let mut got: Vec<(String, f64)> = pools.iter().map(|p| (p["id"].as_str().unwrap().to_lowercase(), f(p, "tvlUsd"))).collect();
        got.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(got, [("0xaa".to_string(), 2.0), ("0xbb".to_string(), 1.0), ("0xdd".to_string(), 2.0)]);
    }

    /// An outage of the price source keeps the pools that passed before, and lets in no new one unchecked.
    #[tokio::test]
    async fn an_outage_does_not_empty_the_list() {
        let passed = HashMap::from([("0xaa".to_string(), 1e6)]);
        assert!(trusted(&json!({ "id": "0xAA", "tvlUsd": 2e6 }), &passed));
        assert!(!trusted(&json!({ "id": "0xAA", "tvlUsd": 9e6 }), &passed), "jumped in size");
        assert!(!trusted(&json!({ "id": "0xbb", "tvlUsd": 1e6 }), &passed), "never checked");
        // Nothing answers at this address: every key is unread, none is "without a price".
        let nobody = reqwest::Client::builder().proxy(reqwest::Proxy::all("http://127.0.0.1:9").unwrap()).build().unwrap();
        let (prices, unread) = llama_coins(&nobody, &["base:0xAA".to_string()]).await;
        assert!(prices.is_empty() && unread.contains("base:0xaa"));
    }

    #[test]
    fn dex_ids_become_projects() {
        for (id, net, want) in [
            ("uniswap-v3-x-layer", "x-layer", "uniswap-v3"), ("uniswap_v3_polygon_pos", "polygon_pos", "uniswap-v3"), ("uniswap-v4-polygon", "polygon_pos", "uniswap-v4"),
            ("uniswap-v3-avalanche", "avax", "uniswap-v3"), ("pharaoh-exchange-v3", "avax", "pharaoh-v3"), ("ramses-v3-hyperevm", "hyperevm", "ramses-cl-v2"),
            ("uniswap_v3", "eth", "uniswap-v3"), ("uniswap-v4-ethereum", "eth", "uniswap-v4"), ("pancakeswap-v3-bsc", "bsc", "pancakeswap-amm-v3"),
        ] {
            assert_eq!(range_dex(id, net).map(|x| x.1).as_deref(), Some(want), "{id}");
        }
        assert!(range_dex("curve_arbitrum", "arbitrum").is_none());
        assert!(range_dex("pharaoh-dlmm", "avax").is_none());
    }

    /// Live: the top pools stage. TOP_OUT keeps the rows. cargo test top_pools_live -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn top_pools_live() {
        let _ = tracing_subscriber::fmt().with_env_filter("btb_api::poolsync=info").try_init();
        let http = reqwest::Client::new();
        crate::rpcpool::refresh(&http).await;
        crate::rpcpool::rank(&http).await;
        let mut notes = Map::new();
        let rows = top_pools(&http, &mut notes).await;
        println!("{}\n{} rows", serde_json::to_string_pretty(&notes).unwrap(), rows.len());
        if let Ok(p) = std::env::var("TOP_OUT") {
            std::fs::write(p, serde_json::to_vec(&rows).unwrap()).unwrap();
        }
    }
}

#[cfg(test)]
mod created_test {
    use super::*;

    #[test]
    fn a_creation_date_is_read_and_kept() {
        assert_eq!(born(&json!("2026-10-22T02:50:24Z")), Some(1_792_637_424));
        assert_eq!((born(&json!("1723037622")), born(&json!(1_708_121_407_000i64))), (Some(1_723_037_622), Some(1_708_121_407)));
        assert!([json!("0"), json!(0), json!(""), json!("soon"), Value::Null].iter().all(|v| born(v).is_none()));
        let mut known = HashMap::new();
        births(&[json!({ "chain": "Base", "id": "0xAB", "createdAt": 5 }), json!({ "chain": "Base", "id": "0xCD" })], &mut known);
        let mut rows = [json!({ "chain": "Base", "id": "0xab" }), json!({ "chain": "Ink", "id": "0xab" }), json!({ "chain": "Base", "id": "0xab", "createdAt": 7 })];
        with_births(&mut rows, &known);
        assert_eq!(rows.iter().map(|r| r["createdAt"].as_i64()).collect::<Vec<_>>(), [Some(5), None, Some(7)]);
    }
}

#[cfg(test)]
mod metric_tests {
    use super::*;

    #[test]
    fn metric_lists_every_chain_we_know_and_counts_the_rest() {
        let row = |chain: &str, tvl: f64, more: Value| {
            let mut r = json!({ "chain": chain, "tvlFiat": tvl, "pauseLevel": 0, "depositWhitelistingEnabled": false, "aprBps7d": 1250, "token0Symbol": "WETH", "token1Symbol": "USDC", "poolAddress": "0xADFBb8ce464997eB3d432e7f1aDEA4c8E3b0f621", "token0": "0xAA", "token1": "0xBB", "createdTimestamp": 1790000000 });
            for (k, v) in more.as_object().unwrap() { r[k] = v.clone(); }
            r
        };
        let none = || json!({});
        let rows = [
            row("base", 50_000.0, none()), row("BSC", 50_000.0, none()), row("ethereum", 50_000.0, none()), row("Robinhood", 50_000.0, none()), row("arbitrum", 50_000.0, none()),
            row("newchain", 50_000.0, none()), row("newchain", 60_000.0, none()), row("newchain", 5_000.0, none()),
            row("base", 9_999.0, none()), row("base", 50_000.0, json!({ "pauseLevel": 1 })), row("base", 50_000.0, json!({ "depositWhitelistingEnabled": true })),
            row("base", 50_000.0, json!({ "classificationSummary": { "tierQualification": "red" } })),
        ];
        let (out, unknown) = metric_rows(&rows);
        assert_eq!(out.iter().map(|r| r["chainId"].as_i64().unwrap()).collect::<Vec<_>>(), [8453, 56, 1, 4663, 42161]);
        // The same names as the rest of the list, or one chain would show as two.
        for (r, id) in out.iter().zip([8453, 56, 1, 4663]) {
            assert_eq!(r["chain"], json!(DISCOVERY_CHAINS.iter().find(|c| c.0 == id).unwrap().2));
        }
        // A pool the filters drop is not counted as a chain we do not know.
        assert_eq!(unknown, [("newchain".to_string(), 2)].into());
        assert_eq!((out[0]["apy"].as_f64(), out[0]["project"].as_str()), (Some(12.5), Some("metric")));
        assert!(metric_rows(&[]).0.is_empty());
    }
}
