//! Full live Token Scan engine in Rust (`token_scan`):
//! Fetches market, pool, 60-day OHLCV, recent swap flow, holder concentration & cohorts,
//! contract security, and fleet/history comparisons from keyless public APIs + existing keys
//! (DexScreener, GeckoTerminal, Blockscout, Ethplorer, GoPlus, Jupiter, Solana RPC). Other tokens are compared with our own scans of the last 90 days.
//!
//! Nothing is fabricated: any source that does not cover a chain degrades cleanly to `null`/omitted.

use crate::tools::{bad, opt_bool, opt_str, Ctx, ToolError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, RwLock};
use std::time::{Duration, Instant};

const UA: &str = "curl/8.4.0";

fn is_burn(a: &str) -> bool {
    let al = a.to_lowercase();
    al == "0x0000000000000000000000000000000000000000"
        || al == "0x000000000000000000000000000000000000dead"
        || al == "0xdead000000000000000042069420694206942069"
        || (al.ends_with("dead") && al.trim_start_matches("0x").trim_start_matches('0').len() <= 4)
}

fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn clamp01(x: f64) -> f64 {
    x.clamp(0.0, 1.0)
}

fn r2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

fn r4(x: f64) -> f64 {
    (x * 10_000.0).round() / 10_000.0
}

pub fn letter_for(score: f64) -> &'static str {
    if score >= 85.0 {
        "A"
    } else if score >= 70.0 {
        "B"
    } else if score >= 55.0 {
        "C"
    } else if score >= 40.0 {
        "D"
    } else {
        "F"
    }
}

#[derive(Clone, Copy)]
pub struct ChainSpec {
    pub id: i64,
    pub name: &'static str,
    pub slug: &'static str,
    pub dex: &'static str,
    pub gecko: &'static str,
    pub blockscout_host: Option<&'static str>,
    pub blockscout_pro: bool,
    pub explorer: &'static str,
}

pub const CHAINS: &[ChainSpec] = &[
    ChainSpec { id: 1, name: "Ethereum", slug: "ethereum", dex: "ethereum", gecko: "eth", blockscout_host: Some("https://eth.blockscout.com"), blockscout_pro: true, explorer: "https://eth.blockscout.com" },
    ChainSpec { id: 8453, name: "Base", slug: "base", dex: "base", gecko: "base", blockscout_host: Some("https://base.blockscout.com"), blockscout_pro: false, explorer: "https://base.blockscout.com" },
    ChainSpec { id: 4663, name: "Robinhood Chain", slug: "robinhood", dex: "robinhood", gecko: "robinhood", blockscout_host: Some("https://robinhoodchain.blockscout.com"), blockscout_pro: true, explorer: "https://robinhoodchain.blockscout.com" },
    ChainSpec { id: 42161, name: "Arbitrum", slug: "arbitrum", dex: "arbitrum", gecko: "arbitrum", blockscout_host: Some("https://arbitrum.blockscout.com"), blockscout_pro: true, explorer: "https://arbitrum.blockscout.com" },
    ChainSpec { id: 10, name: "Optimism", slug: "optimism", dex: "optimism", gecko: "optimism", blockscout_host: Some("https://optimism.blockscout.com"), blockscout_pro: true, explorer: "https://optimism.blockscout.com" },
    ChainSpec { id: 56, name: "BNB Chain", slug: "bnb", dex: "bsc", gecko: "bsc", blockscout_host: None, blockscout_pro: false, explorer: "https://bscscan.com" },
    ChainSpec { id: 137, name: "Polygon", slug: "polygon", dex: "polygon", gecko: "polygon_pos", blockscout_host: Some("https://polygon.blockscout.com"), blockscout_pro: false, explorer: "https://polygon.blockscout.com" },
    ChainSpec { id: 130, name: "Unichain", slug: "unichain", dex: "unichain", gecko: "unichain", blockscout_host: Some("https://unichain.blockscout.com"), blockscout_pro: false, explorer: "https://unichain.blockscout.com" },
    ChainSpec { id: 0, name: "Solana", slug: "solana", dex: "solana", gecko: "solana", blockscout_host: None, blockscout_pro: false, explorer: "https://solscan.io" },
];

pub fn chain_spec(input: &str) -> Option<&'static ChainSpec> {
    let s = input.trim().to_lowercase();
    if s == "sol" || s == "solana" {
        return CHAINS.iter().find(|c| c.slug == "solana");
    }
    if s == "bsc" || s == "bnbchain" || s == "bnb chain" || s == "56" {
        return CHAINS.iter().find(|c| c.id == 56);
    }
    if s == "eth" || s == "mainnet" || s == "1" {
        return CHAINS.iter().find(|c| c.id == 1);
    }
    if s == "robinhoodchain" || s == "robinhood chain" || s == "4663" {
        return CHAINS.iter().find(|c| c.id == 4663);
    }
    CHAINS.iter().find(|c| c.slug == s || c.dex == s || c.name.to_lowercase() == s || (c.id > 0 && c.id.to_string() == s))
}

// ── In-memory scan cache, history, and fleet stats ──────────────────────────

#[derive(Clone, Serialize, Deserialize)]
pub struct HistoryPoint {
    pub at: i64,
    pub score: f64,
    pub holders: Option<u64>,
    pub top10_share: Option<f64>,
    pub liquidity_usd: f64,
    pub market_cap_usd: Option<f64>,
    pub volume_24h_usd: f64,
    pub signals: Vec<String>,
    pub stance: String,
    pub pillars: HashMap<String, f64>,
}

struct CacheEntry {
    at: Instant,
    data: Value,
}

static SCAN_CACHE: LazyLock<RwLock<HashMap<String, CacheEntry>>> = LazyLock::new(Default::default);
static SCAN_HISTORY: LazyLock<RwLock<HashMap<String, Vec<HistoryPoint>>>> = LazyLock::new(Default::default);
/// The complete scans of the last 24 hours, by "chainSlug:token", in the shape of the `grade` column (`grade_row`).
static GRADES: LazyLock<RwLock<HashMap<String, Value>>> = LazyLock::new(Default::default);
/// The newest complete scan of every token in the last 90 days, from Postgres, kept 5 minutes.
static FLEET: LazyLock<RwLock<Option<(Instant, std::sync::Arc<HashMap<String, Value>>)>>> = LazyLock::new(Default::default);
/// A scan speaks for its token this long.
const GRADE_MS: i64 = 86_400_000;
/// Self-built free Smart Money registry: keyed by "chainSlug:wallet" -> (wins, losses, realized_pnl_usd).
static SMART_MONEY: LazyLock<RwLock<HashMap<String, (u64, u64, f64)>>> = LazyLock::new(Default::default);

const CACHE_TTL: Duration = Duration::from_secs(15 * 60);

async fn get_json(http: &reqwest::Client, url: &str) -> Option<Value> {
    for attempt in 0..2 {
        let r = http.get(url).header("user-agent", UA).header("accept", "application/json").timeout(Duration::from_secs(10)).send().await;
        match r {
            Ok(resp) if resp.status().is_success() => return resp.json().await.ok(),
            Ok(resp) if resp.status().as_u16() == 429 && attempt == 0 => {
                tokio::time::sleep(Duration::from_millis(800)).await;
            }
            _ => return None,
        }
    }
    None
}

/// Until when the key is left alone after its host refused it: a used up month stays used up.
static GECKO_KEY_REST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// GeckoTerminal's data: with our key when that works, else its open API, so a used up key costs no part of a scan.
async fn gecko_json(http: &reqwest::Client, path: &str) -> Option<Value> {
    let rests = GECKO_KEY_REST.lock().unwrap().is_some_and(|t| t > std::time::Instant::now());
    if let Some(k) = std::env::var("COINGECKO_API_KEY").ok().filter(|s| !rests && !s.trim().is_empty()) {
        let pro = std::env::var("COINGECKO_PLAN").ok().as_deref() == Some("pro");
        let (host, name) = if pro { ("pro-api.coingecko.com", "x-cg-pro-api-key") } else { ("api.coingecko.com", "x-cg-demo-api-key") };
        match http.get(format!("https://{host}/api/v3/onchain{path}")).header("user-agent", UA).header("accept", "application/json").header(name, k).timeout(Duration::from_secs(10)).send().await {
            Ok(r) if r.status().is_success() => return r.json().await.ok(),
            Ok(r) if matches!(r.status().as_u16(), 401 | 403 | 429) => *GECKO_KEY_REST.lock().unwrap() = Some(std::time::Instant::now() + Duration::from_hours(6)),
            _ => {}
        }
    }
    for attempt in 0..2 {
        match http.get(format!("https://api.geckoterminal.com/api/v2{path}")).header("user-agent", UA).header("accept", "application/json").timeout(Duration::from_secs(10)).send().await {
            Ok(r) if r.status().is_success() => return r.json().await.ok(),
            Ok(r) if r.status().as_u16() == 429 && attempt == 0 => tokio::time::sleep(Duration::from_millis(1500)).await,
            _ => return None,
        }
    }
    None
}

/// Fetch Blockscout token info + up to 4 pages of holders (200 holders) for concentration, top wallets & cohorts.
async fn fetch_blockscout_holders(http: &reqwest::Client, spec: &ChainSpec, token: &str) -> Option<(Value, Vec<Value>)> {
    let pro_key = crate::keys::get("BLOCKSCOUT_API_KEY");
    let (base, qs_amp, qs_q) = if spec.blockscout_pro && pro_key.is_some() {
        let k = pro_key.unwrap();
        (format!("https://api.blockscout.com/{}/api/v2/tokens/{token}", spec.id), format!("&apikey={k}"), format!("?apikey={k}"))
    } else if let Some(host) = spec.blockscout_host {
        (format!("{host}/api/v2/tokens/{token}"), String::new(), String::new())
    } else {
        return None;
    };

    let info_url = format!("{base}{qs_q}");
    let holders_url = format!("{base}/holders{qs_q}");
    let (info, page1) = futures::join!(get_json(http, &info_url), get_json(http, &holders_url));
    let info = info?;
    let mut items: Vec<Value> = page1.as_ref().and_then(|p| p["items"].as_array()).cloned().unwrap_or_default();
    let mut next = page1.as_ref().and_then(|p| p["next_page_params"].as_object()).cloned();

    // Up to 3 extra pages (200 holders total) so Whale/Dolphin/Lobster cohorts & ranks 51-100 are accurate.
    for _ in 0..3 {
        let Some(params) = next.take() else { break };
        if params.is_empty() {
            break;
        }
        let q: String = params
            .iter()
            .map(|(k, v)| {
                let vs = match v {
                    Value::String(s) => s.clone(),
                    _ => v.to_string(),
                };
                format!("{k}={}", pct_encode(&vs))
            })
            .collect::<Vec<_>>()
            .join("&");
        let url = format!("{base}/holders?{q}{qs_amp}");
        let Some(pg) = get_json(http, &url).await else { break };
        let more = pg["items"].as_array().cloned().unwrap_or_default();
        if more.is_empty() {
            break;
        }
        items.extend(more);
        next = pg["next_page_params"].as_object().cloned();
    }
    Some((info, items))
}

async fn fetch_ethplorer_holders(http: &reqwest::Client, token: &str) -> Option<(Value, Vec<Value>)> {
    let info_url = format!("https://api.ethplorer.io/getTokenInfo/{token}?apiKey=freekey");
    let list_url = format!("https://api.ethplorer.io/getTopTokenHolders/{token}?apiKey=freekey&limit=100");
    let (info, list) = futures::join!(get_json(http, &info_url), get_json(http, &list_url));
    let info = info.filter(|v| v.get("error").is_none())?;
    let list = list.filter(|v| v.get("error").is_none())?;
    let bs_like_info = json!({
        "symbol": info["symbol"],
        "name": info["name"],
        "decimals": info["decimals"],
        "total_supply": info["totalSupply"],
        "holders_count": info["holdersCount"],
    });
    let holders: Vec<Value> = list["holders"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|h| {
            let addr = h["address"].as_str()?;
            let val = h["rawBalance"].as_str().map(String::from).or_else(|| h["balance"].as_f64().map(|x| format!("{x:.0}")))?;
            Some(json!({ "address": { "hash": addr, "is_contract": false }, "value": val }))
        })
        .collect();
    Some((bs_like_info, holders))
}

/// The newest complete scan of every token in the last 90 days. Days from before scans were marked complete count too.
async fn stored_fleet(db: Option<&sqlx::PgPool>) -> std::sync::Arc<HashMap<String, Value>> {
    if let Ok(g) = FLEET.read()
        && let Some((at, v)) = g.as_ref()
        && at.elapsed() < Duration::from_secs(300)
    {
        return v.clone();
    }
    let Some(pool) = db else { return Default::default() };
    let since = chrono::Utc::now().timestamp() - 90 * 86_400;
    let read = sqlx::query_as::<_, (String, Value)>(
        "SELECT DISTINCT ON (chain, token) chain || ':' || token, coalesce(grade, jsonb_build_object('score', score, 'marketCap', market_cap_usd, 'liquidity', liquidity_usd, 'volume', volume_24h_usd, 'holders', holders, 'top10', top10_share))
         FROM token_scan_daily WHERE updated_at > $1 AND (grade IS NULL OR grade->>'score' IS NOT NULL) ORDER BY chain, token, day DESC",
    )
    .bind(since)
    .fetch_all(pool);
    // The scan does not wait for its comparison.
    match tokio::time::timeout(Duration::from_secs(3), read).await {
        Ok(Ok(rows)) => {
            let v = std::sync::Arc::new(rows.into_iter().collect::<HashMap<_, _>>());
            if let Ok(mut g) = FLEET.write() {
                *g = Some((Instant::now(), v.clone()));
            }
            v
        }
        _ => FLEET.read().ok().and_then(|g| g.as_ref().map(|x| x.1.clone())).unwrap_or_default(),
    }
}

