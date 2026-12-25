//! One call instead of many: a small program is sent along with an eth_call (state override, never put on chain), runs
//! inside the node, asks the contracts itself and returns only the answers. Everything here is an extra way in front of
//! the usual one: each function returns None (or marks single calls as not answered) when a node will not run it, and
//! the caller then reads as before. ONE_CALL=off switches all of it off.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Where a program stands when it does not take the place of a real contract. Nothing is deployed there.
pub const AT: &str = "0x00000000000000000000000000000000000b7b01";

static RAN: AtomicU64 = AtomicU64::new(0);
static FELL_BACK: AtomicU64 = AtomicU64::new(0);
static ANSWERS: AtomicU64 = AtomicU64::new(0);
/// Chains where no node ran a program, and when that was seen: the usual way is used there for a while.
static QUIET: LazyLock<Mutex<HashMap<i64, Instant>>> = LazyLock::new(Default::default);
const QUIET_FOR: Duration = Duration::from_mins(10);

/// Whether to try programs on this chain now. Not inside `rpcpool::after`, where reads are rewritten for a bundle.
pub fn on(chain: i64) -> bool {
    static OFF: LazyLock<bool> = LazyLock::new(|| std::env::var("ONE_CALL").is_ok_and(|v| v.eq_ignore_ascii_case("off")));
    !*OFF && !crate::rpcpool::is_after() && !QUIET.lock().unwrap().get(&chain).is_some_and(|t| t.elapsed() < QUIET_FOR)
}

/// Counted when a caller goes back to the usual way.
pub fn fell_back() {
    FELL_BACK.fetch_add(1, Ordering::Relaxed);
}

pub fn status() -> Value {
    let quiet: Vec<i64> = QUIET.lock().unwrap().iter().filter(|(_, t)| t.elapsed() < QUIET_FOR).map(|(c, _)| *c).collect();
    json!({ "programsRun": RAN.load(Ordering::Relaxed), "answers": ANSWERS.load(Ordering::Relaxed), "usualWayInstead": FELL_BACK.load(Ordering::Relaxed), "chainsResting": quiet })
}

fn op(w: &str) -> Option<u8> {
    Some(match w {
        "STOP" => 0x00, "ADD" => 0x01, "MUL" => 0x02, "SUB" => 0x03, "DIV" => 0x04, "SDIV" => 0x05, "MOD" => 0x06, "MULMOD" => 0x09, "EXP" => 0x0a, "SIGNEXTEND" => 0x0b,
        "LT" => 0x10, "GT" => 0x11, "SLT" => 0x12, "SGT" => 0x13, "EQ" => 0x14, "ISZERO" => 0x15, "AND" => 0x16, "OR" => 0x17, "XOR" => 0x18, "NOT" => 0x19, "BYTE" => 0x1a,
        "SHL" => 0x1b, "SHR" => 0x1c, "SAR" => 0x1d, "KECCAK" => 0x20, "ADDRESS" => 0x30, "BALANCE" => 0x31, "CALLER" => 0x33, "CALLDATALOAD" => 0x35, "CALLDATASIZE" => 0x36,
        "CALLDATACOPY" => 0x37, "CODECOPY" => 0x39, "RETURNDATASIZE" => 0x3d, "RETURNDATACOPY" => 0x3e, "TIMESTAMP" => 0x42, "NUMBER" => 0x43, "SELFBALANCE" => 0x47,
        "POP" => 0x50, "MLOAD" => 0x51, "MSTORE" => 0x52, "MSTORE8" => 0x53, "SLOAD" => 0x54, "SSTORE" => 0x55, "JUMP" => 0x56, "JUMPI" => 0x57, "GAS" => 0x5a,
        "CALL" => 0xf1, "RETURN" => 0xf3, "STATICCALL" => 0xfa, "REVERT" => 0xfd,
        _ => {
            let (base, n, most) = if let Some(n) = w.strip_prefix("DUP") { (0x7f, n, 16) } else { (0x8f, w.strip_prefix("SWAP")?, 16) };
            let n: u8 = n.parse().ok()?;
            return (1..=most).contains(&n).then(|| base + n);
        }
    })
}

