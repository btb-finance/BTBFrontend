//! A wallet's V3 style positions, and the ones staked in Aero's gauges, read by one program inside the node: it asks
//! the position managers, factories, pools and gauges itself and brings back their raw answers, closed positions left
//! out. What the numbers mean is worked out here exactly as for the usual way, so both give the same Pos. A program
//! that runs out of gas says where it stopped and the next one goes on there. A position with a part missing is
//! returned without its pool, and `enrich` then reads it as before.

use super::*;
use crate::onecall::{asm, run, Fail, AT};

// Memory: single words, the input of a call, answers that only parts are kept of, the wallets, and then the output.
const P: usize = 0x00;
const ID: usize = 0x20;
const N: usize = 0x40;
const I: usize = 0x60;
const W: usize = 0x80;
const M: usize = 0xa0;
const F: usize = 0xc0;
const OWN: usize = 0xe0;
const POOL: usize = 0x100;
const GAUGE: usize = 0x120;
const FLOOR: usize = 0x140;
const K: usize = 0x160;
const P0: usize = 0x180;
const BAL: usize = 0x1a0;
const INPUT: usize = 0x200;
const TICK: usize = 0x300;
const STAKED: usize = 0x400;
const WALLETS: usize = 0x2000;

/// Words of one position in the answer: 0 which one, 1 to 12 positions(), 13 pool, 14 to 16 slot0() or globalState(),
/// 17 fee(), 18 and 19 fee growth, 20 and 21 fee growth outside the lower tick, 22 and 23 the upper, 24 gauge, 25 earned.
const ROW: usize = 26;
/// What was read of a position.
const HAS_POOL: u8 = 1;
const HAS_PRICE: u8 = 2;
const HAS_FEE: u8 = 4;
const HAS_GROWTH: u8 = 8 | 16;
const HAS_TICKS: u8 = 32 | 64;
const HAS_EARNED: u8 = 128;
/// Rows that are no position: the manager did not answer for this wallet, or it holds more than `MOST`.
const NOT_ANSWERED: u8 = 0xf0;
const TOO_MANY: u8 = 0xf1;
/// Most position NFTs one wallet's list on one manager is followed for, open or closed: closed ones cost little here.
const MOST: usize = 10_000;
/// When `held` stops asking and says what is left.
const PATIENCE: Duration = Duration::from_secs(12);
/// Staked positions read per wallet and gauge.
const MOST_STAKED: usize = 200;
/// Gas a program leaves unused, enough to finish what it is at.
const KEEP: u64 = 2_500_000;

pub(crate) fn ld(a: usize) -> String {
    format!("{a} MLOAD")
}
/// A read of `to`, with its input built at `input`. Leaves 1 when it worked and brought at least `least` words, else 0.
pub(crate) fn ask_at(input: usize, gas: u64, to: &str, sig: &str, args: &[&str], out: &str, words: usize, least: usize) -> String {
    let put: String = args.iter().enumerate().map(|(i, a)| format!("{a} {} MSTORE ", input + 4 + 32 * i)).collect();
    format!("0x{} 0xe0 SHL {input} MSTORE {put} {} {out} {} {input} {to} {gas} STATICCALL RETURNDATASIZE {} LT AND", selector(sig).trim_prefix("0x"), 32 * words, 4 + 32 * args.len(), 32 * least - 1)
}
fn ask(to: &str, sig: &str, args: &[&str], out: &str, words: usize) -> String {
    ask_at(INPUT, 1_000_000, to, sig, args, out, words, words)
}
/// Where word `k` of the row being written stands.
fn at(k: usize) -> String {
    format!("{P} MLOAD {} ADD", 32 * k)
}
fn val(k: usize) -> String {
    format!("{} MLOAD", at(k))
}
/// Remembers in F whether the read before it worked.
fn flag(bit: u8) -> String {
    format!("{bit} MUL {F} MLOAD OR {F} MSTORE")
}

