//! A wallet's sAERO: where its votes are, what they earn, when they can move, and what is there to claim, on every chain
//! Aero runs on (`aero_positions`); claiming all of it in one transaction on Base, kept or sold (`build_aero_claim`).
//!
//! Base is the root chain: votes and claims are sent there and reach the other chains as messages. The leaf voter has
//! the same address everywhere; each chain has its own registry (Dromos-Labs/metadex-public deployment addresses).

use super::*;
use crate::launchpads::{calldata, unhex, T};
use crate::positions::mc;
use std::collections::{HashMap, HashSet};

pub(crate) const LEAF_VOTER: &str = "0x382409fad8503fbcdbb27a4211551fa03e884078";
const ROOT_ORCHESTRATOR: &str = "0x4f347fec2aeb8fdb569045af4d0806ee7f7f6194";
/// The only caller a leaf voter takes a claim message from; the same on every leaf chain.
const LEAF_ORCHESTRATOR: &str = "0x7ea1079604af6da2282b80f4cdc6cea7b07914fe";
const BASE: i64 = 8453;
const ZERO: &str = "0x0000000000000000000000000000000000000000";
const WETH: &str = "0x4200000000000000000000000000000000000006";
const USDC: &str = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";
/// AERO since the 2026-10-22 launch.
pub(super) const AERO: &str = "0x3f5bf3edac59d650d8fdf9657a71f2f904a3a4ee";
/// The wait between two moves at launch, used when the live one cannot be read.
const COOLDOWN: i64 = 169_200;
/// Checkpoints one read or claim walks; a position that moved very often may need a second claim.
const CHECKPOINTS: u128 = 100;
const MAX_POSITIONS: u128 = 20;
/// A reward worth less is claimed but not sold.
const MIN_SELL_USD: f64 = 0.1;
/// Wider than a normal swap: in a one-confirmation batch one sale that misses its minimum undoes the claim with it.
const SELL_SLIPPAGE_BPS: u32 = 200;
/// How long a chain's list of reward contracts and incentive programs is kept.
const LIST_FOR: Duration = Duration::from_mins(30);

/// (chain id, its name in the scan, registry).
const CHAINS: [(i64, &str, &str); 7] = [
    (8453, "base", "0x7b2a2c12dc5ea2a31455952a05031c3e4bb28f3e"),
    (4663, "robinhood", "0xdd1705e23762f4d6e44d8c31bd8ea80c54612239"),
    (1, "ethereum", "0xdd1705e23762f4d6e44d8c31bd8ea80c54612239"),
    (42161, "arbitrum", "0x9e635b2c689fc52201df7ef1c9fa607c2f58f666"),
    (10, "optimism", "0xb6f9705a631cc1c0e8570ffde48882c95e2df408"),
    (57073, "ink", "0xdd1705e23762f4d6e44d8c31bd8ea80c54612239"),
    (5042, "arc", "0xce44907dc45d3bfa3f5f6035b0e6e8b22d780a42"),
];

fn c(to: &str, sig: &str, a: &[T]) -> (String, Vec<u8>) {
    (to.to_string(), unhex(&calldata(sig, a)))
}
fn ad(x: &str) -> T {
    T::Addr(x.to_string())
}
fn n(b: &Option<Vec<u8>>, i: usize) -> u128 {
    b.as_deref().map_or(0, |b| crate::launchpads::word(b, i))
}
fn addr(b: &Option<Vec<u8>>, i: usize) -> Option<String> {
    let w = b.as_deref()?.get(i * 32 + 12..i * 32 + 32)?;
    Some(format!("0x{}", alloy_primitives::hex::encode(w))).filter(|a| a != ZERO)
}
fn list(b: &Option<Vec<u8>>) -> Vec<String> {
    (0..n(b, 1).min(64) as usize).filter_map(|i| addr(b, 2 + i)).collect()
}
fn whole(raw: u128) -> f64 {
    raw as f64 / 1e18
}
fn r2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}
fn chain_name(id: i64) -> &'static str {
    CHAINS.iter().find(|c| c.0 == id).map_or("?", |c| c.1)
}

#[derive(Clone, Debug, Default)]
pub(super) struct Place {
    pub chain: i64,
    pub gauge: String,
    pub raw: u128,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Held {
    pub id: u128,
    pub staked: u128,
    pub power: u128,
    pub permanent: bool,
    pub end: i64,
    pub idle: u128,
    pub on_base: u128,
    /// Unix seconds when its votes on Base can move again; in the past when they can now.
    pub free_at: i64,
    /// Another address that may move its votes.
    pub operator: Option<String>,
    pub places: Vec<Place>,
}

impl Held {
    /// How much one voted sAERO still weighs: a lock that is running out votes with less than it holds.
    fn weight(&self) -> f64 {
        let all = self.idle + self.places.iter().map(|p| p.raw).sum::<u128>();
        if all == 0 { 1.0 } else { (self.power as f64 / all as f64).min(1.0) }
    }