/// Words to EVM code: names of instructions, numbers (decimal or 0x, up to 32 bytes), `label:` and `@label`, where @END is the end of the code (data
/// appended to it starts there). The last word before an instruction is its first argument. Panics on a word it does not
/// know, so every program needs a test that builds it.
pub fn asm(src: &str) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut labels: HashMap<&str, usize> = HashMap::new();
    let mut fix: Vec<(usize, &str)> = Vec::new();
    for w in src.split_whitespace() {
        if let Some(l) = w.strip_suffix(':') {
            assert!(labels.insert(l, out.len()).is_none(), "label {l} twice");
            out.push(0x5b);
        } else if let Some(l) = w.strip_prefix('@') {
            fix.push((out.len() + 1, l));
            out.extend([0x61, 0, 0]);
        } else if let Some(o) = op(w) {
            out.push(o);
        } else {
            let v = match w.strip_prefix("0x") {
                Some(h) => ruint::aliases::U256::from_str_radix(h, 16),
                None => ruint::aliases::U256::from_str_radix(w, 10),
            }
            .unwrap_or_else(|_| panic!("unknown word {w}"));
            let b = v.to_be_bytes::<32>();
            let b = &b[b.iter().position(|x| *x != 0).unwrap_or(31)..];
            out.push(0x5f + b.len() as u8);
            out.extend(b);
        }
    }
    labels.insert("END", out.len());
    for (i, l) in fix {
        let to = *labels.get(l).unwrap_or_else(|| panic!("no label {l}"));
        out[i..i + 2].copy_from_slice(&u16::try_from(to).expect("program too long").to_be_bytes());
    }
    out
}

fn hex(b: &[u8]) -> String {
    b.iter().fold(String::with_capacity(2 * b.len() + 2), |mut s, x| {
        s.push(char::from_digit((x >> 4) as u32, 16).unwrap());
        s.push(char::from_digit((x & 15) as u32, 16).unwrap());
        s
    })
}

#[derive(Debug, PartialEq)]
pub enum Fail {
    /// The node ran it and it ended without an answer (out of gas, revert): smaller parts may pass.
    TooMuch,
    /// No node of the chain ran it.
    NotRun(String),
}

/// Runs `code` in the place of the contract `at` (its storage is then the program's own) and returns its raw answer.
/// `others`: more state overrides by address, as in eth_call. An empty answer counts as not run, so a program always
/// returns at least one byte.
pub async fn run(http: &reqwest::Client, chain: i64, at: &str, code: &[u8], others: Value, block: Option<u64>, timeout: Duration) -> Result<Vec<u8>, Fail> {
    let tag = block.map(|b| format!("0x{b:x}")).unwrap_or_else(|| "latest".into());
    let mut over = if others.is_object() { others } else { json!({}) };
    over[at]["code"] = json!(format!("0x{}", hex(code)));
    let mut ask = json!({ "to": at, "data": "0x" });
    // Monad's nodes give a call about 8M gas unless it says how much it wants.
    if chain == 143 {
        ask["gas"] = json!("0x1c9c380");
    }
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_call", "params": [ask, tag, over] });
    match crate::rpcpool::post_program(http, chain, &body, timeout).await {
        Ok(v) => match v["result"].as_str().filter(|h| h.len() > 2) {
            Some(h) => {
                RAN.fetch_add(1, Ordering::Relaxed);
                Ok(crate::launchpads::unhex(h))
            }
            None => Err(Fail::TooMuch),
        },
        Err(e) => {
            // A past block that nodes no longer keep says nothing about programs.
            if block.is_none() {
                QUIET.lock().unwrap().insert(chain, Instant::now());
            }
            Err(Fail::NotRun(e))
        }
    }
}

/// What one call of `many` answered.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    Yes(Vec<u8>),
    /// The contract itself failed the call.
    No,
    /// Not known: ask it the usual way.
    Open,
}

/// Longest single answer brought back; a longer one is left to the usual way.
const LONGEST: usize = 100_000;

