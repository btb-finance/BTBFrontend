//! Arbitrage scanner tools (Item 2): read-only ranked opportunity scanners.
//!
//! 1. `funding_basis_scan`: perp funding and basis spreads from the multi-venue collector (`funding.rs`).
//! 2. `price_gap_scan`: DEX-to-DEX, chain-to-chain, and bridged-vs-native price gaps from live pool prices (`prices.rs`).
//! 3. `depeg_watch`: stablecoin, LST, and LRT peg deviations with yield context (`prices.rs`, `store.rs`).
//! 4. `liquidations_upcoming`: Aave/lending loan health & high-utilization markets (`lend.rs`, `store.rs`).
//! 5. `new_listings`: newly launched tokens and fresh high-activity pools (`launchpads.rs`, `pumpmeta.rs`, pool snapshot).
//! 6. `market_now`: the few things of all of the above that a person should know right now, as sentences.
//!
//! Every scanner row includes `gasUsd`, `priceImpactPct`, `bridgeTimeSec`, and `tokenRisk`.

use crate::tools::{opt_str, Ctx, ToolError};
use serde_json::{json, Map, Value};
use std::collections::HashMap;

fn r2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

fn r4(x: f64) -> f64 {
    (x * 10_000.0).round() / 10_000.0
}

fn chain_name(cid: i64) -> &'static str {
    match cid {
        1 => "Ethereum",
        10 => "Optimism",
        56 => "BNB Chain",
        100 => "Gnosis",
        130 => "Unichain",
        137 => "Polygon",
        146 => "Sonic",
        999 => "HyperEVM",
        143 => "Monad",
        4663 => "Robinhood Chain",
        5000 => "Mantle",
        5042 => "Arc",
        8453 => "Base",
        42161 => "Arbitrum",
        43114 => "Avalanche",
        59144 => "Linea",
        80094 => "Berachain",
        534352 => "Scroll",
        _ => "EVM",
    }
}

/// A price with at least four digits that say something: 0.00001234 stays itself, where `r4` made it zero.
fn px(x: f64) -> f64 {
    if x >= 1.0 || x <= 0.0 { return r4(x); }
    let k = 10f64.powi(3 - x.log10().floor() as i32);
    (x * k).round() / k
}

/// Fetch live swap gas cost per chain id using `intel::gas_prices`, with safe fallback.
async fn gas_by_chain(http: &reqwest::Client) -> HashMap<i64, f64> {
    let mut out = HashMap::new();
    if let Ok(v) = crate::intel::gas_prices(&Map::new(), http).await {
        for c in v["chains"].as_array().into_iter().flatten() {
            if let (Some(cid), Some(swap_usd)) = (c["chainId"].as_i64(), c["estCostUsd"]["swap"].as_f64()) {
                out.insert(cid, r4(swap_usd));
            }
        }
    }
    out
}

/// Approximate constant-product price impact % for `trade_usd` against `pool_tvl_usd`.
fn est_price_impact_pct(trade_usd: f64, pool_tvl_usd: f64) -> Value {
    if !pool_tvl_usd.is_finite() || pool_tvl_usd <= 0.0 {
        return json!("unavailable");
    }
    // Half-pool depth approximation: impact ~= trade / (tvl / 2) * 100.
    let pct = (trade_usd / (pool_tvl_usd * 0.5)) * 100.0;
    json!(r4(pct.min(100.0)))
}

/// Coarse token risk grade based on pool depth, cross-pool agreement, and whether the symbol is blue-chip/verified.
fn token_risk_grade(symbol: &str, tvl_usd: f64, live: bool, pools: usize) -> Value {
    let s = symbol.to_uppercase();
    let bluechip = matches!(
        s.as_str(),
        "ETH" | "WETH" | "BTC" | "WBTC" | "CBBTC" | "USDC" | "USDT" | "DAI" | "USDS" | "SOL" | "WSOL" | "WSTETH" | "STETH" | "RETH" | "CBETH" | "WEETH" | "LINK" | "UNI" | "AAVE" | "AERO"
    );
    let level = if !live || tvl_usd < 50_000.0 {
        "high"
    } else if bluechip && tvl_usd >= 500_000.0 {
        "low"
    } else if tvl_usd >= 200_000.0 && pools >= 2 {
        "medium"
    } else {
        "high"
    };
    json!({
        "level": level,
        "poolTvlUsd": r2(tvl_usd),
        "liveLiquidity": live,
        "pricingPools": pools,
    })
}

fn risk_rank(level: &str) -> u8 {
    match level.trim().to_lowercase().as_str() {
        "low" => 0,
        "medium" => 1,
        _ => 2,
    }
}

