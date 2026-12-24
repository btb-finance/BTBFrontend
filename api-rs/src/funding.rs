//! Multi-venue perpetual funding rate collector and arbitrage tools (`funding_rates`, `funding_arb`).
//!
//! Reads public funding APIs every 5 minutes across 15 venues behind a common `FundingVenue` trait,
//! normalizes every rate to % per 8 hours and simple APR (no compounding), keeps rolling history in
//! memory and Postgres (`funding_history`), and exposes normalized rates plus perp-vs-perp and
//! spot-vs-perp arbitrage opportunities.

use crate::store::Index;
use crate::tools::{opt_bool, opt_str, ToolError};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{LazyLock, RwLock};
use std::time::Duration;

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FundingRow {
    pub venue: String,
    pub venue_type: String,
    pub symbol: String,
    pub raw_market: String,
    pub rate_per_payment_pct: f64,
    pub interval_hours: f64,
    pub rate_8h_pct: f64,
    pub apr_pct: f64,
    pub next_funding_time: Option<i64>,
    pub mark_price: Option<f64>,
    pub index_price: Option<f64>,
    pub open_interest_usd: Option<f64>,
    pub volume_24h_usd: Option<f64>,
    pub trade_url: String,
    pub taker_fee_bps: f64,
}

#[derive(Clone, Default)]
pub struct FundingSnapshot {
    pub updated_at: i64,
    pub tracked_venues: usize,
    pub reporting_venues: Vec<String>,
    pub failed_venues: Vec<String>,
    pub rows: Vec<FundingRow>,
}

/// Rolling in-memory samples per (venue, symbol): (timestamp_sec, apr_pct).
type HistoryMap = HashMap<(String, String), VecDeque<(i64, f64)>>;

static STATE: LazyLock<RwLock<FundingSnapshot>> = LazyLock::new(|| RwLock::new(FundingSnapshot { tracked_venues: 15, ..Default::default() }));
static HISTORY: LazyLock<RwLock<HistoryMap>> = LazyLock::new(Default::default);

pub fn snapshot() -> FundingSnapshot {
    STATE.read().unwrap().clone()
}

fn r4(x: f64) -> f64 {
    (x * 10_000.0).round() / 10_000.0
}

fn r2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

fn f_val(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok())).filter(|x| x.is_finite())
}

fn norm_sym(raw: &str) -> String {
    let u = raw.trim().to_uppercase();
    // Strip common prefixes/suffixes across perp exchanges.
    let s = u.strip_prefix("PF_").or_else(|| u.strip_prefix("PI_")).unwrap_or(&u);
    let base = s
        .split(['-', '_', '/'])
        .next()
        .unwrap_or(s)
        .trim_end_matches("USDTM")
        .trim_end_matches("USDT")
        .trim_end_matches("USDC")
        .trim_end_matches("USD")
        .trim_end_matches("PERP");
    match base {
        "XBT" => "BTC".to_string(),
        "1000PEPE" => "PEPE".to_string(),
        "1000SHIB" => "SHIB".to_string(),
        "1000BONK" => "BONK".to_string(),
        "1000FLOKI" => "FLOKI".to_string(),
        other => other.to_string(),
    }
}

fn make_row(
    venue: &str,
    venue_type: &str,
    raw_market: String,
    symbol: String,
    rate_decimal: f64,
    interval_hours: f64,
    next_funding_time: Option<i64>,
    mark_price: Option<f64>,
    index_price: Option<f64>,
    open_interest_usd: Option<f64>,
    volume_24h_usd: Option<f64>,
    trade_url: String,
    taker_fee_bps: f64,
) -> FundingRow {
    let rate_per_payment_pct = rate_decimal * 100.0;
    let rate_8h_pct = rate_per_payment_pct * (8.0 / interval_hours);
    // Simple APR, no compounding: 3 eight-hour periods per day * 365 days.
    let apr_pct = rate_8h_pct * 3.0 * 365.0;
    FundingRow {
        venue: venue.to_string(),
        venue_type: venue_type.to_string(),
        symbol,
        raw_market,
        rate_per_payment_pct: r4(rate_per_payment_pct),
        interval_hours,
        rate_8h_pct: r4(rate_8h_pct),
        apr_pct: r2(apr_pct),
        next_funding_time,
        mark_price,
        index_price,
        open_interest_usd,
        volume_24h_usd,
        trade_url,
        taker_fee_bps,
    }
}

/// Common trait implemented by each funding venue so venues can be added independently.
pub trait FundingVenue: Send + Sync {
    fn name(&self) -> &'static str;
    fn fetch<'a>(&'a self, http: &'a reqwest::Client) -> Pin<Box<dyn Future<Output = anyhow::Result<Vec<FundingRow>>> + Send + 'a>>;
}

// ---- Venue implementations ----

struct HyperliquidVenue;
impl FundingVenue for HyperliquidVenue {
    fn name(&self) -> &'static str { "Hyperliquid" }
    fn fetch<'a>(&'a self, http: &'a reqwest::Client) -> Pin<Box<dyn Future<Output = anyhow::Result<Vec<FundingRow>>> + Send + 'a>> {
        Box::pin(async move {
            let v: Value = http
                .post("https://api.hyperliquid.xyz/info")
                .timeout(Duration::from_secs(12))
                .json(&json!({ "type": "metaAndAssetCtxs" }))
                .send().await?.json().await?;
            let universe = v[0]["universe"].as_array().ok_or_else(|| anyhow::anyhow!("missing universe"))?;
            let ctxs = v[1].as_array().ok_or_else(|| anyhow::anyhow!("missing ctxs"))?;
            let mut out = Vec::new();
            for (meta, ctx) in universe.iter().zip(ctxs.iter()) {
                let Some(coin) = meta["name"].as_str() else { continue };
                let Some(rate) = f_val(&ctx["funding"]) else { continue };
                let mark = f_val(&ctx["markPx"]);
                let oracle = f_val(&ctx["oraclePx"]);
                let oi_coins = f_val(&ctx["openInterest"]).unwrap_or(0.0);
                let oi_usd = mark.map(|m| r2(oi_coins * m));
                let vol = f_val(&ctx["dayNtlVlm"]).map(r2);
                out.push(make_row(
                    "Hyperliquid", "dex", coin.to_string(), norm_sym(coin), rate, 1.0, None, mark, oracle, oi_usd, vol,
                    format!("https://app.hyperliquid.xyz/trade/{coin}"), 3.5,
                ));
            }
            Ok(out)
        })
    }
}