fn grade_of_row(token: &str, g: &Value) -> Option<crate::pools::TokenGrade> {
    let at = g["at"].as_f64().filter(|at| chrono::Utc::now().timestamp_millis() - (*at as i64) < GRADE_MS)?;
    Some(crate::pools::TokenGrade {
        token: token.to_string(),
        symbol: g["symbol"].as_str().unwrap_or("").to_string(),
        score: Some(g["score"].as_f64()?),
        flags: g["flags"].as_array().map(|f| f.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
        honeypot: g["honeypot"] == true,
        scanned_at: at,
        proxy: g["proxy"] == true,
        lp_locked_pct: g["lpLockedPct"].as_f64(),
    })
}

/// The token's complete scan of the last 24 hours that this server ran itself, without waiting for anything.
pub fn grade_now(chain_id: i64, token: &str) -> Option<crate::pools::TokenGrade> {
    let slug = CHAINS.iter().find(|c| c.id == chain_id)?.slug;
    let token = token.to_lowercase();
    grade_of_row(&token, GRADES.read().ok()?.get(&format!("{slug}:{token}"))?)
}

/// The same from Postgres, for scans from before a restart.
pub async fn grade_stored(db: Option<&sqlx::PgPool>, chain_id: i64, token: &str) -> Option<crate::pools::TokenGrade> {
    let slug = CHAINS.iter().find(|c| c.id == chain_id)?.slug;
    let token = token.to_lowercase();
    let read = sqlx::query_scalar::<_, Value>("SELECT grade FROM token_scan_daily WHERE chain = $1 AND token = $2 AND updated_at > $3 AND grade->>'score' IS NOT NULL ORDER BY day DESC LIMIT 1")
        .bind(slug).bind(&token).bind((chrono::Utc::now().timestamp_millis() - GRADE_MS) / 1000).fetch_optional(db?);
    grade_of_row(&token, &tokio::time::timeout(Duration::from_secs(2), read).await.ok()?.ok()??)
}

fn num_val(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

fn rank_of(sorted: &[f64], v: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let mut below = 0usize;
    let mut equal = 0usize;
    for &x in sorted {
        if x < v {
            below += 1;
        } else if (x - v).abs() < 1e-12 {
            equal += 1;
        }
    }
    Some(r2(((below as f64 + equal as f64 / 2.0) / sorted.len() as f64) * 100.0))
}

fn percentile_band(mut vals: Vec<f64>) -> Option<Value> {
    if vals.is_empty() {
        return None;
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let at = |p: f64| -> f64 {
        let idx = ((vals.len() - 1) as f64 * p).round() as usize;
        r2(vals[idx.min(vals.len() - 1)])
    };
    Some(json!({ "p25": at(0.25), "median": at(0.5), "p75": at(0.75) }))
}

/// Every other token's numbers, to rank one against: the stored scans, with what this server scanned since on top.
fn build_fleet(stored: &HashMap<String, Value>) -> Value {
    let mut by: HashMap<String, Value> = stored.clone();
    if let Ok(hist) = SCAN_HISTORY.read() {
        for (k, rows) in hist.iter() {
            if let Some(l) = rows.last() {
                by.insert(k.clone(), json!({ "score": l.score, "marketCap": l.market_cap_usd, "liquidity": l.liquidity_usd, "volume": l.volume_24h_usd, "holders": l.holders, "top10": l.top10_share, "pillars": l.pillars }));
            }
        }
    }
    let mut sorted: HashMap<&str, Vec<f64>> = HashMap::new();
    for k in ["score", "marketCap", "liquidity", "volume", "holders", "top10"] {
        let mut v: Vec<f64> = by.values().filter_map(|t| t[k].as_f64()).collect();
        v.sort_by(|a, b| a.total_cmp(b));
        sorted.insert(k, v);
    }
    let mut pillars: HashMap<&String, Vec<f64>> = HashMap::new();
    for (k, v) in by.values().filter_map(|t| t["pillars"].as_object()).flatten() {
        if let Some(x) = v.as_f64() {
            pillars.entry(k).or_default().push(x);
        }
    }
    let pillars: Map<String, Value> = pillars.into_iter().filter_map(|(k, v)| Some((k.clone(), percentile_band(v)?))).collect();
    json!({ "n": sorted["score"].len(), "scoreBand": percentile_band(sorted["score"].clone()), "pillars": pillars, "sorted": sorted })
}

/// LP V3 math for range earnings & 30-day backtest (mirrors convex/tokenScanConfig.ts).
fn range_math(lo: f64, hi: f64, concentrated: bool) -> (f64, f64, f64, f64, f64) {
    let a = if concentrated { (1.0 + lo).max(1e-6) } else { 1e-9 };
    let b = if concentrated { (1.0 + hi).max(a + 1e-6) } else { 1e9 };
    let sa = a.sqrt();
    let sb = b.sqrt();
    let x = 1.0 - 1.0 / sb;
    let y = 1.0 - sa;
    let mult = if concentrated {
        let denom = (2.0 - sa - 1.0 / sb).max(1e-6);
        2.0 / denom
    } else {
        1.0
    };
    (a, b, x, y, mult)
}

fn lp_at(q: f64, a: f64, b: f64) -> f64 {
    let sa = a.sqrt();
    let sb = b.sqrt();
    if q <= a {
        (1.0 / sa - 1.0 / sb) * q
    } else if q >= b {
        sb - sa
    } else {
        2.0 * q.sqrt() - sa - q / sb
    }
}

fn compute_backtest(history: &[(i64, f64)], volumes: &[(i64, f64)], lo_pct: f64, hi_pct: f64, fee_pct: f64, liq_usd: f64, vol24h: f64, concentrated: bool) -> Option<Value> {
    if history.len() < 7 || !(liq_usd > 0.0) || !(fee_pct > 0.0) {
        return None;
    }
    let slice = if history.len() > 30 { &history[history.len() - 30..] } else { history };
    let deposit = 1000.0;
    let lo = lo_pct / 100.0;
    let hi = hi_pct / 100.0;
    let (a, b, x, y, mult) = range_math(lo, hi, concentrated);
    let (_, _, _, _, ref_mult) = range_math(-0.3, 0.3, true);
    let boost = if concentrated { mult / ref_mult } else { 1.0 };
    let start = lp_at(1.0, a, b).max(1e-9);
    let hold_start = (x + y).max(1e-9);
    let vol_by: HashMap<i64, f64> = volumes.iter().copied().collect();
    let p0 = slice[0].1;
    let mut fees = 0.0;
    let mut days_in = 0usize;
    let mut series = Vec::with_capacity(slice.len());
    for &(ts, close) in slice {
        let q = close / p0;
        let inside = q >= 1.0 + lo && q <= 1.0 + hi;
        let day_vol = vol_by.get(&ts).copied().filter(|&v| v > 0.0).unwrap_or(vol24h);
        if inside {
            days_in += 1;
            fees += deposit * (day_vol * (fee_pct / 100.0) / liq_usd) * boost;
        }
        let lp_val = deposit * (lp_at(q, a, b) / start) + fees;
        let hold_val = deposit * ((x * q + y) / hold_start);
        series.push(json!({ "at": ts, "lp": r2(lp_val), "hold": r2(hold_val) }));
    }
    let q_end = slice.last()?.1 / p0;
    let position = deposit * (lp_at(q_end, a, b) / start);
    let hold = deposit * ((x * q_end + y) / hold_start);
    let total = position + fees;
    Some(json!({
        "deposit": deposit,
        "days": slice.len(),
        "daysIn": days_in,
        "inRangePct": r2(days_in as f64 / slice.len() as f64 * 100.0),
        "fees": r2(fees),
        "position": r2(position),
        "total": r2(total),
        "hold": r2(hold),
        "vsHold": r2(total - hold),
        "priceMovePct": r2((q_end - 1.0) * 100.0),
        "series": series,
    }))
}

pub(crate) const GOPLUS_FLAGS: &[(&str, &str, &str)] = &[
    ("is_mintable", "Owner can mint more tokens", "1"),
    ("hidden_owner", "Has a hidden owner", "1"),
    ("can_take_back_ownership", "Ownership can be taken back", "1"),
    ("owner_change_balance", "Owner can change balances", "1"),
    ("transfer_pausable", "Transfers can be paused", "1"),
    ("is_blacklisted", "Wallets can be blacklisted", "1"),
    ("slippage_modifiable", "Tax can be changed by the owner", "1"),
    ("selfdestruct", "Contract can self destruct", "1"),
    ("is_open_source", "Contract source is not verified", "0"),
];

/// Tool definition for MCP & REST.
pub fn definitions(read: &Value) -> Vec<Value> {
    vec![json!({
        "name": "token_scan",
        "title": "Full token analytics & safety scan",
        "description": "Comprehensive live token scan across EVM and Solana: grade (0-100, A-F) with 5 weighted pillars vs fleet median, percentile ranks, market cap/FDV/liquidity/volume, 60-day price & volume history, hourly buy/sell DEX netflow and biggest trades, supply concentration (Top 10 / 11-50 / 51-100 / pools), holder cohorts (Whale/Dolphin/Lobster/Shrimp), top 10 wallets, GoPlus/Jupiter contract security, signals, what changed since last scan, and LP range plan + 30-day backtest. answer is the short verdict (good, careful, bad, or unknown when something could not be read), points are the warnings in plain words, worst first, then the good points, read says which sources answered. Read only.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "chain": { "type": "string", "description": "Chain name or ID (ethereum, base, bnb, arbitrum, optimism, polygon, robinhood, unichain, solana). Left out: the chain where the token has the most money in pools." },
                "token": { "type": "string", "description": "Token 0x address (or Solana mint), or symbol." },
                "refresh": { "type": "boolean", "description": "Bypass the 15-minute cache to fetch fresh live data." }
            },
            "required": ["token"]
        },
        "annotations": read
    })]
}

/// Where a token given without a chain lives: the chain with the most money in its pools. A name is looked up first.
async fn find_home(tok: &str, ctx: &Ctx<'_>) -> Result<(&'static ChainSpec, String), ToolError> {
    let solana = crate::solana::is_address(tok) && !tok.starts_with("0x");
    if solana {
        return Ok((chain_spec("solana").ok_or_else(|| bad("Solana is not set up"))?, tok.into()));
    }
    let is_evm = tok.len() == 42 && tok.starts_with("0x") && tok[2..].chars().all(|c| c.is_ascii_hexdigit());
    if !is_evm {
        let mut q = Map::new();
        q.insert("query".into(), json!(tok));
        q.insert("quick".into(), json!(true));
        let found = crate::swap::find_token(&q, ctx.http, ctx.tokens, ctx.snap).await?;
        let want = tok.trim_start_matches('$');
        return found["tokens"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|t| t["symbol"].as_str().is_some_and(|s| s.trim_start_matches('$').eq_ignore_ascii_case(want)) || t["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(want)))
            .find_map(|t| Some((chain_spec(t["chain"].as_str()?)?, t["address"].as_str()?.to_string())))
            .ok_or_else(|| ToolError(format!("No token named \"{tok}\" found. Paste its address.")));
    }
    let mut depth: HashMap<&'static str, f64> = HashMap::new();
    let seen = get_json(ctx.http, &format!("https://api.dexscreener.com/latest/dex/tokens/{tok}")).await;
    for p in seen.as_ref().and_then(|v| v["pairs"].as_array()).into_iter().flatten() {
        if let Some(c) = p["chainId"].as_str().and_then(|c| CHAINS.iter().find(|x| x.dex == c)) {
            *depth.entry(c.slug).or_default() += p["liquidity"]["usd"].as_f64().unwrap_or(0.0);
        }
    }
    for p in &ctx.snap.pools {
        if p.tokens().iter().any(|t| t.eq_ignore_ascii_case(tok)) && let Some(c) = CHAINS.iter().find(|x| p.chain_id.map(|i| i as i64) == Some(x.id)) {
            let d = depth.entry(c.slug).or_default();
            *d = d.max(p.tvl());
        }
    }
    let best = depth.into_iter().max_by(|a, b| a.1.total_cmp(&b.1)).and_then(|(c, _)| chain_spec(c));
    best.map(|c| (c, tok.to_string())).ok_or_else(|| ToolError(if seen.is_some() { "No token with a pool found at this address. Choose its network to check it anyway.".into() } else { "The token data could not be read just now. Try again in a minute.".into() }))
}

/// A score against the middle half of all scanned tokens.
fn versus(score: f64, band: &Value) -> Option<&'static str> {
    let (lo, hi) = (band["p25"].as_f64()?, band["p75"].as_f64()?);
    Some(if score > hi { "better" } else if score < lo { "worse" } else { "same" })
}

/// Really no owner: the zero or dead address, nothing hidden, no way back, and no sign of another admin (a proxy, a mint,
/// a tax or balances that can be changed). Anything not known counts as an owner.
fn owner_gone(g: &Value) -> bool {
    let no = |k: &str| g[k].as_str() == Some("0");
    g["owner_address"].as_str().is_some_and(|a| !a.is_empty() && is_burn(&a.to_lowercase()))
        && ["hidden_owner", "can_take_back_ownership", "is_proxy", "is_mintable", "slippage_modifiable", "owner_change_balance"].iter().all(|k| no(k))
}

/// Can the money in the pools carry this market cap? Only a cap over $100,000 on less than $1,000 of liquidity, a
/// thousand times less than the cap, is marked: honest exchange coins go down to about $3,000 (LEO), so the ratio alone
/// says nothing. Tokenized stocks and funds get their value elsewhere and are never marked.
fn cap_reliable(cap: f64, liquidity: f64, real_asset: bool) -> bool {
    real_asset || cap < 100_000.0 || liquidity >= 1_000.0 || cap <= liquidity * 1_000.0
}

/// One signal in the words of a person, and how much it matters: `serious`, `care` or `good`. `owner_gone`: nobody can use
/// the contract's owner powers any more. A text without an entry here is shown as it is, never dropped.
fn plain(tone: &str, text: &str, owner_gone: bool) -> (&'static str, String) {
    let l = text.to_lowercase();
    let has = |k: &str| l.contains(k);
    let powers = if owner_gone { "care" } else { "serious" };
    let words: Option<(&'static str, &str)> = if has("cannot be sold") { Some(("serious", "It cannot be sold")) }
        else if has("honeypot tokens before") { Some(("serious", "Its creator made tokens that could not be sold")) }
        else if has("no liquid market") { Some(("serious", "It has no market to sell in")) }
        else if has("change balances") { Some(("serious", "The owner can change how many you hold")) }
        else if has("hidden owner") { Some(("serious", "Its real owner is hidden")) }
        else if has("can be taken back") { Some(("serious", "The old owner can take control again")) }
        else if has("self destruct") { Some(("serious", "The contract can be deleted")) }
        else if has("not verified") { Some(("serious", "Its code is not public")) }
        else if has("tax can be changed") { Some((powers, "The owner can raise the tax")) }
        else if has("can be paused") { Some((powers, "Transfers can be stopped")) }
        else if has("freeze authority") { Some(("serious", "Your tokens can be frozen")) }
        else if has("blacklisted") { Some(("care", "Wallets can be blocked")) }
        else if has("can mint more") || has("mint authority") { Some(("care", "More tokens can be created")) }
        else if has("can be changed") { Some(("care", "The code can still be changed")) }
        else if has("of liquidity") { Some(("serious", "Very little money in its pools")) }
        else if has("thin liquidity") { Some(("care", "Little money in its pools")) }
        else if has("deep liquidity") { Some(("good", "Plenty of money in its pools")) }
        else if has("spread out") { Some(("good", "Spread over many wallets")) }
        else if has("top 10 wallets hold") { Some(if tone == "bad" { ("serious", "Ten wallets hold most of it") } else { ("care", "Ten wallets hold a large part") }) }
        else if has("top holders own") { Some(("serious", "A few wallets hold most of it")) }
        else if has("may be bots") { Some(("care", "Much of the trading may be bots")) }
        else if has("barely traded") { Some(("care", "Almost nobody traded it today")) }
        else if has("sellers lead") { Some(("care", "Many more sells than buys today")) }
        else if has("buyers lead") { Some(("good", "More buys than sells today")) }
        else if has("two sided") { Some(("good", "Buys and sells are even today")) }
        else if has("holders since") { Some(("care", "Holders are leaving")) }
        else if has("price down") { Some(("care", "The price fell hard today")) }
        else if has("price up") { Some(("care", "The price jumped today, jumps often fade")) }
        else { None };
    if let Some((lv, w)) = words {
        return (lv, w.into());
    }
    let lv = match tone { "bad" => "serious", "good" => "good", _ => "care" };
    let mut c = text.chars();
    (lv, c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default())
}

/// The short list a person reads: every warning in plain words, worst first, then what is good. Nothing twice.
pub(crate) fn points_of(signals: &[(&str, String)], safety: &Value, read: &Value, before: Option<&[String]>, days_old: Option<i64>) -> Vec<Value> {
    let det = &safety["details"];
    let flags: Vec<&str> = safety["flags"].as_array().into_iter().flatten().filter_map(|f| f.as_str()).collect();
    let gone = det["ownerGone"] == true;
    // Powers in the code that nobody is left to use: one line that names them all, in place of "The owner can".
    let asleep: Vec<&str> = [("can be paused", "stop transfers"), ("blacklisted", "block wallets")].iter().filter(|(k, _)| gone && flags.iter().any(|f| f.contains(k))).map(|x| x.1).collect();
    let sleeps = |t: &str| gone && (t.contains("can be paused") || t.contains("blacklisted"));
    let mut out: Vec<(&'static str, String, bool)> = Vec::new();
    let mut add = |lv: &'static str, text: String, new: bool| {
        match out.iter_mut().find(|o| o.1 == text) {
            Some(o) if lv == "serious" => o.0 = lv,
            Some(_) => {}
            None => out.push((lv, text, new)),
        }
    };
    let tax = |k: &str| safety[k].as_f64().unwrap_or(0.0);
    let (buy, sell) = (tax("buyTaxPct"), tax("sellTaxPct"));
    if buy > 0.0 || sell > 0.0 {
        let words = match (buy > 0.0, sell > 0.0) { (true, true) => format!("Buying costs {buy:.0}% tax, selling {sell:.0}%"), (true, _) => format!("Buying costs {buy:.0}% tax"), _ => format!("Selling costs {sell:.0}% tax") };
        add(if buy.max(sell) >= 10.0 { "serious" } else { "care" }, words, false);
    }
    if let Some(d) = days_old.filter(|d| *d < 7) {
        add("care", if d < 1 { "It started trading today".into() } else { "It is less than a week old".into() }, false);
    }
    for (tone, text) in signals.iter().filter(|(_, t)| !(buy > 0.0 || sell > 0.0) || !(t.starts_with("Sell tax") || t.starts_with("Trades are taxed"))).filter(|(_, t)| !sleeps(t)) {
        let (lv, words) = plain(tone, text, gone);
        add(lv, words, lv != "good" && before.is_some_and(|b| !b.contains(text)));
    }
    // A flag of the security check is a warning even when no signal was made of it.
    if !asleep.is_empty() { add("care", format!("Its code can {}, but it has no owner", asleep.join(" or ")), false); }
    for f in flags.iter().filter(|f| !sleeps(f)) {
        let (lv, words) = plain("warn", f, gone);
        add(lv, words, false);
    }
    if safety["honeypot"] == true { add("serious", "It cannot be sold".into(), false); }
    if read["sellTest"] == true && safety["honeypot"] != true && safety["sellTaxPct"] == 0.0 && safety["buyTaxPct"] == 0.0 { add("good", "It can be sold, with no tax".into(), false); }
    if gone && asleep.is_empty() { add("good", "Nobody controls the contract".into(), false); }
    if det["openSource"] == true { add("good", "Its code is public".into(), false); }
    if det["lpLockedPct"].as_f64().is_some_and(|x| x >= 0.5) { add("good", "Most of the pool money is locked".into(), false); }
    if safety["source"] == "Jupiter" && safety["checked"] == true {
        if safety["freezeAuthority"].is_null() { add("good", "Nobody can freeze your tokens".into(), false); }
        if safety["mintAuthority"].is_null() { add("good", "No more tokens can be created".into(), false); }
    }
    out.sort_by_key(|o| match o.0 { "serious" => 0, "care" => 1, _ => 2 });
    out.into_iter().map(|(lv, text, new)| json!({ "level": lv, "text": text, "new": new })).collect()
}

/// "Is it safe to buy?" in one line. What could not be read is said, and never counts as safe.
pub(crate) fn answer_of(points: &[Value], read: &Value, score: f64) -> Value {
    let is = |t: &str| points.iter().any(|p| p["text"] == t);
    let tax = points.iter().any(|p| p["level"] == "serious" && p["text"].as_str().is_some_and(|t| t.contains("% tax") || t.starts_with("Sell tax")));
    let bad = tax || score < 40.0 || ["It cannot be sold", "Its creator made tokens that could not be sold", "It has no market to sell in", "The owner can change how many you hold", "Very little money in its pools"].iter().any(|t| is(t));
    let missing: Vec<&str> = [("contract", "the contract"), ("sellTest", "if it can be sold"), ("pools", "its pools"), ("holders", "who holds it")].iter().filter(|(k, _)| read[*k] == false && !(*k == "sellTest" && read["contract"] == false)).map(|x| x.1).collect();
    let blind = ["contract", "sellTest", "pools"].iter().any(|k| read[*k] == false);
    let (level, text) = if is("It cannot be sold") { ("bad", "You cannot sell this token") }
        else if bad { ("bad", "High risk, better stay away") }
        else if blind { ("unknown", "We could not check it fully") }
        else if score < 70.0 || !missing.is_empty() || points.iter().any(|p| p["level"] == "serious") || ["Little money in its pools", "It started trading today", "It is less than a week old"].iter().any(|t| is(t)) { ("careful", "Be careful with this token") }
        else { ("good", "No serious risks found") };
    let note = match missing.split_last() {
        None => Value::Null,
        Some((one, [])) => json!(format!("We could not read {one}.")),
        Some((last, rest)) => json!(format!("We could not read {} and {last}.", rest.join(", "))),
    };
    json!({ "level": level, "text": text, "missing": missing, "note": note })
}

/// Entry point for `token_scan` tool and `/scan/data` page.
/// A check done in the last minutes, without starting one.
pub fn recent(slug: &str, token: &str) -> Option<Value> {
    let token = if slug == "solana" { token.to_string() } else { token.to_lowercase() };
    SCAN_CACHE.read().ok()?.get(&format!("{slug}:{token}")).filter(|h| h.at.elapsed() < CACHE_TTL).map(|h| h.data.clone())
}

pub async fn token_scan(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let raw_tok = opt_str(a, "token")?.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).ok_or_else(|| bad("token is required"))?;
    let (spec, raw_tok) = match opt_str(a, "chain")?.filter(|c| !c.trim().is_empty()) {
        Some(c) => (chain_spec(&c).ok_or_else(|| bad(format!("Unsupported chain \"{c}\"")))?, raw_tok),
        None => find_home(&raw_tok, ctx).await?,
    };
    let refresh = opt_bool(a, "refresh")?.unwrap_or(false);
    let solana = spec.slug == "solana";

    // Resolve symbol to address if needed.
    let token = if solana {
        if crate::solana::is_address(&raw_tok) {
            raw_tok
        } else {
            let found = crate::jup::find_token(&raw_tok, ctx.http).await?;
            found["tokens"]
                .as_array()
                .and_then(|a| a.first())
                .and_then(|t| t["address"].as_str())
                .map(String::from)
                .ok_or_else(|| ToolError(format!("No Solana token \"{raw_tok}\" found.")))?
        }
    } else if raw_tok.len() == 42 && raw_tok.starts_with("0x") && raw_tok[2..].chars().all(|c| c.is_ascii_hexdigit()) {
        raw_tok.to_lowercase()
    } else {
        crate::swap::resolve_token(ctx.http, ctx.tokens, &raw_tok, &spec.id.to_string()).await?.to_lowercase()
    };

    let cache_key = format!("{}:{}", spec.slug, token);
    if !refresh {
        if let Ok(c) = SCAN_CACHE.read() {
            if let Some(hit) = c.get(&cache_key) {
                if hit.at.elapsed() < CACHE_TTL {
                    return Ok(hit.data.clone());
                }
            }
        }
    }

    let previous = SCAN_HISTORY.read().ok().and_then(|h| h.get(&cache_key).and_then(|v| v.last().cloned()));
    let history_rows: Vec<HistoryPoint> = SCAN_HISTORY.read().ok().and_then(|h| h.get(&cache_key).cloned()).unwrap_or_default();

    // Stage 1: parallel primary fetches (DexScreener pairs, Blockscout/Ethplorer holders, GoPlus / Jupiter) and our own stored scans.
    let ds_url = format!("https://api.dexscreener.com/token-pairs/v1/{}/{}", spec.dex, token);
    let gp_url = format!("https://api.gopluslabs.io/api/v1/token_security/{}?contract_addresses={}", spec.id, token);

    let (pairs_raw, bs_opt, gp_raw, jup_opt, fleet_rows) = futures::join!(
        get_json(ctx.http, &ds_url),
        async {
            if solana {
                None
            } else {
                match fetch_blockscout_holders(ctx.http, spec, &token).await {
                    Some(x) => Some((x, "Blockscout")),
                    None if spec.id == 1 => fetch_ethplorer_holders(ctx.http, &token).await.map(|x| (x, "Ethplorer")),
                    None => None,
                }
            }
        },
        async { if solana { None } else { get_json(ctx.http, &gp_url).await } },
        async { if solana { crate::jup::token_check(&token, ctx.http).await.ok() } else { None } },
        stored_fleet(ctx.index.db.as_ref()),
    );

    let tl = token.to_lowercase();
    let pools_read = pairs_raw.is_some();
    let mut pairs: Vec<Value> = pairs_raw
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter(|p| {
            p["baseToken"]["address"].as_str().is_some_and(|a| a.to_lowercase() == tl)
                || p["quoteToken"]["address"].as_str().is_some_and(|a| a.to_lowercase() == tl)
        })
        .collect();
    crate::pairprice::drop_broken(&mut pairs, &token);
    pairs.sort_by(|a, b| {
        b["liquidity"]["usd"].as_f64().unwrap_or(0.0).total_cmp(&a["liquidity"]["usd"].as_f64().unwrap_or(0.0))
    });

    let deepest_pair = pairs.first().and_then(|p| p["pairAddress"].as_str()).map(String::from);
    let top_pair_addrs: Vec<String> = pairs.iter().take(10).filter_map(|p| p["pairAddress"].as_str().map(String::from)).collect();

    // Stage 2: GeckoTerminal 60d daily OHLCV (top 4 pools for aggregated cross-pool volume), last 300 swaps on deepest pool, pool fee tiers, + Solana top holders / Blockscout recent transfers.
    let ohlcv_pairs: Vec<String> = top_pair_addrs.iter().take(4).cloned().collect();
    let (ohlcv_multi_raw, trades_raw, multi_pools_raw, sol_holders_raw, bs_transfers_raw) = futures::join!(
        async {
            let futs = ohlcv_pairs.iter().map(|pair| {
                let path = format!("/networks/{}/pools/{pair}/ohlcv/day?limit=60&currency=usd&token={token}", spec.gecko);
                async move { gecko_json(ctx.http, &path).await }
            });
            futures::future::join_all(futs).await
        },
        async {
            let pair = deepest_pair.as_deref()?;
            gecko_json(ctx.http, &format!("/networks/{}/pools/{pair}/trades", spec.gecko)).await
        },
        async {
            if top_pair_addrs.is_empty() {
                return None;
            }
            gecko_json(ctx.http, &format!("/networks/{}/pools/multi/{}", spec.gecko, top_pair_addrs.join(","))).await
        },
        async {
            if !solana {
                return None;
            }
            let mut a = Map::new();
            a.insert("token".into(), json!(token));
            a.insert("chain".into(), json!("solana"));
            a.insert("limit".into(), json!(20));
            crate::screen::token_holders(&a, ctx).await.ok()
        },
        async {
            if solana {
                None
            } else {
                fetch_token_transfers(ctx.http, spec, &token).await
            }
        }
    );
    let ohlcv_raw = ohlcv_multi_raw.first().cloned().flatten();
    // No pool, no token contract, no security record: a wallet, a wrong chain, or sources that did not answer.
    let listed = jup_opt.as_ref().is_some_and(|j| j["checked"] != false);
    let in_goplus = gp_raw.as_ref().is_some_and(|g| g["result"][&tl].is_object());
    if pairs.is_empty() && bs_opt.is_none() && !listed && !in_goplus {
        return Err(ToolError(if pools_read { format!("No token found at this address on {}.", spec.name) } else { "The token data could not be read just now. Try again in a minute.".into() }));
    }

    // ── Market data ──
    let as_base = pairs.iter().find(|p| p["baseToken"]["address"].as_str().is_some_and(|a| a.to_lowercase() == tl));
    let top = pairs.first();
    let meta_tok = as_base
        .map(|p| &p["baseToken"])
        .or_else(|| top.map(|p| if p["baseToken"]["address"].as_str().is_some_and(|a| a.to_lowercase() == tl) { &p["baseToken"] } else { &p["quoteToken"] }));

    let bs_info = bs_opt.as_ref().map(|((i, _), _)| i);
    let symbol = meta_tok
        .and_then(|m| m["symbol"].as_str())
        .or_else(|| bs_info.and_then(|i| i["symbol"].as_str()))
        .or_else(|| jup_opt.as_ref().and_then(|j| j["symbol"].as_str()))
        .or_else(|| gp_raw.as_ref().and_then(|g| g["result"][&tl]["token_symbol"].as_str()))
        .unwrap_or("?")
        .to_string();
    let name = meta_tok
        .and_then(|m| m["name"].as_str())
        .or_else(|| bs_info.and_then(|i| i["name"].as_str()))
        .or_else(|| jup_opt.as_ref().and_then(|j| j["name"].as_str()))
        .or_else(|| gp_raw.as_ref().and_then(|g| g["result"][&tl]["token_name"].as_str()))
        .unwrap_or("Unknown token")
        .to_string();

    let mut price_usd = as_base.and_then(|p| num_val(&p["priceUsd"]));
    if price_usd.is_none() {
        if let Some(tp) = top {
            if let (Some(pu), Some(pn)) = (num_val(&tp["priceUsd"]), num_val(&tp["priceNative"])) {
                if pn > 0.0 {
                    price_usd = Some(pu / pn);
                }
            }
        }
    }
    let liquidity_usd: f64 = if !pairs.is_empty() {
        pairs.iter().map(|p| p["liquidity"]["usd"].as_f64().unwrap_or(0.0)).sum()
    } else {
        jup_opt.as_ref().and_then(|j| j["liquidityUsd"].as_f64()).unwrap_or(0.0)
    };
    // Half of the pools' money is this token, so a market cap below that is a wrong supply (DexScreener said $20,136 for a
    // ZEC with $8.9M in pools): the next source is asked, and with none left it stays unknown.
    let real = |x: &f64| *x >= liquidity_usd * 0.4;
    let jup_cap = jup_opt.as_ref().and_then(|j| num_val(&j["marketCapUsd"])).filter(real);
    let market_cap_usd = as_base.and_then(|p| num_val(&p["marketCap"])).filter(real).or(jup_cap);
    let fdv_usd = as_base.and_then(|p| num_val(&p["fdv"])).filter(real).or(market_cap_usd);
    let volume_24h_usd: f64 = pairs.iter().map(|p| p["volume"]["h24"].as_f64().unwrap_or(0.0)).sum();
    let ch = |w: &str| as_base.and_then(|p| p["priceChange"][w].as_f64());
    let change = json!({ "h1": ch("h1"), "h6": ch("h6"), "h24": ch("h24") });

    let tx_counts = |w: &str| -> (u64, u64) {
        let mut buys = 0u64;
        let mut sells = 0u64;
        for p in &pairs {
            let is_b = p["baseToken"]["address"].as_str().is_some_and(|a| a.to_lowercase() == tl);
            let b = p["txns"][w]["buys"].as_u64().unwrap_or(0);
            let s = p["txns"][w]["sells"].as_u64().unwrap_or(0);
            if is_b {
                buys += b;
                sells += s;
            } else {
                buys += s;
                sells += b;
            }
        }
        (buys, sells)
    };
    let (buys24, sells24) = tx_counts("h24");
    let (buys1h, sells1h) = tx_counts("h1");
    let flow_total = buys24 + sells24;
    let buy_share = if flow_total > 0 { buys24 as f64 / flow_total as f64 } else { 0.5 };

    // ── 60d OHLCV price (deepest pool), volume & estimated daily buy/sell netflow (aggregated across top pools) ──
    let parse_candles = |raw: &Value| -> Vec<(i64, f64, f64, f64, f64, f64)> {
        let mut out: Vec<(i64, f64, f64, f64, f64, f64)> = raw["data"]["attributes"]["ohlcv_list"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| {
                let a = r.as_array()?;
                let ts = a.first()?.as_i64()?;
                let open = a.get(1)?.as_f64()?;
                let high = a.get(2)?.as_f64()?;
                let low = a.get(3)?.as_f64()?;
                let close = a.get(4)?.as_f64()?;
                let vol = a.get(5).and_then(|x| x.as_f64()).unwrap_or(0.0);
                (close > 0.0).then_some((ts, open, high, low, close, vol))
            })
            .collect();
        out.sort_by_key(|r| r.0);
        out
    };
    let ohlcv_candles = ohlcv_raw.as_ref().map(parse_candles).unwrap_or_default();
    let mut price_history: Vec<(i64, f64)> = ohlcv_candles.iter().map(|&(t, _, _, _, c, _)| (t, c)).collect();
    let mut volume_history: Vec<(i64, f64)> = ohlcv_candles.iter().map(|&(t, _, _, _, _, v)| (t, v)).collect();
    if price_history.is_empty() && let Ok(c) = SCAN_CACHE.read() && let Some(last) = c.get(&cache_key).filter(|l| l.at.elapsed() < Duration::from_secs(24 * 3600)) {
        // The free source of daily prices is often busy: the days read by an earlier check are still true.
        let old = |k: &str| -> Vec<(i64, f64)> { last.data[k].as_array().into_iter().flatten().filter_map(|x| Some((x.get(0)?.as_i64()?, x.get(1)?.as_f64()?))).collect() };
        price_history = old("history");
        volume_history = old("volumeHistory");
    }
    let mut daily_agg_sets: Vec<Vec<(i64, f64, f64, f64, f64, f64)>> = Vec::new();
    for raw in ohlcv_multi_raw.iter().flatten() {
        let c = parse_candles(raw);
        if !c.is_empty() {
            daily_agg_sets.push(c);
        }
    }
    let daily_netflow_json = build_daily_netflow_multi(&daily_agg_sets);

    // ── Recent swaps flow (hourly buys/sells, running netflow, biggest trades, unique wallets) ──
    let flow_json = trades_raw
        .as_ref()
        .and_then(|v| v["data"].as_array())
        .and_then(|arr| build_flow(&tl, arr));

    // ── Pool fees & best pool ──
    let fee_by: HashMap<String, f64> = multi_pools_raw
        .as_ref()
        .and_then(|v| v["data"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|x| {
            let addr = x["attributes"]["address"].as_str()?.to_lowercase();
            let f = num_val(&x["attributes"]["pool_fee_percentage"]).filter(|&n| n > 0.0)?;
            Some((addr, f))
        })
        .collect();

    let mut pools_out: Vec<Value> = pairs
        .iter()
        .take(10)
        .map(|p| {
            let is_b = p["baseToken"]["address"].as_str().is_some_and(|a| a.to_lowercase() == tl);
            let other = if is_b { &p["quoteToken"] } else { &p["baseToken"] };
            let pair_addr = p["pairAddress"].as_str().unwrap_or("");
            let liq = p["liquidity"]["usd"].as_f64().unwrap_or(0.0);
            let vol = p["volume"]["h24"].as_f64().unwrap_or(0.0);
            let fee = fee_by.get(&pair_addr.to_lowercase()).copied();
            let apr = fee.filter(|_| liq > 0.0).map(|f| (vol * (f / 100.0) / liq) * 365.0);
            json!({
                "pair": pair_addr,
                "dex": p["dexId"].as_str().unwrap_or(""),
                "version": p["labels"].as_array().and_then(|a| a.first()).and_then(|v| v.as_str()),
                "quote": other["symbol"].as_str().unwrap_or("?"),
                "quoteAddress": other["address"].as_str().unwrap_or("").to_lowercase(),
                "liquidityUsd": r2(liq),
                "volume24hUsd": r2(vol),
                "feePct": fee,
                "feeApr": apr.map(r4),
                "url": p["url"].as_str().map(String::from).unwrap_or_else(|| format!("https://dexscreener.com/{}/{}", spec.dex, pair_addr)),
            })
        })
        .collect();

    let deep_liq = pools_out.first().and_then(|p| p["liquidityUsd"].as_f64()).unwrap_or(0.0);
    let liq_floor = f64::max(25_000.0, deep_liq * 0.1);
    let best_pool = pools_out
        .iter()
        .filter(|p| {
            let dex = p["dex"].as_str().unwrap_or("");
            p["feeApr"].as_f64().is_some() && p["liquidityUsd"].as_f64().unwrap_or(0.0) >= liq_floor && dex != "aerodrome" && dex != "velodrome"
        })
        .max_by(|a, b| a["feeApr"].as_f64().unwrap_or(0.0).total_cmp(&b["feeApr"].as_f64().unwrap_or(0.0)))
        .cloned()
        .or_else(|| pools_out.first().cloned());

    // ── Holders, concentration, top wallets & USD cohorts (Shrimp/Lobster/Dolphin/Whale) ──
    let gp = gp_raw.as_ref().and_then(|v| v["result"].get(&tl)).filter(|v| v.is_object());
    let mut pair_set: HashSet<String> = pairs.iter().filter_map(|p| p["pairAddress"].as_str().map(|s| s.to_lowercase())).collect();
    // Cross-reference BTB snapshot LP pools on this chain so Ethplorer fallback also excludes known LP pools.
    for p in &ctx.snap.pools {
        if p.chain_id.map(|c| c as i64) == Some(spec.id) && p.id.starts_with("0x") {
            pair_set.insert(p.id.to_lowercase());
        }
    }
    // Cross-reference GoPlus holder contract flags & tags (helps Ethplorer fallback which omits is_contract).
    let mut gp_contracts: HashSet<String> = HashSet::new();
    let mut gp_tags: HashMap<String, String> = HashMap::new();
    if let Some(arr) = gp.and_then(|g| g["holders"].as_array()) {
        for h in arr {
            if let Some(a) = h["address"].as_str() {
                let al = a.to_lowercase();
                if h["is_contract"].as_u64() == Some(1) || h["is_contract"].as_str() == Some("1") {
                    gp_contracts.insert(al.clone());
                }
                if let Some(tag) = h["tag"].as_str().filter(|s| !s.is_empty()) {
                    gp_tags.insert(al, tag.to_string());
                }
            }
        }
    }

    let mut top10_share: Option<f64> = None;
    let mut in_pools_share: Option<f64> = None;
    let mut burned_share: Option<f64> = None;
    let mut concentration: Option<Value> = None;
    let mut top_holders_out: Vec<Value> = Vec::new();
    let mut cohorts_out: Option<Value> = None;
    let mut holder_source: Option<&str> = None;
    let mut people_holders: Vec<(String, f64, Option<String>, bool)> = Vec::new();
    let mut live_supply: f64 = 0.0;
    let mut token_scale: f64 = 1e18;

    if let Some(((info, rows), src)) = &bs_opt {
        holder_source = Some(*src);
        let supply = num_val(&info["total_supply"]).unwrap_or(0.0);
        let decimals = num_val(&info["decimals"]).unwrap_or(18.0) as i32;
        let scale = 10f64.powi(decimals.clamp(0, 30));
        if supply > 0.0 && !rows.is_empty() {
            let mut pooled = 0.0;
            let mut burned = 0.0;
            let mut people: Vec<(String, f64, Option<String>, bool)> = Vec::new();
            for h in rows {
                let Some(addr) = h["address"]["hash"].as_str() else { continue };
                let al = addr.to_lowercase();
                let val = num_val(&h["value"]).unwrap_or(0.0);
                if is_burn(&al) {
                    burned += val;
                    continue;
                }
                let is_c = h["address"]["is_contract"].as_bool().unwrap_or(false) || gp_contracts.contains(&al);
                let nm = h["address"]["name"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .or_else(|| gp_tags.get(&al).cloned());
                let pool_like = pair_set.contains(&al)
                    || (is_c && nm.as_deref().is_some_and(|n| {
                        let nl = n.to_lowercase();
                        nl.contains("pool") || nl.contains("pair") || nl.contains("vault") || nl.contains("lock") || nl.contains("escrow") || nl.contains("timelock") || nl.contains("treasury") || nl.contains("uniswap")
                    }));
                if pool_like {
                    pooled += val;
                    continue;
                }
                people.push((al, val, nm, is_c));
            }
            let live = (supply - burned).max(1e-9);
            live_supply = live;
            token_scale = scale;
            people_holders = people.clone();
            let sum_range = |from: usize, to: usize| -> f64 { people.iter().skip(from).take(to.saturating_sub(from)).map(|x| x.1).sum() };
            let t10 = sum_range(0, 10) / live;
            let r11_50 = sum_range(10, 50) / live;
            let r51_100 = if people.len() > 50 { sum_range(50, 100) / live } else { 0.0 };
            let pools_s = pooled / live;
            let rest = (1.0 - t10 - r11_50 - r51_100 - pools_s).max(0.0);
            top10_share = Some(r4(t10));
            in_pools_share = Some(r4(pools_s));
            burned_share = Some(r4(burned / supply));
            concentration = Some(json!({
                "top10": r4(t10),
                "r11to50": r4(r11_50),
                "r51to100": r4(r51_100),
                "pools": r4(pools_s),
                "rest": r4(rest),
            }));
            top_holders_out = people
                .iter()
                .take(10)
                .map(|(a, val, nm, c)| {
                    let sh = val / live;
                    let usd_val = price_usd.map(|p| r2((val / scale) * p));
                    json!({ "address": a, "share": r4(sh), "usd": usd_val, "label": nm, "contract": c })
                })
                .collect();

            // Holder cohorts & USD tiers (Whale $100k+, Dolphin $10k-$100k, Lobster $1k-$10k, Shrimp $5-$1k).
            if let Some(px) = price_usd.filter(|&p| p > 0.0) {
                let (mut whale_n, mut whale_usd) = (0u64, 0.0);
                let (mut dolphin_n, mut dolphin_usd) = (0u64, 0.0);
                let (mut lobster_n, mut lobster_usd) = (0u64, 0.0);
                let (mut shrimp_n, mut shrimp_usd) = (0u64, 0.0);
                let (mut gte5, mut gte100, mut gte1k, mut gte10k, mut gte100k) = (0u64, 0u64, 0u64, 0u64, 0u64);
                for (_, val, _, _) in &people {
                    let u = (val / scale) * px;
                    if u >= 5.0 { gte5 += 1; }
                    if u >= 100.0 { gte100 += 1; }
                    if u >= 1_000.0 { gte1k += 1; }
                    if u >= 10_000.0 { gte10k += 1; }
                    if u >= 100_000.0 { gte100k += 1; }
                    if u >= 100_000.0 {
                        whale_n += 1;
                        whale_usd += u;
                    } else if u >= 10_000.0 {
                        dolphin_n += 1;
                        dolphin_usd += u;
                    } else if u >= 1_000.0 {
                        lobster_n += 1;
                        lobster_usd += u;
                    } else if u >= 5.0 {
                        shrimp_n += 1;
                        shrimp_usd += u;
                    }
                }
                let total_h = num_val(&info["holders_count"]).or_else(|| num_val(&info["holders"])).map(|x| x as u64);
                let sampled = total_h.is_some_and(|t| t > rows.len() as u64);
                cohorts_out = Some(json!({
                    "sampledTop": rows.len(),
                    "exact": !sampled,
                    "tiers": { "gte5": gte5, "gte100": gte100, "gte1k": gte1k, "gte10k": gte10k, "gte100k": gte100k },
                    "cohorts": [
                        { "name": "Whale", "range": "$100k+", "wallets": whale_n, "usd": r2(whale_usd) },
                        { "name": "Dolphin", "range": "$10k–$100k", "wallets": dolphin_n, "usd": r2(dolphin_usd) },
                        { "name": "Lobster", "range": "$1k–$10k", "wallets": lobster_n, "usd": r2(lobster_usd) },
                        { "name": "Shrimp", "range": "$5–$1k", "wallets": shrimp_n, "usd": r2(shrimp_usd) },
                    ],
                }));
            }
        }
    } else if let Some(sh) = &sol_holders_raw {
        holder_source = Some("Jupiter / Solana RPC");
        top10_share = sh["concentration"]["topHoldersPct"].as_f64().map(|p| r4(p / 100.0));
        top_holders_out = sh["topHolders"]
            .as_array()
            .into_iter()
            .flatten()
            .take(10)
            .map(|h| {
                let addr = h["owner"].as_str().or_else(|| h["tokenAccount"].as_str()).unwrap_or("");
                let share = h["sharePct"].as_f64().unwrap_or(0.0) / 100.0;
                let usd_val = price_usd.and_then(|p| h["balance"].as_f64().map(|b| r2(b * p)));
                json!({ "address": addr, "share": r4(share), "usd": usd_val, "label": Value::Null, "contract": false })
            })
            .collect();
    } else if let Some(gp_h) = gp.and_then(|g| g["holders"].as_array()).filter(|a| !a.is_empty()) {
        holder_source = Some("GoPlus");
        let (mut pooled, mut burned) = (0.0, 0.0);
        let mut people = Vec::new();
        for h in gp_h {
            let p = num_val(&h["percent"]).unwrap_or(0.0);
            let addr = h["address"].as_str().unwrap_or("").to_lowercase();
            let is_c = h["is_contract"].as_u64() == Some(1) || h["is_contract"].as_str() == Some("1");
            if is_burn(&addr) {
                burned += p;
            } else if is_c {
                pooled += p;
            } else {
                people.push((addr, p));
            }
        }
        let live = (1.0 - burned).max(1e-9);
        top10_share = Some(r4(people.iter().map(|x| x.1).sum::<f64>() / live));
        in_pools_share = Some(r4(pooled / live));
        burned_share = Some(r4(burned));
        top_holders_out = people
            .into_iter()
            .take(10)
            .map(|(a, p)| json!({ "address": a, "share": r4(p / live), "usd": Value::Null, "label": Value::Null, "contract": false }))
            .collect();
    }

    let holders_count: Option<u64> = bs_info
        .and_then(|i| num_val(&i["holders_count"]).or_else(|| num_val(&i["holders"])))
        .or_else(|| gp.and_then(|g| num_val(&g["holder_count"])))
        .or_else(|| jup_opt.as_ref().and_then(|j| num_val(&j["holders"])))
        .map(|n| n.max(0.0) as u64);

    // ── Contract safety (GoPlus on EVM, Jupiter on Solana) ──
    let (safety_json, honeypot, buy_tax, sell_tax, safety_flags, same_creator_hp, creator_pct, owner_pct, is_proxy, safety_checked) = if solana {
        let flags: Vec<String> = jup_opt
            .as_ref()
            .and_then(|j| j["flags"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|f| f.as_str().map(String::from))
            .collect();
        let sj = json!({
            "checked": listed,
            "source": "Jupiter",
            "honeypot": false,
            "buyTaxPct": Value::Null,
            "sellTaxPct": Value::Null,
            "flags": flags,
            "organicScore": jup_opt.as_ref().and_then(|j| j["organicScore"].as_str()),
            "mintAuthority": jup_opt.as_ref().and_then(|j| j["mintAuthority"].as_str()),
            "freezeAuthority": jup_opt.as_ref().and_then(|j| j["freezeAuthority"].as_str()),
        });
        (sj, false, None, None, flags, false, None, None, false, listed)
    } else if let Some(g) = gp {
        let hp = g["is_honeypot"].as_str() == Some("1") || g["cannot_sell_all"].as_str() == Some("1");
        let bt = num_val(&g["buy_tax"]).map(|x| r2(x * 100.0));
        let st = num_val(&g["sell_tax"]).map(|x| r2(x * 100.0));
        let flags: Vec<String> = GOPLUS_FLAGS
            .iter()
            .filter(|(k, _, bad_v)| g[*k].as_str() == Some(*bad_v))
            .map(|(_, l, _)| l.to_string())
            .collect();
        let cp = num_val(&g["creator_percent"]);
        let op = num_val(&g["owner_percent"]);
        let renounced = g["owner_address"].as_str().map(|a| a.is_empty() || is_burn(a));
        let lp_locked = g["lp_holders"].as_array().filter(|a| !a.is_empty()).map(|arr| {
            arr.iter()
                .filter(|h| h["is_locked"].as_u64() == Some(1) || h["is_locked"].as_str() == Some("1") || h["address"].as_str().is_some_and(is_burn))
                .map(|h| num_val(&h["percent"]).unwrap_or(0.0))
                .sum::<f64>()
        });
        let proxy = g["is_proxy"].as_str().map(|s| s == "1");
        let open_src = g["is_open_source"].as_str().map(|s| s == "1");
        let sc_hp = g["honeypot_with_same_creator"].as_str().map(|s| s == "1");
        let sj = json!({
            "checked": true,
            "source": "GoPlus",
            "honeypot": hp,
            "buyTaxPct": bt,
            "sellTaxPct": st,
            "flags": flags,
            "details": {
                "creatorPct": cp,
                "ownerPct": op,
                "ownerRenounced": renounced,
                "ownerGone": owner_gone(g),
                "lpLockedPct": lp_locked.map(r4),
                "proxy": proxy,
                "openSource": open_src,
                "sameCreatorHoneypot": sc_hp,
            }
        });
        (sj, hp, bt, st, flags, sc_hp == Some(true), cp, op, proxy == Some(true), true)
    } else {
        (json!({ "checked": false, "honeypot": false, "buyTaxPct": Value::Null, "sellTaxPct": Value::Null, "flags": [] }), false, None, None, Vec::new(), false, None, None, false, false)
    };

    // ── 5 Weighted Pillars + Score + Caps ──
    let p_safety = if !safety_checked {
        None
    } else if honeypot {
        Some(0.0)
    } else {
        Some((100.0 - f64::min(60.0, sell_tax.unwrap_or(0.0) * 4.0) - f64::min(30.0, buy_tax.unwrap_or(0.0) * 2.0) - (safety_flags.len() as f64) * 12.0).max(0.0).round())
    };
    // Pools that could not be read are not empty pools: no score and no "Only $0" warning, `answer` says what is missing.
    let liq_known = pools_read || liquidity_usd > 0.0;
    let p_depth = liq_known.then(|| if liquidity_usd > 0.0 { (clamp01((liquidity_usd.log10() - 3.0) / 4.0) * 100.0).round() } else { 0.0 });
    let p_spread = top10_share.map(|t| (clamp01((0.9 - t) / 0.6) * 100.0).round());
    let p_holders = holders_count.map(|h| (clamp01(((h.max(1) as f64).log10() - 1.0) / 4.0) * 100.0).round());
    let p_flow = pools_read.then(|| if flow_total == 0 {
        0.0
    } else {
        let activity = (flow_total as f64 / 50.0).min(1.0);
        (clamp01((75.0 + (buy_share - 0.5) * 100.0) / 100.0) * 100.0 * activity + 20.0 * (1.0 - activity)).round()
    });

    let pillars_vec: Vec<(&str, &str, Option<f64>, f64, String)> = vec![
        ("safety", "Safety", p_safety, 0.25, if !safety_checked { "No contract check available on this chain.".into() } else if honeypot { "This token cannot be sold.".into() } else if let Some(f) = safety_flags.first() { f.clone() } else { "No risky contract powers found.".into() }),
        ("depth", "Liquidity", p_depth, 0.25, if !liq_known { "The pools could not be read.".into() } else { format!("{} across {} pool{}.", fmt_usd(liquidity_usd), pairs.len(), if pairs.len() == 1 { "" } else { "s" }) }),
        ("concentration", "Spread", p_spread, 0.20, top10_share.map(|t| format!("Top 10 wallets hold {}%, pools left out.", (t * 100.0).round())).unwrap_or_else(|| "Holder list not available on this chain.".into())),
        ("holders", "Holders", p_holders, 0.10, holders_count.map(|h| format!("{} wallets hold it.", fmt_int(h))).unwrap_or_else(|| "Holder count not available on this chain.".into())),
        ("flow", "Flow", p_flow, 0.20, if !pools_read { "The trades could not be read.".into() } else if flow_total == 0 { "No swaps in the last 24 hours.".into() } else { format!("{} buys and {} sells in 24 hours.", crate::web::thousands(buys24 as u64), crate::web::thousands(sells24 as u64)) }),
    ];

    let mut wsum = 0.0;
    let mut weighted = 0.0;
    let mut pillar_map = HashMap::new();
    for (k, _, sc, w, _) in &pillars_vec {
        if let Some(s) = sc {
            wsum += w;
            weighted += s * w;
            pillar_map.insert((*k).to_string(), *s);
        }
    }
    let mut score = if wsum > 0.0 { (weighted / wsum).round() } else { 0.0 };

    let mut capped: Option<&str> = None;
    let caps: &[(bool, f64, &str)] = &[
        (honeypot, 10.0, "Cannot be sold"),
        (same_creator_hp, 40.0, "Creator has made honeypots before"),
        (sell_tax.unwrap_or(0.0) >= 20.0, 30.0, "Sell tax of 20% or more"),
        (liq_known && liquidity_usd < 10_000.0, 54.0, "Liquidity under $10K"),
        (top10_share.unwrap_or(0.0) >= 0.5, 69.0, "Top 10 wallets hold half or more"),
    ];
    for &(hit, max_s, why) in caps {
        if hit && score > max_s {
            score = max_s;
            capped = Some(why);
        }
    }

    // ── Signals (worst first) ──
    let mut signals: Vec<(&str, String)> = Vec::new();
    if honeypot {
        signals.push(("bad", "Cannot be sold: the contract blocks sells".into()));
    }
    if sell_tax.unwrap_or(0.0) >= 10.0 {
        signals.push(("bad", format!("Sell tax is {:.0}%", sell_tax.unwrap_or(0.0))));
    } else if sell_tax.unwrap_or(0.0) > 0.0 || buy_tax.unwrap_or(0.0) > 0.0 {
        signals.push(("warn", format!("Trades are taxed: buy {:.1}%, sell {:.1}%", buy_tax.unwrap_or(0.0), sell_tax.unwrap_or(0.0))));
    }
    for f in &safety_flags {
        signals.push(("warn", f.clone()));
    }
    if same_creator_hp {
        signals.push(("bad", "The same creator has made honeypot tokens before".into()));
    }
    if creator_pct.unwrap_or(0.0) >= 0.05 {
        signals.push(("warn", format!("The creator still holds {:.0}% of supply", creator_pct.unwrap_or(0.0) * 100.0)));
    }
    if owner_pct.unwrap_or(0.0) >= 0.05 {
        signals.push(("warn", format!("The owner wallet holds {:.0}% of supply", owner_pct.unwrap_or(0.0) * 100.0)));
    }
    if is_proxy {
        signals.push(("warn", "Upgradeable contract: its code can be changed".into()));
    }
    if !liq_known {
        signals.push(("warn", "Pools could not be read".into()));
    } else if liquidity_usd < 10_000.0 {
        signals.push(("bad", format!("Only {} of liquidity: one trade can move the price a lot", fmt_usd(liquidity_usd))));
    } else if liquidity_usd < 100_000.0 {
        signals.push(("warn", format!("Thin liquidity at {}", fmt_usd(liquidity_usd))));
    } else {
        signals.push(("good", format!("Deep liquidity at {}", fmt_usd(liquidity_usd))));
    }
    if let Some(t10) = top10_share {
        if t10 >= 0.5 {
            signals.push(("bad", format!("Top 10 wallets hold {:.0}% of supply", t10 * 100.0)));
        } else if t10 >= 0.3 {
            signals.push(("warn", format!("Top 10 wallets hold {:.0}% of supply", t10 * 100.0)));
        } else {
            signals.push(("good", format!("Supply is spread out: top 10 hold {:.0}%", t10 * 100.0)));
        }
    }
    if !pools_read {
        signals.push(("warn", "Trades could not be read".into()));
    } else if flow_total < 5 {
        signals.push(("warn", format!("Barely traded: {flow_total} swap{} in 24 hours", if flow_total == 1 { "" } else { "s" })));
    } else if sells24 as f64 > (buys24.max(1) as f64) * 1.5 {
        signals.push(("bad", format!("Sellers lead buyers {:.1} to 1 today", sells24 as f64 / buys24.max(1) as f64)));
    } else if buys24 as f64 > (sells24.max(1) as f64) * 1.5 {
        signals.push(("good", format!("Buyers lead sellers {:.1} to 1 today", buys24 as f64 / sells24.max(1) as f64)));
    } else {
        signals.push(("good", "Two sided trading today, good for LP fees".into()));
    }
    if let Some(c24) = ch("h24") {
        if c24 <= -20.0 {
            signals.push(("bad", format!("Price down {:.0}% in 24 hours", c24.abs())));
        } else if c24 >= 30.0 {
            signals.push(("warn", format!("Price up {:.0}% in 24 hours: spikes often fade", c24)));
        }
    }
    if let (Some(prev_h), Some(cur_h)) = (previous.as_ref().and_then(|p| p.holders), holders_count) {
        if prev_h != cur_h {
            let d = cur_h as i64 - prev_h as i64;
            signals.push((if d > 0 { "good" } else { "warn" }, format!("{}{} holders since the last scan", if d > 0 { "+" } else { "" }, d)));
        }
    }
    signals.sort_by_key(|(t, _)| match *t { "bad" => 0, "warn" => 1, _ => 2 });
    let headline = signals
        .iter()
        .find(|(t, _)| *t != "good")
        .map(|(t, txt)| json!({ "tone": t, "text": txt }))
        .unwrap_or_else(|| json!({ "tone": "good", "text": "No red flags found" }));

    let real_asset = crate::rwa::match_token(Some(&token), "").is_some();
    let cap_ok = market_cap_usd.filter(|_| pools_read).map(|c| cap_reliable(c, liquidity_usd, real_asset));

    // ── The answer in plain words ──
    let sell_known = gp.is_some_and(|g| ["is_honeypot", "cannot_sell_all"].iter().any(|k| g[*k].as_str().is_some_and(|v| !v.is_empty())));
    let read = json!({ "pools": pools_read, "contract": safety_checked, "sellTest": if solana { Value::Null } else { json!(sell_known) }, "holders": holders_count.is_some() || top10_share.is_some() });
    let days_old = pairs.iter().filter_map(|p| p["pairCreatedAt"].as_i64()).min().map(|c| (chrono::Utc::now().timestamp_millis() - c).max(0) / 86_400_000);
    // One holder more or less is no news: only a loss of 1% or more is.
    let leaving = previous.as_ref().and_then(|p| p.holders).zip(holders_count).is_some_and(|(was, is)| (is as f64) < was as f64 * 0.99);
    let told: Vec<(&str, String)> = signals.iter().filter(|(_, t)| leaving || !t.ends_with("holders since the last scan")).cloned().collect();
    let points = points_of(&told, &safety_json, &read, previous.as_ref().map(|p| p.signals.as_slice()), days_old);
    let answer = answer_of(&points, &read, score);

    // ── LP plan & 30d backtest ──
    let mut rets = Vec::new();
    for w in price_history.windows(2) {
        if w[0].1 > 0.0 && w[1].1 > 0.0 {
            rets.push((w[1].1 / w[0].1).ln());
        }
    }
    let vol_pct = if rets.len() >= 7 {
        let mean = rets.iter().sum::<f64>() / rets.len() as f64;
        let var = rets.iter().map(|r| (r - mean).powi(2)).sum::<f64>() / (rets.len() - 1) as f64;
        ((var.sqrt() * 14.0_f64.sqrt()).exp() - 1.0) * 100.0
    } else {
        let m = ch("h24").unwrap_or(0.0).abs().max(ch("h6").unwrap_or(0.0).abs() * 2.0).max(ch("h1").unwrap_or(0.0).abs() * 4.9) * 1.5;
        if m > 0.0 { m } else { 10.0 }
    };
    let half = vol_pct.clamp(5.0, 60.0);
    let (lower_pct, upper_pct, flow_note) = if flow_total >= 10 && buy_share < 0.4 {
        ((-half * 1.4).round(), (half * 0.6).round(), format!("Sellers lead, so the range sits mostly below the price to keep earning if {symbol} dips."))
    } else if flow_total >= 10 && buy_share > 0.6 {
        ((-half * 0.6).round(), (half * 1.4).round(), "Buyers lead, so the range leans above the price to stay in range if it keeps climbing.".into())
    } else {
        ((-half).round(), half.round(), "Flow is balanced, so the range is centered on the price.".into())
    };
    let stance = if honeypot || sell_tax.unwrap_or(0.0) >= 10.0 || liquidity_usd < 10_000.0 || score < 40.0 {
        "avoid"
    } else if score < 70.0 || top10_share.unwrap_or(0.0) >= 0.5 {
        "careful"
    } else {
        "good"
    };

    let target_pool = best_pool.as_ref();
    let target_fee = target_pool.and_then(|p| p["feePct"].as_f64());
    let target_liq = target_pool.and_then(|p| p["liquidityUsd"].as_f64()).unwrap_or(0.0);
    let target_vol = target_pool.and_then(|p| p["volume24hUsd"].as_f64()).unwrap_or(0.0);
    let target_conc = target_pool.and_then(|p| p["version"].as_str()).is_none_or(|v| !v.eq_ignore_ascii_case("v2"));
    let backtest = target_fee.and_then(|f| compute_backtest(&price_history, &volume_history, lower_pct, upper_pct, f, target_liq, target_vol, target_conc));

    // ── What changed (since previous scan) ──
    let now_ms = chrono::Utc::now().timestamp_millis();
    let cur_sig_texts: Vec<String> = signals.iter().map(|(_, s)| s.clone()).collect();
    let what_changed = previous.as_ref().map(|p| {
        let added: Vec<Value> = signals.iter().filter(|(_, s)| !p.signals.contains(s)).map(|(t, s)| json!({ "tone": t, "text": s })).collect();
        let cleared: Vec<&String> = p.signals.iter().filter(|s| !cur_sig_texts.contains(s)).collect();
        json!({
            "sinceAt": p.at,
            "gradeDelta": score - p.score,
            "prevScore": p.score,
            "holdersDelta": holders_count.and_then(|h| p.holders.map(|ph| h as i64 - ph as i64)),
            "liquidityDeltaPct": if p.liquidity_usd > 0.0 { Some(r2((liquidity_usd - p.liquidity_usd) / p.liquidity_usd * 100.0)) } else { None },
            "top10DeltaPts": top10_share.and_then(|t| p.top10_share.map(|pt| r2((t - pt) * 100.0))),
            "prevStance": p.stance,
            "addedSignals": added,
            "clearedSignals": cleared,
        })
    });

    // What a complete scan leaves for later: the token's safety grade and its place among the others. An incomplete one
    // leaves an empty row, which says so.
    let whole = pools_read && safety_checked;
    let grade = if whole {
        json!({ "at": now_ms, "symbol": symbol, "score": score, "flags": safety_flags, "honeypot": honeypot, "proxy": is_proxy, "lpLockedPct": safety_json["details"]["lpLockedPct"],
            "marketCap": market_cap_usd.filter(|_| cap_ok != Some(false)), "liquidity": liquidity_usd, "volume": volume_24h_usd, "holders": holders_count, "top10": top10_share, "pillars": pillar_map })
    } else {
        json!({})
    };
    if whole && let Ok(mut g) = GRADES.write() {
        if g.len() > 5_000 {
            g.retain(|_, v| now_ms - v["at"].as_i64().unwrap_or(0) < GRADE_MS);
        }
        g.insert(cache_key.clone(), grade.clone());
    }

    // Save history point & compute fleet ranks.
    let hp = HistoryPoint {
        at: now_ms,
        score,
        holders: holders_count,
        top10_share,
        liquidity_usd,
        market_cap_usd: market_cap_usd.filter(|_| cap_ok != Some(false)),
        volume_24h_usd,
        signals: cur_sig_texts,
        stance: stance.into(),
        pillars: pillar_map,
    };
    let mut updated_history = history_rows;
    // A check with a source missing is no measure for the next one, nor for other tokens.
    if whole && updated_history.last().is_none_or(|last| now_ms - last.at >= 60_000) {
        updated_history.push(hp);
        if updated_history.len() > 30 {
            let drain = updated_history.len() - 30;
            updated_history.drain(0..drain);
        }
        if let Ok(mut g) = SCAN_HISTORY.write() {
            g.insert(cache_key.clone(), updated_history.clone());
        }
    }

    let fleet = build_fleet(&fleet_rows);
    let fleet_n = fleet["n"].as_u64().unwrap_or(0);
    let arr_of = |k: &str| -> Vec<f64> { fleet["sorted"][k].as_array().into_iter().flatten().filter_map(|x| x.as_f64()).collect() };
    let ranks = if fleet_n >= 5 {
        Some(json!({
            "fleetN": fleet_n,
            "grade": rank_of(&arr_of("score"), score),
            "marketCap": market_cap_usd.and_then(|m| rank_of(&arr_of("marketCap"), m)),
            "liquidity": rank_of(&arr_of("liquidity"), liquidity_usd),
            "volume24h": rank_of(&arr_of("volume"), volume_24h_usd),
            "holders": holders_count.and_then(|h| rank_of(&arr_of("holders"), h as f64)),
            "top10Share": top10_share.and_then(|t| rank_of(&arr_of("top10"), t)),
            "scoreBand": fleet["scoreBand"],
            "pillars": fleet["pillars"],
        }))
    } else {
        None
    };

    // Metadata (age, websites, socials).
    let created_at = pairs.iter().filter_map(|p| p["pairCreatedAt"].as_i64()).min();
    let mut websites: Vec<String> = Vec::new();
    let mut socials: Vec<Value> = Vec::new();
    let mut seen_urls: HashSet<String> = HashSet::new();
    for p in &pairs {
        for w in p["info"]["websites"].as_array().into_iter().flatten() {
            if let Some(u) = w["url"].as_str() {
                if seen_urls.insert(u.to_string()) && websites.len() < 3 {
                    websites.push(u.to_string());
                }
            }
        }
        for s in p["info"]["socials"].as_array().into_iter().flatten() {
            if let (Some(t), Some(u)) = (s["type"].as_str(), s["url"].as_str()) {
                if seen_urls.insert(u.to_string()) && socials.len() < 4 {
                    socials.push(json!({ "type": t, "url": u }));
                }
            }
        }
    }

    let pillars_json: Vec<Value> = pillars_vec
        .into_iter()
        .map(|(k, l, s, w, n)| json!({ "key": k, "label": l, "score": s, "weight": w, "note": n, "vsOthers": s.and_then(|s| versus(s, &fleet["pillars"][k])).filter(|_| fleet_n >= 5) }))
        .collect();
    let signals_json: Vec<Value> = signals.into_iter().map(|(t, txt)| json!({ "tone": t, "text": txt })).collect();
    let hist_json: Vec<Value> = updated_history.iter().map(|h| json!({ "at": h.at, "score": h.score, "holders": h.holders })).collect();
    let price_pts: Vec<Value> = price_history.iter().map(|&(t, c)| json!([t, c])).collect();
    let vol_pts: Vec<Value> = volume_history.iter().map(|&(t, v)| json!([t, r2(v)])).collect();

    pools_out.truncate(10);
    let lp_json = json!({
        "stance": stance,
        "lowerPct": lower_pct,
        "upperPct": upper_pct,
        "note": flow_note,
        "bestPool": best_pool,
        "pools": pools_out,
        "backtest": backtest,
    });
    let meta_json = json!({ "createdAt": created_at, "websites": websites, "socials": socials });
    // ── Free on-chain analytics: Whale flow (1%+), Cost basis / MVRV / Realized PnL, Smart money, Retention & Postgres daily snapshots ──
    let trades_arr = trades_raw.as_ref().and_then(|v| v["data"].as_array()).map(|v| v.as_slice()).unwrap_or(&[]);
    let bs_transfers_arr = bs_transfers_raw.as_ref().and_then(|v| v["items"].as_array()).map(|v| v.as_slice()).unwrap_or(&[]);
    let whale_flow_json = if !solana && live_supply > 0.0 && !people_holders.is_empty() {
        compute_whale_flow(&people_holders, live_supply, token_scale, price_usd, trades_arr, bs_transfers_arr)
    } else {
        None
    };

    let profitability_json = if !solana && !people_holders.is_empty() && price_usd.is_some_and(|p| p > 0.0) {
        let px = price_usd.unwrap_or(0.0);
        // Sample up to 10 largest non-pool holders (skipping contracts where possible so we measure real wallets).
        let sample: Vec<(String, f64)> = people_holders
            .iter()
            .filter(|(_, _, _, is_c)| !*is_c)
            .take(10)
            .map(|(a, val, _, _)| (a.clone(), *val / token_scale))
            .collect();
        let sample = if sample.is_empty() {
            people_holders.iter().take(10).map(|(a, val, _, _)| (a.clone(), *val / token_scale)).collect()
        } else {
            sample
        };
        let prof = compute_profitability_and_pnl(ctx.http, spec, &tl, &sample, token_scale, px, &price_history).await;
        // Record profitable wallets into free cross-token Smart Money registry.
        if let Some(ref p) = prof {
            if let Some(top_pnl) = p["topPnlWallets"].as_array() {
                record_smart_money(ctx.index.db.as_ref(), spec.slug, &tl, top_pnl).await;
            }
        }
        prof
    } else {
        None
    };

    // Smart Money netflow: match recent DEX trades against wallets known profitable across scanned tokens + our profitable sample.
    let smart_money_json = compute_smart_money_flow(spec.slug, &tl, trades_arr, ctx.index.db.as_ref()).await;

    // Daily snapshot persistence (Postgres if configured) + holder retention & churn.
    let current_addrs: Vec<String> = people_holders.iter().take(200).map(|x| x.0.clone()).collect();
    let (retention_json, daily_history_json) = save_and_load_daily_snapshots(
        ctx.index.db.as_ref(),
        spec.slug,
        &tl,
        score,
        holders_count,
        top10_share,
        price_usd,
        market_cap_usd,
        liquidity_usd,
        volume_24h_usd,
        cohorts_out.as_ref(),
        concentration.as_ref(),
        &current_addrs,
        &grade,
    )
    .await;

    let mut out = Map::new();
    for (k, v) in [
        ("chain", json!(spec.name)),
        ("chainSlug", json!(spec.slug)),
        ("chainId", json!(spec.id)),
        ("explorer", json!(spec.explorer)),
        ("token", json!(token)),
        ("symbol", json!(symbol)),
        ("name", json!(name)),
        ("scannedAt", json!(now_ms)),
        ("priceUsd", json!(price_usd)),
        ("marketCapUsd", json!(market_cap_usd.map(r2))),
        ("marketCapReliable", json!(cap_ok)),
        ("fdvUsd", json!(fdv_usd.map(r2))),
        ("change", change),
        ("liquidityUsd", json!(r2(liquidity_usd))),
        ("poolCount", json!(pairs.len())),
        ("volume24hUsd", json!(r2(volume_24h_usd))),
        ("txns24h", json!({ "buys": buys24, "sells": sells24 })),
        ("txns1h", json!({ "buys": buys1h, "sells": sells1h })),
        ("holders", json!(holders_count)),
        ("holderSource", json!(holder_source)),
        ("top10Share", json!(top10_share)),
        ("inPoolsShare", json!(in_pools_share)),
        ("burnedShare", json!(burned_share)),
        ("concentration", json!(concentration)),
        ("cohorts", json!(cohorts_out)),
        ("topHolders", json!(top_holders_out)),
        ("safety", safety_json),
        ("grade", json!({ "score": score, "letter": letter_for(score), "capped": capped })),
        ("pillars", json!(pillars_json)),
        ("signals", json!(signals_json)),
        ("headline", headline),
        ("answer", answer),
        ("points", json!(points)),
        ("read", read),
        ("whatChanged", json!(what_changed)),
        ("scanHistory", json!(hist_json)),
        ("ranks", json!(ranks)),
        ("flow", json!(flow_json)),
        ("dailyNetflow", json!(daily_netflow_json)),
        ("whaleFlow", json!(whale_flow_json)),
        ("profitability", json!(profitability_json)),
        ("smartMoney", json!(smart_money_json)),
        ("retention", json!(retention_json)),
        ("dailyHistory", json!(daily_history_json)),
        ("history", json!(price_pts)),
        ("volumeHistory", json!(vol_pts)),
        ("lp", lp_json),
        ("meta", meta_json),
    ] {
        out.insert(k.to_string(), v);
    }
    let result = Value::Object(out);

    if whole && let Ok(mut c) = SCAN_CACHE.write() {
        if c.len() > 2000 {
            c.retain(|_, v| v.at.elapsed() < CACHE_TTL);
        }
        c.insert(cache_key, CacheEntry { at: Instant::now(), data: result.clone() });
    }

    Ok(result)
}

fn blockscout_base(spec: &ChainSpec, path: &str) -> Option<String> {
    let pro_key = crate::keys::get("BLOCKSCOUT_API_KEY");
    if spec.blockscout_pro && let Some(k) = pro_key {
        let sep = if path.contains('?') { '&' } else { '?' };
        Some(format!("https://api.blockscout.com/{}/api/v2{path}{sep}apikey={k}", spec.id))
    } else {
        spec.blockscout_host.map(|host| format!("{host}/api/v2{path}"))
    }
}

async fn fetch_token_transfers(http: &reqwest::Client, spec: &ChainSpec, token: &str) -> Option<Value> {
    let url = blockscout_base(spec, &format!("/tokens/{token}/transfers"))?;
    get_json(http, &url).await
}

async fn fetch_wallet_transfers(http: &reqwest::Client, spec: &ChainSpec, token: &str, wallet: &str) -> Option<Value> {
    let url = blockscout_base(spec, &format!("/addresses/{wallet}/token-transfers?token={token}"))?;
    get_json(http, &url).await
}

/// 60D daily buy vs sell volume & running netflow aggregated across multiple pools (OHLCV close-location estimate).
fn build_daily_netflow_multi(pool_candles: &[Vec<(i64, f64, f64, f64, f64, f64)>]) -> Option<Value> {
    if pool_candles.is_empty() {
        return None;
    }
    let mut by_day: std::collections::BTreeMap<i64, (f64, f64, f64)> = std::collections::BTreeMap::new(); // ts -> (vol, buy, sell)
    for candles in pool_candles {
        for &(ts, _open, high, low, close, vol) in candles {
            let span = high - low;
            let buy_frac = if span > 1e-12 { ((close - low) / span).clamp(0.0, 1.0) } else { 0.5 };
            let e = by_day.entry(ts).or_insert((0.0, 0.0, 0.0));
            e.0 += vol;
            e.1 += vol * buy_frac;
            e.2 += vol * (1.0 - buy_frac);
        }
    }
    if by_day.is_empty() {
        return None;
    }
    let mut running = 0.0;
    let mut total_buy = 0.0;
    let mut total_sell = 0.0;
    let mut net_buy_days = 0u64;
    let mut days = Vec::with_capacity(by_day.len());
    for (ts, (vol, buy_usd, sell_usd)) in by_day {
        let net_usd = buy_usd - sell_usd;
        if net_usd > 0.0 {
            net_buy_days += 1;
        }
        running += net_usd;
        total_buy += buy_usd;
        total_sell += sell_usd;
        days.push(json!({
            "at": ts,
            "volumeUsd": r2(vol),
            "buyUsd": r2(buy_usd),
            "sellUsd": r2(sell_usd),
            "netUsd": r2(net_usd),
            "runningUsd": r2(running),
        }));
    }
    let pools_n = pool_candles.len();
    Some(json!({
        "estimated": true,
        "poolsAggregated": pools_n,
        "source": format!("GeckoTerminal 60d daily OHLCV across top {pools_n} pool{}", if pools_n == 1 { "" } else { "s" }),
        "daysCount": days.len(),
        "netBuyDays": net_buy_days,
        "buyUsd": r2(total_buy),
        "sellUsd": r2(total_sell),
        "netUsd": r2(total_buy - total_sell),
        "buySharePct": if total_buy + total_sell > 0.0 { r2(total_buy / (total_buy + total_sell) * 100.0) } else { 50.0 },
        "days": days,
    }))
}

#[cfg(test)]
fn build_daily_netflow(candles: &[(i64, f64, f64, f64, f64, f64)]) -> Option<Value> {
    build_daily_netflow_multi(&[candles.to_vec()])
}

/// Whale flow: wallets holding >= 1% of live supply, cross-referenced with recent swaps & transfers.
fn compute_whale_flow(
    people: &[(String, f64, Option<String>, bool)],
    live_supply: f64,
    scale: f64,
    price_usd: Option<f64>,
    trades: &[Value],
    transfers: &[Value],
) -> Option<Value> {
    let whales: HashMap<String, f64> = people
        .iter()
        .filter(|(_, val, _, _)| live_supply > 0.0 && (*val / live_supply) >= 0.01)
        .map(|(a, val, _, _)| (a.clone(), *val / live_supply))
        .collect();
    if whales.is_empty() {
        return None;
    }
    let total_share: f64 = whales.values().sum();
    let mut inflow_usd = 0.0;
    let mut outflow_usd = 0.0;
    let mut moves: Vec<Value> = Vec::new();
    let mut seen_tx: HashSet<String> = HashSet::new();

    if let Some(px) = price_usd.filter(|&p| p > 0.0) {
        for tr in transfers.iter().take(50) {
            let from = tr["from"]["hash"].as_str().unwrap_or("").to_lowercase();
            let to = tr["to"]["hash"].as_str().unwrap_or("").to_lowercase();
            let f_w = whales.contains_key(&from);
            let t_w = whales.contains_key(&to);
            if !f_w && !t_w {
                continue;
            }
            let raw = num_val(&tr["total"]["value"]).unwrap_or(0.0);
            let dec = num_val(&tr["total"]["decimals"]).map(|d| 10f64.powi((d as i32).clamp(0, 30))).unwrap_or(scale);
            let usd_v = (raw / dec) * px;
            if usd_v < 10.0 {
                continue;
            }
            let tx_hash = tr["transaction_hash"].as_str().unwrap_or("").to_lowercase();
            let at = tr["timestamp"].as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|d| d.timestamp());
            if t_w && !f_w {
                inflow_usd += usd_v;
                if moves.len() < 10 && seen_tx.insert(format!("in:{tx_hash}:{to}")) {
                    moves.push(json!({ "dir": "in", "wallet": to, "usd": r2(usd_v), "at": at, "tx": tx_hash }));
                }
            } else if f_w && !t_w {
                outflow_usd += usd_v;
                if moves.len() < 10 && seen_tx.insert(format!("out:{tx_hash}:{from}")) {
                    moves.push(json!({ "dir": "out", "wallet": from, "usd": r2(usd_v), "at": at, "tx": tx_hash }));
                }
            }
        }
    }

    // Also include whale DEX swaps from GeckoTerminal trades if present.
    for item in trades.iter().take(300) {
        let a = &item["attributes"];
        let w = a["tx_from_address"].as_str().unwrap_or("").to_lowercase();
        if !whales.contains_key(&w) {
            continue;
        }
        let usd_v = num_val(&a["volume_in_usd"]).unwrap_or(0.0);
        let at = a["block_timestamp"].as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|d| d.timestamp());
        let buy = a["kind"].as_str() == Some("buy");
        if buy {
            inflow_usd += usd_v;
        } else {
            outflow_usd += usd_v;
        }
        if moves.len() < 12 {
            moves.push(json!({ "dir": if buy { "buy" } else { "sell" }, "wallet": w, "usd": r2(usd_v), "at": at, "tx": "" }));
        }
    }

    Some(json!({
        "whaleCount": whales.len(),
        "totalSharePct": r2(total_share * 100.0),
        "inflowUsd": r2(inflow_usd),
        "outflowUsd": r2(outflow_usd),
        "netUsd": r2(inflow_usd - outflow_usd),
        "moves": moves,
    }))
}

fn nearest_price(price_history: &[(i64, f64)], ts: i64, fallback: f64) -> f64 {
    if price_history.is_empty() {
        return fallback;
    }
    let idx = price_history.partition_point(|&(t, _)| t < ts);
    let cand = if idx == 0 {
        price_history[0]
    } else if idx >= price_history.len() {
        price_history[price_history.len() - 1]
    } else {
        let a = price_history[idx - 1];
        let b = price_history[idx];
        if (ts - a.0).abs() <= (b.0 - ts).abs() { a } else { b }
    };
    if (cand.0 - ts).abs() <= 7 * 86_400 && cand.1 > 0.0 {
        cand.1
    } else {
        cand.1.max(0.0)
    }
}

/// Sampled cost basis, MVRV, supply in profit, sellers' realized PnL, and top wallets by realized PnL/ROI.
/// Uses Blockscout per-wallet token transfers priced against GeckoTerminal 60d daily closes (100% free).
async fn compute_profitability_and_pnl(
    http: &reqwest::Client,
    spec: &ChainSpec,
    token_lc: &str,
    sample_wallets: &[(String, f64)],
    scale: f64,
    price_usd: f64,
    price_history: &[(i64, f64)],
) -> Option<Value> {
    if sample_wallets.is_empty() || !(price_usd > 0.0) {
        return None;
    }
    use futures::stream::{self, StreamExt};
    let fetched: Vec<(String, f64, Option<Value>)> = stream::iter(sample_wallets.iter().cloned())
        .map(|(w, bal)| async move {
            let res = fetch_wallet_transfers(http, spec, token_lc, &w).await;
            (w, bal, res)
        })
        .buffer_unordered(4)
        .collect()
        .await;

    let mut total_value_usd = 0.0;
    let mut total_cost_usd = 0.0;
    let mut total_bal_in_profit = 0.0;
    let mut total_bal_sampled = 0.0;
    let mut wallets_profit = 0u64;
    let mut wallets_loss = 0u64;
    let mut total_realized_pnl = 0.0;
    let mut pnl_rows: Vec<(String, f64, f64, f64)> = Vec::new(); // (wallet, realized_pnl, unrealized_pnl, roi_pct)

    for (wallet, cur_bal, raw_opt) in fetched {
        let Some(raw) = raw_opt else { continue };
        let mut items = raw["items"].as_array().cloned().unwrap_or_default();
        if items.is_empty() {
            continue;
        }
        // Oldest first so average cost evolves chronologically.
        items.sort_by_key(|it| {
            it["timestamp"]
                .as_str()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|d| d.timestamp())
                .unwrap_or(0)
        });
        let wl = wallet.to_lowercase();
        let mut qty = 0.0_f64;
        let mut cost = 0.0_f64;
        let mut realized_pnl = 0.0_f64;
        let mut total_bought_usd = 0.0_f64;

        for it in &items {
            let ts = it["timestamp"]
                .as_str()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|d| d.timestamp())
                .unwrap_or(0);
            let amt_raw = num_val(&it["total"]["value"]).unwrap_or(0.0);
            let dec = num_val(&it["total"]["decimals"]).map(|d| 10f64.powi((d as i32).clamp(0, 30))).unwrap_or(scale);
            let amt = amt_raw / dec;
            if amt <= 0.0 {
                continue;
            }
            let px = nearest_price(price_history, ts, price_usd);
            let to = it["to"]["hash"].as_str().unwrap_or("").to_lowercase();
            let from = it["from"]["hash"].as_str().unwrap_or("").to_lowercase();
            if to == wl && from != wl {
                qty += amt;
                cost += amt * px;
                total_bought_usd += amt * px;
            } else if from == wl && to != wl && qty > 0.0 {
                let avg_c = cost / qty;
                let sold = amt.min(qty);
                realized_pnl += sold * (px - avg_c);
                cost = (cost - sold * avg_c).max(0.0);
                qty = (qty - sold).max(0.0);
            }
        }

        let avg_cost = if qty > 0.0 { cost / qty } else { price_usd };
        let val_now = cur_bal * price_usd;
        let est_cost = cur_bal * avg_cost;
        let unrealized = val_now - est_cost;
        total_value_usd += val_now;
        total_cost_usd += est_cost;
        total_bal_sampled += cur_bal;
        total_realized_pnl += realized_pnl;
        if val_now >= est_cost {
            wallets_profit += 1;
            total_bal_in_profit += cur_bal;
        } else {
            wallets_loss += 1;
        }
        let denom = total_bought_usd.max(est_cost).max(1e-6);
        let roi_pct = ((realized_pnl + unrealized) / denom) * 100.0;
        pnl_rows.push((wl, realized_pnl, unrealized, roi_pct));
    }

    if total_bal_sampled <= 0.0 {
        return None;
    }
    let mvrv = if total_cost_usd > 0.0 { total_value_usd / total_cost_usd } else { 1.0 };
    let supply_in_profit_pct = (total_bal_in_profit / total_bal_sampled) * 100.0;

    pnl_rows.sort_by(|a, b| b.1.total_cmp(&a.1));
    let top_pnl: Vec<Value> = pnl_rows
        .iter()
        .take(5)
        .map(|(w, rp, up, roi)| json!({ "wallet": w, "realizedPnlUsd": r2(*rp), "unrealizedPnlUsd": r2(*up), "roiPct": r2(*roi) }))
        .collect();
    let mut worst = pnl_rows.clone();
    worst.sort_by(|a, b| a.1.total_cmp(&b.1));
    let bottom_pnl: Vec<Value> = worst
        .iter()
        .filter(|x| x.1 < 0.0)
        .take(5)
        .map(|(w, rp, up, roi)| json!({ "wallet": w, "realizedPnlUsd": r2(*rp), "unrealizedPnlUsd": r2(*up), "roiPct": r2(*roi) }))
        .collect();

    Some(json!({
        "sampledWallets": wallets_profit + wallets_loss,
        "estimated": true,
        "source": "Blockscout wallet transfers × GeckoTerminal 60d daily OHLCV",
        "mvrv": r2(mvrv),
        "avgProfitPct": r2((mvrv - 1.0) * 100.0),
        "supplyInProfitPct": r2(supply_in_profit_pct),
        "walletsInProfit": wallets_profit,
        "walletsInLoss": wallets_loss,
        "holderValueUsd": r2(total_value_usd),
        "costBasisUsd": r2(total_cost_usd),
        "valueVsCostUsd": r2(total_value_usd - total_cost_usd),
        "sellersRealizedPnlUsd": r2(total_realized_pnl),
        "topPnlWallets": top_pnl,
        "worstPnlWallets": bottom_pnl,
    }))
}

/// Records profitable wallets into the self-built free Smart Money registry (memory + optional Postgres).
async fn record_smart_money(db: Option<&sqlx::PgPool>, chain_slug: &str, token_lc: &str, top_pnl: &[Value]) {
    let now = chrono::Utc::now().timestamp();
    let mut updates: Vec<(String, bool, f64)> = Vec::new();
    for row in top_pnl {
        let Some(w) = row["wallet"].as_str() else { continue };
        let pnl = row["realizedPnlUsd"].as_f64().unwrap_or(0.0);
        if pnl.abs() < 100.0 {
            continue;
        }
        let win = pnl > 0.0;
        let key = format!("{chain_slug}:{w}");
        if let Ok(mut g) = SMART_MONEY.write() {
            let e = g.entry(key).or_insert((0, 0, 0.0));
            if win { e.0 += 1; } else { e.1 += 1; }
            e.2 += pnl;
            if g.len() > 20_000 {
                g.clear();
            }
        }
        updates.push((w.to_string(), win, pnl));
    }
    if let Some(pool) = db {
        for (w, win, pnl) in updates {
            let w_inc: i64 = if win { 1 } else { 0 };
            let l_inc: i64 = if win { 0 } else { 1 };
            let tok_arr = json!([token_lc]);
            let _ = sqlx::query(
                r#"INSERT INTO smart_money_wallets (chain, wallet, wins, losses, total_realized_pnl_usd, tokens_seen, updated_at)
                   VALUES ($1, $2, $3, $4, $5, $6, $7)
                   ON CONFLICT (chain, wallet) DO UPDATE SET
                     wins = smart_money_wallets.wins + EXCLUDED.wins,
                     losses = smart_money_wallets.losses + EXCLUDED.losses,
                     total_realized_pnl_usd = smart_money_wallets.total_realized_pnl_usd + EXCLUDED.total_realized_pnl_usd,
                     updated_at = EXCLUDED.updated_at"#,
            )
            .bind(chain_slug)
            .bind(&w)
            .bind(w_inc)
            .bind(l_inc)
            .bind(pnl)
            .bind(tok_arr)
            .bind(now)
            .execute(pool)
            .await;
        }
    }
}

/// Checks recent pool swaps against our self-built Smart Money wallet registry.
async fn compute_smart_money_flow(chain_slug: &str, token_lc: &str, trades: &[Value], db: Option<&sqlx::PgPool>) -> Option<Value> {
    let mut smart: HashSet<String> = HashSet::new();
    if let Ok(g) = SMART_MONEY.read() {
        for (k, (wins, _losses, pnl)) in g.iter() {
            if let Some(w) = k.strip_prefix(&format!("{chain_slug}:")) {
                if *wins >= 1 && *pnl > 0.0 {
                    smart.insert(w.to_string());
                }
            }
        }
    }
    if let Some(pool) = db {
        if let Ok(rows) = sqlx::query_scalar::<_, String>(
            "SELECT wallet FROM smart_money_wallets WHERE chain = $1 AND wins >= 1 AND total_realized_pnl_usd > 0 ORDER BY total_realized_pnl_usd DESC LIMIT 500",
        )
        .bind(chain_slug)
        .fetch_all(pool)
        .await
        {
            smart.extend(rows);
        }
    }
    let tracked = smart.len();
    let mut buy_usd = 0.0;
    let mut sell_usd = 0.0;
    let mut buys = 0u64;
    let mut sells = 0u64;
    let mut active_wallets: HashSet<String> = HashSet::new();
    for item in trades {
        let a = &item["attributes"];
        let w = a["tx_from_address"].as_str().unwrap_or("").to_lowercase();
        if !smart.contains(&w) {
            continue;
        }
        active_wallets.insert(w);
        let usd_v = num_val(&a["volume_in_usd"]).unwrap_or(0.0);
        let buy = a["to_token_address"].as_str().is_some_and(|t| t.to_lowercase() == token_lc);
        if buy {
            buy_usd += usd_v;
            buys += 1;
        } else {
            sell_usd += usd_v;
            sells += 1;
        }
    }
    Some(json!({
        "source": "Self-indexed profitable wallets across scanned tokens",
        "trackedWallets": tracked,
        "activeWallets": active_wallets.len(),
        "buys": buys,
        "sells": sells,
        "buyUsd": r2(buy_usd),
        "sellUsd": r2(sell_usd),
        "netUsd": r2(buy_usd - sell_usd),
    }))
}

/// Saves today's snapshot into Postgres `token_scan_daily` (when configured), loads up to 60 daily rows,
/// and computes day-over-day holder retention & churn from the top-200 holder sets.
#[allow(clippy::too_many_arguments)]
async fn save_and_load_daily_snapshots(
    db: Option<&sqlx::PgPool>,
    chain_slug: &str,
    token_lc: &str,
    score: f64,
    holders: Option<u64>,
    top10_share: Option<f64>,
    price_usd: Option<f64>,
    market_cap_usd: Option<f64>,
    liquidity_usd: f64,
    volume_24h_usd: f64,
    cohorts: Option<&Value>,
    concentration: Option<&Value>,
    current_addrs: &[String],
    grade: &Value,
) -> (Option<Value>, Vec<Value>) {
    let day = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let now = chrono::Utc::now().timestamp();
    let Some(pool) = db else {
        return (None, Vec::new());
    };
    let addrs_json = json!(current_addrs);
    let _ = sqlx::query(
        r#"INSERT INTO token_scan_daily
           (chain, token, day, score, holders, top10_share, price_usd, market_cap_usd, liquidity_usd, volume_24h_usd, cohorts, concentration, top_holder_addrs, updated_at, grade)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15)
           ON CONFLICT (chain, token, day) DO UPDATE SET
             score = EXCLUDED.score, holders = EXCLUDED.holders, top10_share = EXCLUDED.top10_share,
             price_usd = EXCLUDED.price_usd, market_cap_usd = EXCLUDED.market_cap_usd,
             liquidity_usd = EXCLUDED.liquidity_usd, volume_24h_usd = EXCLUDED.volume_24h_usd,
             cohorts = EXCLUDED.cohorts, concentration = EXCLUDED.concentration,
             top_holder_addrs = EXCLUDED.top_holder_addrs, updated_at = EXCLUDED.updated_at,
             grade = CASE WHEN EXCLUDED.grade->>'score' IS NULL AND token_scan_daily.grade->>'score' IS NOT NULL THEN token_scan_daily.grade ELSE EXCLUDED.grade END"#,
    )
    .bind(chain_slug)
    .bind(token_lc)
    .bind(&day)
    .bind(score)
    .bind(holders.map(|h| h as i64))
    .bind(top10_share)
    .bind(price_usd)
    .bind(market_cap_usd)
    .bind(liquidity_usd)
    .bind(volume_24h_usd)
    .bind(cohorts)
    .bind(concentration)
    .bind(&addrs_json)
    .bind(now)
    .bind(grade)
    .execute(pool)
    .await;

    #[derive(sqlx::FromRow)]
    struct DailyRow {
        day: String,
        score: f64,
        holders: Option<i64>,
        top10_share: Option<f64>,
        liquidity_usd: f64,
        volume_24h_usd: f64,
        cohorts: Option<Value>,
        concentration: Option<Value>,
        top_holder_addrs: Option<Value>,
    }
    let rows = sqlx::query_as::<_, DailyRow>(
        "SELECT day, score, holders, top10_share, liquidity_usd, volume_24h_usd, cohorts, concentration, top_holder_addrs FROM token_scan_daily WHERE chain = $1 AND token = $2 ORDER BY day DESC LIMIT 60",
    )
    .bind(chain_slug)
    .bind(token_lc)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let retention = if rows.len() >= 2 && !current_addrs.is_empty() {
        let prev = &rows[1];
        let prev_set: HashSet<String> = prev
            .top_holder_addrs
            .as_ref()
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(|s| s.to_lowercase()))
            .collect();
        if prev_set.is_empty() {
            None
        } else {
            let cur_set: HashSet<String> = current_addrs.iter().map(|s| s.to_lowercase()).collect();
            let retained = cur_set.intersection(&prev_set).count();
            let arrived = cur_set.difference(&prev_set).count();
            let left = prev_set.difference(&cur_set).count();
            let churn_pct = r2((left as f64 / prev_set.len() as f64) * 100.0);
            Some(json!({
                "sinceDay": prev.day,
                "retained": retained,
                "arrived": arrived,
                "left": left,
                "churnPct": churn_pct,
            }))
        }
    } else {
        None
    };

    let daily_json: Vec<Value> = rows
        .into_iter()
        .rev()
        .map(|r| {
            json!({
                "day": r.day,
                "score": r.score,
                "holders": r.holders,
                "top10Share": r.top10_share,
                "liquidityUsd": r2(r.liquidity_usd),
                "volume24hUsd": r2(r.volume_24h_usd),
                "cohorts": r.cohorts,
                "concentration": r.concentration,
            })
        })
        .collect();
    (retention, daily_json)
}

