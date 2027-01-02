//! High-demand DeFi intelligence tools backed by keyless public APIs & on-chain RPCs:
//! - Hyperliquid perpetuals (`perp_markets`, `perp_positions`, `perp_history`)
//! - Polymarket prediction markets (`prediction_markets`)
//! - DefiLlama protocol TVL/revenue (`protocol_tvl`), stablecoin flows (`stablecoin_flows`), hacks (`defi_hacks`)
//! - Multi-chain live gas tracker (`gas_prices`)
//! - On-chain ENS forward & reverse resolution (`resolve_name`)
//! - Macro Crypto Fear & Greed + global market dominance (`market_sentiment`)

use crate::lite::token_chain_id;
use crate::pools::round2;
use crate::rpcpool;
use crate::tools::{bad, opt_str, ToolError};
use serde_json::{json, Map, Value};
use sha3::{Digest, Keccak256};
use std::collections::HashMap;
use std::sync::{LazyLock, RwLock};
use std::time::{Duration, Instant};

pub fn definitions(read: &Value) -> Vec<Value> {
    vec![
        json!({
            "name": "perp_markets",
            "title": "Hyperliquid perp prices, OI & funding rates",
            "description": "Live Hyperliquid perpetual futures markets: mark price, 24h change, 24h volume, open interest, and hourly/annualized funding rates. Sort by funding, volume, or openInterest to spot funding-rate arbitrage.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "coin": { "type": "string", "description": "Optional coin filter, e.g. BTC, ETH, SOL, HYPE." },
                    "sortBy": { "type": "string", "enum": ["volume", "funding", "fundingAbs", "openInterest"], "description": "Sort order. Default: volume." },
                    "limit": { "type": "integer", "description": "Max markets to return (1-100). Default: 25." }
                }
            },
            "annotations": read
        }),
        json!({
            "name": "perp_positions",
            "title": "Hyperliquid wallet perp positions & PnL",
            "description": "Read any wallet's live Hyperliquid perpetual positions, account equity, margin used, leverage, entry price, liquidation price, and unrealized PnL.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "wallet": { "type": "string", "description": "EVM 0x wallet address on Hyperliquid." }
                },
                "required": ["wallet"]
            },
            "annotations": read
        }),
        json!({
            "name": "perp_history",
            "title": "Hyperliquid wallet trade history, funding and realized PnL",
            "description": "A wallet's Hyperliquid perp track record over the last days: trades, volume, realized PnL, fees, funding paid or received, win rate, the result per coin, the latest trades, and its week, month and all-time PnL. Pairs with perp_positions for what is open now.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "wallet": { "type": "string", "description": "0x wallet address or ENS name." },
                    "days": { "type": "number", "minimum": 1, "maximum": 180, "description": "How many days back. Default 30." }
                },
                "required": ["wallet"]
            },
            "annotations": read
        }),
        json!({
            "name": "prediction_markets",
            "title": "Polymarket live prediction markets & odds",
            "description": "Search and rank active Polymarket prediction markets by 24h volume or liquidity with live Yes/No probabilities, spread, volume, and end dates.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Optional keyword filter, e.g. Bitcoin, Fed, ETH, election." },
                    "sortBy": { "type": "string", "enum": ["volume24h", "volume", "liquidity"], "description": "Sort order. Default: volume24h." },
                    "limit": { "type": "integer", "description": "Max markets (1-50). Default: 20." }
                }
            },
            "annotations": read
        }),
        json!({
            "name": "protocol_tvl",
            "title": "DeFi protocol TVL, fees & revenue",
            "description": "Look up DeFi protocols by TVL, 1d/7d TVL change, category, chains, and 24h/7d/30d protocol fees & revenue from DefiLlama.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Optional protocol name or slug, e.g. aave, uniswap, morpho, aerodrome." },
                    "category": { "type": "string", "description": "Optional category filter, e.g. Dexs, Lending, Liquid Staking, Bridge." },
                    "chain": { "type": "string", "description": "Optional chain filter, e.g. Ethereum, Base, Solana, Arbitrum." },
                    "limit": { "type": "integer", "description": "Max protocols (1-50). Default: 20." }
                }
            },
            "annotations": read
        }),
        json!({
            "name": "stablecoin_flows",
            "title": "Global & per-chain stablecoin supply flows",
            "description": "Track global stablecoin market caps (USDT, USDC, USDe, DAI, etc.) and per-chain stablecoin supply & 7d net inflows/outflows.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "chain": { "type": "string", "description": "Optional chain name to highlight, e.g. Ethereum, Base, Solana, Arbitrum." },
                    "limit": { "type": "integer", "description": "Max stablecoins & chains to return (1-50). Default: 15." }
                }
            },
            "annotations": read
        }),
        json!({
            "name": "defi_hacks",
            "title": "Recent DeFi hacks & exploit alerts",
            "description": "Check recent DeFi exploits and security incidents (protocol, chain, amount lost, attack technique, date) so agents can warn users before interacting with compromised protocols.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Optional protocol name or chain filter." },
                    "limit": { "type": "integer", "description": "Max incidents (1-50). Default: 20." }
                }
            },
            "annotations": read
        }),
        json!({
            "name": "gas_prices",
            "title": "Live multi-chain gas prices & tx costs",
            "description": "Live gas price (gwei or lamports), estimated USD cost for a transfer, swap, and LP mint across Ethereum, Base, Arbitrum, Optimism, Polygon, BNB Chain, Gnosis, Robinhood Chain, and Solana, plus the last 24 Ethereum base fees for history charts.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "chain": { "type": "string", "description": "Optional single chain (e.g. ethereum, base, polygon, gnosis, solana). Omit for all major chains." }
                }
            },
            "annotations": read
        }),
        json!({
            "name": "resolve_name",
            "title": "Resolve ENS name <-> Ethereum address",
            "description": "On-chain ENS forward resolution (vitalik.eth -> 0x...) and reverse resolution (0x... -> primary .eth name) directly via Ethereum RPC.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "ENS name (e.g. vitalik.eth) OR 0x Ethereum address for reverse lookup." }
                },
                "required": ["name"]
            },
            "annotations": read
        }),
        json!({
            "name": "market_sentiment",
            "title": "Crypto Fear & Greed Index & global macro stats",
            "description": "Live Crypto Fear & Greed Index (today + 7-day trend) paired with global crypto market cap, 24h volume, and BTC/ETH dominance.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            },
            "annotations": read
        }),
    ]
}

