//! Who makes which standard vault, from the lists the projects publish themselves (their own API, or their registry on
//! chain). vaults.rs reads every address given here, so a new vault of these projects appears by itself, also when
//! nobody has put money in lately. vault_makers.txt holds the ones without such a list: each was checked on 2026-12-28
//! against the project's factory, deployment file or public adapter, never by its name alone.
//!
//! IPOR Fusion is a platform where anyone can make a vault. Its API lists all of them on every chain but does not say who
//! runs one, so it proves the platform and never the maker (`platform`). The makers of Fusion vaults in vault_makers.txt
//! are the ones IPOR's own app names as curator (read on 2026-12-31), and four vaults whose shares are all held by TAU
//! Labs' Tokenized Stocks Yield vault. Hastra's come from the deployment files in its public repository.
//!
//! A project that does not answer keeps its last list for a week.

use crate::poolsync::{is_addr, sel, word_addr, word_u};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{LazyLock, RwLock};
use std::time::Duration;

const KEEP: i64 = 7 * 86_400;
const WAIT: Duration = Duration::from_secs(25);
/// More than this from one project is not a list of its own vaults.
const MOST: usize = 3_000;
/// Curvance's registry on Monad.
const CURVANCE: &str = "0x1310f352f1389969ece6741671c4b919523912ff";
/// Dolomite: (chain, the contract that holds all markets).
const DOLOMITE: &[(i64, &str)] = &[(80094, "0x003ca23fd5f0ca87d01f6ec6cd14a8ae60c2b97d"), (1, "0x003ca23fd5f0ca87d01f6ec6cd14a8ae60c2b97d"), (42161, "0x6bd780e7fdf01d77e4d475c821f1e7ae05409072")];

/// Marks a list in KEPT that names the platform and not the maker.
const ON: &str = "on:";

type List = Vec<(i64, String)>;

#[derive(Clone, Default, Serialize, Deserialize)]
struct Kept {
    at: i64,
    list: List,
}

static KEPT: LazyLock<RwLock<HashMap<String, Kept>>> = LazyLock::new(|| RwLock::new(crate::persist::load("vault_makers").unwrap_or_default()));

/// The checked list that comes with the program: chain|maker|addresses.
fn fixed() -> impl Iterator<Item = ((i64, String), String)> {
    include_str!("vault_makers.txt").lines().filter_map(|l| {
        let mut p = l.splitn(3, '|');
        Some((p.next()?.parse::<i64>().ok()?, p.next()?, p.next()?))
    }).flat_map(|(c, m, a)| a.split(' ').map(move |a| ((c, a.to_string()), m.to_string())))
}

/// Every vault known here with its maker. Reads nothing from outside.
pub fn all() -> HashMap<(i64, String), String> {
    let mut m: HashMap<(i64, String), String> = KEPT.read().unwrap().iter().filter(|(p, _)| !p.starts_with(ON)).flat_map(|(p, k)| k.list.iter().map(move |v| (v.clone(), p.clone()))).collect();
    m.extend(fixed());
    m
}

/// The platforms anyone can make a vault on: vault to platform.
pub fn platforms() -> HashMap<(i64, String), String> {
    KEPT.read().unwrap().iter().filter_map(|(p, k)| Some((p.strip_prefix(ON)?, k))).flat_map(|(p, k)| k.list.iter().map(move |v| (v.clone(), p.to_string()))).collect()
}

/// Asks every project again. One that fails keeps what it said before.
pub async fn refresh(http: &reqwest::Client) {
    let get = |url: &'static str| async move { http.get(url).timeout(WAIT).send().await.ok()?.error_for_status().ok()?.json::<Value>().await.ok() };
    let lista = async {
        let mut l = List::new();
        for (name, id) in [("bsc", 56), ("ethereum", 1), ("robinhood", 4663)] {
            let v = http.get("https://api.lista.org/api/moolah/vault/list").query(&[("page", "1"), ("pageSize", "100"), ("chain", name)]).timeout(WAIT).send().await.ok()?.json::<Value>().await.ok()?;
            l.extend(v["data"]["list"].as_array()?.iter().filter_map(|x| Some((id, x["address"].as_str()?.to_string()))));
        }
        Some(l)
    };
    let lagoon = async {
        let q = json!({ "query": "{ vaults(first: 1000, where: { isVisible_eq: true }) { items { address chain { id } } } }" });
        http.post("https://api.lagoon.finance/query").json(&q).timeout(WAIT).send().await.ok()?.json::<Value>().await.ok()
    };
    let (acc, con, t3, emb, ups, lag, lis, cur, sup, ipo) = futures::join!(
        get("https://yield.accountable.capital/api/loan"),
        get("https://apy.api.concrete.xyz/v1/vault:tvl/all"),
        get("https://ecosystem.t3tris.finance/vaults"),
        get("https://vaults.api.prod.ember.so/api/v2/vaults"),
        get("https://api.augustdigital.io/api/v1/tokenized_vault?status=active&load_subaccounts=false&load_snapshots=false"),
        lagoon,
        lista,
        curvance(http),
        get("https://persephone.superform.xyz/v1/supervaults"),
        get("https://api.ipor.io/v2/fusion/vaults"),
    );
    let now = chrono::Utc::now().timestamp();
    let found = [
        ("Accountable", acc.map(|v| accountable(&v))), ("Concrete", con.map(|v| concrete(&v))), ("T3tris", t3.map(|v| t3tris(&v))), ("Ember", emb.map(|v| ember(&v))),
        ("Upshift", ups.map(|v| upshift(&v))), ("Lagoon", lag.map(|v| lagoon_list(&v))), ("Lista", lis), ("Curvance", cur),
        ("Superform", sup.map(|v| superform(&v))), ("on:IPOR Fusion", ipo.map(|v| ipor(&v))),
    ];
    let mut k = KEPT.write().unwrap();
    for (name, l) in found {
        let l: List = l.unwrap_or_default().into_iter().map(|(c, a)| (c, a.to_lowercase())).filter(|(_, a)| is_addr(a)).take(MOST).collect();
        if l.is_empty() {
            tracing::warn!(project = name, "makers: no list, keeping the last one");
        } else {
            k.insert(name.into(), Kept { at: now, list: l });
        }
    }
    k.retain(|_, v| now - v.at < KEEP);
    crate::persist::save("vault_makers", &*k);
}