fn build_flow(token_lc: &str, trades: &[Value]) -> Option<Value> {
    struct Row {
        at: i64,
        usd: f64,
        buy: bool,
        wallet: String,
    }
    let mut rows: Vec<Row> = trades
        .iter()
        .filter_map(|item| {
            let a = &item["attributes"];
            let ts = chrono::DateTime::parse_from_rfc3339(a["block_timestamp"].as_str()?).ok()?.timestamp();
            let usd = num_val(&a["volume_in_usd"]).unwrap_or(0.0);
            let buy = a["to_token_address"].as_str().is_some_and(|t| t.to_lowercase() == token_lc);
            let wallet = a["tx_from_address"].as_str().unwrap_or("").to_lowercase();
            Some(Row { at: ts, usd, buy, wallet })
        })
        .collect();
    if rows.is_empty() {
        return None;
    }
    let from = rows.iter().map(|r| r.at).min()?;
    let to = rows.iter().map(|r| r.at).max()?;
    let first = (from / 3600) * 3600;
    let last = (to / 3600) * 3600;
    let mut hours: Vec<(i64, f64, f64, u64, u64)> = Vec::new();
    let mut h = first;
    while h <= last && hours.len() < 48 {
        hours.push((h, 0.0, 0.0, 0, 0));
        h += 3600;
    }
    let (mut buy_usd, mut sell_usd, mut buys, mut sells) = (0.0, 0.0, 0u64, 0u64);
    let mut wallets: HashSet<String> = HashSet::new();
    for r in &rows {
        if !r.wallet.is_empty() {
            wallets.insert(r.wallet.clone());
        }
        let idx = ((r.at - first) / 3600) as usize;
        if let Some(slot) = hours.get_mut(idx) {
            if r.buy {
                slot.1 += r.usd;
                slot.3 += 1;
            } else {
                slot.2 += r.usd;
                slot.4 += 1;
            }
        }
        if r.buy {
            buy_usd += r.usd;
            buys += 1;
        } else {
            sell_usd += r.usd;
            sells += 1;
        }
    }
    rows.sort_by(|a, b| b.usd.total_cmp(&a.usd));
    let big: Vec<Value> = rows
        .iter()
        .take(10)
        .map(|r| json!({ "at": r.at, "usd": r2(r.usd), "buy": r.buy, "wallet": r.wallet }))
        .collect();
    let mut running = 0.0;
    let hours_json: Vec<Value> = hours
        .into_iter()
        .map(|(at, b, s, bc, sc)| {
            running += b - s;
            json!({ "at": at, "buyUsd": r2(b), "sellUsd": r2(s), "netUsd": r2(b - s), "runningUsd": r2(running), "buys": bc, "sells": sc })
        })
        .collect();
    let organic_ratio = if !rows.is_empty() { r2(wallets.len() as f64 / rows.len() as f64 * 100.0) } else { 0.0 };
    Some(json!({
        "from": from,
        "to": to,
        "trades": rows.len(),
        "buys": buys,
        "sells": sells,
        "wallets": wallets.len(),
        "organicTraderPct": organic_ratio,
        "buyUsd": r2(buy_usd),
        "sellUsd": r2(sell_usd),
        "netUsd": r2(buy_usd - sell_usd),
        "hours": hours_json,
        "big": big,
    }))
}

