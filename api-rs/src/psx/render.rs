//! Response rendering: error codes and bodies, data freshness, quote JSON, corporate-action state, screener presets, name aliases, support details.
//! Ported from PSX Lens convex/lib/render.ts, presets.ts, aliases.ts and support.ts.

use std::sync::Arc;

use serde::Serialize;
use serde_json::{Value, json};

use super::calendar;
use super::metrics::{self, num, text};

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
#[allow(dead_code)] // the whole public list of error codes, also those no route answers with yet
pub enum ApiErrorCode {
    DataNotFound,
    DataStale,
    DataUnverified,
    SourceUnavailable,
    InvalidSymbol,
    InvalidRequest,
    MarketClosed,
    RateLimited,
    Unauthorized,
    Forbidden,
    Internal,
}

impl ApiErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DataNotFound => "DATA_NOT_FOUND",
            Self::DataStale => "DATA_STALE",
            Self::DataUnverified => "DATA_UNVERIFIED",
            Self::SourceUnavailable => "SOURCE_UNAVAILABLE",
            Self::InvalidSymbol => "INVALID_SYMBOL",
            Self::InvalidRequest => "INVALID_REQUEST",
            Self::MarketClosed => "MARKET_CLOSED",
            Self::RateLimited => "RATE_LIMITED",
            Self::Unauthorized => "UNAUTHORIZED",
            Self::Forbidden => "FORBIDDEN",
            Self::Internal => "INTERNAL",
        }
    }
}

pub fn status_for_code(code: ApiErrorCode) -> u16 {
    match code {
        ApiErrorCode::DataNotFound => 404,
        ApiErrorCode::DataStale | ApiErrorCode::DataUnverified | ApiErrorCode::MarketClosed => 409,
        ApiErrorCode::SourceUnavailable => 502,
        ApiErrorCode::InvalidSymbol | ApiErrorCode::InvalidRequest => 400,
        ApiErrorCode::RateLimited => 429,
        ApiErrorCode::Unauthorized => 401,
        ApiErrorCode::Forbidden => 403,
        ApiErrorCode::Internal => 500,
    }
}

pub fn error_body(code: ApiErrorCode, message: &str, symbol: Option<&str>) -> Value {
    match symbol {
        None => json!({"error": code.as_str(), "message": message}),
        Some(s) => json!({"error": code.as_str(), "message": message, "symbol": s}),
    }
}

// ---------------------------------------------------------------------------
// Freshness
// ---------------------------------------------------------------------------

const FRESH_SECS: f64 = 90.0;
const STALE_SECS: f64 = 900.0;
const DELAYED_STALE_SECS: f64 = 80.0 * 3600.0;

/// Milliseconds since the epoch for an ISO string, like JS `Date.parse` (offset-less times are read as UTC).
pub fn parse_ms(iso: &str) -> Option<i64> {
    use chrono::{DateTime, NaiveDate, NaiveDateTime};
    if let Ok(d) = DateTime::parse_from_rfc3339(iso) {
        return Some(d.timestamp_millis());
    }
    for f in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M"] {
        if let Ok(n) = NaiveDateTime::parse_from_str(iso, f) {
            return Some(n.and_utc().timestamp_millis());
        }
    }
    NaiveDate::parse_from_str(iso, "%Y-%m-%d").ok().and_then(|d| d.and_hms_opt(0, 0, 0)).map(|n| n.and_utc().timestamp_millis())
}

/// Freshness class (fresh 90s / stale 900s; delayed sources go stale after a missed sweep across a weekend).
pub fn classify_data_status(retrieved_at_iso: &str, now_ms: i64, delayed_source: bool) -> &'static str {
    let Some(t) = parse_ms(retrieved_at_iso) else { return "unverified" };
    let age = ((now_ms - t) as f64 / 1000.0).max(0.0);
    if age >= if delayed_source { DELAYED_STALE_SECS } else { STALE_SECS } {
        return "stale";
    }
    if delayed_source {
        return "delayed";
    }
    if age <= FRESH_SECS { "fresh" } else { "delayed" }
}