struct BinanceVenue;
impl FundingVenue for BinanceVenue {
    fn name(&self) -> &'static str { "Binance" }
    fn fetch<'a>(&'a self, http: &'a reqwest::Client) -> Pin<Box<dyn Future<Output = anyhow::Result<Vec<FundingRow>>> + Send + 'a>> {
        Box::pin(async move {
            let v: Value = http.get("https://fapi.binance.com/fapi/v1/premiumIndex").timeout(Duration::from_secs(12)).send().await?.json().await?;
            let mut out = Vec::new();
            for r in v.as_array().into_iter().flatten() {
                let Some(sym) = r["symbol"].as_str().filter(|s| s.ends_with("USDT")) else { continue };
                let Some(rate) = f_val(&r["lastFundingRate"]) else { continue };
                let mark = f_val(&r["markPrice"]);
                let index = f_val(&r["indexPrice"]);
                let next = r["nextFundingTime"].as_i64();
                out.push(make_row(
                    "Binance", "cex", sym.to_string(), norm_sym(sym), rate, 8.0, next, mark, index, None, None,
                    format!("https://www.binance.com/en/futures/{sym}"), 5.0,
                ));
            }
            Ok(out)
        })
    }
}

struct BybitVenue;
impl FundingVenue for BybitVenue {
    fn name(&self) -> &'static str { "Bybit" }
    fn fetch<'a>(&'a self, http: &'a reqwest::Client) -> Pin<Box<dyn Future<Output = anyhow::Result<Vec<FundingRow>>> + Send + 'a>> {
        Box::pin(async move {
            let v: Value = http.get("https://api.bybit.com/v5/market/tickers?category=linear").timeout(Duration::from_secs(12)).send().await?.json().await?;
            let mut out = Vec::new();
            for r in v["result"]["list"].as_array().into_iter().flatten() {
                let Some(sym) = r["symbol"].as_str().filter(|s| s.ends_with("USDT")) else { continue };
                let Some(rate) = f_val(&r["fundingRate"]) else { continue };
                let mark = f_val(&r["markPrice"]);
                let index = f_val(&r["indexPrice"]);
                let oi = f_val(&r["openInterestValue"]).map(r2);
                let vol = f_val(&r["turnover24h"]).map(r2);
                let next = r["nextFundingTime"].as_str().and_then(|s| s.parse::<i64>().ok());
                out.push(make_row(
                    "Bybit", "cex", sym.to_string(), norm_sym(sym), rate, 8.0, next, mark, index, oi, vol,
                    format!("https://www.bybit.com/trade/usdt/{sym}"), 5.5,
                ));
            }
            Ok(out)
        })
    }
}

struct OkxVenue;
impl FundingVenue for OkxVenue {
    fn name(&self) -> &'static str { "OKX" }
    fn fetch<'a>(&'a self, http: &'a reqwest::Client) -> Pin<Box<dyn Future<Output = anyhow::Result<Vec<FundingRow>>> + Send + 'a>> {
        Box::pin(async move {
            let syms = ["BTC", "ETH", "SOL", "ARB", "OP", "DOGE", "XRP", "AVAX", "LINK", "SUI"];
            let mut out = Vec::new();
            for s in syms {
                let inst = format!("{s}-USDT-SWAP");
                let url = format!("https://www.okx.com/api/v5/public/funding-rate?instId={inst}");
                let Ok(resp) = http.get(&url).timeout(Duration::from_secs(6)).send().await else { break };
                let Ok(v) = resp.json::<Value>().await else { continue };
                if let Some(r) = v["data"].as_array().and_then(|a| a.first()) {
                    if let Some(rate) = f_val(&r["fundingRate"]) {
                        let next = r["nextFundingTime"].as_str().and_then(|x| x.parse::<i64>().ok());
                        out.push(make_row(
                            "OKX", "cex", inst.clone(), s.to_string(), rate, 8.0, next, None, None, None, None,
                            format!("https://www.okx.com/trade-swap/{inst}"), 5.0,
                        ));
                    }
                }
            }
            if out.is_empty() {
                anyhow::bail!("OKX unreachable");
            }
            Ok(out)
        })
    }
}

struct BitgetVenue;
impl FundingVenue for BitgetVenue {
    fn name(&self) -> &'static str { "Bitget" }
    fn fetch<'a>(&'a self, http: &'a reqwest::Client) -> Pin<Box<dyn Future<Output = anyhow::Result<Vec<FundingRow>>> + Send + 'a>> {
        Box::pin(async move {
            let v: Value = http.get("https://api.bitget.com/api/v2/mix/market/tickers?productType=USDT-FUTURES").timeout(Duration::from_secs(12)).send().await?.json().await?;
            let mut out = Vec::new();
            for r in v["data"].as_array().into_iter().flatten() {
                let Some(sym) = r["symbol"].as_str() else { continue };
                let Some(rate) = f_val(&r["fundingRate"]) else { continue };
                let mark = f_val(&r["markPrice"]);
                let index = f_val(&r["indexPrice"]);
                let oi = f_val(&r["holdingAmount"]).and_then(|h| mark.map(|m| r2(h * m)));
                let vol = f_val(&r["usdtVolume"]).map(r2);
                out.push(make_row(
                    "Bitget", "cex", sym.to_string(), norm_sym(sym), rate, 8.0, None, mark, index, oi, vol,
                    format!("https://www.bitget.com/futures/usdt/{sym}"), 6.0,
                ));
            }
            Ok(out)
        })
    }
}

