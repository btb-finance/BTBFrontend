//! Dollar prices of lending and vault tokens, from our own reads only: the live pool prices, then the price contracts that
//! Aave's markets and Morpho's markets lend by. No outside price service is asked, so these sizes may be resold.

use crate::ownrates::at;
use crate::poolsync::{hexb, sel, word_addr};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// The Aave style lending pool of a chain: its price contract knows every token the pool lists, in dollars.
const LENDING: &[(i64, &str)] = &[
    (1, "0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2"), (8453, "0xA238Dd80C259a72e81d7e4664a9801593F98d1c5"),
    (42161, "0x794a61358D6845594F94dc1DB02A252b5b4814aD"), (10, "0x794a61358D6845594F94dc1DB02A252b5b4814aD"),
    (137, "0x794a61358D6845594F94dc1DB02A252b5b4814aD"), (43114, "0x794a61358D6845594F94dc1DB02A252b5b4814aD"),
    (56, "0x6807dc923806fE8Fd134338EABCA509979a7e0cB"), (100, "0xb50201558B00496A145fE76f7424749556E326D8"),
    (999, "0x00A89d7a5A02160f20150EbEA7a2b5E4879A1A8b"),
];

/// The main dollar coin of the chains with no lending pool above. Counted as $1, as the live prices do.
const DOLLARS: &[(i64, &str)] = &[
    (143, "0x754704bc059f8c67012fed69bc8a327a5aafb603"), (196, "0xb6ceceab302e2e4948951ee7843fc24e92933061"),
    (5042, "0x3600000000000000000000000000000000000000"), (130, "0x078d782b760474a361dda0af3839290b0ef57ad6"),
    (4663, "0x5fc5360d0400a0fd4f2af552add042d716f1d168"),
];

type Key = (i64, String);
/// The last price found for a token, for the minutes one of the reads does not answer.
static LAST: LazyLock<Mutex<HashMap<Key, (Instant, f64)>>> = LazyLock::new(Default::default);
const KEEP: Duration = Duration::from_hours(6);

fn with_addr(sig: &str, a: &str) -> Vec<u8> {
    let mut d = sel(sig);
    d.extend([0u8; 12]);
    d.extend(hexb(a));
    d
}

/// What the lending pool's own price contract says, in dollars with 8 decimals.
async fn lending(http: &reqwest::Client, chain: i64, tokens: &[String]) -> HashMap<String, f64> {
    static ORACLE: LazyLock<Mutex<HashMap<i64, (Instant, String)>>> = LazyLock::new(Default::default);
    let Some((_, pool)) = LENDING.iter().find(|l| l.0 == chain).filter(|_| !tokens.is_empty()) else { return HashMap::new() };
    let had = ORACLE.lock().unwrap().get(&chain).filter(|x| x.0.elapsed() < Duration::from_hours(6)).map(|x| x.1.clone());
    let oracle = match had {
        Some(o) => o,
        None => {
            let one = |r: Vec<Option<Vec<u8>>>| r.into_iter().next().flatten().filter(|b| b.len() >= 32).map(|b| word_addr(&b, 0));
            let Some(book) = one(crate::positions::mc(http, chain, &[(pool.to_string(), sel("ADDRESSES_PROVIDER()"))]).await) else { return HashMap::new() };
            let Some(o) = one(crate::positions::mc(http, chain, &[(book, sel("getPriceOracle()"))]).await) else { return HashMap::new() };
            ORACLE.lock().unwrap().insert(chain, (Instant::now(), o.clone()));
            o
        }
    };
    let calls: Vec<_> = tokens.iter().map(|t| (oracle.clone(), with_addr("getAssetPrice(address)", t))).collect();
    let r = crate::positions::mc(http, chain, &calls).await;
    tokens.iter().enumerate().filter_map(|(i, t)| Some((t.clone(), at(&r, i, 0).filter(|p| *p > 0.0)? / 1e8))).collect()
}

/// One lending market's own price: one whole `coll` is worth `rate` whole `loan`.
pub struct Link {
    pub coll: String,
    pub loan: String,
    pub rate: f64,
}

/// Prices reached from the known ones over the markets' own prices, in up to three steps. Where several markets price a
/// token the middle answer counts, so one odd market does not decide.
fn reach(known: &mut HashMap<String, f64>, links: &[Link]) {
    for _ in 0..3 {
        let mut found: HashMap<&String, Vec<f64>> = HashMap::new();
        for l in links.iter().filter(|l| l.rate.is_finite() && l.rate > 0.0) {
            match (known.get(&l.coll), known.get(&l.loan)) {
                (None, Some(p)) => found.entry(&l.coll).or_default().push(p * l.rate),
                (Some(p), None) => found.entry(&l.loan).or_default().push(p / l.rate),
                _ => {}
            }
        }
        if found.is_empty() {
            return;
        }
        for (t, mut v) in found {
            v.sort_by(f64::total_cmp);
            known.insert(t.clone(), v[(v.len() - 1) / 2]);
        }
    }
}

