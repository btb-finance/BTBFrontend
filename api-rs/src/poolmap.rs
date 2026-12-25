//! Pools read with small programs that run inside the node (onecall.rs). `states`: price, tick and liquidity of many
//! pools, 48 bytes back for each. `whole`: every tick of one Uniswap V3 pool with its liquidity, from the pool's own
//! storage in one call. Both give None where a node will not do it or the answer does not add up; the caller then
//! reads the usual way or leaves the figure out.

use crate::onecall::{asm, run, AT};
use serde_json::Value;
use std::time::Duration;

/// Which questions a pool answers.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// slot0() and liquidity().
    V3([u8; 20]),
    /// getReserves().
    V2([u8; 20]),
    /// The pool id, asked at the chain's StateView.
    V4([u8; 32]),
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Tick { sqrt: [u8; 20], tick: i32, liquidity: u128 },
    Reserves(u128, u128),
}

/// Pools in one request. Each costs the node about 10,000 to 30,000 gas and gives back 48 bytes.
const PER_CALL: usize = 500;

/// Reads each list in turn (V3, V2, V4) and stops in time when the gas runs low, so the answer may be shorter than
/// asked. A pool whose calls failed has its mark bits missing.
fn states_code(n3: usize, n2: usize, n4: usize, view: &str) -> Vec<u8> {
    let input = 20 * (n3 + n2) + 32 * n4;
    let base = 0x200;
    let out = (base + input).div_ceil(32) * 32;
    let (two, four) = (base + 20 * n3, base + 20 * (n3 + n2));
    // 0x100: which one, 0x120: where to write. 0 to 0x24 the question, from 0x40 the answers.
    let list = |name: &str, n: usize, body: String| {
        if n == 0 {
            return String::new();
        }
        format!("0 0x100 MSTORE {name}: 1000000 GAS LT @fin JUMPI {body} 0x120 MLOAD 48 ADD 0x120 MSTORE 0x100 MLOAD 1 ADD DUP1 0x100 MSTORE {n} GT @{name} JUMPI ")
    };
    // One question: its mark is 1 when the call worked and said enough.
    let ask = |sel: &str, args: usize, to: &str, at: usize, words: usize, least: usize| format!("{sel} 0xe0 SHL 0 MSTORE {} {at} {args} 0 {to} 200000 STATICCALL {} RETURNDATASIZE GT AND ", 32 * words, 32 * least - 1);
    let tick_word = "0x40 MLOAD 0xffffffffffffffffffffffffffffffffffffffff AND 0x60 MLOAD 0xffffff AND 160 SHL OR SWAP1 184 SHL OR 0x120 MLOAD MSTORE 0x80 MLOAD 128 SHL 0x120 MLOAD 32 ADD MSTORE";
    let addr = |from: usize| format!("0x100 MLOAD 20 MUL {from} ADD MLOAD 96 SHR");
    let v3 = format!("{} {} AND {tick_word}", ask("0x3850c7bd", 4, &addr(base), 0x40, 2, 4), ask("0x1a686502", 4, &addr(base), 0x80, 1, 1));
    let v2 = format!(
        "{} 0x40 MLOAD 0x60 MLOAD OR 128 SHR ISZERO AND 0x40 MLOAD 128 SHL 0x60 MLOAD OR 0x120 MLOAD MSTORE 128 SHL 0x120 MLOAD 32 ADD MSTORE",
        ask("0x0902f1ac", 4, &addr(two), 0x40, 2, 2)
    );
    let id = format!("0x100 MLOAD 32 MUL {four} ADD MLOAD 0xa0 MSTORE ");
    // The id goes in after the selector: the selector's word is written first.
    let ask4 = |sel: &str, at: usize, words: usize, least: usize| {
        format!("{sel} 0xe0 SHL 0 MSTORE 0xa0 MLOAD 4 MSTORE {} {at} 36 0 {view} 200000 STATICCALL {} RETURNDATASIZE GT AND ", 32 * words, 32 * least - 1)
    };
    let v4 = format!("{id} {} {} AND {tick_word}", ask4("0xc815641c", 0x40, 2, 4), ask4("0xfa6793d5", 0x80, 1, 1));
    asm(&format!(
        "{input} @END {base} CODECOPY {out} 0x120 MSTORE {} {} {} fin: {out} 0x120 MLOAD SUB {out} RETURN",
        list("three", n3, v3),
        list("two", n2, v2),
        list("four", n4, v4)
    ))
}