fn limit_arg(a: &Map<String, Value>, default: usize, max: usize) -> usize {
    a.get("limit")
        .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
        .map(|n| (n as usize).clamp(1, max))
        .unwrap_or(default)
}

fn f64_of(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0.0)
}

// ---- 1. Hyperliquid perp_markets ----

/// Every Hyperliquid perp with its price, day change, volume and funding, read at most every 30 seconds.
pub async fn perp_rows(http: &reqwest::Client) -> Result<Vec<Value>, ToolError> {
    static CACHE: LazyLock<RwLock<Option<(Instant, Vec<Value>)>>> = LazyLock::new(|| RwLock::new(None));
    if let Some(hit) = CACHE.read().ok().and_then(|g| g.as_ref().filter(|(t, _)| t.elapsed().as_secs() < 30).map(|(_, v)| v.clone())) {
        return Ok(hit);
    }
    {
        let resp: Value = http
            .post("https://api.hyperliquid.xyz/info")
            .json(&json!({ "type": "metaAndAssetCtxs" }))
            .timeout(Duration::from_secs(12))
            .send()
            .await
            .map_err(|e| ToolError(format!("Hyperliquid error: {e}")))?
            .json()
            .await
            .map_err(|e| ToolError(format!("Hyperliquid parse error: {e}")))?;
        let universe = resp.get(0).and_then(|m| m["universe"].as_array()).cloned().unwrap_or_default();
        let ctxs = resp.get(1).and_then(Value::as_array).cloned().unwrap_or_default();
        let mut built = Vec::with_capacity(universe.len());
        for (meta, ctx) in universe.iter().zip(ctxs.iter()) {
            let coin = meta["name"].as_str().unwrap_or("");
            if coin.is_empty() {
                continue;
            }
            let mark = f64_of(&ctx["markPx"]);
            let prev = f64_of(&ctx["prevDayPx"]);
            let chg_pct = if prev > 0.0 { ((mark - prev) / prev) * 100.0 } else { 0.0 };
            let funding_hr = f64_of(&ctx["funding"]);
            let funding_apr = funding_hr * 24.0 * 365.0 * 100.0;
            let oi_coins = f64_of(&ctx["openInterest"]);
            let oi_usd = oi_coins * mark;
            let vol_usd = f64_of(&ctx["dayNtlVlm"]);
            built.push(json!({
                "coin": coin,
                "markPrice": mark,
                "change24hPct": round2(chg_pct),
                "volume24hUsd": round2(vol_usd),
                "openInterestUsd": round2(oi_usd),
                "fundingHourlyPct": (funding_hr * 100.0 * 10000.0).round() / 10000.0,
                "fundingAprPct": round2(funding_apr),
                "maxLeverage": meta["maxLeverage"],
            }));
        }
        if let Ok(mut g) = CACHE.write() {
            *g = Some((Instant::now(), built.clone()));
        }
        Ok(built)
    }
}

pub async fn perp_markets(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let rows = perp_rows(http).await?;

    let coin_q = opt_str(a, "coin")?.map(|s| s.to_uppercase());
    let sort_by = opt_str(a, "sortBy")?.unwrap_or_else(|| "volume".into());
    let limit = limit_arg(a, 25, 100);

    let mut filtered: Vec<Value> = rows
        .into_iter()
        .filter(|r| match &coin_q {
            Some(q) => r["coin"].as_str().unwrap_or("").to_uppercase().contains(q),
            None => true,
        })
        .collect();

    filtered.sort_by(|x, y| {
        let key = |v: &Value| match sort_by.as_str() {
            "funding" => f64_of(&v["fundingAprPct"]),
            "fundingAbs" => f64_of(&v["fundingAprPct"]).abs(),
            "openInterest" => f64_of(&v["openInterestUsd"]),
            _ => f64_of(&v["volume24hUsd"]),
        };
        key(y).partial_cmp(&key(x)).unwrap_or(std::cmp::Ordering::Equal)
    });

    let total = filtered.len();
    filtered.truncate(limit);
    Ok(json!({
        "exchange": "Hyperliquid",
        "sortBy": sort_by,
        "totalMarkets": total,
        "returned": filtered.len(),
        "markets": filtered,
    }))
}

// ---- 2. Hyperliquid perp_positions ----

pub async fn perp_positions(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let wallet = opt_str(a, "wallet")?.or(opt_str(a, "address")?).ok_or_else(|| bad("wallet (0x...) is required"))?;
    if !(wallet.len() == 42 && wallet.starts_with("0x")) {
        return Err(bad("wallet must be a valid 0x EVM address"));
    }
    let resp: Value = http
        .post("https://api.hyperliquid.xyz/info")
        .json(&json!({ "type": "clearinghouseState", "user": wallet }))
        .timeout(Duration::from_secs(12))
        .send()
        .await
        .map_err(|e| ToolError(format!("Hyperliquid error: {e}")))?
        .json()
        .await
        .map_err(|e| ToolError(format!("Hyperliquid parse error: {e}")))?;

    let margin = &resp["marginSummary"];
    let positions: Vec<Value> = resp["assetPositions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|ap| {
            let p = &ap["position"];
            let szi = f64_of(&p["szi"]);
            if szi == 0.0 {
                return None;
            }
            Some(json!({
                "coin": p["coin"],
                "side": if szi > 0.0 { "long" } else { "short" },
                "size": szi.abs(),
                "entryPrice": f64_of(&p["entryPx"]),
                "positionValueUsd": round2(f64_of(&p["positionValue"])),
                "unrealizedPnlUsd": round2(f64_of(&p["unrealizedPnl"])),
                "returnOnEquityPct": round2(f64_of(&p["returnOnEquity"]) * 100.0),
                "liquidationPrice": p["liquidationPx"].as_str().and_then(|s| s.parse::<f64>().ok()),
                "leverage": p["leverage"]["value"],
                "marginUsedUsd": round2(f64_of(&p["marginUsed"])),
            }))
        })
        .collect();

    Ok(json!({
        "exchange": "Hyperliquid",
        "wallet": wallet.to_lowercase(),
        "accountValueUsd": round2(f64_of(&margin["accountValue"])),
        "totalMarginUsedUsd": round2(f64_of(&margin["totalMarginUsed"])),
        "totalNotionalUsd": round2(f64_of(&margin["totalNtlPos"])),
        "withdrawableUsd": round2(f64_of(&resp["withdrawable"])),
        "openPositions": positions.len(),
        "positions": positions,
    }))
}

