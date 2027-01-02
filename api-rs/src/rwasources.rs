//! Real world asset tokens read from the project itself, for what CoinGecko's lists leave out: every token on Centrifuge,
//! Hastra's tokens and TownSquare's. rwa.rs joins them to its catalog by address, so nothing is there twice.
//!
//! What a source says is kept with who says it: a price an issuer sets for its own token is no market price, and a size
//! that nobody can check is given as not known. A source that does not answer keeps its last list for a week.
//! Memory: at most MOST tokens a source at about 1 KB each.

use crate::poolsync::{sel, u256_f};
use crate::rwa::{Own, Token};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::{LazyLock, RwLock};
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(25);
const KEEP: i64 = 7 * 86_400;
const MOST: usize = 300;

#[derive(Clone, Default, Serialize, Deserialize)]
struct Kept {
    at: i64,
    list: Vec<Token>,
}
static KEPT: LazyLock<RwLock<HashMap<String, Kept>>> = LazyLock::new(|| RwLock::new(crate::persist::load("rwa_sources").unwrap_or_default()));

/// Asks every source and gives all their tokens, those of a silent source from its last answer.
pub async fn all(http: &reqwest::Client) -> Vec<Token> {
    let found = futures::join!(centrifuge(http), hastra(http), townsquare(http));
    let now = chrono::Utc::now().timestamp();
    let mut k = KEPT.write().unwrap();
    for (name, l) in [("Centrifuge", found.0), ("Hastra", found.1), ("TownSquare", found.2)] {
        match l.filter(|l| !l.is_empty()) {
            Some(list) => { k.insert(name.into(), Kept { at: now, list }); }
            None => tracing::warn!(source = name, "rwa: not read, keeping the last list"),
        }
    }
    k.retain(|_, v| now - v.at < KEEP);
    crate::persist::save("rwa_sources", &*k);
    k.values().flat_map(|v| v.list.iter().cloned()).collect()
}

/// Our name of a chain, or the one the source gives when we have none.
fn chain_of(id: i64, given: &str) -> String {
    match id {
        1 => "ethereum", 10 => "optimism", 56 => "bsc", 143 => "monad", 196 => "x-layer", 999 => "hyperevm", 4663 => "robinhood", 5042 => "arc",
        8453 => "base", 42161 => "arbitrum", 43114 => "avalanche", 57073 => "ink", 98866 => "plume", _ => given,
    }
    .to_string()
}

fn token(symbol: &str, name: &str, kind: &str, issuer: Option<&str>, chains: BTreeMap<String, String>, own: Own) -> Token {
    let first = chains.values().next().map(|a| a.to_lowercase()).unwrap_or_default();
    Token {
        id: format!("own-{}-{first}", symbol.to_lowercase()), name: name.into(), symbol: symbol.into(), types: vec![kind.into()], issuer: issuer.map(String::from),
        market_cap: 0.0, price: None, nav_price: None, total_supply: None, isin: None, nav_feed_address: None, source: Some(own.source.to_lowercase()), change_30d: None, chains, own: Some(own),
    }
}

// ---- Centrifuge ----

