//! Can a token be sold? Found out by doing it: inside read-only calls to a node we pretend to have the chain's coin, buy
//! the token in its deepest pool and sell it again. Nothing is signed and nothing reaches the chain.
//! 1. One eth_call (onecall.rs): find the pool, buy, send a tenth on, sell the rest, all in the same block.
//! 2. eth_simulateV1: a plain wallet does the same through the exchange's own router, buying in one block and selling in the
//!    next; when that fails, once more five minutes and one hour later, since some tokens have a waiting time.
//!
//! The same program, standing at a wallet's own address, says what selling its whole balance of a token would bring
//! (`sales`). What passes here "could be sold in our test": an owner can switch selling off a minute later.

use crate::launchpads::{calldata, selector, unhex, word, word_addr, T};
use crate::onecall::{asm, run, AT};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// The plain wallet of the second test, and the one that a tenth is sent to in the first. Nobody's.
const PLAIN: &str = "0x5a1e7c04b19d3f62e8a05b7731cc92d46f0b7b02";
const FRESH: &str = "0x3b90e1d25f7a4468c1b2d07e99a3f58417cd7b03";
/// A pool with less than this in it says nothing about the token.
const MIN_POOL_USD: f64 = 200.0;
/// What is bought: a thousandth of the pool, at most this.
const MOST_USD: f64 = 100.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    /// Constant product pairs; `keeps` is what the pool counts of the amount paid in, in millionths.
    V2 { keeps: u32 },
    /// Pools by fee.
    V3,
    /// Pools by tick spacing.
    Cl,
}

/// How the exchange's router is called.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Way {
    /// Router with a deadline: swapExactTokensForTokensSupportingFeeOnTransferTokens, or exactInputSingle with eight fields.
    Dated,
    /// SwapRouter02, which takes no deadline.
    Plain,
}