/// 1. `funding_basis_scan`: ranked funding rate and basis opportunities with gas, impact, bridge time, and token risk.
pub async fn funding_basis_scan(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let trade_usd = a.get("tradeSizeUsd").and_then(|v| v.as_f64()).unwrap_or(10_000.0).max(100.0);
    let min_apr = a.get("minAprPct").and_then(|v| v.as_f64()).unwrap_or(8.0);
    let limit = a.get("limit").and_then(|v| v.as_u64()).unwrap_or(30).clamp(1, 100) as usize;

    let mut fa = Map::new();
    fa.insert("minAprPct".into(), json!(min_apr));
    fa.insert("limit".into(), json!(limit));
    for k in ["mode", "symbol", "minOpenInterestUsd", "maxPriceGapPct", "steadyOnly"] {
        if let Some(v) = a.get(k) {
            fa.insert(k.into(), v.clone());
        }
    }
    let arb = crate::funding::funding_arb(&fa)?;
    let gas_map = gas_by_chain(ctx.http).await;
    let base_gas = gas_map.get(&8453).copied().or_else(|| gas_map.get(&42161).copied()).unwrap_or(0.05);

    let mut opps = Vec::new();
    for o in arb["opportunities"].as_array().into_iter().flatten() {
        let sym = o["symbol"].as_str().unwrap_or("");
        let kind = o["kind"].as_str().unwrap_or("perp_vs_perp");
        let oi = o["minOpenInterestUsd"].as_f64().or_else(|| o["openInterestUsd"].as_f64()).unwrap_or(0.0);
        let risk_level = if oi >= 5_000_000.0 { "low" } else if oi >= 500_000.0 { "medium" } else { "high" };
        let impact = if oi > 0.0 { json!(r4((trade_usd / oi * 100.0).min(25.0))) } else { json!("unavailable") };
        opps.push(json!({
            "kind": kind,
            "symbol": sym,
            "spreadAprPct": o["spreadAprPct"],
            "basisPct": o["basisPct"].as_f64().or_else(|| o["priceGapPct"].as_f64()),
            "longVenue": o["longVenue"].as_str().unwrap_or("On-chain spot"),
            "shortVenue": o["shortVenue"],
            "estRoundTripFeesPct": o["estRoundTripFeesPct"],
            "breakEvenDays": o["breakEvenDays"],
            "steady": o["steady"],
            "gasUsd": if kind == "spot_vs_perp" { json!(r4(base_gas * 2.0)) } else { json!(0.0) },
            "priceImpactPct": impact,
            "bridgeTimeSec": if kind == "spot_vs_perp" { json!(0) } else { json!("unavailable") },
            "tokenRisk": { "level": risk_level, "openInterestUsd": oi },
        }));
    }

    Ok(json!({
        "scanner": "funding_basis_scan",
        "tradeSizeUsd": trade_usd,
        "coverage": arb["coverage"],
        "reporting": arb["reporting"],
        "tracked": arb["tracked"],
        "count": opps.len(),
        "opportunities": opps,
        "risks": arb["risks"],
    }))
}

/// 2. `price_gap_scan`: DEX-to-DEX, chain-to-chain, and bridged-vs-native price gaps from live `prices.rs` ticks.
pub async fn price_gap_scan(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let min_gap_pct = a.get("minGapPct").and_then(|v| v.as_f64()).unwrap_or(0.25).max(0.05);
    let trade_usd = a.get("tradeSizeUsd").and_then(|v| v.as_f64()).unwrap_or(5_000.0).max(100.0);
    let limit = a.get("limit").and_then(|v| v.as_u64()).unwrap_or(30).clamp(1, 100) as usize;
    let sym_filter = opt_str(a, "symbol")?.map(|s| s.trim().to_uppercase());
    let min_pool = num_arg(a, "minPoolTvlUsd").unwrap_or(0.0);
    let min_net = num_arg(a, "minNetProfitUsd");
    let max_risk = opt_str(a, "maxTokenRisk")?.map(|s| risk_rank(&s));

    let gas_map = gas_by_chain(ctx.http).await;
    let symbols = crate::prices::live_symbols();

    let mut opps: Vec<Value> = Vec::new();
    for (sym, _) in symbols {
        if sym_filter.as_ref().is_some_and(|f| *f != sym) {
            continue;
        }
        let entries = crate::prices::by_symbol(&sym);
        let live: Vec<_> = entries.into_iter().filter(|(_, _, t)| t.live && t.usd > 0.0 && t.pool_tvl >= 50_000.0).collect();
        if live.len() < 2 {
            continue;
        }
        let Some(low) = live.iter().min_by(|a, b| a.2.usd.total_cmp(&b.2.usd)) else { continue };
        let Some(high) = live.iter().max_by(|a, b| a.2.usd.total_cmp(&b.2.usd)) else { continue };
        if low.2.usd <= 0.0 || (low.0 == high.0 && low.1 == high.1) {
            continue;
        }
        let gap_pct = (high.2.usd - low.2.usd) / low.2.usd * 100.0;
        if gap_pct < min_gap_pct || gap_pct > 50.0 {
            // Skip >50% gaps as likely different tokens sharing a ticker symbol.
            continue;
        }
        let same_chain = low.0 == high.0;
        let gas_buy = gas_map.get(&low.0).copied().unwrap_or(0.25);
        let gas_sell = gas_map.get(&high.0).copied().unwrap_or(0.25);
        let total_gas = r4(gas_buy + gas_sell);
        let min_tvl = low.2.pool_tvl.min(high.2.pool_tvl);
        let impact_buy = (trade_usd / (low.2.pool_tvl * 0.5)) * 100.0;
        let impact_sell = (trade_usd / (high.2.pool_tvl * 0.5)) * 100.0;
        let total_impact = r4((impact_buy + impact_sell).min(100.0));
        let gross_profit = trade_usd * (gap_pct / 100.0);
        let net_profit = gross_profit - (trade_usd * total_impact / 100.0) - total_gas;

        opps.push(json!({
            "kind": if same_chain { "dex_to_dex" } else { "chain_to_chain" },
            "symbol": sym,
            "gapPct": r4(gap_pct),
            "buy": { "chain": chain_name(low.0), "chainId": low.0, "address": low.1, "priceUsd": px(low.2.usd), "pool": low.2.pool, "poolTvlUsd": r2(low.2.pool_tvl) },
            "sell": { "chain": chain_name(high.0), "chainId": high.0, "address": high.1, "priceUsd": px(high.2.usd), "pool": high.2.pool, "poolTvlUsd": r2(high.2.pool_tvl) },
            "tradeSizeUsd": trade_usd,
            "estGrossProfitUsd": r2(gross_profit),
            "estNetProfitUsd": r2(net_profit),
            "gasUsd": total_gas,
            "priceImpactPct": total_impact,
            "bridgeTimeSec": if same_chain { 0 } else { 120 },
            "tokenRisk": token_risk_grade(&sym, min_tvl, true, low.2.pools.min(high.2.pools)),
        }));
    }

    opps.retain(|o| {
        min_net.is_none_or(|m| o["estNetProfitUsd"].as_f64().is_some_and(|n| n >= m))
            && max_risk.is_none_or(|m| risk_rank(o["tokenRisk"]["level"].as_str().unwrap_or("high")) <= m)
            && o["tokenRisk"]["poolTvlUsd"].as_f64().unwrap_or(0.0) >= min_pool
    });
    opps.sort_by(|a, b| b["gapPct"].as_f64().unwrap_or(0.0).total_cmp(&a["gapPct"].as_f64().unwrap_or(0.0)));
    opps.truncate(limit);

    Ok(json!({
        "scanner": "price_gap_scan",
        "tradeSizeUsd": trade_usd,
        "minGapPct": min_gap_pct,
        "count": opps.len(),
        "opportunities": opps,
        "note": "Prices come from live 10-second on-chain pool reads (prices.rs). estNetProfitUsd subtracts gas and price impact, not the swap fees of the two pools or a bridge fee. Gaps above 50% are excluded to filter unrelated tokens sharing a symbol.",
    }))
}