fn state_of(ask: &Ask, b: &[u8]) -> Option<State> {
    let low = u128::from_be_bytes(b[32..48].try_into().ok()?);
    if matches!(ask, Ask::V2(_)) {
        return (low == 1).then_some(State::Reserves(u128::from_be_bytes(b[..16].try_into().ok()?), u128::from_be_bytes(b[16..32].try_into().ok()?)));
    }
    // Byte 8 holds the mark, 9 to 11 the tick, the last 20 the price.
    if b[8] != 1 {
        return None;
    }
    let tick = i32::from_be_bytes([b[9], b[10], b[11], 0]) >> 8;
    Some(State::Tick { sqrt: b[12..32].try_into().ok()?, tick, liquidity: low })
}

/// The state of each pool, in order; None for one that must be asked the usual way.
pub async fn states(http: &reqwest::Client, chain: i64, asks: &[Ask], view: Option<&str>, block: Option<u64>) -> Vec<Option<State>> {
    let mut out = vec![None; asks.len()];
    if asks.is_empty() || !crate::onecall::on(chain) {
        return out;
    }
    let view = view.unwrap_or(AT);
    let parts: Vec<Vec<usize>> = {
        // The program wants the lists one after the other.
        let kind = |i: &usize| match asks[*i] { Ask::V3(_) => 0, Ask::V2(_) => 1, Ask::V4(_) => 2 };
        let mut order: Vec<usize> = (0..asks.len()).collect();
        order.sort_by_key(kind);
        order.chunks(PER_CALL).map(<[usize]>::to_vec).collect()
    };
    let one = |part: Vec<usize>| async move {
        let mut got: Vec<(usize, Option<State>)> = Vec::new();
        // A node with little gas stops early: the rest is asked in a second request, once.
        for _ in 0..2 {
            let left = &part[got.len()..];
            if left.is_empty() {
                break;
            }
            let count = |f: fn(&Ask) -> bool| left.iter().filter(|i| f(&asks[**i])).count();
            let mut code = states_code(count(|a| matches!(a, Ask::V3(_))), count(|a| matches!(a, Ask::V2(_))), count(|a| matches!(a, Ask::V4(_))), view);
            for i in left {
                match &asks[*i] {
                    Ask::V3(a) | Ask::V2(a) => code.extend(a),
                    Ask::V4(id) => code.extend(id),
                }
            }
            let Ok(b) = run(http, chain, AT, &code, Value::Null, block, Duration::from_secs(8)).await else { break };
            if b.len() % 48 != 0 || b.len() / 48 > left.len() {
                break;
            }
            let more: Vec<(usize, Option<State>)> = left.iter().zip(b.chunks(48)).map(|(i, c)| (*i, state_of(&asks[*i], c))).collect();
            got.extend(more);
        }
        got
    };
    use futures::StreamExt;
    let jobs: Vec<futures::future::BoxFuture<'_, _>> = parts.into_iter().map(|p| Box::pin(one(p)) as _).collect();
    let all: Vec<Vec<(usize, Option<State>)>> = futures::stream::iter(jobs).buffered(4).collect().await;
    for (i, s) in all.into_iter().flatten() {
        out[i] = s;
    }
    if out.contains(&None) {
        crate::onecall::fell_back();
    }
    out
}

/// A Uniswap V3 pool's whole book: where liquidity starts and ends.
#[derive(Debug, Clone, PartialEq)]
pub struct Map {
    pub sqrt: f64,
    pub tick: i32,
    pub liquidity: u128,
    /// Each tick in use, lowest first, with the liquidity added when the price rises through it.
    pub ticks: Vec<(i32, i128)>,
}