/// RFC 3339 in PKT with milliseconds; the input unchanged when it does not parse.
fn to_iso_pkt(iso: Option<&str>) -> Option<String> {
    let iso = iso.filter(|s| !s.is_empty())?;
    let Some(ms) = parse_ms(iso) else { return Some(iso.to_string()) };
    let off = chrono::FixedOffset::east_opt(5 * 3600)?;
    let dt = chrono::DateTime::from_timestamp_millis(ms)?.with_timezone(&off);
    Some(dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, false))
}

// ---------------------------------------------------------------------------
// Quote
// ---------------------------------------------------------------------------

fn field(v: &Value, k: &str) -> Value {
    v.get(k).cloned().unwrap_or(Value::Null)
}

/// The API's quote object from a stored quote doc; field names and layout are load-bearing.
pub fn quote_json(q: &Value) -> Value {
    quote_json_on(q, &calendar::today())
}

/// `quote_json` as of `today` (YYYY-MM-DD), which decides whether the share still trades.
fn quote_json_on(q: &Value, today: &str) -> Value {
    let change_pct = num(q, "change_pct").map(|c| if c.abs() <= 1.0 { metrics::js_round(c * 10000.0) / 100.0 } else { c });
    let trading = metrics::trading_status(text(q, "timestamp"), today);
    let not_trading = trading.trading_status == "not_trading";
    let ca = match q.get("corporate_action") {
        Some(v) if !v.is_null() => v.clone(),
        _ => json!({"cash_dividend": null, "data_available": false, "ex_date": null, "ex_dividend": null, "status": "unknown"}),
    };
    let ts = text(q, "timestamp");
    let retrieved = text(q, "retrieved_at");
    let as_of = to_iso_pkt(retrieved);
    json!({
        "symbol": field(q, "symbol"),
        "price": field(q, "price"),
        "previous_close": field(q, "ldcp"),
        "open": field(q, "open"),
        "high": field(q, "high"),
        "low": field(q, "low"),
        "ldcp": field(q, "ldcp"),
        // Not trading: the page's change is from its last session, years ago for some.
        "change": if not_trading { Value::Null } else { field(q, "change") },
        "change_pct": if not_trading { None } else { change_pct },
        "trading_status": trading.trading_status,
        "last_traded": trading.last_traded,
        "days_since_trade": trading.days_since_trade,
        "volume": field(q, "volume"),
        "value_traded": field(q, "value_traded"),
        "marker": field(q, "marker"),
        "low_52": field(q, "low_52"),
        "high_52": field(q, "high_52"),
        "timestamp": field(q, "timestamp"),
        "timestamp_utc": field(q, "timestamp"),
        "timestamp_pkt": to_iso_pkt(ts),
        "source_timestamp": field(q, "retrieved_at"),
        "timezone": "Asia/Karachi",
        "timezone_abbr": "PKT",
        "source": field(q, "source"),
        "status": field(q, "data_status"),
        "delayed": true,
        "retrieved_at": field(q, "retrieved_at"),
        "as_of": as_of,
        "corporate_action": ca,
        "freshness": {
            "status": field(q, "data_status"),
            "as_of": to_iso_pkt(retrieved),
            "retrieved_at": field(q, "retrieved_at"),
            "source_timestamp": field(q, "retrieved_at"),
        },
        "market": {"timezone": "Asia/Karachi", "exchange": "psx"},
        "metadata": {
            "source": field(q, "source"),
            "retrieved_at": field(q, "retrieved_at"),
            "timezone": "Asia/Karachi",
            "status": field(q, "data_status"),
        },
    })
}

/// Upper-cased ticker when it is 1 to 20 letters or digits.
pub fn normalize_symbol(raw: &str) -> Option<String> {
    let s = raw.trim().to_uppercase();
    if (1..=20).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) { Some(s) } else { None }
}

// ---------------------------------------------------------------------------
// Corporate action
// ---------------------------------------------------------------------------

/// The cash payout implied by an ex-dividend reference price: previous close minus LDCP, trusted when positive and under 30% of the previous close.
pub fn implied_dividend(prev_close: Option<f64>, ldcp: Option<f64>) -> Option<f64> {
    let (p, l) = (prev_close?, ldcp?);
    if !(p > 0.0) || !(l > 0.0) {
        return None;
    }
    let d = p - l;
    if !(d > 0.0) || d > p * 0.3 {
        return None;
    }
    Some(metrics::js_round(d * 100.0) / 100.0)
}