const CENTRIFUGE: &str = "https://api.centrifuge.io/";
/// Anyone can open a pool on Centrifuge and set its price. These were checked in Centrifuge's own documentation on
/// 2026-12-31; every other token there is listed as "other" and says that nobody checked it.
const CHECKED: &[(&str, &str)] = &[
    ("0x8c213ee79581ff4984583c6a801e5263418c4b86", "treasury"), ("0xa6233014b9b7aaa74f38fa1977ffc7a89642dc72", "treasury"),
    ("0x5a0f93d040de44e78f251b03c43be9cf317dcf64", "credit"), ("0xaaa0008c8cf3a7dca931adaf04336a5d808c82cc", "credit"),
    ("0x9477724bb54ad5417de8baff29e59df3fb4da74f", "credit"), ("0x9e2679eabff131b8b1b48ff7566140794e0eedc4", "credit"),
    ("0x09b61343097c1f9b159a3ae7151298efd10f0db2", "index-fund"), ("0x9c5c365e764829876243d0b289733b9d2b729685", "index-fund"),
    ("0x4827c7ecce4f07adfe44a97165f06a199e7d2505", "fund"), ("0xc5a9f6edb48160ed9d9fb156a23c39d7140457ee", "fund"), ("0x14733c30d82356e8af53c6589a7ed0566945df2d", "fund"),
];
/// Addresses on chains Centrifuge's API does not list, from its documentation.
const ELSEWHERE: &[(&str, &str, &str)] = &[
    ("deJTRSY", "solana", "DeJXZwShCZYJnRX2ruVASfhUhsC44qPW1pacbxRFuGLR"), ("deJTRSY", "stellar", "CBI7UCH5KGSVQRO5H4SUCZUTZABCITZLRHQQZTWL2TK4RZ72TAR6IHRV"),
    ("deJAAA", "solana", "AAASV2sCaykNGdEQzJ1mMVNfJMsgEtR7PJaqrCuk4bq6"), ("deJAAA", "stellar", "CC64WBDGS6QQP22QTTIACYIXT3WF7BBQEYOQPLTP7GTKYY7PZ74QYGSL"),
    ("HYB", "solana", "HYBiJykc8uzbJAUU8BjuDZePgKXq5NC75bsDKrMFUXnP"), ("SISF", "solana", "SiSFuhiJft6M4YHteRrZF1RSc8Ky6dBVg4kumyX6Hxe"),
    ("deHYB", "stellar", "CCRTH4IJKVIBU6VQLRHFKDQYWXBEBJJXKDFNWVETLKUJJ7U62HBAZOIH"),
];
/// Smaller ones nobody checked are tests and first tries.
const SMALL: f64 = 50_000.0;

async fn centrifuge(http: &reqwest::Client) -> Option<Vec<Token>> {
    let q = json!({ "query": "{ tokens(limit: 500) { totalCount items { symbol name decimals isActive totalIssuance tokenPrice tokenPriceComputedAt tokenInstances(limit: 100) { items { address isActive totalIssuance blockchain { chainId name } } } } } }" });
    let v: Value = http.post(CENTRIFUGE).json(&q).timeout(WAIT).send().await.ok()?.error_for_status().ok()?.json().await.ok()?;
    let mut l = centrifuge_list(&v)?;
    // Whether the token moves freely, asked of the token itself: a transfer between two made up wallets.
    let free = futures::future::join_all(l.iter().map(|t| moves_freely(http, t))).await;
    for (t, f) in l.iter_mut().zip(free) {
        if let Some(o) = &mut t.own {
            (o.kyc, o.how) = match f {
                Some(true) => (Some("The token moves freely between wallets; minting and redeeming is for investors the issuer has approved".into()), Some("On a DEX where a pool exists, or with the issuer after its checks (centrifuge.io)".into())),
                Some(false) => (Some("Approved investors only: the token itself refuses a transfer to a wallet the issuer has not allowed".into()), Some("With the issuer after its checks (centrifuge.io)".into())),
                None => (None, None),
            };
        }
    }
    Some(l)
}

async fn moves_freely(http: &reqwest::Client, t: &Token) -> Option<bool> {
    // The chain with most of it first: the rule can differ from chain to chain (zSMB, 2026-12-31).
    let held = |c: &String| t.own.as_ref().and_then(|o| o.supplies.get(c)).copied().unwrap_or(0.0);
    let mut at: Vec<(&String, &String)> = t.chains.iter().collect();
    at.sort_by(|x, y| held(y.0).total_cmp(&held(x.0)));
    for (c, a) in at {
        let Some(id) = crate::rwa::chain_id_of(c).filter(|c| crate::rpcpool::has_chain(*c)) else { continue };
        let mut d = sel("detectTransferRestriction(address,address,uint256)");
        for w in [0x1111u64, 0x2222, 1] {
            d.extend([0u8; 24]);
            d.extend(w.to_be_bytes());
        }
        if let Some(b) = crate::positions::mc(http, id, &[(a.clone(), d)]).await.pop().flatten().filter(|b| b.len() >= 32) {
            return Some(u256_f(&b, 0) == 0.0);
        }
    }
    None
}

fn number(v: &Value) -> Option<f64> {
    v.as_str().and_then(|s| s.parse().ok()).or_else(|| v.as_f64())
}