struct GateVenue;
impl FundingVenue for GateVenue {
    fn name(&self) -> &'static str { "Gate" }
    fn fetch<'a>(&'a self, http: &'a reqwest::Client) -> Pin<Box<dyn Future<Output = anyhow::Result<Vec<FundingRow>>> + Send + 'a>> {
        Box::pin(async move {
            let v: Value = http.get("https://api.gateio.ws/api/v4/futures/usdt/contracts").timeout(Duration::from_secs(12)).send().await?.json().await?;
            let mut out = Vec::new();
            for r in v.as_array().into_iter().flatten() {
                let Some(name) = r["name"].as_str() else { continue };
                let Some(rate) = f_val(&r["funding_rate"]) else { continue };
                let interval = f_val(&r["funding_interval"]).map(|s| (s / 3600.0).max(1.0)).unwrap_or(8.0);
                let mark = f_val(&r["mark_price"]);
                let index = f_val(&r["index_price"]);
                let next = r["funding_next_apply"].as_i64().map(|t| t * 1000);
                out.push(make_row(
                    "Gate", "cex", name.to_string(), norm_sym(name), rate, interval, next, mark, index, None, None,
                    format!("https://www.gate.io/futures/USDT/{name}"), 5.0,
                ));
            }
            Ok(out)
        })
    }
}

struct KuCoinVenue;
impl FundingVenue for KuCoinVenue {
    fn name(&self) -> &'static str { "KuCoin" }
    fn fetch<'a>(&'a self, http: &'a reqwest::Client) -> Pin<Box<dyn Future<Output = anyhow::Result<Vec<FundingRow>>> + Send + 'a>> {
        Box::pin(async move {
            let v: Value = http.get("https://api-futures.kucoin.com/api/v1/contracts/active").timeout(Duration::from_secs(12)).send().await?.json().await?;
            let mut out = Vec::new();
            for r in v["data"].as_array().into_iter().flatten() {
                let Some(sym) = r["symbol"].as_str().filter(|s| s.ends_with("USDTM")) else { continue };
                let Some(rate) = f_val(&r["fundingFeeRate"]) else { continue };
                let mark = f_val(&r["markPrice"]);
                let index = f_val(&r["indexPrice"]);
                let vol = f_val(&r["turnoverOf24h"]).map(r2);
                let next = r["nextFundingRateTime"].as_i64();
                out.push(make_row(
                    "KuCoin", "cex", sym.to_string(), norm_sym(sym), rate, 8.0, next, mark, index, None, vol,
                    format!("https://www.kucoin.com/futures/trade/{sym}"), 6.0,
                ));
            }
            Ok(out)
        })
    }
}

struct DydxVenue;
impl FundingVenue for DydxVenue {
    fn name(&self) -> &'static str { "dYdX" }
    fn fetch<'a>(&'a self, http: &'a reqwest::Client) -> Pin<Box<dyn Future<Output = anyhow::Result<Vec<FundingRow>>> + Send + 'a>> {
        Box::pin(async move {
            let v: Value = http.get("https://indexer.dydx.trade/v4/perpetualMarkets").timeout(Duration::from_secs(12)).send().await?.json().await?;
            let mut out = Vec::new();
            for (ticker, r) in v["markets"].as_object().into_iter().flatten() {
                if r["status"].as_str() != Some("ACTIVE") {
                    continue;
                }
                let Some(rate) = f_val(&r["nextFundingRate"]) else { continue };
                let mark = f_val(&r["oraclePrice"]);
                let oi_base = f_val(&r["openInterest"]);
                let oi_usd = match (oi_base, mark) { (Some(o), Some(m)) => Some(r2(o * m)), _ => None };
                let vol = f_val(&r["volume24H"]).map(r2);
                out.push(make_row(
                    "dYdX", "dex", ticker.clone(), norm_sym(ticker), rate, 1.0, None, mark, mark, oi_usd, vol,
                    format!("https://trade.dydx.exchange/trade/{ticker}"), 5.0,
                ));
            }
            Ok(out)
        })
    }
}

struct LighterVenue;
impl FundingVenue for LighterVenue {
    fn name(&self) -> &'static str { "Lighter" }
    fn fetch<'a>(&'a self, http: &'a reqwest::Client) -> Pin<Box<dyn Future<Output = anyhow::Result<Vec<FundingRow>>> + Send + 'a>> {
        Box::pin(async move {
            let v: Value = http.get("https://mainnet.zklighter.elliot.ai/api/v1/funding-rates").timeout(Duration::from_secs(12)).send().await?.json().await?;
            let mut out = Vec::new();
            for r in v["funding_rates"].as_array().into_iter().flatten() {
                if r["exchange"].as_str().is_some_and(|e| !e.eq_ignore_ascii_case("lighter")) {
                    continue;
                }
                let Some(sym) = r["symbol"].as_str() else { continue };
                let Some(rate) = f_val(&r["rate"]) else { continue };
                out.push(make_row(
                    "Lighter", "dex", sym.to_string(), norm_sym(sym), rate, 8.0, None, None, None, None, None,
                    format!("https://app.lighter.xyz/trade/{sym}"), 0.0,
                ));
            }
            Ok(out)
        })
    }
}