    /// The power that can be moved from here: idle and on Base.
    pub fn budget(&self) -> f64 {
        whole(self.idle + self.on_base) * self.weight()
    }
}

/// `held`, up to 20 seconds old: for estimates while a person edits a split.
pub(super) async fn held_lately(http: &reqwest::Client, wallet: &str) -> Result<Vec<Held>, ToolError> {
    static SEEN: LazyLock<Mutex<HashMap<String, (Instant, Vec<Held>)>>> = LazyLock::new(Default::default);
    const FOR: Duration = Duration::from_secs(20);
    if let Some((at, v)) = SEEN.lock().unwrap().get(wallet) && at.elapsed() < FOR {
        return Ok(v.clone());
    }
    let (v, _) = held(http, wallet).await?;
    let mut s = SEEN.lock().unwrap();
    s.retain(|_, x| x.0.elapsed() < FOR);
    s.insert(wallet.to_string(), (Instant::now(), v.clone()));
    Ok(v)
}

/// Every sAERO position `wallet` holds, with where its votes are on every chain. Also how many it holds in all.
pub(super) async fn held(http: &reqwest::Client, wallet: &str) -> Result<(Vec<Held>, u128), ToolError> {
    let head = mc(http, BASE, &[c(ESCROW, "balanceOf(address)", &[ad(wallet)]), c(LEAF_VOTER, "allocationCooldown()", &[])]).await;
    if head[0].is_none() {
        return Err(ToolError("Base did not answer. Try again in a moment.".into()));
    }
    let total = n(&head[0], 0);
    let wait = Some(n(&head[1], 0) as i64).filter(|x| *x > 0).unwrap_or(COOLDOWN);
    let ids = mc(http, BASE, &(0..total.min(MAX_POSITIONS)).map(|i| c(ESCROW, "tokenOfOwnerByIndex(address,uint256)", &[ad(wallet), T::U(i)])).collect::<Vec<_>>()).await;
    let ids: Vec<u128> = ids.iter().filter(|b| b.is_some()).map(|b| n(b, 0)).collect();
    const PER: usize = 6;
    let mut calls = Vec::new();
    for id in &ids {
        let t = || T::U(*id);
        calls.extend([
            c(ESCROW, "staked(uint256)", &[t()]),
            c(ESCROW, "balanceOfNFT(uint256)", &[t()]),
            c(ROOT_VOTER, "allocationChainAmounts(uint256,uint256)", &[t(), T::U(0)]),
            c(LEAF_VOTER, "tokenStates(uint256)", &[t()]),
            c(LEAF_VOTER, "accumulatedCooldownReduction(uint256)", &[t()]),
            c(LEAF_VOTER, "allocatedGauges(uint256)", &[t()]),
        ]);
        calls.extend(CHAINS.iter().map(|ch| c(ROOT_VOTER, "allocationChainAmounts(uint256,uint256)", &[t(), T::U(ch.0 as u128)])));
    }
    let per = PER + CHAINS.len();
    let got = mc(http, BASE, &calls).await;
    let mut out = Vec::new();
    // (chain, which position) for the other chains, whose gauges are asked there.
    let mut away: HashMap<i64, Vec<usize>> = HashMap::new();
    for (k, id) in ids.iter().enumerate() {
        let r = &got[k * per..(k + 1) * per];
        let last = n(&r[3], 1) as i64;
        let permanent = n(&r[0], 2) == 1;
        let mut h = Held {
            id: *id, staked: n(&r[0], 0), power: n(&r[1], 0), permanent, end: if permanent { 0 } else { n(&r[0], 1) as i64 },
            idle: n(&r[2], 0), on_base: n(&r[PER], 0), operator: addr(&r[3], 0),
            free_at: if last > 0 { last + (wait - n(&r[4], 0) as i64).max(0) } else { 0 },
            places: list(&r[5]).into_iter().map(|gauge| Place { chain: BASE, gauge, raw: 0 }).collect(),
        };
        for (i, ch) in CHAINS.iter().enumerate().skip(1) {
            let raw = n(&r[PER + i], 0);
            if raw > 0 {
                h.places.push(Place { chain: ch.0, gauge: String::new(), raw });
                away.entry(ch.0).or_default().push(k);
            }
        }
        if h.staked > 0 {
            out.push((k, h));
        }
    }
    let far = futures::future::join_all(away.into_iter().map(|(chain, ks)| {
        let ids = &ids;
        async move {
            let lists = mc(http, chain, &ks.iter().map(|k| c(LEAF_VOTER, "allocatedGauges(uint256)", &[T::U(ids[*k])])).collect::<Vec<_>>()).await;
            ks.iter().zip(&lists).flat_map(|(k, l)| list(l).into_iter().map(move |gauge| (*k, Place { chain, gauge, raw: 0 }))).collect::<Vec<_>>()
        }
    }))
    .await;
    for (k, p) in far.into_iter().flatten() {
        if let Some((_, h)) = out.iter_mut().find(|(i, _)| *i == k) {
            h.places.retain(|x| x.chain != p.chain || !x.gauge.is_empty());
            h.places.push(p);
        }
    }
    let mut out: Vec<Held> = out.into_iter().map(|(_, h)| h).collect();
    let want: Vec<(usize, usize, i64, u128, String)> = out.iter().enumerate().flat_map(|(i, h)| h.places.iter().enumerate().filter(|(_, p)| !p.gauge.is_empty()).map(move |(j, p)| (i, j, p.chain, h.id, p.gauge.clone()))).collect();
    let chains: HashSet<i64> = want.iter().map(|w| w.2).collect();
    let amounts = futures::future::join_all(chains.into_iter().map(|chain| {
        let mine: Vec<_> = want.iter().filter(|w| w.2 == chain).collect();
        async move {
            let r = mc(http, chain, &mine.iter().map(|w| c(LEAF_VOTER, "allocations(uint256,address)", &[T::U(w.3), ad(&w.4)])).collect::<Vec<_>>()).await;
            mine.iter().zip(&r).map(|(w, b)| (w.0, w.1, n(b, 0))).collect::<Vec<_>>()
        }
    }))
    .await;
    for (i, j, raw) in amounts.into_iter().flatten() {
        out[i].places[j].raw = raw;
    }
    out.iter_mut().for_each(|h| h.places.retain(|p| p.raw > 0));
    Ok((out, total))
}

/// The position asked for by number, or the first.
pub(super) fn pick(list: &[Held], want: Option<u128>) -> Result<&Held, ToolError> {
    match want {
        Some(id) => list.iter().find(|h| h.id == id).ok_or_else(|| ToolError(format!("This wallet does not hold sAERO #{id}. It holds {}.", list.iter().map(|h| format!("#{}", h.id)).collect::<Vec<_>>().join(", ")))),
        None => list.first().ok_or_else(|| ToolError(NONE.into())),
    }
}
pub(super) const NONE: &str = "This wallet holds no staked AERO (sAERO) on Base.";

pub(super) fn token_id(a: &Map<String, Value>) -> Option<u128> {
    a.get("tokenId").and_then(|v| v.as_u64().map(u128::from).or_else(|| v.as_str().and_then(|s| s.trim_start_matches('#').parse().ok())))
}

/// Votes already placed by one position, whole sAERO by (chain name, gauge): its own weight must not count against it.
pub(super) fn own(h: &Held) -> HashMap<(String, String), f64> {
    h.places.iter().map(|p| ((chain_name(p.chain).to_string(), p.gauge.clone()), whole(p.raw) * h.weight())).collect()
}

/// One gauge's rewards contract and how many incentive programs it has had (ended ones can still owe something).
#[derive(Clone)]
struct Payer {
    pool: String,
    rewards: String,
    programs: u128,
}

/// Every rewards contract on one chain.
async fn payers(http: &reqwest::Client, data: &Value, chain: i64, name: &str, registry: &str) -> Vec<Payer> {
    static KEPT: LazyLock<Mutex<HashMap<i64, (Instant, Vec<Payer>)>>> = LazyLock::new(Default::default);
    if let Some((at, v)) = KEPT.lock().unwrap().get(&chain) && at.elapsed() < LIST_FOR {
        return v.clone();
    }
    let gs: Vec<(String, String)> = data["gauges"].as_array().into_iter().flatten().filter(|g| g["chain"] == name).filter_map(|g| Some((g["gauge"].as_str()?.to_lowercase(), g["pool"].as_str()?.to_lowercase()))).collect();
    let rw = mc(http, chain, &gs.iter().map(|g| c(registry, "gaugeToRewards(address)", &[ad(&g.0)])).collect::<Vec<_>>()).await;
    let found: Vec<(String, String)> = gs.iter().zip(&rw).filter_map(|(g, r)| Some((g.1.clone(), addr(r, 0)?))).collect();
    let counts = mc(http, chain, &found.iter().map(|f| c(&f.1, "incentiveCount()", &[])).collect::<Vec<_>>()).await;
    let out: Vec<Payer> = found.into_iter().zip(&counts).map(|((pool, rewards), k)| Payer { pool, rewards, programs: n(k, 0).min(200) }).collect();
    // A chain that answered only in part is asked again next time.
    if rw.iter().all(Option::is_some) && counts.iter().all(Option::is_some) && !out.is_empty() {
        KEPT.lock().unwrap().insert(chain, (Instant::now(), out.clone()));
    }
    out
}

/// What one position can claim on one chain.
#[derive(Clone, Debug, Default)]
struct Owed {
    chain: i64,
    fees: Vec<String>,
    incentives: Vec<(String, u128)>,
    tokens: Vec<(String, u128)>,
    /// Gas the message may use on that chain and the wei Base charges to carry it; zero on Base.
    gas: u128,
    value: u128,
    /// The cost could not be read, so this chain is left out of the claim.
    stuck: bool,
}

async fn owed_on(http: &reqwest::Client, data: &Value, chain: i64, name: &str, registry: &str, id: u128, to: &str) -> Option<Owed> {
    let ps = payers(http, data, chain, name, registry).await;
    let progs: Vec<(usize, u128)> = ps.iter().enumerate().flat_map(|(i, p)| (1..=p.programs).map(move |k| (i, k))).collect();
    let fee_calls: Vec<_> = ps.iter().map(|p| c(&p.rewards, "earnedFees(uint256,uint256)", &[T::U(id), T::U(CHECKPOINTS)])).collect();
    let inc_calls: Vec<_> = progs.iter().map(|(i, k)| c(&ps[*i].rewards, "earnedIncentives(uint256,uint256,uint256)", &[T::U(id), T::U(*k), T::U(CHECKPOINTS)])).collect();
    let (fees, incs) = futures::join!(mc(http, chain, &fee_calls), mc(http, chain, &inc_calls));
    let paid: Vec<(usize, u128, u128)> = fees.iter().enumerate().map(|(i, b)| (i, n(b, 0), n(b, 1))).filter(|x| x.1 > 0 || x.2 > 0).collect();
    let streams: Vec<((usize, u128), u128)> = progs.iter().zip(&incs).map(|(p, b)| (*p, n(b, 0))).filter(|x| x.1 > 0).collect();
    if paid.is_empty() && streams.is_empty() {
        return None;
    }
    let mut calls: Vec<_> = paid.iter().flat_map(|p| [c(&ps[p.0].pool, "token0()", &[]), c(&ps[p.0].pool, "token1()", &[])]).collect();
    calls.extend(streams.iter().map(|((i, k), _)| c(&ps[*i].rewards, "incentive(uint256)", &[T::U(*k)])));
    let toks = mc(http, chain, &calls).await;
    let mut o = Owed { chain, ..Default::default() };
    let mut sum: Vec<(String, u128)> = Vec::new();
    let mut add = |t: Option<String>, x: u128| {
        let Some(t) = t.filter(|_| x > 0) else { return };
        match sum.iter_mut().find(|s| s.0 == t) {
            Some(s) => s.1 += x,
            None => sum.push((t, x)),
        }
    };
    for (j, p) in paid.iter().enumerate() {
        o.fees.push(ps[p.0].rewards.clone());
        add(addr(&toks[j * 2], 0), p.1);
        add(addr(&toks[j * 2 + 1], 0), p.2);
    }
    for (j, ((i, k), x)) in streams.iter().enumerate() {
        o.incentives.push((ps[*i].rewards.clone(), *k));
        add(addr(&toks[paid.len() * 2 + j], 0), *x);
    }
    o.tokens = sum;
    if chain != BASE {
        match message_cost(http, &o, id, to).await {
            Some((gas, value)) => (o.gas, o.value) = (gas, value),
            None => o.stuck = true,
        }
    }
    Some(o)
}

fn fee_claims(o: &Owed) -> T {
    T::Arr(o.fees.iter().map(|r| T::Tup(vec![ad(r), T::U(CHECKPOINTS)])).collect())
}
fn incentive_claims(o: &Owed) -> T {
    T::Arr(o.incentives.iter().map(|(r, k)| T::Tup(vec![ad(r), T::U(*k), T::U(CHECKPOINTS)])).collect())
}

/// What claiming on another chain needs: the gas, measured by running it there as the leaf orchestrator would (with room
/// for the message handling around it), and what Base's adapter charges to carry it. Too little gas would strand the
/// claim, so this errs high.
async fn message_cost(http: &reqwest::Client, o: &Owed, id: u128, to: &str) -> Option<(u128, u128)> {
    let data = calldata("claimRewards(uint256,address,(address,uint256)[],(address,uint256,uint256)[])", &[T::U(id), ad(to), fee_claims(o), incentive_claims(o)]);
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_estimateGas", "params": [{ "from": LEAF_ORCHESTRATOR, "to": LEAF_VOTER, "data": data }] });
    let v = crate::rpcpool::post(http, o.chain, &body, Duration::from_secs(12)).await.ok()?;
    let used = u128::from_str_radix(v["result"].as_str()?.trim_start_matches("0x"), 16).ok()?;
    let gas = used * 3 / 2 + 200_000;
    let adapter = addr(&mc(http, BASE, &[c(ROOT_ORCHESTRATOR, "adapters(uint256)", &[T::U(o.chain as u128)])]).await[0], 0)?;
    // The fee follows the gas there, not the message, so a blank message of a claim's size prices it.
    let quote = mc(http, BASE, &[c(&adapter, "quoteMessage(bytes,uint256,address)", &[T::Bytes(vec![0; 480]), T::U(gas), ad(to)])]).await;
    quote[0].is_some().then(|| (gas, n(&quote[0], 0)))
}

async fn owed(http: &reqwest::Client, data: &Value, id: u128, to: &str) -> Vec<Owed> {
    let mut v: Vec<Owed> = futures::future::join_all(CHAINS.iter().map(|(chain, name, reg)| owed_on(http, data, *chain, name, reg, id, to))).await.into_iter().flatten().collect();
    v.sort_by_key(|o| o.chain);
    v
}

struct Line {
    chain: i64,
    token: String,
    symbol: String,
    decimals: u32,
    raw: u128,
    usd: Option<f64>,
}

async fn lines(http: &reqwest::Client, owed: &[Owed]) -> Vec<Line> {
    let keys: Vec<(i64, String)> = owed.iter().flat_map(|o| o.tokens.iter().map(|t| (o.chain, t.0.clone()))).collect();
    let metas = futures::future::join_all(owed.iter().map(|o| async move { (o.chain, crate::positions::token_meta(http, o.chain, &o.tokens.iter().map(|t| t.0.clone()).collect::<Vec<_>>()).await) }));
    let (px, metas) = futures::join!(crate::portfolio::prices(http, &keys), metas);
    let mut out: Vec<Line> = owed
        .iter()
        .flat_map(|o| o.tokens.iter().map(move |t| (o.chain, t)))
        .map(|(chain, (token, raw))| {
            let (symbol, decimals) = metas.iter().find(|m| m.0 == chain).and_then(|m| m.1.get(token)).cloned().unwrap_or(("?".into(), 18));
            // Aero pays WETH rewards out as ETH on Base.
            let symbol = if chain == BASE && token == WETH { "ETH".into() } else { symbol };
            Line { chain, usd: px.get(&(chain, token.clone())).map(|p| p * *raw as f64 / 10f64.powi(decimals as i32)), token: token.clone(), symbol, decimals, raw: *raw }
        })
        .collect();
    out.sort_by(|a, b| b.usd.unwrap_or(-1.0).total_cmp(&a.usd.unwrap_or(-1.0)));
    out
}

fn rewards_json(owed: &[Owed], lines: &[Line], eth: f64) -> Value {
    json!({
        "usd": r2(lines.iter().filter_map(|l| l.usd).sum()),
        "tokens": lines.iter().map(|l| json!({ "chain": chain_name(l.chain), "chainId": l.chain, "token": l.token, "symbol": l.symbol, "amount": crate::positions::round_sig(l.raw as f64 / 10f64.powi(l.decimals as i32)), "usd": l.usd.map(r2) })).collect::<Vec<_>>(),
        "sellableUsd": r2(lines.iter().filter(|l| l.chain == BASE).filter_map(|l| l.usd).sum()),
        "messageCosts": owed.iter().filter(|o| o.chain != BASE).map(|o| json!({ "chain": chain_name(o.chain), "eth": if o.stuck { Value::Null } else { json!(whole(o.value)) }, "usd": if o.stuck { Value::Null } else { json!((whole(o.value) * eth * 10_000.0).round() / 10_000.0) } })).collect::<Vec<_>>(),
        "leftOut": owed.iter().filter(|o| o.stuck).map(|o| chain_name(o.chain)).collect::<Vec<_>>(),
    })
}

type Gauges<'a> = HashMap<(String, String), &'a Value>;

fn gauges_of(data: &Value) -> Gauges<'_> {
    data["gauges"].as_array().into_iter().flatten().filter_map(|g| Some(((g["chain"].as_str()?.to_string(), g["gauge"].as_str()?.to_lowercase()), g))).collect()
}