/// None when the answer is no list, or only a part of all.
fn centrifuge_list(v: &Value) -> Option<Vec<Token>> {
    let rows = v["data"]["tokens"]["items"].as_array()?;
    if v["data"]["tokens"]["totalCount"].as_u64().is_some_and(|n| n > rows.len() as u64) {
        return None;
    }
    Some(rows.iter().filter_map(|x| {
        let (symbol, name) = (x["symbol"].as_str()?, x["name"].as_str()?);
        let ten = 10f64.powi(x["decimals"].as_i64().filter(|d| (0..=36).contains(d))? as i32);
        let (supply, price) = (number(&x["totalIssuance"])? / ten, number(&x["tokenPrice"])? / 1e18);
        let live: Vec<(String, String, f64)> = x["tokenInstances"]["items"].as_array()?.iter().filter(|i| i["isActive"] != false).filter_map(|i| {
            Some((chain_of(i["blockchain"]["chainId"].as_i64().or_else(|| i["blockchain"]["chainId"].as_str()?.parse().ok())?, i["blockchain"]["name"].as_str()?), i["address"].as_str()?.to_lowercase(), number(&i["totalIssuance"])? / ten))
        }).collect();
        let kind = CHECKED.iter().find(|c| live.iter().any(|l| l.1 == c.0)).map(|c| c.1);
        let low = format!("{symbol} {name}").to_lowercase();
        let test = ["test", "deprecated", "_old", "playground"].iter().any(|w| low.contains(w));
        if x["isActive"] == false || supply * price <= 0.0 || kind.is_none() && (test || supply * price < SMALL) {
            return None;
        }
        let mut chains: BTreeMap<String, String> = live.iter().map(|l| (l.0.clone(), l.1.clone())).collect();
        if kind.is_some() {
            chains.extend(ELSEWHERE.iter().filter(|e| e.0 == symbol).map(|e| (e.1.to_string(), e.2.to_string())));
        }
        let wraps = kind.is_some() && symbol.starts_with("de");
        let note = match (kind, wraps) {
            (None, _) => "Anyone can open a pool on Centrifuge and set its price. BTB has not checked who issues this one or what stands behind it.",
            (_, true) => "The freely moving version of a fund token on Centrifuge: its value also counts in the size of that fund.",
            _ => "The price is the fund's own value per token, not a market price.",
        };
        let us = matches!(symbol, "SPXA" | "deSPXA").then(|| "not offered to US persons, as reported at its launch".to_string());
        let own = Own { source: "Centrifuge".into(), link: "https://centrifuge.io".into(), us, note: Some(note.into()), supplies: live.iter().map(|l| (l.0.clone(), l.2)).collect(), ..Default::default() };
        let mut t = token(symbol, name, kind.unwrap_or("other"), kind.map(|k| if k == "index-fund" { "Centrifuge (Anemoy)" } else { "Centrifuge" }), chains, own);
        (t.nav_price, t.total_supply, t.market_cap) = (Some(price), Some(supply), supply * price);
        Some(t)
    }).take(MOST).collect())
}

// ---- tokens read from their own contracts ----

/// symbol, name, kind, note, chain and address of each.
type Fixed = (&'static str, &'static str, &'static str, &'static str, &'static [(i64, &'static str)]);

/// Supply per chain of every token, and the first answer of `price` in coins with 6 decimals. All or nothing: a chain that
/// did not answer would make the total too small.
async fn read(http: &reqwest::Client, list: &[Fixed], price: Option<&str>) -> Option<Vec<(BTreeMap<String, f64>, Option<f64>)>> {
    let mut out: Vec<(BTreeMap<String, f64>, Option<f64>)> = vec![Default::default(); list.len()];
    let mut by: BTreeMap<i64, Vec<(usize, &str)>> = BTreeMap::new();
    for (i, f) in list.iter().enumerate() {
        f.4.iter().for_each(|(c, a)| by.entry(*c).or_default().push((i, a)));
    }
    for (chain, l) in by {
        let mut calls: Vec<(String, Vec<u8>)> = l.iter().flat_map(|(_, a)| [(a.to_lowercase(), sel("totalSupply()")), (a.to_lowercase(), sel("decimals()"))]).collect();
        if let Some(p) = price {
            // Both have 6 decimals, checked below.
            calls.extend(l.iter().map(|(_, a)| (a.to_lowercase(), crate::ownrates::with_num(p, 1_000_000))));
        }
        let r = crate::positions::mc(http, chain, &calls).await;
        let n = |i: usize| r.get(i)?.as_ref().filter(|b| b.len() >= 32).map(|b| u256_f(b, 0));
        for (k, (i, _)) in l.iter().enumerate() {
            let dec = n(2 * k + 1).filter(|d| *d <= 36.0)?;
            out[*i].0.insert(chain_of(chain, "?"), n(2 * k)? / 10f64.powi(dec as i32));
            if price.is_some() && out[*i].1.is_none() {
                out[*i].1 = Some(n(2 * l.len() + k).filter(|_| dec == 6.0)? / 1e6);
            }
        }
    }
    Some(out)
}