fn fmt_usd(n: f64) -> String {
    if n >= 1e9 {
        format!("${:.2}B", n / 1e9)
    } else if n >= 1e6 {
        format!("${:.2}M", n / 1e6)
    } else if n >= 1e3 {
        format!("${:.1}K", n / 1e3)
    } else {
        format!("${:.0}", n)
    }
}

fn fmt_int(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chain_lookup_and_grades() {
        assert_eq!(chain_spec("base").unwrap().id, 8453);
        assert_eq!(chain_spec("bsc").unwrap().id, 56);
        assert_eq!(chain_spec("sol").unwrap().slug, "solana");
        assert_eq!(letter_for(88.0), "A");
        assert_eq!(letter_for(58.0), "C");
        assert_eq!(letter_for(32.0), "F");
    }

    #[test]
    fn flow_buckets_and_backtest() {
        let trades = vec![
            json!({ "attributes": { "block_timestamp": "2026-12-18T10:05:00Z", "volume_in_usd": "1200", "to_token_address": "0xabc", "tx_from_address": "0x1" } }),
            json!({ "attributes": { "block_timestamp": "2026-12-18T10:45:00Z", "volume_in_usd": "400", "to_token_address": "0xdef", "tx_from_address": "0x2" } }),
            json!({ "attributes": { "block_timestamp": "2026-12-18T11:15:00Z", "volume_in_usd": "500", "to_token_address": "0xabc", "tx_from_address": "0x1" } }),
        ];
        let f = build_flow("0xabc", &trades).unwrap();
        assert_eq!(f["buys"], 2);
        assert_eq!(f["sells"], 1);
        assert_eq!(f["wallets"], 2);
        assert_eq!(f["netUsd"], 1300.0);
        assert_eq!(f["hours"].as_array().unwrap().len(), 2);

        let hist: Vec<(i64, f64)> = (0..10).map(|i| (1_700_000_000 + i * 86400, 1.0 + (i as f64) * 0.01)).collect();
        let vols: Vec<(i64, f64)> = hist.iter().map(|&(t, _)| (t, 100_000.0)).collect();
        let bt = compute_backtest(&hist, &vols, -15.0, 15.0, 0.3, 500_000.0, 100_000.0, true).unwrap();
        assert_eq!(bt["days"], 10);
        assert_eq!(bt["daysIn"], 10);
        assert!(bt["fees"].as_f64().unwrap() > 0.0);
    }

    #[test]
    fn daily_netflow_and_whale_flow() {
        let candles = vec![
            (1_700_000_000, 1.0, 1.2, 0.9, 1.15, 100_000.0), // close near high -> net buy
            (1_700_086_400, 1.15, 1.2, 0.8, 0.85, 80_000.0), // close near low -> net sell
        ];
        let nf = build_daily_netflow(&candles).unwrap();
        assert_eq!(nf["estimated"], true);
        assert_eq!(nf["daysCount"], 2);
        assert_eq!(nf["netBuyDays"], 1);

        let people = vec![
            ("0xwhale1".to_string(), 50.0, None, false), // 5% of 1000
            ("0xsmall".to_string(), 1.0, None, false),   // 0.1%
        ];
        let transfers = vec![
            json!({
                "from": { "hash": "0xpool" },
                "to": { "hash": "0xwhale1" },
                "total": { "value": "10", "decimals": "0" },
                "transaction_hash": "0xtx1",
                "timestamp": "2026-12-18T10:00:00Z"
            }),
        ];
        let wf = compute_whale_flow(&people, 1000.0, 1.0, Some(2.0), &[], &transfers).unwrap();
        assert_eq!(wf["whaleCount"], 1);
        assert_eq!(wf["totalSharePct"], 5.0);
        assert_eq!(wf["inflowUsd"], 20.0);
        assert_eq!(wf["netUsd"], 20.0);
    }
}

