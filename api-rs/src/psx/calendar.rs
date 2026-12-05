//! Pakistan market calendar (Asia/Karachi, UTC+5, no DST). Port of PSX Lens lib/calendar.ts.

use chrono::{Datelike, Duration, NaiveDate, Timelike, Utc};
use serde_json::{json, Value};

const PREOPEN_MIN: u32 = 9 * 60 + 15;
const OPEN_MIN: u32 = 9 * 60 + 30;
const CLOSE_MIN: u32 = 15 * 60 + 30;

const HOLIDAYS: &[(&str, &str)] = &[
    ("2025-02-05", "Kashmir Day"), ("2025-03-23", "Pakistan Day"), ("2025-05-01", "Labour Day"), ("2025-08-14", "Independence Day"),
    ("2025-11-09", "Iqbal Day"), ("2025-12-25", "Quaid-e-Azam Day"), ("2026-02-05", "Kashmir Day"), ("2026-03-23", "Pakistan Day"),
    ("2026-05-01", "Labour Day"), ("2026-08-14", "Independence Day"), ("2026-11-09", "Iqbal Day"), ("2026-12-25", "Quaid-e-Azam Day"),
];

fn d(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()
}
fn s(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

/// Now in Pakistan.
pub fn pkt_now() -> chrono::DateTime<chrono::FixedOffset> {
    Utc::now().with_timezone(&chrono::FixedOffset::east_opt(5 * 3600).expect("offset"))
}

pub fn today() -> String {
    s(pkt_now().date_naive())
}

/// RFC 3339 in PKT, like "2026-12-05T14:03:11.123+05:00".
pub fn pkt_stamp() -> String {
    pkt_now().to_rfc3339_opts(chrono::SecondsFormat::Millis, false)
}

pub fn add_days(date: &str, n: i64) -> String {
    d(date).map(|x| s(x + Duration::days(n))).unwrap_or_else(|| date.to_string())
}

fn is_weekend(date: &str) -> bool {
    d(date).is_some_and(|x| matches!(x.weekday(), chrono::Weekday::Sat | chrono::Weekday::Sun))
}

pub fn holiday_name(date: &str) -> Option<&'static str> {
    HOLIDAYS.iter().find(|h| h.0 == date).map(|h| h.1)
}

pub fn is_trading_day(date: &str) -> bool {
    !is_weekend(date) && holiday_name(date).is_none()
}

pub fn last_trading_day(date: &str) -> String {
    let mut x = date.to_string();
    for _ in 0..30 {
        if is_trading_day(&x) {
            return x;
        }
        x = add_days(&x, -1);
    }
    x
}

pub fn previous_trading_day(date: &str) -> String {
    last_trading_day(&add_days(date, -1))
}

pub fn next_trading_day(date: &str) -> String {
    let mut x = date.to_string();
    for _ in 0..30 {
        x = add_days(&x, 1);
        if is_trading_day(&x) {
            return x;
        }
    }
    x
}

/// The market's state now (same shape as PSX Lens /v1/market/status).
pub fn status() -> Value {
    let now = pkt_now();
    let date = s(now.date_naive());
    let holiday = holiday_name(&date);
    let trading = is_trading_day(&date);
    let minutes = now.hour() * 60 + now.minute();
    let state = if is_weekend(&date) {
        "weekend"
    } else if holiday.is_some() {
        "holiday"
    } else if (OPEN_MIN..CLOSE_MIN).contains(&minutes) {
        "open"
    } else if (PREOPEN_MIN..OPEN_MIN).contains(&minutes) {
        "pre_open"
    } else {
        "closed"
    };
    json!({
        "timezone": "Asia/Karachi",
        "now": now.to_rfc3339_opts(chrono::SecondsFormat::Millis, false),
        "state": state,
        "is_open": state == "open",
        "is_trading_day": trading,
        "last_trading_day": if trading { date.clone() } else { last_trading_day(&date) },
        "next_trading_day": next_trading_day(&date),
        "current_session": if trading && minutes < CLOSE_MIN { Value::String(date.clone()) } else { Value::Null },
        "holiday_name": holiday,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn days() {
        assert!(!super::is_trading_day("2026-12-05")); // Saturday
        assert!(!super::is_trading_day("2026-12-25"));
        assert_eq!(super::previous_trading_day("2026-12-07"), "2026-12-04");
        assert_eq!(super::next_trading_day("2026-12-24"), "2026-12-28");
    }
}
