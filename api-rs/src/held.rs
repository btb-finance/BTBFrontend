//! What wallets hold, in one call: a small program (onecall.rs) asks balanceOf inside the node and returns only the
//! tokens held, with the gas coin of each wallet. Each token costs 20 bytes of request and nothing at all in the answer
//! when it is not held. What it could not settle comes back as None and is asked the usual way by the caller.

use crate::onecall::{asm, run, Fail, AT};
use serde_json::Value;
use std::collections::HashMap;
use std::time::Duration;

/// Tokens asked in one request (1,000 was slower on every chain but Polygon); a node that allows little gas answers for the first ones and is asked again for the rest.
const PART: usize = 500;
const WALLETS: usize = 25;
/// Gas one token gets. One that uses all of it is left open.
const CAP: u64 = 300_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Read {
    /// Time of the block that was read, the oldest one when it took several requests.
    pub time: u128,
    pub gas: Option<u128>,
    /// In the order asked. Some(0) also for an address that is no token; None: not known, ask the usual way.
    pub got: Vec<Option<u128>>,
}

/// The program for `nw` wallets and `nt` tokens. Appended to it: the wallets, the tokens (20 bytes each), then for each
/// wallet two bytes count and two bytes for each place in the token table (count 0xffff: all of them in order).
/// Answer: block time, how many were asked, the gas coin of each wallet, then one word for each token held: one byte
/// (1 held, 2 not settled), two bytes wallet, four bytes place in the wallet's list, 128 bits amount.
fn code(nw: usize, nt: usize, input: usize) -> Vec<u8> {
    let m = |a: usize| format!("{a} MLOAD ");
    let st = |a: usize, e: String| format!("{e} {a} MSTORE ");
    let (p, done, j, w, k, n, all, tok, g) = (0x80, 0xa0, 0xc0, 0xe0, 0x100, 0x120, 0x140, 0x160, 0x180);
    const IN: usize = 0x200;
    let (t, jobs) = (IN + 20 * nw, IN + 20 * (nw + nt));
    let o = (IN + input).div_ceil(32) * 32 + 32;
    let up = |a: usize, by: usize| format!("{a} MLOAD {by} ADD {a} MSTORE ");
    let row = |flag: u8, amount: &str| format!("{amount} {} 200 SHL OR {} 232 SHL OR {flag} 248 SHL OR {} MSTORE {}", m(k), m(w), m(p), up(p, 32));
    asm(&[
        format!("{input} @END {IN} CODECOPY 0x70a08231 224 SHL 0 MSTORE {} {} ", st(p, (o + 64).to_string()), st(j, jobs.to_string())),
        format!("coin: {nw} {} LT ISZERO @coins JUMPI {} 20 MUL {IN} ADD MLOAD 96 SHR BALANCE {} MSTORE {} {} @coin JUMP coins: 0 {w} MSTORE ", m(w), m(w), m(p), up(p, 32), up(w, 1)),
        format!("job: {nw} {} LT ISZERO @fin JUMPI {} 20 MUL {IN} ADD MLOAD 96 SHR 4 MSTORE ", m(w), m(w)),
        format!("{} {} {} 0 {k} MSTORE ", st(n, format!("{} MLOAD 240 SHR", m(j))), up(j, 2), st(all, format!("0xffff {} EQ", m(n)))),
        format!("{} ISZERO @tok JUMPI {nt} {n} MSTORE ", m(all)),
        format!("tok: {} {} LT ISZERO @done JUMPI {} GAS LT @fin JUMPI ", m(n), m(k), CAP + CAP / 50 + 200_000),
        format!("{} @plain JUMPI {} 2 MUL {} ADD MLOAD 240 SHR @look JUMP plain: {} look: 20 MUL {t} ADD MLOAD 96 SHR {tok} MSTORE ", m(all), m(k), m(j), m(k)),
        format!("0 0x40 MSTORE GAS {g} MSTORE 0x20 0x40 0x24 0 {} {CAP} STATICCALL @ok JUMPI ", m(tok)),
        format!("{} GAS {} SUB GT @open JUMPI @next JUMP ", CAP / 10 * 9, m(g)),
        format!("ok: 0x20 RETURNDATASIZE LT @next JUMPI 0x20 RETURNDATASIZE GT @open JUMPI 0x40 MLOAD ISZERO @next JUMPI 0x40 MLOAD 128 SHR @open JUMPI {} @next JUMP ", row(1, "0x40 MLOAD")),
        format!("open: {} next: {} {} @tok JUMP ", row(2, "0"), up(k, 1), up(done, 1)),
        format!("done: {} @wide JUMPI {} wide: {} @job JUMP ", m(all), st(j, format!("{} 2 MUL {} ADD", m(n), m(j))), up(w, 1)),
        format!("fin: TIMESTAMP {o} MSTORE {} {o} {} SUB {o} RETURN", st(o + 32, m(done)), m(p)),
    ]
    .concat())
}