/// Dollar prices of these tokens of one chain. A token nobody here can price is left out.
pub async fn usd(http: &reqwest::Client, chain: i64, tokens: &[String]) -> HashMap<String, f64> {
    let want: HashSet<String> = tokens.iter().map(|t| t.to_lowercase()).filter(|t| t.len() == 42).collect();
    let live = |list: &[String]| crate::prices::usd_of(&list.iter().map(|t| (chain, t.clone())).collect::<Vec<_>>()).into_iter().map(|((_, t), p)| (t, p)).collect::<HashMap<_, _>>();
    let list: Vec<String> = want.iter().cloned().collect();
    let mut known = live(&list);
    let missing = |known: &HashMap<String, f64>, all: &[String]| all.iter().filter(|t| !known.contains_key(*t)).cloned().collect::<Vec<_>>();
    known.extend(lending(http, chain, &missing(&known, &list)).await);
    for d in DOLLARS.iter().filter(|d| d.0 == chain) {
        known.entry(d.1.to_string()).or_insert(1.0);
    }
    if !missing(&known, &list).is_empty() {
        let links = crate::morpho_blue::links(http, chain).await;
        let ends: Vec<String> = links.iter().flat_map(|l| [l.coll.clone(), l.loan.clone()]).collect::<HashSet<_>>().into_iter().filter(|t| !known.contains_key(t)).collect();
        known.extend(live(&ends));
        known.extend(lending(http, chain, &missing(&known, &ends)).await);
        reach(&mut known, &links);
    }
    let mut last = LAST.lock().unwrap();
    last.retain(|_, x| x.0.elapsed() < KEEP);
    for t in &list {
        match known.get(t) {
            Some(p) => { last.insert((chain, t.clone()), (Instant::now(), *p)); }
            None => if let Some((_, p)) = last.get(&(chain, t.clone())) { known.insert(t.clone(), *p); },
        }
    }
    known.retain(|t, _| want.contains(t));
    known
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_are_reached_over_markets() {
        let l = |c: &str, o: &str, rate| Link { coll: c.into(), loan: o.into(), rate };
        // eth is priced by three markets against usdc, one of them broken; steth only against eth; peso is only ever lent.
        let links = [l("eth", "usdc", 3000.0), l("eth", "usdc", 3010.0), l("eth", "usdc", 9e9), l("steth", "eth", 1.2), l("usdc", "peso", 1400.0), l("x", "y", 2.0), l("bad", "usdc", 0.0)];
        let mut k = HashMap::from([("usdc".to_string(), 1.0)]);
        reach(&mut k, &links);
        assert_eq!(k["eth"], 3010.0);
        assert!((k["steth"] - 3612.0).abs() < 1e-6);
        assert!((k["peso"] - 1.0 / 1400.0).abs() < 1e-12);
        assert!(!k.contains_key("x") && !k.contains_key("y") && !k.contains_key("bad"), "nothing known to start from");
    }

    /// People resell these answers, and DefiLlama's terms do not allow that for its data.
    #[test]
    fn yield_sizes_ask_no_outside_price_service() {
        for (name, code) in [("indexers", include_str!("indexers.rs")), ("morpho_blue", include_str!("morpho_blue.rs")), ("ownrates", include_str!("ownrates.rs")), ("yields", include_str!("yields.rs")), ("pendle", include_str!("pendle.rs")), ("sui/navi", include_str!("sui/navi.rs"))] {
            for no in ["llama.fi", "portfolio::prices("] {
                assert!(!code.contains(no), "{name}.rs uses {no}");
            }
        }
        // On Sui the tools for loans still ask outside; the rates must take the contract's own prices.
        assert!(!include_str!("ownrates.rs").contains("sui::lend::markets("));
        assert!(!include_str!("sui/suilend.rs").split("pub async fn account").next().unwrap().contains("prices(http"));
    }

    /// Live, against DefiLlama only to compare: cargo test own_prices_live -- --ignored --nocapture
    /// TOKENS is a JSON file of [chain, address, rows, size in dollars, symbol].
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn own_prices_live() {
        let http = reqwest::Client::builder().user_agent("btb-rates").build().unwrap();
        crate::rpcpool::refresh(&http).await;
        crate::rpcpool::rank(&http).await;
        let rows: Vec<(i64, String, u32, f64, String)> = serde_json::from_slice(&std::fs::read(std::env::var("TOKENS").unwrap()).unwrap()).unwrap();
        let chains: HashSet<i64> = rows.iter().map(|r| r.0).collect();
        let own: HashMap<i64, HashMap<String, f64>> = futures::future::join_all(chains.iter().map(|c| { let (http, rows) = (&http, &rows); async move { (*c, usd(http, *c, &rows.iter().filter(|r| r.0 == *c).map(|r| r.1.clone()).collect::<Vec<_>>()).await) } })).await.into_iter().collect();
        let other = crate::portfolio::prices(&http, &rows.iter().map(|r| (r.0, r.1.clone())).collect::<Vec<_>>()).await;
        let (mut have, mut all) = (0.0, 0.0);
        for (c, a, _, size, sym) in &rows {
            let (o, d) = (own[c].get(a), other.get(&(*c, a.clone())));
            all += size;
            if o.is_some() { have += size; }
            let off = o.zip(d).map(|(o, d)| (o / d - 1.0) * 100.0);
            if off.is_none_or(|x| x.abs() > 1.0) { println!("LOOK {c} {sym} {a} own {o:?} other {d:?} off {off:?} size {size:.0}"); }
        }
        println!("{} of {} tokens, {:.2}% of the size", rows.iter().filter(|r| own[&r.0].contains_key(&r.1)).count(), rows.len(), have / all * 100.0);
    }
}
