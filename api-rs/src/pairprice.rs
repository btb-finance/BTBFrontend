//! DexScreener now and then prices a pool wrongly by thousands of times, and every pool quoted in that token inherits
//! the mistake (a MET/USDC pool at $765 made JUP $933, and that made Bonk $0.0096). The wrong price inflates the pool's
//! liquidity and volume in dollars as well, so "trust the deepest pool" picks exactly the broken one.
//!
//! So a token's pools vote on its price, each with its number of trades (a count, which a wrong dollar price cannot
//! inflate), and pools far from the result are dropped before anything is read from them.

use serde_json::Value;

/// A pool may be this many times above or below the voted price.
const MAX_OFF: f64 = 1.5;
/// Pools under this vote only when there is no larger one: dust pools can be traded back and forth for nothing.
const MIN_VOTE_USD: f64 = 1_000.0;

fn n(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).filter(|x: &f64| x.is_finite() && *x > 0.0).unwrap_or(0.0)
}

/// The token's USD price in one DexScreener pair, on either side of it. `token` in any case.
pub fn price_in(pair: &Value, token: &str) -> Option<f64> {
    let is = |side: &str| pair[side]["address"].as_str().is_some_and(|a| a.eq_ignore_ascii_case(token));
    let (usd, native) = (n(&pair["priceUsd"]), n(&pair["priceNative"]));
    let px = if is("baseToken") {
        usd
    } else if is("quoteToken") && native > 0.0 {
        usd / native
    } else {
        0.0
    };
    (px > 0.0 && px.is_finite()).then_some(px)
}

/// The price most trading agrees on. None when no pair has a price.
pub fn voted(pairs: &[Value], token: &str) -> Option<f64> {
    let votes = |min: f64| -> Vec<(f64, f64)> {
        let mut v: Vec<(f64, f64)> = pairs
            .iter()
            .filter(|p| n(&p["liquidity"]["usd"]) >= min)
            .filter_map(|p| Some((price_in(p, token)?, 1.0 + n(&p["txns"]["h24"]["buys"]) + n(&p["txns"]["h24"]["sells"]))))
            .collect();
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        v
    };
    let mut v = votes(MIN_VOTE_USD);
    if v.is_empty() {
        v = votes(0.0);
    }
    let half = v.iter().map(|x| x.1).sum::<f64>() / 2.0;
    let mut sum = 0.0;
    v.iter().find(|x| {
        sum += x.1;
        sum >= half
    }).map(|x| x.0)
}

/// Drops the pairs whose price is far from the voted one. Pairs without a price stay.
pub fn drop_broken(pairs: &mut Vec<Value>, token: &str) {
    let Some(fair) = voted(pairs, token) else { return };
    pairs.retain(|p| price_in(p, token).is_none_or(|px| px <= fair * MAX_OFF && px >= fair / MAX_OFF));
}

