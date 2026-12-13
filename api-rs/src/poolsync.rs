//! The Discover pool pipeline, moving from Convex (convex/discoverRefresh.ts + src/lib/pools.ts) into Rust one stage
//! at a time. It runs in SHADOW: it builds its own pool list on a schedule while the API keeps serving the Convex
//! snapshot, and /api/v1/pools/shadow compares the two pool by pool. The API switches to it only when they match.
//!
//! Stage 1 (this file so far): DeFiLlama's DEX pools, with the exact filters of src/lib/defillama.ts getTopPools and
//! src/lib/pools.ts fromLlama / getEarnPools: known DEX projects, at least $50k TVL, excluded chains, the top 300 by
//! TVL plus 12 per chain, 3 per Solana/Sui venue and 12 per gauge project; then the 0.5% daily turnover rule, the
//! version from the project slug, concentrated liquidity only, ranked by 24h volume.

use crate::pools::Pool;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::Duration;

const MIN_TVL: f64 = 50_000.0;
const TOP: usize = 300;
const MIN_TURNOVER: f64 = 0.005;

fn dex_name(project: &str) -> Option<&'static str> {
    Some(match project {
        "uniswap-v3" => "Uniswap",
        "uniswap-v2" => "Uniswap",
        "uniswap-v4" => "Uniswap",
        "aerodrome-v1" => "Aerodrome",
        "aerodrome-slipstream" => "Aerodrome",
        "alien-base-v3" => "Alien Base",
        "blackhole-clmm" => "Blackhole",
        "blackhole" => "Blackhole",
        "beets-dex-v3" => "Beets",
        "velodrome-v2" => "Velodrome",
        "velodrome-v3" => "Velodrome",
        "pancakeswap-amm" => "PancakeSwap",
        "pancakeswap-amm-v3" => "PancakeSwap",
        "sushiswap" => "SushiSwap",
        "sushiswap-v3" => "SushiSwap",
        "curve-dex" => "Curve",
        "balancer-v2" => "Balancer",
        "balancer-v3" => "Balancer",
        "camelot-v2" => "Camelot",
        "camelot-v3" => "Camelot",
        "fluid-dex" => "Fluid",
        "project-x" => "Project X",
        "nest-amm" => "Nest",
        "nest-cl" => "Nest",
        "hybra-v4" => "Hybra",
        "hyperswap-v2" => "HyperSwap",
        "hyperswap-v3" => "HyperSwap",
        "ultrasolid-v2" => "Ultrasolid",
        "ultrasolid-v3" => "Ultrasolid",
        "hypertrade-v2" => "Hypertrade",
        "hypertrade-v3" => "Hypertrade",
        "upheaval-v2" => "Upheaval Finance",
        "upheaval-v3" => "Upheaval Finance",
        "hyperlynx-v2" => "HyperLynx",
        "hyperlynx-v3" => "HyperLynx",
        "brownfi-v2" => "BrownFi",
        "brownfi-v3" => "BrownFi",
        "gliquid" => "Gliquid",
        "noxa-dex-v2" => "NOXA",
        "noxa-dex-v3" => "NOXA",
        "spinup-dex" => "SpinUp",
        "hx-finance" => "HX Finance",
        "hyperbrick" => "HyperBrick",
        "wombat-exchange" => "Wombat Exchange",
        "skate-amm" => "Skate AMM",
        "woofi-swap" => "WOOFi",
        "joe-v2.2" => "Trader Joe",
        "kyberswap-fairflow" => "KyberSwap",
        "pharaoh-v3" => "Pharaoh",
        "quickswap-dex" => "QuickSwap",
        "ramses-cl-v2" => "Ramses",
        "sparkdex-v3.1" => "SparkDEX",
        "sparkdex-v4" => "SparkDEX",
        "raydium-amm" => "Raydium",
        "orca-dex" => "Orca",
        "bluefin-spot" => "Bluefin",
        "cetus-clmm" => "Cetus",
        "turbos" => "Turbos",
        "flowx-v2" => "FlowX",
        "flowx-v3" => "FlowX",
        "full-sail" => "Full Sail",
        _ => return None,
    })
}

const EXCLUDED_CHAINS: &[&str] = &["Hemi", "Gnosis", "xDai", "Fraxtal", "Flare", "Celo", "Sonic", "Bob", "BOB", "Ink"];
const GAUGE_PROJECTS: &[&str] = &["aerodrome-v1", "aerodrome-slipstream", "velodrome-v2", "velodrome-v3", "ramses-cl-v2", "pharaoh-v3", "blackhole-clmm"];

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