/// One sAERO position: its lock, where its votes are and what they earn.
fn row(h: &Held, gauges: &Gauges, now: i64) -> Value {
    let free = whole(h.idle + h.on_base);
    let (mut day, mut last) = ([0.0, 0.0], [0.0, 0.0]);
    let mut votes: Vec<Value> = h
        .places
        .iter()
        .map(|p| {
            let g = gauges.get(&(chain_name(p.chain).to_string(), p.gauge.clone()));
            let mine = whole(p.raw) * h.weight();
            let at = |pay: fn(&Value) -> f64| g.map(|g| earn(pay(g), (g["weight"].as_f64().unwrap_or(0.0) - mine).max(0.0), mine));
            let (earns, lasts) = (at(pays), at(lasting));
            last[0] += lasts.unwrap_or(0.0);
            day[0] += earns.unwrap_or(0.0);
            if p.chain == BASE {
                day[1] += earns.unwrap_or(0.0);
                last[1] += lasts.unwrap_or(0.0);
            }
            json!({
                "chain": chain_name(p.chain), "gauge": p.gauge, "pool": g.map(|g| g["pool"].clone()), "pair": g.map(|g| pair(g)), "kind": g.map(|g| g["kind"].clone()),
                "saero": r2(whole(p.raw)), "pct": if p.chain == BASE && free > 0.0 { json!((whole(p.raw) / free * 1000.0).round() / 10.0) } else { Value::Null }, "usdPerDay": earns.map(r2), "lastingUsdPerDay": lasts.map(r2), "movable": p.chain == BASE,
            })
        })
        .collect();
    votes.sort_by(|x, y| y["saero"].as_f64().unwrap_or(0.0).total_cmp(&x["saero"].as_f64().unwrap_or(0.0)));
    json!({
        "tokenId": h.id.to_string(), "aeroStaked": r2(whole(h.staked)), "power": r2(whole(h.power)), "permanent": h.permanent,
        "lockEnds": if h.permanent { Value::Null } else { json!(chrono::DateTime::from_timestamp(h.end, 0).map(|d| d.format("%Y-%m-%d").to_string())) },
        "expired": !h.permanent && h.end <= now, "idle": r2(whole(h.idle)), "onBase": r2(whole(h.on_base)),
        "canMoveInSeconds": (h.free_at - now).max(0), "operator": h.operator, "votes": votes,
        "usdPerDay": r2(day[0]), "usdPerDayOnBase": r2(day[1]), "lastingUsdPerDay": r2(last[0]), "lastingUsdPerDayOnBase": r2(last[1]),
    })
}