// ---- Hastra ----

/// From the deployment files in github.com/provenance-io/hastra-eth-vault, each read on its chain on 2026-12-31.
const HASTRA: &[Fixed] = &[
    ("wYLDS", "Hastra Wrapped YLDS", "treasury", "Wraps YLDS of Figure, one to one with USDC. Most of it sits inside PRIME, AUTO and SMB, so do not add their sizes to its own.", &[
        (1, "0x6aD038cA6C04e885630851278ca0a856Ad9a66Cc"), (8453, "0x85ADB3Fdc2b052Cd178089DF87B79FBfdafe3cf4"), (43114, "0xDA962f7a0308e9D4F2F60c5Aab94f173C26d1A1D"), (57073, "0xDA962f7a0308e9D4F2F60c5Aab94f173C26d1A1D")]),
    ("PRIME", "Hastra PRIME", "credit", "A share in a pool of US home equity loans from Figure. It holds wYLDS, so its size counts in wYLDS too.", &[
        (1, "0x19ebb35279A16207Ec4ba82799CC64715065F7F6"), (8453, "0x91cea5EE73eEd4fa2bEde28C1f86128D725e523c"), (43114, "0x19ebb35279A16207Ec4ba82799CC64715065F7F6"), (57073, "0x19ebb35279A16207Ec4ba82799CC64715065F7F6")]),
    ("AUTO", "Hastra AUTO", "credit", "A credit pool of Hastra. It holds wYLDS, so its size counts in wYLDS too.", &[
        (1, "0x997E2Efbce91D170B00EA402e35a66C887EE1da9"), (8453, "0xcB7787e319691e0993103929cF7199bF9dFa4Ec8"), (43114, "0xED58fd2cd2c5081C59Da3B179512f3b2137C04C6"), (57073, "0xED58fd2cd2c5081C59Da3B179512f3b2137C04C6")]),
    ("SMB", "Hastra SMB", "credit", "A credit pool of Hastra. It holds wYLDS, so its size counts in wYLDS too.", &[
        (1, "0xBd49537Cc9105E8c1651Ed12b94cD9A3D79Bf3d9"), (8453, "0x3a5a9F459Fe22e7F966B0088E655baa50610c849"), (43114, "0xE661366764d23B3dC52385E63c712Ba89AF5Bc10"), (57073, "0xD75d90cf3a549469D590c8510fA578c63fecFFC9")]),
];
/// The mints on Solana, in the order above. Each one's right to mint is the program address of the program Hastra
/// documents for it, worked out on 2026-12-31.
const HASTRA_SOLANA: [&str; 4] = ["8fr7WGTVFszfyNWRMXj6fRjZZAnDwmXwEpCrtzmUkdih", "3b8X44fLF9ooXaUm3hhSgjpmVs6rZZ3pPoGnGahc3Uu7", "GNE6oDS6jHrfaV3GQVVCCp37fDnT7PiPuewMKBj2bqNm", "Gbnmn7yywbbzmGjWwvwRD2KBWbNxA35CRyaVk3Faou3C"];

async fn hastra(http: &reqwest::Client) -> Option<Vec<Token>> {
    let mut read = read(http, HASTRA, Some("convertToAssets(uint256)")).await?;
    for (r, mint) in read.iter_mut().zip(HASTRA_SOLANA) {
        let v = crate::solana::rpc_any(http, "getTokenSupply", json!([mint])).await.ok()?;
        r.0.insert("solana".into(), v["value"]["uiAmountString"].as_str()?.parse().ok()?);
    }
    Some(hastra_list(read))
}