fn fee_tier_pct(meta: Option<&str>) -> Option<f64> {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d+(?:\.\d+)?)\s*%").unwrap());
    let re = &*RE;
    let last = re.captures_iter(meta?).last()?;
    last[1].parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.0)
}

fn version_of(project: &str) -> Option<&'static str> {
    static V4: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:^|-)v4(?:$|\.)").unwrap());
    static V3: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:^|-)v3(?:$|\.)").unwrap());
    static V2: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:^|-)v2(?:$|\.)").unwrap());
    if V4.is_match(project) { Some("V4") } else if V3.is_match(project) { Some("V3") } else if V2.is_match(project) { Some("V2") } else { None }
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

/// One DeFiLlama row as src/lib/pools.ts fromLlama shapes it, as the full EarnPool JSON the website reads.
fn from_llama(r: &Value) -> Option<Value> {
    if r["outlier"].as_bool() == Some(true) {
        return None;
    }
    let project = r["project"].as_str()?.to_string();
    let dex = dex_name(&project)?;
    let chain_raw = r["chain"].as_str().unwrap_or("");
    let tvl = r["tvlUsd"].as_f64().unwrap_or(0.0);
    let fee_pct = fee_tier_pct(r["poolMeta"].as_str());
    let volume = r["volumeUsd1d"].as_f64();
    let apy_reward = r["apyReward"].as_f64().unwrap_or(0.0);
    let apy_base_raw = r["apyBase"].as_f64().unwrap_or(0.0);
    let fees = match (volume, fee_pct) { (Some(v), Some(f)) => Some(v * f / 100.0), _ => None };
    let stake_or_fees = matches!(project.as_str(), "aerodrome-v1" | "aerodrome-slipstream" | "velodrome-v2" | "velodrome-v3");
    let gauge_only = matches!(project.as_str(), "ramses-cl-v2" | "pharaoh-v3" | "blackhole-clmm");
    let computed = fees.filter(|_| tvl > 0.0).map(|f| f * 365.0 / tvl * 100.0);
    let apy_base = computed.unwrap_or(apy_base_raw);
    let apy = if stake_or_fees { apy_base.max(apy_reward) } else if gauge_only { apy_reward } else { computed.map(|c| c + apy_reward).unwrap_or(r["apy"].as_f64().unwrap_or(0.0)) };
    let clmm = matches!(project.as_str(), "aerodrome-slipstream" | "velodrome-v3" | "ramses-cl-v2" | "pharaoh-v3" | "blackhole-clmm");
    let hyper = chain_raw == "Hyperliquid L1";
    let yield_mode = if stake_or_fees { "stake-or-fees" } else if gauge_only { "staked-rewards" } else { "combined" };
    let reward_tokens: Option<Vec<String>> = r["rewardTokens"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect());
    let reward_symbols: Option<Vec<String>> = reward_tokens.as_ref().map(|ts| ts.iter().map(|a| {
        match a.to_lowercase().as_str() {
            "0x940181a94a35a4569e4529a3cdfb74e38fd98631" => "AERO".into(),
            "0x9560e827af36c94d2ac33a39bce1fe78631088db" => "VELO".into(),
            "0x555570a286f15ebdfe42b66ede2f724aa1ab5555" => "RAM".into(),
            "0x13a466998ce03db73abc2d4df3bbd845ed1f28e7" => "PHAR".into(),
            "0xcd94a87696fac69edae3a70fe5725307ae1c43f6" => "BLACK".into(),
            _ if project.starts_with("velodrome-") => "VELO".into(),
            _ => format!("{}…{}", &a[..6.min(a.len())], &a[a.len().saturating_sub(4)..]),
        }
    }).collect());
    let mut o = Map::new();
    o.insert("id".into(), json!(r["pool"].as_str()?));
    o.insert("project".into(), json!(project));
    o.insert("dex".into(), json!(dex));
    if let Some(v) = version_of(&project) { o.insert("version".into(), json!(v)); }
    o.insert("chain".into(), json!(if hyper { "HyperEVM".to_string() } else { normalize_chain(chain_raw) }));
    if hyper { o.insert("chainId".into(), json!(999)); }
    o.insert("pair".into(), json!(r["symbol"].as_str().unwrap_or("")));
    if let Some(f) = fee_pct { o.insert("feeTier".into(), json!((f * 10_000.0).round())); }
    o.insert("tvlUsd".into(), json!(tvl));
    o.insert("apy".into(), json!(apy));
    o.insert("apyBase".into(), json!(apy_base));
    o.insert("apyReward".into(), json!(apy_reward));
    if let Some(t) = &reward_tokens { o.insert("rewardTokens".into(), json!(t)); }
    if let Some(t) = reward_symbols { o.insert("rewardTokenSymbols".into(), json!(t)); }
    o.insert("requiresStaking".into(), json!(apy_reward > 0.0 && if stake_or_fees { apy_reward >= apy_base_raw } else { gauge_only }));
    o.insert("yieldMode".into(), json!(yield_mode));
    o.insert("liquidityModel".into(), json!(if clmm { "CLMM" } else { "AMM" }));
    if let Some(m) = r["poolMeta"].as_str() { o.insert("poolMeta".into(), json!(m)); }
    if yield_mode == "combined" { if let Some(c) = r["apyPct1D"].as_f64() { o.insert("apyChange1d".into(), json!(c)); } }
    if let Some(v) = volume { o.insert("volume24hUsd".into(), json!(v)); }
    if let Some(f) = fees { o.insert("fees24hUsd".into(), json!(f)); }
    o.insert("stablecoin".into(), json!(r["stablecoin"].as_bool().unwrap_or(false)));
    o.insert("ilRisk".into(), json!(r["ilRisk"].as_str().unwrap_or("yes")));
    if let Some(u) = r["underlyingTokens"].as_array() { o.insert("underlyingTokens".into(), json!(u)); }
    o.insert("source".into(), json!("defillama"));
    Some(Value::Object(o))
}

