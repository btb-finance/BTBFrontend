//! Who owns every Uniswap V4 position NFT, read from the position managers themselves. V4 has no list of positions by
//! owner, so finding a wallet's positions otherwise needs an outside index, and those run out of credits or go down.
//!
//! Position numbers count up from 1, so all owners are read once in the background, then only the new ones. Four bytes of
//! each owner are kept: enough to find the few numbers worth asking for, and each of those is asked again on chain before
//! it counts. A position moved to another wallet since the last full read is caught by the manager's own count per wallet:
//! when that says there are more than we found, the caller tries its other sources.

use crate::launchpads::{calldata, T};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, RwLock};
use std::time::Duration;

/// (chain, position manager). Unichain's nodes answer a wallet's whole transfer history at once; of Robinhood Chain's
/// only one does, and not always. About 44 MB in all, four bytes for each position.
const MANAGERS: [(i64, &str); 5] = [(4663, "0x58daec3116aae6d93017baaea7749052e8a04fa7"), (5042, "0x6049c9a0e26405c0985f9e3685c87d0ae917f82b"), (1, "0xbd216513d74c8cf14cf4747e6aaa6420ff64ee9e"), (56, "0x7a4a5c919ae2541aed11041a1aeee68f1287f95b"), (8453, "0x7c5f5a4bbd8fd63184577525326123b519429bdc")];
const STEP: usize = 2_000;
/// Where every position manager keeps its owners, how many each wallet holds, and the next number (checked against
/// ownerOf, balanceOf and nextTokenId on all six chains).
const OWNER_SLOT: usize = 2;
const COUNT_SLOT: usize = 3;
const NEXT_SLOT: usize = 8;
const ADDRESS_MASK: &str = "0xffffffffffffffffffffffffffffffffffffffff";

/// How many positions one program looks at: nodes allow different gas and work at different speed. One that allows less
/// stops earlier and says where.
fn reach(chain: i64) -> usize {
    match chain {
        1 => 20_000,
        56 => 5_000,
        5042 => 10_000,
        _ => 40_000,
    }
}

/// What the newest positions said about a wallet.
#[derive(Debug, Clone)]
pub struct Look {
    /// How many it holds in all.
    pub held: u128,
    /// Those found, smallest first.
    pub ids: Vec<u128>,
    /// Everything above this number was looked at.
    down_to: usize,
}
impl Look {
    pub fn whole(&self) -> bool {
        self.ids.len() as u128 >= self.held
    }
}

/// Runs in the place of the position manager and reads its storage: the wallet's count, then owners from number `from`
/// (the newest when None) down, until all are found, `count` were looked at or the gas runs low.
/// Answer: the next number, how many the wallet holds, where it stopped, and the numbers found.
fn look_code(wallet: &str, from: Option<usize>, count: usize) -> Vec<u8> {
    let first = from.map_or("1 SWAP1 SUB".to_string(), |f| format!("POP {f}"));
    crate::onecall::asm(&format!(
        "{wallet} 0 MSTORE {COUNT_SLOT} 32 MSTORE 64 0 KECCAK SLOAD DUP1 0x40 MSTORE 0xe0 MSTORE
        {OWNER_SLOT} 32 MSTORE 0x120 0x60 MSTORE
        {NEXT_SLOT} SLOAD DUP1 0xc0 MSTORE {first}
        DUP1 {count} LT ISZERO @next JUMPI DUP1 {count} SWAP1 SUB 0x80 MSTORE
        next: 0x40 MLOAD ISZERO @end JUMPI DUP1 0x80 MLOAD EQ @end JUMPI GAS 100000 GT @end JUMPI
          DUP1 0 MSTORE 64 0 KECCAK SLOAD {ADDRESS_MASK} AND {wallet} EQ ISZERO @other JUMPI
          DUP1 0x60 MLOAD MSTORE 0x60 MLOAD 32 ADD 0x60 MSTORE 1 0x40 MLOAD SUB 0x40 MSTORE
        other: 1 SWAP1 SUB @next JUMP
        end: 0x100 MSTORE 0xc0 0x60 MLOAD SUB 0xc0 RETURN"
    ))
}

