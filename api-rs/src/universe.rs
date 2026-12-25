//! Our own list of tokens, read from the exchanges' factories on chain: every token that ever got a pool there. It stands in
//! when the index of what a wallet holds does not answer. It is NOT a whole index: Uniswap V3 and V4 factories cannot list
//! their pools, so a token traded only there is missing, and answers made with it stay marked as incomplete.
//! Built once in the background (about 60 requests on Base), then only new pools are read; kept on disk.

use crate::onecall::{asm, run, AT};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

/// Factories that can list their pools: chain, address, how many, which.
const FACTORIES: &[(i64, &str, &str, &str)] = &[
    (8453, "0x9cb220581b91b0c83223012fe69688b92ad07a76", "allPoolsLength()", "allPools(uint256)"),
    (8453, "0x5e7bb104d84c7cb9b682aac2f3d509f5f406809a", "allPoolsLength()", "allPools(uint256)"),
    (8453, "0x420dd381b31aef6683db6b902084cb0ffece40da", "allPoolsLength()", "allPools(uint256)"),
    (1, "0xc0aee478e3658e2610c5f7a4a2e1777ce9e4f2ac", "allPairsLength()", "allPairs(uint256)"),
];
/// Most tokens kept for a chain: 100,000 take about 10 MB; Base has 29,000 (2026-12-25).
const MOST: usize = 100_000;
const POOLS: u64 = 1_000;

#[derive(Serialize, Deserialize, Default, Clone)]
struct Seen {
    /// Pools read of each factory.
    read: HashMap<String, u64>,
    tokens: Vec<String>,
}

static KNOWN: LazyLock<Mutex<HashMap<i64, Arc<Vec<String>>>>> = LazyLock::new(Default::default);

/// Both tokens of the pools `from..to`. Answer: the pool it stopped at, then two words for each pool.
fn code(factory: &str, which: &str, from: u64, to: u64) -> Vec<u8> {
    let sel = |s: &str| crate::launchpads::selector(s);
    asm(&format!(
        "{from} 0x80 MSTORE 0x1000 0xa0 MSTORE 0x{all} 224 SHL 0 MSTORE 0x{t0} 224 SHL 0x40 MSTORE 0x{t1} 224 SHL 0x60 MSTORE
        next: {to} 0x80 MLOAD LT ISZERO @fin JUMPI 600000 GAS LT @fin JUMPI
          0x80 MLOAD 4 MSTORE 0 0xc0 MSTORE 32 0xc0 36 0 {factory} 200000 STATICCALL POP
          0 0xa0 MLOAD MSTORE 32 0xa0 MLOAD 4 0x40 0xc0 MLOAD 100000 STATICCALL POP
          0 0xa0 MLOAD 32 ADD MSTORE 32 0xa0 MLOAD 32 ADD 4 0x60 0xc0 MLOAD 100000 STATICCALL POP
          0xa0 MLOAD 64 ADD 0xa0 MSTORE 0x80 MLOAD 1 ADD 0x80 MSTORE @next JUMP
        fin: 0x80 MLOAD 0xfe0 MSTORE 0xfe0 0xa0 MLOAD SUB 0xfe0 RETURN",
        all = sel(which),
        t0 = sel("token0()"),
        t1 = sel("token1()"),
    ))
}

async fn part(http: &reqwest::Client, chain: i64, factory: &str, which: &str, from: u64, to: u64) -> Option<(u64, Vec<String>)> {
    let b = run(http, chain, AT, &code(factory, which, from, to), Value::Null, None, Duration::from_secs(8)).await.ok()?;
    let at = crate::launchpads::word(&b, 0) as u64;
    (at > from && at <= to && b.len() as u64 == 32 + 64 * (at - from)).then(|| (at, (1..b.len() / 32).map(|i| crate::launchpads::word_addr(&b, i)).collect()))
}

