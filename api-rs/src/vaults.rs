//! Standard vaults (ERC-4626) of every maker, found by their shape and not one project at a time. Each logs the same
//! Deposit event, so blocks are searched for that event with no address given: first samples over the last 30 days, then
//! only new blocks. One small program per chain (onecall.rs) then reads coin, size and share price of all of them, the
//! share price of some days ago gives the real rate, and once a day a deposit and a withdrawal are pretended in each.
//!
//! The shape says nothing about who made a vault. The maker counts as known only when the address is in BTB's registry
//! or in the list of a project BTB reads (ownrates.rs, makers.rs); every other vault is `unverified`: left out unless asked for, never recommended,
//! never in compare_yield. Memory: at most MOST_VAULTS vaults a chain at about 1 KB each: 30 MB if every chain were full, about 1 MB for
//! the 1,870 vaults of the first two rounds (2026-12-25).

use crate::onecall::{asm, AT};
use crate::poolsync::{hexb, sel, u256_f, word_addr};
use crate::tools::{bad, limit, opt_bool, opt_num, opt_str, Ctx, ToolError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, LazyLock, RwLock};
use std::time::Duration;

#[path = "threef.rs"]
mod threef;

/// keccak256("Deposit(address,address,uint256,uint256)")
const DEPOSIT: &str = "0xdcbc1c05240f31ff3ad067ef1ee35ce4997762752e3a095284754544f4c709d7";
/// Ember's vaults have the standard shape and log a deposit of their own with the vault first (seen on Bitwise Premium+,
/// 0xbc5d3722 on Ethereum, 2026-12-28: 183 of these in 14 days and not one standard one).
const DEPOSIT_EMBER: &str = "0x2f319f08ae3fcb401c4325ba57ae57a5d38a443aca074042d7b0329c69dec991";

/// (chain, blocks per search, nodes). Most nodes of the pool refuse a log search without an address, and a refusal there
/// would rest a node that is good for everything else, so this list is separate. Checked on 2026-12-25.
const LOGS: &[(i64, u64, &[&str])] = &[
    (8453, 9_000, &["https://base.gateway.tenderly.co", "https://gateway.tenderly.co/public/base"]),
    (1, 900, &["https://gateway.tenderly.co/public/mainnet", "https://eth.api.pocket.network"]),
    (42161, 9_900, &["https://arb1.arbitrum.io/rpc", "https://public-arb-mainnet.fastnode.io"]),
    (56, 4_900, &["https://bnb.api.onfinality.io/public", "https://bsc.api.pocket.network"]),
    (10, 4_900, &["https://mainnet.optimism.io", "https://optimism.gateway.tenderly.co"]),
    (137, 9_900, &["https://poly.api.pocket.network", "https://polygon.gateway.tenderly.co"]),
    (43114, 4_900, &["https://avalanche.gateway.tenderly.co", "https://avax.api.pocket.network"]),
    (130, 9_900, &["https://unichain.gateway.tenderly.co", "https://unichain.api.pocket.network"]),
    (4663, 9_900, &["https://rpc.mainnet.chain.robinhood.com", "https://robinhood.api.pocket.network"]),
    (999, 9_900, &["https://hyperliquid.api.onfinality.io/evm/public", "https://rpc.hyperlend.finance"]),
    (143, 900, &["https://rpc2.monad.xyz", "https://rpc3.monad.xyz"]),
    (5042, 4_900, &["https://rpc.mainnet.arc.io", "https://rpc.quicknode.mainnet.arc.io"]),
    (146, 9_900, &["https://rpc.soniclabs.com", "https://sonic.gateway.tenderly.co"]),
    (9745, 9_900, &["https://rpc.plasma.to", "https://plasma.gateway.tenderly.co"]),
    (80094, 9_900, &["https://rpc.berachain.com", "https://bera.api.pocket.network"]),
    (57073, 9_900, &["https://rpc-qnd.inkonchain.com", "https://ink.api.pocket.network"]),
    (100, 900, &["https://rpc.gnosischain.com"]),
    (59144, 9_900, &["https://rpc.linea.build"]),
    (5000, 9_900, &["https://rpc.mantle.xyz", "https://mantle.api.pocket.network"]),
    (534352, 9_900, &["https://rpc.scroll.io"]),
];

/// Samples over the last 30 days, and how many searches one round makes for a chain.
const SAMPLES: u64 = 240;
const PER_ROUND: usize = 40;
const DAYS: u64 = 30;
/// When the samples are read every block is, one window after the other: this many days back, or this many windows. A
/// vault can hold millions and get no deposit for months.
const DEEP_DAYS: u64 = 400;
const DEEP: u64 = 3_200;
const PAUSE: Duration = Duration::from_millis(1_500);
const ROUND: Duration = Duration::from_mins(60);
const FIRST: Duration = Duration::from_mins(5);
const MOST_VAULTS: usize = 1_500;
const MOST_OTHERS: usize = 4_000;
const DAY: i64 = 86_400;
/// A price is the one from 7 or 30 days ago only when it is this near; otherwise a node is asked, at most this often.
const NEAR: i64 = DAY / 2;
const ASK_PAST: i64 = 6 * 3600;
/// What is pretended to go in, in dollars.
const TRY_USD: f64 = 1_000.0;
/// Shares to ask the price of: many, because a share can have 18 decimals over a coin with 6.
const SHARES: u128 = crate::morpho_blue::SHARES;
const MAX: [u8; 32] = [0xff; 32];
/// How a contract names the chain's own gas coin.
pub const GAS_COIN: &str = "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";

