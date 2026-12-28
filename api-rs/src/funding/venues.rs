//! The exchanges: where each one publishes its funding rates, how a row is read from its answer, its fees, and its logo.
//! Only official public addresses, no keys. An exchange that refuses our server's country is shown as not available
//! and asked again only every six hours; nothing here goes around such a refusal.

use super::FundingRow;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// `taker` and `maker`: basis points for a new account, from the exchange's own fee page or its contract list.
/// `hourly`: funding is always paid every hour. `past`: the exchange publishes its past rates (see history.rs).
pub struct Venue {
    pub name: &'static str,
    pub kind: &'static str,
    pub taker: f64,
    pub maker: f64,
    pub hourly: bool,
    pub past: bool,
    pub icon: &'static str,
}

const fn v(name: &'static str, kind: &'static str, taker: f64, maker: f64, hourly: bool, past: bool, icon: &'static str) -> Venue {
    Venue { name, kind, taker, maker, hourly, past, icon }
}

pub const VENUES: [Venue; 21] = [
    v("Hyperliquid", "dex", 4.5, 1.5, true, true, "hyperliquid"),
    v("Binance", "cex", 5.0, 2.0, false, true, "binance-cex"),
    v("Bybit", "cex", 5.5, 2.0, false, true, "bybit"),
    v("OKX", "cex", 5.0, 2.0, false, true, "okx"),
    v("Bitget", "cex", 6.0, 2.0, false, true, "bitget"),
    v("Gate", "cex", 5.0, 2.0, false, true, "gate"),
    v("KuCoin", "cex", 6.0, 2.0, false, true, "kucoin"),
    v("dYdX", "dex", 5.0, 1.0, true, true, "dydx"),
    v("Lighter", "dex", 0.0, 0.0, true, true, "lighter"),
    v("Aster", "dex", 4.0, 0.0, false, true, "aster"),
    v("GMX", "dex", 7.0, 7.0, true, false, "gmx"),
    v("Paradex", "dex", 4.5, 0.5, true, false, "paradex"),
    v("Kraken Futures", "cex", 5.0, 2.0, true, true, "kraken"),
    v("Deribit", "cex", 5.0, 0.0, true, true, "deribit"),
    v("MEXC", "cex", 2.0, 0.0, false, true, "mexc"),
    v("BingX", "cex", 5.0, 2.0, false, true, "bingx"),
    v("Aevo", "dex", 6.5, 3.5, true, true, "aevo"),
    v("Extended", "dex", 3.5, 0.0, true, true, "extended"),
    v("Orderly", "dex", 6.0, 3.0, false, true, "orderly"),
    v("Pacifica", "dex", 4.0, 1.5, true, true, "pacifica"),
    v("Backpack", "cex", 5.0, 2.0, true, true, "backpack"),
];

pub fn venue(name: &str) -> Option<&'static Venue> {
    VENUES.iter().find(|v| v.name.eq_ignore_ascii_case(name.trim()))
}

/// "kraken", "Kraken Futures" and "gate" all name an exchange: its full name first, then the only one that starts so.
pub fn find(name: &str) -> Option<&'static Venue> {
    let n = name.trim().to_lowercase();
    if n.is_empty() { return None; }
    venue(&n).or_else(|| { let mut l = VENUES.iter().filter(|v| v.name.to_lowercase().starts_with(&n)); l.next().filter(|_| l.next().is_none()) })
}

// ---- asking ----

/// Why an exchange gave nothing, in words for the answer.
#[derive(Debug, Clone, PartialEq)]
pub enum Fail { Country(u16), Status(u16), Silent, Unreached, Format }

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Fail::Country(s) => write!(f, "refuses requests from the country our server is in (HTTP {s})"),
            Fail::Status(s) => write!(f, "answered with an error (HTTP {s})"),
            Fail::Silent => f.write_str("did not answer in time"),
            Fail::Unreached => f.write_str("could not be reached from our server"),
            Fail::Format => f.write_str("answered in a form we could not read"),
        }
    }
}

/// A refusal by country says so in its status (451) or its text.
pub fn refusal(status: u16, body: &str) -> Fail {
    let b = body.to_lowercase();
    if status == 451 || (matches!(status, 401 | 403) && ["your country", "restricted location", "restricted region", "restricted country", "geo"].iter().any(|w| b.contains(w))) { Fail::Country(status) } else { Fail::Status(status) }
}

pub async fn send(rq: reqwest::RequestBuilder) -> Result<bytes::Bytes, Fail> {
    let rq = rq.timeout(Duration::from_secs(15));
    // No connection in the 3 seconds our client allows is often only a busy moment: once more, a little later.
    let again = rq.try_clone();
    let first = rq.send().await;
    let r = match (first, again) {
        (Err(e), Some(rq)) if e.is_connect() => { tokio::time::sleep(Duration::from_secs(2)).await; rq.send().await }
        (r, _) => r,
    }.map_err(|e| {
        tracing::info!(host = e.url().and_then(|u| u.host_str()).unwrap_or(""), why = %crate::funding::deepest(&e), "funding request failed");
        if e.is_timeout() { Fail::Silent } else { Fail::Unreached }
    })?;
    let status = r.status();
    let body = r.bytes().await.map_err(|_| Fail::Silent)?;
    if !status.is_success() {
        return Err(refusal(status.as_u16(), &String::from_utf8_lossy(&body[..body.len().min(2000)])));
    }
    Ok(body)
}

pub async fn get(http: &reqwest::Client, url: &str) -> Result<Value, Fail> {
    serde_json::from_slice(&send(http.get(url)).await?).map_err(|_| Fail::Format)
}

/// The rows of a big list, read one at a time.
async fn list(http: &reqwest::Client, url: &str, field: Option<&str>, mut row: impl FnMut(Value)) -> Result<(), Fail> {
    let body = send(http.get(url)).await?;
    crate::bigjson::each(&body, field, &mut row).map_err(|_| Fail::Format)
}