/// Asks each packed call in turn and stops in time when the gas runs low. Answer: how many were asked, then for each
/// one byte (1 worked, 0 failed, 2 used all it was given, 3 answer too long), three bytes length, and the data.
fn many_code(input: usize, cap: u64) -> Vec<u8> {
    let out = (0x100 + input).div_ceil(32) * 32 + 32;
    asm(&format!(
        "{input} @END 0x100 CODECOPY 0x100 0 MSTORE {first} 0x20 MSTORE
        next: {end} 0 MLOAD LT ISZERO @fin JUMPI {need} GAS LT @fin JUMPI
          0 MLOAD MLOAD 96 SHR 0xc0 MSTORE
          0 MLOAD 20 ADD MLOAD 240 SHR DUP1 0xffff EQ @same JUMPI
          DUP1 0x80 MSTORE 0 MLOAD 22 ADD DUP1 0xa0 MSTORE ADD 0 MSTORE @go JUMP
        same: POP 0 MLOAD 22 ADD 0 MSTORE
        go: GAS 0xe0 MSTORE
          0 0 0x80 MLOAD 0xa0 MLOAD 0 0xc0 MLOAD {cap} CALL
          DUP1 @put JUMPI POP {most} GAS 0xe0 MLOAD SUB GT 1 SHL
        put: {LONGEST} RETURNDATASIZE GT @long JUMPI
          248 SHL RETURNDATASIZE 224 SHL OR 0x20 MLOAD MSTORE
          RETURNDATASIZE 0 0x20 MLOAD 4 ADD RETURNDATACOPY
          0x20 MLOAD 4 ADD RETURNDATASIZE ADD 0x20 MSTORE @count JUMP
        long: POP 3 248 SHL 0x20 MLOAD MSTORE 0x20 MLOAD 4 ADD 0x20 MSTORE
        count: 0x40 MLOAD 1 ADD 0x40 MSTORE @next JUMP
        fin: 0x40 MLOAD {out} MSTORE {out} 0x20 MLOAD SUB {out} RETURN",
        first = out + 32,
        end = 0x100 + input,
        need = cap + cap / 50 + 400_000,
        most = cap / 10 * 9,
    ))
}

/// Address, two bytes length and data of each call; data equal to the one before is not sent again.
fn pack(calls: &[(String, Vec<u8>)]) -> Option<Vec<u8>> {
    let mut o = Vec::with_capacity(calls.len() * 60);
    for (i, (to, d)) in calls.iter().enumerate() {
        let a = crate::launchpads::unhex(to);
        if a.len() != 20 || d.len() >= 0xffff {
            return None;
        }
        o.extend(a);
        if i > 0 && calls[i - 1].1 == *d {
            o.extend([0xff, 0xff]);
        } else {
            o.extend((d.len() as u16).to_be_bytes());
            o.extend(d);
        }
    }
    Some(o)
}

/// None when the answer is not whole.
fn unpack(b: &[u8], asked: usize) -> Option<Vec<Said>> {
    let n = u64::from_be_bytes(b.get(24..32)?.try_into().ok()?) as usize;
    let (mut o, mut out) = (32, Vec::with_capacity(n));
    if n > asked {
        return None;
    }
    for _ in 0..n {
        let h = b.get(o..o + 4)?;
        let len = u32::from_be_bytes([0, h[1], h[2], h[3]]) as usize;
        let data = b.get(o + 4..o + 4 + len)?;
        out.push(match h[0] {
            1 => Said::Yes(data.to_vec()),
            0 => Said::No,
            _ => Said::Open,
        });
        o += 4 + len;
    }
    (o == b.len()).then_some(out)
}

async fn part(http: &reqwest::Client, chain: i64, c: &[(String, Vec<u8>)], block: Option<u64>, cap: u64, timeout: Duration) -> Vec<Said> {
    let mut got: Vec<Said> = Vec::with_capacity(c.len());
    let mut step = c.len();
    // Each request that ends early is followed by one for the rest; a part never takes more than eight.
    for _ in 0..8 {
        if got.len() == c.len() {
            break;
        }
        let left = &c[got.len()..][..step.min(c.len() - got.len())];
        let Some(input) = pack(left) else { break };
        let mut code = many_code(input.len(), cap);
        code.extend(input);
        match run(http, chain, AT, &code, Value::Null, block, timeout).await {
            Ok(b) => match unpack(&b, left.len()).filter(|a| !a.is_empty()) {
                Some(a) => got.extend(a),
                None => break,
            },
            Err(Fail::TooMuch) if step > 40 => step = step.div_ceil(4),
            Err(_) => break,
        }
    }
    got.resize(c.len(), Said::Open);
    got
}

