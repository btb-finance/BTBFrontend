//! Every ERC-4626 vault on Arc, found by us on the chain itself: each vault logs Deposit when it issues shares. A wallet's
//! shares are then one round of balanceOf calls, so reading Arc needs no paid index. The history up to a block is built in
//! (data/arc_vaults.json); this server follows the chain from there and keeps its place on disk.

use crate::launchpads::{calldata, T};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

pub const ARC: i64 = 5042;
/// keccak256("Deposit(address,address,uint256,uint256)")
const DEPOSIT: &str = "0xdcbc1c05240f31ff3ad067ef1ee35ce4997762752e3a095284754544f4c709d7";
/// These answer 10,000 blocks of logs at a time, back to the first block. The other Arc nodes allow 100 or prune.
const NODES: [&str; 2] = ["https://rpc.mainnet.arc.io", "https://rpc.quicknode.mainnet.arc.io"];
const SPAN: u64 = 10_000;
const FRESH: Duration = Duration::from_mins(2);

#[derive(Serialize, Deserialize, Clone)]
struct Seen {
    #[serde(rename = "upTo")]
    up_to: u64,
    vaults: BTreeSet<String>,
}

struct Index {
    seen: Seen,
    /// When it last reached the head of the chain.
    at: Option<Instant>,
}

static INDEX: LazyLock<Mutex<Index>> = LazyLock::new(|| {
    let built_in: Seen = serde_json::from_str(include_str!("../data/arc_vaults.json")).expect("data/arc_vaults.json");
    Mutex::new(Index { seen: newest(built_in, crate::persist::load("arc_vaults")), at: None })
});

/// Our place on disk when it is further than the built-in list, and never without a vault the built-in list has.
fn newest(built_in: Seen, kept: Option<Seen>) -> Seen {
    match kept {
        Some(mut k) if k.up_to > built_in.up_to => {
            k.vaults.extend(built_in.vaults);
            k
        }
        _ => built_in,
    }
}

async fn ask(http: &reqwest::Client, method: &str, params: Value) -> Option<Value> {
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    for wait in [0u64, 0, 700, 1500] {
        tokio::time::sleep(Duration::from_millis(wait)).await;
        for u in NODES {
            let Ok(r) = http.post(u).json(&body).timeout(Duration::from_secs(8)).send().await else { continue };
            if let Ok(v) = r.json::<Value>().await && !v["result"].is_null() {
                return Some(v["result"].clone());
            }
        }
    }
    None
}

/// Reads the blocks since last time. Stops where a node does not answer and goes on from there next time.
async fn follow(http: &reqwest::Client, ix: &mut Index) -> Option<()> {
    let head = u64::from_str_radix(ask(http, "eth_blockNumber", json!([])).await?.as_str()?.trim_start_matches("0x"), 16).ok()?.saturating_sub(5);
    let from = ix.seen.up_to;
    while ix.seen.up_to < head {
        let to = (ix.seen.up_to + SPAN).min(head);
        let logs = ask(http, "eth_getLogs", json!([{ "topics": [DEPOSIT], "fromBlock": format!("0x{:x}", ix.seen.up_to + 1), "toBlock": format!("0x{to:x}") }])).await?;
        ix.seen.vaults.extend(logs.as_array()?.iter().filter_map(|l| l["address"].as_str().map(str::to_lowercase)));
        ix.seen.up_to = to;
    }
    if head - from > SPAN / 2 {
        crate::persist::save("arc_vaults", &ix.seen);
    }
    ix.at = Some(Instant::now());
    Some(())
}

/// Catches up in the background, so the first wallet does not wait for it.
pub fn start(http: reqwest::Client) {
    tokio::spawn(async move {
        loop {
            {
                let mut ix = INDEX.lock().await;
                let _ = follow(&http, &mut ix).await;
            }
            tokio::time::sleep(Duration::from_mins(10)).await;
        }
    });
}

/// Every vault share a wallet holds on Arc, with raw balance and decimals; None when not all of them could be asked.
pub async fn held(http: &reqwest::Client, wallet: &str) -> Option<Vec<(String, f64, u32)>> {
    let vaults: Vec<String> = {
        let mut ix = tokio::time::timeout(Duration::from_secs(6), INDEX.lock()).await.ok()?;
        if ix.at.is_none_or(|t| t.elapsed() > FRESH) {
            tokio::time::timeout(Duration::from_secs(8), follow(http, &mut ix)).await.ok()??;
        }
        ix.seen.vaults.iter().cloned().collect()
    };
    // Only the shares held come back; an address the program could not settle sends all of them the usual way.
    let ask = [(wallet.to_lowercase(), vaults)];
    if let Some(r) = crate::held::read(http, ARC, &ask, None, Duration::from_secs(4)).await.and_then(|mut l| l.pop()) && r.got.iter().all(Option::is_some) {
        return Some(ask[0].1.iter().zip(r.got).filter_map(|(v, b)| b.filter(|b| *b > 0).map(|b| (v.clone(), b as f64, 18))).collect());
    }
    let [(_, vaults)] = ask;
    let of = crate::launchpads::unhex(&calldata("balanceOf(address)", &[T::Addr(wallet.into())]));
    let (raw, missed) = crate::missed::trial(crate::positions::mc_balances(http, ARC, &vaults.iter().map(|v| (v.clone(), of.clone())).collect::<Vec<_>>())).await;
    if !missed.is_empty() {
        return None;
    }
    Some(vaults.into_iter().zip(raw).filter_map(|(v, b)| {
        let x = b.filter(|b| b.len() >= 32).map(|b| crate::extra::number(&b))?;
        (x > 0.0).then_some((v, x, 18))
    }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_list_is_whole() {
        let s: Seen = serde_json::from_str(include_str!("../data/arc_vaults.json")).unwrap();
        assert!(s.up_to > 38_000_000 && s.vaults.len() > 10);
        assert!(s.vaults.iter().all(|v| v.len() == 42 && *v == v.to_lowercase()));
        // Vaults seen on 2026-12-24.
        assert!(s.vaults.contains("0xbeeff419ecc98763045e0a26490b62adfb9103c1"));
    }

    #[test]
    fn a_kept_list_never_loses_built_in_vaults() {
        let seen = |n: u64, v: &[&str]| Seen { up_to: n, vaults: v.iter().map(|x| x.to_string()).collect() };
        let s = newest(seen(10, &["a", "b"]), Some(seen(20, &["c"])));
        assert_eq!((s.up_to, s.vaults.len()), (20, 3));
        assert_eq!(newest(seen(10, &["a"]), Some(seen(5, &["z"]))).up_to, 10);
    }

    /// Against the chain: cargo test arcvaults -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn an_empty_wallet_is_read_whole() {
        let http = reqwest::Client::new();
        let l = held(&http, "0x00000000000000000000000000000000abc12345").await.expect("all vaults asked");
        assert!(l.is_empty(), "{l:?}");
        // The dead address holds shares many vaults burn at the start.
        println!("dead: {:?}", held(&http, "0x000000000000000000000000000000000000dead").await.unwrap());
    }
}
