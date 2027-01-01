//! pendle_markets: fixed rates on Pendle. Buying a PT (principal token) locks today's implied APY until the market's
//! expiry: the PT redeems 1:1 for the underlying then. From Pendle's public API, kept 15 minutes.
//!
//! One question gives the live markets of every chain Pendle runs on, so a new chain appears by itself. BTB builds on the
//! chains in CHAINS; the others are shown to look at only.

use crate::tools::{opt_num, opt_str, ToolError};
use serde_json::{json, Map, Value};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// The chains build_pendle works on.
pub const CHAINS: &[i64] = &[1, 8453, 42161, 56, 10, 999, 9745, 143, 146];

static CACHE: LazyLock<Mutex<Option<(Instant, Vec<(i64, Value)>)>>> = LazyLock::new(Default::default);

pub(crate) async fn markets(http: &reqwest::Client) -> Vec<(i64, Value)> {
    if let Some((at, v)) = CACHE.lock().unwrap().as_ref() && at.elapsed() < Duration::from_mins(15) {
        return v.clone();
    }
    let mut out = everywhere(http).await.unwrap_or_default();
    if out.is_empty() {
        let pages = futures::future::join_all(CHAINS.iter().map(|c| async move {
            let v: Value = http.get(format!("https://api-v2.pendle.finance/core/v1/{c}/markets/active")).timeout(Duration::from_secs(12)).send().await.ok()?.json().await.ok()?;
            Some((*c, v["markets"].as_array().cloned().unwrap_or_default()))
        }))
        .await;
        out = pages.into_iter().flatten().flat_map(|(c, list)| list.into_iter().map(move |m| (c, m))).collect();
    }
    if !out.is_empty() {
        *CACHE.lock().unwrap() = Some((Instant::now(), out.clone()));
        crate::feedgen::bump();
    }
    out
}

async fn everywhere(http: &reqwest::Client) -> Option<Vec<(i64, Value)>> {
    let v: Value = http.get("https://api-v2.pendle.finance/core/v1/markets/all?isActive=true").timeout(Duration::from_secs(15)).send().await.ok()?.error_for_status().ok()?.json().await.ok()?;
    whole(&v)
}

/// The markets with their chain. None when the answer is only a part of all, or no list.
fn whole(v: &Value) -> Option<Vec<(i64, Value)>> {
    let l = v["markets"].as_array()?;
    if v["total"].as_u64().is_some_and(|t| t > l.len() as u64) {
        return None;
    }
    l.iter().map(|m| Some((m["chainId"].as_i64()?, m.clone()))).collect()
}

/// Whether a market is what was asked for: part of its name, or the start of the name of the project behind it ("DAWN" for
/// USD.infra). Short words are only looked for in the name: "eth" is not Ethena.
fn is_asked(m: &Value, q: &str, name_only: bool) -> bool {
    let has = |k: &str, f: &dyn Fn(&str) -> bool| m[k].as_str().is_some_and(|s| f(&s.to_lowercase()));
    has("name", &|s| s.contains(q)) || !name_only && q.len() >= 4 && has("protocol", &|s| s.starts_with(q))
}

/// The smallest size shown when none is given. Someone who asks for a token wants its market also when it is small.
fn smallest(asked: bool) -> f64 {
    if asked { 10_000.0 } else { 500_000.0 }
}