// ---- 2b. Hyperliquid perp_history ----

async fn hl_info(http: &reqwest::Client, body: Value) -> Result<Value, ToolError> {
    http.post("https://api.hyperliquid.xyz/info")
        .json(&body)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| ToolError(format!("Hyperliquid error: {e}")))?
        .json()
        .await
        .map_err(|e| ToolError(format!("Hyperliquid parse error: {e}")))
}

pub async fn perp_history(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let wallet = opt_str(a, "wallet")?.ok_or_else(|| bad("wallet (0x...) is required"))?.trim().to_lowercase();
    if !crate::launchpads::is_addr(&wallet) {
        return Err(bad("wallet must be a 0x address (or an ENS name)"));
    }
    let days = crate::tools::opt_num(a, "days")?.unwrap_or(30.0).clamp(1.0, 180.0);
    let now = chrono::Utc::now().timestamp_millis();
    let start = now - (days * 86_400_000.0) as i64;
    let (fills, portfolio) = futures::join!(
        hl_info(http, json!({ "type": "userFillsByTime", "user": wallet, "startTime": start, "endTime": now, "aggregateByTime": true })),
        hl_info(http, json!({ "type": "portfolio", "user": wallet })),
    );
    let fills = fills?;
    let fills: &[Value] = fills.as_array().map(|v| v.as_slice()).unwrap_or(&[]);
    // Hyperliquid answers at most 2000 fills, the newest: then the window really starts at the oldest one returned.
    let capped = fills.len() >= 2000;
    let first_fill = fills.iter().filter_map(|f| f["time"].as_i64()).min();
    let from = if capped { first_fill.unwrap_or(start) } else { start };
    let iso = |ms: i64| chrono::DateTime::from_timestamp_millis(ms).map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
    // Funding comes oldest first in pages of up to 500: read forward from the window's start.
    let funding: Result<Vec<Value>, ToolError> = async {
        let mut all = Vec::new();
        let mut cursor = from;
        for _ in 0..12 {
            let page = hl_info(http, json!({ "type": "userFunding", "user": wallet, "startTime": cursor, "endTime": now })).await?;
            let page = page.as_array().cloned().unwrap_or_default();
            let last = page.iter().filter_map(|f| f["time"].as_i64()).max();
            let n = page.len();
            all.extend(page);
            match last {
                Some(t) if n >= 500 && t >= cursor => cursor = t + 1,
                _ => break,
            }
        }
        Ok(all)
    }
    .await;

    #[derive(Default)]
    struct Coin { trades: u32, volume: f64, pnl: f64, fees: f64, funding: f64, wins: u32, losses: u32 }
    let mut coins: HashMap<String, Coin> = HashMap::new();
    let (mut volume, mut pnl, mut fees, mut wins, mut losses) = (0.0, 0.0, 0.0, 0u32, 0u32);
    for f in fills {
        let coin = f["coin"].as_str().unwrap_or("?").to_string();
        let notional = f64_of(&f["px"]) * f64_of(&f["sz"]);
        let closed = f64_of(&f["closedPnl"]);
        let fee = f64_of(&f["fee"]);
        let c = coins.entry(coin).or_default();
        c.trades += 1;
        c.volume += notional;
        c.pnl += closed;
        c.fees += fee;
        volume += notional;
        pnl += closed;
        fees += fee;
        if closed > 0.0 {
            c.wins += 1;
            wins += 1;
        } else if closed < 0.0 {
            c.losses += 1;
            losses += 1;
        }
    }
    let mut funding_total = 0.0;
    let funding_ok = funding.is_ok();
    for f in funding.ok().into_iter().flatten() {
        let usd = f64_of(&f["delta"]["usdc"]);
        funding_total += usd;
        if let Some(c) = f["delta"]["coin"].as_str() {
            coins.entry(c.to_string()).or_default().funding += usd;
        }
    }
    let mut by_coin: Vec<(String, Coin)> = coins.into_iter().collect();
    by_coin.sort_by(|x, y| (y.1.pnl + y.1.funding).abs().total_cmp(&(x.1.pnl + x.1.funding).abs()));
    let by_coin: Vec<Value> = by_coin
        .iter()
        .take(15)
        .map(|(coin, c)| {
            json!({
                "coin": coin, "trades": c.trades, "volumeUsd": round2(c.volume), "realizedPnlUsd": round2(c.pnl), "feesUsd": round2(c.fees),
                "fundingUsd": round2(c.funding), "netUsd": round2(c.pnl - c.fees + c.funding),
                "winRatePct": if c.wins + c.losses > 0 { Some(round2(c.wins as f64 / (c.wins + c.losses) as f64 * 100.0)) } else { None },
            })
        })
        .collect();
    let mut recent: Vec<&Value> = fills.iter().collect();
    recent.sort_by_key(|f| std::cmp::Reverse(f["time"].as_i64().unwrap_or(0)));
    let recent: Vec<Value> = recent
        .iter()
        .take(20)
        .map(|f| {
            json!({
                "time": chrono::DateTime::from_timestamp_millis(f["time"].as_i64().unwrap_or(0)).map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
                "coin": f["coin"], "action": f["dir"], "price": f64_of(&f["px"]), "size": f64_of(&f["sz"]),
                "realizedPnlUsd": round2(f64_of(&f["closedPnl"])), "feeUsd": round2(f64_of(&f["fee"])),
            })
        })
        .collect();
    // Account value and PnL over Hyperliquid's own windows (the perp account only).
    let window = |name: &str| -> Value {
        let p = portfolio.as_ref().ok().and_then(|v| v.as_array()).and_then(|a| a.iter().find(|x| x[0].as_str() == Some(name))).map(|x| x[1].clone());
        let last = |k: &str| p.as_ref().and_then(|p| p[k].as_array()).and_then(|a| a.last()).map(|x| round2(f64_of(&x[1])));
        json!({ "accountValueUsd": last("accountValueHistory"), "pnlUsd": last("pnlHistory"), "volumeUsd": p.as_ref().map(|p| round2(f64_of(&p["vlm"]))) })
    };
    Ok(json!({
        "exchange": "Hyperliquid",
        "wallet": wallet,
        "days": days,
        "covers": { "from": iso(from), "to": iso(now), "complete": !capped },
        "summary": {
            "trades": fills.len(),
            "volumeUsd": round2(volume),
            "realizedPnlUsd": round2(pnl),
            "feesUsd": round2(fees),
            "fundingUsd": if funding_ok { Some(round2(funding_total)) } else { None },
            "netUsd": round2(pnl - fees + funding_total),
            "winRatePct": if wins + losses > 0 { Some(round2(wins as f64 / (wins + losses) as f64 * 100.0)) } else { None },
            "closingTrades": wins + losses,
        },
        "byCoin": by_coin,
        "recentTrades": recent,
        "hyperliquidWindows": { "week": window("perpWeek"), "month": window("perpMonth"), "allTime": window("perpAllTime") },
        "notes": [
            "Realized PnL counts closed trades only; open positions are in perp_positions.",
            "Funding is positive when the wallet was paid, negative when it paid.",
            if capped { "A very active wallet: Hyperliquid returns at most its newest 2000 fills, so the totals cover the time in covers.from to now, not every day asked for." } else { "Every fill in the window is counted." },
        ],
    }))
}

