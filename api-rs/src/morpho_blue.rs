//! Morpho's listed vaults and markets. Morpho's REST API is asked once a day for the lists only; every size and rate is
//! read from the contracts on public nodes. That keeps far away from the API's limit (5,000 calls an hour, and a week of
//! refusals after it), and from its GraphQL API, which shuts down on 31 January 2027.

use crate::ownrates::{at, grown, past, with_num};
use crate::poolsync::{hexb, sel, symbols, u256_f, word_addr};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

/// The Morpho Blue contract on each chain (morpho-org/sdks, morpho-ts addresses).
const BLUE: &[(i64, &str)] = &[
    (1, "0xBBBBBbbBBb9cC5e90e3b3Af64bdAF62C37EEFFCb"), (8453, "0xBBBBBbbBBb9cC5e90e3b3Af64bdAF62C37EEFFCb"),
    (137, "0x1bF0c2541F820E775182832f06c0B7Fc27A25f67"), (42161, "0x6c247b1F6182318877311737BaC0844bAa518F5e"),
    (10, "0xce95AfbB8EA029495c66020883F87aaE8864AF92"), (130, "0x8f5ae9CddB9f68de460C77730b018Ae7E04a140A"),
    (999, "0x68e37dE8d93d3496ae143F2E900490f6280C57cD"), (143, "0xD5D960E8C380B724a48AC59E2DfF1b2CB4a1eAee"),
    (747474, "0xD50F2DffFd62f94Ee4AEd9ca05C61d0753268aBc"), (988, "0xa40103088A899514E3fe474cD3cc5bf811b1102e"),
    (4217, "0x10EE9AAC980A180dd4DcFc96C746d60B0EA88f97"),
    (4663, "0x9D53d5E3bd5E8d4Cbfa6DB1ca238AEA02E651010"), (5042, "0x34CD04070dD72b14E241112F6d83812Df5Af7fCD"), (196, "0xeb00C490E888286357dC5B0a35D37D9260D11Ab5"),
];

/// The Morpho Blue contract of a chain.
pub fn blue(chain: i64) -> Option<&'static str> {
    BLUE.iter().find(|b| b.0 == chain).map(|b| b.1)
}

/// What Morpho lists, as (chain, address or market id).
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Lists {
    pub at: i64,
    pub vaults: Vec<(i64, String)>,
    pub markets: Vec<(i64, String)>,
}
static LISTS: LazyLock<Mutex<Lists>> = LazyLock::new(|| Mutex::new(crate::persist::load("morpho_lists").unwrap_or_default()));
static ASK: LazyLock<tokio::sync::Mutex<i64>> = LazyLock::new(Default::default);
const DAY: i64 = 24 * 3600;

async fn pages(http: &reqwest::Client, path: &str, id: &str) -> anyhow::Result<Vec<(i64, String)>> {
    let mut out = Vec::new();
    let mut cursor = String::new();
    for _ in 0..20 {
        let r = http.get(format!("https://api.morpho.org/v0/{path}{cursor}")).timeout(Duration::from_secs(20)).send().await?;
        anyhow::ensure!(r.status().is_success(), "Morpho {path}: HTTP {}", r.status());
        let v: Value = r.json().await?;
        let rows = v["data"].as_array().cloned().unwrap_or_default();
        out.extend(rows.iter().filter_map(|x| Some((x["chain_id"].as_i64()?, x[id].as_str()?.to_lowercase()))));
        match v["cursor"].as_str() {
            Some(c) if !rows.is_empty() => cursor = format!("&cursor={c}"),
            _ => break,
        }
    }
    anyhow::ensure!(!out.is_empty(), "Morpho {path}: empty");
    Ok(out)
}