/// Runs in the place of the pool, so it reads the pool's storage: slot0 in slot 0, liquidity in 4, ticks in 5, their
/// bitmap in 6. Only Uniswap's own V3 pools lie like this.
fn map_code(spacing: i32) -> Vec<u8> {
    let far = 887_272 / spacing / 256 + 1;
    // 0x200: which word of the bitmap, 0x220: the word, 0x240: which bit, 0x260: where to write, 0x280: the word's first tick.
    let first = alloy_primitives::U256::ZERO.wrapping_sub(alloy_primitives::U256::from(far));
    asm(&format!(
        "0 SLOAD 0x300 MSTORE 4 SLOAD 0x320 MSTORE 0x340 0x260 MSTORE 0 0x200 MSTORE
        words: {first} 0x200 MLOAD ADD 0 MSTORE 6 32 MSTORE 64 0 KECCAK SLOAD DUP1 0x220 MSTORE ISZERO @empty JUMPI
          256 {first} 0x200 MLOAD ADD MUL 0x280 MSTORE 0 0x240 MSTORE
          bits: 1 0x220 MLOAD 0x240 MLOAD SHR AND ISZERO @clear JUMPI
            0x280 MLOAD 0x240 MLOAD ADD {spacing} MUL 0 MSTORE 5 32 MSTORE 64 0 KECCAK SLOAD 128 SHR 0 MLOAD 128 SHL OR 0x260 MLOAD MSTORE
            0x260 MLOAD 32 ADD 0x260 MSTORE
          clear: 0x240 MLOAD 1 ADD DUP1 0x240 MSTORE 256 GT @bits JUMPI
        empty: 0x200 MLOAD 1 ADD DUP1 0x200 MSTORE {} GT @words JUMPI
        0x300 0x260 MLOAD SUB 0x300 RETURN",
        2 * far + 1
    ))
}

/// None unless it adds up: the ticks up to the price give the pool's own liquidity, and all of them give zero.
fn map_of(b: &[u8]) -> Option<Map> {
    if b.len() < 64 || b.len() % 32 != 0 {
        return None;
    }
    let sqrt = b[12..32].iter().fold(0.0, |a, x| a * 256.0 + f64::from(*x)) / 2f64.powi(96);
    let tick = i32::from_be_bytes([b[9], b[10], b[11], 0]) >> 8;
    let liquidity = u128::from_be_bytes(b[48..64].try_into().ok()?);
    let ticks: Vec<(i32, i128)> = b[64..].as_chunks::<32>().0.iter().map(|w| (i128::from_be_bytes(w[..16].try_into().unwrap()) as i32, i128::from_be_bytes(w[16..].try_into().unwrap()))).collect();
    let sum = |up_to: i32| ticks.iter().filter(|t| t.0 <= up_to).try_fold(0i128, |a, t| a.checked_add(t.1));
    (sqrt > 0.0 && !ticks.is_empty() && sum(tick)? == i128::try_from(liquidity).ok()? && sum(i32::MAX)? == 0).then_some(Map { sqrt, tick, liquidity, ticks })
}

pub async fn whole(http: &reqwest::Client, chain: i64, pool: &str, spacing: i32, block: Option<u64>) -> Option<Map> {
    if !(1..=16_384).contains(&spacing) || !crate::onecall::on(chain) {
        return None;
    }
    map_of(&run(http, chain, &pool.to_lowercase(), &map_code(spacing), Value::Null, block, Duration::from_secs(10)).await.ok()?)
}

