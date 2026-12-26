//! pendle_markets: fixed rates on Pendle. Buying a PT (principal token) locks today's implied APY until the market's
//! expiry: the PT redeems 1:1 for the underlying then. From Pendle's public API, kept 15 minutes.

use crate::tools::{opt_num, opt_str, ToolError};
use serde_json::{json, Map, Value};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

pub const CHAINS: &[i64] = &[1, 8453, 42161, 56, 10, 999, 9745, 143, 146];

static CACHE: LazyLock<Mutex<Option<(Instant, Vec<(i64, Value)>)>>> = LazyLock::new(Default::default);

pub(crate) async fn markets(http: &reqwest::Client) -> Vec<(i64, Value)> {
    if let Some((at, v)) = CACHE.lock().unwrap().as_ref() && at.elapsed() < Duration::from_mins(15) {
        return v.clone();
    }
    let pages = futures::future::join_all(CHAINS.iter().map(|c| async move {
        let v: Value = http.get(format!("https://api-v2.pendle.finance/core/v1/{c}/markets/active")).timeout(Duration::from_secs(12)).send().await.ok()?.json().await.ok()?;
        Some((*c, v["markets"].as_array().cloned().unwrap_or_default()))
    }))
    .await;
    let out: Vec<(i64, Value)> = pages.into_iter().flatten().flat_map(|(c, list)| list.into_iter().map(move |m| (c, m))).collect();
    if !out.is_empty() {
        *CACHE.lock().unwrap() = Some((Instant::now(), out.clone()));
        crate::feedgen::bump();
    }
    out
}

pub async fn pendle_markets(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let q = opt_str(a, "token")?.map(|s| s.to_lowercase());
    let chain = match opt_str(a, "chain")? {
        Some(c) => Some(crate::lite::token_chain_id(&c).ok_or_else(|| ToolError(format!("Unknown chain \"{c}\".")))?),
        None => None,
    };
    let min_liq = opt_num(a, "minLiquidityUsd")?.unwrap_or(500_000.0);
    let min_days = opt_num(a, "minDays")?.unwrap_or(7.0);
    let now = chrono::Utc::now();
    let mut rows: Vec<(f64, Value)> = Vec::new();
    for (c, m) in markets(http).await {
        if chain.is_some_and(|x| x != c) {
            continue;
        }
        let name = m["name"].as_str().unwrap_or("");
        if q.as_ref().is_some_and(|q| !name.to_lowercase().contains(q.as_str())) {
            continue;
        }
        let liq = m["details"]["liquidity"].as_f64().unwrap_or(0.0);
        let Some(expiry) = m["expiry"].as_str().and_then(|e| chrono::DateTime::parse_from_rfc3339(e).ok()) else { continue };
        let days = (expiry.with_timezone(&chrono::Utc) - now).num_hours() as f64 / 24.0;
        if liq < min_liq || days < min_days {
            continue;
        }
        let fixed = m["details"]["impliedApy"].as_f64().unwrap_or(0.0) * 100.0;
        let addr = |k: &str| m[k].as_str().and_then(|s| s.split_once('-')).map(|(_, a)| a.to_string());
        rows.push((fixed, json!({
            "chain": crate::tokens::chain_name(c), "chainId": c, "market": m["address"], "name": name,
            "fixedApyPct": crate::pools::num((fixed * 100.0).round() / 100.0),
            "maturity": expiry.format("%Y-%m-%d").to_string(), "daysLeft": days.round(),
            "liquidityUsd": crate::pools::num(liq.round()),
            "underlyingApyRangePct": { "min": m["details"]["yieldRange"]["min"].as_f64().map(|x| crate::pools::num((x * 10000.0).round() / 100.0)), "max": m["details"]["yieldRange"]["max"].as_f64().map(|x| crate::pools::num((x * 10000.0).round() / 100.0)) },
            "pt": addr("pt"), "underlying": addr("underlyingAsset"),
            "how": "build_pendle buys the PT with any token in one sign link, sells it before maturity and redeems it after.",
        })));
    }
    rows.sort_by(|x, y| y.0.total_cmp(&x.0));
    let n = opt_num(a, "limit")?.unwrap_or(15.0).clamp(1.0, 50.0) as usize;
    let total = rows.len();
    Ok(json!({
        "matches": total, "markets": rows.into_iter().take(n).map(|(_, v)| v).collect::<Vec<_>>(),
        "notes": [
            "fixedApyPct is locked by buying the PT and holding it to maturity: it redeems 1:1 for the underlying then. Selling before maturity gets the market price, which can be lower.",
            "The fixed rate is in the underlying token (e.g. sUSDe, wstETH): it carries that token's own risks. Not financial advice.",
        ],
    }))
}

pub fn definition(read: &Value) -> Value {
    json!({ "name": "pendle_markets", "title": "Fixed rates (Pendle)",
        "description": "Fixed yields on Pendle: each active market's fixed APY (locked by buying its PT and holding to maturity), maturity date, days left, liquidity and the underlying's recent APY range, on Ethereum, Base, Arbitrum, BNB Chain, Optimism, HyperEVM, Plasma, Monad and Sonic. build_pendle locks one in. Answers \"can I lock a fixed rate on my USDe / ETH\".",
        "inputSchema": { "type": "object", "properties": {
            "token": { "type": "string", "description": "Part of the market name, e.g. \"sUSDe\", \"wstETH\", \"USDC\"." },
            "chain": { "type": "string" }, "minLiquidityUsd": { "type": "number", "description": "Default 500000." },
            "minDays": { "type": "number", "description": "Only markets with at least this many days left. Default 7." },
            "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
        } }, "annotations": read })
}