/// Words of positions() that matter: token0, liquidity, tokensOwed0 and 1, tickLower, and how many there are.
fn fields(l: Layout) -> (usize, usize, [usize; 2], usize, usize) {
    match l {
        Layout::V3 | Layout::Slip => (2, 7, [10, 11], 5, 12),
        Layout::Compact => (0, 5, [8, 9], 3, 10),
        Layout::Algebra => (2, 6, [9, 10], 4, 11),
    }
}

/// Reads position ID into the row at P and counts it. `s`: ending of its labels; goes on at done{s}, or at bad{s} when the
/// manager does not answer. `closed`: also closed ones.
fn position(d: &Dex, s: &str, closed: bool, more: &str) -> String {
    let (t0, liq, owed, tick, words) = fields(d.layout);
    let id = ld(ID);
    let pool = ld(POOL);
    let field = |k: usize| val(1 + k);
    let (a, b, c) = (field(t0), field(t0 + 1), field(t0 + 2));
    let find = match d.layout {
        Layout::Algebra => ask(d.factory, "poolByPair(address,address)", &[&a, &b], &at(13), 1),
        Layout::Slip | Layout::Compact => ask(d.factory, "getPool(address,address,int24)", &[&a, &b, &c], &at(13), 1),
        Layout::V3 => ask(d.factory, "getPool(address,address,uint24)", &[&a, &b, &c], &at(13), 1),
    };
    let algebra = d.layout == Layout::Algebra;
    let price = if algebra { ask(&pool, "globalState()", &[], &at(14), 3) } else { ask(&pool, "slot0()", &[], &at(14), 2) };
    let fee = if algebra { "0".into() } else { ask(&pool, "fee()", &[], &at(17), 1) };
    let (g0, g1) = if algebra { ("totalFeeGrowth0Token()", "totalFeeGrowth1Token()") } else { ("feeGrowthGlobal0X128()", "feeGrowthGlobal1X128()") };
    let ticks: String = if d.layout == Layout::Compact {
        String::new()
    } else {
        let (o0, o1) = outside(d.layout);
        (0..2)
            .map(|k| {
                format!(
                    "{} {} {} {} MSTORE {} {} MSTORE ",
                    ask(&pool, "ticks(int24)", &[&field(tick + k)], &TICK.to_string(), o1 + 1),
                    flag(32 << k),
                    ld(TICK + 32 * o0),
                    at(20 + 2 * k),
                    ld(TICK + 32 * o1),
                    at(21 + 2 * k)
                )
            })
            .collect()
    };
    let skip = if closed { String::new() } else { format!("{} {} OR {} OR ISZERO @done{s} JUMPI", field(liq), field(owed[0]), field(owed[1])) };
    format!(
        "{} ISZERO @bad{s} JUMPI {skip} 0 {F} MSTORE
        {find} ISZERO @put{s} JUMPI {} {POOL} MSTORE {pool} ISZERO @put{s} JUMPI 1 {}
        {price} {} {fee} {} {} {} {} {} {ticks}
        put{s}: {more} {F} MLOAD {} @done{s} JUMP",
        ask(d.npm, "positions(uint256)", &[&id], &at(1), words),
        val(13),
        flag(HAS_POOL),
        flag(HAS_PRICE),
        flag(HAS_FEE),
        ask(&pool, g0, &[], &at(18), 1),
        flag(8),
        ask(&pool, g1, &[], &at(19), 1),
        flag(16),
        put_row(),
    )
}

/// Ends the row at P; what it holds (F or a row that is no position) is on the stack.
fn put_row() -> String {
    format!("232 SHL {M} MLOAD 248 SHL OR {W} MLOAD 240 SHL OR {ID} MLOAD OR {} MSTORE {} {P} MSTORE", at(0), at(ROW))
}