#[cfg(test)]
mod answer_tests {
    use super::*;

    fn read_all() -> Value {
        json!({ "pools": true, "contract": true, "sellTest": true, "holders": true })
    }

    /// Every power the security check can report becomes a warning, and none of them passes as good.
    #[test]
    fn no_flag_is_ever_lost() {
        let jup = ["the mint authority is still set: more can be created", "the freeze authority is still set: holders' tokens can be frozen", "the top holders own 61% of the supply", "the creator still holds 12% of the supply", "under $10k of liquidity: hard to sell", "low organic trading score: much of the volume may be bots", "Jupiter does not list it: no liquid market to sell it in", "a flag nobody wrote words for"];
        for f in GOPLUS_FLAGS.iter().map(|x| x.1).chain(jup) {
            for renounced in [true, false] {
                let safety = json!({ "checked": true, "honeypot": false, "flags": [f], "details": { "ownerRenounced": renounced, "ownerGone": renounced } });
                let p = points_of(&[], &safety, &read_all(), None, None);
                assert!(p.first().is_some_and(|x| x["level"] != "good"), "{f} is lost: {p:?}");
            }
        }
        let all: Vec<&str> = GOPLUS_FLAGS.iter().map(|x| x.1).collect();
        let p = points_of(&[], &json!({ "flags": all }), &read_all(), None, None);
        assert_eq!(p.iter().filter(|x| x["level"] != "good").count(), all.len(), "each flag has its own words");
    }

