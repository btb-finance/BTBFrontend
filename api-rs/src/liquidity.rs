//! Whether a holding could really be sold near its quoted price: a token's quoted price times a big balance is not
//! money when the token's whole DEX market is a fraction of that (a $914k airdrop with $3k of liquidity). Those
//! holdings are shown without a USD value and left out of net worth.

use serde_json::Value;
use std::collections::HashMap;
use std::time::Duration;

/// Only holdings worth at least this much are checked.
const CHECK_FROM_USD: f64 = 1_000.0;

/// Of the (address, usd) holdings, the ones whose token has less DEX liquidity than a fifth of the holding (and under
/// $250k), with that liquidity in USD. `ds_chain` is DEX Screener's chain slug ("ethereum", "base", "solana").
pub async fn thin(http: &reqwest::Client, ds_chain: &str, holdings: &[(String, f64)]) -> HashMap<String, f64> {
    let big: Vec<&(String, f64)> = holdings.iter().filter(|(a, u)| *u >= CHECK_FROM_USD && !crate::btb::is_btb_family(a)).collect();
    let mut liq: HashMap<String, f64> = HashMap::new();
    let pages = futures::future::join_all(big.chunks(30).map(|c| {
        let url = format!("https://api.dexscreener.com/tokens/v1/{ds_chain}/{}", c.iter().map(|(a, _)| a.as_str()).collect::<Vec<_>>().join(","));
        async move { http.get(url).header("user-agent", "curl/8.4.0").timeout(Duration::from_secs(8)).send().await.ok()?.json::<Value>().await.ok() }
    }))
    .await;
    let mut answered = false;
    for p in pages.into_iter().flatten() {
        answered = true;
        for pair in p.as_array().into_iter().flatten() {
            let l = pair["liquidity"]["usd"].as_f64().unwrap_or(0.0);
            for side in ["baseToken", "quoteToken"] {
                if let Some(a) = pair[side]["address"].as_str() {
                    *liq.entry(a.to_lowercase()).or_default() += l;
                }
            }
        }
    }
    if !answered {
        return HashMap::new(); // DEX Screener down: do not hide anything on a missing answer
    }
    big.into_iter()
        .filter_map(|(a, usd)| {
            let l = liq.get(&a.to_lowercase()).copied().unwrap_or(0.0);
            (l < usd / 5.0 && l < 250_000.0).then(|| (a.to_lowercase(), l))
        })
        .collect()
}

pub fn reason(liquidity: f64, quoted_usd: f64) -> String {
    format!(
        "Not counted: priced at about ${} but the token's whole DEX market holds only about ${} of liquidity, so it could not be sold near that price.",
        crate::pools::num_text((quoted_usd).round()),
        crate::pools::num_text(liquidity.round())
    )
}