fn hastra_list(read: Vec<(BTreeMap<String, f64>, Option<f64>)>) -> Vec<Token> {
    HASTRA.iter().zip(HASTRA_SOLANA).zip(read).map(|(((symbol, name, kind, note, at), mint), (supplies, price))| {
        let mut chains: BTreeMap<String, String> = at.iter().map(|(c, a)| (chain_of(*c, "?"), a.to_lowercase())).collect();
        chains.insert("solana".into(), mint.into());
        let supply: f64 = supplies.values().sum();
        let own = Own {
            source: "Hastra".into(), link: "https://hastra.io".into(), supplies, note: Some(note.to_string()),
            kyc: Some("None on the chain to get in. Going back from wYLDS to USDC is a request that Hastra settles after KYC and sanctions checks".into()),
            how: Some("Deposit in the vault (find_vaults with madeBy Hastra), or on a DEX where a pool exists".into()), ..Default::default()
        };
        let mut t = token(symbol, name, kind, Some("Hastra"), chains, own);
        (t.nav_price, t.total_supply, t.market_cap) = (price, Some(supply), supply * price.unwrap_or(0.0));
        t
    }).collect()
}

// ---- TownSquare ----

/// From the contract list in docs.townsq.xyz, 2026-12-31. The other names it speaks of (townAIDC, townMINE, townGOLD,
/// townOIL) are planned and not issued.
const TOWN: &[Fixed] = &[
    ("townREIT", "TownSquare townREIT", "real-estate", "", &[(8453, "0xd58d35857A202d041c3Cf943e07dB1e151bc4D58"), (4663, "0xf7B1A92916C84A95e18C309C04eEd807975D5863"), (143, "0x805710d7A631C03C5cC246DA55985Fef0919Fa59")]),
    ("townBATT", "TownSquare townBATT", "credit", "", &[(8453, "0xB2C1C97274B7FAA1aD544A17163FDC1C6a29EfCB"), (4663, "0x8967227480445eb5F249c167d8f9aF4D1D5539F2")]),
    ("townAIROBO", "TownSquare townAIROBO", "credit", "", &[(8453, "0xdADEbb81A35F62938c20232597cE351F62a32E5A"), (4663, "0x210cc08eb503dfD1d35430cB71b74e635eBf640C")]),
];

async fn townsquare(http: &reqwest::Client) -> Option<Vec<Token>> {
    Some(town_list(read(http, TOWN, None).await?))
}