impl Map {
    /// What all positions together hold between two ticks at the price now: (token0, token1) in smallest units.
    pub fn holds(&self, lo: i32, hi: i32) -> (f64, f64) {
        let root = |t: i32| 1.0001f64.powf(f64::from(t) / 2.0);
        let (mut live, mut a0, mut a1) = (0i128, 0.0, 0.0);
        for w in self.ticks.windows(2) {
            live += w[0].1;
            let (a, b) = (w[0].0.max(lo), w[1].0.min(hi));
            if a >= b || live <= 0 {
                continue;
            }
            let (sa, sb) = (root(a), root(b));
            let s = self.sqrt.clamp(sa, sb);
            a0 += live as f64 * (1.0 / s - 1.0 / sb);
            a1 += live as f64 * (s - sa);
        }
        (a0, a1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_are_built() {
        for (a, b, c) in [(1, 0, 0), (0, 1, 0), (0, 0, 1), (300, 100, 100)] {
            assert!(states_code(a, b, c, AT).len() < 1000);
        }
        for s in [1, 10, 60, 200, 16_384] {
            assert!(map_code(s).len() < 500);
        }
    }

    #[test]
    fn a_state_without_its_mark_is_not_believed() {
        let ask = Ask::V3([1; 20]);
        let mut b = [0u8; 48];
        b[31] = 9;
        b[9..12].copy_from_slice(&[0xff, 0xff, 0xfe]);
        b[47] = 7;
        assert_eq!(state_of(&ask, &b), None);
        b[8] = 1;
        let mut sqrt = [0u8; 20];
        sqrt[19] = 9;
        assert_eq!(state_of(&ask, &b), Some(State::Tick { sqrt, tick: -2, liquidity: 7 }));
        assert_eq!(state_of(&Ask::V2([1; 20]), &b), None);
    }

    #[test]
    fn a_map_must_add_up() {
        let word = |hi: i128, lo: i128| [hi.to_be_bytes(), lo.to_be_bytes()].concat();
        let make = |liq: i128, last: i128| [word(0, 1 << 96), word(0, liq), word(-60, 500), word(60, last)].concat();
        let m = map_of(&make(500, -500)).unwrap();
        assert_eq!((m.tick, m.ticks.clone(), m.sqrt), (0, vec![(-60, 500), (60, -500)], 1.0));
        let (a, b) = m.holds(-60, 60);
        assert!((a - b).abs() < 1e-6 && a > 1.0, "{a} {b}");
        assert_eq!(m.holds(60, 120), (0.0, 0.0));
        assert!(map_of(&make(499, -500)).is_none() && map_of(&make(500, -499)).is_none());
    }

    /// Whole books of real pools, checked against the pool's own ticks() and liquidity().
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn maps_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::rank(&http).await;
        let list = [
            (1i64, "0x88e6a0c2ddd26feeb64f039a2c41296fcb3f5640", 10, true),
            (1, "0x8ad599c3a0ff1de082011efddc58f1908eb6e6d8", 60, true),
            (1, "0x3416cf6c708da44db2624d63ea0aaef7113527c6", 1, true),
            (8453, "0xd0b53d9277642d899df5c87a3966a349a798f224", 10, true),
            (42161, "0xc6962004f452be9203591991d15f6b388e09e8d0", 10, true),
            // Pancake keeps its storage in another order: it must not be believed.
            (56, "0x36696169c63e42cd08ce11f5deebbcebae652050", 10, false),
        ];
        for (chain, pool, spacing, uni) in list {
            let v = crate::rpcpool::post(&http, chain, &serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_blockNumber", "params": [] }), Duration::from_secs(8)).await.unwrap();
            let block = Some(u64::from_str_radix(v["result"].as_str().unwrap().trim_start_matches("0x"), 16).unwrap() - 4);
            let t = std::time::Instant::now();
            let m = whole(&http, chain, pool, spacing, block).await;
            let ms = t.elapsed().as_millis();
            let Some(m) = m else {
                println!("{chain} {pool}: no map, {ms} ms");
                assert!(!uni, "{pool}");
                continue;
            };
            assert!(uni);
            let step = m.ticks.len().div_ceil(50);
            let some: Vec<(i32, i128)> = m.ticks.iter().step_by(step).copied().collect();
            let mut calls = vec![(pool.to_string(), crate::launchpads::unhex("0x1a686502"))];
            calls.extend(some.iter().map(|(t, _)| {
                let mut d = crate::launchpads::unhex("0xf30dba93");
                d.extend(alloy_primitives::I256::try_from(*t).unwrap().to_be_bytes::<32>());
                (pool.to_string(), d)
            }));
            let said = crate::positions::mc_usual(&http, chain, &calls, block).await;
            let live = u128::from_be_bytes(said[0].as_ref().unwrap()[16..32].try_into().unwrap());
            let ok = some.iter().zip(&said[1..]).filter(|((_, l), b)| b.as_ref().is_some_and(|b| i128::from_be_bytes(b[48..64].try_into().unwrap()) == *l)).count();
            println!("{chain} {pool}: {} ticks in one call, {ms} ms; liquidity the same {}, {ok} of {} ticks the same", m.ticks.len(), live == m.liquidity, some.len());
            assert!(live == m.liquidity && ok == some.len());
        }
    }
}