fn pool_of(v: &Value) -> Option<Pool> {
    serde_json::from_value(v.clone()).ok()
}
fn f(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or(0.0)
}

/// Stage 1: DeFiLlama DEX pools, selected and filtered exactly as the TypeScript pipeline does.
pub async fn llama_dex_pools(http: &reqwest::Client) -> anyhow::Result<Vec<Value>> {
    let v: Value = http.get("https://yields.llama.fi/pools").timeout(Duration::from_mins(1)).send().await?.error_for_status()?.json().await?;
    let rows = v["data"].as_array().cloned().unwrap_or_default();
    let mut ranked: Vec<&Value> = rows
        .iter()
        .filter(|r| r["project"].as_str().and_then(dex_name).is_some() && r["tvlUsd"].as_f64().unwrap_or(0.0) >= MIN_TVL && !EXCLUDED_CHAINS.contains(&r["chain"].as_str().unwrap_or("")))
        .collect();
    ranked.sort_by(|a, b| b["tvlUsd"].as_f64().unwrap_or(0.0).total_cmp(&a["tvlUsd"].as_f64().unwrap_or(0.0)));
    let id = |r: &Value| r["pool"].as_str().unwrap_or("").to_string();
    let mut selected: Vec<&Value> = ranked.iter().take(TOP).copied().collect();
    let mut ids: HashSet<String> = selected.iter().map(|r| id(r)).collect();
    // At least 12 per chain, 3 per Solana/Sui venue, 12 per gauge project.
    fill(&ranked, |r| r["chain"].as_str().map(String::from), 12, &mut selected, &mut ids);
    fill(&ranked, |r| { let c = r["chain"].as_str()?; (c == "Solana" || c == "Sui").then(|| format!("{c}:{}", r["project"].as_str().unwrap_or(""))) }, 3, &mut selected, &mut ids);
    fill(&ranked, |r| r["project"].as_str().filter(|p| GAUGE_PROJECTS.contains(p)).map(String::from), 12, &mut selected, &mut ids);
    Ok(selected
        .iter()
        .filter_map(|r| from_llama(r))
        .filter(|p| match p["volume24hUsd"].as_f64() {
            // Pools nobody trades: under 0.5% of TVL a day; no volume figure is kept only when it pays gauge rewards.
            Some(v) => v / f(p, "tvlUsd").max(1.0) >= MIN_TURNOVER,
            None => f(p, "apyReward") > 0.0,
        })
        .collect())
}

/// Adds rows from `ranked` (largest first) until every key has at least `min` selected rows.
fn fill<'a>(ranked: &[&'a Value], key: impl Fn(&Value) -> Option<String>, min: usize, selected: &mut Vec<&'a Value>, ids: &mut HashSet<String>) {
    let id = |r: &Value| r["pool"].as_str().unwrap_or("").to_string();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for r in selected.iter() {
        if let Some(k) = key(r) {
            *counts.entry(k).or_default() += 1;
        }
    }
    for r in ranked.iter() {
        let Some(k) = key(r) else { continue };
        if ids.contains(&id(r)) || counts.get(&k).copied().unwrap_or(0) >= min {
            continue;
        }
        selected.push(r);
        ids.insert(id(r));
        *counts.entry(k).or_default() += 1;
    }
}