struct Dex {
    name: &'static str,
    kind: Kind,
    factory: &'static str,
    /// Each router names this factory and the chain's wrapped coin as its own (read from the contracts 2026-12-25).
    router: Option<(&'static str, Way)>,
    params: &'static [u32],
}

struct Net {
    /// The wrapped gas coin first, then the dollar coin most pools use; with decimals.
    quotes: [(&'static str, &'static str, u32); 2],
    dexes: Vec<Dex>,
}

const FEES: &[u32] = &[100, 500, 3000, 10000];
const CAKE_FEES: &[u32] = &[100, 500, 2500, 10000];
const UNI3: &str = "0x1f98431c8ad98523631ae4a59f267346ea31f984";
const UNI3_ROUTER: &str = "0x68b3465833fb72a70ecdf485e0e4c7bd8665fc45";
const CAKE3: &str = "0x0bfbcf9fa4f9c56b0f40a671ad40e0805a091865";
const CAKE3_ROUTER: &str = "0x1b81d678ffb9c0263b24a97847620c99d213eb14";

fn net(chain: i64) -> Option<Net> {
    let v2 = |name, factory, router, way, keeps| Dex { name, kind: Kind::V2 { keeps }, factory, router: Some((router, way)), params: &[0] };
    let v3 = |factory, router| Dex { name: "Uniswap V3", kind: Kind::V3, factory, router: Some((router, Way::Plain)), params: FEES };
    let cake = || Dex { name: "Pancake V3", kind: Kind::V3, factory: CAKE3, router: Some((CAKE3_ROUTER, Way::Dated)), params: CAKE_FEES };
    let uni2 = |factory, router| v2("Uniswap V2", factory, router, Way::Dated, 997_000);
    let eth = |a| ("WETH", a, 18);
    let usdc = |a| ("USDC", a, 6);
    Some(match chain {
        1 => Net {
            quotes: [eth("0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2"), usdc("0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48")],
            dexes: vec![
                uni2("0x5c69bee701ef814a2b6a3edd4b1652cb9cc5aa6f", "0x7a250d5630b4cf539739df2c5dacb4c659f2488d"),
                v2("SushiSwap", "0xc0aee478e3658e2610c5f7a4a2e1777ce9e4f2ac", "0xd9e1ce17f2641f24ae83637ab66a2cca9c378b9f", Way::Dated, 997_000),
                v3(UNI3, UNI3_ROUTER),
            ],
        },
        8453 => Net {
            quotes: [eth("0x4200000000000000000000000000000000000006"), usdc("0x833589fcd6edb6e08f4c7c32d4f71b54bda02913")],
            dexes: vec![
                uni2("0x8909dc15e40173ff4699343b6eb8132c65e18ec6", "0x4752ba5dbc23f44d87826276bf6fd6b1c372ad24"),
                v3("0x33128a8fc17869897dce68ed026d694621f6fdfd", "0x2626664c2603336e57b271c5c0b26f421741e481"),
                Dex { name: "Aerodrome (old)", kind: Kind::Cl, factory: "0x5e7bb104d84c7cb9b682aac2f3d509f5f406809a", router: Some(("0xbe6d8f0d05cc4be24d5167a3ef062215be6d18a5", Way::Dated)), params: &[1, 50, 100, 200, 2000] },
                Dex { name: "Aero", kind: Kind::Cl, factory: "0x9cb220581b91b0c83223012fe69688b92ad07a76", router: None, params: &[1, 50, 100, 200, 2000] },
            ],
        },
        56 => Net {
            quotes: [("WBNB", "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c", 18), ("USDT", "0x55d398326f99059ff775485246999027b3197955", 18)],
            dexes: vec![
                v2("Pancake V2", "0xca143ce32fe78f1f7019d7d551a6402fc5350c73", "0x10ed43c718714eb63d5aa57b78b54704e256024e", Way::Dated, 997_500),
                cake(),
                v3("0xdb1d10011ad0ff90774d0c6bb92e5c5c8b4461f7", "0xb971ef87ede563556b2ed4b1c0b0019111dd85d2"),
            ],
        },
        42161 => Net {
            quotes: [eth("0x82af49447d8a07e3bd95bd0d56f35241523fbab1"), usdc("0xaf88d065e77c8cc2239327c5edb3a432268e5831")],
            dexes: vec![uni2("0xf1d7cc64fb4452f05c498126312ebe29f30fbcf9", "0x4752ba5dbc23f44d87826276bf6fd6b1c372ad24"), v3(UNI3, UNI3_ROUTER)],
        },
        10 => Net {
            quotes: [eth("0x4200000000000000000000000000000000000006"), usdc("0x0b2c639c533813f4aa9d7837caf62653d097ff85")],
            dexes: vec![uni2("0x0c3c1c532f1e39edf36be9fe0be1410313e074bf", "0x4a7b5da61326a6379179b40d00f57e5bbdc962c2"), v3(UNI3, UNI3_ROUTER)],
        },
        137 => Net {
            quotes: [("WPOL", "0x0d500b1d8e8ef31e21c99d1db9a6444d3adf1270", 18), usdc("0x3c499c542cef5e3811e1192ce70d8cc03d5c3359")],
            dexes: vec![uni2("0x9e5a52f57b3038f1b8eee45f28b3c1967e22799c", "0xedf6066a2b290c185783862c7f4776a2c8077ad1"), v3(UNI3, UNI3_ROUTER)],
        },
        130 => Net {
            quotes: [eth("0x4200000000000000000000000000000000000006"), usdc("0x078d782b760474a361dda0af3839290b0ef57ad6")],
            dexes: vec![uni2("0x1f98400000000000000000000000000000000002", "0x284f11109359a7e1306c3e447ef14d38400063ff"), v3("0x1f98400000000000000000000000000000000003", "0x73855d06de49d0fe4a9c42636ba96c62da12ff9c")],
        },
        43114 => Net {
            quotes: [("WAVAX", "0xb31f66aa3c1e785363f0875a1b74e27b85fd66c7", 18), usdc("0xb97ef9ef8734c71904d8002f8b6bc66dd9c48a6e")],
            dexes: vec![uni2("0x9e5a52f57b3038f1b8eee45f28b3c1967e22799c", "0x4752ba5dbc23f44d87826276bf6fd6b1c372ad24"), v3("0x740b1c1de25031c31ff4fc9a62f554a55cdc1bad", "0xbb00ff08d01d300023c629e8ffffcb65a5a578ce")],
        },
        4663 => Net {
            quotes: [eth("0x0bd7d308f8e1639fab988df18a8011f41eacad73"), ("USDG", "0x5fc5360d0400a0fd4f2af552add042d716f1d168", 6)],
            dexes: vec![
                v2("Uniswap V2", "0x8bceaa40b9acdfaedf85adf4ff01f5ad6517937f", "0xcaf681a66d020601342297493863e78c959e5cb2", Way::Plain, 997_000),
                v3("0x1f7d7550b1b028f7571e69a784071f0205fd2efa", "0xcaf681a66d020601342297493863e78c959e5cb2"),
                Dex { name: "UP", kind: Kind::Cl, factory: "0x1ac9db4a2608ba45d6127b1737949b51bb54b7f3", router: Some(("0xc062b870e813fca720f1e002c234369ab3ab9415", Way::Dated)), params: &[1, 50, 100, 200, 2000] },
            ],
        },
        _ => return None,
    })
}

// ---- the program ----

const fn var(i: usize) -> usize {
    0x100 + 32 * i
}
const TOKEN: usize = var(0);
const PTR: usize = var(1);
const I: usize = var(2);
/// The deepest pool found: dollars on its money side (millionths), address, place in the list of pools, money token.
const DEPTH: usize = var(3);
const POOL: usize = var(4);
const PLACE: usize = var(5);
const QUOTE: usize = var(6);
const HELD: usize = var(7);
const X: usize = var(8);
const R: usize = var(9);
/// A swap: token paid, token wanted, amount; then what arrived here, what the pool says it sent, what the pool got.
const PAY: usize = var(10);
const WANT: usize = var(11);
const AMOUNT: usize = var(12);
const GOT: usize = var(13);
const SENT: usize = var(14);
const TAKEN: usize = var(15);
const WORKED: usize = var(16);
const UP: usize = var(17);
const BEFORE: usize = var(18);
const KEEPS: usize = var(19);
/// A pool to leave out: the deepest one when nothing could be bought there.
const SKIP: usize = var(20);
const SAVED: usize = var(21); // nine words
const RES: usize = 0x500; // three words
const NAME: usize = 0x600; // three words
const CALL: usize = 0x800;
const ROWS: usize = 0x40000;
const LIST: usize = 0x20000;

fn m(a: usize) -> String {
    format!("{a} MLOAD ")
}
fn st(a: usize, e: impl std::fmt::Display) -> String {
    format!("{e} {a} MSTORE ")
}
fn ask(op: &str, gas: u64, value: &str, to: &str, sig: &str, args: &[String], out: usize, n: usize) -> String {
    let mut s = format!("0 {out} MSTORE 0x{} 224 SHL {CALL} MSTORE ", selector(sig));
    args.iter().enumerate().for_each(|(i, a)| s += &st(CALL + 4 + 32 * i, a));
    s + &format!("{n} {out} {} {CALL} {value} {to} {gas} {op} ", 4 + 32 * args.len())
}
/// Reads one word; 0 when the call failed.
fn get(to: &str, sig: &str, args: &[String], out: usize) -> String {
    ask("STATICCALL", 300_000, "", to, sig, args, out, 32) + &format!("{} MUL {out} MSTORE ", m(out))
}
/// Leaves 1 on the stack when the token was sent: some answer false instead of failing, some answer nothing.
fn send(token: &str, to: &str, amount: &str) -> String {
    ask("CALL", 2_000_000, "0", token, "transfer(address,uint256)", &[to.into(), amount.into()], X, 32) + &format!("RETURNDATASIZE ISZERO {} ISZERO ISZERO OR AND ", m(X))
}
fn go(label: &str, back: &str) -> String {
    format!("@{back} @{label} JUMP {back}: ")
}

/// Every pool the program looks for: (exchange, parameter), numbered from 1.
fn venues(n: &Net) -> Vec<(usize, u32)> {
    n.dexes.iter().enumerate().flat_map(|(i, d)| d.params.iter().map(move |p| (i, *p))).collect()
}

/// Parts every program here has. `find`: the deepest pool of TOKEN. `swap`: AMOUNT of PAY for WANT in POOL. Both are jumped
/// to with the way back on the stack. `pay` answers a pool that asks for its money during a swap.
fn shared(n: &Net, px: [f64; 2]) -> String {
    let me = || "ADDRESS".to_string();
    let mut s = format!("find: {}{}{}{}", st(DEPTH, 0), st(POOL, 0), st(PLACE, 0), st(QUOTE, 0));
    for (q, (_, quote, dec)) in n.quotes.iter().enumerate() {
        let micro = (px[q] * 1e6) as u128;
        if micro == 0 {
            continue;
        }
        s += &format!("{quote} {} EQ @q{q} JUMPI ", m(TOKEN));
        for (v, (d, p)) in venues(n).into_iter().enumerate() {
            let (sig, more) = match n.dexes[d].kind {
                Kind::V2 { .. } => ("getPair(address,address)", None),
                Kind::V3 => ("getPool(address,address,uint24)", Some(p)),
                Kind::Cl => ("getPool(address,address,int24)", Some(p)),
            };
            let args: Vec<String> = [m(TOKEN), quote.to_string()].into_iter().chain(more.map(|p| p.to_string())).collect();
            s += &get(n.dexes[d].factory, sig, &args, R);
            s += &format!("{} ISZERO @v{q}x{v} JUMPI {} {} EQ @v{q}x{v} JUMPI {}", m(R), m(SKIP), m(R), get(quote, "balanceOf(address)", &[m(R)], X));
            s += &st(X, format!("{} {micro} {} MUL DIV", 10u128.pow(*dec), m(X)));
            s += &format!("{} {} GT ISZERO @v{q}x{v} JUMPI {}{}{}{} v{q}x{v}: ", m(DEPTH), m(X), st(DEPTH, m(X)), st(POOL, m(R)), st(PLACE, v + 1), st(QUOTE, quote));
        }
        s += &format!("q{q}: ");
    }
    s += "JUMP ";
    // What the pool counts of the money paid in: 0 for pools that ask for their money themselves.
    s += &format!("swap: {}{}{}{}{}", st(WORKED, 0), st(GOT, 0), st(SENT, 0), st(TAKEN, 0), st(KEEPS, 0));
    for (v, (d, _)) in venues(n).into_iter().enumerate() {
        if let Kind::V2 { keeps } = n.dexes[d].kind {
            s += &format!("{} {keeps} {} {} EQ MUL ADD {KEEPS} MSTORE ", m(KEEPS), v + 1, m(PLACE));
        }
    }
    s += &st(UP, format!("{} {} LT", m(WANT), m(PAY)));
    s += &get(&m(WANT), "balanceOf(address)", &[me()], BEFORE);
    let rin = format!("{} ISZERO 32 MUL {RES} ADD MLOAD ", m(UP));
    let rout = format!("{} 32 MUL {RES} ADD MLOAD ", m(UP));
    s += &format!("{} ISZERO @ask JUMPI {} ISZERO @swapped JUMPI ", m(KEEPS), ask("STATICCALL", 300_000, "", &m(POOL), "getReserves()", &[], RES, 96));
    s += &format!("{} ISZERO @swapped JUMPI {}", send(&m(PAY), &m(POOL), &m(AMOUNT)), get(&m(PAY), "balanceOf(address)", &[m(POOL)], X));
    s += &format!("{rin} {} GT ISZERO @swapped JUMPI {}", m(X), st(TAKEN, format!("{rin} {} SUB", m(X))));
    s += &st(R, format!("{} {} MUL", m(KEEPS), m(TAKEN)));
    s += &st(SENT, format!("{} {rin} 1000000 MUL ADD {rout} {} MUL DIV", m(R), m(R)));
    s += &ask("CALL", 3_000_000, "0", &m(POOL), "swap(uint256,uint256,address,bytes)", &[format!("{} ISZERO {} MUL", m(UP), m(SENT)), format!("{} {} MUL", m(UP), m(SENT)), me(), "128".into(), "0".into()], X, 0);
    s += &format!("{WORKED} MSTORE @arrived JUMP ask: ");
    s += &ask(
        "CALL",
        3_000_000,
        "0",
        &m(POOL),
        "swap(address,bool,int256,uint160,bytes)",
        &[me(), m(UP), m(AMOUNT), format!("4295128740 {} MUL 1461446703485210103287273052203988822378723970341 {} ISZERO MUL ADD", m(UP), m(UP)), "160".into(), "32".into(), m(PAY)],
        OUT_PAIR,
        64,
    );
    s += &format!("DUP1 {WORKED} MSTORE ISZERO @swapped JUMPI ");
    s += &st(SENT, format!("{} 32 MUL {OUT_PAIR} ADD MLOAD 0 SUB", m(UP)));
    s += &st(TAKEN, format!("{} ISZERO 32 MUL {OUT_PAIR} ADD MLOAD", m(UP)));
    s += &format!("arrived: {} {} {} GT ISZERO @swapped JUMPI {} swapped: JUMP ", get(&m(WANT), "balanceOf(address)", &[me()], X), m(BEFORE), m(X), st(GOT, format!("{} {} SUB", m(BEFORE), m(X))));
    // The pools ask through a function of their own name; anything else that calls here is told nothing.
    s += "called: 0 CALLDATALOAD 224 SHR DUP1 0xfa461e33 EQ @pay JUMPI DUP1 0x23a69e75 EQ @pay JUMPI STOP pay: POP ";
    let amount = "4 CALLDATALOAD 0 4 CALLDATALOAD SGT MUL 36 CALLDATALOAD 0 36 CALLDATALOAD SGT MUL ADD";
    s + &format!("{} @paid JUMPI 0 0 REVERT paid: STOP ", send("132 CALLDATALOAD", "CALLER", amount))
}
const OUT_PAIR: usize = 0x580;

fn emit(words: &[String]) -> String {
    words.iter().map(|w| format!("{w} {} MSTORE {} 32 ADD {PTR} MSTORE ", m(PTR), m(PTR))).collect()
}

/// Buys, sends a tenth on and sells `token` in its deepest pool.
fn trade_code(n: &Net, px: [f64; 2], token: &str) -> Vec<u8> {
    let (coin, usd) = (n.quotes[0].1, n.quotes[1].1);
    let unit = |i: usize| (10u128.pow(n.quotes[i].2), ((px[i] * 1e6) as u128).max(1));
    let (paid, first_got, first_sent, first_ok, arrived, sent_ok, moved, hop) = (SAVED, SAVED + 32, SAVED + 64, SAVED + 96, SAVED + 128, SAVED + 160, SAVED + 192, SAVED + 224);
    let keep: [usize; 4] = [NAME, NAME + 32, NAME + 64, NAME + 96];
    let mut s = format!("CALLER @called JUMPI {}{}first: {}{}", st(PTR, ROWS), st(SKIP, 0), st(TOKEN, token), go("find", "f1"));
    s += &format!("{} {} LT @end JUMPI ", (MIN_POOL_USD * 1e6) as u128, m(DEPTH));
    // Dollars to spend, in millionths, and that much of the pool's money token.
    s += &st(X, format!("1000 {} DIV", m(DEPTH)));
    let most = (MOST_USD * 1e6) as u128;
    s += &format!("{} {most} LT ISZERO @small JUMPI {} small: ", m(X), st(X, most));
    let ((cu, cp), (uu, up)) = (unit(0), unit(1));
    // Twice the money in the chain's coin is wrapped, so a dollar pool can be reached through a coin pool.
    s += &st(paid, m(X));
    s += &ask("CALL", 300_000, &format!("{cp} {cu} 2 {} MUL MUL DIV", m(paid)), coin, "deposit()", &[], X, 0);
    s += &format!("POP {coin} {} EQ @coin JUMPI ", m(QUOTE));
    for (k, a) in keep.iter().zip([DEPTH, POOL, PLACE, QUOTE]) {
        s += &st(*k, m(a));
    }
    s += &format!("{}{}{}", st(TOKEN, usd), go("find", "f2"), st(hop, m(POOL)));
    s += &format!("{}{}{}", st(PAY, coin), st(WANT, usd), st(AMOUNT, format!("{cp} {cu} 105 {} MUL MUL DIV 100 SWAP1 DIV", m(paid))));
    s += &go("swap", "s0");
    s += &st(SAVED + 256, m(PLACE));
    for (k, a) in keep.iter().zip([DEPTH, POOL, PLACE, QUOTE]) {
        s += &st(a, m(*k));
    }
    s += &format!("{}{} @bought JUMP coin: {} bought: ", st(TOKEN, token), st(paid, format!("{up} {uu} {} MUL DIV", m(paid))), st(paid, format!("{cp} {cu} {} MUL DIV", m(paid))));
    s += &format!("{}{}{}{}", st(PAY, m(QUOTE)), st(WANT, m(TOKEN)), st(AMOUNT, m(paid)), go("swap", "s1"));
    s += &format!("{}{}{}", st(first_ok, m(WORKED)), st(first_got, m(GOT)), st(first_sent, m(SENT)));
    // Money on one side only (all positions out of range) sells nothing: once more in the next deepest pool.
    s += &format!("{} @have JUMPI {} @out JUMPI {}@first JUMP have: {}", m(GOT), m(SKIP), st(SKIP, m(POOL)), st(moved, format!("10 {} DIV", m(GOT))));
    s += &format!("{} {sent_ok} MSTORE {}", send(&m(TOKEN), FRESH, &m(moved)), get(&m(TOKEN), "balanceOf(address)", &[FRESH.into()], arrived));
    s += &format!("{}{}{}{} ", get(&m(TOKEN), "balanceOf(address)", &["ADDRESS".into()], AMOUNT), st(PAY, m(TOKEN)), st(WANT, m(QUOTE)), go("swap", "s2"));
    s += &format!("out: {}", emit(&[m(POOL), m(PLACE), m(QUOTE), m(DEPTH), m(paid), m(first_ok), m(first_got), m(first_sent), m(sent_ok), m(moved), m(arrived), m(WORKED), m(AMOUNT), m(TAKEN), m(GOT), m(hop), m(SAVED + 256)]));
    // At least one word, so an answer is never empty.
    s += &format!("end: {} {} MSTORE {} 32 ADD {PTR} MSTORE {ROWS} {} SUB {ROWS} RETURN ", m(DEPTH), m(PTR), m(PTR), m(PTR));
    asm(&(s + &shared(n, px)))
}

/// Sells the whole balance of each token appended to it, standing at the wallet's address.
fn sale_code(n: &Net, px: [f64; 2], tokens: usize) -> Vec<u8> {
    let mut s = format!("CALLER @called JUMPI {} @END {LIST} CODECOPY {}{}", 20 * tokens, st(PTR, ROWS + 32), st(I, 0));
    s += &format!("next: {tokens} {} LT ISZERO @end JUMPI 9000000 GAS LT @end JUMPI ", m(I));
    s += &st(TOKEN, format!("{} 20 MUL {LIST} ADD MLOAD 96 SHR", m(I)));
    s += &format!("{} {} ISZERO @skip JUMPI {}", get(&m(TOKEN), "balanceOf(address)", &["ADDRESS".into()], HELD), m(HELD), go("find", "f1"));
    // A pool nobody has money in is no price.
    s += &format!("{} {} LT @skip JUMPI ", (MIN_POOL_USD * 1e6) as u128, m(DEPTH));
    s += &emit(&[m(I), m(HELD)]);
    s += &get(&m(TOKEN), "decimals()", &[], X);
    s += &emit(&[m(X)]);
    s += &format!("{}{} {} POP ", st(NAME + 32, 0), st(NAME + 64, 0), ask("STATICCALL", 300_000, "", &m(TOKEN), "symbol()", &[], NAME, 96));
    s += &emit(&[m(NAME), m(NAME + 32), m(NAME + 64), m(POOL), m(PLACE), m(QUOTE), m(DEPTH)]);
    s += &format!("{}{} {} POP {} POP ", st(RES, 0), st(RES + 32, 0), ask("STATICCALL", 300_000, "", &m(POOL), "getReserves()", &[], RES, 64), ask("STATICCALL", 300_000, "", &m(POOL), "slot0()", &[], X, 32));
    s += &emit(&[m(RES), m(RES + 32), m(X)]);
    s += &format!("{}{}{}{}", st(PAY, m(TOKEN)), st(WANT, m(QUOTE)), st(AMOUNT, m(HELD)), go("swap", "s1"));
    s += &emit(&[m(WORKED), m(GOT), m(TAKEN)]);
    s += &format!("skip: {} @next JUMP end: {} {ROWS} MSTORE {ROWS} {} SUB {ROWS} RETURN ", st(I, format!("{} 1 ADD", m(I))), m(I), m(PTR));
    asm(&(s + &shared(n, px)))
}
const ROW: usize = 16;

// ---- reading it ----

fn big(b: &[u8], i: usize) -> f64 {
    b.get(i * 32..i * 32 + 32).map_or(0.0, |w| w.iter().fold(0.0, |a, x| a * 256.0 + *x as f64))
}
fn pct(part: f64, whole: f64) -> Option<f64> {
    (whole > 0.0).then(|| (((1.0 - part / whole) * 1000.0).round() / 10.0).clamp(0.0, 100.0))
}
async fn prices(http: &reqwest::Client, chain: i64, n: &Net) -> [f64; 2] {
    let k = n.quotes.map(|q| (chain, q.1.to_string()));
    let (p, _) = crate::missed::trial(crate::portfolio::prices(http, &k)).await;
    k.map(|k| p.get(&k).copied().filter(|p| p.is_finite() && *p > 0.0 && *p < 1e6).unwrap_or(0.0))
}

struct Pool {
    address: String,
    place: usize,
    quote: usize,
}

impl Pool {
    fn dex<'a>(&self, n: &'a Net) -> Option<(&'a Dex, u32)> {
        let (d, p) = *venues(n).get(self.place.checked_sub(1)?)?;
        Some((&n.dexes[d], p))
    }
}