/// Every sAERO position of a wallet with what its votes earn and the coins it can claim, for `wallet_portfolio`.
/// None when the positions could not be read.
pub async fn in_wallet(http: &reqwest::Client, wallet: &str) -> Option<Vec<(Value, Value)>> {
    let wallet = wallet.to_lowercase();
    let (list, data) = futures::join!(held_lately(http, &wallet), scan(http));
    let (list, data) = (list.ok()?, data.ok()?);
    let (gauges, now) = (gauges_of(&data), chrono::Utc::now().timestamp());
    let (data, wallet) = (&data, &wallet);
    let claims = futures::future::join_all(list.iter().map(|h| async move {
        let o = owed(http, data, h.id, wallet).await;
        rewards_json(&o, &lines(http, &o).await, 0.0)
    }))
    .await;
    Some(list.iter().map(|h| row(h, &gauges, now)).zip(claims).collect())
}

/// `aero_positions`: the wallet's sAERO. Rewards and the comparison with the best split are for one position (`tokenId`,
/// default the first).
pub async fn positions(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let wallet = opt_str(a, "wallet")?.ok_or_else(|| bad("wallet is required"))?.to_lowercase();
    let balances = [AERO, AERO_BASE, OLD_LOCKS].map(|t| c(t, "balanceOf(address)", &[ad(&wallet)]));
    let (got, data, loose) = futures::join!(held(http, &wallet), scan(http), mc(http, BASE, &balances));
    let ((list, total), data) = (got?, data?);
    let mut r = json!({
        "wallet": wallet, "count": total as u64, "positions": [], "aeroInWallet": r2(whole(n(&loose[0], 0))),
        "oldAeroInWallet": r2(whole(n(&loose[1], 0))), "oldLocks": n(&loose[2], 0) as u64,
    });
    if list.is_empty() {
        r["note"] = json!(NONE);
        return Ok(r);
    }
    let h = pick(&list, token_id(a))?.clone();
    let now = chrono::Utc::now().timestamp();
    let gauges = gauges_of(&data);
    let rows: Vec<Value> = list.iter().map(|h| row(h, &gauges, now)).collect();
    r["positions"] = json!(rows);
    r["selected"] = json!(h.id.to_string());
    let budget = h.budget();
    let best = async {
        if budget < 1.0 {
            return Value::Null;
        }
        let q = Ask { chain: Some("base".into()), own: own(&h), ..Ask::new(budget) };
        ranked(http, &data, &q).await.map_or(Value::Null, |v| v["plan"].clone())
    };
    let claim = async {
        let o = owed(http, &data, h.id, &wallet).await;
        let key = [(BASE, WETH.to_string())];
        let (l, eth) = futures::join!(lines(http, &o), crate::portfolio::prices(http, &key));
        rewards_json(&o, &l, eth.values().next().copied().unwrap_or(0.0))
    };
    let (best, claim) = futures::join!(best, claim);
    r["best"] = best;
    r["rewards"] = claim;
    r["dataAsOf"] = data["checkedAt"].clone();
    r["notes"] = json!(["Votes on Base can be changed here with build_aero_allocate, once per wait (about two days). Votes on other chains stay where they are.", "usdPerDay uses the last 96 hours of fees plus incentives streaming now; lastingUsdPerDay the lower of that and the average of the last week. best is chosen by what lasts. Not financial advice."]);
    Ok(r)
}

