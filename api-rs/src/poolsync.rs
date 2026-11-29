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
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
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
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(\d+(?:\.\d+)?)\s*%").unwrap());
    let last = re.captures_iter(meta?).last()?;
    last[1].parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.0)
}

fn version_of(project: &str) -> Option<&'static str> {
    static V4: OnceLock<Regex> = OnceLock::new();
    static V3: OnceLock<Regex> = OnceLock::new();
    static V2: OnceLock<Regex> = OnceLock::new();
    let v = |re: &'static OnceLock<Regex>, s: &str| re.get_or_init(|| Regex::new(&format!(r"(?i)(?:^|-){s}(?:$|\.)")).unwrap()).is_match(project);
    if v(&V4, "v4") { Some("V4") } else if v(&V3, "v3") { Some("V3") } else if v(&V2, "v2") { Some("V2") } else { None }
}

/// src/lib/pools.ts isConcentratedPool.
fn concentrated(p: &Pool) -> bool {
    static NO: OnceLock<Regex> = OnceLock::new();
    static YES: OnceLock<Regex> = OnceLock::new();
    match p.version.as_deref() {
        Some("V2") => return false,
        Some("V3") | Some("V4") => return true,
        _ => {}
    }
    if matches!(p.liquidity_model.as_deref(), Some("CLMM") | Some("DLMM")) {
        return true;
    }
    let no = NO.get_or_init(|| Regex::new(r"(?i)(?:^|[-_])v2(?:$|[-_])|aerodrome-v1|-amm$|^sushiswap$|^curve|^balancer|^blackhole$|wombat|woofi|fluid-dex|raydium|skate|hx-finance|hyperbrick|spinup|gliquid|nest-amm|kyberswap|quickswap-dex|^project-x$").unwrap());
    if no.is_match(&p.project) {
        return false;
    }
    YES.get_or_init(|| Regex::new(r"(?i)v3|v4|(?:^|[-_])cl(?:$|[-_])|clmm|slipstream|concentrated|bluefin-spot|turbos|orca|hybra|pharaoh|nest-cl").unwrap()).is_match(&p.project)
}

/// One DeFiLlama row as src/lib/pools.ts fromLlama shapes it.
fn from_llama(r: &Value) -> Option<Pool> {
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
    Some(Pool {
        id: r["pool"].as_str()?.to_string(),
        version: version_of(&project).map(String::from),
        dex: Some(dex.to_string()),
        chain: if hyper { "HyperEVM".into() } else { normalize_chain(chain_raw) },
        chain_id: if hyper { Some(999.0) } else { None },
        pair: r["symbol"].as_str().unwrap_or("").to_string(),
        fee_tier: fee_pct.map(|f| (f * 10_000.0).round()),
        tvl_usd: Some(tvl),
        apy: Some(apy),
        apy_base: Some(apy_base),
        apy_reward: Some(apy_reward),
        volume_24h_usd: volume,
        fees_24h_usd: fees,
        stablecoin: Some(r["stablecoin"].as_bool().unwrap_or(false)),
        underlying_tokens: r["underlyingTokens"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()),
        apy_change_1d: if stake_or_fees || gauge_only { None } else { r["apyPct1D"].as_f64() },
        liquidity_model: Some(if clmm { "CLMM" } else { "AMM" }.into()),
        project,
        ..Default::default()
    })
}

/// Stage 1: DeFiLlama DEX pools, selected and filtered exactly as the TypeScript pipeline does.
pub async fn llama_dex_pools(http: &reqwest::Client) -> anyhow::Result<Vec<Pool>> {
    let v: Value = http.get("https://yields.llama.fi/pools").timeout(Duration::from_secs(60)).send().await?.error_for_status()?.json().await?;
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

    let mut pools: Vec<Pool> = selected
        .iter()
        .filter_map(|r| from_llama(r))
        .filter(|p| match p.volume_24h_usd {
            // Pools nobody trades: under 0.5% of TVL a day; no volume figure is kept only when it pays gauge rewards.
            Some(v) => v / p.tvl_usd.unwrap_or(0.0).max(1.0) >= MIN_TURNOVER,
            None => p.apy_reward.unwrap_or(0.0) > 0.0,
        })
        .filter(concentrated)
        .collect();
    pools.sort_by(|a, b| b.volume_24h_usd.unwrap_or(0.0).total_cmp(&a.volume_24h_usd.unwrap_or(0.0)).then(b.tvl_usd.unwrap_or(0.0).total_cmp(&a.tvl_usd.unwrap_or(0.0))));
    Ok(pools)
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

// ---- shadow ----

fn shadow() -> &'static Mutex<Option<(i64, Vec<Pool>)>> {
    static S: OnceLock<Mutex<Option<(i64, Vec<Pool>)>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(None))
}