/// The lists, asked again once a day. When Morpho does not answer, the last ones stay, and it is asked again an hour on.
async fn lists(http: &reqwest::Client) -> Lists {
    let mut asked = ASK.lock().await;
    let now = chrono::Utc::now().timestamp();
    let had = LISTS.lock().unwrap().clone();
    if now - had.at < DAY || now - *asked < 3600 {
        return had;
    }
    *asked = now;
    let chains = BLUE.iter().map(|c| c.0.to_string()).collect::<Vec<_>>().join(",");
    let read = async {
        let mut vaults = pages(http, &format!("vaults-v1?chain_ids={chains}&limit=100"), "vault_address").await?;
        vaults.extend(pages(http, &format!("vaults-v2?chain_ids={chains}&limit=100"), "vault_address").await?);
        let markets = pages(http, &format!("blue/markets?chain_id={chains}&listed=true&limit=1000"), "market_id").await?;
        anyhow::Ok(Lists { at: now, vaults, markets })
    };
    match read.await {
        Ok(l) => {
            crate::persist::save("morpho_lists", &l);
            *LISTS.lock().unwrap() = l.clone();
            l
        }
        Err(e) => {
            tracing::warn!(error = %e, vaults = had.vaults.len(), "Morpho's lists not read; keeping the last ones");
            had
        }
    }
}

/// The vaults BTB already lists, used until Morpho's own list has been read for the first time. The zero time keeps
/// the list due, so Morpho is still asked.
pub fn seed(vaults: Vec<(i64, String)>) {
    let mut l = LISTS.lock().unwrap();
    if l.vaults.is_empty() {
        l.vaults = vaults;
    }
}

fn by_chain(list: Vec<(i64, String)>) -> BTreeMap<i64, Vec<String>> {
    let mut m: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    for (c, a) in list {
        m.entry(c).or_default().push(a);
    }
    m
}
fn text(b: &Option<Vec<u8>>) -> Option<String> {
    let hex: String = b.as_ref()?.iter().map(|x| format!("{x:02x}")).collect();
    crate::swap::decode_string(&format!("0x{hex}")).filter(|s| !s.is_empty())
}

pub struct Vault {
    pub chain: i64,
    pub address: String,
    pub name: String,
    pub symbol: String,
    pub asset: String,
    pub asset_symbol: String,
    pub curator: Option<String>,
    pub tvl_usd: f64,
    /// What a deposit really earned over the last 1, 7 and 30 days, as a yearly %.
    pub apy: [Option<f64>; 3],
}

/// Shares to ask the price of: many, because a vault's share can have 18 decimals over a token with 6.
pub const SHARES: u128 = 1_000_000_000_000_000_000_000_000_000;

/// Morpho's own one day average for each vault, a few at a time (V1 and V2 vaults answer on different routes).
async fn told_apy(http: &reqwest::Client, cid: i64, list: &[String]) -> Vec<Option<f64>> {
    use futures::StreamExt;
    let urls: Vec<[String; 2]> = list.iter().map(|v| [("v0", "v1"), ("v1", "v2")].map(|(api, kind)| format!("https://api.morpho.org/{api}/vaults-{kind}/{cid}:{v}/apy-averages?lookback=one_day"))).collect();
    futures::stream::iter(urls)
        .map(|two| async move {
            for url in two {
                let Ok(r) = http.get(url).timeout(Duration::from_secs(15)).send().await else { continue };
                if r.status().is_success() && let Some(x) = r.json::<Value>().await.ok().and_then(|v| v["data"]["apy"].as_f64()) {
                    return Some(x * 100.0);
                }
            }
            None
        })
        .buffered(4)
        .collect()
        .await
}