async fn look(http: &reqwest::Client, chain: i64, manager: &str, wallet: &str, from: Option<usize>, count: usize, block: Option<u64>) -> Option<Look> {
    if !crate::onecall::on(chain) {
        return None;
    }
    let b = crate::onecall::run(http, chain, manager, &look_code(wallet, from, count), serde_json::Value::Null, block, Duration::from_secs(6)).await.ok()?;
    let n = |i: usize| b.get(32 * i..32 * i + 32).map(crate::extra::number);
    // A manager without a next number was not read at all.
    if b.len() < 96 || !b.len().is_multiple_of(32) || n(0)? < 1.0 {
        return None;
    }
    let word = |i: usize| u128::from_be_bytes(b[32 * i + 16..32 * i + 32].try_into().unwrap());
    Some(Look { held: word(1), ids: (3..b.len() / 32).rev().map(word).collect(), down_to: word(2) as usize })
}

/// The wallet's count and its newest positions, in one request. None when no node ran it soon.
pub async fn newest(http: &reqwest::Client, chain: i64, manager: &str, wallet: &str, block: Option<u64>) -> Option<Look> {
    let l = tokio::time::timeout(Duration::from_secs(4), look(http, chain, manager, wallet, None, reach(chain) / 2, block)).await.ok().flatten();
    if l.is_none() {
        crate::onecall::fell_back();
    }
    l
}

/// Goes on below what `newest` looked at, three requests at a time, until the wallet's whole count is found.
/// None when that takes longer than `patience`.
pub async fn deeper(http: &reqwest::Client, chain: i64, manager: &str, wallet: &str, l: &Look, block: Option<u64>, patience: Duration) -> Option<Vec<u128>> {
    let all = async {
        let (mut ids, mut left) = (l.ids.clone(), l.down_to);
        let (mut again, mut failed): (Vec<(usize, usize)>, u32) = (Vec::new(), 0);
        while (ids.len() as u128) < l.held {
            let mut wave = std::mem::take(&mut again);
            while wave.len() < 3 && left > 0 {
                let n = reach(chain).min(left);
                wave.push((left, n));
                left -= n;
            }
            if wave.is_empty() {
                return None;
            }
            let got = futures::future::join_all(wave.iter().map(|(from, n)| look(http, chain, manager, wallet, Some(*from), *n, block))).await;
            for ((from, n), r) in wave.into_iter().zip(got) {
                // A part no node answered is asked again as two.
                let Some(r) = r else {
                    failed += 1;
                    if failed > 3 || n < 2 {
                        return None;
                    }
                    again.extend([(from, n / 2), (from - n / 2, n - n / 2)]);
                    continue;
                };
                // Stopped early for want of gas: the rest of that part comes next.
                if r.down_to > from - n && !r.whole() {
                    if r.down_to >= from {
                        return None;
                    }
                    again.push((r.down_to, r.down_to - (from - n)));
                }
                ids.extend(r.ids);
            }
        }
        ids.sort_unstable();
        ids.dedup();
        (ids.len() as u128 >= l.held).then_some(ids)
    };
    let r = tokio::time::timeout(patience, all).await.ok().flatten();
    if r.is_none() {
        crate::onecall::fell_back();
    }
    r
}

/// Reads the kept four bytes of the owners of positions `from` up to but not including `to`, from the manager's storage.
/// Answer: the next number, then the owners as far as the gas went.
fn tags_code(from: usize, to: usize) -> Vec<u8> {
    crate::onecall::asm(&format!(
        "{OWNER_SLOT} 32 MSTORE {NEXT_SLOT} SLOAD 0x60 MSTORE 0x80 0x40 MSTORE {from}
        next: DUP1 {to} EQ @end JUMPI GAS 100000 GT @end JUMPI
          DUP1 0 MSTORE 64 0 KECCAK SLOAD {ADDRESS_MASK} AND DUP1 128 SHR DUP1 ISZERO @low JUMPI
        put: 224 SHL 0x40 MLOAD MSTORE POP 0x40 MLOAD 4 ADD 0x40 MSTORE 1 ADD @next JUMP
        low: POP DUP1 ISZERO ISZERO @put JUMP
        end: 0x60 0x40 MLOAD SUB 0x60 RETURN"
    ))
}