struct AsterVenue;
impl FundingVenue for AsterVenue {
    fn name(&self) -> &'static str { "Aster" }
    fn fetch<'a>(&'a self, http: &'a reqwest::Client) -> Pin<Box<dyn Future<Output = anyhow::Result<Vec<FundingRow>>> + Send + 'a>> {
        Box::pin(async move {
            let v: Value = http.get("https://fapi.asterdex.com/fapi/v1/premiumIndex").timeout(Duration::from_secs(12)).send().await?.json().await?;
            let mut out = Vec::new();
            for r in v.as_array().into_iter().flatten() {
                let Some(sym) = r["symbol"].as_str() else { continue };
                let Some(rate) = f_val(&r["lastFundingRate"]) else { continue };
                let mark = f_val(&r["markPrice"]);
                let index = f_val(&r["indexPrice"]);
                let next = r["nextFundingTime"].as_i64();
                out.push(make_row(
                    "Aster", "dex", sym.to_string(), norm_sym(sym), rate, 8.0, next, mark, index, None, None,
                    format!("https://www.asterdex.com/en/futures/v1/{sym}"), 3.5,
                ));
            }
            Ok(out)
        })
    }
}

struct GmxVenue;
impl FundingVenue for GmxVenue {
    fn name(&self) -> &'static str { "GMX" }
    fn fetch<'a>(&'a self, http: &'a reqwest::Client) -> Pin<Box<dyn Future<Output = anyhow::Result<Vec<FundingRow>>> + Send + 'a>> {
        Box::pin(async move {
            let v: Value = http.get("https://arbitrum-api.gmxinfra.io/markets/info").timeout(Duration::from_secs(12)).send().await?.json().await?;
            let mut out = Vec::new();
            for r in v["markets"].as_array().into_iter().flatten() {
                let Some(name) = r["name"].as_str() else { continue };
                // GMX reports fundingRateLong in 1e30 per second; convert to hourly decimal.
                let long_rate = f_val(&r["fundingRateLong"]).unwrap_or(0.0) / 1e30 * 3600.0;
                let oi_l = f_val(&r["openInterestLong"]).unwrap_or(0.0) / 1e30;
                let oi_s = f_val(&r["openInterestShort"]).unwrap_or(0.0) / 1e30;
                let oi = Some(r2(oi_l + oi_s));
                let sym = norm_sym(name);
                if sym.is_empty() {
                    continue;
                }
                out.push(make_row(
                    "GMX", "dex", name.to_string(), sym, long_rate, 1.0, None, None, None, oi, None,
                    "https://app.gmx.io/#/trade".to_string(), 7.0,
                ));
            }
            Ok(out)
        })
    }
}

struct ParadexVenue;
impl FundingVenue for ParadexVenue {
    fn name(&self) -> &'static str { "Paradex" }
    fn fetch<'a>(&'a self, http: &'a reqwest::Client) -> Pin<Box<dyn Future<Output = anyhow::Result<Vec<FundingRow>>> + Send + 'a>> {
        Box::pin(async move {
            let v: Value = http.get("https://api.prod.paradex.trade/v1/markets/summary?market=ALL").timeout(Duration::from_secs(12)).send().await?.json().await?;
            let mut out = Vec::new();
            for r in v["results"].as_array().into_iter().flatten() {
                let Some(sym) = r["symbol"].as_str().filter(|s| s.ends_with("-PERP")) else { continue };
                let Some(rate) = f_val(&r["funding_rate"]) else { continue };
                let mark = f_val(&r["mark_price"]);
                let index = f_val(&r["underlying_price"]);
                let oi = f_val(&r["open_interest"]).and_then(|o| mark.map(|m| r2(o * m)));
                let vol = f_val(&r["volume_24h"]).map(r2);
                out.push(make_row(
                    "Paradex", "dex", sym.to_string(), norm_sym(sym), rate, 8.0, None, mark, index, oi, vol,
                    format!("https://app.paradex.trade/trade/{sym}"), 3.0,
                ));
            }
            Ok(out)
        })
    }
}

struct KrakenFuturesVenue;
impl FundingVenue for KrakenFuturesVenue {
    fn name(&self) -> &'static str { "Kraken Futures" }
    fn fetch<'a>(&'a self, http: &'a reqwest::Client) -> Pin<Box<dyn Future<Output = anyhow::Result<Vec<FundingRow>>> + Send + 'a>> {
        Box::pin(async move {
            let v: Value = http.get("https://futures.kraken.com/derivatives/api/v3/tickers").timeout(Duration::from_secs(12)).send().await?.json().await?;
            let mut out = Vec::new();
            for r in v["tickers"].as_array().into_iter().flatten() {
                let Some(sym) = r["symbol"].as_str().filter(|s| s.starts_with("PF_")) else { continue };
                // Kraken's ticker fundingRate is absolute (quote currency per contract per hour),
                // not a fraction: divide by the mark price to get the relative hourly rate.
                let mark = f_val(&r["markPrice"]);
                let Some(abs_rate) = f_val(&r["fundingRate"]) else { continue };
                let Some(rate) = mark.filter(|m| *m > 0.0).map(|m| abs_rate / m) else { continue };
                let oi = f_val(&r["openInterest"]).and_then(|o| mark.map(|m| r2(o * m)));
                let vol = f_val(&r["volumeQuote"]).map(r2);
                out.push(make_row(
                    "Kraken Futures", "cex", sym.to_string(), norm_sym(sym), rate, 1.0, None, mark, None, oi, vol,
                    format!("https://pro.kraken.com/app/trade/{sym}"), 5.0,
                ));
            }
            Ok(out)
        })
    }
}

