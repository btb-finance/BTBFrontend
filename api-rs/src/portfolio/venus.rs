//! Venus accounts (Compound V2 style pools): what a wallet supplied, what it owes and how safe the loan is.
//!
//! Every number is the pool's own: vToken balances and debts from `getAccountSnapshot`, prices from the pool's oracle,
//! the safety margin from `getAccountLiquidity`.

use super::*;

pub(super) const NAME: &str = "Venus Core Pool";

struct Market {
    vtoken: String,
    symbol: String,
    underlying: String,
    coin: String,
    decimals: i32,
}

struct Pool {
    oracle: String,
    /// Where VAI, the dollar minted against a Venus account, is owed. Only the main BNB Chain pool has it.
    vai: Option<String>,
    markets: Vec<Market>,
}

const NATIVE: &str = "0x0000000000000000000000000000000000000000";

fn number(h: &str, i: usize) -> Option<f64> {
    word(h, i).map(word_dec).map(|d| as_f64(&d, 0))
}
fn address(h: &str) -> Option<String> {
    word(h, 0).map(|w| format!("0x{}", &w[24..64]).to_lowercase()).filter(|a| a != NATIVE)
}

/// A pool's markets, kept for two hours. None when any part could not be read: half a list would hide a debt.
async fn pool_of(http: &reqwest::Client, chain: i64, comptroller: &str) -> Option<Arc<Pool>> {
    type Kept = HashMap<(i64, String), (Instant, Arc<Pool>)>;
    static CACHE: std::sync::LazyLock<Mutex<Kept>> = std::sync::LazyLock::new(Default::default);
    let key = (chain, comptroller.to_string());
    if let Some((at, p)) = CACHE.lock().unwrap().get(&key) && at.elapsed() < Duration::from_secs(7200) {
        return Some(p.clone());
    }
    // getAllMarkets(), oracle(), vaiController()
    let head = calls(http, chain, &["0xb0772d0b", "0x7dc0d1d0", "0x9254f5e5"].map(|d| (comptroller.to_string(), d.to_string()))).await.ok()?;
    let list = head[0].as_deref()?;
    let oracle = head[1].as_deref().and_then(address)?;
    let n = number(list, 1)? as usize;
    let vtokens: Vec<String> = (0..n).map(|i| word(list, 2 + i).map(|w| format!("0x{}", &w[24..64]).to_lowercase())).collect::<Option<_>>()?;
    // symbol(), underlying(): vBNB has no underlying, it holds the coin itself.
    let named = calls(http, chain, &vtokens.iter().flat_map(|v| [(v.clone(), "0x95d89b41".to_string()), (v.clone(), "0x6f307dc3".to_string())]).collect::<Vec<_>>()).await.ok()?;
    let under: Vec<String> = (0..n).map(|i| named[i * 2 + 1].as_deref().and_then(address).unwrap_or_else(|| NATIVE.into())).collect();
    let coins = calls(http, chain, &under.iter().flat_map(|u| [(u.clone(), "0x95d89b41".to_string()), (u.clone(), "0x313ce567".to_string())]).collect::<Vec<_>>()).await.ok()?;
    let mut markets = Vec::new();
    for (i, (vtoken, underlying)) in vtokens.into_iter().zip(under).enumerate() {
        let symbol = named[i * 2].as_deref().and_then(crate::swap::decode_string)?;
        let (coin, decimals) = if underlying == NATIVE {
            (symbol.trim_start_matches('v').to_string(), 18)
        } else {
            (coins[i * 2].as_deref().and_then(crate::swap::decode_string).unwrap_or_default(), coins[i * 2 + 1].as_deref().and_then(|h| number(h, 0))? as i32)
        };
        markets.push(Market { vtoken, symbol, underlying, coin, decimals });
    }
    let pool = Arc::new(Pool { oracle, vai: head[2].as_deref().and_then(address), markets });
    CACHE.lock().unwrap().insert(key, (Instant::now(), pool.clone()));
    Some(pool)
}

/// The same answer as `aave_account`: (supplied USD, borrowed USD, health factor, one row per vToken held).
pub(super) async fn account(http: &reqwest::Client, chain: i64, comptroller: &str, wallet: &str) -> Option<Account> {
    match read(http, chain, comptroller, wallet).await {
        Some(a) => a,
        // A debt that could not be read is not a wallet without debt.
        None => {
            crate::missed::note(chain, NAME);
            None
        }
    }
}

