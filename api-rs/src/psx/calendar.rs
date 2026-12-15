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

/// Trading sessions of a weekday as (open, close) minutes in PKT. Monday to Thursday 09:30 to 15:30; Friday 09:15 to 12:00
/// and 14:30 to 16:30 (the break is for Jummah prayers).
pub fn sessions(date: &str) -> &'static [(u32, u32)] {
    const MON_THU: &[(u32, u32)] = &[(OPEN_MIN, CLOSE_MIN)];
    const FRIDAY: &[(u32, u32)] = &[(9 * 60 + 15, 12 * 60), (14 * 60 + 30, 16 * 60 + 30)];
    if d(date).is_some_and(|x| x.weekday() == chrono::Weekday::Fri) { FRIDAY } else { MON_THU }
}

/// Whether live prices can move now: a trading day, inside a session, or within `grace` minutes after one closes
/// (one reading after the closing print).
pub fn in_session(now: chrono::DateTime<chrono::FixedOffset>, grace: u32) -> bool {
    let date = s(now.date_naive());
    let m = now.hour() * 60 + now.minute();
    is_trading_day(&date) && sessions(&date).iter().any(|(o, c)| (*o..c + grace).contains(&m))
}

/// The market's state now (same shape as PSX Lens /v1/market/status).
pub fn status() -> Value {
    let now = pkt_now();
    let date = s(now.date_naive());
    let holiday = holiday_name(&date);
    let trading = is_trading_day(&date);
    let minutes = now.hour() * 60 + now.minute();
    let ses = sessions(&date);
    let (first_open, last_close) = (ses[0].0, ses[ses.len() - 1].1);
    let state = if is_weekend(&date) {
        "weekend"
    } else if holiday.is_some() {
        "holiday"
    } else if ses.iter().any(|(o, c)| (*o..*c).contains(&minutes)) {
        "open"
    } else if (first_open.saturating_sub(PREOPEN_MIN.abs_diff(OPEN_MIN))..first_open).contains(&minutes) {
        "pre_open"
    } else if (first_open..last_close).contains(&minutes) {
        "break"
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
        "current_session": if trading && minutes < last_close { Value::String(date.clone()) } else { Value::Null },
        "holiday_name": holiday,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn friday_has_two_sessions() {
        use chrono::TimeZone;
        let at = |d: &str, h: u32, m: u32| {
            let date = chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").unwrap();
            chrono::FixedOffset::east_opt(5 * 3600).unwrap().from_local_datetime(&date.and_hms_opt(h, m, 0).unwrap()).unwrap()
        };
        // Friday 18 December 2026
        assert!(super::in_session(at("2026-12-18", 9, 20), 0));
        assert!(!super::in_session(at("2026-12-18", 13, 0), 0));
        assert!(super::in_session(at("2026-12-18", 16, 0), 0));
        assert!(!super::in_session(at("2026-12-18", 16, 40), 0));
        assert!(super::in_session(at("2026-12-18", 16, 40), 15));
        // Tuesday
        assert!(!super::in_session(at("2026-12-15", 9, 20), 0));
        assert!(super::in_session(at("2026-12-15", 15, 29), 0));
        assert!(!super::in_session(at("2026-12-15", 15, 31), 0));
        // Saturday
        assert!(!super::in_session(at("2026-12-19", 11, 0), 15));
    }

    #[test]
    fn days() {
        assert!(!super::is_trading_day("2026-12-05")); // Saturday
        assert!(!super::is_trading_day("2026-12-25"));
        assert_eq!(super::previous_trading_day("2026-12-07"), "2026-12-04");
        assert_eq!(super::next_trading_day("2026-12-24"), "2026-12-28");
    }
}