/// A number argument given as a number (JSON, MCP) or as text (a REST query string such as `?minDeviationPct=0.5`).
fn num_arg(a: &Map<String, Value>, k: &str) -> Option<f64> {
    match a.get(k)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
    .filter(|x| x.is_finite())
}

/// Ethereum liquid staking tokens and the call that gives each one's value in ETH (18 decimals).
const LST_RATE_CALLS: &[(&str, &str, &str)] = &[
    ("WSTETH", "0x7f39c581f595b53c5cb19bd0b3f8da6c935e2ca0", "0x035faf82"), // stEthPerToken()
    ("RETH", "0xae78736cd615f374d3085123a210448e74fc6393", "0xe6aa216c"),   // getExchangeRate()
    ("CBETH", "0xbe9895146f7af43049ca1c1ae358b0541ea49704", "0x3ba0b9a9"),  // exchangeRate()
    ("WEETH", "0xcd5fe23c85820f7b72d0926fc9b05b43e359b7ee", "0x679aefce"),  // getRate()
];

static LST_RATES: std::sync::LazyLock<std::sync::Mutex<(Option<std::time::Instant>, HashMap<String, f64>)>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new((None, HashMap::new())));

/// Each token's exchange rate to ETH, read from its own contract on Ethereum in one batch and kept 10 minutes. A rate
/// that fails to read, or reads outside 0.5 to 3, is left out (and the last good one kept).
async fn lst_rates(http: &reqwest::Client) -> HashMap<String, f64> {
    {
        let g = LST_RATES.lock().unwrap();
        if g.0.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(600)) {
            return g.1.clone();
        }
    }
    let body: Vec<Value> = LST_RATE_CALLS
        .iter()
        .enumerate()
        .map(|(i, (_, to, data))| json!({ "jsonrpc": "2.0", "id": i, "method": "eth_call", "params": [{ "to": to, "data": data }, "latest"] }))
        .collect();
    let mut fresh: HashMap<String, f64> = HashMap::new();
    if let Ok(Value::Array(replies)) = crate::rpcpool::post(http, 1, &Value::Array(body), std::time::Duration::from_secs(8)).await {
        for r in replies {
            let Some(i) = r["id"].as_u64().map(|i| i as usize) else { continue };
            let Some((sym, _, _)) = LST_RATE_CALLS.get(i) else { continue };
            let Some(hex) = r["result"].as_str().map(|h| h.trim_start_matches("0x")) else { continue };
            let digits = hex.trim_start_matches('0');
            if digits.is_empty() || digits.len() > 32 {
                continue;
            }
            let Ok(raw) = u128::from_str_radix(digits, 16) else { continue };
            let rate = raw as f64 / 1e18;
            if (0.5..3.0).contains(&rate) {
                fresh.insert(sym.to_string(), rate);
            }
        }
    }
    let mut g = LST_RATES.lock().unwrap();
    for (k, v) in fresh {
        g.1.insert(k, v);
    }
    g.0 = Some(std::time::Instant::now());
    g.1.clone()
}