/// Facts that rarely change (contract size, own fees, margin, what kind of thing it is), read every six hours.
#[derive(Clone, Default, Debug)]
pub struct Facts { pub size: Option<f64>, pub taker: Option<f64>, pub maker: Option<f64>, pub margin: Option<f64>, pub hours: Option<f64>, pub kind: Option<&'static str>, pub icon: Option<String> }
type FactMap = std::sync::Arc<HashMap<String, Facts>>;
static FACTS: LazyLock<Mutex<HashMap<&'static str, (Instant, FactMap)>>> = LazyLock::new(Default::default);
static REFUSED: LazyLock<Mutex<HashMap<&'static str, (Instant, Fail)>>> = LazyLock::new(Default::default);
const SIX_HOURS: Duration = Duration::from_secs(6 * 3600);

/// The rates of one exchange now. A country refusal is remembered, so it is not asked every round.
pub async fn fetch(name: &'static str, http: &reqwest::Client) -> Result<Vec<FundingRow>, Fail> {
    if let Some((at, f)) = REFUSED.lock().unwrap().get(name) && at.elapsed() < SIX_HOURS { return Err(f.clone()); }
    let r = ask(name, http).await;
    if let Err(f @ Fail::Country(_)) = &r { REFUSED.lock().unwrap().insert(name, (Instant::now(), f.clone())); }
    r.and_then(|l| if l.is_empty() { Err(Fail::Format) } else { Ok(l) })
}

async fn facts(name: &'static str, http: &reqwest::Client) -> Result<FactMap, Fail> {
    let old = FACTS.lock().unwrap().get(name).cloned();
    if let Some((at, m)) = &old && at.elapsed() < SIX_HOURS { return Ok(m.clone()); }
    let mut m = HashMap::new();
    let r = match name {
        "MEXC" => list(http, "https://contract.mexc.com/api/v1/contract/detail", Some("data"), |r| m.extend(mexc_fact(&r))).await,
        "Backpack" => list(http, "https://api.backpack.exchange/api/v1/markets", None, |r| m.extend(backpack_fact(&r))).await,
        "Orderly" => get(http, "https://api-evm.orderly.org/v1/public/info").await.map(|v| m.extend(rows(&v["data"]["rows"]).iter().filter_map(orderly_fact))),
        "Aevo" => list(http, "https://api.aevo.xyz/markets?instrument_type=PERPETUAL", None, |r| m.extend(aevo_fact(&r))).await,
        _ => Ok(()),
    };
    match (r, old) {
        (Ok(()), _) => {
            let m = std::sync::Arc::new(m);
            FACTS.lock().unwrap().insert(name, (Instant::now(), m.clone()));
            Ok(m)
        }
        // Facts of yesterday are better than no rates.
        (Err(_), Some((_, m))) => Ok(m),
        (Err(e), None) => Err(e),
    }
}

/// The picture an exchange shows for its own contract of this name.
pub fn icon_of(venue: &str, market: &str) -> Option<String> {
    FACTS.lock().unwrap().get(venue)?.1.get(market)?.icon.clone()
}

/// How many contracts we hold facts of, for /health.
pub fn facts_held() -> usize {
    FACTS.lock().unwrap().values().map(|(_, m)| m.len()).sum()
}

async fn ask(name: &'static str, http: &reqwest::Client) -> Result<Vec<FundingRow>, Fail> {
    let mut out = Vec::new();
    match name {
        "Hyperliquid" => {
            let b = send(http.post("https://api.hyperliquid.xyz/info").json(&json!({ "type": "metaAndAssetCtxs" }))).await?;
            out = hyperliquid(&serde_json::from_slice(&b).map_err(|_| Fail::Format)?);
        }
        "Binance" | "Aster" => {
            let base = if name == "Binance" { "https://fapi.binance.com" } else { "https://fapi.asterdex.com" };
            let (p, i, t) = (format!("{base}/fapi/v1/premiumIndex"), format!("{base}/fapi/v1/fundingInfo"), format!("{base}/fapi/v1/ticker/24hr"));
            let (rates, info, vol) = futures::join!(get(http, &p), get(http, &i), get(http, &t));
            out = binance_like(name, &rates?, &info?, &vol.unwrap_or(Value::Null));
        }
        "Bybit" => out = bybit(&get(http, "https://api.bybit.com/v5/market/tickers?category=linear").await?),
        "OKX" => {
            let u = |p: &str| format!("https://www.okx.com/api/v5/{p}");
            let (a, b, c, d) = (u("public/funding-rate?instId=ANY"), u("public/mark-price?instType=SWAP"), u("market/tickers?instType=SWAP"), u("public/open-interest?instType=SWAP"));
            let (r, m, t, o) = futures::join!(get(http, &a), get(http, &b), get(http, &c), get(http, &d));
            let n = Value::Null;
            out = okx(&r?, m.as_ref().unwrap_or(&n), t.as_ref().unwrap_or(&n), o.as_ref().unwrap_or(&n));
            // The whole list in one call is not promised everywhere; the largest coins one by one always were.
            if out.is_empty() {
                for s in ["BTC", "ETH", "SOL", "ARB", "OP", "DOGE", "XRP", "AVAX", "LINK", "SUI"] {
                    let one = get(http, &u(&format!("public/funding-rate?instId={s}-USDT-SWAP"))).await?;
                    out.extend(okx(&one, m.as_ref().unwrap_or(&n), t.as_ref().unwrap_or(&n), o.as_ref().unwrap_or(&n)));
                }
            }
        }
        "Bitget" => {
            let hours = get(http, "https://api.bitget.com/api/v2/mix/market/current-fund-rate?productType=USDT-FUTURES").await?;
            let hours: HashMap<&str, &Value> = rows(&hours["data"]).iter().filter_map(|r| Some((r["symbol"].as_str()?, r))).collect();
            list(http, "https://api.bitget.com/api/v2/mix/market/tickers?productType=USDT-FUTURES", Some("data"), |r| out.extend(bitget(&r, hours.get(r["symbol"].as_str().unwrap_or("")).copied()))).await?;
        }
        "Gate" => {
            let mut vol = HashMap::new();
            let _ = list(http, "https://api.gateio.ws/api/v4/futures/usdt/tickers", None, |r| if let (Some(c), Some(x)) = (r["contract"].as_str(), num(&r["volume_24h_quote"])) { vol.insert(c.to_string(), x); }).await;
            list(http, "https://api.gateio.ws/api/v4/futures/usdt/contracts", None, |r| out.extend(gate(&r, vol.get(r["name"].as_str().unwrap_or("")).copied()))).await?;
        }
        "KuCoin" => list(http, "https://api-futures.kucoin.com/api/v1/contracts/active", Some("data"), |r| out.extend(kucoin(&r))).await?,
        "dYdX" => out = dydx(&get(http, "https://indexer.dydx.trade/v4/perpetualMarkets").await?),
        "Lighter" => {
            let mut book = HashMap::new();
            let _ = list(http, "https://mainnet.zklighter.elliot.ai/api/v1/orderBookDetails", Some("order_book_details"), |r| if let Some(i) = r["market_id"].as_i64() { book.insert(i, r); }).await;
            out = lighter(&get(http, "https://mainnet.zklighter.elliot.ai/api/v1/funding-rates").await?, &book);
        }
        "GMX" => out = gmx(&get(http, "https://arbitrum-api.gmxinfra.io/markets/info").await?),
        "Paradex" => list(http, "https://api.prod.paradex.trade/v1/markets/summary?market=ALL", Some("results"), |r| out.extend(paradex(&r))).await?,
        "Kraken Futures" => out = kraken(&get(http, "https://futures.kraken.com/derivatives/api/v3/tickers").await?),
        "Deribit" => {
            for cur in ["BTC", "ETH", "SOL"] {
                out.extend(deribit(cur, &get(http, &format!("https://www.deribit.com/api/v2/public/get_book_summary_by_currency?currency={cur}&kind=future")).await?));
            }
        }
        "MEXC" => {
            let f = facts(name, http).await?;
            let mut cycle = HashMap::new();
            list(http, "https://contract.mexc.com/api/v1/contract/funding_rate", Some("data"), |r| if let (Some(s), Some(h)) = (r["symbol"].as_str(), num(&r["collectCycle"])) { cycle.insert(s.to_string(), (h, r["nextSettleTime"].as_i64())); }).await?;
            list(http, "https://contract.mexc.com/api/v1/contract/ticker", Some("data"), |r| { let s = r["symbol"].as_str().unwrap_or(""); out.extend(mexc(&r, cycle.get(s).copied(), f.get(s))) }).await?;
        }
        "BingX" => {
            let mut vol = HashMap::new();
            let _ = list(http, "https://open-api.bingx.com/openApi/swap/v2/quote/ticker", Some("data"), |r| if let (Some(c), Some(x)) = (r["symbol"].as_str(), num(&r["quoteVolume"])) { vol.insert(c.to_string(), x); }).await;
            list(http, "https://open-api.bingx.com/openApi/swap/v2/quote/premiumIndex", Some("data"), |r| out.extend(bingx(&r, vol.get(r["symbol"].as_str().unwrap_or("")).copied()))).await?;
        }
        "Aevo" => {
            let f = facts(name, http).await?;
            // The mark price moves, the facts do not: both lists are small.
            let mut marks = HashMap::new();
            list(http, "https://api.aevo.xyz/markets?instrument_type=PERPETUAL", None, |r| if let (Some(n), Some(m)) = (r["instrument_name"].as_str(), num(&r["mark_price"])) { marks.insert(n.to_string(), m); }).await?;
            list(http, "https://api.aevo.xyz/coingecko-statistics", None, |r| { let n = r["ticker_id"].as_str().unwrap_or(""); out.extend(aevo(&r, marks.get(n).copied(), f.get(n))) }).await?;
        }
        "Extended" => list(http, "https://api.starknet.extended.exchange/api/v1/info/markets", Some("data"), |r| out.extend(extended(&r))).await?,
        "Orderly" => {
            let f = facts(name, http).await?;
            let v = get(http, "https://api-evm.orderly.org/v1/public/futures").await?;
            out = rows(&v["data"]["rows"]).iter().filter_map(|r| orderly(r, f.get(r["symbol"].as_str()?))).collect();
        }
        "Pacifica" => list(http, "https://api.pacifica.fi/api/v1/info/prices", Some("data"), |r| out.extend(pacifica(&r))).await?,
        "Backpack" => {
            let f = facts(name, http).await?;
            let by = |v: Result<Value, Fail>, k: &str| -> HashMap<String, f64> { v.ok().iter().flat_map(rows).filter_map(|r| Some((r["symbol"].as_str()?.to_string(), num(&r[k])?))).collect() };
            let (oi, vol) = futures::join!(get(http, "https://api.backpack.exchange/api/v1/openInterest"), get(http, "https://api.backpack.exchange/api/v1/tickers"));
            let (oi, vol) = (by(oi, "openInterest"), by(vol, "quoteVolume"));
            list(http, "https://api.backpack.exchange/api/v1/markPrices", None, |r| { let s = r["symbol"].as_str().unwrap_or(""); out.extend(backpack(&r, oi.get(s).copied(), vol.get(s).copied(), f.get(s))) }).await?;
        }
        _ => return Err(Fail::Format),
    }
    Ok(out)
}

// ---- the coin behind a contract's name ----

/// The coin and how many of it one contract unit stands for: "1000PEPEUSDT", "kPEPE" and "PEPE_USDT" are all PEPE, but
/// the first two quote 1,000 of them. The price is divided by that number, so prices can be compared.
pub fn coin(raw: &str) -> (String, f64) {
    let raw = raw.trim();
    let thousand = raw.len() > 2 && raw.starts_with('k') && raw[1..].starts_with(|c: char| c.is_ascii_uppercase());
    let u = if thousand { raw[1..].to_uppercase() } else { raw.to_uppercase() };
    let u = ["PF_", "PI_", "PERP_"].iter().find_map(|p| u.strip_prefix(p)).unwrap_or(&u).to_string();
    let mut base = match u.find(['-', '_', '/', ' ']) {
        Some(0) | None => ["USDTM", "USDCM", "USDM", "USDT", "USDC", "USD1", "USD", "PERP"].iter().find_map(|q| u.strip_suffix(q)).filter(|b| !b.is_empty()).unwrap_or(&u).to_string(),
        Some(i) => u[..i].to_string(),
    };
    // Stocks and the like: "NVDA.US" (Backpack), "NCSKNVDA2USD" (BingX).
    if let Some(b) = base.strip_suffix(".US") { base = b.to_string(); }
    if let Some(b) = base.strip_prefix("NCSK").and_then(|b| b.strip_suffix("2USD")) { base = b.to_string(); }
    // MEXC: "MUSTOCK", and a few companies by name.
    if let Some(b) = base.strip_suffix("STOCK").filter(|b| !b.is_empty()) { base = b.to_string(); }
    if let Some((_, t)) = [("NVIDIA", "NVDA"), ("TESLA", "TSLA"), ("COINBASE", "COIN")].iter().find(|(n, _)| *n == base) { base = (*t).to_string(); }
    let mut many = if thousand { 1e3 } else { 1.0 };
    let digits = base.len() - base.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if let Some(n) = base[..digits].parse::<f64>().ok().filter(|n| [1e3, 1e4, 1e5, 1e6].contains(n)) && base.len() > digits {
        many *= n;
        base = base[digits..].to_string();
    } else if let Some(b) = base.strip_prefix("1M").filter(|b| b.len() >= 5) {
        many *= 1e6;
        base = b.to_string();
    } else if let Some(b) = base.strip_suffix("1000").filter(|b| b.len() >= 3 && b.chars().all(|c| c.is_ascii_alphabetic())) {
        many *= 1e3;
        base = b.to_string();
    }
    (if base == "XBT" { "BTC".into() } else { base }, many)
}

// ---- reading ----

pub fn num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok())).filter(|x| x.is_finite())
}
fn rows(v: &Value) -> &[Value] { v.as_array().map_or(&[], |a| a) }
fn r2(x: f64) -> f64 { (x * 100.0).round() / 100.0 }
fn r6(x: f64) -> f64 { (x * 1e6).round() / 1e6 }