/// The coin whose price a coin has, when no source prices it by itself.
fn priced_as(chain: i64, coin: &str) -> (i64, String) {
    match (chain, coin) {
        // Monad's gas coin as WMON.
        (143, GAS_COIN) => (143, "0x3bd359c1119da7da1d913d1c4d2b7c461115433a".into()),
        // Treehouse counts in units of its own that are wstETH one to one.
        (1, "0x1b6238e95bbcabee58997c99badd4154ad68ba92") => (1, "0x7f39c581f595b53c5cb19bd0b3f8da6c935e2ca0".into()),
        // Hastra's wYLDS: its contract mints and redeems it one to one for USDC. Most of its chains have no pool for it.
        (1, "0x6ad038ca6c04e885630851278ca0a856ad9a66cc") => (1, "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48".into()),
        (8453, "0x85adb3fdc2b052cd178089df87b79fbfdafe3cf4") => (8453, "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913".into()),
        (43114 | 57073, "0xda962f7a0308e9d4f2f60c5aab94f173c26d1a1d") => (1, "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48".into()),
        (c, a) => (c, crate::tokens::wrapped_native(c).filter(|_| a == GAS_COIN).unwrap_or(a).to_string()),
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Chain {
    /// The newest block searched.
    #[serde(default)]
    up_to: u64,
    /// The block the samples look back from, how many there are to read, were read, and got no answer.
    #[serde(default)]
    top: u64,
    #[serde(default)]
    goal: u64,
    #[serde(default)]
    done: u64,
    #[serde(default)]
    missed: u64,
    /// Windows read without a gap, back from `top`.
    #[serde(default)]
    deep: u64,
    #[serde(default)]
    block_secs: f64,
    /// When sizes were last read, a deposit last pretended and the past last asked for (seconds).
    #[serde(default)]
    read: i64,
    #[serde(default)]
    tried: i64,
    #[serde(default)]
    past_asked: i64,
    vaults: BTreeMap<String, Vault>,
    /// Addresses that log the same event and are no vault, and when that was seen: asked again after a day,
    /// because one bad answer must not hide a vault for long.
    others: BTreeMap<String, i64>,
    coins: BTreeMap<String, Coin>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Vault {
    coin: String,
    name: String,
    symbol: String,
    dec: u32,
    /// Whole coins inside, and whole coins per whole share.
    total: f64,
    price: f64,
    usd: Option<f64>,
    maker: Option<String>,
    /// The contract counts only what is not lent out, or gives no total: `usd` is then its shares times their price.
    #[serde(default)]
    lent: bool,
    /// Why its numbers cannot be true.
    doubt: Option<String>,
    /// Share price on past days: (seconds, price).
    notes: Vec<(i64, f64)>,
    test: Option<Test>,
    /// Rounds in a row without an answer: its numbers are old, so it is not shown.
    #[serde(default)]
    silent: u32,
    /// BTB builds nothing for it: where to go instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    only: Option<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Coin {
    symbol: String,
    dec: u32,
    /// Where the coin keeps the balance of our made up address; empty when not found.
    slot: String,
    at: i64,
}

#[derive(Clone, Serialize, Deserialize)]
struct Test {
    at: i64,
    usd: f64,
    works: bool,
    /// Share of the money that came back at once, 0 to 1.
    back: f64,
    /// Not in the same block, but two minutes later.
    #[serde(default)]
    wait: bool,
}

static ALL: LazyLock<RwLock<HashMap<i64, Arc<Chain>>>> = LazyLock::new(Default::default);

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

// ---- finding them ----

/// At most this much of one log answer is read; a longer one counts as no answer.
const LONGEST_LOGS: usize = 12_000_000;

/// The addresses that logged a deposit in these blocks; None when no node answered.
async fn deposits(http: &reqwest::Client, chain: i64, from: u64, to: u64) -> Option<HashSet<String>> {
    #[derive(Deserialize)]
    struct Log {
        address: String,
    }
    #[derive(Deserialize)]
    struct Logs {
        result: Option<Vec<Log>>,
    }
    let nodes = LOGS.iter().find(|c| c.0 == chain)?.2;
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getLogs", "params": [{ "topics": [[DEPOSIT, DEPOSIT_EMBER]], "fromBlock": format!("0x{from:x}"), "toBlock": format!("0x{to:x}") }] });
    for k in 0..nodes.len().max(2) {
        // The nodes take turns, so none gets all the searches.
        let url = nodes[(to as usize / 7 + k) % nodes.len()];
        if let Ok(mut r) = http.post(url).json(&body).timeout(Duration::from_secs(20)).send().await && r.status().is_success() {
            let mut text = Vec::new();
            while let Ok(Some(c)) = r.chunk().await {
                text.extend_from_slice(&c);
                if text.len() > LONGEST_LOGS {
                    break;
                }
            }
            if let Ok(Logs { result: Some(l) }) = serde_json::from_slice(&text) {
                return Some(l.into_iter().map(|l| l.address.to_lowercase()).collect());
            }
        }
        tokio::time::sleep(PAUSE).await;
    }
    None
}

/// Which window sample `i` reads: spread over all of them from the start, each once.
fn window(i: u64, goal: u64, windows: u64) -> u64 {
    let gcd = |mut a: u64, mut b: u64| { while b > 0 { (a, b) = (b, a % b); } a };
    let mut step = (goal as f64 * 0.618) as u64 + 1;
    while gcd(step, goal) != 1 {
        step += 1;
    }
    (i * step % goal) * windows / goal
}

async fn block(http: &reqwest::Client, chain: i64, tag: String) -> Option<(u64, i64)> {
    let v = crate::rpcpool::post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getBlockByNumber", "params": [tag, false] }), Duration::from_secs(12)).await.ok()?;
    let h = |k: &str| v["result"][k].as_str().and_then(|x| u64::from_str_radix(x.trim_start_matches("0x"), 16).ok());
    Some((h("number")?, h("timestamp")? as i64))
}

/// Vaults found by a long search on 2026-12-28 (every block of a month, and further back on slower chains), so a new
/// server knows them at once: one line per chain, its id and then the addresses.
fn seeds(chain: i64) -> impl Iterator<Item = String> {
    include_str!("vault_seeds.txt").lines().filter_map(move |l| l.split_once(' ').filter(|x| x.0.parse() == Ok(chain))).flat_map(|x| x.1.split(' ')).map(String::from)
}

/// One round of log searches: the new blocks first, then some of the samples. Returns the addresses seen.
async fn search(http: &reqwest::Client, chain: i64, c: &mut Chain, head: u64, most: usize) -> HashSet<String> {
    let span = LOGS.iter().find(|l| l.0 == chain).map_or(900, |l| l.1);
    let mut seen = HashSet::new();
    if c.top == 0 {
        let windows = (DAYS as f64 * 86_400.0 / c.block_secs.max(0.01)) as u64 / span;
        (c.top, c.up_to, c.goal) = (head, head, windows.clamp(1, SAMPLES));
    }
    let mut left = most;
    // After a long stop only every so many of the missing blocks are read: a vault in use shows up again.
    let gap = head.saturating_sub(c.up_to);
    if gap > span / 4 {
        let parts = gap.div_ceil(span);
        let step = parts.div_ceil(most as u64 / 2).max(1);
        for k in (0..parts).step_by(step as usize) {
            let from = c.up_to + 1 + k * span;
            if let Some(l) = deposits(http, chain, from, (from + span - 1).min(head)).await {
                seen.extend(l);
            }
            left = left.saturating_sub(1);
            tokio::time::sleep(PAUSE).await;
        }
        c.up_to = head;
    }
    let windows = ((DAYS as f64 * 86_400.0 / c.block_secs.max(0.01)) as u64 / span).max(c.goal);
    while c.done < c.goal && left > 0 {
        let to = c.top.saturating_sub(window(c.done, c.goal, windows) * span);
        match deposits(http, chain, to.saturating_sub(span - 1), to).await {
            Some(l) => seen.extend(l),
            None => c.missed += 1,
        }
        c.done += 1;
        left -= 1;
        tokio::time::sleep(PAUSE).await;
    }
    let all = deep_windows(c.block_secs, span);
    let mut silent = 0;
    while c.deep < all && left > 0 && silent < 3 {
        let to = c.top.saturating_sub(c.deep * span);
        match deposits(http, chain, to.saturating_sub(span - 1), to).await {
            Some(l) => (c.deep, silent) = (c.deep + 1, { seen.extend(l); 0 }),
            // Asked again in the next round, so there is no hole; the last one of a chain that is too young is passed.
            None => silent += 1,
        }
        left -= 1;
        tokio::time::sleep(PAUSE).await;
    }
    seen
}

fn deep_windows(block_secs: f64, span: u64) -> u64 {
    ((DEEP_DAYS as f64 * 86_400.0 / block_secs.max(0.01)) as u64 / span).min(DEEP)
}

// ---- reading them ----

/// For each address in the data after the code the same few questions, one word per answer, all ones when a question got
/// none. First come two words: how many addresses were done before the gas ran low, and the time of the block.
fn ask_code(n: usize, asks: &[(&str, Option<String>)]) -> Vec<u8> {
    let out = (0x400 + 20 * n).div_ceil(32) * 32 + 32;
    let body: String = asks
        .iter()
        .map(|(sig, arg)| {
            let (arg, len) = arg.as_ref().map_or((String::new(), 4), |a| (format!("{a} 0x84 MSTORE "), 36));
            format!(
                "0x{} 224 SHL 0x80 MSTORE {arg} 0 0x60 MSTORE 32 0x60 {len} 0x80 0x40 MLOAD {ASK_GAS} STATICCALL 31 RETURNDATASIZE GT AND
                 DUP1 0x60 MLOAD MUL SWAP1 ISZERO 0 SUB OR 0x20 MLOAD MSTORE 0x20 MLOAD 32 ADD 0x20 MSTORE ",
                hex(&sel(sig))
            )
        })
        .collect();
    asm(&format!(
        "{} @END 0x400 CODECOPY {} 0x20 MSTORE
         next: 0 MLOAD {n} GT ISZERO @fin JUMPI {} GAS LT @fin JUMPI
           0 MLOAD 20 MUL 0x400 ADD MLOAD 96 SHR 0x40 MSTORE {body}
           0 MLOAD 1 ADD 0 MSTORE @next JUMP
         fin: 0 MLOAD {out} MSTORE TIMESTAMP {} MSTORE {out} 0x20 MLOAD SUB {out} RETURN",
        20 * n,
        out + 64,
        asks.len() as u64 * ASK_GAS + 500_000,
        out + 32
    ))
}
const ASK_GAS: u64 = 2_500_000;
/// Vaults of one round asked again without that limit.
const MOST_HEAVY: usize = 120;

/// HyperEVM vaults read prices and balances of HyperCore, which only some nodes can answer: the others make a good vault
/// look closed. The first always answers with its newest state, whatever block is asked; the second keeps old state.
const HYPER: [&str; 2] = ["https://rpc.hyperliquid.xyz/evm", "https://hyperliquid.drpc.org"];

/// Runs a program at our made up address; None when no node did, after a second try. Monad gives a call 8 million gas
/// unless it asks for more. The block is always a fixed one, so a refusal here never stops other reads from trying.
async fn program(http: &reqwest::Client, chain: i64, code: &[u8], others: &Value, at: u64) -> Option<Vec<u8>> {
    // Inside a bundle programs still run: a try does not depend on the steps before it.
    if !crate::onecall::on(chain) && !crate::rpcpool::is_after() {
        return None;
    }
    if chain != 143 && chain != 999 {
        for wait in [0, 1_500] {
            tokio::time::sleep(Duration::from_millis(wait)).await;
            match crate::onecall::run(http, chain, AT, code, others.clone(), Some(at), Duration::from_secs(10)).await {
                Ok(b) => return Some(b),
                Err(crate::onecall::Fail::TooMuch) => return None,
                Err(_) => {}
            }
        }
        return None;
    }
    let mut over = if others.is_object() { others.clone() } else { json!({}) };
    over[AT]["code"] = json!(format!("0x{}", hex(code)));
    let mut call = json!({ "to": AT, "data": "0x" });
    if chain == 143 {
        call["gas"] = json!("0x1c9c380");
    }
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_call", "params": [call, format!("0x{at:x}"), over] });
    let bytes = |v: &Value| v["result"].as_str().filter(|h| h.len() > 2).map(hexb);
    if chain == 143 {
        return bytes(&crate::rpcpool::post_program(http, chain, &body, Duration::from_secs(10)).await.ok()?);
    }
    for url in HYPER {
        if let Ok(r) = http.post(url).json(&body).timeout(Duration::from_secs(10)).send().await && let Ok(v) = r.json::<Value>().await && let Some(b) = bytes(&v) {
            return Some(b);
        }
    }
    None
}

type Words = Vec<Option<[u8; 32]>>;

/// The questions for every address (answers in order, None for one that failed) and the time of the block read. None
/// when no node ran the program to the end, or parts came from blocks more than ten minutes apart.
async fn ask(http: &reqwest::Client, chain: i64, addrs: &[String], asks: &[(&str, Option<String>)], others: Value, at: u64) -> Option<(Vec<Words>, i64)> {
    let (mut out, mut time) = (Vec::with_capacity(addrs.len()), None);
    for part in addrs.chunks(150) {
        let mut k = 0;
        for _ in 0..12 {
            if k == part.len() {
                break;
            }
            let mut code = ask_code(part.len() - k, asks);
            part[k..].iter().for_each(|a| code.extend(hexb(a)));
            let b = program(http, chain, &code, &others, at).await?;
            let words: Vec<[u8; 32]> = b.chunks_exact(32).map(|w| w.try_into().unwrap()).collect();
            let done = u256_f(words.first()?, 0) as usize;
            let t = u256_f(words.get(1)?, 0) as i64;
            if done == 0 || done > part.len() - k || words.len() != 2 + done * asks.len() || (*time.get_or_insert(t) - t).abs() > 600 {
                return None;
            }
            out.extend(words[2..].chunks(asks.len()).map(|r| r.iter().map(|w| (*w != MAX).then_some(*w)).collect::<Words>()));
            k += done;
        }
        if k < part.len() {
            return None;
        }
    }
    Some((out, time?))
}

/// The same through the usual way, for when the program gives nothing.
async fn ask_usual(http: &reqwest::Client, chain: i64, addrs: &[String], asks: &[(&str, Option<String>)]) -> Option<Vec<Words>> {
    let data: Vec<Vec<u8>> = asks.iter().map(|(sig, arg)| { let mut d = sel(sig); d.extend(arg.iter().flat_map(|a| word(a))); d }).collect();
    let calls: Vec<(String, Vec<u8>)> = addrs.iter().flat_map(|a| data.iter().map(move |d| (a.clone(), d.clone()))).collect();
    let (r, missed) = crate::missed::trial(crate::positions::mc(http, chain, &calls)).await;
    missed.is_empty().then(|| r.chunks(asks.len()).map(|c| c.iter().map(|b| b.as_ref().and_then(|b| b.get(..32)?.try_into().ok())).collect()).collect())
}

/// A number as the word a contract takes (hex with 0x, or decimal).
fn word(x: &str) -> [u8; 32] {
    match x.strip_prefix("0x") {
        Some(h) => ruint::aliases::U256::from_str_radix(h, 16),
        None => ruint::aliases::U256::from_str_radix(x, 10),
    }
    .unwrap_or_default()
    .to_be_bytes()
}

async fn ask_any(http: &reqwest::Client, chain: i64, addrs: &[String], asks: &[(&str, Option<String>)], at: u64) -> Option<Vec<Words>> {
    if addrs.is_empty() {
        return Some(vec![]);
    }
    if crate::onecall::on(chain) && let Some((r, _)) = ask(http, chain, addrs, asks, Value::Null, at).await {
        return Some(r);
    }
    crate::onecall::fell_back();
    ask_usual(http, chain, addrs, asks).await
}

/// The block `days` before `head`, by the speed of the blocks between `seen` and `head`.
fn nearer(head: (u64, i64), seen: (u64, i64), days: f64) -> Option<u64> {
    let per = (head.1 - seen.1) as f64 / head.0.checked_sub(seen.0).filter(|n| *n > 0)? as f64;
    head.0.checked_sub((days * 86_400.0 / per.max(0.01)) as u64)
}

/// Whether a note is there from about `days` ago.
fn has_note(v: &Vault, t: i64, days: i64) -> bool {
    v.notes.iter().any(|n| (t - n.0 - days * DAY).abs() <= NEAR)
}

/// Share prices (coins in base units for SHARES) `days` ago and when that was. None where no free node keeps that state.
async fn past_prices(http: &reqwest::Client, chain: i64, addrs: &[String], days: f64, head: (u64, i64), block_secs: f64) -> Option<(Vec<Option<f64>>, i64)> {
    let asks = [("convertToAssets(uint256)", Some(SHARES.to_string()))];
    let at = head.0.checked_sub((days * 86_400.0 / block_secs.max(0.01)) as u64)?;
    if crate::onecall::on(chain) && let Some((mut r, mut t)) = ask(http, chain, addrs, &asks, Value::Null, at).await && (0.5..2.0).contains(&((head.1 - t) as f64 / (days * 86_400.0))) {
        // Blocks were faster or slower than guessed: once more, with the speed really seen.
        if ((head.1 - t) as f64 - days * 86_400.0).abs() > 3_600.0 && let Some(at) = nearer(head, (at, t), days) && let Some((r2, t2)) = ask(http, chain, addrs, &asks, Value::Null, at).await && ((head.1 - t2) as f64 - days * 86_400.0).abs() < ((head.1 - t) as f64 - days * 86_400.0).abs() {
            (r, t) = (r2, t2);
        }
        return Some((r.iter().map(|w| w[0].map(|w| u256_f(&w, 0))).collect(), t));
    }
    crate::onecall::fell_back();
    let calls: Vec<_> = addrs.iter().map(|a| (a.clone(), crate::ownrates::with_num(asks[0].0, SHARES))).collect();
    let (got, missed) = crate::missed::trial(crate::ownrates::past(http, chain, days, &calls)).await;
    let (r, secs) = got.ok().filter(|_| missed.is_empty())?;
    Some(((0..addrs.len()).map(|i| crate::ownrates::at(&r, i, 0)).collect(), head.1 - secs as i64))
}

/// What a contract calls itself: short, printable, and never a link.
fn clean(s: &str) -> String {
    let t: String = s.chars().filter(|c| !c.is_control() && !matches!(*c, '<' | '>' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}')).take(60).collect();
    let l = t.to_lowercase();
    if ["http", "www.", ".com", ".org", ".xyz", ".io/", "t.me"].iter().any(|x| l.contains(x)) { String::new() } else { t.trim().to_string() }
}

fn text(b: &Option<Vec<u8>>) -> String {
    b.as_ref().and_then(|b| crate::swap::decode_string(&format!("0x{}", hex(b))).or_else(|| (b.len() == 32).then(|| String::from_utf8_lossy(b).trim_end_matches('\0').to_string()))).map(|s| clean(&s)).unwrap_or_default()
}

/// Some lending vaults count only the cash still in them, so one with $107M out on loan says it holds $2. Their shares
/// times the share price is the real size. Believed only of a maker BTB knows: anyone can write a contract with a price.
fn lent_out(total: f64, worth: f64, known: bool) -> bool {
    known && worth.is_finite() && worth > total * 1.1
}

/// Why the numbers of a vault cannot be true. `supply`: whole shares; `exists`: whole coins that exist on the chain.
fn doubt(total: f64, price: f64, supply: f64, exists: Option<f64>, known: bool) -> Option<String> {
    let worth = supply * price;
    if !(total.is_finite() && price.is_finite() && price > 0.0) {
        return Some("it gives no usable share price".into());
    }
    if (total > 0.0 || worth > 0.0) && (worth - total).abs() > 0.1 * total && !lent_out(total, worth, known) {
        return Some("its shares times their price do not add up to what it says it holds".into());
    }
    // What is lent out is lent again, so a real lending vault can count a coin twice.
    if !known && exists.is_some_and(|e| total > e * 1.001) {
        return Some("it says it holds more of its coin than exists on this chain".into());
    }
    None
}

// ---- pretending a deposit ----

/// Every place where the common token contracts keep the balance of our made up address.
fn slots() -> &'static [String] {
    static S: LazyLock<Vec<String>> = LazyLock::new(|| {
        let me = word(AT);
        let pair = |a: [u8; 32], b: [u8; 32]| format!("0x{}", hex(&crate::launchpads::keccak(&[a, b].concat())));
        let at = |n: u64| word(&n.to_string());
        // Solidity mappings, Vyper's order, OpenZeppelin's named place, Solady's.
        let mut v: Vec<String> = (0..=110).chain([151, 201, 251, 301]).map(|n| pair(me, at(n))).collect();
        v.extend((0..=20).map(|n| pair(at(n), me)));
        v.push(pair(me, word("0x52c63247e1f47db19d5ce0460030c497f067ca4cebf71ba98eeadabe20bace00")));
        let mut solady = me[12..].to_vec();
        solady.extend([0; 8]);
        solady.extend([0x87, 0xa2, 0x11, 0xa2]);
        v.push(format!("0x{}", hex(&crate::launchpads::keccak(&solady))));
        v
    });
    &S
}

/// Where each coin keeps that balance: a different number is put in every place at once and balanceOf tells which one it
/// reads. An empty text: not one of the places we know (coins that count in shares, for example).
async fn find_slots(http: &reqwest::Client, chain: i64, coins: &[String], at: u64) -> Option<Vec<String>> {
    const MARK: u128 = 1 << 80;
    let mut out = Vec::new();
    for part in coins.chunks(8) {
        let mut over = json!({});
        for c in part {
            over[c]["stateDiff"] = Value::Object(slots().iter().enumerate().map(|(i, s)| (s.clone(), json!(format!("0x{:064x}", MARK + i as u128)))).collect());
        }
        let (r, _) = ask(http, chain, part, &[("balanceOf(address)", Some(AT.into()))], over, at).await?;
        out.extend(r.iter().map(|w| {
            let x = w[0].filter(|w| w[..16] == [0; 16]).map(|w| u128::from_be_bytes(w[16..].try_into().unwrap()));
            x.and_then(|x| x.checked_sub(MARK)).and_then(|i| slots().get(i as usize)).cloned().unwrap_or_default()
        }));
    }
    Some(out)
}

/// One vault to try: vault, coin, the place of our balance in the coin, base units to put in.
type Try = (String, String, String, u128);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tried {
    /// The vault refused, or took the money and gave no shares.
    Refused,
    /// Share of the money that came back at once.
    Back(f64),
    /// Not known: the coin or the vault cannot be tried this way.
    Open,
}

const STEP_GAS: u64 = 6_000_000;

/// Approves, deposits, redeems every share, for each (vault, coin, amount) in the data. Each try runs in a call to the
/// program itself that ends in a revert carrying the answer, so no try sees what another one changed.
/// After a refusal a plain transfer shows whether the coin moves at all with a balance that is only pretended: when it
/// does not (Arc's USDC is the gas coin itself), nothing is known about the vault.
/// Four words each: 1 when shares came, 0 refused, 3 no usable balance, 4 no shares, 5 ran out of gas; shares; spent; back.
fn try_code(n: usize) -> Vec<u8> {
    let out = (0x400 + 56 * n).div_ceil(32) * 32 + 32;
    let bal = |of: &str, to: &str| format!("0 {to} MSTORE 0x70a08231 224 SHL 0 MSTORE ADDRESS 4 MSTORE 32 {to} 36 0 {of} MLOAD 500000 STATICCALL POP");
    asm(&format!(
        "CALLDATASIZE ISZERO @outer JUMPI ADDRESS CALLER EQ @inner JUMPI STOP
         inner: 0 CALLDATALOAD 96 SHR 0x100 MSTORE 20 CALLDATALOAD 96 SHR 0x120 MSTORE 40 CALLDATALOAD 128 SHR 0x140 MSTORE
           {start} 3 0x200 MSTORE 0x140 MLOAD 0x160 MLOAD LT @out JUMPI 0 0x200 MSTORE {held}
           0x095ea7b3 224 SHL 0 MSTORE 0x100 MLOAD 4 MSTORE 0x140 MLOAD 36 MSTORE 0 0 68 0 0 0x120 MLOAD 500000 CALL POP
           0x6e553f65 224 SHL 0 MSTORE 0x140 MLOAD 4 MSTORE ADDRESS 36 MSTORE 0 0 68 0 0 0x100 MLOAD {STEP_GAS} CALL ISZERO @control JUMPI
           4 0x200 MSTORE {mid} 0x180 MLOAD 0x160 MLOAD SUB 0x240 MSTORE {shares} 0x1c0 MLOAD 0x220 MLOAD SUB 0x220 MSTORE 0x220 MLOAD ISZERO @out JUMPI 1 0x200 MSTORE
           0xba087652 224 SHL 0 MSTORE 0x220 MLOAD 4 MSTORE ADDRESS 36 MSTORE ADDRESS 68 MSTORE 0 0 100 0 0 0x100 MLOAD {STEP_GAS} CALL POP
           {end} 0x180 MLOAD 0x1a0 MLOAD SUB 0x260 MSTORE
         out: 0x80 0x200 REVERT
         control: 0xa9059cbb 224 SHL 0 MSTORE 0xdead1 4 MSTORE 0x140 MLOAD 36 MSTORE 0 0 68 0 0 0x120 MLOAD 1000000 CALL POP
           {mid} 0x180 MLOAD 0x160 MLOAD GT @out JUMPI 3 0x200 MSTORE @out JUMP
         outer: {len} @END 0x400 CODECOPY {first} 0x20 MSTORE
         next: 0 MLOAD {n} GT ISZERO @fin JUMPI {need} GAS LT @fin JUMPI
           0 0 56 0 MLOAD 56 MUL 0x400 ADD 0 ADDRESS {each} CALL POP
           0x80 RETURNDATASIZE EQ @copy JUMPI 5 0x20 MLOAD MSTORE @on JUMP
         copy: 0x80 0 0x20 MLOAD RETURNDATACOPY
         on: 0x20 MLOAD 0x80 ADD 0x20 MSTORE 0 MLOAD 1 ADD 0 MSTORE @next JUMP
         fin: 0 MLOAD {out} MSTORE {out} 0x20 MLOAD SUB {out} RETURN",
        start = bal("0x120", "0x160"),
        mid = bal("0x120", "0x180"),
        // The made up address really holds shares of some vaults: only those of this deposit count.
        held = bal("0x100", "0x1c0"),
        shares = bal("0x100", "0x220"),
        end = bal("0x120", "0x1a0"),
        len = 56 * n,
        first = out + 32,
        each = 2 * STEP_GAS + 2_000_000,
        need = 2 * STEP_GAS + 2_700_000,
    ))
}

fn judged(w: &[[u8; 32]]) -> Tried {
    let f = |i: usize| u256_f(&w[i], 0);
    match f(0) as u8 {
        1 if f(2) > 0.0 && f(2) < 2f64.powi(200) => Tried::Back(if f(3) < 2f64.powi(200) { f(3) / f(2) } else { 0.0 }),
        0 | 4 => Tried::Refused,
        _ => Tried::Open,
    }
}

async fn try_all(http: &reqwest::Client, chain: i64, list: &[Try], at: u64) -> Vec<Tried> {
    let mut out = Vec::with_capacity(list.len());
    for part in list.chunks(40) {
        let mut over = json!({});
        for (_, coin, slot, _) in part {
            let most = part.iter().filter(|x| x.1 == *coin).map(|x| x.3).max().unwrap_or(0);
            over[coin]["stateDiff"] = json!({ slot: format!("0x{most:064x}") });
        }
        let (mut k, mut step) = (0, part.len());
        for _ in 0..part.len() + 3 {
            if k == part.len() {
                break;
            }
            let now = &part[k..][..step.min(part.len() - k)];
            let mut code = try_code(now.len());
            for (v, c, _, x) in now {
                code.extend(hexb(v));
                code.extend(hexb(c));
                code.extend(x.to_be_bytes());
            }
            let Some(b) = program(http, chain, &code, &over, at).await else {
                // One vault can be too much for a node: fewer at a time, down to one alone, which then stays open.
                if step > 1 {
                    step = step.div_ceil(8);
                    continue;
                }
                out.push(Tried::Open);
                k += 1;
                continue;
            };
            let words: Vec<[u8; 32]> = b.chunks_exact(32).map(|w| w.try_into().unwrap()).collect();
            let done = words.first().map_or(0, |w| u256_f(w, 0) as usize);
            if done == 0 || done > now.len() || words.len() != 1 + 4 * done {
                break;
            }
            out.extend(words[1..].chunks(4).map(judged));
            k += done;
        }
        out.resize(out.len() + part.len() - k, Tried::Open);
    }
    out
}

/// The first part of a try in one block (56 bytes: vault, coin, amount), the way out in a later one (40 bytes: vault, coin).
/// The second returns what came back.
fn later_code() -> Vec<u8> {
    asm(&format!(
        "0 CALLDATALOAD 96 SHR 0x100 MSTORE 20 CALLDATALOAD 96 SHR 0x120 MSTORE 40 CALLDATASIZE EQ @back JUMPI 40 CALLDATALOAD 128 SHR 0x140 MSTORE
           0x70a08231 224 SHL 0 MSTORE ADDRESS 4 MSTORE 32 0x180 36 0 0x100 MLOAD 500000 STATICCALL POP 0x180 MLOAD 0 SSTORE
           0x095ea7b3 224 SHL 0 MSTORE 0x100 MLOAD 4 MSTORE 0x140 MLOAD 36 MSTORE 0 0 68 0 0 0x120 MLOAD 500000 CALL POP
           0x6e553f65 224 SHL 0 MSTORE 0x140 MLOAD 4 MSTORE ADDRESS 36 MSTORE 0 0 68 0 0 0x100 MLOAD {STEP_GAS} CALL POP STOP
         back: 0x70a08231 224 SHL 0 MSTORE ADDRESS 4 MSTORE 32 0x160 36 0 0x120 MLOAD 500000 STATICCALL POP 32 0x180 36 0 0x100 MLOAD 500000 STATICCALL POP 0 SLOAD 0x180 MLOAD SUB 0x180 MSTORE
           0xba087652 224 SHL 0 MSTORE 0x180 MLOAD 4 MSTORE ADDRESS 36 MSTORE ADDRESS 68 MSTORE 0 0 100 0 0 0x100 MLOAD {STEP_GAS} CALL POP
           0x70a08231 224 SHL 0 MSTORE ADDRESS 4 MSTORE 32 0x1a0 36 0 0x120 MLOAD 500000 STATICCALL POP 0x160 MLOAD 0x1a0 MLOAD SUB 0x1c0 MSTORE 32 0x1c0 RETURN"
    ))
}

/// Many vaults only refuse to give money back in the very block it came in. For those the way out is pretended two minutes
/// later (eth_simulateV1): the share of the money that comes back then, None where no node could say.
async fn try_later(http: &reqwest::Client, chain: i64, x: &Try) -> Option<f64> {
    // No free HyperEVM node offers it.
    if chain == 999 {
        return None;
    }
    let (vault, coin, slot, amount) = x;
    let (top, time) = block(http, chain, "latest".into()).await?;
    let plain = |a: &str| a.trim_start_matches("0x").to_string();
    let call = |data: String| json!([{ "from": AT, "to": AT, "data": data, "gas": "0xf42400" }]);
    let over = json!({ AT: { "code": format!("0x{}", hex(&later_code())) }, coin: { "stateDiff": { slot: format!("0x{amount:064x}") } } });
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_simulateV1", "params": [{ "validation": false, "blockStateCalls": [
        { "stateOverrides": over, "calls": call(format!("0x{}{}{amount:032x}", plain(vault), plain(coin))) },
        { "blockOverrides": { "number": format!("0x{:x}", top + 10), "time": format!("0x{:x}", time + 120) }, "calls": call(format!("0x{}{}", plain(vault), plain(coin))) }
    ] }, format!("0x{top:x}")] });
    let v = crate::rpcpool::post(http, chain, &body, Duration::from_secs(12)).await.ok()?;
    let last = v["result"].as_array()?.last()?["calls"][0].clone();
    let back = last["returnData"].as_str().filter(|_| last["status"] == "0x1").map(hexb).filter(|b| b.len() == 32)?;
    Some(u256_f(&back, 0)).filter(|b| *b < 2f64.powi(200)).map(|b| b / *amount as f64)
}