/// Reads the pools made since last time, five requests at once. Stops at the first gap and goes on from there next time.
async fn follow(http: &reqwest::Client, chain: i64, seen: &mut Seen) -> bool {
    let mut have: HashSet<String> = seen.tokens.iter().cloned().collect();
    let mut whole = true;
    for (_, factory, length, which) in FACTORIES.iter().filter(|f| f.0 == chain) {
        let call = [(factory.to_string(), crate::launchpads::unhex(&crate::launchpads::selector(length)))];
        let (n, _) = crate::missed::trial(crate::positions::mc(http, chain, &call)).await;
        let Some(end) = n.first().cloned().flatten().map(|b| crate::launchpads::word(&b, 0) as u64) else {
            whole = false;
            continue;
        };
        let mut at = seen.read.get(*factory).copied().unwrap_or(0);
        while at < end && seen.tokens.len() < MOST {
            let starts: Vec<u64> = (0..5).map(|i| at + i * POOLS).filter(|s| *s < end).collect();
            let got = futures::future::join_all(starts.iter().map(|&s| part(http, chain, factory, which, s, end.min(s + POOLS)))).await;
            let before = at;
            for (s, g) in starts.into_iter().zip(got) {
                let Some((to, l)) = g.filter(|_| s == at) else { break };
                at = to;
                for t in l {
                    if !t.starts_with("0x000000000000000000000000") && have.insert(t.clone()) {
                        seen.tokens.push(t);
                    }
                }
            }
            seen.read.insert(factory.to_string(), at);
            if at == before {
                whole = false;
                break;
            }
        }
    }
    whole
}

/// Builds the lists in the background, then looks for new pools every six hours (after ten minutes when a part failed).
pub fn start(http: reqwest::Client) {
    let chains: HashSet<i64> = FACTORIES.iter().map(|f| f.0).collect();
    for chain in chains {
        let http = http.clone();
        tokio::spawn(async move {
            let name = format!("own_tokens_{chain}");
            let mut seen: Seen = crate::persist::load(&name).unwrap_or_default();
            // The wallets asked about at the start come first.
            KNOWN.lock().unwrap().insert(chain, Arc::new(seen.tokens.clone()));
            tokio::time::sleep(Duration::from_mins(2)).await;
            loop {
                let before = seen.tokens.len();
                let whole = follow(&http, chain, &mut seen).await;
                if seen.tokens.len() > before {
                    crate::persist::save(&name, &seen);
                    KNOWN.lock().unwrap().insert(chain, Arc::new(seen.tokens.clone()));
                }
                tokio::time::sleep(if whole { Duration::from_hours(6) } else { Duration::from_mins(10) }).await;
            }
        });
    }
}

type Held = (Vec<(String, f64, u32)>, usize);

/// Which of our own tokens a wallet holds, leaving out `known` ones, and how many were asked. None when there is no list
/// for the chain or not all of it was read. All of Base takes about 8 seconds, so the read goes on when the caller stops
/// waiting, and the next read of the wallet finds it done. Kept for an hour, at most 1,000 wallets (under 30 MB when each
/// holds 300 of these tokens; most hold a few).
pub async fn held(http: &reqwest::Client, chain: i64, wallet: &str, known: &HashSet<&str>) -> Option<Held> {
    static KEPT: LazyLock<Mutex<HashMap<(i64, String), (std::time::Instant, Held)>>> = LazyLock::new(Default::default);
    static RUNNING: LazyLock<Mutex<HashSet<(i64, String)>>> = LazyLock::new(Default::default);
    let key = (chain, wallet.to_lowercase());
    if let Some((at, h)) = KEPT.lock().unwrap().get(&key) && at.elapsed() < Duration::from_hours(1) {
        return Some(h.clone());
    }
    if !RUNNING.lock().unwrap().insert(key.clone()) {
        return None;
    }
    let (http, known): (_, HashSet<String>) = (http.clone(), known.iter().map(|k| k.to_string()).collect());
    let read = tokio::spawn(async move {
        let r = held_now(&http, chain, &key.1, &known).await;
        RUNNING.lock().unwrap().remove(&key);
        if let Some(h) = &r {
            let mut k = KEPT.lock().unwrap();
            if k.len() >= 1_000 {
                k.retain(|_, (at, _)| at.elapsed() < Duration::from_mins(10));
                if k.len() >= 1_000 {
                    k.clear();
                }
            }
            k.insert(key, (std::time::Instant::now(), h.clone()));
        }
        r
    });
    read.await.ok().flatten()
}