// ---- 3. Polymarket prediction_markets ----

pub async fn prediction_markets(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    static CACHE: LazyLock<RwLock<Option<(Instant, Vec<Value>)>>> = LazyLock::new(|| RwLock::new(None));
    let rows: Vec<Value> = if let Some(hit) = CACHE.read().ok().and_then(|g| g.as_ref().filter(|(t, _)| t.elapsed().as_secs() < 60).map(|(_, v)| v.clone())) {
        hit
    } else {
        let resp: Value = http
            .get("https://gamma-api.polymarket.com/markets?active=true&closed=false&limit=150&order=volume24hr&ascending=false")
            .timeout(Duration::from_secs(12))
            .send()
            .await
            .map_err(|e| ToolError(format!("Polymarket error: {e}")))?
            .json()
            .await
            .map_err(|e| ToolError(format!("Polymarket parse error: {e}")))?;
        let built: Vec<Value> = resp
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| {
                let q = m["question"].as_str()?;
                let outcomes: Vec<String> = m["outcomes"]
                    .as_str()
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or_default();
                let prices: Vec<f64> = m["outcomePrices"]
                    .as_str()
                    .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
                    .map(|v| v.into_iter().map(|x| x.parse::<f64>().unwrap_or(0.0)).collect())
                    .unwrap_or_default();
                let odds: Vec<Value> = outcomes
                    .iter()
                    .zip(prices.iter())
                    .map(|(o, p)| json!({ "outcome": o, "probabilityPct": round2(p * 100.0) }))
                    .collect();
                let slug = m["slug"].as_str().unwrap_or("");
                Some(json!({
                    "question": q,
                    "slug": slug,
                    "url": if slug.is_empty() { Value::Null } else { json!(format!("https://polymarket.com/market/{slug}")) },
                    "odds": odds,
                    "volume24hUsd": round2(f64_of(&m["volume24hr"])),
                    "totalVolumeUsd": round2(f64_of(&m["volumeNum"])),
                    "liquidityUsd": round2(f64_of(&m["liquidityNum"])),
                    "endDate": m["endDate"],
                }))
            })
            .collect();
        if let Ok(mut g) = CACHE.write() {
            *g = Some((Instant::now(), built.clone()));
        }
        built
    };

    let query = opt_str(a, "query")?.map(|s| s.to_lowercase());
    let sort_by = opt_str(a, "sortBy")?.unwrap_or_else(|| "volume24h".into());
    let limit = limit_arg(a, 20, 50);

    let mut filtered: Vec<Value> = rows
        .into_iter()
        .filter(|m| match &query {
            Some(q) => m["question"].as_str().unwrap_or("").to_lowercase().contains(q),
            None => true,
        })
        .collect();

    filtered.sort_by(|x, y| {
        let key = |v: &Value| match sort_by.as_str() {
            "volume" => f64_of(&v["totalVolumeUsd"]),
            "liquidity" => f64_of(&v["liquidityUsd"]),
            _ => f64_of(&v["volume24hUsd"]),
        };
        key(y).partial_cmp(&key(x)).unwrap_or(std::cmp::Ordering::Equal)
    });

    let total = filtered.len();
    filtered.truncate(limit);
    Ok(json!({
        "venue": "Polymarket",
        "sortBy": sort_by,
        "matched": total,
        "returned": filtered.len(),
        "markets": filtered,
    }))
}

// ---- 4. DefiLlama protocol_tvl ----