/// Start of a program: wallets into memory, where the output goes, and the gas below which it stops: what is left after
/// `budget`, so no node works on one request for too long.
fn start(wallets: usize, budget: u64) -> (String, usize) {
    let out = WALLETS + (20 * wallets).div_ceil(32) * 32 + 32;
    let s = format!(
        "{} @END {WALLETS} CODECOPY {} {P} MSTORE {KEEP} {FLOOR} MSTORE
        {} GAS GT ISZERO @small JUMPI {budget} GAS SUB {FLOOR} MSTORE small:",
        20 * wallets,
        out + 128,
        budget + KEEP,
    );
    (s, out)
}
/// End of a program: whether it finished (0), stopped (1) or could not read its source (2) with N above that, and where
/// it was.
fn finish(out: usize) -> String {
    format!(
        "0 @end JUMP broken: 2 @end JUMP stop: 1
        end: {N} MLOAD 64 SHL OR {out} MSTORE {M} MLOAD {} MSTORE {W} MLOAD {} MSTORE {I} MLOAD {} MSTORE {out} {P} MLOAD SUB {out} RETURN",
        out + 32,
        out + 64,
        out + 96
    )
}
fn wallet() -> String {
    format!("{W} MLOAD 20 MUL {WALLETS} ADD MLOAD 96 SHR {OWN} MSTORE")
}
fn low_gas() -> String {
    format!("{FLOOR} MLOAD GAS LT @stop JUMPI")
}
fn add_one(a: usize) -> String {
    format!("{a} MLOAD 1 ADD {a} MSTORE")
}

/// Positions the wallets hold themselves on `dexes`, from (dex, wallet, index) on.
fn held_code(dexes: &[&Dex], wallets: usize, from: (usize, usize, usize), budget: u64) -> Vec<u8> {
    let (mut s, out) = start(wallets, budget);
    s += &format!(" {} {W} MSTORE {} {I} MSTORE ", from.1, from.2);
    for (m, d) in dexes.iter().enumerate().skip(from.0) {
        let e = format!("_{m}");
        s += &format!(
            "{m} {M} MSTORE
            wal{e}: {} {} {} ISZERO @bad{e} JUMPI {} {N} MSTORE
              {MOST} {N} MLOAD GT ISZERO @few{e} JUMPI {N} MLOAD {ID} MSTORE {MOST} {N} MSTORE {TOO_MANY} {}
            few{e}: {N} MLOAD {I} MLOAD LT ISZERO @next{e} JUMPI {}
              {} ISZERO @bad{e} JUMPI
              {}
            done{e}: {} @few{e} JUMP
            bad{e}: {NOT_ANSWERED} {}
            next{e}: 0 {I} MSTORE {} {wallets} {W} MLOAD LT @wal{e} JUMPI 0 {W} MSTORE ",
            low_gas(),
            wallet(),
            ask(d.npm, "balanceOf(address)", &[&ld(OWN)], &BAL.to_string(), 1),
            ld(BAL),
            put_row(),
            low_gas(),
            ask(d.npm, "tokenOfOwnerByIndex(address,uint256)", &[&ld(OWN), &ld(I)], &ID.to_string(), 1),
            position(d, &e, false, ""),
            add_one(I),
            put_row(),
            add_one(W),
        );
    }
    asm(&(s + &finish(out)))
}