/// The quote's own session (YYYY-MM-DD, Karachi), its reference price and the close of the session before it.
#[derive(Debug, Clone, Default)]
pub struct LiveCtx {
    pub session: Option<String>,
    pub ldcp: Option<f64>,
    pub prev_close: Option<f64>,
    pub prev_date: Option<String>,
}

/// The quote's corporate-action state from PSX's marker (XD / XB / XR) and the stored cash dividends' ex dates.
pub fn corporate_action_for(marker: Option<&str>, dividends: &[Arc<Value>], today: &str, live: &LiveCtx) -> Value {
    let session: &str = live.session.as_deref().unwrap_or(today);
    let cash: Vec<(&str, Option<f64>)> = dividends
        .iter()
        .filter(|d| matches!(text(d, "dividend_type").unwrap_or("").to_lowercase().as_str(), "interim" | "final" | "cash" | "special"))
        .filter_map(|d| Some((text(d, "ex_date").or(text(d, "book_closure_from"))?, num(d, "dps"))))
        .collect();
    let mut up: Vec<&(&str, Option<f64>)> = cash.iter().filter(|d| d.0 > today).collect();
    up.sort_by(|a, b| a.0.cmp(b.0));
    let upcoming = up.first().copied().copied();
    let mut pa: Vec<&(&str, Option<f64>)> = cash.iter().filter(|d| d.0 <= today).collect();
    pa.sort_by(|a, b| b.0.cmp(a.0));
    let past = pa.first().copied().copied();

    let m = marker.unwrap_or("").to_uppercase();
    let ex_today = m == "XD" || past.is_some_and(|p| p.0 == today || p.0 == session);
    let back3 = calendar::add_days(session, -3);
    let recorded = past.filter(|p| p.0 >= back3.as_str());
    let pick = if ex_today { recorded } else { upcoming };
    let marker_out = if m.is_empty() { None } else { Some(m.clone()) };

    if ex_today && recorded.is_none() {
        // Only on the ex-day itself does PSX set the reference price below the previous close; trusted
        // only when the previous bar really is the session before.
        let consecutive = live.prev_date.as_deref().is_some_and(|pd| pd == calendar::previous_trading_day(session));
        let implied = if consecutive { implied_dividend(live.prev_close, live.ldcp) } else { None };
        let note = if implied.is_none() {
            "PSX marks this share XD: it trades without its latest dividend until book closure ends. The ex-date and amount are not in our records.".to_string()
        } else {
            format!(
                "PSX marks this share XD from this session; the amount is implied from the reference price (previous close {} on {} minus reference {}).",
                live.prev_close.unwrap_or(f64::NAN),
                live.prev_date.as_deref().unwrap_or(""),
                live.ldcp.unwrap_or(f64::NAN)
            )
        };
        return json!({
            "status": "ex_dividend",
            "ex_dividend": true,
            "cash_dividend": implied,
            "cash_dividend_source": implied.map(|_| "implied_from_reference_price"),
            "ex_date": implied.map(|_| session),
            "last_buy_date": null,
            "eligible_if_bought_today": false,
            "marker": marker_out,
            "data_available": true,
            "note": note,
        });
    }
    let status = if ex_today {
        "ex_dividend"
    } else if m == "XB" {
        "ex_bonus"
    } else if m == "XR" {
        "ex_rights"
    } else if upcoming.is_some() {
        "dividend_pending"
    } else if !cash.is_empty() {
        "none_pending"
    } else {
        "unknown"
    };
    let dps = pick.and_then(|p| p.1);
    json!({
        "status": status,
        "ex_dividend": if ex_today { Some(true) } else if !cash.is_empty() || !m.is_empty() { Some(false) } else { None },
        "cash_dividend": dps,
        "cash_dividend_source": dps.map(|_| "dividend_records"),
        "ex_date": pick.map(|p| p.0),
        "last_buy_date": upcoming.map(|u| calendar::previous_trading_day(u.0)),
        "eligible_if_bought_today": if upcoming.is_some() { Some(true) } else if ex_today { Some(false) } else { None },
        "marker": marker_out,
        "data_available": !cash.is_empty() || !m.is_empty(),
    })
}

// ---------------------------------------------------------------------------
// Presets (presets.ts)
// ---------------------------------------------------------------------------