fn bytes(a: &str) -> Option<[u8; 20]> {
    crate::launchpads::unhex(a).try_into().ok()
}

/// One request's share: a wallet by its place in `asks`, and which of its tokens.
type Job = (usize, std::ops::Range<usize>);

fn program(asks: &[(String, Vec<String>)], jobs: &[Job]) -> Option<Vec<u8>> {
    let mut place: HashMap<&str, u16> = HashMap::new();
    let (mut wallets, mut table, mut lists) = (Vec::new(), Vec::new(), Vec::new());
    for (w, r) in jobs {
        wallets.extend(bytes(&asks[*w].0)?);
        let mut mine = Vec::with_capacity(r.len());
        for t in &asks[*w].1[r.clone()] {
            let next = u16::try_from(place.len()).ok()?;
            mine.push(match place.entry(t.as_str()) {
                std::collections::hash_map::Entry::Occupied(e) => *e.get(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    table.extend(bytes(t)?);
                    *e.insert(next)
                }
            });
        }
        lists.push(mine);
    }
    let nt = place.len();
    let mut input = wallets;
    input.extend(table);
    for l in lists {
        if l.len() == nt && l.iter().enumerate().all(|(i, x)| i == *x as usize) {
            input.extend([0xff, 0xff]);
        } else {
            input.extend((l.len() as u16).to_be_bytes());
            l.iter().for_each(|x| input.extend(x.to_be_bytes()));
        }
    }
    let mut c = code(jobs.len(), nt, input.len());
    c.extend(input);
    Some(c)
}

struct Answer {
    time: u128,
    asked: usize,
    gas: Vec<u128>,
    /// (wallet, place, amount), amount None when not settled.
    rows: Vec<(usize, usize, Option<u128>)>,
}