/// The first test's answer.
struct Trade {
    pool: Pool,
    depth_usd: f64,
    paid: u128,
    bought: bool,
    buy_tax: Option<f64>,
    send_tax: Option<f64>,
    sold: bool,
    sell_tax: Option<f64>,
    /// Pool between the coin and the dollar coin, when the token's pool is against dollars.
    hop: Option<Pool>,
}

/// None: too little answered to say anything. Err: no pool.
fn read_trade(n: &Net, b: &[u8]) -> Option<Result<Trade, ()>> {
    if b.len() == 32 {
        return Some(Err(()));
    }
    if b.len() != 18 * 32 {
        return None;
    }
    let f = |i| big(b, i);
    let quote = n.quotes.iter().position(|q| q.1 == word_addr(b, 2))?;
    let place = |i| word(b, i) as usize;
    let sold = f(11) > 0.0 && f(14) > 0.0;
    Some(Ok(Trade {
        pool: Pool { address: word_addr(b, 0), place: place(1), quote },
        depth_usd: f(3) / 1e6,
        paid: word(b, 4),
        bought: f(5) > 0.0 && f(6) > 0.0,
        buy_tax: pct(f(6), f(7)),
        send_tax: if f(8) > 0.0 { pct(f(10), f(9)) } else { None },
        sold,
        sell_tax: if sold { pct(f(13), f(12)) } else { None },
        hop: (place(15) > 0 || f(15) > 0.0).then(|| Pool { address: word_addr(b, 15), place: place(16), quote: 0 }),
    }))
}