/// Positions the wallets staked in the gauges of an Aero factory's pools, walking every pool from number `from` on.
fn staked_code(d: &Dex, wallets: usize, from: usize, budget: u64) -> Vec<u8> {
    let (s, out) = start(wallets, budget);
    let gauge = ld(GAUGE);
    let earned = format!("{gauge} {} MSTORE {} {}", at(24), ask(&gauge, "earned(address,uint256[])", &[&ld(OWN), "64", "1", &ld(ID)], &at(25), 1), flag(HAS_EARNED));
    asm(&format!(
        "{s} {from} {I} MSTORE {} ISZERO @broken JUMPI
        pool: {N} MLOAD {I} MLOAD LT ISZERO @all JUMPI {P} MLOAD {P0} MSTORE {}
          {} ISZERO @broken JUMPI
          {} ISZERO @next JUMPI {gauge} ISZERO @next JUMPI
          0 {W} MSTORE
          wal: {} {} ISZERO @other JUMPI
            {MOST_STAKED} {} GT @broken JUMPI 0 {K} MSTORE
            one: {} {K} MLOAD LT ISZERO @other JUMPI {FLOOR} MLOAD GAS LT @back JUMPI
              {K} MLOAD 32 MUL {} ADD MLOAD {ID} MSTORE
              {}
            bad: @broken JUMP
            done: {} @one JUMP
          other: {} {wallets} {W} MLOAD LT @wal JUMPI
        next: {} @pool JUMP
        back: {P0} MLOAD {P} MSTORE @stop JUMP
        all: {}",
        ask(d.factory, "allPoolsLength()", &[], &N.to_string(), 1),
        low_gas(),
        ask(d.factory, "allPools(uint256)", &[&ld(I)], &POOL.to_string(), 1),
        ask(&ld(POOL), "gauge()", &[], &GAUGE.to_string(), 1),
        wallet(),
        ask_at(INPUT, 1_000_000, &gauge, "stakedValues(address)", &[&ld(OWN)], &STAKED.to_string(), 2 + MOST_STAKED, 2),
        ld(STAKED + 32),
        ld(STAKED + 32),
        STAKED + 64,
        position(d, "", true, &earned),
        add_one(K),
        add_one(W),
        add_one(I),
        finish(out),
    ))
}

/// One row as a position. None for the pool when a part of it is missing, so that `enrich` reads it again.
fn decode(d: &Dex, owner: &str, row: &[u8]) -> Option<(Pos, u8)> {
    let has = row[2];
    let mut p = decode_position(d, owner, u(row, 0), &row[32..13 * 32])?;
    let need = HAS_POOL | HAS_PRICE | if p.liquidity > 0 && p.layout != Layout::Compact { HAS_GROWTH | HAS_TICKS } else { 0 };
    if has & need == need {
        p.pool = Some(addr(row, 13));
        p.sqrt_price = f(row, 14);
        p.tick = int(row, 15);
        let fee = if p.layout == Layout::Algebra { Some(u(row, 16) as i64) } else { (has & HAS_FEE > 0).then(|| u(row, 17) as i64) };
        p.fee_ppm = fee.or(if p.layout == Layout::V3 { Some(p.fee_or_spacing) } else { None });
        p.fees0 = p.owed0;
        p.fees1 = p.owed1;
        if need & HAS_TICKS > 0 {
            grow(&mut p, [w(row, 18), w(row, 19)], [w(row, 20), w(row, 21)], [w(row, 22), w(row, 23)]);
        }
    }
    Some((p, has))
}

struct Answer {
    state: u64,
    /// The length of the list it was in.
    of: u64,
    at: (usize, usize, usize),
    rows: Vec<u8>,
}

async fn send(http: &reqwest::Client, chain: i64, mut code: Vec<u8>, wallets: &[String], block: Option<u64>) -> Option<Answer> {
    for w in wallets {
        code.extend(&aw(w)[12..]);
    }
    let b = match run(http, chain, AT, &code, Value::Null, block, Duration::from_secs(9)).await {
        Ok(b) => b,
        Err(Fail::TooMuch) | Err(Fail::NotRun(_)) => return None,
    };
    (b.len() >= 128 && (b.len() - 128).is_multiple_of(32 * ROW)).then(|| Answer { state: u(&b, 0) as u64, of: (u(&b, 0) >> 64) as u64, at: (u(&b, 1) as usize, u(&b, 2) as usize, u(&b, 3) as usize), rows: b[128..].to_vec() })
}

/// Gas one request may use: BNB Chain's nodes work slowly.
fn budget(chain: i64) -> u64 {
    if chain == 56 { 20_000_000 } else { 60_000_000 }
}

/// What `held` found, and the (dex, wallet) pairs it could not settle, to be read the usual way.
pub(super) struct Held {
    pub found: Vec<Pos>,
    pub open: Vec<(usize, usize)>,
}

