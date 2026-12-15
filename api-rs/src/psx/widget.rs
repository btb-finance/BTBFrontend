//! Small, keyless reads for phone widgets (Claude Home Screen widgets and any other): a widget refreshes every 15 to 60
//! minutes and may show data without asking a model, so each answer is a few hundred bytes, flat, and labelled.
//! Also the ex-date price moves behind "buy before the ex-date, sell after" (dividend capture).

use axum::{
    Router,
    extract::{Path, Query},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde_json::{Value, json};
use std::collections::HashMap;

use super::{api_market, api_stocks, calendar, store};

type Q = Query<HashMap<String, String>>;

fn f(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(|x| x.as_f64())
}
fn st<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(|x| x.as_str())
}
fn r2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}
fn unwrap(v: Value) -> Value {
    match v.get("data") {
        Some(d) if v.get("status").is_some() || v.get("metadata").is_some() => d.clone(),
        _ => v,
    }
}
fn reply(r: Result<Value, (u16, Value)>, ttl: u32) -> Response {
    let (status, body) = match r {
        Ok(v) => (StatusCode::OK, v),
        Err((s, b)) => (StatusCode::from_u16(s).unwrap_or(StatusCode::BAD_REQUEST), b),
    };
    let cc = format!("public, max-age={ttl}, stale-while-revalidate={}", ttl * 4);
    (status, [(header::CONTENT_TYPE, "application/json".to_string()), (header::CACHE_CONTROL, cc), (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*".to_string())], body.to_string()).into_response()
}

fn market_state() -> (String, bool) {
    let s = calendar::status();
    (st(&s, "state").unwrap_or("closed").to_string(), s.get("is_open").and_then(|x| x.as_bool()).unwrap_or(false))
}

/// `GET /v1/widget/market`: the market in one glance. Indices with their change, the mood (share of moving companies that
/// rose), rose and fell counts, the top gainer, loser and most traded share.
pub fn market() -> Result<Value, (u16, Value)> {
    let b = unwrap(api_stocks::market_board(Some(1.0))?);
    let (state, open) = market_state();
    let idx: Vec<Value> = b
        .get("indices")
        .and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .filter(|i| matches!(st(i, "index_id"), Some("KSE100" | "KSE30" | "KMI30" | "ALLSHR" | "PSXDIV20")))
                .map(|i| json!({"id": st(i, "index_id"), "value": f(i, "value").map(r2), "change_pct": f(i, "change_pct").map(r2)}))
                .collect()
        })
        .unwrap_or_default();
    let br = b.get("breadth").cloned().unwrap_or(Value::Null);
    let mood = b.pointer("/explain/mood").cloned().unwrap_or(Value::Null);
    let first = |k: &str| {
        b.pointer(&format!("/movers/{k}/0")).map(|m| json!({"symbol": st(m, "symbol"), "name": st(m, "name"), "price": f(m, "price"), "change_pct": f(m, "change_pct").map(r2)}))
    };
    Ok(json!({
        "market": state,
        "is_open": open,
        "session": b.pointer("/session/date_short").cloned().unwrap_or(Value::Null),
        "indices": idx,
        "mood": {"score": mood.get("score").cloned().unwrap_or(Value::Null), "label": mood.get("label").cloned().unwrap_or(Value::Null), "means": "Share of companies that moved today that rose: 0 all fell, 100 all rose."},
        "rose": br.get("advancing").cloned().unwrap_or(Value::Null),
        "fell": br.get("declining").cloned().unwrap_or(Value::Null),
        "unchanged": br.get("unchanged").cloned().unwrap_or(Value::Null),
        "top_gainer": first("gainers"),
        "top_loser": first("losers"),
        "most_traded": first("by_value"),
        "delayed": true,
        "page": "https://psxlens.com/",
    }))
}

/// `GET /v1/widget/watchlist?symbols=MEBL,UBL`: price and today's change for up to 12 shares.
pub fn watchlist(symbols: &str) -> Result<Value, (u16, Value)> {
    let syms: Vec<String> = symbols.split(',').map(|s| s.trim().to_uppercase()).filter(|s| !s.is_empty() && s.len() <= 16 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')).take(12).collect();
    if syms.is_empty() {
        return Err((400, json!({"error": "INVALID_REQUEST", "message": "give symbols, for example symbols=MEBL,UBL,OGDC"})));
    }
    let (state, open) = market_state();
    let rows: Vec<Value> = syms
        .iter()
        .map(|s| match store::get("quotes", s) {
            Some(q) => {
                let name = store::get("companies", s).and_then(|c| c.get("name").cloned()).unwrap_or(Value::Null);
                let pct = f(&q, "change_pct").map(|c| r2(c * 100.0));
                json!({"symbol": s, "name": name, "price": f(&q, "price"), "change_pct": pct, "as_of": st(&q, "timestamp"), "page": format!("https://psxlens.com/stocks/{s}")})
            }
            None => json!({"symbol": s, "error": "no price for this symbol"}),
        })
        .collect();
    Ok(json!({"market": state, "is_open": open, "delayed": true, "shares": rows}))
}

/// `GET /v1/widget/dividends?days=30`: payouts still open to a buyer, by last day to buy, at most 8.
pub fn dividends(days: Option<f64>) -> Result<Value, (u16, Value)> {
    let c = unwrap(api_market::upcoming_dividends(Some(days.unwrap_or(30.0).clamp(1.0, 120.0)), Some(8.0), Some(0.0), None)?);
    let rows: Vec<Value> = c
        .get("open")
        .or_else(|| c.get("data"))
        .and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .take(8)
                .map(|d| {
                    json!({
                        "symbol": st(d, "symbol"), "name": st(d, "name"),
                        "last_day_to_buy": d.get("last_buy_date").or_else(|| d.get("last_day_to_buy")).cloned().unwrap_or(Value::Null),
                        "ex_date": st(d, "ex_date"), "dividend_per_share": f(d, "dps"), "yield_pct": f(d, "payout_yield_pct").or_else(|| f(d, "yield_pct")),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(json!({
        "as_of": calendar::today(),
        "open": rows,
        "records_through": c.get("records_through").cloned().unwrap_or(Value::Null),
        "note": if rows.is_empty() { "No announced payout is open to a new buyer right now." } else { "Buy by the end of the last day to buy to get the dividend." },
        "page": "https://psxlens.com/dividends",
    }))
}

/// `GET /v1/ex-moves/{symbol}`: what the price did around each past ex-date. People buy before the ex-date and
/// sell after, to "catch" the dividend; the price usually falls by about the dividend on the ex-date, so this shows, for
/// each payout, the close on the last day to buy, the close on the ex-date, the drop against the dividend, and what buying
/// at that close and selling at the ex-date close would have left after 15% tax (filer), before broker fees.
pub fn ex_moves(symbol: &str) -> Result<Value, (u16, Value)> {
    let sym = symbol.trim().to_uppercase();
    if sym.is_empty() {
        return Err((400, json!({"error": "INVALID_REQUEST", "message": "symbol is required"})));
    }
    let bars: Vec<(String, f64)> = store::prefix("daily_prices", &format!("{sym}|"))
        .iter()
        .filter_map(|b| Some((st(b, "trade_date")?.to_string(), f(b, "close")?)))
        .filter(|(_, c)| *c > 0.0)
        .collect();
    let mut divs: Vec<(String, f64)> = store::prefix("dividends", &format!("{sym}|"))
        .iter()
        .filter(|d| st(d, "type").is_none_or(|t| t.contains("cash")))
        .filter_map(|d| Some((st(d, "ex_date")?.to_string(), f(d, "dps").filter(|x| *x > 0.0)?)))
        .collect();
    divs.sort_by(|a, b| a.0.cmp(&b.0));
    divs.dedup_by(|a, b| a.0 == b.0 && {
        b.1 += a.1;
        true
    });
    let mut events = Vec::new();
    for (ex, dps) in divs.iter().rev() {
        let Some(before) = bars.iter().rev().find(|(d, _)| d.as_str() < ex.as_str()) else { continue };
        let Some(pos) = bars.iter().position(|(d, _)| d.as_str() >= ex.as_str()) else { continue };
        let on = &bars[pos];
        if calendar::add_days(&before.0, 10).as_str() < ex.as_str() || calendar::add_days(ex, 10).as_str() < on.0.as_str() {
            continue; // a gap in our price history around this date
        }
        let after5 = bars.get(pos + 5);
        let drop = before.1 - on.1;
        let net = on.1 - before.1 + dps * 0.85;
        events.push(json!({
            "ex_date": ex, "dividend_per_share": r2(*dps),
            "last_day_to_buy": before.0, "close_last_day": before.1,
            "ex_date_close": on.1, "drop": r2(drop), "drop_pct": r2(drop / before.1 * 100.0),
            "drop_vs_dividend_pct": r2(drop / dps * 100.0),
            "capture_result_per_share": r2(net), "capture_result_pct": r2(net / before.1 * 100.0),
            "close_5_days_later": after5.map(|b| b.1), "back_to_pre_ex_price_in_5_days": after5.map(|b| b.1 >= before.1),
        }));
    }
    let n = events.len();
    let avg = |k: &str| if n == 0 { Value::Null } else { json!(r2(events.iter().filter_map(|e| f(e, k)).sum::<f64>() / n as f64)) };
    let wins = events.iter().filter(|e| f(e, "capture_result_per_share").is_some_and(|x| x > 0.0)).count();
    Ok(json!({
        "symbol": sym,
        "events": events,
        "summary": {
            "payouts_checked": n,
            "average_drop_vs_dividend_pct": avg("drop_vs_dividend_pct"),
            "average_capture_result_pct": avg("capture_result_pct"),
            "times_capture_made_money": wins,
        },
        "how_to_read": "drop_vs_dividend_pct near 100 means the price fell by about the dividend on the ex-date, so buying just before and selling just after gains little; capture_result is after 15% filer tax and before broker fees, which take more. Past moves are not a promise.",
        "page": format!("https://psxlens.com/stocks/{sym}/dividends"),
    }))
}

/// `GET /v1/dividends/top-by-sector?per_sector=5&sectors=8`: the highest trailing dividend yields, grouped by the sector
/// PSX lists each company under. Small rows, so an assistant can format them without inventing anything.
pub fn top_by_sector(per_sector: Option<f64>, sectors: Option<f64>, sector: Option<&str>) -> Result<Value, (u16, Value)> {
    let per = per_sector.unwrap_or(5.0).clamp(1.0, 10.0) as usize;
    let max_sectors = sectors.unwrap_or(8.0).clamp(1.0, 40.0) as usize;
    let args = api_stocks::ScreenArgs {
        dividend_yield_min: Some(0.01),
        sort: Some("yield".into()),
        limit: Some(500.0),
        sectors: sector.filter(|s| !s.trim().is_empty()).map(|s| vec![s.trim().to_string()]),
        ..Default::default()
    };
    let r = unwrap(api_stocks::screener(&args)?);
    let rows = r.get("matches").and_then(|x| x.as_array()).cloned().unwrap_or_default();
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<Value>> = HashMap::new();
    for m in &rows {
        let Some(sec) = st(m, "sector").filter(|x| !x.is_empty()) else { continue };
        let Some(y) = f(m, "dividend_yield") else { continue };
        let g = groups.entry(sec.to_string()).or_default();
        if g.is_empty() {
            order.push(sec.to_string());
        }
        if g.len() < per && !g.iter().any(|x| st(x, "symbol") == st(m, "symbol")) {
            let unusual = y > 20.0 || m.get("flags").and_then(|x| x.as_array()).is_some_and(|a| a.iter().any(|f| f.as_str().is_some_and(|f| f.starts_with("yield_over"))));
            g.push(json!({
                "symbol": st(m, "symbol"), "name": st(m, "name"),
                "yield_pct": r2(y), "dividend_per_share_12m": f(m, "trailing_12m_dps").map(r2), "price": f(m, "price"),
                "check": if unusual { Value::String("yield may include a one-off payout".into()) } else { Value::Null },
            }));
        }
    }
    // Sectors in order of their best yield, as the screener sorted them.
    let out: Vec<Value> = order.iter().take(max_sectors).map(|s| json!({"sector": s, "companies": groups.remove(s).unwrap_or_default()})).collect();
    Ok(json!({
        "as_of": calendar::today(),
        "sectors": out,
        "payers_found": rows.len(),
        "money": "Pakistani rupees (Rs). Yield is the last 12 months of cash dividends divided by today's delayed price.",
        "page": "https://psxlens.com/screener?w=high",
    }))
}

pub fn routes() -> Router<crate::App> {
    Router::new()
        .route("/v1/widget/market", get(|| async { reply(market(), 60) }))
        .route("/v1/widget/watchlist", get(|Query(q): Q| async move { reply(watchlist(q.get("symbols").map(String::as_str).unwrap_or("")), 60) }))
        .route("/v1/widget/dividends", get(|Query(q): Q| async move { reply(dividends(q.get("days").and_then(|d| d.parse().ok())), 300) }))
        .route("/v1/dividends/top-by-sector", get(|Query(q): Q| async move { reply(top_by_sector(q.get("per_sector").and_then(|v| v.parse().ok()), q.get("sectors").and_then(|v| v.parse().ok()), q.get("sector").map(String::as_str)), 300) }))
        .route("/v1/ex-moves/{symbol}", get(|Path(s): Path<String>| async move { reply(ex_moves(&s), 600) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ex_moves_compare_the_drop_with_the_dividend() {
        let bars = [("2026-05-08", 100.0), ("2026-05-11", 101.0), ("2026-05-12", 96.5), ("2026-05-13", 97.0), ("2026-05-14", 97.5), ("2026-05-15", 98.0), ("2026-05-18", 99.0), ("2026-05-19", 101.5)];
        store::put("daily_prices", bars.iter().map(|(d, c)| json!({"symbol": "ZZEX", "trade_date": d, "close": c, "source": "psx"})).collect()).await;
        store::put("dividends", vec![json!({"symbol": "ZZEX", "fiscal_year": "2026", "period": "interim", "type": "ordinary_cash", "dps": 5.0, "percent": 50, "ex_date": "2026-05-12", "announced_date": "2026-04-30", "raw": "50%(i) (D)"})]).await;
        let r = ex_moves("zzex").unwrap();
        let e = &r["events"][0];
        assert_eq!(e["last_day_to_buy"], "2026-05-11");
        assert_eq!(e["close_last_day"], 101.0);
        assert_eq!(e["ex_date_close"], 96.5);
        assert_eq!(e["drop"], 4.5);
        assert_eq!(e["drop_vs_dividend_pct"], 90.0);
        // bought at 101, sold at 96.5, kept 5 x 0.85 = 4.25: -0.25 a share
        assert_eq!(e["capture_result_per_share"], -0.25);
        assert_eq!(e["back_to_pre_ex_price_in_5_days"], true);
        assert_eq!(r["summary"]["times_capture_made_money"], 0);
    }

    #[test]
    fn watchlist_needs_symbols() {
        assert!(watchlist(" , ").is_err());
    }
}