// ---- a plain wallet ----

fn call(to: &str, data: String, gas: u64) -> Value {
    json!({ "from": PLAIN, "to": to, "data": data, "value": "0x0", "gas": format!("0x{gas:x}") })
}

/// Approval and swap through the exchange's router; None when we do not know its router.
fn swap_calls(n: &Net, pool: &Pool, pay: &str, want: &str, amount: u128) -> Option<[Value; 2]> {
    let (d, p) = pool.dex(n)?;
    let (router, way) = d.router?;
    let (a, late) = (|x: &str| T::Addr(x.into()), T::U(1 << 40));
    let data = match (d.kind, way) {
        (Kind::V2 { .. }, Way::Dated) => calldata("swapExactTokensForTokensSupportingFeeOnTransferTokens(uint256,uint256,address[],address,uint256)", &[T::U(amount), T::U(0), T::Arr(vec![a(pay), a(want)]), a(PLAIN), late]),
        (Kind::V2 { .. }, Way::Plain) => calldata("swapExactTokensForTokens(uint256,uint256,address[],address)", &[T::U(amount), T::U(0), T::Arr(vec![a(pay), a(want)]), a(PLAIN)]),
        (_, Way::Plain) => calldata("exactInputSingle((address,address,uint24,address,uint256,uint256,uint160))", &[T::Tup(vec![a(pay), a(want), T::U(p as u128), a(PLAIN), T::U(amount), T::U(0), T::U(0)])]),
        (k, Way::Dated) => calldata(
            if k == Kind::Cl { "exactInputSingle((address,address,int24,address,uint256,uint256,uint256,uint160))" } else { "exactInputSingle((address,address,uint24,address,uint256,uint256,uint256,uint160))" },
            &[T::Tup(vec![a(pay), a(want), T::U(p as u128), a(PLAIN), late, T::U(amount), T::U(0), T::U(0)])],
        ),
    };
    Some([call(pay, calldata("approve(address,uint256)", &[a(router), T::U(amount)]), 300_000), call(router, data, 3_000_000)])
}