/// A row from its rate per payment (a fraction, 0.0001 = 0.01%) and the hours between payments. `mark` is as quoted.
pub fn row(venue_name: &str, market: &str, rate: f64, hours: f64, mark: Option<f64>, url: String) -> Option<FundingRow> {
    let v = venue(venue_name)?;
    let (symbol, many) = coin(market);
    if symbol.is_empty() || !rate.is_finite() || !(hours > 0.0 && hours <= 24.0) { return None; }
    let per = rate * 100.0;
    Some(FundingRow {
        venue: v.name.into(), venue_type: v.kind.into(), symbol, raw_market: market.into(),
        rate_per_payment_pct: r6(per), interval_hours: hours, rate_8h_pct: r6(per * 8.0 / hours),
        // Simple, no compounding: what a year of this one rate would add up to.
        apr_pct: r2(per * 8760.0 / hours),
        next_funding_time: None, mark_price: mark.filter(|m| *m > 0.0).map(|m| m / many), index_price: None,
        open_interest_usd: None, volume_24h_usd: None, trade_url: url, taker_fee_bps: v.taker, maker_fee_bps: v.maker,
        maintenance_margin_pct: None, asset_kind: None, history_id: None, long_cost_apr_pct: None, short_cost_apr_pct: None, units: many,
    })
}
trait With { fn with(self, f: impl FnOnce(&mut FundingRow)) -> Option<FundingRow>; }
impl With for Option<FundingRow> { fn with(mut self, f: impl FnOnce(&mut FundingRow)) -> Option<FundingRow> { if let Some(r) = &mut self { f(r) } self } }
fn usd(coins: Option<f64>, price: Option<f64>) -> Option<f64> { Some(r2(coins? * price?)) }