/// Why the numbers of a vault in our list cannot be true, if they cannot.
pub fn doubted(chain: i64, vault: &str) -> Option<String> {
    ALL.read().unwrap().get(&chain)?.vaults.get(&vault.to_lowercase())?.doubt.clone()
}

/// Pretends to put `amount` base units into a vault and to take them out at once, now. Nothing is signed or sent.
pub async fn try_now(http: &reqwest::Client, chain: i64, vault: &str, coin: &str, amount: u128, wait: Duration) -> Tried {
    let run = async {
        let (vault, coin) = (vault.to_lowercase(), coin.to_lowercase());
        let at = block(http, chain, "latest".into()).await?.0.checked_sub(1)?;
        let kept = ALL.read().unwrap().get(&chain).and_then(|c| c.coins.get(&coin).map(|c| c.slot.clone())).filter(|s| !s.is_empty());
        let slot = match kept { Some(s) => s, None => find_slots(http, chain, std::slice::from_ref(&coin), at).await?.pop()? };
        if slot.is_empty() {
            return None;
        }
        let x: Try = (vault, coin, slot, amount);
        match try_all(http, chain, std::slice::from_ref(&x), at).await.pop()? {
            Tried::Back(0.0) => Some(Tried::Back(try_later(http, chain, &x).await.unwrap_or(0.0))),
            r => Some(r),
        }
    };
    tokio::time::timeout(wait, run).await.ok().flatten().unwrap_or(Tried::Open)
}