/// 3. `depeg_watch`: stablecoins, LSTs, and LRTs compared against their target peg or reference asset.
pub async fn depeg_watch(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let min_dev_pct = num_arg(a, "minDeviationPct").unwrap_or(0.15).max(0.01);
    let trade_usd = num_arg(a, "tradeSizeUsd").unwrap_or(10_000.0).max(100.0);
    let gas_map = gas_by_chain(ctx.http).await;
    let rates = lst_rates(ctx.http).await;

    const STABLES: &[&str] = &["USDC", "USDT", "DAI", "USDS", "USDE", "PYUSD", "FDUSD", "FRAX", "GHO", "LUSD", "CRVUSD", "USDG", "RLUSD", "USD1"];
    // (symbol, category, ref_symbol). The fair ratio to the reference is each token's own exchange rate, read on
    // chain (lst_rates); stETH rebases, so its fair ratio is 1. A token whose rate cannot be read is left out rather
    // than compared with a guess: these rates grow every day, so a fixed number soon shows a false premium.
    const LSTS: &[(&str, &str, &str)] = &[("STETH", "lst", "WETH"), ("WSTETH", "lst", "WETH"), ("RETH", "lst", "WETH"), ("CBETH", "lst", "WETH"), ("WEETH", "lrt", "WETH")];

    let mut rows: Vec<Value> = Vec::new();
    let mut reporting = 0usize;
    let tracked = STABLES.len() + LSTS.len();

    for sym in STABLES {
        let entries = crate::prices::by_symbol(sym);
        let Some((cid, addr, best)) = entries.into_iter().filter(|(_, _, t)| t.live && t.usd > 0.0).max_by(|a, b| a.2.pool_tvl.total_cmp(&b.2.pool_tvl)) else {
            continue;
        };
        reporting += 1;
        let dev_pct = (best.usd - 1.0) * 100.0;
        if dev_pct.abs() < min_dev_pct {
            continue;
        }
        rows.push(json!({
            "category": "stablecoin",
            "symbol": sym,
            "chain": chain_name(cid),
            "chainId": cid,
            "address": addr,
            "priceUsd": r4(best.usd),
            "pegUsd": 1.0,
            "deviationPct": r4(dev_pct),
            "direction": if dev_pct < 0.0 { "discount" } else { "premium" },
            "gasUsd": gas_map.get(&cid).copied().unwrap_or(0.25),
            "priceImpactPct": est_price_impact_pct(trade_usd, best.pool_tvl),
            "bridgeTimeSec": 0,
            "tokenRisk": token_risk_grade(sym, best.pool_tvl, best.live, best.pools),
        }));
    }

    let ref_price = |sym: &str| -> Option<f64> {
        crate::prices::by_symbol(sym)
            .into_iter()
            .filter(|(_, _, t)| t.live && t.usd > 0.0)
            .max_by(|a, b| a.2.pool_tvl.total_cmp(&b.2.pool_tvl))
            .map(|(_, _, t)| t.usd)
    };
    let eth_px = ref_price("WETH");
    let sol_px = ref_price("SOL");

    for (sym, cat, ref_sym) in LSTS {
        let Some(ref_px) = (if *ref_sym == "WETH" { eth_px } else { sol_px }) else { continue };
        let fair_ratio = if *sym == "STETH" { 1.0 } else if let Some(r) = rates.get(*sym) { *r } else { continue };
        let entries = crate::prices::by_symbol(sym);
        let Some((cid, addr, best)) = entries.into_iter().filter(|(_, _, t)| t.live && t.usd > 0.0).max_by(|a, b| a.2.pool_tvl.total_cmp(&b.2.pool_tvl)) else {
            continue;
        };
        reporting += 1;
        let implied_ratio = best.usd / ref_px;
        let dev_pct = (implied_ratio - fair_ratio) / fair_ratio * 100.0;
        if dev_pct.abs() < min_dev_pct {
            continue;
        }
        rows.push(json!({
            "category": cat,
            "symbol": sym,
            "reference": ref_sym,
            "chain": chain_name(cid),
            "chainId": cid,
            "address": addr,
            "priceUsd": r4(best.usd),
            "impliedRatio": r4(implied_ratio),
            "referenceRatio": r4(fair_ratio),
            "referenceRatioSource": if *sym == "STETH" { "rebasing, 1:1" } else { "on-chain exchange rate" },
            "deviationPct": r4(dev_pct),
            "direction": if dev_pct < 0.0 { "discount" } else { "premium" },
            "gasUsd": gas_map.get(&cid).copied().unwrap_or(0.25),
            "priceImpactPct": est_price_impact_pct(trade_usd, best.pool_tvl),
            "bridgeTimeSec": 0,
            "tokenRisk": token_risk_grade(sym, best.pool_tvl, best.live, best.pools),
        }));
    }

    rows.sort_by(|a, b| b["deviationPct"].as_f64().unwrap_or(0.0).abs().total_cmp(&a["deviationPct"].as_f64().unwrap_or(0.0).abs()));

    Ok(json!({
        "scanner": "depeg_watch",
        "reporting": reporting,
        "tracked": tracked,
        "coverage": format!("{reporting} of {tracked} pegged assets reporting"),
        "minDeviationPct": min_dev_pct,
        "count": rows.len(),
        "alerts": rows,
    }))
}

/// 4. `liquidations_upcoming`: high-risk lending markets and optional wallet loan health checks.
pub async fn liquidations_upcoming(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let wallet = opt_str(a, "wallet")?;
    let limit = a.get("limit").and_then(|v| v.as_u64()).unwrap_or(25).clamp(1, 100) as usize;
    let gas_map = gas_by_chain(ctx.http).await;

    let mut items: Vec<Value> = Vec::new();
    let mut not_read = Value::Null;
    // If a specific wallet is provided, check its live loans on the main chains directly via lend::loan_health.
    if let Some(w) = wallet {
        let mut la = Map::new();
        la.insert("wallet".into(), json!(w));
        if let Ok(lh) = crate::lend::loan_health(&la, ctx).await {
            not_read = lh["notRead"].clone();
            for pos in lh["positions"].as_array().into_iter().flatten() {
                // Nothing borrowed there: nothing to liquidate.
                let Some(hf) = pos["healthFactor"].as_f64() else { continue };
                let cid = pos["chainId"].as_i64().unwrap_or(1);
                items.push(json!({
                    "kind": "wallet_loan",
                    "chain": pos["chain"],
                    "chainId": cid,
                    "protocol": pos["protocol"],
                    "market": pos["market"],
                    "healthFactor": r2(hf),
                    "collateralUsd": pos["collateralUsd"],
                    "debtUsd": pos["debtUsd"],
                    "urgency": if hf < 1.1 { "critical" } else if hf < 1.35 { "high" } else { "watch" },
                    "gasUsd": gas_map.get(&cid).copied().unwrap_or(0.25),
                    "priceImpactPct": "unavailable",
                    "bridgeTimeSec": 0,
                    "tokenRisk": { "level": if hf < 1.15 { "high" } else { "medium" } },
                }));
            }
        }
    }

    // Surface high-borrow-rate / stressed lending markets from our indexed yield store.
    let markets = ctx.index.markets.read().await;
    let mut lend_markets: Vec<_> = markets
        .values()
        .filter(|m| m.kind == "lend" && m.tvl_usd >= 100_000.0)
        .cloned()
        .collect();
    lend_markets.sort_by(|a, b| b.apy_base.total_cmp(&a.apy_base));
    for m in lend_markets.into_iter().take(limit) {
        let stress = if m.apy_base >= 15.0 { "high" } else if m.apy_base >= 8.0 { "elevated" } else { "normal" };
        items.push(json!({
            "kind": "lending_market_stress",
            "protocol": m.protocol,
            "chain": m.chain,
            "chainId": m.chain_id,
            "asset": m.asset_symbol,
            "supplyApyPct": r2(m.apy_base + m.apy_reward),
            "tvlUsd": r2(m.tvl_usd),
            "stressLevel": stress,
            "gasUsd": gas_map.get(&m.chain_id).copied().unwrap_or(0.25),
            "priceImpactPct": est_price_impact_pct(10_000.0, m.tvl_usd),
            "bridgeTimeSec": 0,
            "tokenRisk": { "level": if m.listed { "low" } else { "medium" }, "listed": m.listed },
        }));
    }

    Ok(json!({
        "scanner": "liquidations_upcoming",
        "count": items.len(),
        "opportunities": items,
        "notRead": not_read,
        "note": "Pass wallet to inspect its own loans (Aave V3, SparkLend, Morpho, Compound V3) approaching liquidation alongside stressed lending markets.",
    }))
}