// ---- shared on-chain helpers ----

const STABLES: &[&str] = &["USDC", "USDT", "DAI", "USDS", "USDE", "FRAX", "GHO", "LUSD", "PYUSD", "TUSD", "USDP", "FDUSD"];
const DYNAMIC_FEE_FLAG: u64 = 0x80_0000;
const MAX_PLAUSIBLE_FEE: u64 = 100_000;

fn stable_pair(a: &str, b: &str) -> bool {
    STABLES.contains(&a.to_uppercase().as_str()) && STABLES.contains(&b.to_uppercase().as_str())
}
fn word_u(b: &[u8], i: usize) -> u64 {
    b.get(i * 32 + 24..i * 32 + 32).map(|x| u64::from_be_bytes(x.try_into().unwrap())).unwrap_or(0)
}
fn hexb(s: &str) -> Vec<u8> {
    crate::launchpads::unhex(s)
}
fn sel(sig: &str) -> Vec<u8> {
    hexb(&crate::launchpads::selector(sig))
}
fn is_addr(s: &str) -> bool {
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
        _ => return None,
    })
}

/// ERC-20 symbols in one Multicall3 round (string or bytes32 answers).
async fn symbols(http: &reqwest::Client, chain: i64, addrs: &[String]) -> HashMap<String, String> {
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

/// Robinhood's ERC-20s (Blockscout PRO, up to 250), their pairs from DexScreener, each pool's fee read on chain.
pub async fn robinhood_pools(http: &reqwest::Client) -> anyhow::Result<Vec<Value>> {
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
    let sym = symbols(http, chain_id, &addrs).await;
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
            if let Some(row) = solana_row(
                r["id"].as_str().unwrap_or(""), "raydium-clmm", "Raydium", "CLMM",
                [a["address"].as_str().unwrap_or(""), b["address"].as_str().unwrap_or("")],
                [a["symbol"].as_str().unwrap_or(""), b["symbol"].as_str().unwrap_or("")],
                [a["logoURI"].as_str(), b["logoURI"].as_str()],
                n(&r["feeRate"]).unwrap_or(0.0) * 1_000_000.0, n(&r["tvl"]).unwrap_or(0.0), n(&r["day"]["volume"]).unwrap_or(0.0), n(&r["day"]["volumeFee"]), reward,
            ) {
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
            if let Some(row) = solana_row(
                r["address"].as_str().unwrap_or(""), "meteora-dlmm", "Meteora", "DLMM",
                [a["address"].as_str().unwrap_or(""), b["address"].as_str().unwrap_or("")],
                [a["symbol"].as_str().unwrap_or(""), b["symbol"].as_str().unwrap_or("")],
                [a["icon"].as_str(), b["icon"].as_str()],
                n(&r["pool_config"]["base_fee_pct"]).unwrap_or(0.0) * 10_000.0, n(&r["tvl"]).unwrap_or(0.0), n(&r["volume"]["24h"]).unwrap_or(0.0), n(&r["fees"]["24h"]), 0.0,
            ) {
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
    let Some(v) = gecko(http, &format!("networks/{network}/dexes/{dex_id}/pools?page={page}&sort=h24_volume_usd_desc")).await else { return vec![] };
    static FEE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([\d.]+)%\s*$").unwrap());
    let fee_re = &*FEE;
    v["data"].as_array().into_iter().flatten().filter_map(|row| {
        let a = &row["attributes"];
        let address = a["address"].as_str()?.to_lowercase();
        let tok = |k: &str| row["relationships"][k]["data"]["id"].as_str().and_then(|x| x.split('_').last()).map(str::to_lowercase);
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
        }, name))
    }).collect()
}