// ---- who made them ----

/// Vaults of projects BTB reads itself, by address, with the project's name.
async fn known(http: &reqwest::Client, index: &crate::store::Index) -> HashMap<(i64, String), String> {
    let mut m = crate::makers::all();
    for r in crate::ownrates::rows(http).await.iter() {
        if let (Some(c), Some(a), Some(p)) = (r["chainId"].as_i64(), r["address"].as_str(), r["project"].as_str()) {
            m.insert((c, a.to_lowercase()), match p { "morpho-blue" => "Morpho".into(), "yearn-finance" => "Yearn".into(), _ => crate::rates::project_label(p) });
        }
    }
    for k in index.markets.read().await.values().filter(|k| k.listed && k.kind == "vault") {
        if let Some(a) = &k.address {
            m.insert((k.chain_id, a.to_lowercase()), k.protocol.clone());
        }
    }
    m
}

/// Who made a vault, when BTB knows: from the registry, or from the list of a project BTB reads.
pub async fn maker(ctx: &Ctx<'_>, chain: i64, vault: &str) -> Option<String> {
    let v = vault.to_lowercase();
    if let Some((p, _)) = crate::registry::by_address(chain, &v) {
        return Some(p);
    }
    known(ctx.http, ctx.index).await.remove(&(chain, v))
}

// ---- one round of a chain ----

