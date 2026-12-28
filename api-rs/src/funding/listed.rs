//! What a US ticker really is: the public list of every US listed security from Nasdaq Trader (name, and whether it is
//! a fund). The exchanges tag a fund like NVD ("GraniteShares 2x Short NVDA Daily ETF") as a stock and give it
//! Nvidia's picture, so what kind it is comes from this list. Read once a day; the last good list is kept.

use std::collections::HashMap;
use std::sync::{LazyLock, RwLock};
use std::time::Duration;

const URL: &str = "https://www.nasdaqtrader.com/dynamic/SymDir/nasdaqtraded.txt";
const DAY: i64 = 86_400;

/// Ticker: its name, and whether it is a fund.
type List = HashMap<String, (String, bool)>;
static KEPT: LazyLock<RwLock<(i64, List)>> = LazyLock::new(|| RwLock::new(crate::persist::load("us_listed").unwrap_or_default()));

fn read(text: &str) -> List {
    text.lines().filter_map(|l| {
        let p: Vec<&str> = l.split('|').collect();
        // Nasdaq Traded|Symbol|Security Name|Listing Exchange|Market Category|ETF|Round Lot Size|Test Issue|...
        if p.len() < 8 || p[7] == "Y" || !matches!(p[5], "Y" | "N") || p[1].is_empty() { return None; }
        let name = p[2].split(" - ").next().unwrap_or(p[2]).trim().trim_end_matches(" Common Stock");
        Some((p[1].to_string(), (name.chars().take(90).collect(), p[5] == "Y")))
    }).collect()
}

/// Reads the list again when it is a day old.
pub async fn refresh(http: &reqwest::Client) {
    let now = chrono::Utc::now().timestamp();
    if now - KEPT.read().unwrap().0 < DAY { return; }
    let text = async { http.get(URL).timeout(Duration::from_secs(15)).send().await.ok()?.error_for_status().ok()?.text().await.ok() }.await;
    let l = text.map(|t| read(&t)).unwrap_or_default();
    // A cut answer does not replace a whole one.
    if l.len() < 5_000 { tracing::info!(rows = l.len(), "list of US tickers not read, keeping the last one"); return; }
    let mut k = KEPT.write().unwrap();
    *k = (now, l);
    crate::persist::save("us_listed", &*k);
}

/// The name of a US ticker and whether it is a fund.
pub fn of(symbol: &str) -> Option<(String, bool)> { KEPT.read().unwrap().1.get(symbol).cloned() }

/// A fund that moves by a multiple of another price, or against it: not the thing it is named after.
pub fn geared(name: &str) -> bool {
    let n = name.to_lowercase();
    n.split(|c: char| !c.is_ascii_alphanumeric() && c != '.').any(|w| matches!(w, "short" | "ultrashort" | "ultra" | "ultrapro" | "inverse" | "bear" | "bull" | "leveraged") || w.strip_suffix('x').is_some_and(|d| d.parse::<f64>().is_ok()))
        && !n.contains("short term") && !n.contains("short-term") && !n.contains("ultra short") && !n.contains("ultra-short") && !n.contains("short duration")
}

#[cfg(test)]
pub fn put(l: &[(&str, &str, bool)]) { let mut k = KEPT.write().unwrap(); for (s, n, f) in l { k.1.insert(s.to_string(), (n.to_string(), *f)); } }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_says_what_a_ticker_is() {
        let l = read("Nasdaq Traded|Symbol|Security Name|Listing Exchange|Market Category|ETF|Round Lot Size|Test Issue|Financial Status|CQS Symbol|NASDAQ Symbol|NextShares\nY|NVD|GraniteShares 2x Short NVDA Daily ETF|Q|G|Y|100|N|N||NVD|N\nY|NVDA|NVIDIA Corporation - Common Stock|Q|Q|N|100|N|N||NVDA|N\nY|O|Realty Income Corporation Common Stock|N| |N|100|N||O|O|N\nY|ZXZZT|Test Issue|Q|G|N|100|Y|N||ZXZZT|N\nFile Creation Time: 1228202608:02|||||||||||");
        assert_eq!(l.len(), 3);
        assert_eq!(l["NVD"], ("GraniteShares 2x Short NVDA Daily ETF".into(), true));
        assert_eq!((l["NVDA"].0.as_str(), l["O"].0.as_str()), ("NVIDIA Corporation", "Realty Income Corporation"));
    }

    #[test]
    fn geared_funds_are_told_from_plain_ones() {
        for n in ["GraniteShares 2x Short NVDA Daily ETF", "ProShares UltraPro Short QQQ", "Direxion Daily South Korea Bull 3X ETF", "Defiance Daily Target 2X Short AMD ETF", "GraniteShares 1.5x Long COIN Daily ETF"] { assert!(geared(n), "{n}"); }
        for n in ["SPDR S&P 500", "The Zcash ETF Shares", "Vanguard Short-Term Bond ETF", "JPMorgan Ultra-Short Income ETF", "Matrix Fund"] { assert!(!geared(n), "{n}"); }
    }
}