/// 5. `new_listings`: newly discovered / high-turnover launchpad and DEX pools from the live snapshot.
pub async fn new_listings(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let chain_filter = opt_str(a, "chain")?.map(|c| c.trim().to_lowercase());
    let min_tvl = a.get("minTvlUsd").and_then(|v| v.as_f64()).unwrap_or(25_000.0);
    let trade_usd = a.get("tradeSizeUsd").and_then(|v| v.as_f64()).unwrap_or(2_500.0).max(100.0);
    let limit = a.get("limit").and_then(|v| v.as_u64()).unwrap_or(30).clamp(1, 100) as usize;

    let gas_map = gas_by_chain(ctx.http).await;
    let snap = ctx.snap;
    let mut candidates: Vec<_> = snap
        .pools
        .iter()
        .filter(|p| p.tvl() >= min_tvl && p.volume_24h_usd.unwrap_or(0.0) >= min_tvl * 0.5)
        .filter(|p| chain_filter.as_ref().is_none_or(|c| p.chain.to_lowercase().contains(c.as_str())))
        .filter(|p| {
            // Focus on fresh/launchpad or high volume-to-TVL discovery pools.
            let src = p.source.as_deref().unwrap_or("").to_lowercase();
            let vol_ratio = p.volume_24h_usd.unwrap_or(0.0) / p.tvl().max(1.0);
            src.contains("dexscreener") || src.contains("pump") || src.contains("clanker") || vol_ratio >= 1.5
        })
        .collect();
    candidates.sort_by(|a, b| {
        let ra = a.volume_24h_usd.unwrap_or(0.0) / a.tvl().max(1.0);
        let rb = b.volume_24h_usd.unwrap_or(0.0) / b.tvl().max(1.0);
        rb.total_cmp(&ra)
    });

    let mut out = Vec::new();
    for p in candidates.into_iter().take(limit) {
        let cid = p.chain_id.map(|c| c as i64).unwrap_or(0);
        let tvl = p.tvl();
        let vol = p.volume_24h_usd.unwrap_or(0.0);
        let vol_to_tvl = r2(vol / tvl.max(1.0));
        out.push(json!({
            "pair": p.pair,
            "chain": p.chain,
            "chainId": cid,
            "dex": p.dex.as_deref().unwrap_or(&p.project),
            "poolId": p.id,
            "source": p.source,
            "tvlUsd": r2(tvl),
            "volume24hUsd": r2(vol),
            "volumeToTvl": vol_to_tvl,
            "apyPct": p.apy.map(r2),
            "gasUsd": gas_map.get(&cid).copied().map(|g| json!(g)).unwrap_or_else(|| json!("unavailable")),
            "priceImpactPct": est_price_impact_pct(trade_usd, tvl),
            "bridgeTimeSec": 0,
            "tokenRisk": {
                "level": if tvl < 100_000.0 { "high" } else if tvl < 500_000.0 { "medium" } else { "low" },
                "tvlUsd": r2(tvl),
                "note": "New and high-turnover pools carry elevated rug, volatility, and impermanent loss risk.",
            },
        }));
    }

    Ok(json!({
        "scanner": "new_listings",
        "minTvlUsd": min_tvl,
        "count": out.len(),
        "listings": out,
    }))
}

/// "BNB Chain" as the site's pages want it in an address: "bnb".
pub fn site_chain(name: &str) -> String {
    match name.to_lowercase().as_str() {
        "bnb chain" | "bsc" | "binance" => "bnb".into(),
        "robinhood chain" => "robinhood".into(),
        x => x.replace(' ', "-"),
    }
}

/// The limits above which something is worth telling a person who did not ask about it.
const PEG_STABLE_PCT: f64 = 1.0;
const PEG_STAKED_PCT: f64 = 2.0;
const PEG_MIN_POOL_USD: f64 = 250_000.0;
const GAP_PCT: f64 = 5.0;
const GAP_MIN_POOL_USD: f64 = 1_000_000.0;
const HACK_USD: f64 = 1_000_000.0;
const HACK_DAYS: i64 = 7;
const GAS_SWAP_USD: f64 = 5.0;
const SUPPLY_PCT: f64 = 5.0;
const SUPPLY_MIN_USD: f64 = 1e9;
const LEND_MIN_USD: f64 = 1_000_000.0;

/// "$12.4M": a rounded amount for a sentence.
fn money(x: f64) -> String {
    if x >= 1e9 { format!("${:.1}B", x / 1e9) } else if x >= 1e6 { format!("${:.1}M", x / 1e6) } else if x >= 1e3 { format!("${:.0}K", x / 1e3) } else { format!("${x:.2}") }
}

/// What the scanners found, as plain sentences: worst first. `None` for a feed that could not be read.
struct Feeds { pegs: Option<Value>, gaps: Option<Value>, lending: Option<Value>, hacks: Option<Value>, gas: Option<Value>, supply: Option<Value> }