/// The kept four bytes of the owners from position `from` on, at most up to `to`. None when no node ran it, or when
/// some of them asked again with ownerOf say otherwise.
async fn tags(http: &reqwest::Client, chain: i64, manager: &str, from: usize, to: usize, block: Option<u64>) -> Option<Vec<u32>> {
    if from >= to || !crate::onecall::on(chain) {
        return None;
    }
    let b = crate::onecall::run(http, chain, manager, &tags_code(from, to), serde_json::Value::Null, block, Duration::from_secs(10)).await.ok()?;
    if b.len() <= 32 || !b.len().is_multiple_of(4) || crate::extra::number(&b[..32]) < to as f64 {
        return None;
    }
    let l: Vec<u32> = b[32..].as_chunks::<4>().0.iter().map(|x| u32::from_be_bytes(*x)).collect();
    let some: Vec<usize> = (0..4).map(|k| k * (l.len() - 1) / 3).collect();
    let said = owners_of(http, chain, manager, &some.iter().map(|i| (from + i) as u128).collect::<Vec<_>>()).await?;
    some.iter().zip(said).all(|(i, o)| l[*i] == o.map_or(0, |a| tag(&a))).then_some(l)
}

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
    let mut usual = 0;
    while who.len() + 1 < next {
        // Straight from the manager's storage; when that does not work, a few steps the usual way before the next try.
        if usual > 0 {
            usual -= 1;
        } else {
            match tags(http, chain, manager, who.len() + 1, next.min(who.len() + 1 + reach(chain)), None).await {
                Some(l) => {
                    if who.len() / 100_000 < (who.len() + l.len()) / 100_000 {
                        tracing::info!(chain, read = who.len() + l.len(), of = next, "v4 owners");
                    }
                    who.extend(l);
                    tokio::time::sleep(pause).await;
                    continue;
                }
                None => {
                    crate::onecall::fell_back();
                    usual = 5;
                }
            }
        }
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

/// The numbers of the V4 positions a wallet holds now, as far as the kept owners show them: one moved to it since the
/// last full read can be missing, so compare with the manager's count. None when this chain is not read here (yet).
pub async fn ids(http: &reqwest::Client, chain: i64, wallet: &str) -> Option<Vec<u128>> {
    let (_, manager) = MANAGERS.iter().find(|m| m.0 == chain)?;
    let known = OWNERS.read().unwrap().get(&chain).cloned().filter(|o| o.full > 0)?;
    let me = crate::launchpads::unhex(wallet);
    let next = next_id(http, chain, manager).await?;
    // Positions opened since the last look are all asked for.
    let maybe: Vec<u128> = matches(&known.who, tag(&me)).chain((known.who.len() + 1..next).map(|i| i as u128)).collect();
    let owners = owners_of(http, chain, manager, &maybe).await?;
    Some(maybe.into_iter().zip(owners).filter(|(_, o)| o.as_ref().is_some_and(|a| *a == me)).map(|(i, _)| i).collect())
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

    /// Every chain with Uniswap V4: (chain, position manager).
    const ALL: [(i64, &str); 6] = [MANAGERS[0], MANAGERS[1], MANAGERS[2], MANAGERS[3], MANAGERS[4], (130, "0x4529a01c7a0410167c5740c487a8de60232617bf")];

    #[test]
    fn the_programs_build() {
        let w = "0x00000000219ab540356cbb839cbe05303d7705fa";
        assert!(look_code(w, None, 20_000).len() < 400);
        assert!(look_code(w, Some(3_400_000), 40_000).len() < 400);
        assert!(tags_code(1, 3_400_000).len() < 200);
    }

    async fn ask(http: &reqwest::Client, chain: i64, manager: &str, sig: &str, args: &[T], block: Option<u64>) -> Option<Vec<u8>> {
        crate::positions::mc_usual(http, chain, &[(manager.into(), crate::launchpads::unhex(&calldata(sig, args)))], block).await.remove(0)
    }

    /// The storage way against the manager's own answers: cargo test storage_agrees_live -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn storage_agrees_live() {
        let http = &reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::rank(http).await;
        let only: Option<i64> = std::env::var("CHAIN").ok().and_then(|c| c.parse().ok());
        for (chain, m) in ALL.into_iter().filter(|x| only.is_none_or(|o| o == x.0)) {
            let next = next_id(http, chain, m).await.expect("next");
            println!("chain {chain}: {} V4 positions made", next - 1);
            // The kept owners of the newest numbers and of some old ones, every one against ownerOf.
            for from in [1usize, next / 2, next - 2_001] {
                let t = std::time::Instant::now();
                let Some(l) = tags(http, chain, m, from, from + 2_000, None).await else { println!("  tags from {from}: no"); continue };
                let ms = t.elapsed().as_millis();
                let ids: Vec<u128> = (from..from + l.len()).map(|i| i as u128).collect();
                let t = std::time::Instant::now();
                let Some(o) = owners_of(http, chain, m, &ids).await else { println!("  ownerOf gave nothing"); continue };
                let same = l.iter().zip(&o).filter(|(a, b)| **a == b.as_ref().map_or(0, |a| tag(a))).count();
                println!("  tags from {from}: {} in {ms} ms, equal to ownerOf {same}, burned {}, ownerOf took {} ms", l.len(), l.iter().filter(|t| **t == 0).count(), t.elapsed().as_millis());
                assert!(same + 3 >= l.len());
            }
            let n = reach(chain);
            let t = std::time::Instant::now();
            println!("  one step of {n}: {:?} in {} ms", tags(http, chain, m, next - 1 - n, next - 1, None).await.map(|l| l.len()), t.elapsed().as_millis());
            // Wallets: nobody, and the holders of numbers at several depths.
            let mut who = vec!["0x00000000000000000000000000000000deadbee1".to_string()];
            for back in [5, 300, next / 200, next / 50, next / 5] {
                if let Some(b) = ask(http, chain, m, "ownerOf(uint256)", &[T::U((next - 1 - back) as u128)], None).await.filter(|b| b.len() == 32) {
                    who.push(format!("0x{}", b[12..].iter().map(|x| format!("{x:02x}")).collect::<String>()));
                }
            }
            for w in who {
                let t = std::time::Instant::now();
                let Some(l) = newest(http, chain, m, &w, None).await else { println!("  {w}: no answer in {} ms", t.elapsed().as_millis()); continue };
                let first = t.elapsed().as_millis();
                let held = ask(http, chain, m, "balanceOf(address)", &[T::Addr(w.clone())], None).await.map(|b| crate::extra::number(&b));
                let t = std::time::Instant::now();
                let all = if l.whole() { Some(l.ids.clone()) } else { deeper(http, chain, m, &w, &l, None, Duration::from_secs(8)).await };
                let deep = t.elapsed().as_millis();
                let mine = match &all {
                    Some(ids) => { let ids = &ids[..ids.len().min(500)]; owners_of(http, chain, m, ids).await.map(|o| (o.iter().flatten().filter(|a| **a == crate::launchpads::unhex(&w)).count(), ids.len())) }
                    None => None,
                };
                println!("  {w}: holds {} (balanceOf {held:?}), newest {} in {first} ms, all {:?} after {deep} ms more, owner right (of checked) {mine:?}", l.held, l.ids.len(), all.map(|a| a.len()));
            }
        }
    }

    /// The whole list of one chain, then what it says about wallets against the manager's own count.
    /// CHAIN=5042 cargo test whole_list_live -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "asks public nodes for minutes"]
    async fn whole_list_live() {
        let http = &reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::rank(http).await;
        let chain: i64 = std::env::var("CHAIN").ok().and_then(|c| c.parse().ok()).unwrap_or(5042);
        let m = MANAGERS.iter().find(|m| m.0 == chain).unwrap().1;
        let (mut who, t) = (Vec::new(), std::time::Instant::now());
        let mut done = None;
        for _ in 0..5 {
            done = extend(http, chain, m, &mut who, Duration::from_millis(250)).await;
            println!("{chain}: {} owners after {:?}, whole {}", who.len(), t.elapsed(), done.is_some());
            if done.is_some() {
                break;
            }
        }
        assert!(done.is_some());
        let last = who.len();
        OWNERS.write().unwrap().insert(chain, Arc::new(Owners { who, full: 1 }));
        let mut wallets = vec!["0x742a479378f683ed3e52cea5769a2bf7bcfe9de5".to_string()];
        for k in [10, last / 100, last / 20, last / 7, last / 4, last / 3, last / 2, last - 5] {
            if let Some(b) = ask(http, chain, m, "ownerOf(uint256)", &[T::U((last - k) as u128)], None).await.filter(|b| b.len() == 32) {
                wallets.push(format!("0x{}", b[12..].iter().map(|x| format!("{x:02x}")).collect::<String>()));
            }
        }
        wallets.sort();
        wallets.dedup();
        let mut bad = 0;
        for w in wallets {
            let held = ask(http, chain, m, "balanceOf(address)", &[T::Addr(w.clone())], None).await.map_or(-1.0, |b| crate::extra::number(&b));
            let t = std::time::Instant::now();
            let found = ids(http, chain, &w).await.map(|l| l.len());
            println!("  {w}: holds {held}, found {found:?} in {:?}", t.elapsed());
            bad += (found != Some(held as usize)) as u32;
        }
        assert!(bad <= 1, "positions can move while this runs, but not many");
    }
}