pub async fn protocol_tvl(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    static CACHE: LazyLock<RwLock<Option<(Instant, Vec<Value>)>>> = LazyLock::new(|| RwLock::new(None));
    let rows: Vec<Value> = if let Some(hit) = CACHE.read().ok().and_then(|g| g.as_ref().filter(|(t, _)| t.elapsed().as_secs() < 300).map(|(_, v)| v.clone())) {
        hit
    } else {
        let (tvl_res, fees_res) = futures::join!(
            crate::bigjson::fetch(http.get("https://api.llama.fi/protocols").timeout(Duration::from_secs(15)), None, |mut p| {
                // Only the fields shown below; the rest of each row is large.
                (f64_of(&p["tvl"]) >= 1_000_000.0).then(|| ["name", "slug", "symbol", "category", "tvl", "change_1d", "change_7d", "mcap", "chains"].into_iter().map(|k| (k.to_string(), p[k].take())).collect::<Value>())
            }),
            http.get("https://api.llama.fi/overview/fees?excludeTotalDataChart=true&excludeTotalDataChartBreakdown=true").timeout(Duration::from_secs(15)).send(),
        );
        let tvl_rows = tvl_res.map_err(|e| ToolError(format!("DefiLlama protocols error: {e}")))?;
        let mut fees_map: HashMap<String, (f64, f64)> = HashMap::new();
        if let Ok(fr) = fees_res && let Ok(fv) = fr.json::<Value>().await {
            for p in fv["protocols"].as_array().into_iter().flatten() {
                if let Some(slug) = p["slug"].as_str() {
                    fees_map.insert(slug.to_lowercase(), (f64_of(&p["total24h"]), f64_of(&p["total30d"])));
                }
            }
        }
        let mut built: Vec<Value> = tvl_rows
            .iter()
            .filter_map(|p| {
                let tvl = f64_of(&p["tvl"]);
                if tvl < 1_000_000.0 {
                    return None;
                }
                let slug = p["slug"].as_str().unwrap_or("").to_lowercase();
                let (fees24h, fees30d) = fees_map.get(&slug).copied().unwrap_or((0.0, 0.0));
                let mcap = f64_of(&p["mcap"]);
                Some(json!({
                    "name": p["name"],
                    "slug": slug,
                    "symbol": p["symbol"],
                    "category": p["category"],
                    "tvlUsd": round2(tvl),
                    "change1dPct": round2(f64_of(&p["change_1d"])),
                    "change7dPct": round2(f64_of(&p["change_7d"])),
                    "mcapUsd": if mcap > 0.0 { json!(round2(mcap)) } else { Value::Null },
                    "fees24hUsd": if fees24h > 0.0 { json!(round2(fees24h)) } else { Value::Null },
                    "fees30dUsd": if fees30d > 0.0 { json!(round2(fees30d)) } else { Value::Null },
                    "chains": p["chains"].as_array().map(|c| c.iter().take(8).cloned().collect::<Vec<_>>()).unwrap_or_default(),
                }))
            })
            .collect();
        built.sort_by(|x, y| f64_of(&y["tvlUsd"]).partial_cmp(&f64_of(&x["tvlUsd"])).unwrap_or(std::cmp::Ordering::Equal));
        if let Ok(mut g) = CACHE.write() {
            *g = Some((Instant::now(), built.clone()));
        }
        built
    };

    let q = opt_str(a, "query")?.map(|s| s.to_lowercase());
    let cat = opt_str(a, "category")?.map(|s| s.to_lowercase());
    let chain = opt_str(a, "chain")?.map(|s| s.to_lowercase());
    let limit = limit_arg(a, 20, 50);

    let mut filtered: Vec<Value> = rows
        .into_iter()
        .filter(|p| {
            if let Some(ref qq) = q {
                let n = p["name"].as_str().unwrap_or("").to_lowercase();
                let sl = p["slug"].as_str().unwrap_or("");
                let sy = p["symbol"].as_str().unwrap_or("").to_lowercase();
                if !n.contains(qq) && !sl.contains(qq) && !sy.contains(qq) {
                    return false;
                }
            }
            if let Some(ref cc) = cat && !p["category"].as_str().unwrap_or("").to_lowercase().contains(cc) {
                return false;
            }
            if let Some(ref ch) = chain {
                let has = p["chains"].as_array().into_iter().flatten().any(|c| c.as_str().unwrap_or("").to_lowercase().contains(ch));
                if !has {
                    return false;
                }
            }
            true
        })
        .collect();

    let total = filtered.len();
    filtered.truncate(limit);
    Ok(json!({
        "source": "DefiLlama",
        "matched": total,
        "returned": filtered.len(),
        "protocols": filtered,
    }))
}

// ---- 5. DefiLlama stablecoin_flows ----