/// Every listed vault, from its own contract.
pub async fn vaults(http: &reqwest::Client) -> Vec<Vault> {
    let all = by_chain(lists(http).await.vaults);
    let read = futures::future::join_all(all.into_iter().map(|(cid, list)| async move {
        const F: [&str; 6] = ["asset()", "totalAssets()", "curator()", "name()", "symbol()", "decimals()"];
        let calls: Vec<_> = list.iter().flat_map(|v| F.iter().map(move |f| (v.clone(), sel(f)))).collect();
        let price: Vec<_> = list.iter().map(|v| (v.clone(), with_num("convertToAssets(uint256)", SHARES))).collect();
        let (d, now, a, b, c) = futures::join!(crate::positions::mc(http, cid, &calls), crate::positions::mc(http, cid, &price), past(http, cid, 1.0, &price), past(http, cid, 7.0, &price), past(http, cid, 30.0, &price));
        let old = [a, b, c].map(Result::ok);
        // HyperEVM's free nodes keep no history: there Morpho's own averages are asked, one call per vault.
        let told: Vec<Option<f64>> = if old.iter().all(Option::is_none) { told_apy(http, cid, &list).await } else { vec![None; list.len()] };
        let assets: Vec<String> = (0..list.len()).map(|i| d[i * F.len()].as_ref().filter(|b| b.len() >= 32).map(|b| word_addr(b, 0)).unwrap_or_default()).collect();
        let uniq: Vec<String> = assets.iter().filter(|a| a.len() == 42).cloned().collect::<HashSet<_>>().into_iter().collect();
        let decs: Vec<_> = uniq.iter().map(|a| (a.clone(), sel("decimals()"))).collect();
        let (sym, usd, dec) = futures::join!(symbols(http, cid, &uniq), crate::ownprice::usd(http, cid, &uniq), crate::positions::mc(http, cid, &decs));
        let dec: HashMap<&String, f64> = uniq.iter().enumerate().filter_map(|(i, a)| Some((a, at(&dec, i, 0)?))).collect();
        list.iter().enumerate().filter_map(|(i, v)| {
            let share = at(&now, i, 0).filter(|x| *x > 0.0);
            let apy = [0, 1, 2].map(|k| {
                let (r, secs) = old[k].as_ref()?;
                Some(grown(share? / at(r, i, 0).filter(|x| *x > 0.0)?, *secs))
            });
            let apy = [apy[0].or(told[i]), apy[1], apy[2]];
            let a = &assets[i];
            Some(Vault {
                chain: cid, address: v.clone(), name: text(&d[i * F.len() + 3]).unwrap_or_else(|| "Morpho vault".into()), symbol: text(&d[i * F.len() + 4]).unwrap_or_default(),
                asset: a.clone(), asset_symbol: sym.get(a)?.clone(), curator: d[i * F.len() + 2].as_ref().filter(|b| b.len() >= 32).map(|b| word_addr(b, 0)).filter(|c| !c.ends_with("0000000000000000000000000000000000000000")),
                tvl_usd: at(&d, i * F.len() + 1, 0)? / 10f64.powi(*dec.get(a)? as i32) * usd.get(a).copied().unwrap_or(0.0), apy,
            })
        }).collect::<Vec<_>>()
    }))
    .await;
    read.into_iter().flatten().collect()
}

/// What the listed markets of one chain say their collateral is worth in the coin they lend. Kept ten minutes.
pub async fn links(http: &reqwest::Client, chain: i64) -> std::sync::Arc<Vec<crate::ownprice::Link>> {
    type Kept = HashMap<i64, (std::time::Instant, std::sync::Arc<Vec<crate::ownprice::Link>>)>;
    static KEPT: LazyLock<Mutex<Kept>> = LazyLock::new(Default::default);
    let Some(blue) = blue(chain) else { return Default::default() };
    if let Some((_, v)) = KEPT.lock().unwrap().get(&chain).filter(|x| x.0.elapsed() < Duration::from_mins(10)) {
        return v.clone();
    }
    let ids: Vec<String> = lists(http).await.markets.into_iter().filter(|m| m.0 == chain).map(|m| m.1).collect();
    let calls: Vec<_> = ids.iter().map(|id| { let mut d = sel("idToMarketParams(bytes32)"); d.extend(hexb(id)); (blue.to_string(), d) }).collect();
    let sides: Vec<[String; 3]> = crate::positions::mc(http, chain, &calls).await.into_iter().flatten().filter(|b| b.len() >= 160).map(|b| [0, 1, 2].map(|w| word_addr(&b, w))).collect();
    let calls: Vec<_> = sides.iter().flat_map(|[loan, coll, oracle]| [(oracle.clone(), sel("price()")), (coll.clone(), sel("decimals()")), (loan.clone(), sel("decimals()"))]).collect();
    let r = crate::positions::mc(http, chain, &calls).await;
    // The price is for the smallest units of both coins, times 1e36.
    let out: Vec<_> = sides.into_iter().enumerate().filter_map(|(i, [loan, coll, _])| {
        let (p, c, l) = (at(&r, i * 3, 0)?, at(&r, i * 3 + 1, 0)?, at(&r, i * 3 + 2, 0)?);
        Some(crate::ownprice::Link { coll, loan, rate: p / 1e36 * 10f64.powi(c as i32 - l as i32) })
    }).collect();
    let out = std::sync::Arc::new(out);
    if !out.is_empty() {
        KEPT.lock().unwrap().insert(chain, (std::time::Instant::now(), out.clone()));
    }
    out
}