fn pick_alerts(f: &Feeds, now: i64) -> Value {
    let list = |v: &Option<Value>, k: &str| -> Vec<Value> { v.as_ref().and_then(|v| v[k].as_array().cloned()).unwrap_or_default() };
    let n = |v: &Value| v.as_f64().unwrap_or(0.0);
    let t = |v: &Value| v.as_str().unwrap_or("").to_string();
    let mut out: Vec<Value> = Vec::new();
    let mut add = |kind: &str, level: &str, title: String, detail: String, value: f64, link: String| {
        out.push(json!({ "kind": kind, "level": level, "title": title, "detail": detail, "value": value, "link": link }));
    };

    for a in list(&f.pegs, "alerts") {
        let (dev, stable) = (n(&a["deviationPct"]), a["category"] == "stablecoin");
        if dev.abs() < if stable { PEG_STABLE_PCT } else { PEG_STAKED_PCT } || n(&a["tokenRisk"]["poolTvlUsd"]) < PEG_MIN_POOL_USD {
            continue;
        }
        let side = if dev < 0.0 { "below" } else { "above" };
        let level = if dev < 0.0 && dev.abs() >= 2.0 { "bad" } else { "careful" };
        add("peg", level, format!("{} trades {:.1}% {side} {}", t(&a["symbol"]), dev.abs(), if stable { "$1" } else { "its value" }), format!("On {}, in its biggest pool.", t(&a["chain"])), dev, format!("/scan?chain={}&token={}", site_chain(&t(&a["chain"])), t(&a["address"])));
    }
    let mut recent: Vec<Value> = list(&f.hacks, "hacks").into_iter().filter(|h| n(&h["amountUsd"]) >= HACK_USD && now - h["timestamp"].as_i64().unwrap_or(0) <= HACK_DAYS * 86_400).collect();
    recent.sort_by(|a, b| n(&b["amountUsd"]).total_cmp(&n(&a["amountUsd"])));
    if let Some(h) = recent.first() {
        let day = chrono::DateTime::from_timestamp(h["timestamp"].as_i64().unwrap_or(0), 0).map(|d| d.format("%-d %B").to_string()).unwrap_or_default();
        add("hack", "bad", format!("{} lost {} in a hack", t(&h["protocol"]), money(n(&h["amountUsd"]))), format!("On {day}. Check if you have money there."), n(&h["amountUsd"]), "/market/hacks".into());
    }
    // One line for the others, so a bad week does not hide the rest of the news.
    if recent.len() > 1 {
        let sum: f64 = recent[1..].iter().map(|h| n(&h["amountUsd"])).sum();
        let names: Vec<String> = recent[1..].iter().take(3).map(|h| t(&h["protocol"])).collect();
        add("hack", "careful", format!("{} more {} this week took {}", recent.len() - 1, if recent.len() == 2 { "hack" } else { "hacks" }, money(sum)), format!("{}{}.", names.join(", "), if recent.len() > 4 { " and others" } else { "" }), sum, "/market/hacks".into());
    }
    if let Some(swap) = list(&f.gas, "chains").iter().find(|c| c["chainId"] == 1).and_then(|c| c["estCostUsd"]["swap"].as_f64()).filter(|s| *s >= GAS_SWAP_USD) {
        add("gas", "careful", format!("A swap on Ethereum costs {}", money(swap)), "Wait, or use a cheaper chain.".into(), swap, "/market".into());
    }
    for s in list(&f.supply, "stablecoins") {
        let change = n(&s["change7dPct"]);
        if n(&s["mcapUsd"]) < SUPPLY_MIN_USD || change > -SUPPLY_PCT {
            continue;
        }
        add("supply", "careful", format!("{} shrank {:.1}% in a week", t(&s["symbol"]), change.abs()), "People are taking money out of it.".into(), change, "/market/stablecoins".into());
    }
    for l in list(&f.lending, "opportunities") {
        if l["kind"] != "lending_market_stress" || l["stressLevel"] != "high" || n(&l["tvlUsd"]) < LEND_MIN_USD {
            continue;
        }
        add("lending", "careful", format!("{} on {} pays lenders {:.1}% a year", t(&l["asset"]), t(&l["protocol"]), n(&l["supplyApyPct"])), format!("On {}. Taking money out may be slow.", t(&l["chain"])), n(&l["supplyApyPct"]), format!("/earn?token={}", t(&l["asset"])));
    }
    // Only the biggest gap: there are always some, and the list has the rest.
    if let Some(g) = list(&f.gaps, "opportunities").iter().find(|g| n(&g["gapPct"]) >= GAP_PCT && g["kind"] == "chain_to_chain" && [&g["buy"], &g["sell"]].iter().all(|x| n(&x["poolTvlUsd"]) >= GAP_MIN_POOL_USD)) {
        add("gap", "info", format!("{} costs {:.1}% more on {} than on {}", t(&g["symbol"]), n(&g["gapPct"]), t(&g["sell"]["chain"]), t(&g["buy"]["chain"])), "Often the bridge is slow or closed.".into(), n(&g["gapPct"]), "/market/price-gaps".into());
    }
    let rank = |v: &Value| match v["level"].as_str() { Some("bad") => 0, Some("careful") => 1, _ => 2 };
    out.sort_by_key(rank);

    let read = |v: &Option<Value>, k: &str| v.as_ref().is_some_and(|v| v[k].as_array().is_some_and(|a| !a.is_empty()));
    let feeds = [
        ("lost pegs", f.pegs.as_ref().is_some_and(|v| n(&v["reporting"]) > 0.0)),
        ("hacks", read(&f.hacks, "hacks")),
        ("gas", read(&f.gas, "chains")),
        ("stablecoin supply", read(&f.supply, "stablecoins")),
        ("lending", read(&f.lending, "opportunities")),
        // The gap scanner has no row on a calm day too; it reads the same prices as the pegs.
        ("price gaps", f.gaps.is_some() && f.pegs.as_ref().is_some_and(|v| n(&v["reporting"]) > 0.0)),
    ];
    json!({
        "count": out.len(),
        "alerts": out,
        "checked": feeds.iter().filter(|x| x.1).map(|x| x.0).collect::<Vec<_>>(),
        "notChecked": feeds.iter().filter(|x| !x.1).map(|x| x.0).collect::<Vec<_>>(),
    })
}

