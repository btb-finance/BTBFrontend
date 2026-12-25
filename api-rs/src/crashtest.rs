//! crash_test: what happens to a wallet's loans when a coin falls by some percent. Nothing is estimated from thresholds:
//! the lending contracts work it out themselves, in one simulated call per chain in which the coin's price feed is
//! replaced (state override, never on chain). Coins priced through that feed (wstETH, cbETH) follow by themselves; a
//! relative with a feed of its own is moved by the same percent. After every change the price is read back from the
//! market's own oracle, and a loan whose price did not arrive is told as not covered.

use crate::loans::{f, Loans, Places};
use crate::onecall::{asm, AT};
use crate::poolsync::{hexb, sel, word_addr};
use crate::tools::{bad, opt_str, Ctx, ToolError};
use alloy_primitives::U256;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

// ---- which feeds are the coin's ----

/// The coin's ticker as feeds write it: WETH and ETH are ETH, cbBTC and WBTC are BTC.
fn ticker(coin: &str) -> String {
    let c = coin.trim().to_uppercase();
    match c.as_str() {
        "WETH" | "WBNB" | "WPOL" | "WAVAX" | "WHYPE" | "WSOL" | "WMATIC" | "WS" => c[1..].to_string(),
        "WBTC" | "CBBTC" | "BTCB" | "BTC.B" | "TBTC" => "BTC".into(),
        "ETHEREUM" | "ETHER" => "ETH".into(),
        "BITCOIN" => "BTC".into(),
        _ => c,
    }
}

/// Whether a token goes up and down with the coin: the coin, its wrapped form, and for the coins with staked and
/// bridged versions those too (weETH, LBTC, sAVAX).
fn related(t: &str, sym: &str) -> bool {
    let s = sym.trim().to_uppercase();
    match t {
        "ETH" => s.contains("ETH") && !s.contains("ETHFI") && !s.contains("ETHENA"),
        "BTC" => s.contains("BTC"),
        "BNB" | "SOL" | "AVAX" | "HYPE" | "POL" | "MATIC" => s.ends_with(t) || (matches!(t, "POL" | "MATIC") && matches!(s.as_str(), "POL" | "WPOL" | "MATIC" | "WMATIC" | "MATICX")),
        _ => s == t || s.strip_prefix('W') == Some(t),
    }
}

