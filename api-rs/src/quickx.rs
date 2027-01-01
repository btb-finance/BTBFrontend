//! QuickX, QuickSwap's order book for spot trading on Base. The book is KalqiX's (docs.kalqix.com): QuickSwap's own app
//! reads its markets from the same public API, and so do we. Only reads that need no login: the markets, each one's book
//! and its last price. Money in it is under KalqiX's bridge contract on Base, so BTB does not build trades here.

use crate::tools::{Ctx, ToolError};
use serde_json::{json, Map, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const API: &str = "https://api.kalqix.com/v1";
/// Markets read at most, and how long one answer is kept: the only thing kept in memory, a few kilobytes.
const MOST: usize = 40;
const KEEP: Duration = Duration::from_secs(15);
static LAST: Mutex<Option<(Instant, Value)>> = Mutex::new(None);

fn num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.trim().parse().ok()).filter(|x: &f64| x.is_finite() && *x >= 0.0)
}

/// Price and size of each order, best first. None when the answer is not a book.
fn side(book: &Value, k: &str, down: bool) -> Option<Vec<(f64, f64)>> {
    let mut l: Vec<(f64, f64)> = book[k].as_array()?.iter().filter_map(|o| Some((num(&o["price_formatted"])?, num(&o["quantity_formatted"])?))).filter(|o| o.0 > 0.0 && o.1 > 0.0).collect();
    l.sort_by(|a, b| if down { b.0.total_cmp(&a.0) } else { a.0.total_cmp(&b.0) });
    Some(l)
}

/// One market with what its book says now. What could not be read is null, never zero.
fn row(m: &Value, book: Option<&Value>, last: Option<&Value>, address: Option<&str>) -> Option<Value> {
    let ticker = m["ticker"].as_str()?;
    let (buy, sell) = (book.and_then(|b| side(b, "BUY", true)), book.and_then(|b| side(b, "SELL", false)));
    let best = |l: &Option<Vec<(f64, f64)>>| l.as_ref().and_then(|l| l.first()).map(|o| o.0);
    let (bid, ask) = (best(&buy), best(&sell));
    let mid = bid.zip(ask).filter(|(b, a)| a >= b).map(|(b, a)| (a + b) / 2.0);
    // The book as the API gives it is only its best orders, so this can be less than all there is within 1%.
    let near = |l: &Option<Vec<(f64, f64)>>| mid.zip(l.as_ref()).map(|(m, l)| (l.iter().filter(|o| (o.0 / m - 1.0).abs() <= 0.01).map(|o| o.0 * o.1).sum::<f64>() * 100.0).round() / 100.0);
    Some(json!({
        "market": ticker, "base": m["base_asset"], "quote": m["quote_asset"], "baseAddress": address, "status": m["status"],
        "bid": bid, "ask": ask, "spreadPct": mid.map(|x| ((ask.unwrap_or(x) - bid.unwrap_or(x)) / x * 1e6).round() / 1e4),
        "lastPrice": last.and_then(|p| num(&p["price_formatted"])),
        "bidsWithin1Pct": near(&buy), "asksWithin1Pct": near(&sell),
        "makerFeePct": num(&m["maker_fee"]), "takerFeePct": num(&m["taker_fee"]),
        "smallestTrade": num(&m["min_trade_size_formatted"]), "biggestTrade": num(&m["max_trade_size_formatted"]),
    }))
}

async fn get(http: &reqwest::Client, path: &str) -> Option<Value> {
    http.get(format!("{API}/{path}")).timeout(Duration::from_secs(8)).send().await.ok()?.error_for_status().ok()?.json().await.ok()
}