    /// PEPE's case: the powers are in the code, but the owner is the zero address.
    #[test]
    fn powers_without_an_owner_are_one_line_and_only_when_sure() {
        let sure = json!({ "owner_address": "0x0000000000000000000000000000000000000000", "hidden_owner": "0", "can_take_back_ownership": "0", "is_proxy": "0", "is_mintable": "0", "slippage_modifiable": "0", "owner_change_balance": "0" });
        assert!(owner_gone(&sure));
        let say = |gone: bool, flags: &[&str]| -> Vec<String> {
            let signals: Vec<(&str, String)> = flags.iter().map(|f| ("warn", f.to_string())).collect();
            let p = points_of(&signals, &json!({ "flags": flags, "details": { "ownerRenounced": true, "ownerGone": gone } }), &read_all(), None, None);
            p.iter().map(|x| format!("{} {}", x["level"].as_str().unwrap(), x["text"].as_str().unwrap())).collect()
        };
        let both = ["Transfers can be paused", "Wallets can be blacklisted"];
        assert_eq!(say(true, &both), ["care Its code can stop transfers or block wallets, but it has no owner"]);
        assert_eq!(say(true, &both[1..]), ["care Its code can block wallets, but it has no owner"]);
        assert_eq!(say(true, &both[..1]), ["care Its code can stop transfers, but it has no owner"]);
        assert_eq!(say(false, &both), ["serious Transfers can be stopped", "care Wallets can be blocked"]);
        // One thing not known, or a sign of another admin: the plain warnings stay.
        for k in sure.as_object().unwrap().keys() {
            for v in [Value::Null, json!(""), json!("1")] {
                let mut g = sure.clone();
                g[k] = v;
                assert!(!owner_gone(&g), "{k}");
            }
        }
    }