/// "ETH / USD" to (ETH, USD); "Capped wstETH / stETH(ETH) / USD" to (WSTETH, STETH(ETH)).
fn pair(description: &str) -> Option<(String, String)> {
    let mut p = description.split('/');
    let base = p.next()?.split_whitespace().last()?.to_uppercase();
    let quote = p.next()?.split_whitespace().next()?.to_uppercase();
    Some((base, quote))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Way {
    Falls,
    /// The coin is what the price is counted in: it rises.
    Rises,
}

/// How a feed moves when the coin falls; None: not at all.
fn way(t: &str, base: &str, quote: &str) -> Option<Way> {
    match (related(t, base), related(t, quote)) {
        (true, false) => Some(Way::Falls),
        (false, true) => Some(Way::Rises),
        _ => None,
    }
}

/// How price contracts name the feeds they are built on (Aave's capped adapters, Compound's, Morpho's oracles).
const INNER: [&str; 13] = [
    "BASE_TO_USD_AGGREGATOR()", "ASSET_TO_USD_AGGREGATOR()", "PEG_TO_BASE()", "ASSET_TO_PEG()", "BASE_FEED_1()", "BASE_FEED_2()", "QUOTE_FEED_1()", "QUOTE_FEED_2()",
    "priceFeedA()", "priceFeedB()", "underlyingPriceFeed()", "BTCToUSDPriceFeed()", "ethToUSDPriceFeed()",
];

#[derive(Clone, Default)]
struct Node {
    inner: Vec<String>,
    description: String,
}

/// What each price contract is built on. These never change, so they are kept: at most 5,000.
async fn nodes(http: &reqwest::Client, chain: i64, start: Vec<String>, block: Option<u64>) -> HashMap<String, Node> {
    static KEPT: LazyLock<Mutex<HashMap<(i64, String), Node>>> = LazyLock::new(Default::default);
    let mut out: HashMap<String, Node> = HashMap::new();
    let mut next = start;
    for _ in 0..5 {
        next.sort();
        next.dedup();
        next.retain(|a| a.len() == 42 && !a.ends_with("000000000000000000000000000000") && !out.contains_key(a));
        if next.is_empty() {
            break;
        }
        let mut ask = Vec::new();
        for a in &next {
            match KEPT.lock().unwrap().get(&(chain, a.clone())) {
                Some(n) => { out.insert(a.clone(), n.clone()); }
                None => ask.push(a.clone()),
            }
        }
        const EACH: usize = INNER.len() + 1;
        let calls: Vec<_> = ask.iter().flat_map(|a| INNER.iter().copied().chain(["description()"]).map(move |s| (a.clone(), sel(s)))).collect();
        let r = if calls.is_empty() { vec![] } else { crate::positions::mc_at(http, chain, &calls, block).await };
        for (i, a) in ask.iter().enumerate() {
            let r = &r[i * EACH..(i + 1) * EACH];
            let inner = r[..INNER.len()].iter().flatten().filter(|b| b.len() == 32 && b[..12].iter().all(|x| *x == 0) && b[12..].iter().any(|x| *x != 0)).map(|b| word_addr(b, 0)).collect();
            let description = r[INNER.len()].as_ref().and_then(|b| crate::swap::decode_string(&format!("0x{}", hex(b)))).unwrap_or_default();
            let n = Node { inner, description };
            // One that said nothing at all may just not have been read.
            if !n.inner.is_empty() || !n.description.is_empty() {
                let mut k = KEPT.lock().unwrap();
                if k.len() >= 5_000 {
                    k.clear();
                }
                k.insert((chain, a.clone()), n.clone());
            }
            out.insert(a.clone(), n);
        }
        next = next.iter().flat_map(|a| out[a].inner.clone()).collect();
    }
    out
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The feeds at the bottom of a price contract.
fn leaves<'a>(all: &'a HashMap<String, Node>, a: &'a str, depth: u8, out: &mut Vec<&'a str>) {
    match all.get(a) {
        Some(n) if !n.inner.is_empty() && depth < 5 => n.inner.iter().for_each(|x| leaves(all, x, depth + 1, out)),
        Some(_) => out.push(a),
        None => {}
    }
}

#[derive(Clone, Debug)]
struct Feed {
    address: String,
    way: Way,
    /// The coin itself in dollars, not a relative.
    exact: bool,
    price: U256,
    decimals: u8,
}

// ---- the simulation ----

/// Stands in the place of a price feed: the program below tells it a price, and it answers with it in every way feeds are asked.
fn feed_code(decimals: u8) -> Vec<u8> {
    asm(&format!(
        "CALLER {AT} EQ @told JUMPI 0 CALLDATALOAD 224 SHR
        DUP1 0x50d25bcd EQ @answer JUMPI DUP1 0xfeaf968c EQ @round JUMPI DUP1 0x313ce567 EQ @decimals JUMPI DUP1 0x8205bf6a EQ @time JUMPI DUP1 0x668a0f02 EQ @id JUMPI 0 0 REVERT
        told: 0 CALLDATALOAD 0 SSTORE STOP
        answer: 0 SLOAD 0 MSTORE 32 0 RETURN
        round: 1 0 MSTORE 0 SLOAD 32 MSTORE TIMESTAMP 64 MSTORE TIMESTAMP 96 MSTORE 1 128 MSTORE 160 0 RETURN
        decimals: {decimals} 0 MSTORE 32 0 RETURN
        time: TIMESTAMP 0 MSTORE 32 0 RETURN
        id: 1 0 MSTORE 32 0 RETURN"
    ))
}

/// A question asked in every scenario, and how many words it answers with.
type Ask = (String, Vec<u8>, usize);

/// For each scenario: tells every feed its price, then asks every question. The answer: how many feeds failed to take a
/// price, then for each question one word (1 answered) and its words. It stops between questions when the gas runs low.
fn program(table: &[Vec<U256>], feeds: &[Feed], asks: &[Ask]) -> Vec<u8> {
    const IN: usize = 0x200;
    let (nf, addresses) = (feeds.len(), IN + 32 * table.len() * feeds.len());
    let questions = addresses + 20 * nf;
    let mut data: Vec<u8> = table.iter().flatten().flat_map(|x| x.to_be_bytes::<32>()).collect();
    feeds.iter().for_each(|x| data.extend(hexb(&x.address)));
    for (to, d, words) in asks {
        data.extend(hexb(to));
        data.extend([d.len() as u8, *words as u8]);
        data.extend(d);
    }
    let out = (IN + data.len()).div_ceil(32) * 32 + 64;
    let size = "192 MLOAD MLOAD 21 BYTE 32 MUL";
    // 0x80 scenario, 0xa0 feed or question, 0xc0 (192) where the question is, 0xe0 where the answer goes, 0x100 failures.
    let mut code = asm(&format!(
        "{} @END {IN} CODECOPY {} 0xe0 MSTORE
        scenario: {} 0x80 MLOAD LT ISZERO @fin JUMPI 0 0xa0 MSTORE
        feed: {nf} 0xa0 MLOAD LT ISZERO @fed JUMPI
          0x80 MLOAD {nf} MUL 0xa0 MLOAD ADD 32 MUL {IN} ADD MLOAD 0 MSTORE
          0 0 32 0 0 0xa0 MLOAD 20 MUL {addresses} ADD MLOAD 96 SHR 200000 CALL ISZERO 0x100 MLOAD ADD 0x100 MSTORE
          0xa0 MLOAD 1 ADD 0xa0 MSTORE @feed JUMP
        fed: 0 0xa0 MSTORE {questions} 0xc0 MSTORE
        ask: {} 0xa0 MLOAD LT ISZERO @asked JUMPI 3000000 GAS LT @fin JUMPI
          {size} 0xe0 MLOAD 32 ADD 0xc0 MLOAD MLOAD 20 BYTE 0xc0 MLOAD 22 ADD 0xc0 MLOAD MLOAD 96 SHR 6000000 STATICCALL
          {size} RETURNDATASIZE LT ISZERO AND 0xe0 MLOAD MSTORE
          {size} 32 ADD 0xe0 MLOAD ADD 0xe0 MSTORE
          0xc0 MLOAD MLOAD 20 BYTE 22 ADD 0xc0 MLOAD ADD 0xc0 MSTORE
          0xa0 MLOAD 1 ADD 0xa0 MSTORE @ask JUMP
        asked: 0x80 MLOAD 1 ADD 0x80 MSTORE @scenario JUMP
        fin: 0x100 MLOAD {out} MSTORE {out} 0xe0 MLOAD SUB {out} RETURN",
        data.len(),
        out + 32,
        table.len(),
        asks.len(),
    ));
    code.extend(data);
    code
}

/// One scenario's answers, in the order of the questions.
type Said = Vec<Option<Vec<U256>>>;

fn unpack(b: &[u8], asks: &[Ask]) -> Option<Vec<Said>> {
    let w: Vec<U256> = b.as_chunks::<32>().0.iter().map(|x| U256::from_be_slice(x)).collect();
    if !w.first()?.is_zero() {
        return None;
    }
    let each: usize = asks.iter().map(|a| a.2 + 1).sum();
    // A scenario cut short is left out.
    Some(w[1..].chunks_exact(each.max(1)).map(|s| {
        let mut o = 0;
        asks.iter().map(|a| { let r = (!s[o].is_zero()).then(|| s[o + 1..o + 1 + a.2].to_vec()); o += a.2 + 1; r }).collect()
    }).collect())
}

/// Hundredths of a percent looked at besides those asked for, to find where a loan breaks.
const GRID: [u32; 20] = [500, 1000, 1500, 2000, 2500, 3000, 3500, 4000, 4500, 5000, 5500, 6000, 6500, 7000, 7500, 8000, 8500, 9000, 9500, 9900];

/// One loan at one price: dollars (or the loan token's own units when it has no dollar price).
#[derive(Clone, Copy, Debug)]
struct Look {
    collateral: f64,
    debt: f64,
    /// The debt this collateral carries before it can be sold.
    line: f64,
    can_be_sold: bool,
}
impl Look {
    fn health(&self) -> f64 {
        self.line / self.debt
    }
}

struct Tested {
    protocol: String,
    market: Option<String>,
    id: Option<String>,
    dollars: bool,
    /// Coins of this loan whose price moved in the simulation.
    moved: Vec<String>,
    /// Every drop up to 99% was looked at, so "never" can be said.
    to_the_end: bool,
    /// By drop in hundredths of a percent, 0 first.
    looks: BTreeMap<u32, Look>,
}

#[derive(Default)]
struct OnChain {
    tested: Vec<Tested>,
    without_debt: usize,
    not_covered: Vec<Value>,
    coin_usd: Option<f64>,
}

/// The drop at which the loan can first be sold. Between two looks both sides change in a straight line, so the point
/// between them is exact.
fn breaks_at(looks: &BTreeMap<u32, Look>) -> Option<f64> {
    let v: Vec<(f64, Look)> = looks.iter().map(|(d, l)| (*d as f64 / 100.0, *l)).collect();
    if v.first()?.1.health() < 1.0 {
        return Some(0.0);
    }
    v.windows(2).find(|w| w[1].1.health() < 1.0).map(|w| {
        let (a, b) = (w[0].1.line - w[0].1.debt, w[1].1.line - w[1].1.debt);
        w[0].0 + a / (a - b) * (w[1].0 - w[0].0)
    })
}

/// Whether the price went where the coin sent it. None: it should have moved and did not.
fn arrived(t: &str, base: &str, quote: &str, now: f64, then: f64, left: f64) -> Option<()> {
    let want = match way(t, base, quote) { Some(Way::Falls) => left, Some(Way::Rises) => 1.0 / left, None => return Some(()) };
    (now > 0.0 && (then / now / want - 1.0).abs() < 0.01).then_some(())
}

async fn on_chain(http: &reqwest::Client, chain: i64, wallet: &str, p: &Places, l: &Loans, t: &str, drops: &[u32], block: Option<u64>) -> OnChain {
    let mut out = OnChain::default();
    let refuse = |out: &mut OnChain, protocol: &str, market: Option<&str>, why: &str| out.not_covered.push(json!({ "chain": crate::tokens::chain_name(chain), "protocol": protocol, "market": market, "reason": why }));
    for x in crate::loans::not_read(p, l) {
        refuse(&mut out, &x, None, "could not be read right now, so a loan there would be missing here");
    }
    let aave: Vec<_> = l.aave.iter().flatten().filter(|a| !a.account[1].is_zero()).collect();
    let morpho: Vec<_> = l.morpho.iter().flatten().filter(|m| !m.borrow_shares.is_zero()).collect();
    let comets: Vec<_> = l.comets.iter().flatten().filter(|c| !c.debt.is_zero()).collect();
    out.without_debt = l.aave.iter().flatten().filter(|a| a.account[1].is_zero() && !a.account[0].is_zero()).count()
        + l.morpho.iter().flatten().filter(|m| m.borrow_shares.is_zero() && !m.collateral.is_zero()).count()
        + l.comets.iter().flatten().filter(|c| c.debt.is_zero() && !c.collateral.is_empty()).count();
    if aave.is_empty() && morpho.is_empty() && comets.is_empty() {
        return out;
    }
    let mut toks: Vec<String> = aave.iter().flat_map(|a| a.assets.iter().map(|x| x.asset.clone())).collect();
    toks.extend(morpho.iter().flat_map(|m| [m.loan_token.clone(), m.collateral_token.clone()]));
    toks.extend(comets.iter().flat_map(|c| c.collateral.iter().map(|x| x.asset.clone()).chain([c.base.clone()])));
    let priced: Vec<(i64, String)> = morpho.iter().map(|m| &m.loan_token).chain(comets.iter().map(|c| &c.base)).map(|x| (chain, x.clone())).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let start: Vec<String> = aave.iter().flat_map(|a| a.assets.iter().map(|x| x.source.clone())).chain(morpho.iter().map(|m| m.oracle.clone())).chain(comets.iter().flat_map(|c| c.collateral.iter().map(|x| x.feed.clone()).chain([c.base_feed.clone()]))).collect();
    let (names, usd, tree) = futures::join!(crate::loans::names(http, chain, &toks), async { if priced.is_empty() { HashMap::new() } else { crate::portfolio::prices(http, &priced).await } }, nodes(http, chain, start.clone(), block));
    let sym = |a: &String| names.get(a).map(|n| n.0.clone()).unwrap_or_default();

    // The feeds to replace. Aave's oracle always answers in dollars, so there a feed without a readable name is known by its asset.
    let hint: HashMap<&str, String> = aave.iter().flat_map(|a| a.assets.iter().map(|x| (x.source.as_str(), sym(&x.asset)))).collect();
    let mut feeds: Vec<Feed> = Vec::new();
    for s in &start {
        let mut at = Vec::new();
        leaves(&tree, s, 0, &mut at);
        for a in at {
            let Some((base, quote)) = pair(&tree[a].description).or_else(|| Some((hint.get(a)?.to_uppercase(), "USD".into()))) else { continue };
            if let Some(way) = way(t, &base, &quote) && !feeds.iter().any(|x| x.address == a) {
                feeds.push(Feed { address: a.into(), way, exact: way == Way::Falls && ticker(&base) == t && quote.starts_with("USD"), price: U256::ZERO, decimals: 8 });
            }
        }
    }
    let calls: Vec<_> = feeds.iter().flat_map(|x| ["latestAnswer()", "latestRoundData()", "decimals()"].map(|s| (x.address.clone(), sel(s)))).collect();
    let r = if calls.is_empty() { vec![] } else { crate::positions::mc_at(http, chain, &calls, block).await };
    let word = |i: usize, w: usize| r[i].as_ref().and_then(|b| b.get(32 * w..32 * w + 32)).map(U256::from_be_slice);
    for (i, x) in feeds.iter_mut().enumerate() {
        x.price = word(3 * i, 0).or_else(|| word(3 * i + 1, 1)).filter(|v| v.bit_len() < 200).unwrap_or(U256::ZERO);
        x.decimals = word(3 * i + 2, 0).and_then(|d| d.try_into().ok()).unwrap_or(8);
    }
    // A feed that gave no price now cannot be moved; the check below then refuses the loans that need it.
    feeds.retain(|x| !x.price.is_zero());
    out.coin_usd = feeds.iter().find(|x| x.exact).map(|x| f(x.price) / 10f64.powi(x.decimals as i32));

    let mut scenarios: Vec<u32> = vec![0];
    if !feeds.is_empty() {
        scenarios.extend(drops.iter().chain(&GRID));
    }
    let mut seen = std::collections::HashSet::new();
    scenarios.retain(|d| seen.insert(*d));
    let with = |sig: &str, a: &str| { let mut d = sel(sig); d.extend([0u8; 12]); d.extend(hexb(a)); d };
    let mut asks: Vec<Ask> = Vec::new();
    for a in &aave {
        asks.push((a.pool.clone(), with("getUserAccountData(address)", wallet), 6));
        asks.extend(a.assets.iter().map(|x| (a.oracle.clone(), with("getAssetPrice(address)", &x.asset), 1)));
    }
    asks.extend(morpho.iter().map(|m| (m.oracle.clone(), sel("price()"), 1)));
    for c in &comets {
        asks.push((c.comet.clone(), with("isLiquidatable(address)", wallet), 1));
        asks.push((c.comet.clone(), with("getPrice(address)", &c.base_feed), 1));
        asks.extend(c.collateral.iter().map(|x| (c.comet.clone(), with("getPrice(address)", &x.feed), 1)));
    }
    let mut others = Map::new();
    for x in &feeds {
        others.insert(x.address.clone(), json!({ "code": format!("0x{}", hex(&feed_code(x.decimals))) }));
    }
    // A node with little gas gets through some scenarios only: the rest is asked again, in at most four requests.
    let mut said: Vec<(u32, Said)> = Vec::new();
    for _ in 0..4 {
        let left = &scenarios[said.len()..];
        if left.is_empty() || !crate::onecall::on(chain) {
            break;
        }
        let table: Vec<Vec<U256>> = left.iter().map(|d| {
            let left = U256::from(10_000 - d);
            feeds.iter().map(|x| match x.way { Way::Falls => x.price * left / U256::from(10_000u64), Way::Rises => x.price * U256::from(10_000u64) / left }).collect()
        }).collect();
        match crate::onecall::run(http, chain, AT, &program(&table, &feeds, &asks), Value::Object(others.clone()), block, Duration::from_secs(10)).await {
            Ok(b) => {
                let Some(more) = unpack(&b, &asks).filter(|m| !m.is_empty()) else { break };
                said.extend(left.to_vec().into_iter().zip(more));
            }
            Err(crate::onecall::Fail::TooMuch) => {}
            Err(_) => break,
        }
    }
    let to_the_end = said.len() == scenarios.len();
    // With no feed of the coin among these loans every scenario is the first one.
    if feeds.is_empty() && let Some((_, s)) = said.first().cloned() {
        said.extend(drops.iter().map(|d| (*d, s.clone())));
    }
    let whole = !said.is_empty() && drops.iter().all(|d| said.iter().any(|s| s.0 == *d));
    const NOT_RUN: &str = "no public node ran the simulation right now; ask again in a few minutes";
    const NOT_ARRIVED: &str = "the replaced price did not reach this market's own oracle, so its answer would be wrong";
    const NOT_SAME: &str = "with today's price the simulation does not give today's health, so it is not believed";

    let mut o = 0;
    for a in &aave {
        let at = o;
        o += 1 + a.assets.len();
        if !whole {
            refuse(&mut out, &a.name, None, NOT_RUN);
            continue;
        }
        let one = |s: &Said, k: usize| s[at + k].as_ref().map_or(0.0, |w| f(w[0]));
        let first = &said[0].1;
        let mut moved: Vec<String> = Vec::new();
        let test = || -> Result<(BTreeMap<u32, Look>, Vec<String>), &str> {
            let mut looks = BTreeMap::new();
            for (d, s) in &said {
                let left = 1.0 - *d as f64 / 1e4;
                for (k, x) in a.assets.iter().enumerate() {
                    let (now, then) = (one(first, k + 1), one(s, k + 1));
                    arrived(t, &sym(&x.asset), "USD", now, then, left).ok_or(NOT_ARRIVED)?;
                    if (then / now - 1.0).abs() > 1e-6 && !moved.contains(&sym(&x.asset)) {
                        moved.push(sym(&x.asset));
                    }
                }
                let w = s[at].as_ref().ok_or(NOT_RUN)?;
                let (collateral, debt, health) = (f(w[0]) / 1e8, f(w[1]) / 1e8, f(w[5]) / 1e18);
                looks.insert(*d, Look { collateral, debt, line: health * debt, can_be_sold: w[5] < U256::from(1_000_000_000_000_000_000u64) });
            }
            if (looks[&0].health() / (f(a.account[5]) / 1e18) - 1.0).abs() > 0.01 {
                return Err(NOT_SAME);
            }
            Ok((looks, moved))
        };
        match test() {
            Ok((looks, moved)) => out.tested.push(Tested { protocol: a.name.clone(), market: None, id: None, dollars: true, moved, to_the_end, looks }),
            Err(why) => refuse(&mut out, &a.name, None, why),
        }
    }
    for m in &morpho {
        let at = o;
        o += 1;
        let (loan, coll) = (sym(&m.loan_token), sym(&m.collateral_token));
        let market = format!("{coll} / {loan}");
        if !whole {
            refuse(&mut out, "Morpho", Some(&market), NOT_RUN);
            continue;
        }
        let px = names.get(&m.loan_token).and_then(|n| Some(usd.get(&(chain, m.loan_token.clone()))? / 10f64.powi(n.1 as i32)));
        let owed = m.owed(l.now);
        let test = || -> Result<(BTreeMap<u32, Look>, bool), &str> {
            let mut looks = BTreeMap::new();
            let mut moves = related(t, &loan);
            let now = said[0].1[at].as_ref().map(|w| f(w[0])).filter(|p| *p > 0.0 || m.collateral.is_zero()).ok_or("its price contract gives no price")?;
            for (d, s) in &said {
                let left = 1.0 - *d as f64 / 1e4;
                let then = s[at].as_ref().map(|w| f(w[0])).ok_or("its price contract refuses to answer at such a price")?;
                if !m.collateral.is_zero() {
                    if names.get(&m.loan_token).is_none() || names.get(&m.collateral_token).is_none() {
                        return Err("the names of its tokens could not be read, so the price change could not be checked");
                    }
                    arrived(t, &coll, &loan, now, then, left).ok_or(NOT_ARRIVED)?;
                    moves |= (then / now - 1.0).abs() > 1e-6;
                }
                // In dollars, a loan in the coin itself falls too.
                let unit = px.unwrap_or(1.0) * if related(t, &loan) { left } else { 1.0 };
                let (line, all) = (m.line(then), f(m.collateral) * then / 1e36);
                looks.insert(*d, Look { collateral: all * unit, debt: owed * unit, line: line * unit, can_be_sold: line < owed });
            }
            if !m.price.is_zero() && (now / f(m.price) - 1.0).abs() > 0.01 {
                return Err(NOT_SAME);
            }
            Ok((looks, moves))
        };
        match test() {
            Ok((looks, moves)) => {
                let moved = if moves { [coll, loan].into_iter().filter(|x| related(t, x)).collect() } else { vec![] };
                out.tested.push(Tested { protocol: "Morpho".into(), market: Some(market), id: Some(m.id.clone()), dollars: px.is_some(), moved, to_the_end, looks });
            }
            Err(why) => refuse(&mut out, "Morpho", Some(&market), why),
        }
    }
    for c in &comets {
        let at = o;
        o += 2 + c.collateral.len();
        let base = sym(&c.base);
        let market = format!("{base} market");
        if !whole {
            refuse(&mut out, "Compound V3", Some(&market), NOT_RUN);
            continue;
        }
        let px = usd.get(&(chain, c.base.clone())).copied();
        let mut moved: Vec<String> = if related(t, &base) { vec![base.clone()] } else { vec![] };
        let test = || -> Result<(BTreeMap<u32, Look>, Vec<String>), &str> {
            let mut looks = BTreeMap::new();
            let get = |s: &Said, k: usize| s[at + k].as_ref().map(|w| f(w[0])).filter(|p| *p > 0.0).ok_or("one of its price feeds gave no price");
            let first = &said[0].1;
            let base_now = get(first, 1)?;
            for (d, s) in &said {
                let left = 1.0 - *d as f64 / 1e4;
                let base_then = get(s, 1)?;
                let mut prices = Vec::new();
                for (k, x) in c.collateral.iter().enumerate() {
                    let (now, then) = (get(first, k + 2)?, get(s, k + 2)?);
                    // Counted against the base coin, whatever unit the market uses.
                    arrived(t, &sym(&x.asset), &base, now / base_now, then / base_then, left).ok_or(NOT_ARRIVED)?;
                    if (then / now / (base_then / base_now) - 1.0).abs() > 1e-6 && !moved.contains(&sym(&x.asset)) {
                        moved.push(sym(&x.asset));
                    }
                    prices.push(then);
                }
                let unit = px.unwrap_or(1.0) / (base_then / 1e8) * if related(t, &base) { left } else { 1.0 };
                let ((all, _, line), owed) = (c.lines(&prices), c.owed(base_then));
                let sold = s[at].as_ref().map(|w| !w[0].is_zero()).ok_or(NOT_RUN)?;
                // The contract's own word against our sum, except right at the edge.
                if sold != (line < owed) && (line / owed - 1.0).abs() > 0.001 {
                    return Err("Compound's own answer differs from the worked out one, so neither is shown");
                }
                looks.insert(*d, Look { collateral: all * unit, debt: owed * unit, line: line * unit, can_be_sold: sold });
            }
            Ok((looks, moved))
        };
        match test() {
            Ok((looks, moved)) => out.tested.push(Tested { protocol: "Compound V3".into(), market: Some(market), id: Some(c.comet.clone()), dollars: px.is_some(), moved, to_the_end, looks }),
            Err(why) => refuse(&mut out, "Compound V3", Some(&market), why),
        }
    }
    out
}

// ---- the tool ----

fn r2(x: f64) -> Value {
    if x.is_finite() { crate::pools::num((x * 100.0).round() / 100.0) } else { Value::Null }
}

/// Drops in hundredths of a percent, from a list, a number or text ("10,20,30").
fn drops_of(a: &Map<String, Value>) -> Result<Vec<u32>, ToolError> {
    let wrong = || bad("drops must be percents between 0.1 and 99, e.g. [10, 20, 30, 50]");
    let list: Vec<f64> = match a.get("drops") {
        None | Some(Value::Null) => vec![10.0, 20.0, 30.0, 50.0],
        Some(Value::Array(v)) => v.iter().map(|x| x.as_f64().or_else(|| x.as_str()?.trim().parse().ok()).ok_or_else(wrong)).collect::<Result<_, _>>()?,
        Some(Value::Number(n)) => vec![n.as_f64().ok_or_else(wrong)?],
        Some(Value::String(s)) => s.trim_matches(['[', ']']).split(',').map(|x| x.trim().trim_end_matches('%').parse().map_err(|_| wrong())).collect::<Result<_, _>>()?,
        _ => return Err(wrong()),
    };
    if list.is_empty() || list.len() > 10 || list.iter().any(|d| !(0.1..=99.0).contains(d)) {
        return Err(if list.len() > 10 { bad("at most 10 drops at once") } else { wrong() });
    }
    let mut v: Vec<u32> = list.iter().map(|d| (d * 100.0).round() as u32).collect();
    v.sort();
    v.dedup();
    Ok(v)
}

fn loan_json(chain: i64, x: &Tested, drops: &[u32], coin_usd: Option<f64>) -> Value {
    let now = x.looks[&0];
    let money = |v: f64| if x.dollars { r2(v) } else { Value::Null };
    let rows: Vec<Value> = drops.iter().filter_map(|d| Some((d, x.looks.get(d)?))).map(|(d, l)| {
        let lt = if l.collateral > 0.0 { l.line / l.collateral } else { 0.0 };
        let need = |h: f64| json!({ "repayUsd": money((l.debt - l.line / h).max(0.0)), "orAddCollateralUsd": if lt > 0.0 { money(((h * l.debt - l.line) / lt).max(0.0)) } else { Value::Null } });
        json!({
            "dropPct": r2(*d as f64 / 100.0), "coinPriceUsd": coin_usd.map(|p| r2(p * (1.0 - *d as f64 / 1e4))),
            "healthFactorBefore": r2(now.health()), "healthFactorAfter": r2(l.health()), "canBeLiquidated": l.can_be_sold,
            "collateralUsd": money(l.collateral), "debtUsd": money(l.debt),
            "toStayAbove1": need(1.0), "toHealthFactor1_5": need(1.5),
        })
    }).collect();
    let at = breaks_at(&x.looks);
    json!({
        "chain": crate::tokens::chain_name(chain), "chainId": chain, "protocol": x.protocol, "market": x.market, "id": x.id,
        "collateralUsd": money(now.collateral), "debtUsd": money(now.debt), "healthFactor": r2(now.health()),
        "movesWithTheCoin": x.moved, "affected": !x.moved.is_empty(),
        "liquidatedAtDropPct": at.map(r2),
        "liquidationNote": match at {
            Some(0.0) => "It can be liquidated already, before any drop.".to_string(),
            Some(d) => format!("It can be liquidated once the coin has fallen {}%{}.", crate::pools::num_text((d * 100.0).round() / 100.0), coin_usd.map(|p| format!(", at about ${}", crate::pools::num_text((p * (100.0 - d)).round() / 100.0))).unwrap_or_default()),
            None if !x.to_the_end => "The drop that liquidates it could not be looked for in full right now; the drops below are right.".into(),
            None if x.moved.is_empty() => "Nothing in this loan moves with this coin.".into(),
            None if x.looks.last_key_value().is_some_and(|(_, l)| l.health() >= now.health()) => "A fall of this coin does not hurt this loan: what is owed falls at least as fast as the collateral.".into(),
            None => "Even a fall of 99% of this coin alone does not make it liquidatable.".into(),
        },
        "drops": rows,
    })
}

const LEFT_OUT: &str = "Read here: Aave V3 and its copies (SparkLend, HyperLend, HypurrFi), Compound V3, and the Morpho markets that Morpho lists or its listed vaults lend into. Not read: Venus, Compound V2, Moonwell, Fluid, Euler, Aave V4, unlisted Morpho markets, loans on Solana, and positions held through another contract.";

pub async fn crash_test(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    crash(a, ctx.http).await
}

async fn crash(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let wallet = opt_str(a, "wallet")?.map(|w| w.trim().to_lowercase()).ok_or_else(|| bad("wallet is required"))?;
    if !crate::poolsync::is_addr(&wallet) {
        return Err(bad("wallet must be a 0x address."));
    }
    let drops = drops_of(a)?;
    let coin_in = opt_str(a, "coin")?.filter(|c| !c.trim().is_empty()).unwrap_or_else(|| "ETH".into());
    let chains: Vec<i64> = match opt_str(a, "chain")?.filter(|c| !c.trim().is_empty() && !c.trim().eq_ignore_ascii_case("all")) {
        Some(c) => vec![crate::lite::token_chain_id(&c).ok_or_else(|| ToolError(format!("Unknown chain \"{c}\".")))?],
        None => crate::loans::MAIN_CHAINS.to_vec(),
    };
    // An address stands for its token, looked up on the first chain that knows it.
    let coin = if coin_in.trim().starts_with("0x") {
        let at = coin_in.trim().to_lowercase();
        if !crate::poolsync::is_addr(&at) {
            return Err(bad("coin must be a symbol like ETH, BTC or LINK, or a token address."));
        }
        let found = futures::future::join_all(chains.iter().map(|c| crate::loans::names(http, *c, std::slice::from_ref(&at)))).await;
        found.into_iter().find_map(|mut n| n.remove(&at)).ok_or_else(|| ToolError(format!("{at} is not a token on {}.", if chains.len() == 1 { crate::tokens::chain_name(chains[0]) } else { "the chains read".into() })))?.0
    } else {
        coin_in
    };
    let t = ticker(&coin);
    let wal = wallet.as_str();
    let (tr, dr) = (t.as_str(), drops.as_slice());
    let all = futures::future::join_all(chains.iter().map(|&c| async move {
        let (p, l) = crate::loans::recent(http, c, wal).await;
        let nothing_here = p.pools.is_empty() && p.comets.is_empty() && p.ids.is_empty() && !p.no_ids;
        (c, nothing_here, on_chain(http, c, wal, &p, &l, tr, dr, None).await)
    })).await;
    if let [(c, true, _)] = all.as_slice() {
        return Err(ToolError(format!("No lending market that can be tested is known on {}.", crate::tokens::chain_name(*c))));
    }
    let coin_usd = all.iter().find_map(|x| x.2.coin_usd);
    let mut tested: Vec<(i64, &Tested, Option<f64>)> = all.iter().flat_map(|(c, _, o)| o.tested.iter().map(move |x| (*c, x, o.coin_usd.or(coin_usd)))).collect();
    // The one that breaks first stands first.
    tested.sort_by(|x, y| breaks_at(&x.1.looks).unwrap_or(1e9).total_cmp(&breaks_at(&y.1.looks).unwrap_or(1e9)));
    let not_covered: Vec<Value> = all.iter().flat_map(|x| x.2.not_covered.clone()).collect();
    let summary: Vec<Value> = drops.iter().map(|d| {
        let sold: Vec<&Look> = tested.iter().filter_map(|x| x.1.looks.get(d)).filter(|l| l.can_be_sold).collect();
        let known = tested.iter().filter(|x| x.1.looks.get(d).is_some_and(|l| l.can_be_sold)).all(|x| x.1.dollars);
        json!({ "dropPct": r2(*d as f64 / 100.0), "coinPriceUsd": coin_usd.map(|p| r2(p * (1.0 - *d as f64 / 1e4))), "loansThatCanBeLiquidated": sold.len(), "theirDebtUsd": if known { r2(sold.iter().map(|l| l.debt).sum()) } else { Value::Null } })
    }).collect();
    let answer = match tested.first() {
        None if !not_covered.is_empty() => "No loan could be tested. notCovered says what was not read or not believed.".to_string(),
        None => format!("This wallet owes nothing on the markets read{}.", if chains.len() == 1 { format!(" on {}", crate::tokens::chain_name(chains[0])) } else { String::new() }),
        Some((c, x, _)) => match breaks_at(&x.looks) {
            Some(0.0) => format!("Its {} loan on {} can be liquidated already.", x.protocol, crate::tokens::chain_name(*c)),
            Some(d) => format!("The first loan to break is {} on {}: it can be liquidated once {t} has fallen {}%.", x.protocol, crate::tokens::chain_name(*c), crate::pools::num_text((d * 100.0).round() / 100.0)),
            None if tested.iter().any(|x| !x.1.to_the_end) => "The breaking point of a loan could not be looked for in full right now; the drops asked for are right.".into(),
            None => format!("No tested loan becomes liquidatable from a fall of {t} alone."),
        },
    };
    Ok(json!({
        "wallet": wallet, "coin": t, "coinPriceUsd": coin_usd.map(r2), "chains": chains.iter().map(|c| crate::tokens::chain_name(*c)).collect::<Vec<_>>(),
        "answer": answer, "summary": summary,
        "loans": tested.iter().map(|(c, x, p)| loan_json(*c, x, &drops, *p)).collect::<Vec<_>>(),
        "positionsWithoutDebt": all.iter().map(|x| x.2.without_debt).sum::<usize>(),
        "notCovered": not_covered,
        "notes": [
            "The lending contracts worked this out themselves in a simulation with the coin's price feed replaced. Staked and bridged versions of the coin (wstETH, cbETH, LBTC) fall by the same percent; every other coin keeps its price.",
            "A real crash also moves other coins, and interest keeps adding to the debt. repayUsd and orAddCollateralUsd are what would be needed after the drop, one or the other; the collateral is counted at the loan's average liquidation threshold.",
            LEFT_OUT,
            "This is a calculation, not financial advice.",
        ],
    }))
}

pub fn definition(read: &Value) -> Value {
    json!({ "name": "crash_test", "title": "Crash test a wallet's loans",
        "description": "What happens to a wallet's loans when a coin falls: for each drop the health factor before and after, whether the loan can be liquidated, how much would have to be repaid or added, and the exact drop at which it would be liquidated. The lending contracts answer themselves in a simulation with the price feed replaced, so linked coins (wstETH, cbETH) follow. Covers Aave V3 and its copies (SparkLend, HyperLend), Morpho Blue and Compound V3; what is not covered is said. Answers \"what if ETH drops 30%\", \"at what ETH price am I liquidated\". Read only, not advice.",
        "inputSchema": { "type": "object", "properties": {
            "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$" },
            "chain": { "type": "string", "description": "One chain (name or id). Default: all main lending chains." },
            "coin": { "type": "string", "description": "The coin that falls: ETH (default), BTC, LINK or any symbol or token address. ETH and BTC include their wrapped, bridged and staked versions." },
            "drops": { "type": "array", "items": { "type": "number", "minimum": 0.1, "maximum": 99 }, "maxItems": 10, "description": "Percents to test. Default [10, 20, 30, 50]." }
        }, "required": ["wallet"] }, "annotations": read })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loans::tests::{real, top};

    #[test]
    fn relatives_of_a_coin() {
        for s in ["WETH", "wstETH", "cbETH", "weETH", "ETHx"] {
            assert!(related("ETH", s), "{s}");
        }
        assert!(!related("ETH", "ETHFI") && !related("ETH", "USDe") && related("BTC", "cbBTC") && !related("SOL", "SolvBTC") && related("LINK", "LINK") && !related("LINK", "stLINKx"));
        assert_eq!((ticker("weth"), ticker("cbBTC"), ticker("LINK")), ("ETH".into(), "BTC".into(), "LINK".into()));
    }

    #[test]
    fn feeds_are_known_by_their_names() {
        let w = |t: &str, d: &str| pair(d).and_then(|(b, q)| way(t, &b, &q));
        assert_eq!(w("ETH", "ETH / USD"), Some(Way::Falls));
        assert_eq!(w("ETH", "ETH / USD SVR Price Feed"), Some(Way::Falls));
        assert_eq!(w("ETH", "USDC / ETH"), Some(Way::Rises));
        assert_eq!(w("ETH", "WSTETH / ETH"), None);
        assert_eq!(w("ETH", "BTC / USD"), None);
        assert_eq!(w("BTC", "Custom price feed for WBTC / USD"), Some(Way::Falls));
        assert_eq!(w("ETH", "Constant price feed"), None);
    }

    #[test]
    fn the_programs_build() {
        feed_code(8);
        feed_code(18);
        let feeds = vec![Feed { address: AT.into(), way: Way::Falls, exact: true, price: U256::from(5u64), decimals: 8 }; 3];
        let asks: Vec<Ask> = vec![(AT.into(), vec![1, 2, 3, 4], 1); 30];
        assert!(program(&vec![vec![U256::from(1u64); 3]; 25], &feeds, &asks).len() < 24_000);
        assert!(!program(&[vec![]], &[], &asks).is_empty());
    }

    #[test]
    fn answers_are_cut_into_scenarios() {
        let asks: Vec<Ask> = vec![(AT.into(), vec![], 2), (AT.into(), vec![], 1)];
        let b = |w: &[u64]| w.iter().flat_map(|x| U256::from(*x).to_be_bytes::<32>()).collect::<Vec<u8>>();
        let n = |x: u64| U256::from(x);
        assert_eq!(unpack(&b(&[0, 1, 7, 8, 0, 0, 1, 9, 9]), &asks), Some(vec![vec![Some(vec![n(7), n(8)]), None]]));
        assert_eq!(unpack(&b(&[1, 1, 7, 8, 1, 5]), &asks), None, "a feed did not take its price");
    }

    #[test]
    fn the_breaking_point_lies_between_two_looks() {
        let l = |line: f64, debt: f64| Look { collateral: line, debt, line, can_be_sold: line < debt };
        assert_eq!(breaks_at(&[(0, l(100.0, 80.0)), (1000, l(90.0, 80.0)), (3000, l(70.0, 80.0))].into()), Some(20.0));
        assert_eq!(breaks_at(&[(0, l(100.0, 80.0)), (9900, l(90.0, 80.0))].into()), None);
        assert_eq!(breaks_at(&[(0, l(70.0, 80.0))].into()), Some(0.0));
    }

    #[test]
    fn drops_come_as_lists_numbers_or_text() {
        let d = |v: Value| drops_of(json!({ "drops": v }).as_object().unwrap()).ok();
        assert_eq!(d(json!([30, 10, 10])), Some(vec![1000, 3000]));
        assert_eq!(d(json!("5, 12.5%")), Some(vec![500, 1250]));
        assert_eq!(d(json!([0])), None);
        assert_eq!(d(json!([100])), None);
        assert_eq!(d(Value::Null), Some(vec![1000, 2000, 3000, 5000]));
    }

    /// Our own sums for an Aave loan: every asset's amount, price and threshold (its eMode's when it is in one).
    async fn slow(http: &reqwest::Client, chain: i64, a: &crate::loans::Aave, t: &str, left: f64, block: u64) -> f64 {
        let mut n = [0u8; 32];
        n[31] = a.emode as u8;
        let ask: Vec<_> = ["getEModeCategoryCollateralConfig(uint8)", "getEModeCategoryCollateralBitmap(uint8)"].iter().map(|s| { let mut d = sel(s); d.extend(n); (a.pool.clone(), d) }).collect();
        let toks: Vec<String> = a.assets.iter().map(|x| x.asset.clone()).collect();
        let (r, names) = futures::join!(crate::positions::mc_usual(http, chain, &ask, Some(block)), crate::loans::names(http, chain, &toks));
        let word = |i: usize, w: usize| r[i].as_ref().and_then(|b| b.get(32 * w..32 * w + 32)).map(U256::from_be_slice).unwrap_or(U256::ZERO);
        let (mut line, mut debt) = (0.0, 0.0);
        for x in &a.assets {
            let c = x.config.as_limbs()[0];
            let usd = f(x.price) / 1e8 / 10f64.powi((c >> 48 & 0xff) as i32) * if related(t, &names[&x.asset].0) { left } else { 1.0 };
            let own = (c >> 16 & 0xffff) as f64 / 1e4;
            let lt = if a.emode > 0 && word(1, 0).bit(x.id as usize) { f(word(0, 1)) / 1e4 } else { own };
            if a.uses.bit(2 * x.id as usize + 1) {
                line += f(x.supplied) * usd * lt;
            }
            debt += f(x.debt) * usd;
        }
        line / debt
    }

    /// The simulation against our own sums, for wallets that borrowed lately, at one block; and the drop found, tried.
    /// cargo test crash_test_live -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "asks public nodes"]
    async fn crash_test_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::refresh(&http).await;
        crate::rpcpool::rank(&http).await;
        let one_chain = |chain: i64, t: &'static str| { let http = http.clone(); async move {
            let block = top(&http, chain).await - 4;
            let p = crate::loans::places(&http, chain).await;
            let (mut ok, mut wrong, mut edge, mut edge_wrong, mut ms, mut kinds) = (0, 0, 0, 0, vec![], HashMap::<String, usize>::new());
            for w in real(&http, chain, block).await {
                let l = crate::loans::read(&http, chain, &w, &p, Some(block)).await;
                let at = std::time::Instant::now();
                let drops = [1000, 2000, 3000, 5000];
                let o = on_chain(&http, chain, &w, &p, &l, t, &drops, Some(block)).await;
                ms.push(at.elapsed().as_millis());
                for x in &o.not_covered {
                    println!("{chain} {t} {w} not covered: {x}");
                }
                for x in &o.tested {
                    *kinds.entry(format!("{}{}", x.protocol, if x.moved.is_empty() { " (not touched)" } else { "" })).or_default() += 1;
                    if let Some(a) = l.aave.iter().flatten().find(|a| x.market.is_none() && a.name == x.protocol) {
                        for d in drops {
                            let (sim, own) = (x.looks[&d].health(), slow(&http, chain, a, t, 1.0 - d as f64 / 1e4, block).await);
                            if (sim / own - 1.0).abs() < 0.002 { ok += 1 } else { wrong += 1; println!("{chain} {t} {w} {} -{}%: simulated {sim:.4}, own {own:.4}, eMode {}", x.protocol, d / 100, a.emode); }
                        }
                    }
                    // Just before and just after the point found, the contracts themselves must disagree about selling.
                    if let Some(b) = breaks_at(&x.looks).filter(|b| *b > 0.1 && *b < 98.9) {
                        let near = [(b * 100.0).floor() as u32 - 2, (b * 100.0).ceil() as u32 + 2];
                        let again = on_chain(&http, chain, &w, &p, &l, t, &near, Some(block)).await;
                        if let Some(y) = again.tested.iter().find(|y| y.protocol == x.protocol && y.id == x.id) {
                            if !y.looks[&near[0]].can_be_sold && y.looks[&near[1]].can_be_sold { edge += 1 } else { edge_wrong += 1; println!("{chain} {t} {w} {} {:?} edge {b}: {:?} {:?}", x.protocol, x.market, y.looks[&near[0]], y.looks[&near[1]]); }
                        }
                    }
                }
            }
            ms.sort();
            println!("{chain} {t}: health equal to our own sums {ok}, not {wrong}; breaking point right {edge}, not {edge_wrong}; {} ms (middle); tested {kinds:?}", ms[ms.len() / 2]);
            wrong + edge_wrong
        }};
        let r = futures::future::join_all([one_chain(8453, "ETH"), one_chain(1, "ETH"), one_chain(42161, "ETH"), one_chain(8453, "BTC")]).await;
        assert_eq!(r.iter().sum::<i32>(), 0);
    }

    /// The whole answer, to look at: CRASH_WALLET=0x... cargo test crash_answer_live -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "asks public nodes"]
    async fn crash_answer_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::refresh(&http).await;
        crate::rpcpool::rank(&http).await;
        let block = top(&http, 8453).await - 4;
        let ws = match std::env::var("CRASH_WALLET") { Ok(w) => vec![w], Err(_) => real(&http, 8453, block).await.into_iter().step_by(5).take(3).collect() };
        for (i, w) in ws.iter().enumerate() {
            for coin in ["ETH", "BTC"] {
                let a = json!({ "wallet": w, "coin": coin });
                let at = std::time::Instant::now();
                let r = crash(a.as_object().unwrap(), &http).await.map_err(|e| e.0).unwrap();
                println!("{w} {coin} {:?}: {}", at.elapsed(), r["answer"]);
                println!("{}", if i == 0 && coin == "ETH" { serde_json::to_string_pretty(&r).unwrap() } else { r["notCovered"].to_string() });
            }
        }
    }
}