/// What the pool says of its last swap in this call: (token in, token out).
fn pool_says(c: &Value, pool: &str, up: bool) -> Option<(f64, f64)> {
    let log = c["logs"].as_array()?.iter().rev().find_map(|l| {
        let d = unhex(l["data"].as_str()?);
        (l["address"].as_str()?.eq_ignore_ascii_case(pool) && d.len() >= 128).then_some(d)
    })?;
    let i = |k: usize| if log[k * 32] >= 0x80 { log[k * 32..k * 32 + 32].iter().fold(0.0, |a, x| a * 256.0 + (255 - *x) as f64) } else { big(&log, k) };
    let (a, z) = if up { (0, 1) } else { (1, 0) };
    // A pair says both amounts in, then both out; the others one signed amount for each token.
    Some(if log.len() == 128 { (i(a), i(2 + z)) } else { (i(a), i(z)) })
}

fn last_word(c: &Value) -> u128 {
    word(&unhex(c["returnData"].as_str().unwrap_or("0x")), 0)
}

async fn simulate(http: &reqwest::Client, chain: i64, blocks: &[Value], at: u64) -> Option<Vec<Value>> {
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_simulateV1", "params": [{ "blockStateCalls": blocks, "validation": false }, format!("0x{at:x}")] });
    // Chains where no node offers it, and when that was seen: not asked again for an hour, since a refusal puts a node to rest.
    static NONE: LazyLock<Mutex<HashMap<i64, Instant>>> = LazyLock::new(Default::default);
    if NONE.lock().unwrap().get(&chain).is_some_and(|t| t.elapsed() < Duration::from_hours(1)) {
        return None;
    }
    let mut why = String::new();
    // Not every node offers it: the pool may pick another one next time.
    for wait in [0u64, 200, 500] {
        tokio::time::sleep(Duration::from_millis(wait)).await;
        match crate::rpcpool::post(http, chain, &body, Duration::from_secs(5)).await {
            Ok(v) => match v["result"].as_array().filter(|l| l.len() >= blocks.len()) {
                Some(l) => return Some(l.clone()),
                None => why = v["error"]["message"].as_str().unwrap_or("").to_lowercase(),
            },
            Err(e) => why = e.to_lowercase(),
        }
    }
    if why.contains("method") || why.contains("not supported") || why.contains("eth_simulatev1") {
        NONE.lock().unwrap().insert(chain, Instant::now());
    }
    None
}

struct Plain {
    bought: bool,
    buy_tax: Option<f64>,
    /// Seconds waited until the sale worked; None when it never did.
    sold_after: Option<u64>,
    sell_tax: Option<f64>,
    /// Whether every later sale was really tried.
    all_tried: bool,
}

async fn plain_wallet(http: &reqwest::Client, chain: i64, n: &Net, token: &str, t: &Trade, px: [f64; 2], block: Option<u64>) -> Option<Plain> {
    let tag = block.map(|b| format!("0x{b:x}")).unwrap_or_else(|| "latest".into());
    let head = crate::rpcpool::post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getBlockByNumber", "params": [tag, false] }), Duration::from_secs(4)).await.ok()?;
    let num = |k: &str| u64::from_str_radix(head["result"][k].as_str()?.trim_start_matches("0x"), 16).ok();
    let (at, time) = (num("number")?, num("timestamp")?);
    let (coin, money) = (n.quotes[0].1, n.quotes[t.pool.quote].1);
    let rich = 1u128 << 100;
    // A little more of the coin than the dollars needed cost, for a pool against dollars.
    let coins = (t.paid as f64 / 10f64.powi(n.quotes[t.pool.quote].2 as i32) * px[t.pool.quote] / px[0] * 1.1 * 10f64.powi(n.quotes[0].2 as i32)) as u128;
    let mut wrap = call(coin, calldata("deposit()", &[]), 300_000);
    wrap["value"] = json!(format!("0x{:x}", 1u128 << 90));
    let mut calls = vec![wrap];
    if let Some(h) = &t.hop {
        calls.extend(swap_calls(n, h, coin, money, coins)?);
    }
    calls.extend(swap_calls(n, &t.pool, money, token, t.paid)?);
    let bought_at = calls.len() - 1;
    let own = calldata("balanceOf(address)", &[T::Addr(PLAIN.into())]);
    calls.push(call(token, own, 1_000_000));
    let buy = json!({ "blockOverrides": { "number": format!("0x{:x}", at + 1), "time": format!("0x{:x}", time + 12) }, "stateOverrides": { PLAIN: { "balance": format!("0x{rich:x}") } }, "calls": calls });
    let r = simulate(http, chain, std::slice::from_ref(&buy), at).await?;
    let c = r[0]["calls"].as_array().filter(|c| c.len() == bought_at + 2)?;
    if c[..bought_at].iter().any(|c| c["status"] != "0x1") {
        return None;
    }
    let up = |pay: &str, want: &str| pay < want;
    let got = last_word(&c[bought_at + 1]);
    if c[bought_at]["status"] != "0x1" || got == 0 {
        return Some(Plain { bought: false, buy_tax: None, sold_after: None, sell_tax: None, all_tried: true });
    }
    let buy_tax = pool_says(&c[bought_at], &t.pool.address, up(money, token)).and_then(|(_, out)| pct(got as f64, out));
    let sell = swap_calls(n, &t.pool, token, money, got)?;
    // None: not tried. Some(None): refused. Else the tax taken.
    let later = |wait: u64| {
        let (buy, sell) = (buy.clone(), sell.clone());
        async move {
            let second = json!({ "blockOverrides": { "number": format!("0x{:x}", at + 2), "time": format!("0x{:x}", time + 24 + wait) }, "calls": sell });
            let r = simulate(http, chain, &[buy, second], at).await?;
            let c = r.last()?["calls"].as_array().filter(|c| c.len() == 2)?;
            let said = pool_says(&c[1], &t.pool.address, up(token, money)).filter(|s| s.1 > 0.0);
            Some(said.filter(|_| c[1]["status"] == "0x1").map(|s| pct(s.0, got as f64)))
        }
    };
    let now = later(0).await;
    if let Some(Some(tax)) = now {
        return Some(Plain { bought: true, buy_tax, sold_after: Some(0), sell_tax: tax, all_tried: true });
    }
    let (five, hour) = futures::join!(later(300), later(3600));
    let all_tried = now.is_some() && five.is_some() && hour.is_some();
    for (wait, r) in [(300, five), (3600, hour)] {
        if let Some(Some(tax)) = r {
            return Some(Plain { bought: true, buy_tax, sold_after: Some(wait), sell_tax: tax, all_tried });
        }
    }
    Some(Plain { bought: true, buy_tax, sold_after: None, sell_tax: None, all_tried })
}

fn not_tested(why: &str) -> Value {
    json!({ "tested": false, "result": "not tested", "why": why })
}