pub async fn pendle_markets(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let q = opt_str(a, "token")?.map(|s| s.to_lowercase());
    let chain = match opt_str(a, "chain")? {
        Some(c) => Some(crate::lite::rpc_chain_id(&c).ok_or_else(|| ToolError(format!("Unknown chain \"{c}\".")))?),
        None => None,
    };
    let min_liq = opt_num(a, "minLiquidityUsd")?.unwrap_or(smallest(q.is_some()));
    let name_only = crate::tools::opt_bool(a, "nameOnly")?.unwrap_or(false);
    let min_days = opt_num(a, "minDays")?.unwrap_or(7.0);
    let now = chrono::Utc::now();
    let mut rows: Vec<(f64, Value)> = Vec::new();
    let mut small = 0;
    for (c, m) in markets(http).await {
        if chain.is_some_and(|x| x != c) {
            continue;
        }
        let name = m["name"].as_str().unwrap_or("");
        if q.as_ref().is_some_and(|q| !is_asked(&m, q, name_only)) {
            continue;
        }
        let liq = m["details"]["liquidity"].as_f64().unwrap_or(0.0);
        let Some(expiry) = m["expiry"].as_str().and_then(|e| chrono::DateTime::parse_from_rfc3339(e).ok()) else { continue };
        let days = (expiry.with_timezone(&chrono::Utc) - now).num_hours() as f64 / 24.0;
        if days < min_days {
            continue;
        }
        if liq < min_liq {
            small += 1;
            continue;
        }
        let fixed = m["details"]["impliedApy"].as_f64().unwrap_or(0.0) * 100.0;
        let addr = |k: &str| m[k].as_str().and_then(|s| s.split_once('-')).map(|(_, a)| a.to_string());
        rows.push((fixed, json!({
            "chain": crate::tokens::chain_name(c), "chainId": c, "market": m["address"], "name": name, "project": m["protocol"].as_str().filter(|s| !s.is_empty()),
            "fixedApyPct": crate::pools::num((fixed * 100.0).round() / 100.0),
            "maturity": expiry.format("%Y-%m-%d").to_string(), "daysLeft": days.round(),
            "liquidityUsd": crate::pools::num(liq.round()),
            "underlyingApyRangePct": { "min": m["details"]["yieldRange"]["min"].as_f64().map(|x| crate::pools::num((x * 10000.0).round() / 100.0)), "max": m["details"]["yieldRange"]["max"].as_f64().map(|x| crate::pools::num((x * 10000.0).round() / 100.0)) },
            "pt": addr("pt"), "underlying": addr("underlyingAsset"),
            "how": if CHAINS.contains(&c) { json!("build_pendle buys the PT in one sign link, sells it before maturity and redeems it after. It takes the market's own token, or any token that can be swapped into it.") } else { json!(format!("To look at only: BTB builds nothing for Pendle on this chain. On Pendle: https://app.pendle.finance/trade/markets/{}/swap?view=pt", m["address"].as_str().unwrap_or(""))) },
        })));
    }
    rows.sort_by(|x, y| y.0.total_cmp(&x.0));
    let n = opt_num(a, "limit")?.unwrap_or(15.0).clamp(1.0, 50.0) as usize;
    let total = rows.len();
    let mut notes = vec![
        "fixedApyPct is locked by buying the PT and holding it to maturity: it redeems 1:1 for the underlying then. Selling before maturity gets the market price, which can be lower.".to_string(),
        "The fixed rate is in the underlying token (e.g. sUSDe, wstETH): it carries that token's own risks. Not financial advice.".to_string(),
    ];
    if small > 0 {
        notes.push(format!("{small} more fit but hold less than ${min_liq:.0}. A small market gives a worse price the more you put in; minLiquidityUsd shows them."));
    }
    Ok(json!({
        "matches": total, "markets": rows.into_iter().take(n).map(|(_, v)| v).collect::<Vec<_>>(),
        "smallerLeftOut": small, "notes": notes,
    }))
}

pub fn definition(read: &Value) -> Value {
    json!({ "name": "pendle_markets", "title": "Fixed rates (Pendle)",
        "description": "Fixed yields on Pendle: each active market's fixed APY (locked by buying its PT and holding to maturity), maturity date, days left, liquidity and the underlying's recent APY range, on every chain Pendle runs on (Ethereum, Base, Arbitrum, BNB Chain, HyperEVM, Plasma, Monad, X Layer...). build_pendle locks one in on most of them; the row says when it cannot. Answers \"can I lock a fixed rate on my USDe / ETH\".",
        "inputSchema": { "type": "object", "properties": {
            "token": { "type": "string", "description": "Part of the market name or of the project behind it, e.g. \"sUSDe\", \"wstETH\", \"Dawn\"." },
            "chain": { "type": "string" }, "minLiquidityUsd": { "type": "number", "description": "Default 500000, or 10000 when token is given." },
            "minDays": { "type": "number", "description": "Only markets with at least this many days left. Default 7." },
            "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
        } }, "annotations": read })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_market_is_found_by_its_project() {
        // Dawn on Base, 2026-12-31: $24,772 inside and a name that does not say Dawn.
        let m = json!({ "chainId": 8453, "name": "USD.infra", "protocol": "DAWN", "details": { "liquidity": 24772.0 } });
        assert!(is_asked(&m, "dawn", false) && is_asked(&m, "infra", true) && !is_asked(&m, "usde", false) && !is_asked(&json!({}), "dawn", false));
        assert!(!is_asked(&m, "dawn", true) && !is_asked(&json!({ "name": "USDe", "protocol": "Ethena" }), "eth", false));
        assert!(24_772.0 >= smallest(true) && 24_772.0 < smallest(false));
    }

    #[test]
    fn a_part_of_the_list_is_not_taken_for_all() {
        let one = json!({ "chainId": 196, "name": "USDG" });
        assert_eq!(whole(&json!({ "total": 1, "markets": [one] })).unwrap()[0].0, 196);
        assert!(whole(&json!({ "total": 2, "markets": [one] })).is_none());
        assert!(whole(&json!({ "message": "x" })).is_none() && whole(&json!({ "markets": [{ "name": "no chain" }] })).is_none());
    }

    #[tokio::test]
    #[ignore = "asks Pendle"]
    async fn dawn_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        for a in [json!({ "token": "dawn" }), json!({ "chain": "x layer" }), json!({ "limit": 1 })] {
            let v = pendle_markets(a.as_object().unwrap(), &http).await.ok().unwrap();
            println!("{a}: {}", serde_json::to_string_pretty(&v).unwrap());
            assert!(v["matches"].as_u64() > Some(0));
        }
    }
}