/// Every open position the wallets hold on these DEXes of one chain. None when no node ran it or it took too long.
pub(super) async fn held(http: &reqwest::Client, chain: i64, dexes: &[&Dex], wallets: &[String], block: Option<u64>) -> Option<Held> {
    if dexes.is_empty() || wallets.is_empty() || wallets.len() > 200 || !crate::onecall::on(chain) {
        return None;
    }
    let began = Instant::now();
    let all = async {
        let (mut from, mut out) = ((0, 0, 0), Held { found: vec![], open: vec![] });
        loop {
            let a = send(http, chain, held_code(dexes, wallets.len(), from, budget(chain)), wallets, block).await?;
            for row in a.rows.chunks(32 * ROW) {
                let (m, wi) = (row[0] as usize, row[1] as usize);
                let (d, owner) = (dexes.get(m)?, wallets.get(wi)?);
                match row[2] {
                    NOT_ANSWERED => out.open.push((m, wi)),
                    TOO_MANY => crate::missed::note(chain, &format!("{} of the {} {} positions", u(row, 0).saturating_sub(MOST as u128), u(row, 0), d.label)),
                    _ => out.found.push(decode(d, owner, row)?.0),
                }
            }
            match a.state {
                0 => return Some(out),
                1 if a.at > from => from = a.at,
                _ => return None,
            }
            if began.elapsed() > PATIENCE {
                // A very long list: what was found stays, the rest of that list is said, and the lists after it are
                // read the usual way.
                let (m, wi, i) = from;
                let mut next = (m, wi);
                if i > 0 {
                    let of = a.of as usize;
                    crate::missed::note(chain, &format!("{} of the {of} {} positions", of.saturating_sub(i), dexes.get(m)?.label));
                    next.1 += 1;
                }
                out.open.extend((next.0..dexes.len()).flat_map(|m| (0..wallets.len()).map(move |w| (m, w))).filter(|p| *p >= next));
                return Some(out);
            }
        }
    };
    let r = tokio::time::timeout(PATIENCE + Duration::from_secs(10), all).await.ok().flatten();
    if r.is_none() {
        crate::onecall::fell_back();
    }
    r
}