    /// Market cap and pool money of real tokens, read on 2026-12-25.
    #[test]
    fn only_a_cap_without_any_money_behind_it_is_marked() {
        assert!(!cap_reliable(125_500_000.0, 29.84, false), "SAFEMOON");
        for (name, cap, liq) in [("LEO", 5_819_739_192.0, 3_052.0), ("MX", 129_953_564.0, 8_775.0), ("CHZ", 59_207_895.0, 10_427.0), ("ATOM", 530_986_344.0, 45_111.0), ("WBT", 7_145_401_250.0, 664_539.0), ("KO", 149_935.0, 18_549.0), ("small", 40_000.0, 20.0)] {
            assert!(cap_reliable(cap, liq, false), "{name}");
        }
        assert!(cap_reliable(50_000_000.0, 0.0, true), "a tokenized stock without a pool");
    }

    #[test]
    fn what_was_not_read_never_looks_safe() {
        let good = vec![json!({ "level": "good", "text": "Plenty of money in its pools" })];
        assert_eq!(answer_of(&good, &read_all(), 95.0)["level"], "good");
        for k in ["pools", "contract", "sellTest", "holders"] {
            let mut r = read_all();
            r[k] = json!(false);
            let a = answer_of(&good, &r, 95.0);
            assert!(a["level"] != "good" && a["note"].is_string(), "{k}: {a}");
        }
        // Solana has no sell test: that alone is not a gap.
        let mut r = read_all();
        r["sellTest"] = Value::Null;
        assert_eq!(answer_of(&good, &r, 95.0)["level"], "good");
    }