pub async fn stablecoin_flows(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    static CACHE: LazyLock<RwLock<Option<(Instant, Value)>>> = LazyLock::new(|| RwLock::new(None));
    let full: Value = if let Some(hit) = CACHE.read().ok().and_then(|g| g.as_ref().filter(|(t, _)| t.elapsed().as_secs() < 300).map(|(_, v)| v.clone())) {
        hit
    } else {
        let (st_res, ch_res) = futures::join!(
            http.get("https://stablecoins.llama.fi/stablecoins?includePrices=true").timeout(Duration::from_secs(15)).send(),
            http.get("https://stablecoins.llama.fi/stablecoinchains").timeout(Duration::from_secs(15)).send(),
        );
        let st_v: Value = st_res
            .map_err(|e| ToolError(format!("Stablecoins API error: {e}")))?
            .json()
            .await
            .map_err(|e| ToolError(format!("Stablecoins parse error: {e}")))?;
        let ch_v: Value = ch_res
            .map_err(|e| ToolError(format!("Stablecoin chains error: {e}")))?
            .json()
            .await
            .map_err(|e| ToolError(format!("Stablecoin chains parse error: {e}")))?;

        let mut coins: Vec<Value> = st_v["peggedAssets"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| {
                let cur = f64_of(&c["circulating"]["peggedUSD"]);
                let prev7 = f64_of(&c["circulatingPrevWeek"]["peggedUSD"]);
                let delta7 = cur - prev7;
                let pct7 = if prev7 > 0.0 { (delta7 / prev7) * 100.0 } else { 0.0 };
                json!({
                    "symbol": c["symbol"],
                    "name": c["name"],
                    "pegMechanism": c["pegMechanism"],
                    "priceUsd": c["price"],
                    "mcapUsd": round2(cur),
                    "change7dUsd": round2(delta7),
                    "change7dPct": round2(pct7),
                })
            })
            .filter(|c| f64_of(&c["mcapUsd"]) > 10_000_000.0)
            .collect();
        coins.sort_by(|x, y| f64_of(&y["mcapUsd"]).partial_cmp(&f64_of(&x["mcapUsd"])).unwrap_or(std::cmp::Ordering::Equal));
        let total_mcap: f64 = coins.iter().map(|c| f64_of(&c["mcapUsd"])).sum();

        let mut chains: Vec<Value> = ch_v
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| json!({ "chain": c["name"], "stablecoinMcapUsd": round2(f64_of(&c["totalCirculatingUSD"]["peggedUSD"])) }))
            .filter(|c| f64_of(&c["stablecoinMcapUsd"]) > 1_000_000.0)
            .collect();
        chains.sort_by(|x, y| f64_of(&y["stablecoinMcapUsd"]).partial_cmp(&f64_of(&x["stablecoinMcapUsd"])).unwrap_or(std::cmp::Ordering::Equal));

        let built = json!({ "totalStablecoinMcapUsd": round2(total_mcap), "stablecoins": coins, "chains": chains });
        if let Ok(mut g) = CACHE.write() {
            *g = Some((Instant::now(), built.clone()));
        }
        built
    };

    let limit = limit_arg(a, 15, 50);
    let chain_q = opt_str(a, "chain")?.map(|s| s.to_lowercase());
    let stablecoins: Vec<Value> = full["stablecoins"].as_array().cloned().unwrap_or_default().into_iter().take(limit).collect();
    let mut chains: Vec<Value> = full["chains"].as_array().cloned().unwrap_or_default();
    if let Some(ref cq) = chain_q {
        chains.retain(|c| c["chain"].as_str().unwrap_or("").to_lowercase().contains(cq));
    }
    chains.truncate(limit);

    Ok(json!({
        "source": "DefiLlama",
        "totalStablecoinMcapUsd": full["totalStablecoinMcapUsd"],
        "stablecoins": stablecoins,
        "chains": chains,
    }))
}

// ---- 6. DefiLlama defi_hacks ----

pub async fn defi_hacks(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    static CACHE: LazyLock<RwLock<Option<(Instant, Vec<Value>)>>> = LazyLock::new(|| RwLock::new(None));
    let rows: Vec<Value> = if let Some(hit) = CACHE.read().ok().and_then(|g| g.as_ref().filter(|(t, _)| t.elapsed().as_secs() < 900).map(|(_, v)| v.clone())) {
        hit
    } else {
        let resp: Value = http
            .get("https://api.llama.fi/hacks")
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| ToolError(format!("DefiLlama hacks error: {e}")))?
            .json()
            .await
            .map_err(|e| ToolError(format!("DefiLlama hacks parse error: {e}")))?;
        let mut built: Vec<Value> = resp
            .as_array()
            .into_iter()
            .flatten()
            .map(|h| {
                let ts = h["date"].as_i64().unwrap_or(0);
                let date_str = chrono::DateTime::from_timestamp(ts, 0).map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default();
                json!({
                    "protocol": h["name"],
                    "date": date_str,
                    "timestamp": ts,
                    "amountUsd": round2(f64_of(&h["amount"])),
                    "classification": h["classification"],
                    "technique": h["technique"],
                    "chains": h["chain"],
                    "source": h["source"],
                })
            })
            .collect();
        built.sort_by(|x, y| y["timestamp"].as_i64().unwrap_or(0).cmp(&x["timestamp"].as_i64().unwrap_or(0)));
        if let Ok(mut g) = CACHE.write() {
            *g = Some((Instant::now(), built.clone()));
        }
        built
    };

    let q = opt_str(a, "query")?.map(|s| s.to_lowercase());
    let limit = limit_arg(a, 20, 50);
    let mut filtered: Vec<Value> = rows
        .into_iter()
        .filter(|h| match &q {
            Some(qq) => {
                let n = h["protocol"].as_str().unwrap_or("").to_lowercase();
                let ch = h["chains"].to_string().to_lowercase();
                n.contains(qq) || ch.contains(qq)
            }
            None => true,
        })
        .collect();
    let matched = filtered.len();
    filtered.truncate(limit);
    Ok(json!({
        "source": "DefiLlama",
        "matched": matched,
        "returned": filtered.len(),
        "hacks": filtered,
    }))
}

// ---- 7. Multi-chain gas_prices ----

const GAS_CHAINS: &[(i64, &str, &str, f64)] = &[
    (1, "Ethereum", "ETH", 2500.0),
    (8453, "Base", "ETH", 2500.0),
    (42161, "Arbitrum", "ETH", 2500.0),
    (10, "Optimism", "ETH", 2500.0),
    (137, "Polygon", "POL", 0.35),
    (56, "BNB Chain", "BNB", 600.0),
    (100, "Gnosis", "xDAI", 1.0),
    (4663, "Robinhood Chain", "ETH", 2500.0),
];

async fn fetch_eth_base_fee_history(http: &reqwest::Client) -> Vec<f64> {
    let req = json!({
        "jsonrpc": "2.0", "id": 1, "method": "eth_feeHistory",
        "params": ["0x18", "latest", [50]]
    });
    let Ok(r) = rpcpool::post(http, 1, &req, Duration::from_secs(6)).await else { return Vec::new() };
    let mut out = Vec::new();
    for hex in r["result"]["baseFeePerGas"].as_array().into_iter().flatten().take(24) {
        if let Some(s) = hex.as_str() {
            if let Ok(wei) = u128::from_str_radix(s.trim_start_matches("0x"), 16) {
                let gwei = wei as f64 / 1e9;
                out.push((gwei * 10000.0).round() / 10000.0);
            }
        }
    }
    out
}