fn gecko_network(chain_id: i64) -> Option<&'static str> {
    Some(match chain_id {
        1 => "eth", 56 => "bsc", 137 => "polygon_pos", 42161 => "arbitrum", 10 => "optimism", 8453 => "base", 43114 => "avax",
        59144 => "linea", 80094 => "berachain", 2020 => "ronin", 130 => "unichain", 999 => "hyperevm", 9745 => "plasma",
        42793 => "etherlink", 143 => "monad", 4326 => "megaeth", 4663 => "robinhood", 5042 => "arc", 57073 => "ink",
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
pub async fn aero_pools(http: &reqwest::Client) -> Vec<Value> {
    const NETS: &[(i64, &str, &str, &[&str])] = &[
        (8453, "Base", "base", &["aero-slipstream-base", "aero-volatile-base"]),
        (10, "Optimism", "optimism", &["aero-slipstream-optimism"]),
        (1, "Ethereum", "eth", &["aero-slipstream-ethereum"]),
        (42161, "Arbitrum", "arbitrum", &["aero-slipstream-arbitrum"]),
        (57073, "Ink", "ink", &["aero-slipstream-ink"]),
        (4663, "Robinhood Chain", "robinhood", &["aero-slipstream-robinhood"]),
    ];
    let mut out = Vec::new();
    for (chain_id, chain, g, dex_ids) in NETS {
        let mut rows = Vec::new();
        for d in *dex_ids {
            for page in 1..=5 {
                let batch = gecko_dex_pools(http, g, d, page).await;
                let n = batch.len();
                rows.extend(batch);
                if n < 20 { break; }
            }
        }
        let listed: Vec<(Raw, String)> = rows.into_iter().filter(|(r, _)| r.tvl >= 10_000.0 && r.fee_pct.is_some()).collect();
        if listed.is_empty() { continue; }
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
            // CLMM when tickSpacing() answers, AMM when it reverts, unknown when the read did not happen.
            if reads.len() > 2 * i { o["liquidityModel"] = json!(if spacing_ok.is_some() { "CLMM" } else { "AMM" }); }
            out.push(o);
        }
    }
    out
}

/// src/lib/metricPools.ts: Metric's oracle-priced pools on Ethereum, BNB Chain and Robinhood Chain.
pub async fn metric_pools(http: &reqwest::Client) -> anyhow::Result<Vec<Value>> {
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
    Ok(rows.iter().filter_map(|p| {
        let (chain_id, chain) = match p["chain"].as_str()?.to_lowercase().as_str() { "ethereum" => (1, "Ethereum"), "bsc" => (56, "BNB Chain"), "robinhood" => (4663, "Robinhood Chain"), _ => return None };
        let tvl = p["tvlFiat"].as_f64().unwrap_or(0.0);
        if tvl < 10_000.0 || p["pauseLevel"].as_f64().unwrap_or(0.0) > 0.0 || p["depositWhitelistingEnabled"].as_bool() == Some(true) || p["classificationSummary"]["tierQualification"].as_str() == Some("red") {
            return None;
        }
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
        Some(o)
    }).collect())
}

// ---- carry-forward and the seed from Convex ----

fn previous() -> &'static Mutex<Vec<Value>> {
    static P: OnceLock<Mutex<Vec<Value>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(Vec::new()))
}

/// The full rows of the current Convex snapshot, read once to seed carry-forward (Convex keeps concentrated, Aero and
/// Metric pools from earlier runs; starting empty would drop them at the switch).
async fn convex_rows(http: &reqwest::Client, convex: &str) -> Vec<Value> {
    let Ok(r) = http.post(format!("{convex}/api/query")).json(&json!({ "path": "discover:index", "args": {}, "format": "json" })).timeout(Duration::from_secs(20)).send().await else { return vec![] };
    let Ok(v) = r.json::<Value>().await else { return vec![] };
    let mut out = Vec::new();
    for c in v["value"]["chains"].as_array().into_iter().flatten() {
        let Some(url) = c["url"].as_str() else { continue };
        let Ok(b) = http.get(url).timeout(Duration::from_secs(20)).send().await else { continue };
        let Ok(bytes) = b.bytes().await else { continue };
        let text = if bytes.starts_with(&[0x1f, 0x8b]) {
            let mut s = String::new();
            let _ = std::io::Read::read_to_string(&mut flate2::read::GzDecoder::new(&bytes[..]), &mut s);
            s
        } else {
            String::from_utf8_lossy(&bytes).to_string()
        };
        if let Ok(j) = serde_json::from_str::<Value>(&text) {
            out.extend(j["pools"].as_array().cloned().unwrap_or_default());
        }
    }
    out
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
async fn llama_coins(http: &reqwest::Client, keys: &[String]) -> HashMap<String, (f64, u32, f64)> {
    let pages = futures::future::join_all(keys.chunks(80).map(|b| {
        let url = format!("https://coins.llama.fi/prices/current/{}", b.join(","));
        async move { http.get(url).timeout(Duration::from_secs(20)).send().await.ok()?.json::<Value>().await.ok() }
    }))
    .await;
    let mut out = HashMap::new();
    for v in pages.into_iter().flatten() {
        for (k, c) in v["coins"].as_object().into_iter().flatten() {
            out.insert(k.to_lowercase(), (c["price"].as_f64().unwrap_or(0.0), c["decimals"].as_u64().unwrap_or(18) as u32, c["confidence"].as_f64().unwrap_or(0.0)));
        }
    }
    out
}

fn u256_f(b: &[u8], i: usize) -> f64 {
    b.get(i * 32..i * 32 + 32).map(|w| w.iter().fold(0f64, |a, x| a * 256.0 + *x as f64)).unwrap_or(0.0)
}
fn word_addr(b: &[u8], i: usize) -> String {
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
    let prices = llama_coins(http, &keys).await;
    let priced = |p: &Value, t: &str| prices.get(&format!("{}:{t}", slug(p).unwrap())).copied().filter(|c| c.0 > 0.0 && c.2 >= 0.8);
    let mut drop: HashSet<usize> = HashSet::new();
    let mut one_sided: HashMap<i64, Vec<(usize, String, (f64, u32, f64))>> = HashMap::new();
    for &i in &due {
        let p = &pools[i];
        let t = toks(p);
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
                None => { if tvl > 5_000_000.0 { drop.insert(*i); } }
                Some(r) => {
                    let backed = r / 10f64.powi(coin.1 as i32) * coin.0;
                    if 2.0 * backed < tvl * 0.25 || (!is_addr(id) && tvl > 5_000_000.0) { drop.insert(*i); }
                }
            }
        }
    }
    let due: HashSet<usize> = due.into_iter().collect();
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