    #[test]
    fn a_trap_is_named_as_one() {
        let sig = |t: &'static str, x: &str| vec![(t, x.to_string())];
        let say = |s: &[(&str, String)], safety: Value| { let p = points_of(s, &safety, &read_all(), None, None); answer_of(&p, &read_all(), 90.0) };
        assert_eq!(say(&[], json!({ "honeypot": true }))["text"], "You cannot sell this token");
        assert_eq!(say(&sig("bad", "Sell tax is 25%"), json!({}))["level"], "bad");
        assert_eq!(say(&[], json!({ "buyTaxPct": 100.0, "sellTaxPct": 0.0 }))["level"], "bad");
        assert_eq!(say(&sig("warn", "Thin liquidity at $40K"), json!({}))["level"], "careful");
        assert_eq!(answer_of(&points_of(&[], &json!({}), &read_all(), None, Some(2)), &read_all(), 90.0)["level"], "careful");
        assert_eq!(say(&sig("bad", "Only $900 of liquidity: one trade can move the price a lot"), json!({}))["level"], "bad");
        assert_eq!(say(&[], json!({ "flags": ["Has a hidden owner"] }))["level"], "careful");
        assert_eq!(say(&[], json!({ "flags": ["Owner can change balances"] }))["level"], "bad");
    }

    /// Real Postgres, an empty database: SCAN_TEST_DB=postgres://... cargo test a_scan_speaks -- --ignored
    #[tokio::test]
    #[ignore = "needs an empty Postgres"]
    async fn a_scan_speaks_for_its_token_for_a_day() {
        let url = std::env::var("SCAN_TEST_DB").unwrap();
        unsafe { std::env::set_var("DATABASE_URL", &url) };
        let db = crate::store::Index::open().await.db.unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        let full = |at: i64, score: f64| json!({ "at": at, "symbol": "ABC", "score": score, "flags": ["Owner can mint more tokens"], "honeypot": false, "proxy": true, "lpLockedPct": 0.8, "liquidity": 5e4, "pillars": { "safety": score } });
        let save = |chain: &'static str, token: &'static str, score: f64, grade: Value| { let db = db.clone(); async move {
            save_and_load_daily_snapshots(Some(&db), chain, token, score, Some(100), None, None, None, 1e4, 1e3, None, None, &[], &grade).await
        } };
        let (a, b, c) = ("0x00000000000000000000000000000000000000aa", "0x00000000000000000000000000000000000000bb", "0x00000000000000000000000000000000000000cc");
        assert!(grade_stored(Some(&db), 8453, a).await.is_none());
        save("base", a, 71.0, full(now, 71.0)).await;
        // A later scan that could not read everything does not replace the complete one.
        save("base", a, 20.0, json!({})).await;
        let g = grade_stored(Some(&db), 8453, &a.to_uppercase().replace("0X", "0x")).await.unwrap();
        assert_eq!((g.score, g.flags.len(), g.honeypot, g.proxy, g.lp_locked_pct, g.symbol.as_str()), (Some(71.0), 1, false, true, Some(0.8), "ABC"));
        assert!(grade_stored(Some(&db), 1, a).await.is_none() && grade_now(8453, a).is_none());
        // Too old, never complete, no database: no grade.
        save("base", b, 60.0, full(now - GRADE_MS - 1, 60.0)).await;
        save("base", c, 90.0, json!({})).await;
        assert!(grade_stored(Some(&db), 8453, b).await.is_none() && grade_stored(Some(&db), 8453, c).await.is_none() && grade_stored(None, 8453, a).await.is_none());
        // The others to compare with: complete scans, and days from before scans were marked.
        sqlx::query("INSERT INTO token_scan_daily (chain, token, day, score, liquidity_usd, volume_24h_usd, updated_at) VALUES ('base', '0xold', '2026-12-01', 40, 9, 9, $1), ('base', '0xgone', '2026-01-01', 1, 1, 1, 5)").bind(now / 1000).execute(&db).await.unwrap();
        let f = build_fleet(&*stored_fleet(Some(&db)).await);
        assert_eq!((&f["n"], &f["sorted"]["score"], &f["sorted"]["liquidity"]), (&json!(3), &json!([40.0, 60.0, 71.0]), &json!([9.0, 5e4, 5e4])));
        assert_eq!(f["scoreBand"]["median"], 60.0);
        assert_eq!(f["pillars"]["safety"]["p75"], 71.0);
    }
}