/// 6. `market_now`: is there something a person should know right now? The other scanners, hacks, gas and stablecoin
/// supply, held against fixed limits and told in plain sentences.
pub async fn market_now(ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let none = Map::new();
    let hacks: Map<String, Value> = [("limit".to_string(), json!(30))].into_iter().collect();
    let gaps: Map<String, Value> = [("minPoolTvlUsd".to_string(), json!(GAP_MIN_POOL_USD)), ("minGapPct".to_string(), json!(GAP_PCT))].into_iter().collect();
    let (pegs, gaps, lending, hacks, gas, supply, mood) = futures::join!(
        depeg_watch(&none, ctx),
        price_gap_scan(&gaps, ctx),
        liquidations_upcoming(&none, ctx),
        crate::intel::defi_hacks(&hacks, ctx.http),
        crate::intel::gas_prices(&none, ctx.http),
        crate::intel::stablecoin_flows(&none, ctx.http),
        crate::intel::market_sentiment(ctx.http),
    );
    let now = chrono::Utc::now();
    let mut v = pick_alerts(&Feeds { pegs: pegs.ok(), gaps: gaps.ok(), lending: lending.ok(), hacks: hacks.ok(), gas: gas.ok(), supply: supply.ok() }, now.timestamp());
    v["updatedAt"] = json!(now.to_rfc3339());
    v["mood"] = mood.ok().map(|m| m["fearAndGreed"].clone()).unwrap_or(Value::Null);
    v["limits"] = json!({
        "stablecoinOffPegPct": PEG_STABLE_PCT, "stakedTokenOffValuePct": PEG_STAKED_PCT, "hackUsd": HACK_USD, "hackDays": HACK_DAYS,
        "ethereumSwapUsd": GAS_SWAP_USD, "stablecoinSupplyDrop7dPct": SUPPLY_PCT, "priceGapPct": GAP_PCT, "priceGapMinPoolUsd": GAP_MIN_POOL_USD,
    });
    v["note"] = json!("Only what passes the limits is an alert. A feed in notChecked could not be read, so no alert from it does not mean all is well there. link is a path on the BTB site.");
    Ok(v)
}

pub fn definitions(read: &Value) -> Vec<Value> {
    vec![
        json!({
            "name": "market_now",
            "title": "What needs attention in the market right now",
            "description": "One short answer to \"is there something I should know?\": lost pegs, hacks of the last week, high gas on Ethereum, stablecoins people are leaving, lending markets under stress and the biggest price gap between chains, each as a plain sentence with its number and a link, worst first. Also says what was checked and what could not be read, and the Fear and Greed mood. Read only.",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": read
        }),
        json!({
            "name": "funding_basis_scan",
            "title": "Scan funding rate and basis arbitrage opportunities",
            "description": "Ranked perpetual funding and basis arbitrage opportunities across reporting venues, including estimated gas cost, price impact, bridge time, and liquidity risk. Read only.",
            "inputSchema": { "type": "object", "properties": {
                "tradeSizeUsd": { "type": "number", "minimum": 100, "description": "Reference trade size in USD for impact estimate. Default 10000." },
                "minAprPct": { "type": "number", "description": "Minimum annualized spread APR %. Default 8." },
                "mode": { "type": "string", "enum": ["all", "perp_vs_perp", "spot_vs_perp"], "description": "Arbitrage type. Default all." },
                "symbol": { "type": "string", "description": "Only this coin (e.g. BTC)." },
                "minOpenInterestUsd": { "type": "number", "minimum": 0, "description": "Leave out venues with less open interest than this." },
                "maxPriceGapPct": { "type": "number", "minimum": 0, "description": "Leave out rows where the two prices are further apart than this %." },
                "steadyOnly": { "type": "boolean", "description": "Only rates that kept their sign over recent samples." },
                "limit": { "type": "integer", "minimum": 1, "maximum": 100, "description": "Results to return. Default 30." }
            } },
            "annotations": read
        }),
        json!({
            "name": "price_gap_scan",
            "title": "Scan DEX-to-DEX and cross-chain token price gaps",
            "description": "Finds live price gaps across DEXes and chains from 10-second on-chain pool prices, returning estimated gross/net profit, gas cost, price impact, bridge time, and token risk. Read only.",
            "inputSchema": { "type": "object", "properties": {
                "symbol": { "type": "string", "description": "Optional token symbol filter (e.g. WETH, WBTC, USDC)." },
                "minGapPct": { "type": "number", "minimum": 0.05, "description": "Minimum price gap %. Default 0.25." },
                "minNetProfitUsd": { "type": "number", "description": "Only gaps with at least this estimated profit after gas and price impact, for tradeSizeUsd." },
                "maxTokenRisk": { "type": "string", "enum": ["low", "medium", "high"], "description": "Worst token risk to include. Default high (all)." },
                "minPoolTvlUsd": { "type": "number", "minimum": 0, "description": "Smallest pool on either side. 200000 removes most gaps that cannot be traded." },
                "tradeSizeUsd": { "type": "number", "minimum": 100, "description": "Reference trade size in USD. Default 5000." },
                "limit": { "type": "integer", "minimum": 1, "maximum": 100, "description": "Results to return. Default 30." }
            } },
            "annotations": read
        }),
        json!({
            "name": "depeg_watch",
            "title": "Watch stablecoin, LST, and LRT peg deviations",
            "description": "Monitors major stablecoins, liquid staking tokens (wstETH, rETH, cbETH, jitoSOL, mSOL), and liquid restaking tokens (weETH, ezETH, rsETH) for discounts or premiums against peg, with gas, price impact, bridge time, and token risk. Read only.",
            "inputSchema": { "type": "object", "properties": {
                "minDeviationPct": { "type": "number", "minimum": 0.01, "description": "Minimum absolute deviation % from peg. Default 0.15." },
                "tradeSizeUsd": { "type": "number", "minimum": 100, "description": "Reference trade size in USD. Default 10000." }
            } },
            "annotations": read
        }),
        json!({
            "name": "liquidations_upcoming",
            "title": "Scan stressed lending markets and upcoming liquidations",
            "description": "Inspects high-utilization lending markets and optional wallet Aave V3 health factors to surface upcoming liquidation risk, with gas, price impact, bridge time, and token risk. Read only.",
            "inputSchema": { "type": "object", "properties": {
                "wallet": { "type": "string", "description": "Optional 0x wallet address to check live Aave V3 loan health." },
                "limit": { "type": "integer", "minimum": 1, "maximum": 100, "description": "Markets to return. Default 25." }
            } },
            "annotations": read
        }),
        json!({
            "name": "new_listings",
            "title": "Scan new token launches and high-turnover pools",
            "description": "Surfaces newly discovered launchpad and high-turnover DEX pools with TVL, 24h volume, volume-to-TVL ratio, gas cost, price impact, bridge time, and token risk. Read only.",
            "inputSchema": { "type": "object", "properties": {
                "chain": { "type": "string", "description": "Optional chain filter (e.g. base, solana, ethereum)." },
                "minTvlUsd": { "type": "number", "minimum": 0, "description": "Minimum pool TVL in USD. Default 25000." },
                "tradeSizeUsd": { "type": "number", "minimum": 100, "description": "Reference trade size in USD. Default 2500." },
                "limit": { "type": "integer", "minimum": 1, "maximum": 100, "description": "Results to return. Default 30." }
            } },
            "annotations": read
        }),
    ]
}