/// The money in a pair as far as it can be believed. 900 million of a worthless coin against $0.30 of NVDAc was listed
/// as $9.8 billion. When the token's own side is under 1% of the stated amount and almost nothing trades there, the pool
/// counts for twice that side. A pool in use, or one whose amounts are not given, keeps its stated amount.
pub fn believable_usd(pair: &Value, token: &str) -> f64 {
    let stated = n(&pair["liquidity"]["usd"]);
    let side = if pair["baseToken"]["address"].as_str().is_some_and(|a| a.eq_ignore_ascii_case(token)) { "base" } else { "quote" };
    let (Some(px), Some(amount)) = (price_in(pair, token), pair["liquidity"][side].as_f64()) else { return stated };
    let own = amount * px;
    if own < stated * 0.01 && n(&pair["volume"]["h24"]) < stated * 0.001 { own * 2.0 } else { stated }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pair(base: &str, quote: &str, usd: &str, native: &str, liq: f64, trades: u64) -> Value {
        json!({ "baseToken": { "address": base }, "quoteToken": { "address": quote }, "priceUsd": usd, "priceNative": native, "liquidity": { "usd": liq }, "txns": { "h24": { "buys": trades, "sells": 0 } } })
    }

    /// Bonk on 2026-12-22: the deepest pool was 5000 times too high.
    #[test]
    fn the_deepest_pool_can_be_wrong() {
        let mut p = vec![
            pair("Bonk", "JUP", "0.00955", "0.00001022", 846_901.0, 300),
            pair("Bonk", "SOL", "0.000001910", "0.0000000328", 202_379.0, 4_000),
            pair("Bonk", "USDC", "0.000001908", "0.000001908", 140_749.0, 2_500),
        ];
        drop_broken(&mut p, "bonk");
        assert_eq!(p.len(), 2);
        assert_eq!(price_in(&p[0], "BONK"), Some(0.00000191));
    }

    /// CLUB/NVDAc on Base, 2026-12-25, beside a real pool that is mostly USDC but trades.
    #[test]
    fn a_worthless_coin_is_not_money() {
        let club = json!({ "baseToken": { "address": "CLUB" }, "quoteToken": { "address": "NV" }, "priceUsd": "10.87", "priceNative": "0.07708", "liquidity": { "usd": 9789810703.64, "base": 899999999, "quote": 0.002124 }, "volume": { "h24": 0.3 } });
        assert!(believable_usd(&club, "nv") < 1.0);
        let real = json!({ "baseToken": { "address": "NV" }, "quoteToken": { "address": "USDC" }, "priceUsd": "140.5", "priceNative": "140.5", "liquidity": { "usd": 1_000_000.0, "base": 10.0, "quote": 998_595.0 }, "volume": { "h24": 400_000.0 } });
        assert_eq!(believable_usd(&real, "NV"), 1_000_000.0);
        assert_eq!(believable_usd(&pair("NV", "X", "140", "1", 5_000.0, 1), "NV"), 5_000.0);
    }

    #[test]
    fn dust_pools_do_not_vote() {
        let p = [pair("T", "SOL", "9", "1", 75.0, 90_000), pair("T", "USDC", "1", "1", 50_000.0, 10)];
        assert_eq!(voted(&p, "T"), Some(1.0));
    }

    #[test]
    fn prices_the_quote_side_and_keeps_normal_spread() {
        assert_eq!(price_in(&pair("X", "T", "10", "5", 1.0, 1), "T"), Some(2.0));
        let mut p = vec![pair("T", "A", "1.0", "1", 5_000.0, 9), pair("T", "B", "1.2", "1", 5_000.0, 5)];
        drop_broken(&mut p, "T");
        assert_eq!(p.len(), 2);
        assert_eq!(voted(&[], "T"), None);
    }

    /// Prints old (deepest pool) and new price for saved DexScreener answers named TOKEN.json:
    /// PAIRS_DIR=... cargo test saved_pairs -- --ignored --nocapture
    #[test]
    #[ignore]
    fn saved_pairs() {
        for f in std::fs::read_dir(std::env::var("PAIRS_DIR").unwrap()).unwrap().flatten() {
            let token = f.path().file_stem().unwrap().to_string_lossy().to_string();
            let Ok(mut p) = serde_json::from_slice::<Vec<Value>>(&std::fs::read(f.path()).unwrap()) else { continue };
            let read = |p: &mut Vec<Value>| {
                p.sort_by(|a, b| n(&b["liquidity"]["usd"]).total_cmp(&n(&a["liquidity"]["usd"])));
                let base = p.iter().find(|x| x["baseToken"]["address"].as_str().is_some_and(|a| a.eq_ignore_ascii_case(&token)));
                (base.and_then(|x| price_in(x, &token)), p.iter().map(|x| n(&x["liquidity"]["usd"])).sum::<f64>().round(), p.len())
            };
            let old = read(&mut p);
            drop_broken(&mut p, &token);
            println!("{token} old {old:?} new {:?}", read(&mut p));
        }
    }
}