pub fn hyperliquid(v: &Value) -> Vec<FundingRow> {
    rows(&v[0]["universe"]).iter().zip(rows(&v[1])).filter_map(|(m, c)| {
        let (name, mark) = (m["name"].as_str()?, num(&c["markPx"]));
        if m["isDelisted"] == true { return None; }
        row("Hyperliquid", name, num(&c["funding"])?, 1.0, mark, format!("https://app.hyperliquid.xyz/trade/{name}")).with(|r| {
            r.index_price = num(&c["oraclePx"]).map(|p| p / r.units);
            r.open_interest_usd = usd(num(&c["openInterest"]), mark);
            r.volume_24h_usd = num(&c["dayNtlVlm"]).map(r2);
            // Hyperliquid: half of the first margin at the highest leverage.
            r.maintenance_margin_pct = num(&m["maxLeverage"]).filter(|l| *l > 0.0).map(|l| 50.0 / l);
        })
    }).collect()
}

pub fn binance_like(name: &str, rates: &Value, info: &Value, vol: &Value) -> Vec<FundingRow> {
    let hours: HashMap<&str, f64> = rows(info).iter().filter_map(|r| Some((r["symbol"].as_str()?, num(&r["fundingIntervalHours"])?))).collect();
    let vol: HashMap<&str, f64> = rows(vol).iter().filter_map(|r| Some((r["symbol"].as_str()?, num(&r["quoteVolume"])?))).collect();
    rows(rates).iter().filter_map(|r| {
        let s = r["symbol"].as_str().filter(|s| name != "Binance" || s.ends_with("USDT"))?;
        let url = if name == "Binance" { format!("https://www.binance.com/en/futures/{s}") } else { format!("https://www.asterdex.com/en/trade/pro/futures/{s}") };
        // Only contracts that left the usual eight hours are in the list.
        row(name, s, num(&r["lastFundingRate"])?, hours.get(s).copied().unwrap_or(8.0), num(&r["markPrice"]), url).with(|x| {
            x.index_price = num(&r["indexPrice"]).map(|p| p / x.units);
            x.next_funding_time = r["nextFundingTime"].as_i64().filter(|t| *t > 0);
            x.volume_24h_usd = vol.get(s).copied().map(r2);
        })
    }).collect()
}

pub fn bybit(v: &Value) -> Vec<FundingRow> {
    rows(&v["result"]["list"]).iter().filter_map(|r| {
        let s = r["symbol"].as_str().filter(|s| s.ends_with("USDT"))?;
        row("Bybit", s, num(&r["fundingRate"])?, num(&r["fundingIntervalHour"])?, num(&r["markPrice"]), format!("https://www.bybit.com/trade/usdt/{s}")).with(|x| {
            x.index_price = num(&r["indexPrice"]).map(|p| p / x.units);
            x.open_interest_usd = num(&r["openInterestValue"]).map(r2);
            x.volume_24h_usd = num(&r["turnover24h"]).map(r2);
            x.next_funding_time = num(&r["nextFundingTime"]).map(|t| t as i64);
        })
    }).collect()
}

pub fn okx(rates: &Value, marks: &Value, tickers: &Value, oi: &Value) -> Vec<FundingRow> {
    let by = |v: &Value, k: &str| -> HashMap<String, f64> { rows(&v["data"]).iter().filter_map(|r| Some((r["instId"].as_str()?.to_string(), num(&r[k])?))).collect() };
    let (mark, vol, oi) = (by(marks, "markPx"), by(tickers, "volCcy24h"), by(oi, "oiUsd"));
    rows(&rates["data"]).iter().filter_map(|r| {
        let s = r["instId"].as_str().filter(|s| s.ends_with("-USDT-SWAP"))?;
        // `fundingTime` is the coming payment, `nextFundingTime` the one after it: their distance is the interval.
        let (a, b) = (num(&r["fundingTime"]), num(&r["nextFundingTime"]));
        let hours = match (a, b) { (Some(a), Some(b)) if b > a => ((b - a) / 3.6e6).round(), _ => 8.0 };
        let m = mark.get(s).copied();
        row("OKX", s, num(&r["fundingRate"])?, hours, m, format!("https://www.okx.com/trade-swap/{}", s.to_lowercase())).with(|x| {
            x.next_funding_time = a.map(|t| t as i64);
            x.volume_24h_usd = usd(vol.get(s).copied(), m);
            x.open_interest_usd = oi.get(s).copied().map(r2);
        })
    }).collect()
}

