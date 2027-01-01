//! 3F (3f.xyz): shares in borrowed positions of tokenized credit funds (FalconX, mGLO, JAAA, USCC) at a fixed leverage, on
//! Ethereum and Base. A share is no standard vault: it has no coin and no price of its own, only what the position is worth
//! after its debt and how many shares there are. Which ones exist comes from 3F's own list of deployments, so a new one or
//! a new chain appears by itself.
//!
//! To look at only: a wallet must be onboarded by 3F before it can hold a share (docs.3f.xyz, manual deposit), and money
//! goes in and out in rounds a facilitator settles. So nothing is built for it and it never fits `instantOnly`.
//! Memory: at most MOST shares of about 1 KB.

use super::*;

const LIST: &str = "https://docs.3f.xyz/deployments.json";
const MOST: usize = 300;
/// What a share counts its worth in. A position in another coin is left out: its worth would be read wrong.
const USDC: &[(i64, &str)] = &[(1, "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48"), (8453, "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913")];
const HOW: &str = "Not built by BTB. 3F takes deposits only from wallets it has onboarded, in rounds that it settles: app at 3f.xyz, rules at docs.3f.xyz.";
pub(super) const RISK: &str = "Bought with borrowed money: a loss of the fund hits it as many times as the leverage, and the loan can be closed by force. The funds give a new price only now and then, some once a month, so the rate over a few days is not a steady one.";
/// A position smaller than this is a test of 3F's.
const DUST: f64 = 10.0;

static KEPT: LazyLock<RwLock<HashMap<i64, Arc<Chain>>>> = LazyLock::new(Default::default);

/// One share of the list: chain, address, name, symbol, leverage.
#[derive(Debug, PartialEq)]
struct Share {
    chain: i64,
    addr: String,
    name: String,
    symbol: String,
}

fn listed(v: &Value) -> Vec<Share> {
    v["contracts"].as_array().into_iter().flatten().filter(|c| c["kind"] == "PositionManager" && c["layer"] == "proxy").filter_map(|c| {
        let (fund, lev) = (c["integration"]["label"].as_str()?, c["leverage"].as_str()?);
        let addr = c["address"].as_str()?.to_lowercase();
        Some(Share { chain: c["chainId"].as_i64()?, name: clean(&format!("3F {fund} at {lev} leverage")), symbol: clean(c["symbol"].as_str()?), addr }).filter(|s| crate::poolsync::is_addr(&s.addr))
    }).take(MOST).collect()
}

/// Dollars inside and dollars per share, from totalAssets and totalSupply.
fn worth(w: &Words) -> Option<(f64, f64)> {
    let n = |i: usize| w.get(i)?.as_ref().map(|w| u256_f(w, 0));
    let (total, shares) = (n(0)? / 1e6, n(1)? / 1e18);
    (shares > 0.0 && total > 0.0).then(|| (total, total / shares))
}

/// The chains kept, for find_vaults.
pub(super) fn all() -> Vec<(i64, Arc<Chain>)> {
    KEPT.read().unwrap().iter().map(|(c, x)| (*c, x.clone())).collect()
}

pub(super) fn load() {
    if let Some(l) = crate::persist::load::<Vec<(i64, Chain)>>("vaults_3f") {
        *KEPT.write().unwrap() = l.into_iter().map(|(c, x)| (c, Arc::new(x))).collect();
    }
}

/// Reads all of them again. What does not answer keeps its last read, for a day at most.
pub(super) async fn refresh(http: &reqwest::Client) {
    let list = async { http.get(LIST).timeout(Duration::from_secs(25)).send().await.ok()?.error_for_status().ok()?.json::<Value>().await.ok() }.await.map(|v| listed(&v)).unwrap_or_default();
    if list.is_empty() {
        tracing::warn!("3f: no list, keeping the last one");
    }
    for (chain, usdc) in USDC {
        let own: Vec<&Share> = list.iter().filter(|s| s.chain == *chain).collect();
        let old = KEPT.read().unwrap().get(chain).cloned();
        match read(http, *chain, usdc, &own, old.as_deref()).await {
            Some(c) => { KEPT.write().unwrap().insert(*chain, Arc::new(c)); }
            None if old.is_some_and(|c| now() - c.read > DAY) => { KEPT.write().unwrap().remove(chain); }
            None => {}
        }
    }
    let keep: Vec<(i64, Chain)> = all().into_iter().map(|(c, x)| (c, (*x).clone())).collect();
    crate::persist::save("vaults_3f", &keep);
}