fn town_list(read: Vec<(BTreeMap<String, f64>, Option<f64>)>) -> Vec<Token> {
    TOWN.iter().zip(read).map(|((symbol, name, kind, _, at), (supplies, _))| {
        let supply = supplies.values().sum();
        let own = Own {
            source: "TownSquare".into(), link: "https://docs.townsq.xyz".into(), supplies, claimed: Some(100.0),
            note: Some("What it is worth is not known. The issuer names a price of $100 a token itself; BTB knows no market for it and found no price on the chain, and the code of the contracts is not published. The supply is read from the chain.".into()),
            kyc: Some("Only institutions and professional investors TownSquare has approved; the token moves only between approved wallets".into()),
            us: Some("excluded: only for investors outside the USA and the Republic of Korea".into()), how: Some("With TownSquare after its checks".into()), ..Default::default()
        };
        let mut t = token(symbol, name, kind, Some("TownSquare"), at.iter().map(|(c, a)| (chain_of(*c, "?"), a.to_lowercase())).collect(), own);
        t.total_supply = Some(supply);
        t
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cf(symbol: &str, name: &str, supply: &str, price: &str, addr: &str) -> Value {
        json!({ "symbol": symbol, "name": name, "decimals": 18, "isActive": true, "totalIssuance": supply, "tokenPrice": price,
            "tokenInstances": { "items": [{ "address": addr, "isActive": true, "totalIssuance": supply, "blockchain": { "chainId": 8453, "name": "base" } }, { "address": addr, "isActive": true, "totalIssuance": "0", "blockchain": { "chainId": 1672, "name": "pharos" } }] } })
    }

    #[test]
    fn centrifuge_is_read_without_its_tests() {
        let other = "0x150e27c944575a5a379e9c662cb116f00d766f5b";
        let rows = [
            cf("deSPXA", "S&P 500 DeFi (Centrifuge)", "2862262007168496999670", "735532128759365348835", "0x9c5C365e764829876243d0b289733B9D2b729685"),
            cf("USHP", "U.S. Home Price", "17531969050133687890405138", "1000700000000000000", other),
            cf("zSMB_OLD", "Zivoe SMB Credit - Deprecated", "100000000000000000000000", "1000000000000000000", other),
            cf("ArkCon", "Arkonix Conservative", "2000000000000000000", "1000000000000000000", other),
            cf("p.two", "Product token", "0", "0", other),
        ];
        let l = centrifuge_list(&json!({ "data": { "tokens": { "totalCount": 5, "items": rows } } })).unwrap();
        assert_eq!(l.iter().map(|t| t.symbol.as_str()).collect::<Vec<_>>(), ["deSPXA", "USHP"]);
        let (d, u) = (&l[0], &l[1]);
        assert!((d.market_cap - 2_105_285.7).abs() < 1.0 && d.types == ["index-fund"] && d.chains.len() == 2 && d.chains["pharos"] == d.chains["base"]);
        assert!(d.own.as_ref().unwrap().us.is_some());
        // Nobody checked it: no issuer, no kind made up, and it says so.
        assert!(u.issuer.is_none() && u.types == ["other"] && u.own.as_ref().unwrap().note.as_ref().unwrap().contains("not checked"));
        // A part of the list, or no list, is no answer.
        assert!(centrifuge_list(&json!({ "data": { "tokens": { "totalCount": 9, "items": [] } } })).is_none());
        assert!(centrifuge_list(&json!({ "errors": [] })).is_none());
    }

    #[test]
    fn a_price_nobody_can_check_makes_no_size() {
        let l = town_list(vec![(BTreeMap::from([("base".to_string(), 1_939_251.58), ("monad".to_string(), 269_854.75)]), None), Default::default(), Default::default()]);
        assert!(l[0].market_cap == 0.0 && l[0].nav_price.is_none() && l[0].price.is_none() && l[0].own.as_ref().unwrap().claimed == Some(100.0));
        assert!((l[0].total_supply.unwrap() - 2_209_106.33).abs() < 0.01 && l[0].chains.len() == 3);
    }

    #[test]
    fn hastra_adds_up_its_chains() {
        let one = (BTreeMap::from([("ethereum".to_string(), 163.0), ("solana".to_string(), 99.0)]), Some(1.0794));
        let l = hastra_list(vec![one.clone(), one.clone(), one.clone(), one]);
        assert!((l[1].market_cap - 262.0 * 1.0794).abs() < 1e-9 && l[1].symbol == "PRIME" && l[1].chains.len() == 5 && l[1].chains["solana"].starts_with("3b8X44"));
    }

    #[test]
    fn the_fixed_lists_are_whole() {
        for f in HASTRA.iter().chain(TOWN) {
            assert!(f.4.iter().all(|(c, a)| crate::poolsync::is_addr(&a.to_lowercase()) && chain_of(*c, "?") != "?"), "{}", f.0);
        }
        assert!(CHECKED.iter().all(|c| crate::poolsync::is_addr(c.0) && c.0 == c.0.to_lowercase()));
    }

    #[tokio::test]
    #[ignore = "asks public nodes and Centrifuge"]
    async fn sources_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::rank(&http).await;
        for (name, l) in [("Centrifuge", centrifuge(&http).await), ("Hastra", hastra(&http).await), ("TownSquare", townsquare(&http).await)] {
            let l = l.unwrap_or_else(|| panic!("{name} not read"));
            println!("{name}: {} tokens, ${:.0}", l.len(), l.iter().map(|t| t.market_cap).sum::<f64>());
            for t in l {
                let o = t.own.unwrap();
                println!("  {} {:?} supply {:?} nav {:?} cap {:.0} {:?} kyc {:?} us {:?}", t.symbol, t.types, t.total_supply, t.nav_price, t.market_cap, o.supplies, o.kyc.map(|k| k.chars().take(24).collect::<String>()), o.us);
            }
        }
    }
}