/// A ready-made screen: a name, one line on what it finds, and the screener query string that finds it.
#[derive(Debug, Clone, Serialize)]
pub struct Preset {
    pub id: &'static str,
    pub title: &'static str,
    /// What a search engine and a share card show.
    pub headline: &'static str,
    pub blurb: &'static str,
    /// Query string for GET /v1/screener.
    pub query: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caveat: Option<&'static str>,
}

pub const PRESETS: &[Preset] = &[
    Preset {
        id: "dividend-stocks",
        title: "High dividend stocks",
        headline: "Best Dividend Stocks on PSX — Highest Yields Today",
        blurb: "Shares paying 6% a year or more in cash dividends over the last 12 months, among those trading at least Rs 1 million a day.",
        query: "dividend_yield_min=6&min_value_traded=1000000&security_type=ordinary&sort=yield",
        caveat: Some("A very high yield is often one special payout, or a price that fell for a reason. Check the dividend history before buying."),
    },
    Preset {
        id: "kse100-dividend-stocks",
        title: "KSE-100 dividend payers",
        headline: "KSE-100 Dividend Stocks — Large Companies That Pay",
        blurb: "Members of the KSE-100 index paying 4% a year or more: the bigger, more traded dividend payers.",
        query: "inside_kse100=true&dividend_yield_min=4&sort=yield",
        caveat: None,
    },
    Preset {
        id: "low-pe-stocks",
        title: "Cheap on earnings",
        headline: "Low P/E Stocks on PSX — Cheapest on Earnings",
        blurb: "Profitable shares priced at under 8 times their last 12 months' earnings, trading at least Rs 5 million a day.",
        query: "pe_min=0.01&pe_max=8&min_value_traded=5000000&security_type=ordinary&sort=pe",
        caveat: Some("A low P/E can mean the market expects profits to fall. Check whether earnings are growing."),
    },
    Preset {
        id: "near-52-week-low",
        title: "Blue chips near their 1-year low",
        headline: "KSE-100 Stocks Near Their 52-Week Low",
        blurb: "KSE-100 members trading in the bottom third of their 52-week range.",
        query: "inside_kse100=true&pos_52w_max=33&sort=cap",
        caveat: Some("A share near its low can keep falling. This list shows where prices are, not where they will go."),
    },
    Preset {
        id: "shariah-dividend-stocks",
        title: "Shariah-compliant dividend stocks",
        headline: "Shariah-Compliant Dividend Stocks on PSX (KMI All Share)",
        blurb: "Members of PSX's KMI All Share index (the exchange's Shariah-compliant list) paying 4% a year or more, trading at least Rs 1 million a day.",
        query: "shariah=true&dividend_yield_min=4&min_value_traded=1000000&sort=yield",
        caveat: Some("Compliance follows PSX's KMI All Share index, which is reviewed periodically. Purification of any non-compliant income is the investor's own responsibility."),
    },
    Preset {
        id: "largest-companies",
        title: "Largest companies",
        headline: "Largest Companies on the Pakistan Stock Exchange by Market Value",
        blurb: "Every listed share ranked by market value.",
        query: "sort=cap",
        caveat: None,
    },
    Preset {
        id: "most-traded",
        title: "Most traded",
        headline: "Most Traded Stocks on PSX — Highest Daily Value",
        blurb: "Shares with the most rupees traded per day over the last 30 days: the easiest to buy and sell.",
        query: "sort=value",
        caveat: None,
    },
];

// ---------------------------------------------------------------------------
// Aliases (aliases.ts)
// ---------------------------------------------------------------------------

/// Names people search for that are neither the PSX ticker nor in the listed company name.
pub const KNOWN_AS: &[(&str, &[&str])] = &[
    ("HUBC", &["HUBCO"]),
    ("OGDC", &["OGDCL"]),
    ("SNGP", &["SNGPL"]),
    ("PTC", &["PTCL"]),
    ("PIAHCLA", &["PIA"]),
];

pub fn known_as(symbol: &str) -> &'static [&'static str] {
    let up = symbol.to_uppercase();
    KNOWN_AS.iter().find(|(s, _)| *s == up).map(|(_, n)| *n).unwrap_or(&[])
}

