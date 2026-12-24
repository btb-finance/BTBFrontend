//! Who owns every Uniswap V4 position NFT, read from the position managers themselves. V4 has no list of positions by
//! owner, so finding a wallet's positions otherwise needs an outside index, and those run out of credits or go down.
//!
//! Position numbers count up from 1, so all owners are read once in the background, then only the new ones. Four bytes of
//! each owner are kept: enough to find the few numbers worth asking for, and each of those is asked again on chain before
//! it counts. A position moved to another wallet since the last full read is caught by the manager's own count per wallet:
//! when that says there are more than we found, the answer is None and the caller tries its other sources.

use crate::launchpads::{calldata, T};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, RwLock};
use std::time::Duration;

/// (chain, position manager). The nodes of the other V4 chains answer a wallet's whole transfer history at once.
const MANAGERS: [(i64, &str); 4] = [(5042, "0x6049c9a0e26405c0985f9e3685c87d0ae917f82b"), (1, "0xbd216513d74c8cf14cf4747e6aaa6420ff64ee9e"), (56, "0x7a4a5c919ae2541aed11041a1aeee68f1287f95b"), (8453, "0x7c5f5a4bbd8fd63184577525326123b519429bdc")];
const STEP: usize = 2_000;
/// Base and BNB Chain have millions of positions, and few change hands: every three days is enough.
const FULL_EVERY_MS: i64 = 72 * 3_600_000;

#[derive(Default, Clone, Serialize, Deserialize)]
struct Owners {
    /// The first four bytes of the owner of position i + 1; 0 when burned.
    who: Vec<u32>,
    /// When the last full read ended (ms); 0 while the first is still running.
    full: i64,
}

static OWNERS: LazyLock<RwLock<HashMap<i64, Arc<Owners>>>> = LazyLock::new(Default::default);

/// The four bytes kept of an address. Zero is left for burned positions.
fn tag(address: &[u8]) -> u32 {
    match u32::from_be_bytes([address[0], address[1], address[2], address[3]]) {
        0 if address.iter().any(|b| *b != 0) => 1,
        t => t,
    }
}

async fn next_id(http: &reqwest::Client, chain: i64, manager: &str) -> Option<usize> {
    let r = crate::positions::mc(http, chain, &[(manager.into(), crate::launchpads::unhex(&calldata("nextTokenId()", &[])))]).await;
    r[0].as_ref().filter(|b| b.len() >= 32).map(|b| crate::extra::number(b) as usize)
}

/// The owners of positions `ids` (addresses, empty when burned); None when a node left some out.
async fn owners_of(http: &reqwest::Client, chain: i64, manager: &str, ids: &[u128]) -> Option<Vec<Option<Vec<u8>>>> {
    let calls: Vec<(String, Vec<u8>)> = ids.iter().map(|i| (manager.to_string(), crate::launchpads::unhex(&calldata("ownerOf(uint256)", &[T::U(*i)])))).collect();
    let (r, missed) = crate::missed::trial(crate::positions::mc_balances(http, chain, &calls)).await;
    missed.is_empty().then(|| r.into_iter().map(|b| b.filter(|b| b.len() >= 32).map(|b| b[12..32].to_vec())).collect())
}

/// Reads the owners of the positions after `who`'s last, up to the newest.
async fn extend(http: &reqwest::Client, chain: i64, manager: &str, who: &mut Vec<u32>, pause: Duration) -> Option<()> {
    let Some(next) = next_id(http, chain, manager).await else {
        tracing::warn!(chain, "v4 owners: no answer for the newest number");
        return None;
    };
    let mut failed = 0;
    while who.len() + 1 < next {
        let ids: Vec<u128> = (who.len() + 1..next.min(who.len() + 1 + STEP)).map(|i| i as u128).collect();
        match owners_of(http, chain, manager, &ids).await {
            Some(l) => {
                who.extend(l.iter().map(|o| o.as_ref().map_or(0, |a| tag(a))));
                failed = 0;
                if who.len() % 100_000 < STEP {
                    tracing::info!(chain, read = who.len(), of = next, "v4 owners");
                }
            }
            None if failed < 5 => {
                failed += 1;
                tokio::time::sleep(Duration::from_secs(5 * failed)).await;
            }
            None => {
                tracing::warn!(chain, read = who.len(), of = next, "v4 owners: nodes did not answer, going on later");
                return None;
            }
        }
        tokio::time::sleep(pause).await;
    }
    Some(())
}