fn bitget(r: &Value, f: Option<&Value>) -> Option<FundingRow> {
    let (s, mark, f) = (r["symbol"].as_str()?, num(&r["markPrice"]), f?);
    row("Bitget", s, num(&r["fundingRate"])?, num(&f["fundingRateInterval"])?, mark, format!("https://www.bitget.com/futures/usdt/{s}")).with(|x| {
        x.index_price = num(&r["indexPrice"]).map(|p| p / x.units);
        x.open_interest_usd = usd(num(&r["holdingAmount"]), mark);
        x.volume_24h_usd = num(&r["usdtVolume"]).map(r2);
        x.next_funding_time = num(&f["nextUpdate"]).map(|t| t as i64);
    })
}

fn gate(r: &Value, vol: Option<f64>) -> Option<FundingRow> {
    let (s, mark) = (r["name"].as_str()?, num(&r["mark_price"]));
    if r["in_delisting"] == true { return None; }
    row("Gate", s, num(&r["funding_rate"])?, num(&r["funding_interval"])? / 3600.0, mark, format!("https://www.gate.io/futures/USDT/{s}")).with(|x| {
        x.index_price = num(&r["index_price"]).map(|p| p / x.units);
        x.open_interest_usd = usd(num(&r["position_size"]).zip(num(&r["quanto_multiplier"])).map(|(a, b)| a * b), mark);
        x.volume_24h_usd = vol.map(r2);
        x.next_funding_time = r["funding_next_apply"].as_i64().map(|t| t * 1000);
        x.maintenance_margin_pct = num(&r["maintenance_rate"]).map(|m| m * 100.0);
        x.asset_kind = Some(match r["contract_type"].as_str().unwrap_or("") { "stocks" => "stock", "indices" => "index", "metals" | "commodities" => "commodity", "forex" => "currency", _ => "crypto" });
    })
}

fn kucoin(r: &Value) -> Option<FundingRow> {
    let (s, mark) = (r["symbol"].as_str().filter(|s| s.ends_with("USDTM"))?, num(&r["markPrice"]));
    let hours = num(&r["currentFundingRateGranularity"]).or_else(|| num(&r["fundingRateGranularity"]))? / 3.6e6;
    row("KuCoin", s, num(&r["fundingFeeRate"])?, hours, mark, format!("https://www.kucoin.com/futures/trade/{s}")).with(|x| {
        x.index_price = num(&r["indexPrice"]).map(|p| p / x.units);
        x.open_interest_usd = usd(num(&r["openInterest"]).zip(num(&r["multiplier"])).map(|(a, b)| a * b), mark);
        x.volume_24h_usd = num(&r["turnoverOf24h"]).map(r2);
        x.next_funding_time = r["nextFundingRateDateTime"].as_i64();
        x.maintenance_margin_pct = num(&r["maintainMargin"]).map(|m| m * 100.0);
        x.asset_kind = match r["assetClass"].as_str() { Some("CRYPTO") => Some("crypto"), Some("STOCK") => Some("stock"), Some("METAL" | "COMMODITY") => Some("commodity"), _ => None };
        if let Some(t) = num(&r["takerFeeRate"]) { x.taker_fee_bps = r2(t * 1e4); }
        if let Some(t) = num(&r["makerFeeRate"]) { x.maker_fee_bps = r2(t * 1e4); }
    })
}

pub fn dydx(v: &Value) -> Vec<FundingRow> {
    v["markets"].as_object().into_iter().flatten().filter_map(|(s, r)| {
        if r["status"] != "ACTIVE" { return None; }
        let mark = num(&r["oraclePrice"]);
        row("dYdX", s, num(&r["nextFundingRate"])?, 1.0, mark, format!("https://trade.dydx.exchange/trade/{s}")).with(|x| {
            x.index_price = x.mark_price;
            x.open_interest_usd = usd(num(&r["openInterest"]), mark);
            x.volume_24h_usd = num(&r["volume24H"]).map(r2);
            x.maintenance_margin_pct = num(&r["maintenanceMarginFraction"]).map(|m| m * 100.0);
        })
    }).collect()
}

/// Lighter names a rate for eight hours and takes an eighth of it every hour.
pub fn lighter(v: &Value, book: &HashMap<i64, Value>) -> Vec<FundingRow> {
    rows(&v["funding_rates"]).iter().filter(|r| r["exchange"].as_str().is_some_and(|e| e.eq_ignore_ascii_case("lighter"))).filter_map(|r| {
        let (s, id) = (r["symbol"].as_str()?, r["market_id"].as_i64()?);
        let b = book.get(&id);
        let f = |k: &str| b.and_then(|b| num(&b[k]));
        row("Lighter", s, num(&r["rate"])? / 8.0, 1.0, f("mark_price"), format!("https://app.lighter.xyz/trade/{s}")).with(|x| {
            x.index_price = f("index_price").map(|p| p / x.units);
            x.open_interest_usd = f("open_interest_usd").map(r2);
            x.volume_24h_usd = f("daily_quote_token_volume").map(r2);
            x.maintenance_margin_pct = f("maintenance_margin_fraction").map(|m| m / 100.0);
            x.history_id = Some(id.to_string());
        })
    }).collect()
}

/// GMX gives yearly rates with 30 decimals; plus means that side pays. Its two sides differ, and a borrowing fee comes on
/// top, so each side keeps its own cost. A coin can have several markets: the largest one stands for it.
pub fn gmx(v: &Value) -> Vec<FundingRow> {
    let mut best: HashMap<String, FundingRow> = HashMap::new();
    for r in rows(&v["markets"]) {
        let e = |k: &str| num(&r[k]).map(|x| x / 1e30);
        let (Some(name), Some(long)) = (r["name"].as_str(), e("fundingRateLong")) else { continue };
        let Some(x) = row("GMX", name, long / 8760.0, 1.0, None, "https://app.gmx.io/#/trade".into()).with(|x| {
            x.open_interest_usd = e("openInterestLong").zip(e("openInterestShort")).map(|(a, b)| r2(a + b));
            x.long_cost_apr_pct = e("netRateLong").map(|p| r2(p * 100.0));
            x.short_cost_apr_pct = e("netRateShort").map(|p| r2(p * 100.0));
        }) else { continue };
        if best.get(&x.symbol).is_none_or(|b| b.open_interest_usd < x.open_interest_usd) { best.insert(x.symbol.clone(), x); }
    }
    best.into_values().collect()
}