/// The buy and sell test of a token, kept 10 minutes (at most 2,000 tokens, under 3 MB).
pub async fn check(http: &reqwest::Client, chain: i64, token: &str) -> Value {
    static KEPT: LazyLock<Mutex<HashMap<(i64, String), (Instant, Value)>>> = LazyLock::new(Default::default);
    let key = (chain, token.to_lowercase());
    if let Some((at, v)) = KEPT.lock().unwrap().get(&key) && at.elapsed() < Duration::from_mins(10) {
        return v.clone();
    }
    let v = tokio::time::timeout(Duration::from_secs(12), check_at(http, chain, &key.1, None)).await.unwrap_or_else(|_| not_tested("the nodes did not answer in time"));
    if v["tested"] == true {
        let mut k = KEPT.lock().unwrap();
        if k.len() >= 2_000 {
            k.retain(|_, (at, _)| at.elapsed() < Duration::from_mins(10));
            if k.len() >= 2_000 {
                k.clear();
            }
        }
        k.insert(key, (Instant::now(), v.clone()));
    }
    v
}

async fn check_at(http: &reqwest::Client, chain: i64, token: &str, block: Option<u64>) -> Value {
    let Some(n) = net(chain) else { return not_tested("we have no exchange to test with on this chain") };
    if n.quotes.iter().any(|q| q.1 == token) {
        return not_tested("this is the money the test itself pays with");
    }
    let px = prices(http, chain, &n).await;
    if px[0] == 0.0 {
        return not_tested("no price for the chain's coin right now");
    }
    if !crate::onecall::on(chain) {
        return not_tested("the nodes of this chain do not run the test right now");
    }
    let code = trade_code(&n, px, token);
    let rich = json!({ AT: { "balance": format!("0x{:x}", 1u128 << 100) } });
    let Ok(b) = run(http, chain, AT, &code, rich, block, Duration::from_secs(6)).await else { return not_tested("the nodes did not run the test") };
    let names = n.dexes.iter().map(|d| d.name).collect::<Vec<_>>().join(", ");
    let t = match read_trade(&n, &b) {
        None => return not_tested("the answer of the node was not whole"),
        Some(Err(())) => return not_tested(&format!("no pool with at least ${MIN_POOL_USD} to buy it from, against {} or {} on {names}", n.quotes[0].0, n.quotes[1].0)),
        Some(Ok(t)) => t,
    };
    let p = plain_wallet(http, chain, &n, token, &t, px, block).await;
    answer(&n, &t, p.as_ref())
}

fn answer(n: &Net, t: &Trade, p: Option<&Plain>) -> Value {
    let (d, param) = t.pool.dex(n).map(|(d, p)| (Some(d), p)).unwrap_or((None, 0));
    let (bought, sold, wait) = match p {
        Some(p) => (p.bought, p.sold_after.is_some(), p.sold_after.unwrap_or(0)),
        None => (t.bought, t.sold, 0),
    };
    // A failed sale counts only when the plain wallet was refused at every waiting time. The first test alone stands in a
    // contract, which some tokens refuse, so its failure proves nothing.
    let could = if sold { Some(true) } else if bought && p.is_some_and(|p| p.all_tried) { Some(false) } else { None };
    let result = match could {
        Some(true) if wait > 0 => format!("could be sold in our test, but not right after buying: refused at once, passed {} minutes later", wait / 60),
        Some(true) => "could be sold in our test".into(),
        Some(false) => "could NOT be sold in our test, also not one hour after buying".into(),
        None if !bought => "could not be bought in our test, so selling was not tested".to_string(),
        None => "selling failed in a first test that is not proof; the full test did not run".into(),
    };
    let quote = n.quotes[t.pool.quote];
    let num = |x: Option<f64>| x.map(crate::pools::num).unwrap_or(Value::Null);
    let mut pool = json!({ "address": t.pool.address, "exchange": d.map(|d| d.name), "against": quote.0, "poolMoneyUsd": crate::pools::num(t.depth_usd.round()) });
    match d.map(|d| d.kind) {
        Some(Kind::V3) => pool["feePct"] = crate::pools::num(param as f64 / 10_000.0),
        Some(Kind::Cl) => pool["tickSpacing"] = json!(param),
        _ => {}
    }
    json!({
        "tested": true, "couldBeSold": could, "result": result,
        "waitSeconds": could.filter(|c| *c).map(|_| wait),
        "buyTaxPct": num(p.and_then(|p| p.buy_tax).or(t.buy_tax.filter(|_| t.bought))),
        "sellTaxPct": num(p.and_then(|p| p.sell_tax).or(t.sell_tax)),
        "sendTaxPct": num(t.send_tax),
        "paid": format!("{} {}", crate::lite::format_units(&t.paid.to_string(), quote.2 as usize), quote.0),
        "pool": pool,
        "steps": {
            "contractSameBlock": if !t.bought { "could not buy" } else if t.sold { "bought and sold" } else { "bought, sale refused" },
            "plainWalletLaterBlock": match p { None => "not run", Some(p) if !p.bought => "could not buy", Some(p) if p.sold_after.is_some() => "bought and sold", Some(p) if !p.all_tried => "bought, sale refused, not every waiting time tried", _ => "bought, sale refused" },
        },
        "note": "A pretended purchase and sale of a small amount in one pool, read from a node; nothing was sent. It says nothing about later: an owner may still be able to stop sales or change the tax.",
    })
}

// ---- what a wallet would really get ----

pub struct Sale {
    pub token: String,
    pub symbol: String,
    pub balance: String,
    /// What the pool asks for one token now.
    pub pool_price: f64,
    /// What selling the whole balance there would bring; None when the sale failed.
    pub sale_usd: Option<f64>,
    /// How much of the balance the pool could take, in percent.
    pub taken_pct: f64,
    pub pool: String,
    pub exchange: &'static str,
}

fn symbol(b: &[u8]) -> String {
    let raw = if word(b, 0) == 32 && word(b, 1) <= 32 { &b[64..64 + word(b, 1) as usize] } else { &b[..32] };
    let s: String = String::from_utf8_lossy(raw).chars().filter(|c| !c.is_control() && *c != '\u{fffd}').collect();
    if s.is_empty() { "?".into() } else { s }
}

fn read_sales(n: &Net, px: [f64; 2], tokens: &[String], b: &[u8]) -> Option<(usize, Vec<Sale>)> {
    if b.len() < 32 || !(b.len() - 32).is_multiple_of(ROW * 32) {
        return None;
    }
    let rows = b[32..].chunks(ROW * 32).filter_map(|r| {
        let token = tokens.get(word(r, 0) as usize)?.to_lowercase();
        let dec = Some(big(r, 2)).filter(|d| *d <= 36.0)? as i32;
        let quote = n.quotes.iter().position(|q| q.1 == word_addr(r, 8))?;
        let pool = Pool { address: word_addr(r, 6), place: word(r, 7) as usize, quote };
        let (d, _) = pool.dex(n)?;
        let up = token.as_str() < n.quotes[quote].1;
        // Money token for one unit of the token, in smallest units.
        let raw = if let Kind::V2 { .. } = d.kind {
            let (a, z) = (big(r, 10), big(r, 11));
            if up { z / a } else { a / z }
        } else {
            let p = (big(r, 12) / 2f64.powi(96)).powi(2);
            if up { p } else { 1.0 / p }
        };
        let unit = 10f64.powi(n.quotes[quote].2 as i32);
        let price = raw * 10f64.powi(dec) / unit * px[quote];
        let held = big(r, 1);
        (price.is_finite() && price > 0.0).then(|| Sale {
            symbol: symbol(&r[96..192]),
            balance: if held < u128::MAX as f64 { crate::lite::format_units(&word(r, 1).to_string(), dec as usize) } else { format!("{:e}", held / 10f64.powi(dec)) },
            pool_price: price,
            sale_usd: (big(r, 13) > 0.0).then(|| big(r, 14) / unit * px[quote]),
            taken_pct: (big(r, 15) / held * 1000.0).round() / 10.0,
            pool: pool.address.clone(),
            exchange: d.name,
            token,
        })
    });
    Some((word(b, 0) as usize, rows.collect()))
}

