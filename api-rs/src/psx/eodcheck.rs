//! Why a share has no candle on a session. PSX's end of day file leaves out some shares that traded, so a share missing from it
//! proves nothing. Each share's own PSX page says when it last traded: read after the close, a last trade before the session
//! is dated proof that it did not trade on any session in between. Those stretches are kept here, one document per share.

use serde_json::{Value, json};
use std::sync::Arc;

use super::{calendar, parse::ParsedCompany, store};

const TABLE: &str = "eod_checks";
/// The most quiet stretches kept for one share.
const KEEP: usize = 1000;

fn text<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(|x| x.as_str())
}

/// The document after one more page read. `through` is the newest session that was over when the page was read.
fn with_read(old: Option<&Value>, symbol: &str, last_trade: Option<&str>, volume: Option<f64>, suspended: bool, through: &str, at: &str) -> Value {
    let mut quiet: Vec<Value> = old.and_then(|o| o["quiet"].as_array().cloned()).unwrap_or_default();
    if let Some(after) = last_trade.filter(|d| *d < through) {
        let same = quiet.iter().position(|q| text(q, "after") == Some(after));
        let mut q = same.map(|i| quiet.remove(i)).unwrap_or_else(|| json!({"after": after, "through": through}));
        if text(&q, "through").is_none_or(|t| t <= through) {
            if suspended {
                // Still suspended since the read before, or newly so.
                if text(&q, "suspended_to").is_none() || text(&q, "suspended_to") != text(&q, "through") {
                    q["suspended_from"] = json!(through);
                }
                q["suspended_to"] = json!(through);
            }
            q["through"] = json!(through);
            q["volume"] = json!(volume);
            q["checked_at"] = json!(at);
        }
        quiet.push(q);
        let extra = quiet.len().saturating_sub(KEEP);
        quiet.drain(..extra);
    }
    json!({"symbol": symbol, "last": {"last_trade": last_trade, "volume": volume, "through": through, "checked_at": at}, "quiet": quiet})
}

/// Keeps what a company page said about the share's last trade.
pub async fn record(symbol: &str, page: &ParsedCompany, through: &str) {
    let last_trade: Option<String> = page.as_of.as_deref().map(|a| a.chars().take(10).collect());
    let old = store::get(TABLE, symbol);
    let suspended = page.listing_status.as_deref() == Some("suspended");
    let doc = with_read(old.as_deref(), symbol, last_trade.as_deref(), page.volume, suspended, through, &chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
    store::put(TABLE, vec![doc]).await;
}

/// Whether the share's page still has to be read for `session`. A page that showed no quote is tried again after two hours.
pub fn due(symbol: &str, session: &str) -> bool {
    let Some(doc) = store::get(TABLE, symbol) else { return true };
    let last = &doc["last"];
    if text(last, "through").is_none_or(|t| t < session) {
        return true;
    }
    text(last, "last_trade").is_none() && text(last, "checked_at").and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).is_none_or(|t| chrono::Utc::now().signed_duration_since(t).num_minutes() >= 120)
}

/// The status and reason of a share without a candle on `date`, from the pages read so far.
pub fn status(symbol: &str, date: &str, day_final: bool) -> Value {
    judge(store::get(TABLE, symbol).as_ref(), symbol, date, day_final)
}

fn judge(doc: Option<&Arc<Value>>, symbol: &str, date: &str, day_final: bool) -> Value {
    let out = |status: &str, reason: String, evidence: Value| json!({"symbol": symbol, "date": date, "status": status, "reason": reason, "evidence": evidence});
    let Some(doc) = doc else {
        let why = if day_final { "Not in PSX's end of day file, and no page read proves that it did not trade." } else { "The end of day data for this session is not final yet." };
        return out("UNKNOWN_UNVERIFIED", why.into(), Value::Null);
    };
    let proof = |v: &Value, last: Option<&str>| json!({"source": "psx-company-page", "url": format!("{}/company/{symbol}", super::parse::PSX_BASE), "last_traded": last, "checked_at": v["checked_at"]});
    if let Some(q) = doc["quiet"].as_array().into_iter().flatten().find(|q| text(q, "after").is_some_and(|a| a < date) && text(q, "through").is_some_and(|t| date <= t)) {
        // A page with volume 0 carries PSX's own old stamp, which is not a trade.
        let traded = q["volume"].as_f64().is_some_and(|v| v > 0.0);
        let after = text(q, "after").unwrap_or("");
        let said = if traded { format!("PSX's page, read after this session, shows the last trade on {after}.") } else { format!("PSX's page, read after this session, shows no volume and no newer session than {after}.") };
        let proof = proof(q, traded.then_some(after));
        if text(q, "suspended_from").is_some_and(|f| f <= date) && text(q, "suspended_to").is_some_and(|t| date <= t) {
            return out("SUSPENDED_HALTED", format!("PSX marks this share as suspended. {said}"), proof);
        }
        return out("VERIFIED_NO_TRADE", said, proof);
    }
    let last = &doc["last"];
    let last_trade = text(last, "last_trade");
    if last_trade == Some(date) && last["volume"].as_f64().is_some_and(|v| v > 0.0) {
        return out("MISSING_SOURCE_DATA", "PSX's page shows a trade on this session, but no candle is stored yet.".into(), proof(last, last_trade));
    }
    let why = match last_trade {
        _ if !day_final => "The end of day data for this session is not final yet.",
        None => "PSX's page for this share shows no quote.",
        Some(_) => "Not in PSX's end of day file, and no page read proves that it did not trade.",
    };
    out("UNKNOWN_UNVERIFIED", why.into(), Value::Null)
}