fn paradex(r: &Value) -> Option<FundingRow> {
    let (s, mark) = (r["symbol"].as_str().filter(|s| s.ends_with("-PERP"))?, num(&r["mark_price"]));
    row("Paradex", s, num(&r["funding_rate"])?, 8.0, mark, format!("https://app.paradex.trade/trade/{s}")).with(|x| {
        x.index_price = num(&r["underlying_price"]).map(|p| p / x.units);
        x.open_interest_usd = usd(num(&r["open_interest"]), mark);
        x.volume_24h_usd = num(&r["volume_24h"]).map(r2);
    })
}

/// Kraken's ticker rate is money for one contract and hour, not a fraction: the mark price makes it one.
pub fn kraken(v: &Value) -> Vec<FundingRow> {
    rows(&v["tickers"]).iter().filter_map(|r| {
        let (s, mark) = (r["symbol"].as_str().filter(|s| s.starts_with("PF_"))?, num(&r["markPrice"]).filter(|m| *m > 0.0)?);
        row("Kraken Futures", s, num(&r["fundingRate"])? / mark, 1.0, Some(mark), format!("https://pro.kraken.com/app/trade/{s}")).with(|x| {
            x.open_interest_usd = usd(num(&r["openInterest"]), Some(mark));
            x.volume_24h_usd = num(&r["volumeQuote"]).map(r2);
        })
    }).collect()
}

pub fn deribit(cur: &str, v: &Value) -> Vec<FundingRow> {
    rows(&v["result"]).iter().filter_map(|r| {
        let s = r["instrument_name"].as_str().filter(|s| s.ends_with("PERPETUAL"))?;
        row("Deribit", s, num(&r["funding_8h"])?, 8.0, num(&r["mark_price"]), format!("https://www.deribit.com/futures/{s}")).with(|x| {
            x.symbol = cur.into();
            x.open_interest_usd = num(&r["open_interest"]).map(r2);
            x.volume_24h_usd = num(&r["volume_usd"]).map(r2);
        })
    }).collect()
}

fn mexc_fact(r: &Value) -> Option<(String, Facts)> {
    let has = |w: &str| rows(&r["conceptPlate"]).iter().any(|p| p.as_str().is_some_and(|p| p.trim_start_matches("mc-trade-zone-").eq_ignore_ascii_case(w)));
    let kind = if has("Commodities") || has("metals") || has("OIL") { Some("commodity") } else if has("Forex") { Some("currency") } else if has("ETF") { Some("fund") } else if has("stockindex") { Some("index") } else if has("Stock") { Some("stock") } else if has("tradfi") { None } else { Some("crypto") };
    Some((r["symbol"].as_str()?.into(), Facts {
        size: num(&r["contractSize"]), taker: num(&r["takerFeeRate"]), maker: num(&r["makerFeeRate"]), margin: num(&r["maintenanceMarginRate"]), hours: None, kind,
        icon: r["baseCoinIconUrl"].as_str().filter(|u| u.starts_with("https://")).map(String::from),
    }))
}
fn mexc(r: &Value, cycle: Option<(f64, Option<i64>)>, f: Option<&Facts>) -> Option<FundingRow> {
    let (s, mark, (hours, next)) = (r["symbol"].as_str().filter(|s| s.ends_with("_USDT"))?, num(&r["fairPrice"]), cycle?);
    row("MEXC", s, num(&r["fundingRate"])?, hours, mark, format!("https://www.mexc.com/futures/{s}")).with(|x| {
        x.index_price = num(&r["indexPrice"]).map(|p| p / x.units);
        x.volume_24h_usd = num(&r["amount24"]).map(r2);
        x.next_funding_time = next;
        fill(x, f);
        x.open_interest_usd = usd(num(&r["holdVol"]).zip(f.and_then(|f| f.size)).map(|(a, b)| a * b), mark);
    })
}
fn fill(x: &mut FundingRow, f: Option<&Facts>) {
    let Some(f) = f else { return };
    if let Some(t) = f.taker { x.taker_fee_bps = r2(t * 1e4); }
    if let Some(t) = f.maker { x.maker_fee_bps = r2(t * 1e4); }
    x.maintenance_margin_pct = f.margin.map(|m| m * 100.0);
    x.asset_kind = f.kind;
}

fn bingx(r: &Value, vol: Option<f64>) -> Option<FundingRow> {
    let s = r["symbol"].as_str().filter(|s| s.ends_with("-USDT"))?;
    row("BingX", s, num(&r["lastFundingRate"])?, num(&r["fundingIntervalHours"])?, num(&r["markPrice"]), format!("https://bingx.com/en/perpetual/{s}")).with(|x| {
        x.index_price = num(&r["indexPrice"]).map(|p| p / x.units);
        x.volume_24h_usd = vol.map(r2);
        x.next_funding_time = r["nextFundingTime"].as_i64();
        x.asset_kind = Some(match s.get(..4) { Some("NCSK") => "stock", Some("NCCO") => "commodity", Some("NCSI") => "index", Some("NCFX") => "currency", _ => "crypto" });
    })
}

fn aevo_fact(r: &Value) -> Option<(String, Facts)> {
    let kind = match r["market_type"].as_str()? { "crypto" => "crypto", "equity" | "pre_ipo" => "stock", "etf" => "fund", "commodity" => "commodity", "fx" => "currency", _ => return None };
    Some((r["instrument_name"].as_str()?.into(), Facts { kind: Some(kind), ..Default::default() }))
}
fn aevo(r: &Value, mark: Option<f64>, f: Option<&Facts>) -> Option<FundingRow> {
    if r["product_type"] != "Perpetual" { return None; }
    let s = r["ticker_id"].as_str()?;
    row("Aevo", s, num(&r["funding_rate"])?, num(&r["funding_interval_minutes"])? / 60.0, mark, format!("https://app.aevo.xyz/perpetual/{}", s.trim_end_matches("-PERP").to_lowercase())).with(|x| {
        x.index_price = num(&r["index_price"]).map(|p| p / x.units);
        // Both sides are the same positions: one of them is the open interest.
        x.open_interest_usd = num(&r["long_open_interest_usd"]).map(r2);
        x.volume_24h_usd = num(&r["target_volume"]).map(r2);
        x.asset_kind = f.and_then(|f| f.kind);
    })
}