struct DeribitVenue;
impl FundingVenue for DeribitVenue {
    fn name(&self) -> &'static str { "Deribit" }
    fn fetch<'a>(&'a self, http: &'a reqwest::Client) -> Pin<Box<dyn Future<Output = anyhow::Result<Vec<FundingRow>>> + Send + 'a>> {
        Box::pin(async move {
            let mut out = Vec::new();
            for cur in ["BTC", "ETH", "SOL"] {
                let url = format!("https://www.deribit.com/api/v2/public/get_book_summary_by_currency?currency={cur}&kind=future");
                let Ok(resp) = http.get(&url).timeout(Duration::from_secs(10)).send().await else { continue };
                let Ok(v) = resp.json::<Value>().await else { continue };
                for r in v["result"].as_array().into_iter().flatten() {
                    let Some(inst) = r["instrument_name"].as_str().filter(|s| s.ends_with("PERPETUAL")) else { continue };
                    let Some(rate) = f_val(&r["funding_8h"]) else { continue };
                    let mark = f_val(&r["mark_price"]);
                    let oi = f_val(&r["open_interest"]).map(r2);
                    let vol = f_val(&r["volume_usd"]).map(r2);
                    out.push(make_row(
                        "Deribit", "cex", inst.to_string(), cur.to_string(), rate, 8.0, None, mark, None, oi, vol,
                        format!("https://www.deribit.com/futures/{inst}"), 5.0,
                    ));
                }
            }
            if out.is_empty() {
                anyhow::bail!("Deribit returned no perpetuals");
            }
            Ok(out)
        })
    }
}

struct DriftVenue;
impl FundingVenue for DriftVenue {
    fn name(&self) -> &'static str { "Drift" }
    fn fetch<'a>(&'a self, http: &'a reqwest::Client) -> Pin<Box<dyn Future<Output = anyhow::Result<Vec<FundingRow>>> + Send + 'a>> {
        Box::pin(async move {
            let v: Value = http.get("https://data.api.drift.trade/contracts").timeout(Duration::from_secs(10)).send().await?.json().await?;
            let mut out = Vec::new();
            for r in v["contracts"].as_array().into_iter().flatten() {
                if r["product_type"].as_str() != Some("PERP") {
                    continue;
                }
                let Some(sym) = r["ticker_id"].as_str() else { continue };
                let Some(rate) = f_val(&r["funding_rate"]) else { continue };
                let mark = f_val(&r["last_price"]);
                let oi = f_val(&r["open_interest"]).and_then(|o| mark.map(|m| r2(o * m)));
                let vol = f_val(&r["quote_volume"]).map(r2);
                out.push(make_row(
                    "Drift", "dex", sym.to_string(), norm_sym(sym), rate, 1.0, None, mark, None, oi, vol,
                    format!("https://app.drift.trade/{sym}"), 5.0,
                ));
            }
            Ok(out)
        })
    }
}

fn all_venues() -> Vec<Box<dyn FundingVenue>> {
    vec![
        Box::new(HyperliquidVenue),
        Box::new(BinanceVenue),
        Box::new(BybitVenue),
        Box::new(OkxVenue),
        Box::new(BitgetVenue),
        Box::new(GateVenue),
        Box::new(KuCoinVenue),
        Box::new(DydxVenue),
        Box::new(LighterVenue),
        Box::new(AsterVenue),
        Box::new(GmxVenue),
        Box::new(ParadexVenue),
        Box::new(KrakenFuturesVenue),
        Box::new(DeribitVenue),
        Box::new(DriftVenue),
    ]
}

/// Collect once across all venues, update in-memory state + rolling history, and persist to Postgres.
pub async fn collect_once(http: &reqwest::Client, store: &Index) -> (usize, usize) {
    let venues = all_venues();
    let tracked = venues.len();
    let futs = venues.iter().map(|v| async move { (v.name(), v.fetch(http).await) });
    let results = futures::future::join_all(futs).await;

    let mut reporting = Vec::new();
    let mut failed = Vec::new();
    let mut rows = Vec::new();
    for (name, res) in results {
        match res {
            Ok(mut list) if !list.is_empty() => {
                reporting.push(name.to_string());
                list.retain(|r| r.apr_pct.is_finite() && r.apr_pct.abs() <= 5_000.0);
                rows.append(&mut list);
            }
            _ => failed.push(name.to_string()),
        }
    }

    let now = chrono::Utc::now().timestamp();
    // Update rolling in-memory history (keep up to 7 days of samples).
    {
        let mut hist = HISTORY.write().unwrap();
        let cutoff = now - 7 * 86400;
        for r in &rows {
            let q = hist.entry((r.venue.clone(), r.symbol.clone())).or_default();
            q.push_back((now, r.apr_pct));
            while q.front().is_some_and(|(ts, _)| *ts < cutoff) {
                q.pop_front();
            }
        }
    }

    let db_rows: Vec<(String, String, f64, f64, Option<f64>, Option<f64>, Option<f64>)> = rows
        .iter()
        .map(|r| (r.venue.clone(), r.symbol.clone(), r.rate_8h_pct, r.apr_pct, r.mark_price, r.open_interest_usd, r.volume_24h_usd))
        .collect();
    store.record_funding(&db_rows).await;

    let rep_count = reporting.len();
    *STATE.write().unwrap() = FundingSnapshot {
        updated_at: now,
        tracked_venues: tracked,
        reporting_venues: reporting,
        failed_venues: failed,
        rows,
    };
    (rep_count, tracked)
}

/// Start the background funding collector (runs immediately on startup, then every 5 minutes).
pub fn start(http: reqwest::Client, store: Index) {
    tokio::spawn(async move {
        loop {
            let (rep, tot) = collect_once(&http, &store).await;
            tracing::info!(reporting = rep, tracked = tot, "funding collector round finished");
            tokio::time::sleep(Duration::from_secs(300)).await;
        }
    });
}