async fn read(http: &reqwest::Client, chain: i64, usdc: &str, own: &[&Share], old: Option<&Chain>) -> Option<Chain> {
    if own.is_empty() {
        return None;
    }
    let head = block(http, chain, "latest".into()).await?;
    let before = block(http, chain, format!("0x{:x}", head.0.saturating_sub(20_000))).await?;
    let secs = (head.1 - before.1) as f64 / (head.0 - before.0).max(1) as f64;
    let addrs: Vec<String> = own.iter().map(|s| s.addr.clone()).collect();
    let asks = [("totalAssets()", None), ("totalSupply()", None)];
    let facts = ask_any(http, chain, &addrs, &asks, head.0.saturating_sub(1)).await?;
    let mut c = Chain { read: now(), block_secs: secs, ..Default::default() };
    c.coins.insert(usdc.into(), Coin { symbol: "USDC".into(), dec: 6, ..Default::default() });
    for (s, (total, price)) in own.iter().zip(&facts).filter_map(|(s, w)| Some((s, worth(w)?))).filter(|x| x.1.0 >= DUST) {
        let mut notes = old.and_then(|o| o.vaults.get(&s.addr)).map(|v| v.notes.clone()).unwrap_or_default();
        if notes.last().is_none_or(|n| c.read - n.0 >= 20 * 3600) {
            notes.push((c.read, price));
        }
        notes.retain(|n| c.read - n.0 <= 38 * DAY);
        c.vaults.insert(s.addr.clone(), Vault { coin: usdc.into(), name: s.name.clone(), symbol: s.symbol.clone(), dec: 18, total, price, usd: Some(total), maker: Some("3F".into()), notes, only: Some(HOW.into()), ..Default::default() });
    }
    for days in [7, 30] {
        let need: Vec<String> = c.vaults.iter().filter(|(_, v)| !has_note(v, c.read, days)).map(|x| x.0.clone()).collect();
        if need.is_empty() || !crate::onecall::on(chain) {
            continue;
        }
        let Some(at) = head.0.checked_sub((days as f64 * DAY as f64 / secs.max(0.01)) as u64) else { continue };
        if let Some((r, t)) = ask(http, chain, &need, &asks, Value::Null, at).await {
            for (a, w) in need.iter().zip(&r) {
                if let (Some((_, p)), Some(v)) = (worth(w), c.vaults.get_mut(a)) {
                    v.notes.push((t, p));
                    v.notes.sort_by_key(|n| n.0);
                }
            }
        }
    }
    Some(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_of_3f_is_read() {
        let one = |kind: &str, layer: &str, lev: Value| json!({ "chainId": 1, "address": "0x7495A9331b45908E26bE32D84114f8309520da93", "kind": kind, "layer": layer, "symbol": "FALCONX-5X", "leverage": lev, "integration": { "label": "FalconX" } });
        let l = listed(&json!({ "contracts": [one("PositionManager", "proxy", json!("5x")), one("PositionManager", "implementation", json!("5x")), one("Facility", "proxy", json!("5x")), one("PositionManager", "proxy", Value::Null)] }));
        assert_eq!(l, [Share { chain: 1, addr: "0x7495a9331b45908e26be32d84114f8309520da93".into(), name: "3F FalconX at 5x leverage".into(), symbol: "FALCONX-5X".into() }]);
        assert!(listed(&json!({ "error": 1 })).is_empty() && listed(&json!([])).is_empty());
    }

    #[test]
    fn a_share_is_worth_what_is_left_after_the_debt() {
        let w = |x: u128| Some(word(&x.to_string()));
        assert_eq!(worth(&vec![w(4_140_000_000_000), w(4_000_000_000_000_000_000_000_000)]), Some((4_140_000.0, 1.035)));
        assert_eq!(worth(&vec![w(5), w(0)]), None);
        assert_eq!(worth(&vec![None, w(1)]), None);
        assert_eq!(worth(&vec![]), None);
    }

    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn shares_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::rank(&http).await;
        refresh(&http).await;
        for (c, x) in all() {
            println!("{c}: {} shares, ${:.0}", x.vaults.len(), x.vaults.values().map(|v| v.total).sum::<f64>());
        }
        let a = json!({ "token": "USDC", "sortBy": "tvl", "minTvlUsd": 1000000, "limit": 3 });
        println!("{}", serde_json::to_string_pretty(&find_vaults(a.as_object().unwrap()).await.ok()).unwrap());
        assert!(!all().is_empty());
    }
}