fn extended(r: &Value) -> Option<FundingRow> {
    if r["type"] != "PERPETUAL" || r["status"] != "ACTIVE" { return None; }
    let (s, m) = (r["name"].as_str()?, &r["marketStats"]);
    row("Extended", s, num(&m["fundingRate"])?, 1.0, num(&m["markPrice"]), format!("https://app.extended.exchange/perp/{s}")).with(|x| {
        x.index_price = num(&m["indexPrice"]).map(|p| p / x.units);
        x.open_interest_usd = num(&m["openInterest"]).map(r2);
        x.volume_24h_usd = num(&m["dailyVolume"]).map(r2);
        x.next_funding_time = m["nextFundingRate"].as_i64();
        let rwa = r["category"] == "RWA";
        if rwa { x.taker_fee_bps = 1.5; }
        x.asset_kind = match (rwa, r["subCategory"].as_str().unwrap_or("")) { (false, _) => Some("crypto"), (_, "Equity" | "Pre-market") => Some("stock"), (_, "ETF/Index") => Some("fund"), (_, "Commodity") => Some("commodity"), (_, "FX") => Some("currency"), _ => None };
    })
}

fn orderly_fact(r: &Value) -> Option<(String, Facts)> {
    Some((r["symbol"].as_str()?.into(), Facts { hours: num(&r["funding_period"]), margin: num(&r["base_mmr"]), ..Default::default() }))
}
fn orderly(r: &Value, f: Option<&Facts>) -> Option<FundingRow> {
    let (s, mark) = (r["symbol"].as_str()?, num(&r["mark_price"]));
    row("Orderly", s, num(&r["est_funding_rate"])?, f?.hours?, mark, "https://orderly.network/".into()).with(|x| {
        x.index_price = num(&r["index_price"]).map(|p| p / x.units);
        x.open_interest_usd = usd(num(&r["open_interest"]), mark);
        x.volume_24h_usd = num(&r["24h_amount"]).map(r2);
        x.next_funding_time = r["next_funding_time"].as_i64();
        x.maintenance_margin_pct = f.and_then(|f| f.margin).map(|m| m * 100.0);
    })
}

fn pacifica(r: &Value) -> Option<FundingRow> {
    let (s, mark) = (r["symbol"].as_str()?, num(&r["mark"]));
    row("Pacifica", s, num(&r["next_funding"])?, 1.0, mark, format!("https://app.pacifica.fi/trade/{s}")).with(|x| {
        x.index_price = num(&r["oracle"]).map(|p| p / x.units);
        x.open_interest_usd = usd(num(&r["open_interest"]), mark);
        x.volume_24h_usd = num(&r["volume_24h"]).map(r2);
    })
}