/// None: something was not read. Some(None): the wallet has nothing here.
async fn read(http: &reqwest::Client, chain: i64, comptroller: &str, wallet: &str) -> Option<Option<Account>> {
    let pool = pool_of(http, chain, comptroller).await?;
    let me = pad_addr(wallet);
    // getAccountSnapshot(wallet) of every market, then getAccountLiquidity(wallet) and getVAIRepayAmount(wallet).
    let mut asks: Vec<(String, String)> = pool.markets.iter().map(|m| (m.vtoken.clone(), format!("0xc37f68e2{me}"))).collect();
    asks.push((comptroller.to_string(), format!("0x5ec88c79{me}")));
    if let Some(v) = &pool.vai {
        asks.push((v.clone(), format!("0x78c2f922{me}")));
    }
    let got = calls(http, chain, &asks).await.ok()?;
    let n = pool.markets.len();
    let mut open = Vec::new();
    for (m, s) in pool.markets.iter().zip(&got) {
        // (error, vTokens, owed, exchange rate)
        let s = s.as_deref()?;
        let (vtokens, owed, rate) = (number(s, 1)?, number(s, 2)?, number(s, 3)?);
        if vtokens > 0.0 || owed > 0.0 {
            open.push((m, vtokens, owed, vtokens * rate / 1e18));
        }
    }
    let vai = match pool.vai {
        Some(_) => number(got[n + 1].as_deref()?, 0)? / 1e18,
        None => 0.0,
    };
    if open.is_empty() && vai == 0.0 {
        return Some(None);
    }
    // getUnderlyingPrice(vToken): dollars per smallest unit, with 36 decimals.
    let px = calls(http, chain, &open.iter().map(|(m, ..)| (pool.oracle.clone(), format!("0xfc57d4df{}", pad_addr(&m.vtoken)))).collect::<Vec<_>>()).await.ok()?;
    let (mut supplied, mut borrowed) = (0.0, vai);
    let mut rows = Vec::new();
    for ((m, vtokens, owed, held), px) in open.into_iter().zip(px) {
        let px = px.as_deref().and_then(|h| number(h, 0)).filter(|p| *p > 0.0).map(|p| p / 1e36);
        if owed > 0.0 {
            borrowed += owed * px?;
        }
        if vtokens > 0.0 {
            let usd = px.map(|p| held * p);
            supplied += usd.unwrap_or(0.0);
            // Like an aToken row: the account row carries the money, this one names the token so it is not counted again.
            rows.push(json!({
                "chainId": chain, "chain": chain_label(chain), "kind": "aToken", "name": format!("{} (supplied)", m.symbol), "address": m.vtoken, "pool": comptroller,
                "amount": round_amount(vtokens / 1e8), "underlying": { "symbol": m.coin, "amount": amount_text(held / 10f64.powi(m.decimals)), "address": m.underlying },
                "valueUsd": usd.map(r2), "usd": Value::Null,
            }));
        }
    }
    let limits = got[n].as_deref()?;
    let health = health(borrowed, number(limits, 1)? / 1e18, number(limits, 2)? / 1e18);
    Some(Some((supplied, borrowed, health, rows)))
}

/// Venus says how many dollars a loan is from liquidation (`spare`) or past it (`short`). Collateral at its liquidation
/// threshold is the debt plus that, and the health factor is one over the other, as on Aave.
fn health(borrowed: f64, spare: f64, short: f64) -> Option<f64> {
    (borrowed > 0.0).then(|| ((borrowed + spare - short) / borrowed).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_factor_from_the_margin() {
        assert_eq!(health(0.0, 500.0, 0.0), None);
        assert_eq!(health(100.0, 50.0, 0.0), Some(1.5));
        assert_eq!(health(100.0, 0.0, 10.0), Some(0.9));
        assert_eq!(health(100.0, 0.0, 200.0), Some(0.0));
    }

    #[test]
    fn words_of_an_answer() {
        let h = format!("0x{:0>64}{:0>64}", "ff", "1");
        assert_eq!((number(&h, 0), number(&h, 1), number(&h, 2)), (Some(255.0), Some(1.0), None));
        assert_eq!(address(&format!("0x{:0>64}", "0")), None);
    }

    /// Real wallets: LOANS="chain:wallet,chain:wallet" cargo test live_loans -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn live_loans() {
        let http = reqwest::Client::new();
        for pair in std::env::var("LOANS").unwrap_or_default().split(',') {
            let Some((c, w)) = pair.split_once(':') else { continue };
            let c: i64 = c.parse().unwrap();
            for (_, pool, l) in OTHER_LENDERS.iter().filter(|x| x.0 == c) {
                let at = Instant::now();
                let (r, m) = crate::missed::trial(loan_account(&http, c, pool, *l, w)).await;
                println!("RUST {c} {pool} {w} {} missed {m:?} {:?}", r.map(|x| format!("{:.2} {:.2} {:?} rows {}", x.0, x.1, x.2, x.3.len())).unwrap_or("none".into()), at.elapsed());
            }
        }
    }
}