#[cfg(test)]
mod depeg_arg_tests {
    use super::*;

    #[test]
    fn small_prices_never_become_zero() {
        assert_eq!((px(0.000012345), px(0.0211234), px(1600.12345)), (0.00001235, 0.02112, 1600.1235));
    }

    #[test]
    fn number_args_accept_text_from_query_strings() {
        let a: Map<String, Value> = serde_json::from_value(json!({ "minDeviationPct": "0.5", "tradeSizeUsd": 2500, "bad": "x" })).unwrap();
        assert_eq!(num_arg(&a, "minDeviationPct"), Some(0.5));
        assert_eq!(num_arg(&a, "tradeSizeUsd"), Some(2500.0));
        assert_eq!(num_arg(&a, "bad"), None);
        assert_eq!(num_arg(&a, "missing"), None);
    }
}

#[cfg(test)]
mod lst_rate_live {
    /// Reads the real rates from Ethereum. Network: run with `cargo test lst_rates_read_live -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn lst_rates_read_live() {
        let r = super::lst_rates(&reqwest::Client::new()).await;
        println!("{r:?}");
        assert_eq!(r.len(), 4);
        assert!(r["WSTETH"] > 1.2 && r["WSTETH"] < 1.4);
    }
}

#[cfg(test)]
mod market_now_tests {
    use super::*;

    fn feeds() -> Feeds {
        Feeds {
            pegs: Some(json!({ "reporting": 17, "alerts": [
                { "category": "stablecoin", "symbol": "FRAX", "chain": "Ethereum", "address": "0x1", "deviationPct": -3.12, "tokenRisk": { "poolTvlUsd": 1.5e6 } },
                { "category": "stablecoin", "symbol": "THIN", "chain": "Base", "address": "0x2", "deviationPct": -9.0, "tokenRisk": { "poolTvlUsd": 2e4 } },
                { "category": "lst", "symbol": "STETH", "chain": "Ethereum", "address": "0x3", "deviationPct": -0.6, "tokenRisk": { "poolTvlUsd": 5e6 } }
            ] })),
            gaps: Some(json!({ "opportunities": [] })),
            lending: Some(json!({ "opportunities": [{ "kind": "lending_market_stress", "stressLevel": "normal", "tvlUsd": 9e9 }] })),
            hacks: Some(json!({ "hacks": [{ "protocol": "Old", "amountUsd": 9e8, "timestamp": 0 }, { "protocol": "Fresh", "amountUsd": 12.4e6, "timestamp": 1_000_000 - 86_400 }] })),
            gas: Some(json!({ "chains": [{ "chainId": 1, "estCostUsd": { "swap": 8.4 } }] })),
            supply: Some(json!({ "stablecoins": [{ "symbol": "USDT", "mcapUsd": 1.6e11, "change7dPct": -1.2 }] })),
        }
    }

    #[test]
    fn tells_only_what_matters_worst_first() {
        let v = pick_alerts(&feeds(), 1_000_000);
        let titles: Vec<&str> = v["alerts"].as_array().unwrap().iter().map(|a| a["title"].as_str().unwrap()).collect();
        assert_eq!(titles, ["FRAX trades 3.1% below $1", "Fresh lost $12.4M in a hack", "A swap on Ethereum costs $8.40"]);
        assert_eq!(v["notChecked"], json!([]));
    }

    /// Prices that are still loading are not the same as "all is well".
    #[test]
    fn an_unread_feed_is_named() {
        let mut f = feeds();
        f.pegs = Some(json!({ "reporting": 0, "alerts": [] }));
        f.hacks = None;
        let v = pick_alerts(&f, 1_000_000);
        assert_eq!(v["notChecked"], json!(["lost pegs", "hacks", "price gaps"]));
    }
}