fn backpack_fact(r: &Value) -> Option<(String, Facts)> {
    if r["marketType"] != "PERP" { return None; }
    Some((r["symbol"].as_str()?.into(), Facts {
        hours: num(&r["fundingInterval"]).map(|m| m / 3.6e6), margin: num(&r["mmfFunction"]["base"]),
        kind: Some(match r["rwaMarketType"].as_str() { Some("STOCK") => "stock", Some("INDEX") => "index", Some(_) => return None, None => "crypto" }), ..Default::default()
    }))
}
fn backpack(r: &Value, oi: Option<f64>, vol: Option<f64>, f: Option<&Facts>) -> Option<FundingRow> {
    let (s, mark) = (r["symbol"].as_str()?, num(&r["markPrice"]));
    row("Backpack", s, num(&r["fundingRate"])?, f?.hours?, mark, format!("https://backpack.exchange/trade/{s}")).with(|x| {
        x.index_price = num(&r["indexPrice"]).map(|p| p / x.units);
        x.open_interest_usd = usd(oi, mark);
        x.volume_24h_usd = vol.map(r2);
        x.next_funding_time = r["nextFundingTimestamp"].as_i64();
        x.maintenance_margin_pct = f.and_then(|f| f.margin).map(|m| m * 100.0);
        x.asset_kind = f.and_then(|f| f.kind);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real answers of 2026-12-27, a few rows of each, saved once.
    fn real(k: &str) -> Value {
        static F: LazyLock<Value> = LazyLock::new(|| serde_json::from_str(include_str!("fixtures.json")).unwrap());
        assert!(!F[k].is_null(), "no saved answer {k}");
        F[k].clone()
    }
    fn near(a: f64, b: f64) { assert!((a - b).abs() < 1e-6 * b.abs().max(1.0), "{a} is not {b}"); }

    #[test]
    fn one_coin_under_many_names() {
        for (raw, sym, many) in [
            ("BTCUSDT", "BTC", 1.0), ("PF_XBTUSD", "BTC", 1.0), ("XBTUSDTM", "BTC", 1.0), ("ETH-USD-PERP", "ETH", 1.0), ("BTC/USD [WBTC.b-USDC]", "BTC", 1.0),
            ("1000PEPEUSDT", "PEPE", 1e3), ("kPEPE", "PEPE", 1e3), ("SHIB1000USDT", "SHIB", 1e3), ("10000SATSUSDTM", "SATS", 1e4), ("1000000MOG_USDT", "MOG", 1e6), ("1MBABYDOGEUSDT", "BABYDOGE", 1e6),
            ("PERP_1000BONK_USDC", "BONK", 1e3), ("kSHIB_USDC_PERP", "SHIB", 1e3), ("NVDA.US_USDC_PERP", "NVDA", 1.0), ("NCSKNVDA2USD-USDT", "NVDA", 1.0), ("TSLA_24_5-USD", "TSLA", 1.0), ("SQQQUSD1", "SQQQ", 1.0), ("MUSTOCK_USDT", "MU", 1.0), ("NVIDIA_USDT", "NVDA", 1.0), ("STOCK_USDT", "STOCK", 1.0),
            ("1INCHUSDT", "1INCH", 1.0), ("KAVAUSDT", "KAVA", 1.0), ("USDC_USDT", "USDC", 1.0), ("BTC", "BTC", 1.0), ("PERP", "PERP", 1.0), ("EGL1USD", "EGL1", 1.0), ("ZHIPUHKD_USDT", "ZHIPUHKD", 1.0), ("", "", 1.0), ("1000", "1000", 1.0),
        ] {
            assert_eq!(coin(raw), (sym.to_string(), many), "{raw}");
        }
        // The price of one coin, not of a thousand.
        near(row("Bybit", "1000PEPEUSDT", 0.0001, 8.0, Some(0.004), String::new()).unwrap().mark_price.unwrap(), 0.000004);
    }

    #[test]
    fn the_yearly_rate_uses_the_real_interval() {
        let r = row("Hyperliquid", "BTC", 0.0001, 1.0, Some(1e5), String::new()).unwrap();
        assert_eq!((r.rate_8h_pct, r.apr_pct), (0.08, 87.6));
        // The same payment every 4 hours is worth twice the one every 8 hours.
        assert_eq!(row("Bybit", "XUSDT", 0.0001, 4.0, None, String::new()).unwrap().apr_pct, 21.9);
        assert_eq!(row("Bybit", "XUSDT", 0.0001, 8.0, None, String::new()).unwrap().apr_pct, 10.95);
        assert!(row("Bybit", "XUSDT", f64::NAN, 8.0, None, String::new()).is_none() && row("Bybit", "XUSDT", 0.1, 0.0, None, String::new()).is_none() && row("Nowhere", "X", 0.1, 8.0, None, String::new()).is_none());
    }

    #[test]
    fn reads_the_real_answers() {
        let find = |l: Vec<FundingRow>, s: &str| l.into_iter().find(|r| r.symbol == s).unwrap_or_else(|| panic!("no {s}"));
        let init = |l| find(l, "INIT");
        let f = real("kucoin");
        let k = init(rows(&f).iter().filter_map(kucoin).collect());
        assert_eq!((k.interval_hours, k.taker_fee_bps), (4.0, 6.0), "KuCoin pays INIT every 4 hours, the old code said 8");
        assert!(k.next_funding_time.is_some_and(|t| t > 1_700_000_000_000));
        let (t, h) = (real("bitget"), real("bitget_fr"));
        let b = init(rows(&t).iter().filter_map(|r| bitget(r, rows(&h).iter().find(|x| x["symbol"] == r["symbol"]))).collect());
        assert_eq!(b.interval_hours, 4.0);
        assert!(bitget(&t[0], None).is_none(), "without its interval a rate says nothing");
        assert_eq!(init(binance_like("Aster", &real("aster"), &real("aster_info"), &Value::Null)).interval_hours, 4.0);
        assert_eq!(init(bybit(&json!({ "result": { "list": real("bybit") } }))).venue, "Bybit");
        let g = real("gate");
        let g: Vec<_> = rows(&g).iter().filter_map(|r| gate(r, Some(5.0))).collect();
        assert_eq!(find(g.clone(), "SQQQ").asset_kind, Some("stock"));
        assert_eq!((init(g.clone()).interval_hours, init(g).asset_kind), (4.0, Some("crypto")));
        let book: HashMap<i64, Value> = rows(&real("lighter_ob")).iter().map(|r| (r["market_id"].as_i64().unwrap(), r.clone())).collect();
        let l = find(lighter(&json!({ "funding_rates": real("lighter") }), &book), "ETH");
        assert_eq!((l.interval_hours, l.history_id.as_deref()), (1.0, Some("0")));
        near(l.apr_pct, 10.51); // 0.0096% for eight hours, three times a day, 365 days
        assert!(l.mark_price.is_some_and(|m| m > 1000.0));
        let x = find(real("mexc_t").as_array().unwrap().iter().filter_map(|r| mexc(r, Some((8.0, None)), real("mexc_d").as_array().unwrap().iter().filter_map(mexc_fact).collect::<HashMap<_, _>>().get(r["symbol"].as_str()?))).collect(), "SPX500");
        assert_eq!(x.asset_kind, Some("index"));
        for (n, l) in [
            ("Hyperliquid", hyperliquid(&real("hl"))), ("dYdX", dydx(&json!({ "markets": real("dydx") }))), ("BingX", rows(&real("bingx")).iter().filter_map(|r| bingx(r, None)).collect()),
            ("Extended", rows(&real("extended")).iter().filter_map(extended).collect()), ("Pacifica", rows(&real("pacifica")).iter().filter_map(pacifica).collect()),
            ("Deribit", deribit("BTC", &json!({ "result": real("deribit") }))), ("Paradex", rows(&real("paradex")).iter().filter_map(paradex).collect()),
            ("Orderly", { let f: HashMap<_, _> = rows(&real("orderly_i")).iter().filter_map(orderly_fact).collect(); rows(&real("orderly_f")).iter().filter_map(|r| orderly(r, f.get(r["symbol"].as_str()?))).collect() }),
            ("Backpack", { let f: HashMap<_, _> = rows(&real("backpack_m")).iter().filter_map(backpack_fact).collect(); rows(&real("backpack")).iter().filter_map(|r| backpack(r, None, None, f.get(r["symbol"].as_str()?))).collect() }),
            ("Aevo", rows(&real("aevo_s")).iter().filter_map(|r| aevo(r, Some(5.0), None)).collect()),
        ] {
            assert!(!l.is_empty(), "{n} gave no row");
            for r in &l { assert!(r.venue == n && r.mark_price.is_some() && r.interval_hours >= 1.0 && r.apr_pct.abs() < 5000.0, "{r:?}"); }
        }
    }

    /// The side with more money on it pays, and what it pays the other side gets.
    #[test]
    fn gmx_rates_are_yearly() {
        let v = json!({ "markets": real("gmx") });
        let b = gmx(&v).into_iter().find(|r| r.symbol == "BTC").unwrap();
        near(b.apr_pct, 12.18);
        assert_eq!((b.long_cost_apr_pct, b.short_cost_apr_pct), (Some(12.18), Some(-3.7)));
        assert_eq!(gmx(&v).iter().filter(|r| r.symbol == "BTC").count(), 1);
    }

    #[test]
    fn a_country_refusal_is_told_apart() {
        assert_eq!(refusal(451, ""), Fail::Country(451));
        assert_eq!(refusal(403, "The Amazon CloudFront distribution is configured to block access from your country."), Fail::Country(403));
        assert_eq!(refusal(403, "bad signature"), Fail::Status(403));
        assert_eq!(refusal(500, "your country"), Fail::Status(500));
        assert!(refusal(451, "").to_string().contains("country our server is in"));
    }

    #[test]
    fn exchanges_are_found_by_name() {
        assert_eq!(find("kraken").map(|v| v.name), Some("Kraken Futures"));
        assert_eq!(find("GATE").map(|v| v.name), Some("Gate"));
        assert!(find("b").is_none() && find("").is_none() && find("drift").is_none());
    }
}