/// The markets the listed vaults lend into, from each vault's own withdraw queue. Vaults of the newer kind have no such
/// queue and answer nothing.
async fn vault_markets(http: &reqwest::Client, vaults: Vec<(i64, String)>) -> Vec<(i64, String)> {
    let read = futures::future::join_all(by_chain(vaults).into_iter().map(|(cid, list)| async move {
        let calls: Vec<_> = list.iter().map(|v| (v.clone(), sel("withdrawQueueLength()"))).collect();
        let sizes = crate::positions::mc(http, cid, &calls).await;
        let calls: Vec<_> = list.iter().enumerate().flat_map(|(i, v)| (0..at(&sizes, i, 0).unwrap_or(0.0).min(40.0) as u128).map(move |k| (v.clone(), with_num("withdrawQueue(uint256)", k)))).collect();
        crate::positions::mc(http, cid, &calls).await.into_iter().flatten().filter(|b| b.len() >= 32).map(|b| (cid, format!("0x{}", b[..32].iter().map(|x| format!("{x:02x}")).collect::<String>()))).collect::<Vec<_>>()
    }))
    .await;
    read.into_iter().flatten().collect()
}

/// The market ids of one chain a wallet's loans are looked for in: those Morpho lists and those the listed vaults lend
/// into. Kept an hour per chain (one short list for each chain in BLUE). Never waits long: with no list yet it answers
/// what it has.
pub async fn ids(http: &reqwest::Client, chain: i64) -> Vec<String> {
    type Kept = HashMap<i64, (std::time::Instant, Vec<String>)>;
    static KEPT: LazyLock<Mutex<Kept>> = LazyLock::new(Default::default);
    if blue(chain).is_none() {
        return vec![];
    }
    if let Some((_, v)) = KEPT.lock().unwrap().get(&chain).filter(|x| x.0.elapsed() < Duration::from_hours(1)) {
        return v.clone();
    }
    // An older list is good enough here: `markets` asks for a new one every day.
    let had = LISTS.lock().unwrap().clone();
    let l = if had.markets.is_empty() {
        // Asked on its own, so a slow answer is still kept for the next one who asks.
        let http = http.clone();
        tokio::time::timeout(Duration::from_secs(8), tokio::spawn(async move { lists(&http).await })).await.ok().and_then(Result::ok).unwrap_or(had)
    } else {
        had
    };
    let here = |v: Vec<(i64, String)>| v.into_iter().filter(|x| x.0 == chain).collect::<Vec<_>>();
    let listed = here(l.markets);
    let used = vault_markets(http, here(l.vaults)).await;
    let whole = !listed.is_empty() && !used.is_empty();
    let mut out: Vec<String> = listed.into_iter().chain(used).map(|x| x.1).collect::<HashSet<_>>().into_iter().collect();
    out.sort();
    // Half a list is used once and asked again next time.
    if whole {
        KEPT.lock().unwrap().insert(chain, (std::time::Instant::now(), out.clone()));
    }
    out
}