/// The `claimRewards` step on Base for every chain with something to claim.
fn claim_step(id: u128, owed: &[Owed], to: &str) -> (String, u128) {
    let parts: Vec<T> = owed.iter().map(|o| T::Tup(vec![T::U(o.chain as u128), T::U(o.gas), T::U(o.value), ad(to), fee_claims(o), incentive_claims(o)])).collect();
    let data = calldata("claimRewards(uint256,(uint256,uint256,uint256,address,(address,uint256)[],(address,uint256,uint256)[])[],address)", &[T::U(id), T::Arr(parts), ad(to)]);
    (data, owed.iter().map(|o| o.value).sum())
}

#[derive(Clone)]
struct Step {
    to: String,
    data: String,
    value: u128,
    label: String,
    /// The reward this step sells or approves.
    sells: Option<String>,
}

/// The approval and swap for one reward, or None when it has no route or is dust.
async fn sale(http: &reqwest::Client, l: &Line, wallet: &str, out: &str, out_dec: u32) -> Option<Vec<Step>> {
    let as_eth = l.token == WETH;
    if l.usd.is_some_and(|u| u < MIN_SELL_USD) {
        return None;
    }
    let q = crate::swap::kyber_quote(http, BASE, if as_eth { "ETH" } else { &l.token }, out, &l.raw.to_string(), out_dec, l.decimals, Some(crate::swap::BTB_SWAP_FEE_BPS)).await.ok()?;
    if l.usd.is_none() && q.amount_out_usd < MIN_SELL_USD {
        return None;
    }
    let slug = crate::swap::kyber_slug(BASE)?;
    let b = crate::swap::kyber_fetch(http, &format!("{slug}/api/v1/route/build"), "", Some(&json!({ "routeSummary": q.route_summary, "sender": wallet, "recipient": wallet, "slippageTolerance": SELL_SLIPPAGE_BPS }))).await.ok()?;
    let d = &b["data"];
    let router = d["routerAddress"].as_str().unwrap_or(&q.router).to_string();
    let data = d["data"].as_str()?.to_string();
    let amount = crate::positions::round_sig(l.raw as f64 / 10f64.powi(l.decimals as i32));
    let sells = Some(l.token.clone());
    let mut v = Vec::new();
    if !as_eth {
        v.push(Step { to: l.token.clone(), data: calldata("approve(address,uint256)", &[ad(&router), T::U(l.raw)]), value: 0, label: format!("Approve exactly {amount} {} for the KyberSwap router", l.symbol), sells: sells.clone() });
    }
    v.push(Step { to: router, data, value: if as_eth { l.raw } else { 0 }, label: format!("Sell {amount} {}", l.symbol), sells });
    Some(v)
}