async fn held_now(http: &reqwest::Client, chain: i64, wallet: &str, known: &HashSet<String>) -> Option<Held> {
    let all = KNOWN.lock().unwrap().get(&chain).cloned().filter(|l| !l.is_empty())?;
    let ask = [(wallet.to_lowercase(), all.iter().filter(|t| !known.contains(t.as_str())).cloned().collect::<Vec<_>>())];
    let r = crate::held::read(http, chain, &ask, None, Duration::from_secs(6)).await?.pop()?;
    let open = r.got.iter().filter(|b| b.is_none()).count();
    // A few broken tokens are normal; a missing part is not.
    if open * 50 > r.got.len() {
        return None;
    }
    let n = r.got.len();
    let [(_, asked)] = ask;
    Some((asked.into_iter().zip(r.got).filter_map(|(t, b)| b.filter(|b| *b > 0).map(|b| (t, b as f64, 18))).collect(), n))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_builds() {
        for (_, f, a, b) in FACTORIES {
            assert!(f.len() == 42 && a.ends_with("Length()") && code(f, b, 0, 1000).len() < 400);
        }
    }

    /// Builds both lists from nothing and reads a wallet against them; tokens of 40 pools are checked one by one.
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn built_from_the_chain_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::rank(&http).await;
        for chain in [1, 8453] {
            let mut seen = Seen::default();
            let t = std::time::Instant::now();
            let whole = follow(&http, chain, &mut seen).await;
            println!("{chain}: {} tokens from {:?} pools in {:?}, whole {whole}", seen.tokens.len(), seen.read.values().collect::<Vec<_>>(), t.elapsed());
            let (_, f, _, which) = FACTORIES.iter().find(|f| f.0 == chain).unwrap();
            let pools = crate::positions::mc_usual(&http, chain, &(0..40u128).map(|i| (f.to_string(), crate::launchpads::unhex(&crate::launchpads::calldata(which, &[crate::launchpads::T::U(i * 20)])))).collect::<Vec<_>>(), None).await;
            let pools: Vec<String> = pools.into_iter().flatten().map(|b| crate::launchpads::word_addr(&b, 0)).collect();
            let q: Vec<(String, Vec<u8>)> = pools.iter().flat_map(|p| ["token0()", "token1()"].map(|s| (p.clone(), crate::launchpads::unhex(&crate::launchpads::selector(s))))).collect();
            let have: HashSet<&String> = seen.tokens.iter().collect();
            let real = crate::positions::mc_usual(&http, chain, &q, None).await;
            let missing = real.iter().flatten().filter(|b| !have.contains(&crate::launchpads::word_addr(b, 0))).count();
            println!("   {} tokens of {} pools asked one by one, {missing} missing in the list", real.iter().flatten().count(), pools.len());
            assert_eq!(missing, 0);
            KNOWN.lock().unwrap().insert(chain, Arc::new(seen.tokens));
            let list = crate::tokens::token_list(&http, chain).await;
            let known: HashSet<&str> = list.iter().map(|t| t.address.as_str()).collect();
            for w in ["0xd8da6bf26964af9d7eed9e03e53415d37aa96045", "0xa6a1f137d07be21a0bf4d15b11d295a09df04d22"] {
                let t = std::time::Instant::now();
                let r = held(&http, chain, w, &known).await;
                let again = std::time::Instant::now();
                assert!(held(&http, chain, w, &known).await.map(|r| r.0.len()) == r.as_ref().map(|r| r.0.len()) && again.elapsed() < Duration::from_millis(50));
                println!("   {w}: held {:?} of {:?} asked, {:?}", r.as_ref().map(|r| r.0.len()), r.as_ref().map(|r| r.1), t.elapsed());
            }
        }
    }
}