/// The ticker a well-known name refers to. Exact match only.
pub fn symbol_for_alias(name: &str) -> Option<&'static str> {
    let up = name.trim().to_uppercase();
    KNOWN_AS.iter().find(|(_, names)| names.iter().any(|n| n.to_uppercase() == up)).map(|(s, _)| *s)
}

// ---------------------------------------------------------------------------
// Support (support.ts)
// ---------------------------------------------------------------------------

/// How to reach PSX Lens (BTB Finance): email only. Set PSX_CONTACT_EMAIL to change it.
pub fn contact_email() -> String {
    std::env::var("PSX_CONTACT_EMAIL").ok().filter(|e| e.contains('@')).unwrap_or_else(|| "hello@btb.finance".into())
}

pub fn support() -> Value {
    json!({ "contact": contact_email() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn implied_dividend_rules() {
        assert_eq!(implied_dividend(Some(100.0), Some(95.0)), Some(5.0));
        assert_eq!(implied_dividend(Some(100.0), Some(60.0)), None); // over 30%
        assert_eq!(implied_dividend(Some(100.0), Some(100.0)), None);
        assert_eq!(implied_dividend(None, Some(95.0)), None);
        assert_eq!(implied_dividend(Some(100.5), Some(95.123)), Some(5.38));
    }

    #[test]
    fn statuses_and_symbols() {
        assert_eq!(status_for_code(ApiErrorCode::DataStale), 409);
        assert_eq!(error_body(ApiErrorCode::InvalidSymbol, "bad", Some("X"))["symbol"], "X");
        assert_eq!(normalize_symbol(" ogdc "), Some("OGDC".into()));
        assert_eq!(normalize_symbol("bad sym"), None);
        assert_eq!(symbol_for_alias("hubco"), Some("HUBC"));
        assert_eq!(known_as("pia"), &[] as &[&str]);
    }

    #[test]
    fn freshness() {
        let now = parse_ms("2026-12-05T10:00:00Z").expect("ms");
        assert_eq!(classify_data_status("2026-12-05T09:59:30Z", now, false), "fresh");
        assert_eq!(classify_data_status("2026-12-05T09:50:00Z", now, false), "delayed");
        assert_eq!(classify_data_status("2026-12-05T09:30:00Z", now, false), "stale");
        assert_eq!(classify_data_status("2026-12-05T09:30:00Z", now, true), "delayed");
        assert_eq!(classify_data_status("junk", now, true), "unverified");
    }

    #[test]
    fn corporate_action_states() {
        let div: Vec<Arc<Value>> = vec![Arc::new(json!({"dividend_type": "interim", "dps": 2.5, "ex_date": "2026-12-20"}))];
        let v = corporate_action_for(None, &div, "2026-12-05", &LiveCtx::default());
        assert_eq!(v["status"], "dividend_pending");
        assert_eq!(v["cash_dividend"], json!(2.5));
        assert_eq!(v["eligible_if_bought_today"], true);
        // XD with no record: amount implied on a consecutive session
        let live = LiveCtx { session: Some("2026-12-04".into()), ldcp: Some(95.0), prev_close: Some(100.0), prev_date: Some("2026-12-03".into()) };
        let v = corporate_action_for(Some("XD"), &[], "2026-12-05", &live);
        assert_eq!(v["status"], "ex_dividend");
        assert_eq!(v["cash_dividend"], json!(5.0));
        assert_eq!(v["ex_date"], "2026-12-04");
        let v = corporate_action_for(None, &[], "2026-12-05", &LiveCtx::default());
        assert_eq!(v["status"], "unknown");
        assert_eq!(v["data_available"], false);
    }

    #[test]
    fn quote_shape() {
        let q = json!({"symbol": "OGDC", "price": 100.0, "ldcp": 99.0, "change": 1.0, "change_pct": 0.0101, "timestamp": "2026-12-04T15:30:00+05:00", "retrieved_at": "2026-12-04T10:30:00Z", "source": "psx", "data_status": "delayed"});
        let j = quote_json_on(&q, "2026-12-05");
        assert_eq!(j["change_pct"], json!(1.01));
        assert_eq!(j["previous_close"], json!(99.0));
        assert_eq!(j["timezone_abbr"], "PKT");
        assert_eq!(j["as_of"], "2026-12-04T15:30:00.000+05:00");
    }
}