fn rows(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}
fn pair(chain: Option<i64>, a: &Value) -> Option<(i64, String)> {
    Some((chain?, a.as_str()?.to_string()))
}

fn accountable(v: &Value) -> List {
    rows(&v["items"]).filter_map(|x| pair(x["chain_id"].as_i64(), &x["shares_address"])).collect()
}
fn concrete(v: &Value) -> List {
    v.as_object().into_iter().flatten().filter_map(|(c, l)| Some((c.parse::<i64>().ok()?, l.as_object()?))).flat_map(|(c, l)| l.keys().map(move |a| (c, a.clone()))).collect()
}
/// Anyone can make a vault there: only those T3tris itself has checked.
fn t3tris(v: &Value) -> List {
    rows(v).filter(|x| x["verified"] == true && x["blacklisted"] == false).filter_map(|x| pair(x["chainId"].as_i64(), &x["address"])).collect()
}
fn ember(v: &Value) -> List {
    let id = |c: &str| Some(match c { "ethereum" => 1, "base" => 8453, "arbitrum" => 42161, "bsc" => 56, "monad" => 143, _ => return None });
    rows(v).filter_map(|x| x["detailsByChain"].as_object()).flatten().filter_map(|(c, d)| pair(id(c), &d["address"])).collect()
}
fn upshift(v: &Value) -> List {
    rows(v).filter(|x| x["is_visible"] == true).filter_map(|x| pair(x["chain"].as_i64().filter(|c| *c > 0), &x["address"])).collect()
}
fn lagoon_list(v: &Value) -> List {
    let id = |x: &Value| x.as_i64().or_else(|| x.as_str()?.parse().ok());
    rows(&v["data"]["vaults"]["items"]).filter_map(|x| pair(id(&x["chain"]["id"]), &x["address"])).collect()
}

/// Superform's own SuperVaults. Hidden ones are its tests.
fn superform(v: &Value) -> List {
    rows(&v["supervaults"]).filter(|x| matches!(x["visibility"].as_str(), Some("listed" | "featured"))).filter_map(|x| pair(x["chain_id"].as_str()?.parse().ok(), &x["address"])).collect()
}
fn ipor(v: &Value) -> List {
    rows(&v["vaults"]).filter_map(|x| pair(x["chainId"].as_i64(), &x["address"])).collect()
}

/// The addresses in a returned address[].
fn addresses(b: &[u8]) -> Vec<String> {
    let n = if b.len() >= 64 { word_u(b, 1) as usize } else { 0 };
    (0..n.min((b.len() / 32).saturating_sub(2))).map(|i| word_addr(b, i + 2).to_lowercase()).collect()
}

/// Every market token of Curvance: its registry gives the managers, each manager its tokens. All or nothing.
async fn curvance(http: &reqwest::Client) -> Option<List> {
    let m = crate::positions::mc(http, 143, &[(CURVANCE.into(), sel("marketManagers()"))]).await.pop()??;
    let calls: Vec<_> = addresses(&m).into_iter().map(|a| (a, sel("queryTokensListed()"))).collect();
    let r = crate::positions::mc(http, 143, &calls).await;
    Some(r.into_iter().collect::<Option<Vec<_>>>()?.iter().flat_map(|b| addresses(b)).map(|a| (143, a)).collect())
}