/// Unused placeholder kept so call sites read the same: fields come from the Rust measurement now.
fn prev_for_fields(_convex: &[Value]) -> Vec<Value> {
    vec![]
}

/// Measured ±5% range APRs and each pool's LP fee share (rangeyield.rs), as convex/discoverStore.ts applyRangeYields
/// puts them on rows: aprRange and rangeYield, and gross fee figures lowered to the share LPs keep.
fn apply_range_yields(pools: &mut [Value], _unused: &[Value]) {
    let (yields, shares) = crate::rangeyield::results();
    let solana = crate::rangeyield::sol::results();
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
        if !p["lpCutPct"].is_null() || !(0.0..=1.0).contains(&share) { continue; }
        p["lpCutPct"] = json!(((1.0 - share) * 1000.0).round() / 10.0);
        if share == 1.0 { continue; }
        let fee_only = !(f(p, "apyReward") > 0.0);
        p["apyBase"] = json!(f(p, "apyBase") * share);
        if fee_only { p["apy"] = json!(f(p, "apy") * share); }
        if let Some(x) = p["fees24hUsd"].as_f64() { p["fees24hUsd"] = json!(x * share); }
        if p["rangeYield"].is_null() && let Some(a) = p["aprRange"].as_f64() { p["aprRange"] = json!(a * share); }
    }
}

// ---- stage 6: DEX and chain logos, token logos, Merkl rewards ----