async fn round(http: &reqwest::Client, chain: i64, c: &mut Chain, known: &HashMap<(i64, String), String>, searches: usize) -> Option<()> {
    let head = block(http, chain, "latest".into()).await?;
    let before = block(http, chain, format!("0x{:x}", head.0.saturating_sub(20_000))).await?;
    c.block_secs = (head.1 - before.1) as f64 / (head.0 - before.0).max(1) as f64;
    let t = now();
    c.others.retain(|_, at| t - *at < DAY);
    let mut seen = search(http, chain, c, head.0, searches).await;
    seen.extend(known.keys().filter(|k| k.0 == chain).map(|k| k.1.clone()));
    seen.extend(crate::registry::vault_like(chain));
    seen.extend(seeds(chain));
    seen.extend(crate::makers::platforms().into_keys().filter(|k| k.0 == chain).map(|k| k.1));
    seen.retain(|a| crate::poolsync::is_addr(a) && !c.vaults.contains_key(a) && (!c.others.contains_key(a) || known.contains_key(&(chain, a.clone()))));

    // Size and price of every vault, old and new, in one program. The search took a while: a fresh block.
    let head = block(http, chain, "latest".into()).await?;
    let at = head.0.saturating_sub(1);
    let list: Vec<String> = c.vaults.keys().cloned().chain(seen.iter().cloned()).collect();
    let asks = [("asset()", None), ("totalAssets()", None), ("totalSupply()", None), ("decimals()", None), ("convertToAssets(uint256)", Some(SHARES.to_string()))];
    let mut facts = ask_any(http, chain, &list, &asks, at).await?;
    // A vault over many markets can need more gas than one question gets in the program: asked again the usual way.
    let heavy: Vec<usize> = facts.iter().enumerate().filter(|(_, w)| w[0].is_some() && (w[1].is_none() || w[4].is_none())).map(|x| x.0).take(MOST_HEAVY).collect();
    let addrs: Vec<String> = heavy.iter().map(|i| list[*i].clone()).collect();
    if !addrs.is_empty() && let Some(r) = ask_usual(http, chain, &addrs, &asks).await {
        heavy.into_iter().zip(r).for_each(|(i, w)| facts[i] = w);
    }
    let num = |w: &Option<[u8; 32]>| w.map(|w| u256_f(&w, 0));
    let maker_of = |a: &String| crate::registry::by_address(chain, a).map(|x| x.0).or_else(|| known.get(&(chain, a.clone())).cloned());
    let coin_of = |w: &Words| w[0].filter(|w| w[..12] == [0; 12] && w[12..] != [0; 20]).map(|w| word_addr(&w, 0).to_lowercase());

    // Coins not met before: name, decimals and where they keep balances.
    let fresh: Vec<String> = facts.iter().filter_map(coin_of).filter(|a| c.coins.get(a).is_none_or(|k| k.slot.is_empty() && t - k.at > 7 * DAY)).collect::<HashSet<_>>().into_iter().collect();
    if fresh.iter().any(|a| a == GAS_COIN) {
        c.coins.insert(GAS_COIN.into(), Coin { symbol: crate::swap::native_symbol(chain).into(), dec: 18, slot: String::new(), at: t });
    }
    let fresh: Vec<String> = fresh.into_iter().filter(|a| a != GAS_COIN).collect();
    if !fresh.is_empty() {
        let (syms, decs, slots) = futures::join!(crate::poolsync::symbols(http, chain, &fresh), ask_any(http, chain, &fresh, &[("decimals()", None)], at), find_slots(http, chain, &fresh, at));
        for (i, (a, d)) in fresh.iter().zip(decs?).enumerate() {
            if let Some(dec) = num(&d[0]).filter(|d| *d <= 36.0) {
                // No node ran the program: asked again in the next round.
                let (slot, when) = slots.as_ref().map_or((String::new(), 0), |s| (s[i].clone(), t));
                c.coins.insert(a.clone(), Coin { symbol: syms.get(a).map(|s| clean(s)).filter(|s| !s.is_empty()).unwrap_or_else(|| "?".into()), dec: dec as u32, slot, at: when });
            }
        }
    }
    let used: Vec<String> = facts.iter().filter_map(coin_of).filter(|a| c.coins.contains_key(a)).collect::<HashSet<_>>().into_iter().collect();
    let keys: Vec<(i64, String)> = used.iter().map(|a| priced_as(chain, a)).collect();
    let (prices, supplies) = futures::join!(crate::portfolio::prices(http, &keys), ask_any(http, chain, &used, &[("totalSupply()", None)], at));
    let supplies: HashMap<&String, f64> = used.iter().zip(supplies.unwrap_or_default()).filter_map(|(a, w)| Some((a, num(&w[0])?))).collect();
    let mut usd: HashMap<(i64, String), f64> = used.iter().zip(&keys).filter_map(|(a, k)| Some(((chain, a.clone()), *prices.get(k)?))).collect();
    let bare: Vec<(String, u32)> = used.iter().filter(|a| !usd.contains_key(&(chain, (*a).clone()))).map(|a| (a.clone(), c.coins[a].dec)).collect();
    usd.extend(crate::makers::dolomite_prices(http, chain, &bare).await.into_iter().map(|(a, p)| ((chain, a), p)));

    // Names of the new ones only: they do not change.
    let new: Vec<&String> = list.iter().zip(&facts).skip(c.vaults.len()).filter(|(a, w)| coin_of(w).is_some_and(|k| c.coins.contains_key(&k)) && (w[1].is_some() || maker_of(a).is_some())).map(|x| x.0).collect();
    let calls: Vec<_> = new.iter().flat_map(|v| [((*v).clone(), sel("name()")), ((*v).clone(), sel("symbol()"))]).collect();
    let (names, unread) = if calls.is_empty() { (vec![], vec![]) } else { crate::missed::trial(crate::positions::mc(http, chain, &calls)).await };
    if !unread.is_empty() {
        return None;
    }
    let names: HashMap<&String, (String, String)> = new.iter().enumerate().map(|(i, v)| (*v, (text(&names[2 * i]), text(&names[2 * i + 1])))).collect();

    for (a, w) in list.iter().zip(&facts) {
        let known_by = maker_of(a);
        // A total that is not given counts as nothing held, which only a known maker is forgiven.
        let shape = (|| Some((coin_of(w)?, num(&w[1]).or_else(|| known_by.is_some().then_some(0.0))?, num(&w[2])?, num(&w[3]).filter(|d| *d <= 36.0)? as u32, num(&w[4])?)))().filter(|x| c.coins.contains_key(&x.0));
        let Some((coin, total, supply, dec, price)) = shape else {
            // A vault that stops answering is not shown, and after a day of that it is not one any more.
            if let Some(v) = c.vaults.get_mut(a).filter(|v| v.silent < 24) {
                v.silent += 1;
            } else {
                c.vaults.remove(a);
                c.others.insert(a.clone(), t);
            }
            continue;
        };
        let k = &c.coins[&coin];
        let (ten, share) = (10f64.powi(k.dec as i32), 10f64.powi(dec as i32));
        let (total, supply, price) = (total / ten, supply / share, price / SHARES as f64 * share / ten);
        let v = c.vaults.entry(a.clone()).or_insert_with(|| { let (name, symbol) = names.get(a).cloned().unwrap_or_default(); Vault { name, symbol, ..Default::default() } });
        let worth = supply * price;
        v.lent = lent_out(total, worth, known_by.is_some());
        v.usd = usd.get(&(chain, coin.clone())).map(|p| p * if v.lent { worth } else { total });
        v.doubt = doubt(total, price, supply, supplies.get(&coin).map(|s| s / ten), known_by.is_some());
        v.maker = known_by;
        v.silent = 0;
        (v.coin, v.dec, v.total, v.price) = (coin, dec, total, price);
        if price > 0.0 && v.notes.last().is_none_or(|n| t - n.0 >= 20 * 3600) {
            v.notes.push((t, price));
        }
        v.notes.retain(|n| t - n.0 <= 38 * DAY);
    }
    // Full: the smallest ones nobody is known for go first.
    if c.vaults.len() > MOST_VAULTS {
        let mut by: Vec<(bool, f64, String)> = c.vaults.iter().map(|(a, v)| (v.maker.is_some(), v.usd.unwrap_or(0.0), a.clone())).collect();
        by.sort_by(|x, y| (y.0, y.1).partial_cmp(&(x.0, x.1)).unwrap_or(std::cmp::Ordering::Equal));
        for (_, _, a) in by.drain(MOST_VAULTS..) {
            c.vaults.remove(&a);
            c.others.insert(a, t);
        }
    }
    while c.others.len() > MOST_OTHERS {
        let oldest = c.others.iter().min_by_key(|x| x.1).map(|x| x.0.clone())?;
        c.others.remove(&oldest);
    }
    let coins: HashSet<&String> = c.vaults.values().map(|v| &v.coin).collect();
    c.coins.retain(|a, _| coins.contains(a));
    c.read = t;

    // The past of vaults that have no notes from then, a few times a day and at once for new ones.
    let ask_past = t - c.past_asked > ASK_PAST;
    for days in [7, 30] {
        let need: Vec<String> = c.vaults.iter().filter(|(a, v)| (ask_past || names.contains_key(a)) && !has_note(v, t, days)).map(|x| x.0.clone()).collect();
        if need.is_empty() {
            continue;
        }
        if let Some((r, when)) = past_prices(http, chain, &need, days as f64, head, c.block_secs).await {
            for (a, p) in need.iter().zip(r) {
                let dec = c.vaults[a].dec;
                let ten = 10f64.powi(dec as i32 - c.coins[&c.vaults[a].coin].dec as i32);
                if let (Some(p), Some(v)) = (p.filter(|p| *p > 0.0), c.vaults.get_mut(a)) {
                    v.notes.push((when, p / SHARES as f64 * ten));
                    v.notes.sort_by_key(|n| n.0);
                }
            }
        }
    }
    if ask_past {
        c.past_asked = t;
    }

    // Money in and out, pretended: all of them once a day, new ones at once.
    let all = t - c.tried > 20 * 3600;
    let mut tries: Vec<Try> = Vec::new();
    for (a, v) in c.vaults.iter().filter(|(_, v)| (all || v.test.is_none()) && v.doubt.is_none() && v.silent == 0 && (v.total > 0.0 || v.lent)) {
        let k = &c.coins[&v.coin];
        if let (false, Some(p)) = (k.slot.is_empty(), usd.get(&(chain, v.coin.clone())).filter(|p| **p > 0.0)) {
            tries.push((a.clone(), v.coin.clone(), k.slot.clone(), (TRY_USD / p * 10f64.powi(k.dec as i32)) as u128));
        }
    }
    tries.retain(|x| x.3 > 0);
    let mut said = try_all(http, chain, &tries, at).await;
    let mut wait: HashSet<&String> = HashSet::new();
    for (x, r) in tries.iter().zip(&mut said).filter(|(_, r)| **r == Tried::Back(0.0)).take(80) {
        // No node here can do it: the others are not asked for in vain.
        let Some(back) = try_later(http, chain, x).await else { break };
        if back > 0.0 {
            *r = Tried::Back(back);
            wait.insert(&x.0);
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    for ((a, ..), r) in tries.iter().zip(said) {
        if let Some(v) = c.vaults.get_mut(a) {
            let (works, back) = match r { Tried::Refused => (false, 0.0), Tried::Back(x) => (true, x), Tried::Open => { v.test = v.test.take().filter(|o| t - o.at < 3 * DAY); continue } };
            v.test = Some(Test { at: t, usd: TRY_USD, works, back, wait: wait.contains(a) });
        }
    }
    if all {
        c.tried = t;
    }
    Some(())
}

/// Reads what was kept, then goes round the chains in the background, a few at a time.
pub fn start(http: reqwest::Client, index: crate::store::Index) {
    tokio::spawn(async move {
        for (chain, ..) in LOGS {
            if let Some(c) = crate::persist::load::<Chain>(&format!("vaults_{chain}")) {
                ALL.write().unwrap().insert(*chain, Arc::new(c));
            }
        }
        threef::load();
        tokio::time::sleep(FIRST).await;
        loop {
            crate::lastrun::job("vaults", "start");
            crate::makers::refresh(&http).await;
            let known = Arc::new(known(&http, &index).await);
            use futures::StreamExt;
            let jobs: Vec<futures::future::BoxFuture<'static, ()>> = LOGS.iter().map(|l| Box::pin(one(http.clone(), l.0, known.clone())) as _).collect();
            futures::stream::iter(jobs).buffer_unordered(3).collect::<Vec<()>>().await;
            threef::refresh(&http).await;
            crate::lastrun::job("vaults", "done");
            crate::feedgen::bump();
            tokio::time::sleep(ROUND).await;
        }
    });
}

async fn one(http: reqwest::Client, chain: i64, known: Arc<HashMap<(i64, String), String>>) {
    let mut c = ALL.read().unwrap().get(&chain).map(|c| (**c).clone()).unwrap_or_default();
    // What the searches found is lost when the reads after them fail, so then nothing is kept and they run again.
    if round(&http, chain, &mut c, &known, PER_ROUND).await.is_none() {
        tracing::warn!(chain, "vaults: nodes did not answer, keeping the last read");
        return;
    }
    tracing::info!(chain, vaults = c.vaults.len(), samples = c.done, of = c.goal, "vaults read");
    crate::persist::save(&format!("vaults_{chain}"), &c);
    ALL.write().unwrap().insert(chain, Arc::new(c));
}

pub fn mem_stats() -> Value {
    let all = ALL.read().unwrap();
    let n: usize = all.values().map(|c| c.vaults.len()).sum();
    let bytes = all.values().map(|c| c.others.len() * 80 + c.coins.len() * 200 + c.vaults.values().map(|v| 330 + v.name.capacity() + v.symbol.capacity() + v.notes.capacity() * 16).sum::<usize>()).sum();
    crate::memreport::line(n, bytes)
}

// ---- answering ----

/// Yearly growth of the share price over about `days`, in %, and how many days it was measured over.
fn rate(v: &Vault, t: i64, days: i64) -> Option<(f64, f64)> {
    let old = v.notes.iter().filter(|n| t - n.0 >= if days > 7 { 24 * DAY } else { 2 * DAY } && n.1 > 0.0).min_by_key(|n| (t - n.0 - days * DAY).abs())?;
    Some((crate::ownrates::grown(v.price / old.1, (t - old.0) as f64), (t - old.0) as f64 / DAY as f64))
}

/// Above this, or far below zero, a share price jumped once: no yearly rate can be told from it.
fn believable(apy: f64) -> bool {
    (-20.0..100.0).contains(&apy)
}

pub const UNVERIFIED: &str = "BTB does not know who made this vault. The name is only what the contract calls itself, and a vault with this shape can be written to keep your money. Check the project yourself before you put anything in.";

/// Said instead of the general text when the vault stands on a platform BTB knows: that is all it proves.
fn on_platform(p: &str) -> String {
    format!("This vault stands on {p}, whose own list has it, but anyone can make a vault there and BTB does not know who runs this one. The name is only what the contract calls itself. Check who runs it before you put anything in.")
}

fn show(chain: i64, addr: &str, v: &Vault, c: &Chain, platform: Option<&String>) -> Value {
    let r2 = |x: f64| crate::pools::num(crate::pools::js_round(x * 100.0) / 100.0);
    let (week, month) = (rate(v, c.read, 7), rate(v, c.read, 30));
    let ok = |r: Option<(f64, f64)>| r.map(|x| x.0).filter(|x| believable(*x));
    let jump = week.filter(|x| !believable(x.0)).map(|(apy, days)| format!("The share price moved {:.1}% in {days:.0} days. That is no yearly rate, so none is shown.", ((1.0 + apy / 100.0).powf(days / 365.0) - 1.0) * 100.0));
    let mut o = json!({
        "vault": addr, "chain": crate::portfolio::chain_label(chain), "chainId": chain, "name": v.name, "symbol": v.symbol,
        "token": c.coins[&v.coin].symbol, "tokenAddress": v.coin,
        "tvlUsd": v.usd.map(|x| crate::pools::num(x.round())), "totalAssets": v.total, "sharePrice": v.price,
        "apyPct": ok(week).map(r2), "apyDays": ok(week).and(week).map(|x| r2(x.1)), "apy30dPct": ok(month).map(r2), "apy30dDays": ok(month).and(month).map(|x| r2(x.1)), "apyNote": jump,
        "madeBy": v.maker, "platform": platform, "unverified": v.maker.is_none(),
        "test": match &v.test {
            Some(x) => json!({
                "amountUsd": x.usd, "depositWorks": x.works,
                "moneyBackAtOnce": x.works.then_some(if x.back >= 0.99 { "yes" } else if x.back > 0.0 { "part" } else { "no" }),
                "onlyInALaterBlock": x.wait.then_some(true), "returnedPct": x.works.then(|| r2(x.back * 100.0)), "testedAt": chrono::DateTime::from_timestamp(x.at, 0).map(|d| d.format("%Y-%m-%dT%H:%M:%SZ").to_string()),
            }),
            None => Value::Null,
        },
        "howToDeposit": format!("build_vault_deposit with chain {chain} and vault {addr}"),
    });
    if v.lent {
        o["sizeNote"] = json!("tvlUsd is the shares times their price. totalAssets, which the contract gives, leaves out what is lent out.");
    }
    if v.coin == GAS_COIN {
        o["howToDeposit"] = json!("Takes the chain's own coin, not a token: deposit on the project's own site.");
    }
    if let Some(x) = &v.only {
        o["howToDeposit"] = json!(x);
        o["viewOnly"] = json!(true);
        o["warning"] = json!(threef::RISK);
    }
    if v.maker.is_none() {
        o["warning"] = json!(platform.map_or_else(|| UNVERIFIED.to_string(), |p| on_platform(p)));
    }
    o
}

pub async fn find_vaults(a: &Map<String, Value>) -> Result<Value, ToolError> {
    let chain = match opt_str(a, "chain")? {
        Some(c) => Some(crate::lite::token_chain_id(&c).ok_or_else(|| bad(format!("Unknown chain \"{c}\"")))?),
        None => None,
    };
    if let Some(c) = chain && !LOGS.iter().any(|l| l.0 == c) {
        return Err(ToolError(format!("Vaults on {} are not read yet.", crate::portfolio::chain_label(c))));
    }
    let token = opt_str(a, "token")?.map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty() && t != "all");
    let one = opt_str(a, "vault")?.map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty());
    let min = opt_num(a, "minTvlUsd")?.unwrap_or(100_000.0);
    let instant = opt_bool(a, "instantOnly")?.unwrap_or(false);
    let unverified = opt_bool(a, "includeUnverified")?.unwrap_or(false);
    let by_size = match opt_str(a, "sortBy")?.as_deref() {
        None | Some("apy") => false,
        Some("tvl" | "size") => true,
        _ => return Err(bad("sortBy must be apy or tvl")),
    };
    let n = limit(a, 100.0, 20)?;
    let skip = opt_num(a, "offset")?.unwrap_or(0.0).max(0.0) as usize;
    let mut all: Vec<(i64, Arc<Chain>)> = { let g = ALL.read().unwrap(); LOGS.iter().filter(|l| chain.is_none_or(|c| c == l.0)).filter_map(|l| Some((l.0, g.get(&l.0)?.clone()))).collect() };
    let waiting: Vec<String> = LOGS.iter().filter(|l| chain.is_none_or(|c| c == l.0) && !all.iter().any(|x| x.0 == l.0)).map(|l| crate::portfolio::chain_label(l.0)).collect();
    let read = all.len();
    all.extend(threef::all().into_iter().filter(|x| chain.is_none_or(|c| c == x.0)));
    let maker = opt_str(a, "madeBy")?.map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty());
    let platforms = crate::makers::platforms();
    let by = |id: i64, addr: &String, v: &Vault| maker.as_ref().is_none_or(|q| v.maker.iter().chain(platforms.get(&(id, addr.clone()))).any(|m| m.to_lowercase().contains(q.as_str())));
    let (mut rows, mut hidden, mut odd, mut unsized_) = (Vec::new(), 0, 0, 0);
    for (id, c) in &all {
        for (addr, v) in c.vaults.iter().filter(|(_, v)| v.silent == 0) {
            let k = &c.coins[&v.coin];
            if let Some(x) = &one {
                if x == addr { rows.push((*id, addr, v, c)); }
                continue;
            }
            if !by(*id, addr, v) {
                continue;
            }
            if token.as_ref().is_some_and(|q| if q.starts_with("0x") { *q != v.coin } else { !same_coin(&k.symbol, q) }) {
                continue;
            }
            if v.doubt.is_some() { odd += 1; continue; }
            let Some(usd) = v.usd else { unsized_ += 1; continue };
            if usd < min || instant && !v.test.as_ref().is_some_and(|x| x.works && x.back >= 0.99) {
                continue;
            }
            if v.maker.is_none() && !unverified { hidden += 1; continue; }
            rows.push((*id, addr, v, c));
        }
    }
    let key = |v: &Vault, c: &Chain| if by_size { v.usd.unwrap_or(0.0) } else { rate(v, c.read, 7).map(|x| x.0).filter(|x| believable(*x)).unwrap_or(f64::MIN) };
    // Vaults of known makers always come before the others, whatever rate those show, and what BTB cannot build comes last.
    let class = |v: &Vault| (v.maker.is_none(), v.only.is_some());
    rows.sort_by(|x, y| class(x.2).cmp(&class(y.2)).then(key(y.2, y.3).partial_cmp(&key(x.2, x.3)).unwrap_or(std::cmp::Ordering::Equal)));
    let total = rows.len();
    let list: Vec<Value> = rows.into_iter().skip(skip).take(n).map(|(id, addr, v, c)| {
        let mut o = show(id, addr, v, c, platforms.get(&(id, addr.clone())));
        if let Some(d) = &v.doubt { o["numbersNotTrusted"] = json!(format!("Do not rely on these numbers: {d}.")); }
        o
    }).collect();
    let mut notes = vec![
        "apyPct: how much the share price really grew over apyDays days, as a yearly rate, after the vault's own fees. Extra reward tokens are not in it (merkl_incentives lists those). apy30dPct is the same over apy30dDays days, which is as near to 30 as a price is known.".to_string(),
        format!("test: a deposit of ${TRY_USD:.0} and a withdrawal right after it, pretended on a node once a day from a made up address. Nothing is signed. moneyBackAtOnce no: nothing came back in the same block, nor two minutes later where a node could try that, so the vault makes you wait or has nothing free now. A vault open only to some wallets refuses the test."),
        "Vaults are found by the deposits people make: one with no deposit in the blocks searched is missing here. Every vault carries contract risk. Not financial advice.".to_string(),
    ];
    if hidden > 0 { notes.push(format!("{hidden} more fit but are left out because BTB does not know who made them. includeUnverified shows them, each with a warning; never recommend one.")); }
    if odd > 0 { notes.push(format!("{odd} left out: their numbers cannot be true.")); }
    if unsized_ > 0 { notes.push(format!("{unsized_} left out: no price for their coin, so no size in dollars.")); }
    if !waiting.is_empty() { notes.push(format!("Not read yet since this server started: {}. Ask again in some minutes; this is not a list of all vaults there.", waiting.join(", "))); }
    Ok(json!({
        "matches": total, "unverifiedLeftOut": hidden, "vaults": list,
        "chains": all.iter().take(read).map(|(id, c)| json!({ "chain": crate::portfolio::chain_label(*id), "vaults": c.vaults.len(), "readAt": chrono::DateTime::from_timestamp(c.read, 0).map(|d| d.format("%Y-%m-%dT%H:%M:%SZ").to_string()), "blockSamples": c.done, "blockSamplesPlanned": c.goal, "blockSamplesMissed": c.missed })).collect::<Vec<_>>(),
        "notYetRead": waiting, "notes": notes,
    }))
}