/// Shares whose page must be read for `session`: the scanner's, without a candle, once PSX's file for it is loaded.
pub fn to_read(session: &str) -> Vec<String> {
    let loaded = store::get("dataset_freshness", "prices_mkt_summary").and_then(|f| text(&f, "updated_at").map(String::from)).unwrap_or_default();
    if loaded.as_str() < session || !calendar::is_trading_day(session) {
        return vec![];
    }
    super::api_market::scanner_and_suspended().into_iter().filter(|s| store::get("daily_prices", &format!("{s}|{session}")).is_none() && due(s, session)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(doc: &Value, date: &str) -> String {
        judge(Some(&Arc::new(doc.clone())), "ZZ", date, true)["status"].as_str().unwrap().to_string()
    }

    #[test]
    fn a_page_read_proves_the_sessions_after_the_last_trade() {
        let d = with_read(None, "ZZ", Some("2026-12-21"), Some(500.0), false, "2026-12-24", "2026-12-24T12:00:00Z");
        assert_eq!(st(&d, "2026-12-21"), "MISSING_SOURCE_DATA", "it traded that day");
        assert_eq!(st(&d, "2026-12-22"), "VERIFIED_NO_TRADE");
        assert_eq!(st(&d, "2026-12-24"), "VERIFIED_NO_TRADE");
        assert_eq!(st(&d, "2026-12-28"), "UNKNOWN_UNVERIFIED", "read before that session was over");
        assert_eq!(st(&d, "2026-12-18"), "UNKNOWN_UNVERIFIED", "before the last trade nothing is proved");
        // It trades again on the 29th: the older proof stays, the 28th stays unknown.
        let d = with_read(Some(&d), "ZZ", Some("2026-12-29"), Some(10.0), false, "2026-12-29", "2026-12-29T12:00:00Z");
        assert_eq!(st(&d, "2026-12-23"), "VERIFIED_NO_TRADE");
        assert_eq!(st(&d, "2026-12-28"), "UNKNOWN_UNVERIFIED");
        // An older read arriving late never shortens a stretch.
        let a = with_read(None, "ZZ", Some("2026-12-21"), Some(1.0), false, "2026-12-24", "b");
        let b = with_read(Some(&a), "ZZ", Some("2026-12-21"), Some(1.0), false, "2026-12-23", "a");
        assert_eq!(st(&b, "2026-12-24"), "VERIFIED_NO_TRADE");
    }

    #[test]
    fn suspended_only_on_the_sessions_it_was_seen_suspended() {
        let d = with_read(None, "ZZ", Some("2026-12-01"), Some(5.0), false, "2026-12-22", "x");
        let d = with_read(Some(&d), "ZZ", Some("2026-12-01"), Some(5.0), true, "2026-12-23", "x");
        let d = with_read(Some(&d), "ZZ", Some("2026-12-01"), Some(5.0), true, "2026-12-24", "x");
        let d = with_read(Some(&d), "ZZ", Some("2026-12-01"), Some(5.0), false, "2026-12-28", "x");
        assert_eq!(["2026-12-22", "2026-12-23", "2026-12-24", "2026-12-28"].map(|x| st(&d, x)), ["VERIFIED_NO_TRADE", "SUSPENDED_HALTED", "SUSPENDED_HALTED", "VERIFIED_NO_TRADE"]);
    }

    #[test]
    fn a_page_without_a_quote_or_no_page_proves_nothing() {
        let d = with_read(None, "ZZ", None, None, false, "2026-12-24", "x");
        assert_eq!(st(&d, "2026-12-24"), "UNKNOWN_UNVERIFIED");
        assert_eq!(judge(None, "ZZ", "2026-12-24", true)["status"], "UNKNOWN_UNVERIFIED");
        let old_stamp = with_read(None, "ZZ", Some("2017-02-15"), Some(0.0), false, "2026-12-24", "x");
        let r = judge(Some(&Arc::new(old_stamp)), "ZZ", "2026-12-24", true);
        assert_eq!((r["status"].as_str(), r["evidence"]["last_traded"].is_null()), (Some("VERIFIED_NO_TRADE"), true));
    }
}