/// None when the answer is not whole.
fn parse(b: &[u8], wallets: usize) -> Option<Answer> {
    if b.len() < 32 * (2 + wallets) || !b.len().is_multiple_of(32) {
        return None;
    }
    let w = |i: usize| crate::launchpads::word(b, i);
    let rows = b[32 * (2 + wallets)..]
        .chunks(32)
        .map(|r| {
            let n = |a: usize, z: usize| r[a..z].iter().fold(0usize, |x, y| x << 8 | *y as usize);
            let amount = u128::from_be_bytes(r[16..].try_into().ok()?);
            Some((n(1, 3), n(3, 7), match r[0] { 1 => Some(amount), 2 => None, _ => return None }))
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Answer { time: w(0), asked: w(1) as usize, gas: (0..wallets).map(|i| w(2 + i)).collect(), rows })
}

/// At most PART tokens and WALLETS wallets for each request.
fn split(asks: &[(String, Vec<String>)]) -> Vec<Vec<Job>> {
    let mut out: Vec<Vec<Job>> = vec![vec![]];
    let mut room = PART;
    for (w, (_, tokens)) in asks.iter().enumerate() {
        let mut from = 0;
        loop {
            if room == 0 || out.last().is_some_and(|l| l.len() >= WALLETS) {
                out.push(vec![]);
                room = PART;
            }
            let to = tokens.len().min(from + room);
            out.last_mut().unwrap().push((w, from..to));
            room -= to - from;
            from = to;
            if from >= tokens.len() {
                break;
            }
        }
    }
    out.retain(|l| !l.is_empty());
    out
}

/// The first `n` tokens of these jobs, and the rest.
fn cut(jobs: &[Job], n: usize) -> (Vec<Job>, Vec<Job>) {
    let (mut a, mut b, mut left) = (vec![], vec![], n);
    for (w, r) in jobs {
        let x = r.len().min(left);
        if x > 0 || (r.is_empty() && b.is_empty()) {
            a.push((*w, r.start..r.start + x));
        }
        // A wallet without tokens still has a gas coin to read.
        if x < r.len() || (r.is_empty() && !b.is_empty()) {
            b.push((*w, r.start + x..r.end));
        }
        left -= x;
    }
    (a, b)
}

/// The balances of several wallets, each with its own list of tokens. None when no node ran it.
pub async fn read(http: &reqwest::Client, chain: i64, asks: &[(String, Vec<String>)], block: Option<u64>, timeout: Duration) -> Option<Vec<Read>> {
    if asks.is_empty() || !crate::onecall::on(chain) {
        return None;
    }
    use futures::StreamExt;
    let one = |mut jobs: Vec<Job>| async move {
        let mut done: Vec<(Vec<Job>, Answer)> = Vec::new();
        let mut step = PART;
        for _ in 0..8 {
            if jobs.is_empty() {
                break;
            }
            let (now, later) = cut(&jobs, step);
            let Some(c) = program(asks, &now) else { break };
            match run(http, chain, AT, &c, Value::Null, block, timeout).await {
                Ok(b) => {
                    let total: usize = now.iter().map(|j| j.1.len()).sum();
                    let Some(a) = parse(&b, now.len()).filter(|a| a.asked <= total && (a.asked > 0 || total == 0)) else { break };
                    let (asked, open) = cut(&now, a.asked);
                    jobs = open.into_iter().chain(later).collect();
                    // The answer names wallets by their place in `now`; `asked` may leave out the last ones.
                    let mut whole = now;
                    whole.iter_mut().enumerate().for_each(|(i, j)| j.1.end = asked.get(i).map_or(j.1.start, |x| x.1.end));
                    done.push((whole, a));
                }
                Err(Fail::TooMuch) if step > 40 => step = step.div_ceil(4),
                Err(_) => break,
            }
        }
        done
    };
    let parts: Vec<futures::future::BoxFuture<'_, _>> = split(asks).into_iter().map(|j| Box::pin(one(j)) as _).collect();
    let done: Vec<Vec<(Vec<Job>, Answer)>> = futures::stream::iter(parts).buffered(5).collect().await;
    let mut out: Vec<Read> = asks.iter().map(|a| Read { time: u128::MAX, gas: None, got: vec![None; a.1.len()] }).collect();
    for (jobs, a) in done.into_iter().flatten() {
        for (i, (w, r)) in jobs.iter().enumerate() {
            out[*w].time = out[*w].time.min(a.time);
            out[*w].gas = Some(a.gas[i]);
            out[*w].got[r.clone()].fill(Some(0));
        }
        for (i, at, amount) in a.rows {
            let (w, r) = jobs.get(i)?;
            *out[*w].got[r.clone()].get_mut(at)? = amount;
        }
    }
    if out.iter().all(|r| r.gas.is_none()) {
        crate::onecall::fell_back();
        return None;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(i: usize) -> String {
        format!("0x{i:040x}")
    }

    #[test]
    fn a_request_carries_each_address_once() {
        let tokens: Vec<String> = (1..=500).map(a).collect();
        let own = code(1, 500, 20 + 10_000 + 2).len();
        assert!(own < 600, "{own}");
        let one = program(&[(a(7), tokens.clone())], &[(0, 0..500)]).unwrap();
        assert_eq!(one.len(), own + 20 + 10_000 + 2);
        // Two wallets with other lists share the table.
        let two = program(&[(a(7), tokens[..10].to_vec()), (a(8), tokens[5..12].to_vec())], &[(0, 0..10), (1, 0..7)]).unwrap();
        assert_eq!(two.len(), code(2, 12, 0).len().max(code(2, 12, 40 + 240 + 22 + 16).len()) + 40 + 240 + 22 + 16);
        assert!(program(&[("0x12".into(), vec![])], &[(0, 0..0)]).is_none());
    }

    #[test]
    fn long_lists_are_split_and_go_on_where_they_stopped() {
        let asks = vec![(a(1), vec![a(9); 1300]), (a(2), vec![]), (a(3), vec![a(9); 10])];
        let s = split(&asks);
        assert_eq!(s, vec![vec![(0, 0..500)], vec![(0, 500..1000)], vec![(0, 1000..1300), (1, 0..0), (2, 0..10)]]);
        assert_eq!(cut(&s[2], 305), (vec![(0, 1000..1300), (1, 0..0), (2, 0..5)], vec![(2, 5..10)]));
        assert_eq!(cut(&s[2], 100), (vec![(0, 1000..1100)], vec![(0, 1100..1300), (1, 0..0), (2, 0..10)]));
        assert_eq!(split(&(0..60).map(|i| (a(i), vec![a(1)])).collect::<Vec<_>>()).len(), 3);
    }

    #[test]
    fn a_cut_answer_is_not_believed() {
        let mut b = vec![0u8; 96];
        (b[31], b[63], b[95]) = (9, 3, 5);
        let mut r = vec![0u8; 32];
        (r[0], r[6], r[31]) = (1, 2, 77);
        b.extend(&r);
        r[0] = 2;
        b.extend(&r);
        let x = parse(&b, 1).unwrap();
        assert_eq!((x.time, x.asked, x.gas, x.rows), (9, 3, vec![5], vec![(0, 2, Some(77)), (0, 2, None)]));
        assert!(parse(&b[..100], 1).is_none() && parse(&b[..64], 1).is_none());
    }

    /// Real nodes, one fixed block: the program against Multicall3, for several wallets, with time and request size.
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn same_as_multicall_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::rank(&http).await;
        let ws = ["0xd8da6bf26964af9d7eed9e03e53415d37aa96045", "0x28c6c06298d514db089934071355e5743bf21d60", "0xf977814e90da44bfa03b6295a0616a897441acec"];
        let one = |chain: i64| {
            let http = http.clone();
            async move {
                let list = crate::tokens::token_list(&http, chain).await;
                let tokens: Vec<String> = list.iter().map(|t| t.address.clone()).filter(|t| t != &a(0)).take(1400).collect();
                let ask = serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_blockNumber", "params": [] });
                let Some(top) = crate::rpcpool::post(&http, chain, &ask, Duration::from_secs(8)).await.ok().and_then(|v| u64::from_str_radix(v["result"].as_str()?.trim_start_matches("0x"), 16).ok()) else { return (chain, "no node".into(), 0) };
                let at = Some(top - 3);
                let asks: Vec<(String, Vec<String>)> = ws.iter().map(|w| (w.to_string(), tokens.clone())).collect();
                let up: usize = split(&asks).iter().map(|j| 2 * program(&asks, j).unwrap().len() + 200).sum();
                let t = std::time::Instant::now();
                let Some(new) = read(&http, chain, &asks, at, Duration::from_secs(8)).await else { return (chain, format!("not run ({} tokens)", tokens.len()), 0) };
                let ms = t.elapsed().as_millis();
                let (mut same, mut bad, mut held, mut open, mut old_ms) = (0, 0, 0, 0, 0);
                for (w, r) in ws.iter().zip(&new) {
                    let of = crate::launchpads::unhex(&crate::launchpads::calldata("balanceOf(address)", &[crate::launchpads::T::Addr(w.to_string())]));
                    let mut calls: Vec<(String, Vec<u8>)> = tokens.iter().map(|t| (t.clone(), of.clone())).collect();
                    calls.push(("0xca11bde05977b3631167028862be2a173976ca11".into(), crate::launchpads::unhex(&crate::launchpads::calldata("getEthBalance(address)", &[crate::launchpads::T::Addr(w.to_string())]))));
                    let t = std::time::Instant::now();
                    let (old, missed) = crate::missed::trial(crate::positions::mc_usual(&http, chain, &calls, at)).await;
                    old_ms += t.elapsed().as_millis();
                    if !missed.is_empty() {
                        continue;
                    }
                    for (x, o) in r.got.iter().chain([&r.gas]).zip(&old) {
                        let Some(x) = x else { open += 1; continue };
                        held += (*x > 0) as usize;
                        if *x == o.as_ref().filter(|b| b.len() >= 32).map_or(0, |b| crate::launchpads::word(b, 0)) { same += 1 } else { bad += 1 }
                    }
                }
                (chain, format!("{} tokens x {} wallets: new {ms} ms {} KB up, Multicall3 {old_ms} ms {} KB up; equal {same}, different {bad}, left open {open}, held {held}", tokens.len(), ws.len(), up / 1000, ws.len() * tokens.len() * 448 / 1000), bad)
            }
        };
        use futures::StreamExt;
        let all: Vec<_> = futures::stream::iter([1, 8453, 42161, 10, 56, 137, 43114, 130, 59144, 5000, 999, 324].map(one)).buffered(4).collect().await;
        all.iter().for_each(|x| println!("{}: {}", x.0, x.1));
        assert!(all.iter().all(|x| x.2 == 0));
    }
}