fn history_stats(venue: &str, symbol: &str, current_apr: f64) -> (f64, f64, bool) {
    let now = chrono::Utc::now().timestamp();
    let hist = HISTORY.read().unwrap();
    let Some(q) = hist.get(&(venue.to_string(), symbol.to_string())) else {
        return (r4(current_apr / 365.0), r4(current_apr * 7.0 / 365.0), false);
    };
    let d1: Vec<f64> = q.iter().filter(|(ts, _)| *ts >= now - 86400).map(|(_, a)| *a).collect();
    let d7: Vec<f64> = q.iter().map(|(_, a)| *a).collect();
    let avg1 = if d1.is_empty() { current_apr } else { d1.iter().sum::<f64>() / d1.len() as f64 };
    let avg7 = if d7.is_empty() { current_apr } else { d7.iter().sum::<f64>() / d7.len() as f64 };
    let steady = d1.len() >= 3 && d1.iter().all(|a| a.signum() == current_apr.signum() && a.abs() >= 1.0);
    (r4(avg1 / 365.0), r4(avg7 * 7.0 / 365.0), steady)
}

const RISKS: &[&str] = &[
    "Funding rates can flip sign at any settlement, turning a carry trade into a loss.",
    "The short perp leg can be liquidated on sharp price spikes if margin is not topped up.",
    "Capital is split across venues, creating margin rebalance and transfer lag risk.",
    "Very high APRs usually last only hours on thin or newly listed markets.",
];

/// `funding_rates`: normalized perp funding rates across all reporting venues (list or matrix view).
pub fn funding_rates(a: &Map<String, Value>) -> Result<Value, ToolError> {
    let snap = snapshot();
    let view = opt_str(a, "view")?.unwrap_or_else(|| "list".into()).to_lowercase();
    let sym_filter = opt_str(a, "symbol")?.map(|s| s.trim().to_uppercase());
    let venue_filter = opt_str(a, "venue")?.map(|s| s.trim().to_lowercase());
    let min_oi = a.get("minOpenInterestUsd").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let steady_only = opt_bool(a, "steadyOnly")?.unwrap_or(false);
    let limit = a.get("limit").and_then(|v| v.as_u64()).unwrap_or(100).clamp(1, 500) as usize;

    let mut filtered: Vec<Value> = snap
        .rows
        .iter()
        .filter(|r| sym_filter.as_ref().is_none_or(|s| r.symbol == *s))
        .filter(|r| venue_filter.as_ref().is_none_or(|v| r.venue.to_lowercase().contains(v.as_str())))
        .filter(|r| min_oi <= 0.0 || r.open_interest_usd.unwrap_or(0.0) >= min_oi)
        .filter_map(|r| {
            let (e24, e7d, steady) = history_stats(&r.venue, &r.symbol, r.apr_pct);
            if steady_only && !steady {
                return None;
            }
            Some(json!({
                "venue": r.venue,
                "venueType": r.venue_type,
                "symbol": r.symbol,
                "market": r.raw_market,
                "ratePerPaymentPct": r.rate_per_payment_pct,
                "intervalHours": r.interval_hours,
                "rate8hPct": r.rate_8h_pct,
                "aprPct": r.apr_pct,
                "earned24hPct": e24,
                "earned7dPct": e7d,
                "steady": steady,
                "nextFundingTime": r.next_funding_time,
                "markPrice": r.mark_price,
                "openInterestUsd": r.open_interest_usd,
                "volume24hUsd": r.volume_24h_usd,
                "tradeUrl": r.trade_url,
            }))
        })
        .collect();

    filtered.sort_by(|a, b| b["aprPct"].as_f64().unwrap_or(0.0).abs().total_cmp(&a["aprPct"].as_f64().unwrap_or(0.0).abs()));

    let reporting = snap.reporting_venues.len();
    let tracked = snap.tracked_venues;
    let coverage = format!("{reporting} of {tracked} venues reporting");

    if view == "matrix" {
        let mut by_sym: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
        for row in &filtered {
            let sym = row["symbol"].as_str().unwrap_or("").to_string();
            let venue = row["venue"].as_str().unwrap_or("").to_string();
            by_sym.entry(sym).or_default().insert(venue, json!({
                "aprPct": row["aprPct"],
                "rate8hPct": row["rate8hPct"],
                "openInterestUsd": row["openInterestUsd"],
            }));
        }
        let mut matrix: Vec<Value> = by_sym
            .into_iter()
            .filter(|(_, m)| m.len() >= 2 || sym_filter.is_some())
            .map(|(sym, venues)| json!({ "symbol": sym, "venueCount": venues.len(), "venues": venues }))
            .collect();
        matrix.sort_by(|a, b| b["venueCount"].as_u64().cmp(&a["venueCount"].as_u64()));
        matrix.truncate(limit);
        return Ok(json!({
            "view": "matrix",
            "updatedAt": chrono::DateTime::from_timestamp(snap.updated_at, 0).map(|d| d.to_rfc3339()),
            "reporting": reporting,
            "tracked": tracked,
            "coverage": coverage,
            "reportingVenues": snap.reporting_venues,
            "failedVenues": snap.failed_venues,
            "matrix": matrix,
            "risks": RISKS,
        }));
    }

    let matched = filtered.len();
    filtered.truncate(limit);
    Ok(json!({
        "view": "list",
        "updatedAt": chrono::DateTime::from_timestamp(snap.updated_at, 0).map(|d| d.to_rfc3339()),
        "reporting": reporting,
        "tracked": tracked,
        "coverage": coverage,
        "reportingVenues": snap.reporting_venues,
        "failedVenues": snap.failed_venues,
        "matched": matched,
        "returned": filtered.len(),
        "rates": filtered,
        "risks": RISKS,
    }))
}