/// Every position the wallets have staked in the gauges of an Aero factory, with the reward waiting. None as in `held`.
pub(super) async fn staked(http: &reqwest::Client, d: &Dex, wallets: &[String], block: Option<u64>) -> Option<Vec<Pos>> {
    if wallets.is_empty() || wallets.len() > 200 || !crate::onecall::on(d.chain) {
        return None;
    }
    let all = async {
        let (mut from, mut out) = (0, Vec::new());
        loop {
            let a = send(http, d.chain, staked_code(d, wallets.len(), from, budget(d.chain)), wallets, block).await?;
            for row in a.rows.chunks(32 * ROW) {
                let (mut p, has) = decode(d, wallets.get(row[1] as usize)?, row)?;
                if has & HAS_EARNED == 0 {
                    crate::missed::note(d.chain, &format!("the reward of {} #{}", d.label, p.id));
                }
                let e = if has & HAS_EARNED > 0 { f(row, 25) / 1e18 } else { 0.0 };
                p.staked = Some(json!({ "in": "gauge", "contract": addr(row, 24), "reward": "AERO", "earned": round_sig(e) }));
                out.push(p);
            }
            match a.state {
                0 => return Some(out),
                1 if a.at.2 > from => from = a.at.2,
                _ => return None,
            }
        }
    };
    let r = tokio::time::timeout(Duration::from_secs(12), all).await.ok().flatten();
    if r.is_none() {
        crate::onecall::fell_back();
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Not among the chains wallet_positions reads yet; here to compare on one more chain.
    const ARBITRUM: [Dex; 3] = [
        Dex { chain: 42161, label: "Uniswap V3", protocol: "uniswap-v3", npm: "0xC36442b4a4522E871399CD717aBDD847Ab11FE88", factory: "0x1F98431c8aD98523631AE4a59f267346ea31F984", layout: Layout::V3 },
        Dex { chain: 42161, label: "Pancake V3", protocol: "pancakeswap-v3", npm: "0x46A15B0b27311cedF172AB29E4f4766fbE7F4364", factory: "0x0BFbCF9fa4f9C56B0F40a671Ad40E0805A091865", layout: Layout::V3 },
        Dex { chain: 42161, label: "SushiSwap V3", protocol: "sushiswap-v3", npm: "0xF0cBce1942A68BEB3d1b73F0dd86C8DCc363eF49", factory: "0x1af415a1EbA07a4986a52B6f2e7dE7003D82231e", layout: Layout::V3 },
    ];

    fn dexes(chain: i64) -> Vec<&'static Dex> {
        if chain == 42161 { ARBITRUM.iter().collect() } else { DEXES.iter().filter(|d| d.chain == chain).collect() }
    }

    #[test]
    fn every_program_builds() {
        for c in CHAINS.iter().copied().chain([42161]) {
            let l = dexes(c);
            for from in 0..l.len() {
                let code = held_code(&l, 3, (from, 1, 7), 60_000_000);
                assert!(code.len() < 20_000, "{c}: {}", code.len());
            }
            for d in l.iter().filter(|d| d.protocol == "aero-cl") {
                assert!(staked_code(d, 3, 5, 60_000_000).len() < 3_000);
            }
        }
    }

    #[test]
    fn a_part_that_is_missing_leaves_the_pool_out() {
        let d = dexes(1)[0];
        let mut row = vec![0u8; 32 * ROW];
        row[31] = 9;
        row[32 * 9 - 1] = 5; // liquidity
        row[32 * 14 - 1] = 1; // pool
        row[32 * 15 - 1] = 1; // price
        row[2] = HAS_POOL | HAS_PRICE | HAS_GROWTH | HAS_TICKS;
        let (p, _) = decode(d, ZERO, &row).unwrap();
        assert_eq!((p.id, p.liquidity, p.pool.is_some()), (9, 5, true));
        row[2] = HAS_POOL | HAS_PRICE | HAS_GROWTH | 32;
        assert!(decode(d, ZERO, &row).unwrap().0.pool.is_none());
        // A closed one needs no fee growth.
        row[32 * 9 - 1] = 0;
        assert!(decode(d, ZERO, &row).unwrap().0.pool.is_some());
    }

    async fn block(http: &reqwest::Client, chain: i64) -> Option<u64> {
        let v = rpc(http, chain, "eth_blockNumber", json!([])).await.ok()?;
        u64::from_str_radix(v.as_str()?.trim_start_matches("0x"), 16).ok().map(|b| b - 3)
    }

    /// Wallets that hold `most` to `least` NFTs of a manager, found among the owners of its newest ones.
    async fn holders(http: &reqwest::Client, d: &Dex, n: usize) -> Vec<String> {
        let npm = d.npm.to_string();
        let total = mc(http, d.chain, &[(npm.clone(), unhex(&selector("totalSupply()")))]).await[0].as_ref().map_or(0, |b| u(b, 0));
        let ids = mc(http, d.chain, &(1..200u128).filter(|i| i * 37 < total).map(|i| (npm.clone(), call_data("tokenByIndex(uint256)", &[uw(total - i * 37)]))).collect::<Vec<_>>()).await;
        let who = mc(http, d.chain, &ids.iter().flatten().map(|b| (npm.clone(), call_data("ownerOf(uint256)", &[uw(u(b, 0))]))).collect::<Vec<_>>()).await;
        let mut who: Vec<String> = who.iter().flatten().map(|b| addr(b, 0)).collect();
        who.sort();
        who.dedup();
        let count = mc(http, d.chain, &who.iter().map(|o| (npm.clone(), call_data("balanceOf(address)", &[aw(o)]))).collect::<Vec<_>>()).await;
        let mut l: Vec<(u128, String)> = count.iter().zip(who).filter_map(|(b, o)| Some((u(b.as_ref()?, 0), o))).filter(|x| (2..=150).contains(&x.0)).collect();
        l.sort();
        l.into_iter().rev().map(|x| x.1).step_by(3).take(n).collect()
    }

    /// Every value of a position as text, so nothing is left out of the comparison.
    fn text(p: &Pos) -> String {
        format!("{} {} {} {} {} {} {} {} {} {:?} {} {} {:?} {} {} {} {} {}", p.owner, p.npm, p.id, p.token0, p.token1, p.fee_or_spacing, p.tick_lower, p.tick_upper, p.liquidity, p.pool, p.sqrt_price, p.tick, p.fee_ppm, p.fees0, p.fees1, p.owed0, p.owed1, p.staked.clone().unwrap_or_default())
    }

    fn compare(what: &str, new: &[Pos], old: &[Pos]) -> usize {
        let new: HashMap<String, String> = new.iter().map(|p| (format!("{}:{}", p.npm, p.id), text(p))).collect();
        let old: HashMap<String, String> = old.iter().map(|p| (format!("{}:{}", p.npm, p.id), text(p))).collect();
        let same = old.iter().filter(|(k, v)| new.get(*k) == Some(v)).count();
        let bad = old.len().max(new.len()) - same;
        println!("  {what}: equal {same} of {}, new found {}", old.len(), new.len());
        if let Some((k, v)) = old.iter().find(|(k, v)| new.get(*k) != Some(v)) {
            println!("    usual {v}\n    new   {:?}", new.get(k));
        }
        bad
    }

    /// cargo test held_same_as_usual_live -- --ignored --nocapture. CHAIN=1 for one chain.
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn held_same_as_usual_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::rank(&http).await;
        let only: Option<i64> = std::env::var("CHAIN").ok().and_then(|c| c.parse().ok());
        let mut bad = 0;
        for chain in [1, 8453, 56, 42161, 4663, 5042].into_iter().filter(|c| only.is_none_or(|o| o == *c)) {
            let l = dexes(chain);
            let http = &http;
            let owners: Vec<String> = join_all(l.iter().map(|d| holders(http, d, 2))).await.concat();
            let Some(b) = block(http, chain).await else { continue };
            println!("chain {chain} block {b}, {} DEXes, {} wallets", l.len(), owners.len());
            let t = Instant::now();
            let new = held(http, chain, &l, &owners, Some(b)).await;
            let ms = t.elapsed().as_millis();
            let (l, owners) = (&l, &owners);
            let read = |owners: Vec<String>| {
                USUAL_AT.scope(Some(b), async move {
                    let owners = &owners;
                    let mut ps = join_all(owners.iter().flat_map(|o| l.iter().map(move |d| async move { read_positions(http, d, o, &owned_ids(http, chain, d.npm, o).await).await }))).await.concat();
                    ps.retain(|p| p.liquidity > 0 || p.owed0 > 0.0 || p.owed1 > 0.0);
                    enrich(http, chain, &mut ps).await;
                    ps
                })
            };
            let t = Instant::now();
            let usual = read(owners.clone()).await;
            let old_ms = t.elapsed().as_millis();
            // What a user waits for: one wallet at a time.
            for o in owners.iter().take(3) {
                let t = Instant::now();
                let n = held(http, chain, l, std::slice::from_ref(o), Some(b)).await.map(|h| h.found.len());
                let a = t.elapsed().as_millis();
                let t = Instant::now();
                let u = read(vec![o.clone()]).await.len();
                println!("  {o}: new {n:?} in {a} ms, usual {u} in {} ms", t.elapsed().as_millis());
            }
            match new {
                None => println!("  new way gave nothing after {ms} ms, usual {} in {old_ms} ms", usual.len()),
                Some(h) => {
                    println!("  new {ms} ms, usual {old_ms} ms, pairs left to the usual way {}, without pool {}", h.open.len(), h.found.iter().filter(|p| p.pool.is_none()).count());
                    // The usual way stops after so many NFTs of a manager: the others are not a difference.
                    let calls: Vec<_> = owners.iter().flat_map(|o| l.iter().map(move |d| (d.npm.to_string(), call_data("balanceOf(address)", &[aw(o)])))).collect();
                    let many: HashSet<(String, String)> = owners.iter().flat_map(|o| l.iter().map(move |d| (o.clone(), d.npm.to_lowercase()))).zip(mc_usual(http, chain, &calls, Some(b)).await).filter(|(_, n)| n.as_ref().is_some_and(|n| u(n, 0) > super::super::MOST as u128)).map(|x| x.0).collect();
                    let known: HashSet<(String, u128)> = usual.iter().map(|p| (p.npm.clone(), p.id)).collect();
                    let all = h.found.len();
                    let found: Vec<Pos> = h.found.into_iter().filter(|p| known.contains(&(p.npm.clone(), p.id)) || !many.contains(&(p.owner.clone(), p.npm.clone()))).collect();
                    println!("  only the new way, on longer lists: {}", all - found.len());
                    bad += compare("held", &found, &usual);
                }
            }
        }
        assert_eq!(bad, 0);
    }

    /// Staked on Aero: cargo test staked_same_as_usual_live -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn staked_same_as_usual_live() {
        let http = &reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::rank(http).await;
        let mut bad = 0;
        for chain in [8453, 4663] {
            let d = DEXES.iter().find(|d| d.chain == chain && d.protocol == "aero-cl").unwrap();
            // Who sent a position to a contract that says it holds it for them.
            let top = block(http, chain).await.unwrap();
            let span = if chain == 8453 { 900 } else { 9_000 };
            let topic = "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";
            let logs = join_all((0..8).map(|k| rpc(http, chain, "eth_getLogs", json!([{ "address": d.npm, "topics": [topic], "fromBlock": format!("0x{:x}", top - span * (k + 1)), "toBlock": format!("0x{:x}", top - span * k - 1) }])))).await;
            let moves: Vec<(String, String, u128)> = logs.iter().flatten().flat_map(|l| l.as_array().into_iter().flatten()).filter_map(|l| {
                let t = |i: usize| l["topics"][i].as_str().map(unhex);
                Some((addr(&t(1)?, 0), addr(&t(2)?, 0), u(&t(3)?, 0)))
            }).filter(|m| m.0 != ZERO && m.1 != ZERO).collect();
            let has = mc(http, chain, &moves.iter().map(|(from, to, id)| (to.clone(), call_data("stakedContains(address,uint256)", &[aw(from), uw(*id)]))).collect::<Vec<_>>()).await;
            let mut who: Vec<String> = moves.into_iter().zip(has).filter(|(_, h)| h.as_ref().is_some_and(|b| b.len() == 32 && b[31] == 1)).map(|x| x.0.0).collect();
            who.sort();
            who.dedup();
            who.truncate(8);
            let b = block(http, chain).await.unwrap();
            println!("chain {chain} block {b}, {} wallets that stake", who.len());
            let read = |who: Vec<String>| USUAL_AT.scope(Some(b), async move {
                let who = &who;
                let mut ps = join_all(who.iter().map(|o| super::super::staked(http, chain, o, true))).await.concat();
                enrich(http, chain, &mut ps).await;
                ps
            });
            let t = Instant::now();
            let new = staked(http, d, &who, Some(b)).await;
            let ms = t.elapsed().as_millis();
            // The gauge list first, as after a restart.
            let t = Instant::now();
            let _ = USUAL_AT.scope(Some(b), gauges(http, chain, d.factory, true)).await;
            let list = t.elapsed().as_millis();
            let t = Instant::now();
            let old = read(who.clone()).await;
            println!("  new {ms} ms; usual {} ms with the gauge list known, which took {list} ms", t.elapsed().as_millis());
            for o in who.iter().take(2) {
                let t = Instant::now();
                let n = staked(http, d, std::slice::from_ref(o), Some(b)).await.map(|l| l.len());
                let a = t.elapsed().as_millis();
                let t = Instant::now();
                let u = read(vec![o.clone()]).await.len();
                println!("  {o}: new {n:?} in {a} ms, usual {u} in {} ms", t.elapsed().as_millis());
            }
            match new {
                Some(n) => bad += compare("staked", &n, &old),
                None => println!("  new way gave nothing, usual {}", old.len()),
            }
        }
        assert_eq!(bad, 0);
    }
}