fn norm(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

/// DefiLlama's DEX logos, shortest name per normalised key (src/lib/pools.ts fetchDexLogos), then applyLogos.
async fn apply_dex_logos(http: &reqwest::Client, pools: &mut [Value]) {
    let list: Vec<Value> = match http.get("https://api.llama.fi/protocols").timeout(Duration::from_secs(30)).send().await {
        Ok(r) => r.json().await.unwrap_or_default(),
        Err(_) => vec![],
    };
    static DEX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)dex").unwrap());
    let dex = &*DEX;
    let mut rows: Vec<(String, String)> = list.iter().filter_map(|p| {
        let (n, l) = (p["name"].as_str()?, p["logo"].as_str()?);
        dex.is_match(p["category"].as_str().unwrap_or("")).then(|| (n.to_string(), l.to_string()))
    }).collect();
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

/// Both token logos on every row: from the cache (seeded from the Convex rows), the rest from GeckoTerminal, 30 per
/// call, inside a 7 minute budget.
async fn apply_token_logos(http: &reqwest::Client, pools: &mut [Value], convex: &[Value]) {
    let now = chrono::Utc::now().timestamp();
    {
        let mut c = logo_cache().lock().unwrap();
        if c.is_empty() && let Some(saved) = crate::persist::load::<HashMap<String, (Option<String>, i64)>>("logos") {
            *c = saved;
        }
        if c.is_empty() {
            for p in convex {
                let (Some(cid), Some(ts), Some(ls)) = (chain_of(p), p["underlyingTokens"].as_array(), p["tokenLogos"].as_array()) else { continue };
                for (t, l) in ts.iter().zip(ls) {
                    if let (Some(t), Some(l)) = (t.as_str(), l.as_str()) {
                        c.insert(format!("{cid}:{}", t.to_lowercase()), (Some(l.to_string()), now));
                    }
                }
            }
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
/// list (DeFiLlama, Robinhood, per-chain discovery), carried-forward pools, then extra DEXes per chain, Aero, Metric.
pub async fn build(http: &reqwest::Client, convex: &str) -> (Vec<Value>, Value) {
    let (llama, robin) = futures::join!(llama_dex_pools(http), robinhood_pools(http));
    let mut notes = Map::new();
    let mut pools: Vec<Value> = Vec::new();
    match robin {
        Ok(r) => { notes.insert("robinhood".into(), json!(r.len())); pools.extend(r); }
        Err(e) => { notes.insert("robinhood".into(), json!(format!("failed: {e}"))); }
    }
    match llama {
        Ok(l) => { notes.insert("defillama".into(), json!(l.len())); pools.extend(l); }
        Err(e) => { notes.insert("defillama".into(), json!(format!("failed: {e}"))); }
    }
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

    // Carry forward concentrated, Aero and Metric pools the base list no longer ranks: from the last list built here
    // (kept on disk), or once, when there is none yet, from the Convex snapshot.
    let prev = {
        let p = previous().lock().unwrap().clone();
        if p.is_empty() { crate::persist::load::<Vec<Value>>("pools").filter(|v| !v.is_empty()) } else { Some(p) }
    };
    let convex_now = if prev.is_none() { convex_rows(http, convex).await } else { vec![] };
    notes.insert("convexRows".into(), json!(convex_now.len()));
    if !convex_now.is_empty() {
        crate::rangeyield::seed_from_rows(&convex_now);
    }
    let prev = prev.unwrap_or_else(|| convex_now.clone());
    let base: HashSet<String> = pools.iter().filter_map(|p| p["id"].as_str().map(str::to_lowercase)).collect();
    let carried: Vec<Value> = prev.into_iter().filter(|p| (is_concentrated(p) || p["project"] == "aero" || p["project"] == "metric") && !base.contains(&p["id"].as_str().unwrap_or("").to_lowercase())).collect();
    notes.insert("carried".into(), json!(carried.len()));
    let now = chrono::Utc::now().timestamp();
    stamp(&mut pools, now);
    let carried = refresh_carried(http, carried, now, &mut notes).await;
    pools.extend(carried);
    // With the DEXes' own Solana pools in hand, DeFiLlama's Solana rows (no pool address, no fee tier) go.
    if solana_ok {
        pools.retain(|p| p["chain"] != "Solana" || is_b58(p["id"].as_str().unwrap_or("")));
    }

    // Aero: replaces the previous Aero rows on every chain that answered.
    let mut aero = aero_pools(http).await;
    stamp(&mut aero, now);
    notes.insert("aero".into(), json!(aero.len()));
    if !aero.is_empty() {
        let answered: HashSet<i64> = aero.iter().filter_map(|p| p["chainId"].as_i64()).collect();
        // Aero rows replace earlier Aero rows on chains that answered, and any row for the same pool from another pass.
        let fresh: HashSet<(i64, String)> = aero.iter().filter_map(|p| Some((p["chainId"].as_i64()?, p["id"].as_str()?.to_lowercase()))).collect();
        pools.retain(|p| {
            let same = chain_of(p).zip(p["id"].as_str()).is_some_and(|(c, id)| fresh.contains(&(c, id.to_lowercase())));
            !same && (p["project"] != "aero" || !p["chainId"].as_i64().is_some_and(|c| answered.contains(&c)))
        });
        pools.extend(aero);
    }
    // Metric: replaces all Metric rows.
    match metric_pools(http).await {
        Ok(mut m) if !m.is_empty() => {
            stamp(&mut m, now);
            notes.insert("metric".into(), json!(m.len()));
            let fresh: HashSet<String> = m.iter().filter_map(|p| p["id"].as_str().map(str::to_lowercase)).collect();
            pools.retain(|p| p["project"] != "metric" && !fresh.contains(&p["id"].as_str().unwrap_or("").to_lowercase()));
            pools.extend(m);
        }
        Ok(_) => { notes.insert("metric".into(), json!(0)); }
        Err(e) => { notes.insert("metric".into(), json!(format!("failed: {e}"))); }
    }
    let mut pools = finalize(http, pools, &convex_now, &mut notes).await;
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
        pools = finalize(http, pools, &convex_now, &mut notes).await;
    } else {
        notes.insert("extras".into(), json!(format!("skipped: they run once a day, next in {} h", (EXTRAS_EVERY_SECS - (now - last)) / 3600)));
    }
    (pools, Value::Object(notes))
}

/// The last steps of a build: one row per pool, unbacked pools dropped, range yields, logos, Merkl, sorted, and saved.
async fn finalize(http: &reqwest::Client, pools: Vec<Value>, convex_now: &[Value], notes: &mut Map<String, Value>) -> Vec<Value> {
    // One row per pool: a later pass is fresher, so the last row for a (chain, id) wins.
    let mut seen = HashSet::new();
    let n0 = pools.len();
    let mut pools: Vec<Value> = pools.into_iter().rev().filter(|p| seen.insert((p["chain"].as_str().unwrap_or("").to_string(), p["id"].as_str().unwrap_or("").to_lowercase()))).collect();
    pools.reverse();
    notes.insert("duplicatesRemoved".into(), json!(n0 - pools.len()));
    let before = pools.len();
    let mut pools = drop_unbacked(http, pools).await;
    notes.insert("droppedUnbacked".into(), json!(before - pools.len()));
    apply_range_yields(&mut pools, &prev_for_fields(convex_now));
    apply_dex_logos(http, &mut pools).await;
    apply_token_logos(http, &mut pools, convex_now).await;
    let merkl = apply_merkl(http, &mut pools).await;
    notes.insert("merkl".into(), json!(merkl));
    // Field parity on pools both lists hold: how many carry each enrichment, Rust vs Convex.
    let live_by: HashMap<String, &Value> = convex_now.iter().filter_map(|p| p["id"].as_str().map(|i| (i.to_lowercase(), p))).collect();
    let mut parity = Map::new();
    for field in ["tokenLogos", "dexLogo", "chainLogo", "merkl", "rangeYield", "lpCutPct", "tvlChecked", "feeTier", "volume24hUsd"] {
        let (mut r, mut l) = (0, 0);
        for p in &pools {
            let Some(c) = p["id"].as_str().and_then(|i| live_by.get(&i.to_lowercase())) else { continue };
            if !p[field].is_null() { r += 1; }
            if !c[field].is_null() { l += 1; }
        }
        parity.insert(field.into(), json!(format!("{r} rust / {l} convex")));
    }
    notes.insert("fieldsOnSharedPools".into(), Value::Object(parity));
    pools.sort_by(|a, b| f(b, "volume24hUsd").total_cmp(&f(a, "volume24hUsd")).then(f(b, "tvlUsd").total_cmp(&f(a, "tvlUsd"))));
    *previous().lock().unwrap() = pools.clone();
    crate::persist::save("pools", &pools);
    let logos: HashMap<String, (Option<String>, i64)> = logo_cache().lock().unwrap().clone();
    crate::persist::save("logos", &logos);
    pools
}

/// Serve a build before it is finished (the slow daily steps come after).
fn publish(pools: &[Value], notes: &Map<String, Value>) {
    *shadow().lock().unwrap() = Some((chrono::Utc::now().timestamp(), pools.to_vec(), Value::Object(notes.clone())));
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
                p["tvlUsd"] = json!(tvl);
                p["volume24hUsd"] = json!(vol);
                if let Some(fee) = p["feeTier"].as_f64().filter(|f| *f > 0.0) {
                    let fees = vol * fee / 1_000_000.0;
                    let base = fees * 365.0 / tvl * 100.0;
                    let reward = p["apyReward"].as_f64().unwrap_or(0.0);
                    p["fees24hUsd"] = json!(fees);
                    p["apyBase"] = json!(base);
                    p["apy"] = json!(base + reward);
                }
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

fn shadow() -> &'static Mutex<Option<(i64, Vec<Value>, Value)>> {
    static S: OnceLock<Mutex<Option<(i64, Vec<Value>, Value)>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(None))
}

pub async fn refresh(http: &reqwest::Client, convex: &str) -> anyhow::Result<usize> {
    let (pools, notes) = build(http, convex).await;
    let n = pools.len();
    if n == 0 {
        anyhow::bail!("no pools built: {notes}");
    }
    *shadow().lock().unwrap() = Some((chrono::Utc::now().timestamp(), pools, notes));
    Ok(n)
}

/// How the Rust list compares with the live (Convex) snapshot, per source and per chain.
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
        "stage": "7 of 7: built and measured in Rust (range yields included) and served; Convex is read once only to seed a first start",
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

/// The Rust-built rows, for serving once the switch happens.
pub fn rows() -> Option<(i64, Vec<Value>)> {
    shadow().lock().unwrap().as_ref().map(|(a, r, _)| (*a, r.clone()))
}

/// Timestamp of the latest in-memory Rust pool build without cloning rows.
pub fn built_at() -> Option<i64> {
    shadow().lock().unwrap().as_ref().map(|(a, _, _)| *a)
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
        let r = crate::persist::load::<Vec<Value>>("pools")?;
        Some((-1, r))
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