/// Many contract calls in few requests, in order, each given at most `cap` gas. Like Multicall3 (real calls, so quoters
/// work; one sees what those before it in the same part changed) but with a fifth of the request text, and one hostile
/// token cannot sink the rest. What it could not settle comes back as Open. `size`: calls per request at most.
pub async fn many(http: &reqwest::Client, chain: i64, calls: &[(String, Vec<u8>)], block: Option<u64>, size: usize, cap: u64, timeout: Duration) -> Vec<Said> {
    if calls.is_empty() || !on(chain) {
        return vec![Said::Open; calls.len()];
    }
    use futures::StreamExt;
    let asks: Vec<futures::future::BoxFuture<'_, Vec<Said>>> = calls.chunks(size.max(1)).map(|c| Box::pin(part(http, chain, c, block, cap, timeout)) as _).collect();
    let parts: Vec<Vec<Said>> = futures::stream::iter(asks).buffered(12).collect().await;
    let out: Vec<Said> = parts.into_iter().flatten().collect();
    ANSWERS.fetch_add(out.iter().filter(|s| **s != Said::Open).count() as u64, Ordering::Relaxed);
    if out.contains(&Said::Open) {
        fell_back();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_become_code() {
        assert_eq!(hex(&asm("1 0x0100 ADD x: @x JUMP DUP1 SWAP16 0")), "6001610100015b6100065680 9f6000".replace(' ', ""));
    }

    #[test]
    fn equal_data_is_sent_once() {
        let a = "0x1111111111111111111111111111111111111111".to_string();
        let p = pack(&[(a.clone(), vec![1, 2, 3]), (a.clone(), vec![1, 2, 3]), (a, vec![])]).unwrap();
        assert_eq!(p.len(), 25 + 22 + 22);
        assert!(pack(&[("0x12".into(), vec![])]).is_none());
    }

    #[test]
    fn a_cut_answer_is_not_believed() {
        let mut b = vec![0u8; 32];
        b[31] = 2;
        b.extend([1, 0, 0, 2, 7, 8, 0, 0, 0, 0]);
        assert_eq!(unpack(&b, 2), Some(vec![Said::Yes(vec![7, 8]), Said::No]));
        assert_eq!(unpack(&b[..b.len() - 1], 2), None);
        assert_eq!(unpack(&b, 1), None);
    }

    /// The same questions through both ways at one block, on every chain that has nodes: no answer may differ.
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn same_as_multicall_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::rank(&http).await;
        let one = |chain: i64| {
            let http = http.clone();
            async move {
                let post = |b: Value| { let http = http.clone(); async move { crate::rpcpool::post(&http, chain, &b, Duration::from_secs(8)).await.ok() } };
                let Some(top) = post(json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_blockNumber", "params": [] })).await.and_then(|v| u64::from_str_radix(v["result"].as_str()?.trim_start_matches("0x"), 16).ok()) else { return (chain, "no node".to_string(), 0) };
                let at = Some(top - 3);
                let mc3 = "0xca11bde05977b3631167028862be2a173976ca11".to_string();
                // Works, fails, has no code, reads the chain: gas coin balance, block number, a selector nobody has.
                let mut calls: Vec<(String, Vec<u8>)> = Vec::new();
                for i in 0..200u8 {
                    let mut d = crate::launchpads::unhex("0x4d2301cc");
                    d.extend([0u8; 31]);
                    d.push(i);
                    calls.push((mc3.clone(), d));
                    calls.push((mc3.clone(), if i % 2 == 0 { crate::launchpads::unhex("0x42cbb15c") } else { vec![i, 1, 2, 3] }));
                    calls.push((format!("0x{:040x}", 0xdead_0000u64 + i as u64), vec![1, 2, 3, 4]));
                }
                let t = Instant::now();
                let new = many(&http, chain, &calls, at, 600, 5_000_000, Duration::from_secs(10)).await;
                let ms = t.elapsed().as_millis();
                let open = new.iter().filter(|s| **s == Said::Open).count();
                let t = Instant::now();
                let mut old = crate::positions::mc_usual(&http, chain, &calls, at).await;
                // Injective and HyperEVM's own node answer block.number with the newest block, whatever block is asked.
                if matches!(chain, 1776 | 999) {
                    (0..calls.len()).filter(|&i| calls[i].1 == [0x42, 0xcb, 0xb1, 0x5c]).for_each(|i| if let Said::Yes(d) = &new[i] { old[i] = Some(d.clone()) });
                }
                let bad = new.iter().zip(&old).filter(|(n, o)| match n { Said::Open => false, Said::Yes(d) if !d.is_empty() => o.as_ref() != Some(d), _ => o.is_some() }).count();
                if let Some(i) = (0..calls.len()).find(|&i| matches!(&new[i], Said::Yes(d) if !d.is_empty() && old[i].as_ref() != Some(d))) {
                    println!("{chain}: call {i}: new {:?}, usual {:?}; usual answered {} in all", new[i], old[i], old.iter().flatten().count());
                }
                // A usual way that answered nothing at all did not run: nothing to compare with.
                let bad = if old.iter().all(Option::is_none) { 0 } else { bad };
                (chain, format!("new {ms} ms, usual {} ms, open {open} of {}, different {bad}", t.elapsed().as_millis(), calls.len()), bad)
            }
        };
        let all = futures::future::join_all(crate::rpcpool::chains().into_iter().map(one)).await;
        all.iter().for_each(|(c, s, _)| println!("{c}: {s}"));
        assert!(all.iter().all(|x| x.2 == 0));
    }
}