/// `build_aero_claim`: everything one position has earned, on every chain, in one transaction on Base; with `sellTo`,
/// the Base rewards are then sold into one token.
pub async fn build_claim(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let wallet = opt_str(a, "wallet")?.ok_or_else(|| bad("wallet is required (the owner of the sAERO position)"))?.to_lowercase();
    let target = match opt_str(a, "sellTo")?.map(|t| t.to_uppercase()).as_deref() {
        None | Some("") => None,
        Some("USDC") => Some(("USDC", USDC, 6)),
        Some("ETH") => Some(("ETH", "ETH", 18)),
        Some("AERO") => Some(("AERO", AERO, 18)),
        Some(_) => return Err(bad("sellTo must be USDC, ETH or AERO")),
    };
    let (got, data) = futures::join!(held(http, &wallet), scan(http));
    let ((list, _), data) = (got?, data?);
    let id = pick(&list, token_id(a))?.id;
    let all = owed(http, &data, id, &wallet).await;
    let (can, stuck): (Vec<Owed>, Vec<Owed>) = all.into_iter().partition(|o| !o.stuck);
    if can.is_empty() {
        return Err(ToolError(if stuck.is_empty() { format!("sAERO #{id} has nothing to claim right now.") } else { "The rewards are on another chain that did not answer. Try again in a few minutes.".into() }));
    }
    let ls = lines(http, &can).await;
    let (claim, value) = claim_step(id, &can, &wallet);
    let mut steps = vec![Step { to: ROOT_VOTER.into(), data: claim, value, label: format!("Claim sAERO #{id} rewards"), sells: None }];
    let mut kept: Vec<String> = Vec::new();
    if let Some((_, out, dec)) = target {
        // What is already paid in the target needs no sale.
        let sell: Vec<&Line> = ls.iter().filter(|l| l.chain == BASE && l.token != out && !(l.token == WETH && out == "ETH")).collect();
        for (l, s) in sell.iter().zip(futures::future::join_all(sell.iter().map(|l| sale(http, l, &wallet, out, dec))).await) {
            match s {
                Some(s) => steps.extend(s),
                None => kept.push(l.symbol.clone()),
            }
        }
    }
    // A sale that would fail is left out (its token kept), so it cannot undo the claim in a one-confirmation batch.
    let sims = loop {
        let plan: Vec<crate::sim::Step> = steps.iter().map(|s| crate::sim::Step { to: &s.to, data: &s.data, value: s.value }).collect();
        let sims = crate::sim::steps(http, BASE, &wallet, &plan).await;
        match sims.iter().position(|s| s["status"] == "reverted").filter(|i| *i > 0) {
            Some(i) => {
                let t = steps[i].sells.clone();
                kept.extend(ls.iter().find(|l| Some(&l.token) == t.as_ref()).map(|l| l.symbol.clone()));
                steps.retain(|s| s.sells != t);
            }
            None => break sims,
        }
    };
    let sold: Vec<&str> = ls.iter().filter(|l| l.chain == BASE && steps.iter().any(|s| s.sells.as_ref() == Some(&l.token))).map(|l| l.symbol.as_str()).collect();
    let mut warnings = Vec::new();
    let far: Vec<&str> = can.iter().filter(|o| o.chain != BASE).map(|o| chain_name(o.chain)).collect();
    if !far.is_empty() {
        warnings.push(format!("Rewards on {} arrive there a few minutes after the claim. Sending the message costs {:.6} ETH.", far.join(", "), whole(value)));
    }
    if !stuck.is_empty() {
        warnings.push(format!("Left out for now, the chain did not answer: {}.", stuck.iter().map(|o| chain_name(o.chain)).collect::<Vec<_>>().join(", ")));
    }
    if !kept.is_empty() {
        warnings.push(format!("Kept as they are (too small, or no safe sale): {}.", kept.join(", ")));
    }
    let title = match target {
        Some((s, ..)) if !sold.is_empty() => format!("Claim sAERO #{id} rewards as {s}"),
        _ => format!("Claim sAERO #{id} rewards"),
    };
    let txs: Vec<Value> = steps
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mut t = json!({ "step": i + 1, "label": s.label, "chainId": BASE, "from": wallet, "to": s.to, "data": s.data, "value": format!("0x{:x}", s.value) });
            if let Some(g) = sims.get(i).and_then(|v| v["gasUsed"].as_u64()) {
                t["gas"] = json!(format!("0x{:x}", g * 13 / 10 + 21_000));
            }
            t
        })
        .collect();
    let r = json!({
        "chainId": BASE, "wallet": wallet, "tokenId": id.to_string(), "rewards": rewards_json(&can, &ls, 0.0)["tokens"], "usd": r2(ls.iter().filter_map(|l| l.usd).sum()),
        "sold": sold, "kept": kept, "warnings": warnings, "simulation": crate::sim::summary(&sims), "transactions": txs, "noXp": true,
        "notes": ["Rewards go to the wallet that owns the position. Selling uses KyberSwap with BTB's normal 1% swap fee; claiming has no BTB fee.", "Nothing was signed or sent. Not financial advice."],
    });
    let per: Vec<Option<Value>> = sims.iter().map(|x| Some(x.clone())).collect();
    Ok(crate::signlink::with_sign_link(r, &title, &wallet, &per, None))
}