/// Builds the Rust pool list (stages done so far) and keeps it for comparison.
pub async fn refresh(http: &reqwest::Client) -> anyhow::Result<usize> {
    let pools = llama_dex_pools(http).await?;
    let n = pools.len();
    *shadow().lock().unwrap() = Some((chrono::Utc::now().timestamp(), pools));
    Ok(n)
}

/// How the Rust list compares with the live (Convex) snapshot: overlap by pool id, and for the pools both have,
/// how close TVL and APY are.
pub fn compare(live: &[Pool]) -> Value {
    let guard = shadow().lock().unwrap();
    let Some((at, mine)) = guard.as_ref() else { return json!({ "status": "not built yet" }) };
    let live_by_id: HashMap<&str, &Pool> = live.iter().map(|p| (p.id.as_str(), p)).collect();
    let mine_ids: HashSet<&str> = mine.iter().map(|p| p.id.as_str()).collect();
    let both: Vec<(&Pool, &Pool)> = mine.iter().filter_map(|p| live_by_id.get(p.id.as_str()).map(|l| (p, *l))).collect();
    let close = |a: Option<f64>, b: Option<f64>, tol: f64| match (a, b) { (Some(x), Some(y)) => (x - y).abs() <= tol * x.abs().max(y.abs()).max(1.0), (None, None) => true, _ => false };
    let tvl_close = both.iter().filter(|(m, l)| close(m.tvl_usd, l.tvl_usd, 0.05)).count();
    let apy_close = both.iter().filter(|(m, l)| close(m.apy, l.apy, 0.10)).count();
    // Live DeFiLlama rows (uuid ids) the Rust stage does not have yet.
    let llama_like = |id: &str| id.len() == 36 && id.matches('-').count() == 4;
    let live_llama: Vec<&Pool> = live.iter().filter(|p| llama_like(&p.id)).collect();
    let missing: Vec<Value> = live_llama.iter().filter(|p| !mine_ids.contains(p.id.as_str())).take(15).map(|p| json!({ "id": p.id, "project": p.project, "chain": p.chain, "pair": p.pair, "tvlUsd": p.tvl_usd, "volume24hUsd": p.volume_24h_usd })).collect();
    let differ: Vec<Value> = both.iter().filter(|(m, l)| !close(m.apy, l.apy, 0.10)).take(10).map(|(m, l)| json!({ "id": m.id, "pair": m.pair, "chain": m.chain, "apyRust": m.apy, "apyLive": l.apy, "tvlRust": m.tvl_usd, "tvlLive": l.tvl_usd })).collect();
    json!({
        "stage": "1 of 7: DeFiLlama DEX pools (still to port: Robinhood, per-chain discovery with on-chain fees, extra DEXes, Aero, Metric, range APRs, logos and Merkl)",
        "builtAt": at,
        "rustPools": mine.len(),
        "livePools": live.len(),
        "liveDefiLlamaPools": live_llama.len(),
        "inBoth": both.len(),
        "liveDefiLlamaMissingFromRust": live_llama.len() - live_llama.iter().filter(|p| mine_ids.contains(p.id.as_str())).count(),
        "rustOnly": mine.iter().filter(|p| !live_by_id.contains_key(p.id.as_str())).count(),
        "tvlWithin5Pct": tvl_close,
        "apyWithin10Pct": apy_close,
        "examplesMissing": missing,
        "examplesApyDiffers": differ,
    })
}