async fn fetch_solana_gas(http: &reqwest::Client) -> Value {
    let sol_usd = crate::prices::by_symbol("SOL")
        .into_iter()
        .filter(|(_, _, t)| t.live)
        .max_by(|a, b| a.2.pool_tvl.total_cmp(&b.2.pool_tvl))
        .map(|(_, _, p)| p.usd)
        .filter(|p| p.is_finite() && *p > 1.0)
        .unwrap_or(150.0);
    let rpc_url = std::env::var("SOLANA_RPC_URL").unwrap_or_else(|_| "https://api.mainnet-beta.solana.com".into());
    let mut prio_micro_lamports = 10_000u64;
    if let Ok(resp) = http
        .post(&rpc_url)
        .timeout(Duration::from_secs(6))
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "getRecentPrioritizationFees", "params": [] }))
        .send()
        .await
    {
        if let Ok(v) = resp.json::<Value>().await {
            let mut fees: Vec<u64> = v["result"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x["prioritizationFee"].as_u64())
                .filter(|&f| f > 0)
                .collect();
            if !fees.is_empty() {
                fees.sort_unstable();
                prio_micro_lamports = fees[fees.len() / 2];
            }
        }
    }
    let base_lamports = 5_000.0f64;
    // Compute unit estimates: transfer ~5k CU, swap ~120k CU, LP mint ~250k CU
    let cost_usd = |cu: f64| -> f64 {
        let lamports = base_lamports + (prio_micro_lamports as f64 * cu) / 1_000_000.0;
        let usd = (lamports / 1e9) * sol_usd;
        (usd * 100_000.0).round() / 100_000.0
    };
    json!({
        "chainId": "solana",
        "chain": "Solana",
        "nativeToken": "SOL",
        "baseFeeLamports": base_lamports as u64,
        "priorityFeeMicroLamports": prio_micro_lamports,
        "estCostUsd": {
            "transfer": cost_usd(5_000.0),
            "swap": cost_usd(120_000.0),
            "lpMint": cost_usd(250_000.0),
        }
    })
}

pub async fn gas_prices(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let chain_raw = opt_str(a, "chain")?;
    let want_solana_only = chain_raw.as_deref().is_some_and(|c| matches!(c.trim().to_lowercase().as_str(), "solana" | "sol"));
    let include_solana = chain_raw.is_none() || want_solana_only;
    let want_id = if want_solana_only { None } else { chain_raw.as_deref().and_then(token_chain_id) };
    let targets: Vec<(i64, &str, &str, f64)> = if want_solana_only {
        Vec::new()
    } else {
        match want_id {
            Some(id) => GAS_CHAINS.iter().copied().filter(|(cid, _, _, _)| *cid == id).collect(),
            None => GAS_CHAINS.to_vec(),
        }
    };
    if targets.is_empty() && !include_solana {
        return Err(bad("Unsupported chain for gas_prices (use ethereum, base, arbitrum, optimism, polygon, bnb, gnosis, robinhood, solana)"));
    }

    let include_eth_history = targets.iter().any(|(cid, _, _, _)| *cid == 1);
    let futs = targets.into_iter().map(|(cid, name, sym, approx_usd)| async move {
        let req = json!([
            { "jsonrpc": "2.0", "id": 1, "method": "eth_gasPrice", "params": [] },
            { "jsonrpc": "2.0", "id": 2, "method": "eth_maxPriorityFeePerGas", "params": [] },
        ]);
        let r = rpcpool::post(http, cid, &req, Duration::from_secs(6)).await.ok()?;
        let mut gas_wei = 0u128;
        let mut tip_wei = 0u128;
        for item in r.as_array().into_iter().flatten() {
            let id = item["id"].as_u64().unwrap_or(0);
            if let Some(hex) = item["result"].as_str() {
                let v = u128::from_str_radix(hex.trim_start_matches("0x"), 16).unwrap_or(0);
                if id == 1 {
                    gas_wei = v;
                } else if id == 2 {
                    tip_wei = v;
                }
            }
        }
        let gwei = gas_wei as f64 / 1e9;
        let tip_gwei = tip_wei as f64 / 1e9;
        let usd_for = |units: f64| ((gas_wei as f64 * units) / 1e18) * approx_usd;
        Some(json!({
            "chainId": cid,
            "chain": name,
            "nativeToken": sym,
            "gasPriceGwei": (gwei * 10000.0).round() / 10000.0,
            "priorityFeeGwei": (tip_gwei * 10000.0).round() / 10000.0,
            "estCostUsd": {
                "transfer": (usd_for(21_000.0) * 10000.0).round() / 10000.0,
                "swap": (usd_for(180_000.0) * 10000.0).round() / 10000.0,
                "lpMint": (usd_for(350_000.0) * 10000.0).round() / 10000.0,
            }
        }))
    });

    let (evm_res, sol_res, eth_base_fees) = futures::join!(
        futures::future::join_all(futs),
        async { if include_solana { Some(fetch_solana_gas(http).await) } else { None } },
        async { if include_eth_history { fetch_eth_base_fee_history(http).await } else { Vec::new() } }
    );

    let mut chains: Vec<Value> = evm_res.into_iter().flatten().collect();
    if let Some(sol) = sol_res {
        chains.push(sol);
    }
    Ok(json!({
        "count": chains.len(),
        "chains": chains,
        "ethBaseFeeHistoryGwei": eth_base_fees,
    }))
}

// ---- 8. On-chain ENS resolve_name ----

fn namehash(name: &str) -> [u8; 32] {
    let mut node = [0u8; 32];
    let clean = name.trim().to_lowercase();
    if clean.is_empty() {
        return node;
    }
    for label in clean.split('.').rev() {
        let mut lh = Keccak256::new();
        lh.update(label.as_bytes());
        let label_hash = lh.finalize();
        let mut nh = Keccak256::new();
        nh.update(node);
        nh.update(label_hash);
        node.copy_from_slice(&nh.finalize());
    }
    node
}

fn hex_of(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        use std::fmt::Write;
        let _ = write!(&mut s, "{x:02x}");
    }
    s
}