pub fn start(http: reqwest::Client) {
    for (chain, manager) in MANAGERS {
        let http = http.clone();
        tokio::spawn(async move {
            let name = format!("v4_owners_{chain}");
            if let Some(o) = crate::persist::load::<Owners>(&name) {
                OWNERS.write().unwrap().insert(chain, Arc::new(o));
            }
            loop {
                let mut o = OWNERS.read().unwrap().get(&chain).map(|o| (**o).clone()).unwrap_or_default();
                let (now, first) = (crate::walletcheck::now_ms(), o.full == 0);
                let whole = now - o.full > FULL_EVERY_MS;
                // A first read that broke off goes on where it stopped.
                if whole && o.full > 0 {
                    o.who.clear();
                }
                let done = extend(&http, chain, manager, &mut o.who, Duration::from_millis(250)).await.is_some();
                if done {
                    if whole {
                        o.full = now;
                        crate::persist::save(&name, &o);
                    }
                    OWNERS.write().unwrap().insert(chain, Arc::new(o));
                } else if first {
                    crate::persist::save(&name, &o);
                    OWNERS.write().unwrap().insert(chain, Arc::new(o));
                }
                // Broken off: go on soon, not in ten minutes.
                tokio::time::sleep(Duration::from_mins(if done { 10 } else { 1 })).await;
            }
        });
    }
}

/// The numbers of all `held` V4 positions of a wallet. None when they were not all found, or this chain is not read here.
pub async fn ids(http: &reqwest::Client, chain: i64, wallet: &str, held: u128) -> Option<Vec<u128>> {
    let (_, manager) = MANAGERS.iter().find(|m| m.0 == chain)?;
    let known = OWNERS.read().unwrap().get(&chain).cloned().filter(|o| o.full > 0)?;
    let me = crate::launchpads::unhex(wallet);
    let next = next_id(http, chain, manager).await?;
    // Positions opened since the last look are all asked for.
    let maybe: Vec<u128> = matches(&known.who, tag(&me)).chain((known.who.len() + 1..next).map(|i| i as u128)).collect();
    let owners = owners_of(http, chain, manager, &maybe).await?;
    let ids: Vec<u128> = maybe.into_iter().zip(owners).filter(|(_, o)| o.as_ref().is_some_and(|a| *a == me)).map(|(i, _)| i).collect();
    (ids.len() as u128 >= held).then_some(ids)
}

fn matches(who: &[u32], tag: u32) -> impl Iterator<Item = u128> + '_ {
    who.iter().enumerate().filter(move |(_, t)| **t == tag).map(|(i, _)| i as u128 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_start_at_one_and_burned_ones_match_nobody() {
        let a = crate::launchpads::unhex("0xa8bfefa4b36d7c25440878ffbe24e4ebab37776e");
        let low = crate::launchpads::unhex("0x00000000219ab540356cbb839cbe05303d7705fa");
        let who = [tag(&a), 0, tag(&low), tag(&a)];
        assert_eq!(matches(&who, tag(&a)).collect::<Vec<_>>(), [1, 4]);
        // An address that starts with zeros is not taken for a burned position.
        assert_eq!(matches(&who, tag(&low)).collect::<Vec<_>>(), [3]);
        assert_eq!(tag(&[0; 20]), 0);
    }

    /// Against the chain: cargo test owner_batches -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn owner_batches_are_whole() {
        let http = reqwest::Client::new();
        for (chain, manager) in MANAGERS {
            let t = std::time::Instant::now();
            println!("{chain} next {:?} in {:?}", next_id(&http, chain, manager).await, t.elapsed());
            for size in [300usize, 2_000] {
                let t = std::time::Instant::now();
                let ids: Vec<u128> = (1..=size as u128).collect();
                let r = owners_of(&http, chain, manager, &ids).await;
                println!("{chain} {size} {:?} in {:?}", r.map(|l| l.iter().flatten().count()), t.elapsed());
            }
        }
    }
}