pub fn definitions(read: &Value, write: &Value) -> Vec<Value> {
    let wallet = json!({ "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$", "description": "Owner of the sAERO position." });
    let id = json!({ "type": "string", "description": "Which sAERO position (its number). Default the first." });
    vec![
        json!({ "name": "aero_positions", "title": "A wallet's sAERO: votes and rewards",
            "description": "A wallet's staked AERO (sAERO), read live: each position's power and lock, which pools its votes are on and on which chain, what they earn per day, when the votes can be moved again, the best split to compare with, and the rewards waiting to be claimed with their USD value. Read-only.",
            "inputSchema": { "type": "object", "properties": { "wallet": wallet, "tokenId": id }, "required": ["wallet"] }, "annotations": read.clone() }),
        json!({ "name": "build_aero_claim", "title": "Claim sAERO rewards (unsigned)",
            "description": "Claims everything one sAERO position has earned (trading fees and incentives) on every chain Aero runs on, in one transaction on Base. With sellTo, the rewards paid on Base are also sold into USDC, ETH or AERO. Dry run first; returns a sign link, nothing is signed or sent.",
            "inputSchema": { "type": "object", "properties": { "wallet": wallet, "tokenId": id, "sellTo": { "type": "string", "enum": ["USDC", "ETH", "AERO"], "description": "Sell the Base rewards into this token. Leave out to keep them as paid." } }, "required": ["wallet"] }, "annotations": write.clone() }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_whole() {
        for a in [LEAF_VOTER, ROOT_VOTER, ESCROW, ROOT_ORCHESTRATOR, LEAF_ORCHESTRATOR, WETH, USDC, AERO, AERO_BASE, OLD_LOCKS].into_iter().chain(CHAINS.iter().map(|c| c.2)) {
            assert!(a.len() == 42 && a[2..].chars().all(|c| c.is_ascii_hexdigit()), "{a}");
        }
    }

    #[test]
    fn claims_every_chain_and_pays_each_message() {
        let base = Owed { chain: 8453, fees: vec![WETH.into()], ..Default::default() };
        let op = Owed { chain: 10, incentives: vec![(USDC.into(), 3)], gas: 500_000, value: 7, ..Default::default() };
        let (d, v) = claim_step(40, &[op, base], AERO);
        assert_eq!(v, 7);
        assert!(d.starts_with(&format!("0x{}", sel("claimRewards(uint256,(uint256,uint256,uint256,address,(address,uint256)[],(address,uint256,uint256)[])[],address)"))));
        assert!(d[10..74].ends_with("28") && d.contains(&WETH[2..]) && d.contains(&USDC[2..]));
    }

    #[test]
    fn picks_the_position_asked_for() {
        let l = vec![Held { id: 4, ..Default::default() }, Held { id: 9, ..Default::default() }];
        assert_eq!(pick(&l, None).ok().map(|h| h.id), Some(4));
        assert_eq!(pick(&l, Some(9)).ok().map(|h| h.id), Some(9));
        assert!(pick(&l, Some(5)).unwrap_err().0.contains("#4, #9"));
        assert!(pick(&[], None).is_err());
    }
}