/// Dollar prices from Dolomite's own price contracts, for coins no other source prices: (coin, decimals) to price.
pub async fn dolomite_prices(http: &reqwest::Client, chain: i64, coins: &[(String, u32)]) -> HashMap<String, f64> {
    let Some((_, book)) = DOLOMITE.iter().find(|d| d.0 == chain).filter(|_| !coins.is_empty()) else { return HashMap::new() };
    let with = |f: &str, w: &[u8]| { let mut d = sel(f); d.extend([0u8; 32].iter().take(32 - w.len())); d.extend(w); (book.to_string(), d) };
    let ids: Vec<_> = coins.iter().map(|(a, _)| with("getMarketIdByTokenAddress(address)", &crate::launchpads::unhex(a))).collect();
    let ids = crate::positions::mc(http, chain, &ids).await;
    let have: Vec<(&(String, u32), Vec<u8>)> = coins.iter().zip(ids).filter_map(|(c, i)| Some((c, i?.get(..32)?.to_vec()))).collect();
    let calls: Vec<_> = have.iter().map(|(_, id)| with("getMarketPrice(uint256)", id)).collect();
    let r = crate::positions::mc(http, chain, &calls).await;
    // A price there has 36 decimals less those of the coin.
    have.iter().zip(r).filter_map(|((c, _), b)| Some((c.0.clone(), crate::poolsync::u256_f(b?.get(..32)?, 0) / 10f64.powi(36 - c.1 as i32)))).filter(|x| x.1 > 0.0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checked_list_is_whole() {
        let l: Vec<_> = fixed().collect();
        assert!(l.len() > 100 && l.iter().all(|((_, a), m)| is_addr(a) && *a == a.to_lowercase() && !m.is_empty()));
        assert_eq!(l.len(), l.iter().map(|x| &x.0).collect::<std::collections::HashSet<_>>().len());
        let m = all();
        for (c, a, who) in [(43114, "0x1f04e890063176e7b64be8884fcd26095c4d13fd", "OpenTrade"), (80094, "0xbe939e5afb703e4ff25058a105ca0bf078edee21", "Dolomite"), (100, "0xaf204776c7245bf4147c2612bf6e5972ee483701", "Gnosis"),
            (8453, "0xb05aab0b437a2776f84fae6ead990420be6fe98d", "TAU Labs (628 Labs)"), (8453, "0x91cea5ee73eed4fa2bede28c1f86128d725e523c", "Hastra")] {
            assert_eq!(m.get(&(c, a.to_string())).map(String::as_str), Some(who));
        }
    }

    #[test]
    fn a_platform_is_no_maker() {
        let v = (424242, format!("0x{:040x}", 0xbeef));
        KEPT.write().unwrap().insert("on:Test Platform".into(), Kept { at: 0, list: vec![v.clone()] });
        let (m, p) = (all(), platforms());
        KEPT.write().unwrap().remove("on:Test Platform");
        assert!(!m.contains_key(&v) && p.get(&v).map(String::as_str) == Some("Test Platform"));
    }

    #[test]
    fn the_lists_of_the_projects_are_read() {
        let a = "0x8d3f9f9eb2f5e8b48efbb4074440d1e2a34bc365";
        let one = |c: i64| vec![(c, a.to_string())];
        assert_eq!(accountable(&json!({ "items": [{ "chain_id": 143, "shares_address": a }, { "chain_id": 143, "shares_address": null }] })), one(143));
        assert_eq!(concrete(&json!({ "1": { a: {} }, "x": { a: {} } })), one(1));
        // One nobody checked, and one on the black list, stay out.
        assert_eq!(t3tris(&json!([{ "chainId": 42161, "address": a, "verified": true, "blacklisted": false }, { "chainId": 1, "address": a, "verified": false, "blacklisted": false }, { "chainId": 1, "address": a, "verified": true, "blacklisted": true }])), one(42161));
        assert_eq!(ember(&json!([{ "detailsByChain": { "monad": { "address": a }, "sui": { "address": "0x1" } } }])), one(143));
        assert_eq!(upshift(&json!([{ "chain": 999, "address": a, "is_visible": true }, { "chain": 1, "address": a, "is_visible": false }, { "chain": -1, "address": "So1", "is_visible": true }])), one(999));
        assert_eq!(lagoon_list(&json!({ "data": { "vaults": { "items": [{ "address": a, "chain": { "id": "1" } }] } } })), one(1));
        assert_eq!(superform(&json!({ "supervaults": [{ "chain_id": "8453", "address": a, "visibility": "listed" }, { "chain_id": "56", "address": a, "visibility": "hidden" }, { "chain_id": 1, "address": a, "visibility": "listed" }] })), one(8453));
        assert_eq!(ipor(&json!({ "vaults": [{ "chainId": 747474, "address": a, "name": "TAU Labs best vault" }, { "chainId": null, "address": a }] })), one(747474));
        assert!(superform(&json!({ "error": "x" })).is_empty() && ipor(&json!([])).is_empty());
        let mut b = vec![0u8; 96];
        (b[31], b[63], b[95]) = (32, 1, 7);
        assert_eq!(addresses(&b), [format!("0x{:040x}", 7)]);
        assert!(addresses(&[]).is_empty() && addresses(&b[..64]).is_empty());
    }
}
