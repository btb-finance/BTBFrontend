//! What every live token price was a day ago: our own on-chain prices (prices.rs), noted every 30 minutes and kept for
//! 26 hours, in memory and on disk, so a restart does not lose the day. No outside price feed.

use serde_json::Value;
use std::collections::HashMap;
use std::sync::{LazyLock, RwLock};
use std::time::Duration;

/// Minutes since 1970 and the price then. f32 is exact to 7 digits, plenty for a percentage.
type Past = HashMap<String, Vec<(u32, f32)>>;
static PAST: LazyLock<RwLock<Past>> = LazyLock::new(Default::default);
const FILE: &str = "price-past";
const DAY: u32 = 24 * 60;

fn minute() -> u32 {
    (chrono::Utc::now().timestamp() / 60) as u32
}

fn key(chain: i64, addr: &str) -> String {
    format!("{chain}:{}", addr.to_lowercase())
}

fn note(past: &mut Past, now: u32, prices: Vec<(i64, String, f64)>) {
    for (c, a, p) in prices {
        past.entry(key(c, &a)).or_default().push((now, p as f32));
    }
    past.retain(|_, v| {
        v.retain(|x| now.saturating_sub(x.0) <= DAY + 120);
        !v.is_empty()
    });
}

/// The change in percent against the note nearest to 24 hours ago, if there is one within an hour of it.
fn since(notes: &[(u32, f32)], now: u32, usd: f64) -> Option<f64> {
    let (at, old) = notes.iter().min_by_key(|x| now.saturating_sub(x.0).abs_diff(DAY))?;
    (now.saturating_sub(*at).abs_diff(DAY) <= 60 && *old > 0.0 && usd > 0.0).then(|| round(usd / *old as f64))
}

fn round(ratio: f64) -> f64 {
    ((ratio - 1.0) * 10_000.0).round() / 100.0
}

pub fn change_24h(chain: i64, addr: &str, usd: f64) -> Option<f64> {
    PAST.read().ok()?.get(&key(chain, addr)).and_then(|v| since(v, minute(), usd))
}

/// For coins with a Hyperliquid market, until our own notes are a day old: its price now against a day ago. Only when
/// it is the same coin, so its price is within 3% of ours.
pub async fn from_perp(http: &reqwest::Client, sym: &str, usd: f64) -> Option<f64> {
    let rows: Vec<Value> = crate::intel::perp_rows(http).await.ok()?;
    let r = rows.iter().find(|r| r["coin"].as_str().is_some_and(|c| c.eq_ignore_ascii_case(sym)))?;
    let mark = r["markPrice"].as_f64().filter(|m| *m > 0.0 && (usd / m - 1.0).abs() < 0.03);
    mark.and(r["change24hPct"].as_f64())
}

fn keep(now: Vec<(i64, String, f64)>) {
    let Ok(copy) = PAST.write().map(|mut g| { note(&mut g, minute(), now); g.clone() }) else { return };
    crate::persist::save(FILE, &copy);
}

pub fn start() {
    if let Some(p) = crate::persist::load::<Past>(FILE) && let Ok(mut g) = PAST.write() {
        *g = p;
    }
    tokio::spawn(async {
        loop {
            // Prices need a few minutes after a start; an empty round is asked again soon.
            let now = crate::prices::all_live();
            if now.is_empty() {
                tokio::time::sleep(Duration::from_secs(60)).await;
                continue;
            }
            keep(now);
            tokio::time::sleep(Duration::from_secs(1800)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_ago_is_found_and_old_notes_go() {
        let now = 1_000_000;
        let mut p = Past::new();
        for (ago, usd) in [(DAY + 200, 1.0), (DAY + 20, 100.0), (600, 150.0)] {
            note(&mut p, now - ago, vec![(1, "0xAB".into(), usd)]);
        }
        note(&mut p, now, vec![(1, "0xab".into(), 110.0)]);
        let v = &p["1:0xab"];
        assert_eq!(v.len(), 3, "the note of over 26 hours is gone");
        assert_eq!(since(v, now, 110.0), Some(10.0));
        assert_eq!(since(&v[1..], now, 110.0), None, "10 hours is not a day");
        assert_eq!(since(&[], now, 110.0), None);
    }
}