fn same_coin(symbol: &str, q: &str) -> bool {
    let s = symbol.to_lowercase();
    s == q || q == "eth" && s == "weth" || q == "btc" && matches!(s.as_str(), "wbtc" | "cbbtc" | "tbtc" | "btcb") || q == "usdt" && s == "usd\u{20ae}0" || q == "usdt" && s == "usdt0"
}

pub fn definitions(read: &Value) -> Vec<Value> {
    vec![json!({
        "name": "find_vaults",
        "title": "Find standard vaults of any project",
        "description": "Standard vaults (ERC-4626) on the main EVM chains, found on the chain itself by their shape, not project by project: coin, size, what the share price really earned over the last week and month, who made it, and whether a pretended deposit went in and came back out at once. Vaults whose maker BTB does not know are left out by default; includeUnverified shows them with a warning, and they are never a recommendation. build_vault_deposit and build_vault_withdraw work with every vault listed that is not viewOnly. Shares of 3F are listed too, to look at only (viewOnly). To compare all ways to earn on a token use compare_yield.",
        "inputSchema": { "type": "object", "properties": {
            "chain": { "type": "string", "description": "Only this chain, by name or id. Default: all that are read." },
            "token": { "type": "string", "description": "The coin the vault takes: symbol or address, e.g. \"USDC\", \"WETH\". Default all." },
            "madeBy": { "type": "string", "description": "Part of the maker's name, or of the platform it stands on, e.g. \"Hastra\", \"628 Labs\", \"IPOR Fusion\"." },
            "vault": { "type": "string", "description": "One vault by its address, whatever its size or maker." },
            "minTvlUsd": { "type": "number", "minimum": 0, "description": "Smallest size in dollars. Default 100000." },
            "instantOnly": { "type": "boolean", "description": "Only vaults where at least 99% of a pretended deposit came back at once." },
            "includeUnverified": { "type": "boolean", "description": "Also vaults whose maker BTB does not know. Default false." },
            "sortBy": { "type": "string", "enum": ["apy", "tvl"], "description": "apy (default) or tvl, the largest first." },
            "limit": { "type": "integer", "minimum": 1, "maximum": 100, "description": "Default 20." },
            "offset": { "type": "integer", "minimum": 0, "description": "Skip this many, to read the next page (matches is the total)." }
        } },
        "annotations": read,
    })]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_programs_build() {
        assert!(ask_code(150, &[("asset()", None), ("convertToAssets(uint256)", Some(SHARES.to_string()))]).len() < 0x400);
        assert!(try_code(40).len() < 0x400);
        assert!(later_code().len() < 0x400);
    }

    #[test]
    fn samples_cover_every_window_once() {
        for (goal, windows) in [(240u64, 240u64), (240, 1_296), (43, 43), (1, 1), (2, 2), (7, 7)] {
            let all: HashSet<u64> = (0..goal).map(|i| window(i, goal, windows)).collect();
            assert_eq!(all.len() as u64, goal);
            assert!(all.iter().all(|w| *w < windows));
        }
        // The first few are already spread over the whole time.
        let first: Vec<u64> = (0..6).map(|i| window(i, 240, 240)).collect();
        assert!(first.iter().any(|w| *w < 80) && first.iter().any(|w| *w > 160), "{first:?}");
    }

    #[test]
    fn numbers_that_cannot_be_true_are_seen() {
        assert_eq!(doubt(105.0, 1.05, 100.0, Some(1e6), false), None);
        assert!(doubt(105.0, 0.0, 100.0, None, true).is_some());
        assert!(doubt(105.0, 2.0, 100.0, None, false).is_some());
        assert!(doubt(2e6, 1.0, 2e6, Some(1e6), false).is_some());
        // Lent out: the size of a known maker's vault is its shares times their price; an unknown one is not believed.
        assert_eq!(doubt(1.6, 1.06, 1e8, None, true), None);
        assert_eq!(doubt(0.0, 1.06, 1e8, None, true), None);
        assert!(doubt(1.6, 1.06, 1e8, None, false).is_some() && doubt(0.0, 1.06, 1e8, None, false).is_some());
        assert!(lent_out(1.6, 1.06e8, true) && !lent_out(1.6, 1.06e8, false) && !lent_out(100.0, 105.0, true));
        // Shares worth less than the total are still doubted, whoever made it; an empty vault is not.
        assert!(doubt(105.0, 0.5, 100.0, None, true).is_some());
        assert_eq!(doubt(0.0, 1.0, 0.0, None, false), None);
        assert_eq!(doubt(2e6, 1.0, 2e6, Some(1e6), true), None);
    }

    /// Found by Roberto Fajardo (yield-checks), 2026-12-27: a price from 32 days ago was taken for the one from 30 days ago.
    #[test]
    fn the_search_goes_on_after_the_samples() {
        // Base (0.2 s blocks): far more than the month in samples; a slow chain ends at 400 days.
        assert_eq!((deep_windows(0.2, 9_000), deep_windows(12.0, 900)), (DEEP, 3_200));
        assert_eq!(deep_windows(12.0, 9_900), 290);
        // The vaults known from the start are addresses, in small letters, each once.
        for c in LOGS.iter().map(|l| l.0) {
            let l: Vec<String> = seeds(c).collect();
            assert!(l.iter().all(|a| crate::poolsync::is_addr(a) && *a == a.to_lowercase()), "{c}");
            assert_eq!(l.len(), l.iter().collect::<HashSet<_>>().len(), "{c}");
        }
        assert!(seeds(56).any(|a| a.starts_with("0xfa27f172")) && seeds(5).next().is_none());
        // A list kept before this search existed starts it from the newest block.
        assert_eq!(serde_json::from_str::<Chain>(r#"{"vaults":{},"others":{},"coins":{}}"#).unwrap().deep, 0);
    }

    #[test]
    fn the_month_is_30_days_and_says_so() {
        let t = 100 * DAY;
        let v = |notes: &[(i64, f64)]| Vault { price: 1.02, notes: notes.to_vec(), ..Default::default() };
        let mut old = v(&[(t - 32 * DAY, 1.0), (t - 7 * DAY, 1.015)]);
        assert!(!has_note(&old, t, 30) && has_note(&old, t, 7));
        assert!((rate(&old, t, 30).unwrap().1 - 32.0).abs() < 0.01);
        old.notes.insert(1, (t - 30 * DAY, 1.004));
        assert!(has_note(&old, t, 30) && (rate(&old, t, 30).unwrap().1 - 30.0).abs() < 0.01);
        // Until the next time a node is asked the window stays within a day of 30.
        assert!(NEAR + ASK_PAST < DAY);
        // Blocks of 2 seconds guessed as 2.2: the second try lands on the day.
        let head = (10_000_000u64, 50_000_000i64);
        let first = head.0 - (30.0 * 86_400.0 / 2.2) as u64;
        let at = nearer(head, (first, head.1 - (head.0 - first) as i64 * 2), 30.0).unwrap();
        assert!((((head.0 - at) * 2) as i64 - 30 * DAY).abs() < 60);
        let mut c = Chain { read: t, ..Default::default() };
        c.coins.insert(String::new(), Coin::default());
        assert_eq!(show(1, "0x0", &old, &c, None)["apy30dDays"].as_f64(), Some(30.0));
    }

    #[test]
    fn a_rate_needs_days_and_a_jump_is_no_rate() {
        let v = |notes: &[(i64, f64)], price: f64| Vault { price, notes: notes.to_vec(), ..Default::default() };
        let t = 100 * DAY;
        assert!(rate(&v(&[(t - DAY, 1.0)], 1.1), t, 7).is_none());
        let (apy, days) = rate(&v(&[(t - 30 * DAY, 1.0), (t - 7 * DAY, 1.004), (t - DAY, 1.0045)], 1.005), t, 7).unwrap();
        assert!((days - 7.0).abs() < 0.01 && (5.2..5.5).contains(&apy), "{apy} over {days}");
        assert!(rate(&v(&[(t - 7 * DAY, 1.0)], 1.005), t, 30).is_none());
        assert!(!believable(rate(&v(&[(t - 7 * DAY, 1.0)], 1.5), t, 7).unwrap().0));
        assert!(!believable(rate(&v(&[(t - 7 * DAY, 1.0)], 0.9), t, 7).unwrap().0));
    }

    #[test]
    fn a_name_cannot_carry_a_link() {
        assert_eq!(clean("Steakhouse USDC\u{202e}\n"), "Steakhouse USDC");
        assert_eq!(clean("Claim at https://bad.example"), "");
        assert!(clean(&"x".repeat(500)).len() == 60);
    }

    #[test]
    fn answers_of_a_try() {
        let w = |x: u128| word(&x.to_string());
        assert_eq!(judged(&[w(1), w(5), w(1_000), w(995)]), Tried::Back(0.995));
        assert_eq!(judged(&[w(1), w(5), w(1_000), w(0)]), Tried::Back(0.0));
        assert_eq!(judged(&[w(0), w(0), w(0), w(0)]), Tried::Refused);
        assert_eq!(judged(&[w(4), w(0), w(1_000), w(0)]), Tried::Refused);
        assert_eq!(judged(&[w(3), w(0), w(0), w(0)]), Tried::Open);
        assert_eq!(judged(&[w(5), w(0), w(0), w(0)]), Tried::Open);
    }

    fn client() -> reqwest::Client {
        reqwest::Client::builder().user_agent("check/1.0").build().unwrap()
    }

    /// What the tools say with the lists kept by `a_round_live`: find_vaults, then deposits and withdrawals built (never
    /// signed) into vaults of known and unknown makers.
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn tools_live() {
        let http = client();
        crate::rpcpool::rank(&http).await;
        let index = crate::store::Index::default();
        let _ = crate::indexers::morpho(&index, &http).await;
        for (chain, ..) in LOGS {
            if let Some(c) = crate::persist::load::<Chain>(&format!("vaults_{chain}")) { ALL.write().unwrap().insert(*chain, Arc::new(c)); }
        }
        println!("memory {}", mem_stats());
        let args = |v: Value| v.as_object().unwrap().clone();
        for a in [json!({ "chain": "base", "token": "USDC", "instantOnly": true, "limit": 2 }), json!({ "limit": 2, "sortBy": "tvl" }), json!({ "chain": "base", "includeUnverified": true, "sortBy": "tvl", "limit": 100 })] {
            let r = find_vaults(&args(a.clone())).await.ok().unwrap();
            let l = r["vaults"].as_array().unwrap();
            println!("{a}: matches {}, left out {}, first {}", r["matches"], r["unverifiedLeftOut"], l[0]);
            assert!(a["includeUnverified"] == true || l.iter().all(|v| v["unverified"] == false));
            assert!(l.iter().all(|v| v["unverified"] == false || v["warning"].is_string()));
        }
        assert!(find_vaults(&args(json!({ "chain": "solana" }))).await.is_err());
        let (snap, feed, catalog, tokens, signed) = (crate::snapshot::Snapshot { pools: Default::default(),updated_at: Default::default(),chains: Default::default() }, crate::rates::Feed, Default::default(), Default::default(), Default::default());
        let ctx = Ctx { snap: &snap, http: &http, convex: "", index: &index, rates: &feed, catalog: &catalog, tokens: &tokens, signed: &signed };
        // An exchange's wallet with USDC on Base.
        let wallet = "0x3304e22ddaa22bcdc5fca2269b418046ae7b566a";
        for (vault, unverified) in [
            ("0xbeef010f9cb27031ad51e3333f9af9c6b1228183", Some(false)), // Morpho
            ("0xf42f5795d9ac7e9d757db633d693cd548cfd9169", Some(false)), // Fluid
            ("0x944766f715b51967e56afde5f0aa76ceacc9e7f9", Some(true)),  // Avantis, a fee of 0.5%
            ("0x2885abc68bcde804d65b9435afdae188c415910e", None),        // nothing comes back at once
            ("0x45a21fe911b2aea2696c74fdb437205dfa7c0dcb", None),        // refuses
            ("0x833589fcd6edb6e08f4c7c32d4f71b54bda02913", None),        // a coin, no vault
        ] {
            let t = std::time::Instant::now();
            let r = crate::tools::call_legacy("build_vault_deposit", &args(json!({ "chain": "base", "vault": vault, "wallet": wallet, "amount": "100" })), &ctx).await;
            match &r {
                Ok(v) => println!("{} in {:?}: madeBy {}, unverified {}, back {}%, dry run {}, warnings {}, preview {}", v["vaultName"], t.elapsed(), v["madeBy"], v["unverified"], v["moneyBackNowPct"], v["simulation"], v["warnings"], v["preview"]["warnings"]),
                Err(e) => println!("{vault} not built in {:?}: {}", t.elapsed(), e.0),
            }
            assert_eq!(r.ok().map(|v| v["unverified"] == true), unverified);
        }
    }

    /// The rate from a vault's own growth against what BTB's other sources say of the same vault.
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn rates_live() {
        let http = client();
        crate::rpcpool::rank(&http).await;
        let index = crate::store::Index::default();
        let _ = crate::indexers::morpho(&index, &http).await;
        let mut told: HashMap<(i64, String), (String, f64)> = HashMap::new();
        for r in crate::ownrates::rows(&http).await.iter() {
            if let (Some(c), Some(a), Some(x)) = (r["chainId"].as_i64(), r["address"].as_str(), r["apyBase"].as_f64()) {
                told.insert((c, a.to_lowercase()), (r["project"].as_str().unwrap_or("").into(), x));
            }
        }
        for m in index.markets.read().await.values() {
            if let (Some(a), Some(x)) = (&m.address, m.apy_7d) { told.insert((m.chain_id, a.to_lowercase()), ("morpho, 7 days".into(), x)); }
        }
        let mut diff: BTreeMap<String, Vec<f64>> = BTreeMap::new();
        for l in LOGS {
            let Some(c) = crate::persist::load::<Chain>(&format!("vaults_{}", l.0)) else { continue };
            for (a, v) in c.vaults.iter().filter(|(_, v)| v.usd.unwrap_or(0.0) > 1e6) {
                if let (Some((p, x)), Some((own, _))) = (told.get(&(l.0, a.clone())), rate(v, now(), 7)) {
                    let d = diff.entry(p.clone()).or_default();
                    if d.len() < 4 { println!("{} {} {p}: own {own:.2}%, told {x:.2}%", l.0, v.name); }
                    d.push((own - x).abs());
                }
            }
        }
        for (p, mut d) in diff {
            d.sort_by(|a, b| a.partial_cmp(b).unwrap());
            println!("{p}: {} vaults over $1M, middle difference {:.3} points, within 0.5 points {}, largest {:.2}", d.len(), d[d.len() / 2], d.iter().filter(|x| **x <= 0.5).count(), d[d.len() - 1]);
        }
    }

    /// The pretended deposits of all vaults kept by `a_round_live`, and how many could not be judged.
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn tries_live() {
        let http = client();
        crate::rpcpool::rank(&http).await;
        for chain in std::env::var("VAULT_CHAINS").unwrap_or_else(|_| "8453".into()).split(',').map(|c| c.parse::<i64>().unwrap()) {
            let c = crate::persist::load::<Chain>(&format!("vaults_{chain}")).unwrap();
            let list: Vec<Try> = c.vaults.iter().filter_map(|(a, v)| {
                let k = &c.coins[&v.coin];
                let amount = 1_000.0 / (v.usd? / v.total) * 10f64.powi(k.dec as i32);
                (!k.slot.is_empty() && v.total > 0.0 && amount >= 1.0).then(|| (a.clone(), v.coin.clone(), k.slot.clone(), amount as u128))
            }).collect();
            let at = block(&http, chain, "latest".into()).await.unwrap().0 - 1;
            let t = std::time::Instant::now();
            let r = try_all(&http, chain, &list, at).await;
            let n = |f: &dyn Fn(&Tried) -> bool| r.iter().filter(|x| f(x)).count();
            for (x, r) in list.iter().zip(&r).filter(|(_, r)| matches!(r, Tried::Back(b) if *b > 1.001)) {
                println!("   more than went in: {} {} put in {} {r:?}", x.0, c.vaults[&x.0].name, x.3);
            }
            for x in list.iter().zip(&r).filter(|x| *x.1 == Tried::Back(0.0)).take(2) {
                println!("   two minutes later: {} {:?}", c.vaults[&x.0.0].name, try_later(&http, chain, x.0).await);
            }
            println!("{chain}: {} tried in {:.1?}: at least 99% back {}, part {}, nothing back {}, refused {}, open {}", list.len(), t.elapsed(), n(&|x| matches!(x, Tried::Back(b) if *b >= 0.99)), n(&|x| matches!(x, Tried::Back(b) if *b > 0.0 && *b < 0.99)), n(&|x| *x == Tried::Back(0.0)), n(&|x| *x == Tried::Refused), n(&|x| *x == Tried::Open));
            for (x, r) in list.iter().zip(&r).filter(|(_, r)| !matches!(r, Tried::Back(b) if *b >= 0.99)).take(5) {
                println!("   {} {} {} {r:?}", x.0, c.vaults[&x.0].name, c.coins[&x.1].symbol);
            }
        }
    }

    /// A first short round on every chain, then 20 vaults of each against plain calls at one fixed block. Kept in
    /// BTB_DATA_DIR, so running it again goes on where it stopped. VAULT_CHAINS=8453,1 for some chains only.
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn a_round_live() {
        use futures::StreamExt;
        let http = client();
        crate::rpcpool::rank(&http).await;
        let index = crate::store::Index::default();
        let _ = crate::indexers::morpho(&index, &http).await;
        crate::makers::refresh(&http).await;
        let known = known(&http, &index).await;
        println!("known vault addresses from BTB's own lists: {}", known.len());
        let want = std::env::var("VAULT_CHAINS").unwrap_or_default();
        let searches: usize = std::env::var("VAULT_SEARCHES").ok().and_then(|v| v.parse().ok()).unwrap_or(12);
        let run = |chain: i64| {
            let (http, known) = (http.clone(), &known);
            async move {
                let mut c = crate::persist::load::<Chain>(&format!("vaults_{chain}")).unwrap_or_default();
                let t = std::time::Instant::now();
                if round(&http, chain, &mut c, known, searches).await.is_none() {
                    return (chain, format!("no answer after {:?}", t.elapsed()), 0);
                }
                let took = t.elapsed();
                crate::persist::save(&format!("vaults_{chain}"), &c);
                let v = || c.vaults.values();
                let tests: Vec<&Test> = v().filter_map(|v| v.test.as_ref()).collect();
                let line = format!(
                    "{} vaults ({} with a known maker, {} over $100k, ${:.0}M, {} doubtful), {} others, {} coins ({} with a slot), samples {} of {} ({} missed), block {:.2} s, rate 7d {} 30d {}, tried {}: works {}, back at once {}, part {}, no {}; {took:.1?}",
                    c.vaults.len(), v().filter(|v| v.maker.is_some()).count(), v().filter(|v| v.usd.unwrap_or(0.0) > 1e5).count(), v().filter(|v| v.doubt.is_none()).filter_map(|v| v.usd).sum::<f64>() / 1e6, v().filter(|v| v.doubt.is_some()).count(),
                    c.others.len(), c.coins.len(), c.coins.values().filter(|k| !k.slot.is_empty()).count(), c.done, c.goal, c.missed, c.block_secs, v().filter(|v| rate(v, now(), 7).is_some()).count(), v().filter(|v| rate(v, now(), 30).is_some()).count(),
                    tests.len(), tests.iter().filter(|t| t.works).count(), tests.iter().filter(|t| t.back >= 0.99).count(), tests.iter().filter(|t| t.back > 0.0 && t.back < 0.99).count(), tests.iter().filter(|t| t.works && t.back == 0.0).count()
                );
                // 20 of them, spread over the list, against plain calls.
                let some: Vec<String> = c.vaults.keys().step_by((c.vaults.len() / 20).max(1)).take(20).cloned().collect();
                let asks = [("asset()", None), ("totalAssets()", None), ("totalSupply()", None), ("decimals()", None), ("convertToAssets(uint256)", Some(SHARES.to_string()))];
                let at = block(&http, chain, "latest".into()).await.map_or(0, |b| b.0.saturating_sub(3));
                let new = ask(&http, chain, &some, &asks, Value::Null, at).await;
                let calls: Vec<(String, Vec<u8>)> = some.iter().flat_map(|a| asks.iter().map(move |(s, x)| { let mut d = sel(s); d.extend(x.iter().flat_map(|x| word(x))); (a.clone(), d) })).collect();
                let old = crate::positions::mc_usual(&http, chain, &calls, Some(at)).await;
                let Some((new, _)) = new else { return (chain, format!("{line}; the program did not run for the comparison"), 0) };
                let new: Vec<Option<[u8; 32]>> = new.into_iter().flatten().collect();
                let same = new.iter().zip(&old).filter(|(n, o)| n.as_ref().map(|x| &x[..]) == o.as_ref().and_then(|b| b.get(..32))).count();
                for i in (0..new.len()).filter(|i| new[*i].as_ref().map(|x| &x[..]) != old[*i].as_ref().and_then(|b| b.get(..32))).take(6) {
                    println!("  {chain} {} {}: program {:?}, plain {:?}", some[i / 5], asks[i % 5].0, new[i].map(|w| u256_f(&w, 0)), old[i].as_ref().map(|b| u256_f(b, 0)));
                }
                // HyperEVM's own node ignores the block asked for, so there the two reads are some seconds apart.
                let bad = if old.iter().all(Option::is_none) || chain == 999 { 0 } else { new.len() - same };
                (chain, format!("{line}; same as plain calls {same} of {}", new.len()), bad)
            }
        };
        let jobs: Vec<futures::future::BoxFuture<'_, (i64, String, usize)>> = LOGS.iter().filter(|l| want.is_empty() || want.split(',').any(|w| w == l.0.to_string())).map(|l| Box::pin(run(l.0)) as _).collect();
        let mut bad = 0;
        let mut all = futures::stream::iter(jobs).buffer_unordered(8);
        while let Some((c, line, b)) = all.next().await {
            println!("{c}: {line}");
            bad += b;
        }
        assert_eq!(bad, 0);
    }
}