/// A number given as a number (JSON, MCP) or as text (a REST query string).
fn f_arg(a: &Map<String, Value>, k: &str) -> Option<f64> {
    a.get(k).and_then(|v| v.as_f64().or_else(|| v.as_str()?.trim().parse().ok())).filter(|x: &f64| x.is_finite())
}

/// The caller's limits on one opportunity: how far apart the two prices may be, and whether the rate must have held.
/// A row whose price gap is not known does not pass a price limit.
fn keep_arb(o: &Value, max_gap: Option<f64>, steady_only: bool) -> bool {
    let gap = o["priceGapPct"].as_f64().or_else(|| o["basisPct"].as_f64());
    max_gap.is_none_or(|m| gap.is_some_and(|g| g.abs() <= m)) && (!steady_only || o["steady"] == true)
}

/// `funding_arb`: ranked perp-vs-perp and spot-vs-perp funding arbitrage opportunities with price gap, fees, and risks.
pub fn funding_arb(a: &Map<String, Value>) -> Result<Value, ToolError> {
    let snap = snapshot();
    let mode = opt_str(a, "mode")?.unwrap_or_else(|| "all".into()).to_lowercase();
    let min_apr = a.get("minAprPct").and_then(|v| v.as_f64()).unwrap_or(5.0);
    let limit = a.get("limit").and_then(|v| v.as_u64()).unwrap_or(40).clamp(1, 200) as usize;
    let min_oi = f_arg(a, "minOpenInterestUsd").unwrap_or(0.0);
    let max_gap = f_arg(a, "maxPriceGapPct");
    let steady_only = a.get("steadyOnly").is_some_and(|v| v == true || v == "true");
    let only = opt_str(a, "symbol")?.map(|s| norm_sym(&s)).filter(|s| !s.is_empty());
    // A venue too small to trade on is left out before the pair is chosen, so the next best venue takes its place.
    let usable = |r: &FundingRow| only.as_ref().is_none_or(|s| *s == r.symbol) && (min_oi <= 0.0 || r.open_interest_usd.is_some_and(|o| o >= min_oi));

    let mut by_sym: HashMap<String, Vec<&FundingRow>> = HashMap::new();
    for r in snap.rows.iter().filter(|r| usable(r)) {
        if !r.symbol.is_empty() {
            by_sym.entry(r.symbol.clone()).or_default().push(r);
        }
    }

    let mut opps: Vec<Value> = Vec::new();

    // 1. Perp vs Perp: long lowest APR venue, short highest APR venue.
    if mode == "all" || mode == "perp_vs_perp" || mode == "perp" {
        for (sym, rows) in &by_sym {
            if rows.len() < 2 {
                continue;
            }
            let Some(best_short) = rows.iter().max_by(|a, b| a.apr_pct.total_cmp(&b.apr_pct)) else { continue };
            let Some(best_long) = rows.iter().min_by(|a, b| a.apr_pct.total_cmp(&b.apr_pct)) else { continue };
            if best_short.venue == best_long.venue {
                continue;
            }
            let spread_apr = best_short.apr_pct - best_long.apr_pct;
            if spread_apr < min_apr {
                continue;
            }
            let price_gap_pct = match (best_short.mark_price, best_long.mark_price) {
                (Some(s), Some(l)) if l > 0.0 => Some(r4((s - l) / l * 100.0)),
                _ => None,
            };
            // Round-trip taker fees (entry + exit on both legs) in %.
            let est_fees_pct = r4((best_short.taker_fee_bps + best_long.taker_fee_bps) * 2.0 / 100.0);
            let (_, _, steady_s) = history_stats(&best_short.venue, sym, best_short.apr_pct);
            let (_, _, steady_l) = history_stats(&best_long.venue, sym, best_long.apr_pct);
            let break_even_days = if spread_apr > 0.0 { r2(est_fees_pct / (spread_apr / 365.0)) } else { 0.0 };
            opps.push(json!({
                "kind": "perp_vs_perp",
                "symbol": sym,
                "longVenue": best_long.venue,
                "longAprPct": best_long.apr_pct,
                "longMarkPrice": best_long.mark_price,
                "longTradeUrl": best_long.trade_url,
                "shortVenue": best_short.venue,
                "shortAprPct": best_short.apr_pct,
                "shortMarkPrice": best_short.mark_price,
                "shortTradeUrl": best_short.trade_url,
                "spreadAprPct": r2(spread_apr),
                "priceGapPct": price_gap_pct,
                "estRoundTripFeesPct": est_fees_pct,
                "breakEvenDays": break_even_days,
                "steady": steady_s && steady_l,
                "minOpenInterestUsd": match (best_short.open_interest_usd, best_long.open_interest_usd) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (Some(a), None) | (None, Some(a)) => Some(a),
                    _ => None,
                },
            }));
        }
    }

    // 2. Spot vs Perp (cash and carry): hold spot on-chain, short positive-funding perp.
    if mode == "all" || mode == "spot_vs_perp" || mode == "spot" {
        for r in snap.rows.iter().filter(|r| usable(r)) {
            if r.apr_pct < min_apr {
                continue;
            }
            let spot_px = crate::prices::by_symbol(&r.symbol)
                .into_iter()
                .filter(|(_, _, t)| t.live)
                .max_by(|a, b| a.2.pool_tvl.total_cmp(&b.2.pool_tvl))
                .map(|(_, _, p)| p.usd)
                .filter(|p| p.is_finite() && *p > 0.0);
            let basis_pct = match (r.mark_price, spot_px) {
                (Some(m), Some(s)) => Some(r4((m - s) / s * 100.0)),
                _ => None,
            };
            let est_fees_pct = r4((r.taker_fee_bps * 2.0 + 10.0) / 100.0); // perp RT + ~10 bps DEX swap
            let (_, _, steady) = history_stats(&r.venue, &r.symbol, r.apr_pct);
            let break_even_days = if r.apr_pct > 0.0 { r2(est_fees_pct / (r.apr_pct / 365.0)) } else { 0.0 };
            opps.push(json!({
                "kind": "spot_vs_perp",
                "symbol": r.symbol,
                "spotPriceUsd": spot_px,
                "shortVenue": r.venue,
                "shortAprPct": r.apr_pct,
                "shortMarkPrice": r.mark_price,
                "shortTradeUrl": r.trade_url,
                "spreadAprPct": r.apr_pct,
                "basisPct": basis_pct,
                "estRoundTripFeesPct": est_fees_pct,
                "breakEvenDays": break_even_days,
                "steady": steady,
                "openInterestUsd": r.open_interest_usd,
            }));
        }
    }

    opps.retain(|o| keep_arb(o, max_gap, steady_only));
    opps.sort_by(|a, b| b["spreadAprPct"].as_f64().unwrap_or(0.0).total_cmp(&a["spreadAprPct"].as_f64().unwrap_or(0.0)));
    let matched = opps.len();
    opps.truncate(limit);

    let reporting = snap.reporting_venues.len();
    let tracked = snap.tracked_venues;
    Ok(json!({
        "updatedAt": chrono::DateTime::from_timestamp(snap.updated_at, 0).map(|d| d.to_rfc3339()),
        "reporting": reporting,
        "tracked": tracked,
        "coverage": format!("{reporting} of {tracked} venues reporting"),
        "reportingVenues": snap.reporting_venues,
        "failedVenues": snap.failed_venues,
        "matched": matched,
        "returned": opps.len(),
        "opportunities": opps,
        "risks": RISKS,
    }))
}