/// Every listed Morpho Blue market, in the shape borrow_options reads.
pub async fn markets(http: &reqwest::Client) -> Option<Vec<Value>> {
    let l = lists(http).await;
    let mut ids: HashSet<(i64, String)> = l.markets.into_iter().collect();
    ids.extend(vault_markets(http, l.vaults).await);
    let all = by_chain(ids.into_iter().collect());
    let read = futures::future::join_all(all.into_iter().filter_map(|(cid, ids)| Some((cid, ids, BLUE.iter().find(|b| b.0 == cid)?.1.to_string()))).map(|(cid, ids, blue)| async move {
        let with_id = |sig: &str, id: &str| { let mut d = sel(sig); d.extend(hexb(id)); (blue.clone(), d) };
        let calls: Vec<_> = ids.iter().flat_map(|id| [with_id("idToMarketParams(bytes32)", id), with_id("market(bytes32)", id)]).collect();
        let d = crate::positions::mc(http, cid, &calls).await;
        // The rate contract takes the market's own settings and totals, exactly as the two calls answered them.
        let rate_calls: Vec<_> = (0..ids.len()).map(|i| {
            let (p, m) = (d[i * 2].clone().unwrap_or_default(), d[i * 2 + 1].clone().unwrap_or_default());
            let mut c = sel("borrowRateView((address,address,address,address,uint256),(uint128,uint128,uint128,uint128,uint128,uint128))");
            let irm = word_addr(&p, 3);
            c.extend(p);
            c.extend(m);
            (irm, c)
        }).collect();
        let rates = crate::positions::mc(http, cid, &rate_calls).await;
        let toks: Vec<String> = (0..ids.len()).flat_map(|i| [0, 1].map(|w| d[i * 2].as_ref().map(|b| word_addr(b, w)).unwrap_or_default())).filter(|a| a.len() == 42 && !a.ends_with("0000000000000000000000000000000000000000")).collect::<HashSet<_>>().into_iter().collect();
        let info: Vec<_> = toks.iter().flat_map(|t| [(t.clone(), sel("decimals()")), (t.clone(), sel("name()"))]).collect();
        let loans: Vec<String> = (0..ids.len()).filter_map(|i| Some(word_addr(d[i * 2].as_ref()?, 0))).collect::<HashSet<_>>().into_iter().collect();
        let (sym, info, usd) = futures::join!(symbols(http, cid, &toks), crate::positions::mc(http, cid, &info), crate::ownprice::usd(http, cid, &loans));
        let pos: HashMap<&String, usize> = toks.iter().enumerate().map(|(i, t)| (t, i)).collect();
        ids.iter().enumerate().filter_map(|(i, id)| {
            let (p, m) = (d[i * 2].as_ref().filter(|b| b.len() >= 160)?, d[i * 2 + 1].as_ref().filter(|b| b.len() >= 192)?);
            let (loan, coll) = (word_addr(p, 0), word_addr(p, 1));
            let unit = 10f64.powi(at(&info, pos.get(&loan)? * 2, 0)? as i32);
            let px = usd.get(&loan).copied()?;
            let (size, lent) = (u256_f(m, 0), u256_f(m, 2));
            Some(json!({
                "marketId": id, "listed": true, "lltv": u256_f(p, 4).to_string(), "chain": { "id": cid },
                "collateralAsset": { "address": coll, "symbol": sym.get(&coll)?, "name": text(&info[pos.get(&coll)? * 2 + 1]) },
                "loanAsset": { "address": loan, "symbol": sym.get(&loan)? },
                "state": { "borrowApy": (at(&rates, i, 0)? / 1e18 * 31_536_000.0).exp() - 1.0, "liquidityAssetsUsd": (size - lent).max(0.0) / unit * px },
            }))
        }).collect::<Vec<_>>()
    }))
    .await;
    let out: Vec<Value> = read.into_iter().flatten().collect();
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Live, from a list file (MORPHO_SEED) so it works while the API refuses: cargo test morpho_live -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn morpho_live() {
        let http = reqwest::Client::builder().user_agent("btb-rates").build().unwrap();
        crate::rpcpool::refresh(&http).await;
        crate::rpcpool::rank(&http).await;
        if let Ok(p) = std::env::var("MORPHO_SEED") {
            let mut l: Lists = serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap();
            l.at = chrono::Utc::now().timestamp();
            *LISTS.lock().unwrap() = l;
        }
        let t = std::time::Instant::now();
        let (v, m) = futures::join!(vaults(&http), markets(&http));
        for x in &v {
            println!("V {} {} {} {} {:.0} {:?}", x.chain, x.address, x.name, x.asset_symbol, x.tvl_usd, x.apy);
        }
        for x in m.iter().flatten() {
            println!("M {x}");
        }
        println!("{} vaults, {} markets in {:?}", v.len(), m.map_or(0, |m| m.len()), t.elapsed());
    }
}
