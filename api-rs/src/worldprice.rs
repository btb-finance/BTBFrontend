//! The world price API: one price for any symbol, at `GET /api/v1/price/{symbol}`, and the free list of what is
//! covered at `GET /api/v1/price/list`.
//!
//! - Crypto: read live from on-chain pools every 10 seconds on EVM chains (src/prices.rs), Jupiter on Solana.
//! - Tokenized stocks and ETFs (AAPL, TSLA, SPY...): every tokenized version (xStocks, Ondo, Robinhood, Coinbase,
//!   Dinari...) with its live on-chain price where a pool or Jupiter has one, else its catalog price.
//! - Pakistan Stock Exchange: `psx:OGDC` (or market=psx), in PKR, delayed as PSX publishes it.
//!
//! A symbol that is both a ticker and a crypto token answers as the tokenized stock; market=crypto picks the token.

use crate::tools::{bad, opt_num, opt_str, ToolError};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Plain names for wrapped tokens: BTC is priced through WBTC, cbBTC or BTCB, whichever has the deepest pool.
const ALIASES: &[(&str, &[&str])] = &[
    ("BTC", &["WBTC", "CBBTC", "BTCB"]), ("ETH", &["WETH", "ETH"]), ("BNB", &["WBNB", "BNB"]),
    ("POL", &["WPOL", "POL", "WMATIC"]), ("MATIC", &["WPOL", "WMATIC"]), ("AVAX", &["WAVAX", "AVAX"]),
];
/// Below this, a Solana token's Jupiter price is too thin to give.
const MIN_LIQ: f64 = 50_000.0;

pub fn definitions(read: &Value) -> Vec<Value> {
    vec![
        json!({ "name": "price", "title": "Price of anything",
            "description": "One price for any symbol: crypto (BTC, ETH, SOL, any token, read live from on-chain pools every 10 seconds on EVM chains and from Jupiter on Solana), tokenized US stocks and ETFs (AAPL, TSLA, SPY: every tokenized version with issuer, chains, live on-chain price and who can buy it), and Pakistan Stock Exchange shares (psx:OGDC, in PKR). Crypto comes with change24hPct, null when a day ago is not known. The cheapest call for a price; price_list (free) lists what is covered.",
            "inputSchema": { "type": "object", "properties": {
                "symbol": { "type": "string", "description": "BTC, ETH, SOL, AAPL, TSLA, AAPLX, psx:OGDC, or a token address with chain." },
                "market": { "type": "string", "enum": ["crypto", "stock", "psx"], "description": "Only when a symbol means two things (a ticker and a token)." },
                "chain": { "type": "string", "description": "Only for crypto: ethereum, base, bnb, arbitrum, solana..." }
            }, "required": ["symbol"] }, "annotations": read }),
        json!({ "name": "price_list", "title": "What price covers",
            "description": "Free: every symbol the price tool covers, by market (crypto with a live on-chain price, tokenized stock and ETF tickers, PSX shares), biggest first. Filter with query.",
            "inputSchema": { "type": "object", "properties": {
                "market": { "type": "string", "enum": ["all", "crypto", "stock", "psx"] },
                "query": { "type": "string" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 1000 },
                "offset": { "type": "integer", "minimum": 0 }
            } }, "annotations": read }),
    ]
}

/// Jupiter's verified tokens for a query (a symbol or comma-separated mints), kept 15 seconds.
async fn jup_search(http: &reqwest::Client, q: &str) -> Vec<Value> {
    static C: LazyLock<Mutex<HashMap<String, (Instant, Vec<Value>)>>> = LazyLock::new(Default::default);
    if let Some((at, v)) = C.lock().unwrap().get(q) && at.elapsed() < Duration::from_secs(15) {
        return v.clone();
    }
    let url = format!("https://lite-api.jup.ag/tokens/v2/search?query={}", urlencoding(q));
    // A failed read is not kept: the next call tries again.
    let Ok(r) = http.get(url).timeout(Duration::from_secs(8)).send().await else { return vec![] };
    if !r.status().is_success() {
        return vec![];
    }
    let Some(v) = r.json::<Value>().await.ok().and_then(|v| v.as_array().cloned()) else { return vec![] };
    let v: Vec<Value> = v.into_iter().filter(|t| t["isVerified"] == true).collect();
    let mut c = C.lock().unwrap();
    if c.len() > 2000 {
        c.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(15));
    }
    c.insert(q.to_string(), (Instant::now(), v.clone()));
    v
}