/// Pool price and sale value of tokens a wallet holds, in one call. Answers how many of the tokens were looked at (a node
/// with little gas stops early) and those with a pool. None when it did not run.
pub async fn sales(http: &reqwest::Client, chain: i64, wallet: &str, tokens: &[String], block: Option<u64>) -> Option<(usize, Vec<Sale>)> {
    let n = net(chain)?;
    // The money the pools pay with is left out: each sale before it would have added to that balance.
    let tokens: Vec<String> = tokens.iter().filter(|t| !n.quotes.iter().any(|q| t.eq_ignore_ascii_case(q.1))).cloned().collect();
    if tokens.is_empty() || !crate::onecall::on(chain) {
        return None;
    }
    let px = prices(http, chain, &n).await;
    if px[0] == 0.0 {
        return None;
    }
    let mut code = sale_code(&n, px, tokens.len());
    for t in &tokens {
        code.extend(<[u8; 20]>::try_from(unhex(t)).ok()?);
    }
    let b = run(http, chain, &wallet.to_lowercase(), &code, Value::Null, block, Duration::from_secs(4)).await.ok()?;
    read_sales(&n, px, &tokens, &b)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHAINS: [i64; 9] = [1, 8453, 56, 42161, 10, 137, 130, 43114, 4663];

    #[test]
    fn every_program_builds() {
        for c in CHAINS {
            let n = net(c).unwrap();
            let (a, b) = (trade_code(&n, [2000.0, 1.0], FRESH).len(), sale_code(&n, [2000.0, 1.0], 100).len());
            println!("{c}: test {a} bytes, wallet sale {b} bytes, {} pools looked for", 2 * venues(&n).len());
            assert!(a < 24_000 && b < 24_000);
            assert!(n.dexes.iter().all(|d| d.factory.len() == 42 && d.router.is_none_or(|r| r.0.len() == 42)));
            assert!(n.quotes.iter().all(|q| q.1.len() == 42 && q.1 == q.1.to_lowercase()));
        }
        assert!(net(324).is_none());
    }

    #[test]
    fn a_failed_first_test_is_no_proof() {
        let n = net(1).unwrap();
        let t = |sold| Trade { pool: Pool { address: FRESH.into(), place: 1, quote: 0 }, depth_usd: 5000.0, paid: 10u128.pow(16), bought: true, buy_tax: Some(5.0), send_tax: None, sold, sell_tax: None, hop: None };
        let p = |after, all| Plain { bought: true, buy_tax: Some(4.0), sold_after: after, sell_tax: Some(3.0), all_tried: all };
        assert_eq!(answer(&n, &t(false), None)["couldBeSold"], Value::Null);
        assert_eq!(answer(&n, &t(true), Some(&p(None, true)))["couldBeSold"], false);
        assert_eq!(answer(&n, &t(true), Some(&p(None, false)))["couldBeSold"], Value::Null);
        let v = answer(&n, &t(false), Some(&p(Some(3600), true)));
        assert!(v["couldBeSold"] == true && v["waitSeconds"] == 3600 && v["buyTaxPct"] == 4 && v["pool"]["exchange"] == "Uniswap V2" && v["paid"] == "0.01 WETH");
        assert!(!v.to_string().to_lowercase().contains("safe"));
    }

    #[test]
    fn symbols_in_both_shapes() {
        let mut b = vec![0u8; 96];
        (b[31], b[63]) = (32, 3);
        b[64..67].copy_from_slice(b"ABC");
        assert_eq!(symbol(&b), "ABC");
        let mut b = vec![0u8; 96];
        b[..3].copy_from_slice(b"MKR");
        assert_eq!((symbol(&b), symbol(&[0; 96])), ("MKR".into(), "?".into()));
    }

    fn http() -> reqwest::Client {
        reqwest::Client::builder().user_agent("check/1.0").build().unwrap()
    }

    async fn head(http: &reqwest::Client, chain: i64) -> u64 {
        let b = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_blockNumber", "params": [] });
        u64::from_str_radix(crate::rpcpool::post(http, chain, &b, Duration::from_secs(8)).await.unwrap()["result"].as_str().unwrap().trim_start_matches("0x"), 16).unwrap()
    }

    /// Well known tokens of every chain: nearly all must pass, and what does not is printed.
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn common_tokens_live() {
        let http = http();
        crate::rpcpool::rank(&http).await;
        use futures::StreamExt;
        let one = |c: i64| {
            let http = http.clone();
            async move {
                let list = crate::tokens::token_list(&http, c).await;
                let l: Vec<(String, String)> = list.iter().filter(|t| t.price.is_some() && !t.address.starts_with("0x00000000000000")).take(40).map(|t| (t.symbol.clone(), t.address.clone())).collect();
                let f: Vec<futures::future::BoxFuture<'_, (String, Value, u128)>> = l.into_iter().map(|(s, a)| { let http = &http; Box::pin(async move { let at = Instant::now(); (s, check_at(http, c, &a, None).await, at.elapsed().as_millis()) }) as _ }).collect();
                (c, futures::stream::iter(f).buffered(2).collect().await)
            }
        };
        let all: Vec<(i64, Vec<(String, Value, u128)>)> = futures::stream::iter(CHAINS.map(one)).buffered(5).collect().await;
        let mut refused = 0;
        for (c, l) in all {
            let n = |f: &dyn Fn(&Value) -> bool| l.iter().filter(|x| f(&x.1)).count();
            let mut ms: Vec<u128> = l.iter().filter(|x| x.1["tested"] == true).map(|x| x.2).collect();
            ms.sort();
            println!("{c}: {} tokens, sold {}, refused {}, not clear {}, not tested {}; middle {:?} ms", l.len(), n(&|v| v["couldBeSold"] == true), n(&|v| v["couldBeSold"] == false), n(&|v| v["tested"] == true && v["couldBeSold"].is_null()), n(&|v| v["tested"] == false), ms.get(ms.len() / 2));
            refused += n(&|v| v["couldBeSold"] == false);
            l.iter().filter(|x| x.1["tested"] == true).filter(|x| x.1["couldBeSold"] != true || x.1["steps"]["plainWalletLaterBlock"] != "bought and sold").for_each(|x| println!("   {}: {} {} {} {}", x.0, x.1["result"], x.1["why"], x.1["steps"], x.1["pool"]));
        }
        assert!(refused <= 2);
    }

    /// The sale of whole balances against the exchanges' own quoters at the same block.
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn sales_match_the_quoters_live() {
        let http = http();
        for (c, quoter, w) in [(1, "0x61ffe014ba17989e743c5f6cb21bf9697530b21e", "0xd8da6bf26964af9d7eed9e03e53415d37aa96045"), (8453, "0x3d4e44eb1374240ce5f1b871ab261cd16335b76a", "0xd8da6bf26964af9d7eed9e03e53415d37aa96045"), (1, "0x61ffe014ba17989e743c5f6cb21bf9697530b21e", "0x28c6c06298d514db089934071355e5743bf21d60")] {
            let at = head(&http, c).await - 3;
            let list = crate::tokens::token_list(&http, c).await;
            let l: Vec<String> = list.iter().map(|t| t.address.clone()).filter(|t| !t.starts_with("0x00000000000000")).take(1000).collect();
            let held = crate::held::read(&http, c, &[(w.to_string(), l.clone())], Some(at), Duration::from_secs(8)).await.unwrap();
            let l: Vec<String> = l.into_iter().zip(&held[0].got).filter(|x| x.1.is_some_and(|b| b > 0)).map(|x| x.0).take(100).collect();
            let n = net(c).unwrap();
            let px = prices(&http, c, &n).await;
            let t = Instant::now();
            let (seen, got) = sales(&http, c, w, &l, Some(at)).await.expect("sales did not run");
            println!("{c} {w}: {} held, {seen} looked at, {} with a pool, {} ms", l.len(), got.len(), t.elapsed().as_millis());
            let (mut same, mut odd, mut none, mut near, mut far) = (0, 0, 0, 0, 0);
            for s in &got {
                let tok = list.iter().find(|x| x.address == s.token).unwrap();
                if let Some(p) = tok.price {
                    if (s.pool_price / p - 1.0).abs() < 0.03 { near += 1 } else { far += 1 }
                }
                let raw = held[0].got[list.iter().map(|t| &t.address).filter(|t| !t.starts_with("0x00000000000000")).position(|a| *a == s.token).unwrap()].unwrap();
                // The pool's fee and money token, from the pool itself.
                let r = crate::positions::mc_usual(&http, c, &["token0()", "token1()", "fee()"].map(|f| (s.pool.clone(), unhex(&calldata(f, &[])))), Some(at)).await;
                let (t0, t1) = (word_addr(r[0].as_ref().unwrap(), 0), word_addr(r[1].as_ref().unwrap(), 0));
                let money = if t0 == s.token { t1 } else { t0 };
                let (a, qi) = (|x: &str| T::Addr(x.into()), n.quotes.iter().position(|q| q.1 == money).unwrap());
                let ask = match s.exchange {
                    "Uniswap V3" => (quoter.to_string(), calldata("quoteExactInputSingle((address,address,uint256,uint24,uint160))", &[T::Tup(vec![a(&s.token), a(&money), T::U(raw), T::U(word(r[2].as_ref().unwrap(), 0)), T::U(0)])])),
                    "Uniswap V2" | "SushiSwap" => (n.dexes.iter().find(|d| d.name == s.exchange).unwrap().router.unwrap().0.to_string(), calldata("getAmountsOut(uint256,address[])", &[T::U(raw), T::Arr(vec![a(&s.token), a(&money)])])),
                    _ => continue,
                };
                let q = crate::positions::mc_usual(&http, c, &[(ask.0, unhex(&ask.1))], Some(at)).await;
                let q = q[0].as_ref().map(|b| word(b, if s.exchange == "Uniswap V3" { 0 } else { 3 }) as f64 / 10f64.powi(n.quotes[qi].2 as i32) * px[qi]);
                match (s.sale_usd, q) {
                    (Some(x), Some(q)) if (x / q - 1.0).abs() < 1e-3 => same += 1,
                    (None, _) | (_, None) => none += 1,
                    (Some(x), Some(q)) => {
                        odd += 1;
                        println!("   {} {} {}: ours ${x:.4}, quoter ${q:.4}, taken {}%", s.symbol, s.exchange, s.pool, s.taken_pct);
                    }
                }
            }
            println!("   equal to the quoter {same}, different {odd}, no sale or no quote {none}; pool price within 3% of the list {near}, further {far}");
        }
    }

    /// The tool as people call it: the usual fields stay, saleTest is added, a trap gets a flag.
    #[tokio::test]
    #[ignore = "asks public nodes and GoPlus"]
    async fn in_quick_token_check_live() {
        for (c, t) in [("ethereum", "0x81347c1c0a79c32ed57d57ebb0fc63334b1e44fa"), ("base", "0x532f27101965dd16442e59d40670faf5ebb142e4"), ("linea", "0x176211869ca2b568f2a7d4ee941e073a821ee1ff")] {
            let a = serde_json::Map::from_iter([("chain".to_string(), json!(c)), ("token".to_string(), json!(t))]);
            let at = Instant::now();
            let v = crate::lite::quick_token_check(&a, &http()).await.unwrap_or_else(|e| panic!("{}", e.0));
            println!("{c} in {} ms: {v}", at.elapsed().as_millis());
            assert!(v["checked"].is_boolean() && v["saleTest"]["tested"].is_boolean());
            assert_eq!(v["saleTest"]["couldBeSold"] == false, v["flags"].to_string().contains("our own test"));
        }
    }

    /// Known tokens: ones that trade freely, with a tax, with a waiting time, and that cannot be sold.
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn known_tokens_live() {
        let http = http();
        let l = [
            (1, "PEPE", "0x6982508145454ce325ddbe47a25d4ec3d2311933"), (1, "UNI", "0x1f9840a85d5af5bf1d1762f925bdaddc4201f984"),
            (1, "HaYeKF", "0x66ddce67cf2b3b499c5f953eee49a25432ca3333"), (1, "FLOP", "0x81347c1c0a79c32ed57d57ebb0fc63334b1e44fa"),
            (1, "PQAI", "0x442d920d91f6f20781a62c81d78998e9cd6ae677"), (1, "TENEO", "0x4cface192390327c517c047c9651054206ed2ff4"), (1, "HNON", "0xac4fff6da1bf7a51f9050b659222208e17c436d8"),
            (8453, "DEGEN", "0x4ed4e862860bed51a9570b96d89af5e1b0efefed"), (8453, "KIBBLE", "0x64cc19a52f4d631ef5be07947caba14ae00c52eb"), (8453, "AERO", "0x940181a94a35a4569e4529a3cdfb74e38fd98631"), (8453, "BRETT", "0x532f27101965dd16442e59d40670faf5ebb142e4"),
            (56, "CAKE", "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82"), (56, "FLOKI", "0xfb5b838b6cfeedc2873ab27866079ac55363d37e"),
            (42161, "ARB", "0x912ce59144191c1204e64559fe8253a0e49e6548"), (10, "OP", "0x4200000000000000000000000000000000000042"), (137, "LINK", "0x53e0bca35ec356bd5dddfebbd1fc0fd03fabad39"),
        ];
        use futures::StreamExt;
        let f: Vec<futures::future::BoxFuture<'_, _>> = l.iter().map(|(c, s, t)| { let http = &http; Box::pin(async move { let at = Instant::now(); (*c, *s, check_at(http, *c, t, None).await, at.elapsed().as_millis()) }) as _ }).collect();
        futures::stream::iter(f).buffered(3).for_each(|(c, s, v, ms): (i64, &str, Value, u128)| async move {
            println!("{c} {s}: {} | buy {} sell {} send {} | {} | {} in {} | {} | {ms} ms", v["result"], v["buyTaxPct"], v["sellTaxPct"], v["sendTaxPct"], v["steps"], v["paid"], v["pool"], v["why"]);
        }).await;
    }
}