pub fn definitions(read: &Value) -> Vec<Value> {
    vec![
        json!({
            "name": "funding_rates",
            "title": "Normalized perpetual funding rates across venues",
            "description": "Live perpetual funding rates normalized to % per 8 hours and simple APR (no compounding) across Hyperliquid, Binance, Bybit, OKX, Bitget, Gate, KuCoin, dYdX, Lighter, Aster, GMX, Drift, Paradex, Kraken Futures, and Deribit. Supports list or cross-venue matrix view, steady filter, 24h and 7d earned estimates, and reports N of M venues reporting. Read only.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "view": { "type": "string", "enum": ["list", "matrix"], "description": "list (default) or cross-venue matrix." },
                    "symbol": { "type": "string", "description": "Optional underlying symbol filter (e.g. BTC, ETH, SOL, NVDA)." },
                    "venue": { "type": "string", "description": "Optional venue filter (e.g. Hyperliquid, Binance, Bybit)." },
                    "minOpenInterestUsd": { "type": "number", "minimum": 0, "description": "Minimum open interest in USD." },
                    "steadyOnly": { "type": "boolean", "description": "Only return rates that stayed on the same sign over recent samples." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500, "description": "Rows to return. Default 100." }
                }
            },
            "annotations": read
        }),
        json!({
            "name": "funding_arb",
            "title": "Funding rate arbitrage scanner (perp vs perp and spot vs perp)",
            "description": "Finds ranked perpetual funding arbitrage opportunities across all reporting venues: perp against perp (long low funding, short high funding) and spot against perp (hold on-chain spot, short positive funding perp), with price gap/basis, round-trip fees, break-even days, and explicit risk disclosures. Read only.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["all", "perp_vs_perp", "spot_vs_perp"], "description": "Arbitrage type. Default all." },
                    "minAprPct": { "type": "number", "description": "Minimum annualized spread APR %. Default 5." },
                    "symbol": { "type": "string", "description": "Only this coin (e.g. BTC)." },
                    "minOpenInterestUsd": { "type": "number", "minimum": 0, "description": "Leave out venues with less open interest than this for the coin. 1000000 removes thin markets." },
                    "maxPriceGapPct": { "type": "number", "minimum": 0, "description": "Leave out rows where the two prices are further apart than this %. 1 removes coins in trouble." },
                    "steadyOnly": { "type": "boolean", "description": "Only rates that kept their sign over recent samples." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200, "description": "Opportunities to return. Default 40." }
                }
            },
            "annotations": read
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arb_limits_drop_spikes() {
        let spike = json!({ "priceGapPct": -13.5, "steady": true });
        let calm = json!({ "priceGapPct": 0.2, "steady": true });
        let spot = json!({ "basisPct": 0.4, "steady": false });
        let unknown = json!({ "priceGapPct": null, "steady": true });
        for o in [&spike, &calm, &spot, &unknown] {
            assert!(keep_arb(o, None, false));
        }
        assert!(!keep_arb(&spike, Some(1.0), false));
        assert!(keep_arb(&calm, Some(1.0), true));
        assert!(keep_arb(&spot, Some(1.0), false) && !keep_arb(&spot, Some(1.0), true));
        assert!(!keep_arb(&unknown, Some(1.0), false));
    }

    #[test]
    fn normalizes_symbols_and_apr() {
        assert_eq!(norm_sym("BTCUSDT"), "BTC");
        assert_eq!(norm_sym("PF_XBTUSD"), "BTC");
        assert_eq!(norm_sym("ETH-USD-PERP"), "ETH");
        let row = make_row("Hyperliquid", "dex", "BTC".into(), "BTC".into(), 0.0001, 1.0, None, Some(100_000.0), None, None, None, "https://app.hyperliquid.xyz/trade/BTC".into(), 3.5);
        assert_eq!(row.rate_8h_pct, 0.08);
        assert_eq!(row.apr_pct, 87.6);
    }
}