fn urlencoding(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b == b',' || b == b'-' || b == b'.' { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn jup_view(t: &Value) -> Value {
    json!({
        "chain": "Solana", "token": t["id"], "symbol": t["symbol"], "priceUsd": t["usdPrice"],
        "from": { "source": "Jupiter", "liquidityUsd": t["liquidity"].as_f64().map(f64::round) },
        "change24hPct": t["stats24h"]["priceChange"].as_f64().or(t["priceChange24h"].as_f64()),
    })
}

/// Crypto: the deepest live EVM price for the symbol (or its wrapped names), and Jupiter's on Solana.
async fn crypto(http: &reqwest::Client, sym: &str, chain: Option<&str>) -> Option<Value> {
    let names: Vec<&str> = ALIASES.iter().find(|(k, _)| k.eq_ignore_ascii_case(sym)).map(|(_, v)| v.to_vec()).unwrap_or_else(|| vec![sym]);
    let want = chain.map(|c| c.trim().to_lowercase());
    let solana_only = want.as_deref() == Some("solana");
    let cid = match want.as_deref() {
        Some(c) if c != "solana" => Some(crate::pools::chain_name_id(c)?),
        _ => None,
    };
    let mut evm: Vec<(i64, String, crate::prices::TokenPx)> = vec![];
    if !solana_only {
        for n in &names {
            evm.extend(crate::prices::by_symbol(n));
        }
        evm.retain(|(c, _, t)| cid.is_none_or(|x| *c == x) && t.live);
        evm.sort_by(|a, b| b.2.pool_tvl.total_cmp(&a.2.pool_tvl));
    }
    // Solana: for SOL, for chain=solana, and for tokens no EVM pool prices.
    let mut sol: Option<Value> = None;
    // Not for BTC, ETH and the other aliased names: on Solana those are bridged copies, not the coin.
    let aliased = ALIASES.iter().any(|(k, _)| k.eq_ignore_ascii_case(sym));
    if cid.is_none() && (solana_only || (evm.is_empty() && !aliased) || sym.eq_ignore_ascii_case("SOL")) {
        let q = if sym.eq_ignore_ascii_case("SOL") { "So11111111111111111111111111111111111111112".to_string() } else { sym.to_string() };
        let hits = jup_search(http, &q).await;
        sol = hits.iter()
            .filter(|t| t["id"].as_str() == Some(q.as_str()) || t["symbol"].as_str().is_some_and(|s| s.eq_ignore_ascii_case(sym)))
            .filter(|t| t["liquidity"].as_f64().unwrap_or(0.0) >= MIN_LIQ && t["usdPrice"].as_f64().is_some())
            .max_by(|a, b| a["liquidity"].as_f64().unwrap_or(0.0).total_cmp(&b["liquidity"].as_f64().unwrap_or(0.0)))
            .map(jup_view);
    }
    let sol_liq = sol.as_ref().and_then(|s| s["from"]["liquidityUsd"].as_f64()).unwrap_or(0.0);
    let best_evm = evm.first().map(|(c, a, t)| (t.pool_tvl, crate::prices::token_view(*c, a, t)));
    let (main, also): (Value, Vec<Value>) = match (best_evm, sol) {
        (Some((tvl, e)), Some(s)) if sol_liq > tvl => (s, vec![e]),
        (Some((_, e)), Some(s)) => (e, vec![s]),
        (Some((_, e)), None) => (e, vec![]),
        (None, Some(s)) => (s, vec![]),
        (None, None) => return None,
    };
    // Our own note of a day ago; for a big coin without one yet, its perp market.
    let (change, change_from) = match main["change24hPct"].as_f64() {
        Some(c) => (Some(c), if main["from"].is_string() { "dollar stablecoin, counted as $1" } else if main["from"]["source"] == "Jupiter" { "Jupiter" } else { "our on-chain price 24 hours ago" }),
        None => match main["priceUsd"].as_f64() {
            Some(p) => (crate::pricepast::from_perp(http, sym, p).await, "Hyperliquid"),
            None => (None, ""),
        },
    };
    let mut also = also;
    also.extend(evm.iter().skip(1).take(6).map(|(c, a, t)| crate::prices::token_view(*c, a, t)));
    Some(json!({
        "symbol": sym.to_uppercase(), "market": "crypto", "currency": "USD", "priceUsd": main["priceUsd"],
        "change24hPct": change.map(|c| (c * 100.0).round() / 100.0), "change24hFrom": change.map(|_| change_from),
        "best": main, "otherChains": also,
        "how": "Read live from on-chain pools: on EVM chains every 10 seconds through each token's deepest pool ($50K+) to a dollar stablecoin; on Solana from Jupiter. The deepest market gives priceUsd.",
    }))
}

/// Tokenized stocks and ETFs: every version, each with a live on-chain price where one exists.
async fn stock(http: &reqwest::Client, sym: &str) -> Option<Value> {
    let (ticker, name, mut rows, built_at) = crate::rwa::stock_versions(sym)?;
    // Live EVM prices for each version's addresses.
    let keys: Vec<(i64, String)> = rows.iter()
        .flat_map(|r| r["chains"].as_array().cloned().unwrap_or_default())
        .filter_map(|c| Some((crate::pools::chain_name_id(c["chain"].as_str()?)?, c["address"].as_str()?.to_lowercase())))
        .collect();
    let live: HashMap<String, (i64, crate::prices::TokenPx)> = crate::prices::by_address(&keys).into_iter().filter(|x| x.2.live).map(|(c, a, t)| (a, (c, t))).collect();
    // Live Solana prices from Jupiter, one call for every version's mint.
    let mints: Vec<String> = rows.iter()
        .flat_map(|r| r["chains"].as_array().cloned().unwrap_or_default())
        .filter(|c| c["chain"] == "solana")
        .filter_map(|c| c["address"].as_str().map(String::from))
        .take(20)
        .collect();
    let jup: HashMap<String, Value> = if mints.is_empty() { HashMap::new() } else {
        jup_search(http, &mints.join(",")).await.into_iter()
            .filter(|t| t["liquidity"].as_f64().unwrap_or(0.0) >= 10_000.0)
            .filter_map(|t| Some((t["id"].as_str()?.to_string(), t)))
            .collect()
    };
    let mut best: Option<(f64, f64, String)> = None; // (liquidity, price, where)
    for r in rows.iter_mut() {
        let mut onchain: Vec<Value> = vec![];
        for c in r["chains"].as_array().cloned().unwrap_or_default() {
            let addr = c["address"].as_str().unwrap_or("");
            if let Some((cid, t)) = live.get(&addr.to_lowercase()) {
                onchain.push(json!({ "chain": crate::portfolio::chain_label(*cid), "priceUsd": t.usd, "poolTvlUsd": t.pool_tvl.round(), "secondsAgo": t.at.elapsed().as_secs() }));
                if best.as_ref().is_none_or(|b| t.pool_tvl > b.0) {
                    best = Some((t.pool_tvl, t.usd, format!("{} on {}", r["symbol"].as_str().unwrap_or(""), crate::portfolio::chain_label(*cid))));
                }
            }
            if let Some(t) = jup.get(addr) && let Some(p) = t["usdPrice"].as_f64() {
                let liq = t["liquidity"].as_f64().unwrap_or(0.0);
                onchain.push(json!({ "chain": "Solana", "priceUsd": p, "liquidityUsd": liq.round(), "source": "Jupiter" }));
                if best.as_ref().is_none_or(|b| liq > b.0) {
                    best = Some((liq, p, format!("{} on Solana", r["symbol"].as_str().unwrap_or(""))));
                }
            }
        }
        r["onchain"] = json!(onchain);
    }
    let catalog_prices: Vec<f64> = rows.iter().filter_map(|r| r["catalogPriceUsd"].as_f64()).collect();
    let median = {
        let mut p = catalog_prices.clone();
        p.sort_by(f64::total_cmp);
        p.get(p.len() / 2).copied()
    };
    // No live price: the token registry's daily price from each version's deepest pool, the deepest version first.
    if best.is_none() {
        for r in &rows {
            for c in r["chains"].as_array().into_iter().flatten() {
                let (Some(p), liq) = (c["priceUsd"].as_f64(), c["liquidityUsd"].as_f64().unwrap_or(0.0)) else { continue };
                if liq > 0.0 && best.as_ref().is_none_or(|b| liq > b.0) {
                    best = Some((liq, p, format!("{} on {} (deepest pool, daily)", r["symbol"].as_str().unwrap_or(""), c["chain"].as_str().unwrap_or(""))));
                }
            }
        }
    }
    let (price, from) = match &best {
        Some((liq, p, w)) => (Some(*p), json!({ "source": if w.ends_with("daily)") { "on-chain pool (daily)" } else { "live on-chain" }, "market": w, "liquidityUsd": liq.round() })),
        None => (median, json!({ "source": "catalog (CoinGecko), median of the tokenized versions", "catalogUpdatedAt": chrono::DateTime::from_timestamp(built_at, 0).map(|d| d.to_rfc3339()) })),
    };
    Some(json!({
        "symbol": ticker, "name": name, "market": "tokenized-stock", "currency": "USD", "priceUsd": price, "from": from,
        "versions": rows.len(), "tokenized": rows,
        "note": "A tokenized share can trade above or below the stock itself, more so while its stock market is closed. Who can buy each version is under access.",
    }))
}

/// Pakistan Stock Exchange: the latest quote in PKR.
fn psx(sym: &str) -> Option<Value> {
    let s = sym.trim().to_uppercase();
    let q = crate::psx::store::get("quotes", &s)?;
    let name = crate::psx::store::get("companies", &s).and_then(|c| c["name"].as_str().map(String::from));
    let price = q["price"].as_f64().or(q["ldcp"].as_f64())?;
    Some(json!({
        "symbol": s, "name": name, "market": "psx", "currency": "PKR", "price": price,
        "previousClose": q["ldcp"], "change": q["change"], "changePct": q["change_pct"].as_f64().map(|x| (x * 10000.0).round() / 100.0),
        "volume": q["volume"], "asOf": q["timestamp"],
        "note": "Pakistan Stock Exchange quote in Pakistani rupees, delayed as PSX publishes it.",
        "more": format!("https://psxlens.com/stocks/{s}"),
    }))
}

/// price: one symbol, wherever it trades.
pub async fn price(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let raw = opt_str(a, "symbol")?.or(opt_str(a, "token")?).ok_or_else(|| bad("symbol is required, like BTC, AAPL or psx:OGDC"))?;
    let raw = raw.trim();
    let mut market = opt_str(a, "market")?.map(|m| m.trim().to_lowercase());
    let mut sym = raw.to_string();
    if let Some((pre, rest)) = raw.split_once(':') {
        match pre.to_lowercase().as_str() {
            "psx" => { market = Some("psx".into()); sym = rest.to_string(); }
            "stock" | "us" => { market = Some("stock".into()); sym = rest.to_string(); }
            "crypto" => { market = Some("crypto".into()); sym = rest.to_string(); }
            _ => {}
        }
    }
    let sym = sym.trim().trim_start_matches('$').to_string();
    if sym.is_empty() || sym.len() > 64 {
        return Err(bad("symbol is required, like BTC, AAPL or psx:OGDC"));
    }
    let chain = opt_str(a, "chain")?;
    let missing = || ToolError(format!("No price for \"{sym}\". GET /api/v1/token/price_list (free) lists every covered symbol; for a token by address use token with action onchain_price and its chain."));
    match market.as_deref() {
        Some("psx") => return psx(&sym).ok_or_else(missing),
        Some("stock") => return stock(http, &sym).await.ok_or_else(missing),
        Some("crypto") => return crypto(http, &sym, chain.as_deref()).await.ok_or_else(missing),
        Some(m) => return Err(bad(format!("market is crypto, stock or psx, not \"{m}\""))),
        None => {}
    }
    if chain.is_some() {
        return crypto(http, &sym, chain.as_deref()).await.ok_or_else(missing);
    }
    if let Some(v) = stock(http, &sym).await {
        return Ok(v);
    }
    if let Some(v) = crypto(http, &sym, None).await {
        return Ok(v);
    }
    psx(&sym).ok_or_else(missing)
}

/// price_list: what price covers.
pub fn price_list(a: &Map<String, Value>) -> Result<Value, ToolError> {
    let market = opt_str(a, "market")?.map(|m| m.to_lowercase()).unwrap_or_else(|| "all".into());
    if !matches!(market.as_str(), "all" | "crypto" | "stock" | "psx") {
        return Err(bad("market is all, crypto, stock or psx"));
    }
    let q = opt_str(a, "query")?.map(|q| q.trim().to_lowercase()).filter(|q| !q.is_empty());
    let limit = opt_num(a, "limit")?.unwrap_or(200.0).clamp(1.0, 1000.0) as usize;
    let offset = opt_num(a, "offset")?.unwrap_or(0.0).max(0.0) as usize;
    let hit = |s: &str, n: &str| q.as_ref().is_none_or(|q| s.to_lowercase().contains(q) || n.to_lowercase().contains(q));
    let mut rows: Vec<Value> = vec![];
    let mut counts = serde_json::Map::new();
    if market == "all" || market == "stock" {
        let v: Vec<Value> = crate::rwa::stock_tickers().into_iter().filter(|(s, n, _, _)| hit(s, n))
            .map(|(s, n, c, _)| json!({ "symbol": s, "name": n, "market": "stock", "tokenizedVersions": c })).collect();
        counts.insert("stock".into(), json!(v.len()));
        rows.extend(v);
    }
    if market == "all" || market == "crypto" {
        let mut v: Vec<Value> = ALIASES.iter().map(|(k, _)| json!({ "symbol": k, "market": "crypto" })).collect();
        v.push(json!({ "symbol": "SOL", "market": "crypto" }));
        v.extend(crate::prices::live_symbols().into_iter().map(|(s, tvl)| json!({ "symbol": s, "market": "crypto", "deepestPoolTvlUsd": tvl.round() })));
        let mut seen = std::collections::HashSet::new();
        v.retain(|r| seen.insert(r["symbol"].as_str().unwrap_or("").to_string()) && hit(r["symbol"].as_str().unwrap_or(""), ""));
        counts.insert("crypto".into(), json!(v.len()));
        rows.extend(v);
    }
    if market == "all" || market == "psx" {
        let mut v: Vec<Value> = crate::psx::store::all("quotes").iter()
            .filter_map(|r| r["symbol"].as_str().map(String::from))
            .map(|s| {
                let n = crate::psx::store::get("companies", &s).and_then(|c| c["name"].as_str().map(String::from)).unwrap_or_default();
                (s, n)
            })
            .filter(|(s, n)| hit(s, n))
            .map(|(s, n)| json!({ "symbol": format!("psx:{s}"), "name": n, "market": "psx" }))
            .collect();
        v.sort_by(|a, b| a["symbol"].as_str().cmp(&b["symbol"].as_str()));
        counts.insert("psx".into(), json!(v.len()));
        rows.extend(v);
    }
    Ok(json!({
        "total": rows.len(), "byMarket": counts, "offset": offset, "returned": rows.len().saturating_sub(offset).min(limit),
        "symbols": rows.into_iter().skip(offset).take(limit).collect::<Vec<_>>(),
        "price": "GET /api/v1/price/{symbol}, for example /api/v1/price/BTC, /api/v1/price/AAPL or /api/v1/price/psx:OGDC.",
    }))
}