fn decode_abi_string(hex: &str) -> Option<String> {
    let h = hex.trim_start_matches("0x");
    if h.len() < 128 {
        return None;
    }
    let off = usize::from_str_radix(&h[48..64], 16).ok()? * 2;
    if h.len() < off + 64 {
        return None;
    }
    let len = usize::from_str_radix(&h[off + 48..off + 64], 16).ok()?.min(256);
    let start = off + 64;
    if h.len() < start + len * 2 {
        return None;
    }
    let bytes: Vec<u8> = (0..len).filter_map(|i| u8::from_str_radix(&h[start + i * 2..start + i * 2 + 2], 16).ok()).collect();
    String::from_utf8(bytes).ok().filter(|s| !s.is_empty())
}

pub async fn resolve_name(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    static CACHE: LazyLock<RwLock<HashMap<String, (Instant, Value)>>> = LazyLock::new(|| RwLock::new(HashMap::new()));
    let input = opt_str(a, "name")?
        .or(opt_str(a, "address")?)
        .ok_or_else(|| bad("name (e.g. vitalik.eth) or 0x address is required"))?;
    let key = input.trim().to_lowercase();
    if let Some(hit) = CACHE.read().ok().and_then(|g| g.get(&key).filter(|(t, _)| t.elapsed().as_secs() < 600).map(|(_, v)| v.clone())) {
        return Ok(hit);
    }

    const ENS_REGISTRY: &str = "0x00000000000C2E074eC69A0dFb2997BA6C7d2e1e";
    let is_addr = key.len() == 42 && key.starts_with("0x") && key[2..].chars().all(|c| c.is_ascii_hexdigit());
    let lookup_name = if is_addr {
        format!("{}.addr.reverse", &key[2..])
    } else {
        key.clone()
    };
    let nh = hex_of(&namehash(&lookup_name));

    // Step 1: resolver(bytes32 node) = 0x0178b8bf
    let r1 = rpcpool::post(
        http,
        1,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_call", "params": [{ "to": ENS_REGISTRY, "data": format!("0x0178b8bf{nh}") }, "latest"] }),
        Duration::from_secs(10),
    )
    .await
    .map_err(|e| ToolError(format!("ENS registry RPC error: {e}")))?;
    let res_hex = r1["result"].as_str().unwrap_or("").trim_start_matches("0x");
    if res_hex.len() < 64 || res_hex[24..64].chars().all(|c| c == '0') {
        return Ok(json!({ "input": input, "resolved": false, "address": Value::Null, "ensName": Value::Null }));
    }
    let resolver = format!("0x{}", &res_hex[24..64]);

    // Step 2: if reverse -> name(bytes32) = 0x691f3431, else addr(bytes32) = 0x3b3b57de
    let sel = if is_addr { "0x691f3431" } else { "0x3b3b57de" };
    let r2 = rpcpool::post(
        http,
        1,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "eth_call", "params": [{ "to": &resolver, "data": format!("{sel}{nh}") }, "latest"] }),
        Duration::from_secs(10),
    )
    .await
    .map_err(|e| ToolError(format!("ENS resolver RPC error: {e}")))?;
    let val_hex = r2["result"].as_str().unwrap_or("");

    let out = if is_addr {
        let ens = decode_abi_string(val_hex);
        json!({ "input": input, "kind": "reverse", "resolved": ens.is_some(), "address": key, "ensName": ens, "resolver": resolver })
    } else {
        let clean = val_hex.trim_start_matches("0x");
        let addr = (clean.len() >= 64 && !clean[24..64].chars().all(|c| c == '0')).then(|| format!("0x{}", &clean[24..64]));
        json!({ "input": input, "kind": "forward", "resolved": addr.is_some(), "ensName": key, "address": addr, "resolver": resolver })
    };

    if let Ok(mut g) = CACHE.write() {
        if g.len() > 512 {
            g.clear();
        }
        g.insert(key, (Instant::now(), out.clone()));
    }
    Ok(out)
}

// ---- 9. market_sentiment ----

pub async fn market_sentiment(http: &reqwest::Client) -> Result<Value, ToolError> {
    static CACHE: LazyLock<RwLock<Option<(Instant, Value)>>> = LazyLock::new(|| RwLock::new(None));
    if let Some(hit) = CACHE.read().ok().and_then(|g| g.as_ref().filter(|(t, _)| t.elapsed().as_secs() < 300).map(|(_, v)| v.clone())) {
        return Ok(hit);
    }

    let (fng_res, cg_res) = futures::join!(
        http.get("https://api.alternative.me/fng/?limit=7").timeout(Duration::from_secs(10)).send(),
        http.get("https://api.coingecko.com/api/v3/global").timeout(Duration::from_secs(10)).send(),
    );

    let fng: Vec<Value> = if let Ok(r) = fng_res && let Ok(v) = r.json::<Value>().await {
        v["data"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|d| json!({ "value": d["value"].as_str().and_then(|s| s.parse::<u32>().ok()), "classification": d["value_classification"], "timestamp": d["timestamp"] }))
            .collect()
    } else {
        Vec::new()
    };

    let global = if let Ok(r) = cg_res && let Ok(v) = r.json::<Value>().await {
        let d = &v["data"];
        // A refused call answers without these numbers: not known, never zero.
        if !d["total_market_cap"]["usd"].is_number() { Value::Null } else { json!({
            "totalMarketCapUsd": round2(f64_of(&d["total_market_cap"]["usd"])),
            "totalVolume24hUsd": round2(f64_of(&d["total_volume"]["usd"])),
            "marketCapChange24hPct": round2(f64_of(&d["market_cap_change_percentage_24h_usd"])),
            "btcDominancePct": round2(f64_of(&d["market_cap_percentage"]["btc"])),
            "ethDominancePct": round2(f64_of(&d["market_cap_percentage"]["eth"])),
            "activeCryptocurrencies": d["active_cryptocurrencies"],
        }) }
    } else {
        Value::Null
    };

    let out = json!({
        "fearAndGreed": fng.first().cloned().unwrap_or(Value::Null),
        "fearAndGreed7d": fng,
        "globalMarket": global,
    });
    if let Ok(mut g) = CACHE.write() {
        *g = Some((Instant::now(), out.clone()));
    }
    Ok(out)
}