pub async fn order_book_markets(_: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    if let Some((at, v)) = LAST.lock().unwrap().as_ref()
        && at.elapsed() < KEEP
    {
        return Ok(v.clone());
    }
    let (markets, assets) = futures::join!(get(ctx.http, "markets"), get(ctx.http, "assets"));
    let list = markets.as_ref().and_then(|m| m["data"].as_array()).ok_or_else(|| ToolError("QuickX could not be read right now. Try again in a moment.".into()))?;
    let assets = assets.unwrap_or_default();
    // Only a ticker made of plain letters and digits goes into an address.
    let names: Vec<(&Value, String)> = list.iter().filter_map(|m| Some((m, m["ticker"].as_str()?.replace('/', "_")))).filter(|(_, n)| n.len() <= 40 && n.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))).take(MOST).collect();
    let rows = futures::future::join_all(names.iter().map(|(m, n)| {
        let address = assets["data"].as_array().into_iter().flatten().find(|a| a["symbol"] == m["base_asset"]).and_then(|a| a["contracts"].as_array()?.iter().find(|c| c["chain_id"] == 8453)?["address"].as_str());
        async move {
            let (book, last) = (format!("markets/{n}/order-book"), format!("markets/{n}/price"));
            let (book, last) = futures::join!(get(ctx.http, &book), get(ctx.http, &last));
            row(m, book.as_ref(), last.as_ref(), address)
        }
    })).await;
    let rows: Vec<Value> = rows.into_iter().flatten().collect();
    let not_read: Vec<&Value> = rows.iter().filter(|r| r["bid"].is_null() && r["ask"].is_null()).map(|r| &r["market"]).collect();
    let v = json!({
        "venue": "QuickX", "by": "QuickSwap, on KalqiX's order book", "chain": "Base", "chainId": 8453, "kind": "spot", "count": rows.len(), "booksNotRead": not_read, "markets": rows,
        "link": "https://dapp.quickswap.exchange/quickx", "source": "KalqiX public API",
        "notes": [
            "Prices, and the amounts within 1% of the middle price, are in the quote token. Only the best orders of each book are published, so more can stand behind them.",
            "Volume is not published without a login, so it is not known. A null is not known, not zero.",
            "Trading needs a deposit into KalqiX's bridge contract on Base, on QuickSwap's own page. BTB does not build it.",
            "Not financial advice.",
        ],
    });
    *LAST.lock().unwrap() = Some((Instant::now(), v.clone()));
    Ok(v)
}

pub fn definitions(read: &Value) -> Vec<Value> {
    vec![json!({
        "name": "order_book_markets",
        "title": "Spot order book markets on Base (QuickX)",
        "description": "Every spot market of QuickX, QuickSwap's order book on Base: best bid and ask, spread, last price, the money within 1% of the price on each side, fees and trade sizes. Read only.",
        "inputSchema": { "type": "object", "properties": {} },
        "annotations": read
    })]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ETH market on 2026-12-31, its book cut to a few orders.
    fn market() -> Value {
        json!({ "ticker": "ETH/USDC", "base_asset": "ETH", "quote_asset": "USDC", "maker_fee": "0.03", "taker_fee": "0.07", "status": "ACTIVE", "min_trade_size_formatted": "10", "max_trade_size_formatted": "3000" })
    }

    #[test]
    fn a_book_becomes_a_row() {
        let o = |p: &str, q: &str| json!({ "price_formatted": p, "quantity_formatted": q });
        // Out of order, and one bid more than 1% away.
        let book = json!({ "BUY": [o("1634.400000", "2"), o("1634.580000", "1"), o("1500.000000", "9")], "SELL": [o("1636.000000", "1"), o("1635.420000", "1")] });
        let r = row(&market(), Some(&book), Some(&json!({ "price_formatted": "1635" })), Some("0x1")).unwrap();
        assert_eq!((r["bid"].as_f64(), r["ask"].as_f64(), r["lastPrice"].as_f64()), (Some(1634.58), Some(1635.42), Some(1635.0)));
        assert_eq!((r["bidsWithin1Pct"].as_f64(), r["asksWithin1Pct"].as_f64()), (Some(4903.38), Some(3271.42)));
        assert_eq!((r["spreadPct"].as_f64(), r["takerFeePct"].as_f64()), (Some(0.0514), Some(0.07)));
    }

    #[test]
    fn what_is_not_read_is_null() {
        let r = row(&market(), None, None, None).unwrap();
        assert!(["bid", "ask", "spreadPct", "lastPrice", "bidsWithin1Pct", "asksWithin1Pct", "baseAddress"].iter().all(|k| r[*k].is_null()));
        // An empty side is a real book with nothing on it; the other side alone gives no middle price.
        let r = row(&market(), Some(&json!({ "BUY": [], "SELL": [{ "price_formatted": "5", "quantity_formatted": "x" }, { "price_formatted": "6", "quantity_formatted": "1" }] })), None, None).unwrap();
        assert!(r["bid"].is_null() && r["ask"] == 6.0 && r["spreadPct"].is_null() && r["asksWithin1Pct"].is_null());
        assert!(row(&json!({ "error": {}, "status": 401 }), None, None, None).is_none());
    }
}
