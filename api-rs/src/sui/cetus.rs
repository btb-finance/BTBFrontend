//! Cetus concentrated pools on Sui: the busiest pools for the pool list, a wallet's positions with what they earned, and
//! opening, reducing, closing and collecting one. The calls go to Cetus's own pool contract, whose newest package is
//! looked up from its first one (`crate::sui::package`). Every number of a transaction comes from the chain; only the
//! pool list's volume and rates come from Cetus's own API.

use crate::pools::num;
use crate::sui::bcs::{addr, hex, Arg, Ptb, Type};
use crate::sui::lend::{raw, text, whole};
use crate::sui::{coin_type, coins, finish, from_balance, into_balance, no_coin, object, objects, owned, package, prices, purse, view, Coin, Obj, Purse, Sim, CHAIN, CHAIN_ID, SUI, SUI_KEEP};
use crate::tools::{bad, opt_str, ToolError};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const PROJECT: &str = "cetus-clmm";
pub const DEX: &str = "Cetus";
/// The first package of the pool contract: every pool and position carries it in its type, whatever the version now.
const FIRST: &str = "0x1eabed72c53feb3805120a081dc15963c204dc8d091542592abaf7a35689b2fb";
const CONFIG: &str = "0xdaa46292632c3c4d8f31f23ea0f9b36a28ff3677e9684980e4438403a67a3d8f";
const REWARDS: &str = "0xce7bceef26d3ad1f6d9b6f13a953f053e6ed3ca77907516481ce99ae8e588f2b";
const API: &str = "https://api-sui.cetus.zone/v3/sui/clmm/stats_pools";
/// The ends of the price range a pool of the contract allows.
const MAX_TICK: i32 = 443_636;
/// Positions read of one wallet at most.
const MOST: usize = 200;

// ---- numbers ----

fn sqrt_at(tick: i32) -> f64 {
    1.0001f64.powf(tick as f64 / 2.0)
}
/// Both coins (smallest units) of a liquidity at a price, inside a range of square roots.
fn amounts(l: f64, p: f64, a: f64, b: f64) -> (f64, f64) {
    let p = p.clamp(a, b);
    (l * (1.0 / p - 1.0 / b), l * (p - a))
}
/// The liquidity an amount of one side makes, or None when the range takes nothing of that side.
fn liquidity_for(side: usize, amount: f64, p: f64, a: f64, b: f64) -> Option<f64> {
    let p = p.clamp(a, b);
    let per = if side == 0 { 1.0 / p - 1.0 / b } else { p - a };
    (per > 0.0).then(|| amount / per)
}
fn usable(t: i32, spacing: i32) -> i32 {
    let m = MAX_TICK / spacing * spacing;
    ((t as f64 / spacing as f64).round() as i32 * spacing).clamp(-m, m)
}
/// A tick as the contract keeps it: 32 bits, negative ones from the top.
fn bits(v: &Value) -> Option<i32> {
    Some(u32::try_from(int(&v["bits"])?).ok()? as i32)
}
fn int(v: &Value) -> Option<u128> {
    v.as_u64().map(u128::from).or_else(|| v.as_str()?.parse().ok())
}
fn sig(x: f64) -> Value {
    if !x.is_finite() || x == 0.0 {
        return json!(0);
    }
    let k = 10f64.powi(5 - x.abs().log10().floor() as i32);
    if k.is_finite() && k > 0.0 { num((x * k).round() / k) } else { num(x) }
}
fn cents(x: f64) -> Value {
    num((x * 100.0).round() / 100.0)
}

// ---- pools ----

#[derive(Clone, Debug)]
pub struct Pool {
    pub id: String,
    pub obj: Obj,
    pub coins: [String; 2],
    pub sqrt: u128,
    pub tick: i32,
    pub spacing: i32,
    pub fee_ppm: f64,
    pub paused: bool,
    pub rewards: Vec<String>,
    /// The pool's own table of positions.
    table: String,
}
impl Pool {
    fn root(&self) -> f64 {
        self.sqrt as f64 / 2f64.powi(64)
    }
}

/// A pool from its object. The type says it is one of Cetus's own contract: anything else is refused.
fn pool_of(o: &Obj) -> Option<Pool> {
    let Type::Struct { .. } = Type::parse(&o.kind)? else { return None };
    let inner = o.kind.strip_prefix(&format!("{FIRST}::pool::Pool<"))?.strip_suffix('>')?;
    let [a, b] = split_types(inner)?;
    let j = &o.json;
    let spacing = i32::try_from(int(&j["tick_spacing"])?).ok().filter(|s| (1..=10_000).contains(s))?;
    Some(Pool {
        id: o.id.clone(),
        obj: o.clone(),
        coins: [coin_type(a)?, coin_type(b)?],
        sqrt: int(&j["current_sqrt_price"]).filter(|x| *x > 0)?,
        tick: bits(&j["current_tick_index"])?,
        spacing,
        fee_ppm: int(&j["fee_rate"])? as f64,
        // An unknown state counts as paused.
        paused: j["is_pause"].as_bool().unwrap_or(true),
        rewards: j["rewarder_manager"]["rewarders"].as_array()?.iter().map(|r| type_name(&r["reward_coin"])).collect::<Option<_>>()?,
        table: j["position_manager"]["positions"]["id"].as_str()?.into(),
    })
}

/// "A,B" of a type with two parameters, where A or B may have commas of their own.
fn split_types(s: &str) -> Option<[&str; 2]> {
    let mut deep = 0;
    for (i, c) in s.char_indices() {
        match c {
            '<' => deep += 1,
            '>' => deep -= 1,
            ',' if deep == 0 => return Some([s[..i].trim(), s[i + 1..].trim()]),
            _ => {}
        }
    }
    None
}

/// A type name as contracts write it: 64 digits without 0x.
fn type_name(v: &Value) -> Option<String> {
    let s = v.as_str().or_else(|| v["name"].as_str())?;
    coin_type(&if s.starts_with("0x") { s.to_string() } else { format!("0x{s}") })
}

pub async fn read_pool(http: &reqwest::Client, id: &str) -> Result<Pool, String> {
    let id = crate::sui::address(id).ok_or("not a Sui pool id: 0x and 64 letters or digits")?;
    pool_of(&object(http, &id).await?).ok_or_else(|| "This is not a Cetus concentrated pool. BTB builds on Sui only for those.".into())
}

/// The share of each fee the project keeps, from its settings on chain (kept for an hour).
async fn cut(http: &reqwest::Client) -> Option<f64> {
    static KEPT: Mutex<Option<(Instant, f64)>> = Mutex::new(None);
    if let Some((at, c)) = *KEPT.lock().unwrap() && at.elapsed() < Duration::from_hours(1) {
        return Some(c);
    }
    let c = int(&object(http, CONFIG).await.ok()?.json["protocol_fee_rate"])? as f64 / 10_000.0;
    let c = Some(c).filter(|c| (0.0..=1.0).contains(c))?;
    *KEPT.lock().unwrap() = Some((Instant::now(), c));
    Some(c)
}

/// One row of the pool list. Fees and rates are what the liquidity providers get: the project's cut is taken off.
fn row(p: &Value, cut: f64, min_tvl: f64, min_turnover: f64) -> Option<Value> {
    let n = |v: &Value| v.as_f64().or_else(|| v.as_str()?.parse().ok()).filter(|x: &f64| x.is_finite() && *x >= 0.0);
    let id = crate::sui::address(p["pool"].as_str()?)?;
    let side = |k: &str| {
        let c = &p[k];
        // Anyone can make a coin called USDC: a pool is listed only when Cetus knows both.
        (c["isVerified"] == true).then_some(())?;
        Some((coin_type(c["coinType"].as_str()?)?, crate::sui::tidy(c["symbol"].as_str()?, 24)))
    };
    let ((a, sa), (b, sb)) = (side("coinA")?, side("coinB")?);
    if sa.is_empty() || sb.is_empty() {
        return None;
    }
    let day = p["stats"].as_array()?.iter().find(|s| s["dateType"] == "24H")?;
    let (tvl, volume, fees, tier) = (n(&p["tvl"])?, n(&day["vol"])?, n(&day["fee"])?, n(&p["feeRate"])?);
    if tvl < min_tvl || volume / tvl < min_turnover || tier <= 0.0 {
        return None;
    }
    let fees = fees * (1.0 - cut);
    let base = fees * 365.0 / tvl * 100.0;
    let reward: f64 = p["miningRewarders"].as_array().into_iter().flatten().filter(|r| r["display"] == true).filter_map(|r| n(&r["apr"])).sum::<f64>() * 100.0;
    let stable = crate::poolsync::stable_pair(&sa, &sb);
    Some(json!({
        "id": id, "project": PROJECT, "dex": DEX, "chain": CHAIN, "pair": format!("{sa}-{sb}"), "feeTier": tier,
        "tvlUsd": tvl, "apy": base + reward, "apyBase": base, "apyReward": reward, "volume24hUsd": volume, "fees24hUsd": fees, "lpCutPct": (cut * 1000.0).round() / 10.0,
        "liquidityModel": "CLMM", "stablecoin": stable, "ilRisk": if stable { "no" } else { "yes" }, "underlyingTokens": [a, b],
        "tokenLogos": [crate::sui::logo(&a), crate::sui::logo(&b)], "source": PROJECT,
    }))
}

/// The busiest pools, from Cetus's own API. Empty when it, or the project's cut of the fees, could not be read.
pub async fn pools(http: &reqwest::Client, notes: &mut Map<String, Value>, min_tvl: f64, min_turnover: f64) -> Vec<Value> {
    let ask = json!({ "filter": "all", "sortBy": "vol", "sortOrder": "desc", "limit": 100, "offset": 0, "coinTypeA": "", "coinTypeB": "", "pools": [] });
    let read = async { http.post(API).timeout(Duration::from_secs(20)).json(&ask).send().await.ok()?.error_for_status().ok()?.json::<Value>().await.ok() };
    let (v, cut) = futures::join!(read, cut(http));
    let (Some(list), Some(cut)) = (v.as_ref().and_then(|v| v["data"]["list"].as_array()), cut) else {
        notes.insert("sui cetus".into(), json!("failed"));
        return vec![];
    };
    let rows: Vec<Value> = list.iter().filter_map(|p| row(p, cut, min_tvl, min_turnover)).collect();
    remember(list);
    notes.insert("sui cetus".into(), json!(rows.len()));
    rows
}

/// Coins Cetus knows, by type: (symbol, picture). From the last pool list, so 200 at most.
static LISTED: Mutex<Option<HashMap<String, (String, String)>>> = Mutex::new(None);
fn remember(list: &[Value]) {
    let mut m = HashMap::new();
    for c in list.iter().flat_map(|p| [&p["coinA"], &p["coinB"]]).filter(|c| c["isVerified"] == true) {
        if let (Some(t), Some(s)) = (c["coinType"].as_str().and_then(coin_type), c["symbol"].as_str()) {
            m.insert(t, (crate::sui::tidy(s, 24), c["logoURL"].as_str().filter(|u| u.starts_with("https://")).unwrap_or("").to_string()));
        }
    }
    if !m.is_empty() {
        *LISTED.lock().unwrap() = Some(m);
    }
}
pub fn listed() -> HashMap<String, (String, String)> {
    LISTED.lock().unwrap().clone().unwrap_or_default()
}

/// `pool_price` for a Cetus pool.
pub async fn pool_price(http: &reqwest::Client, id: &str) -> Result<Value, String> {
    let p = read_pool(http, id).await?;
    let c = both(http, &p).await?;
    let price = price(&p, &c);
    Ok(json!({
        "chain": CHAIN, "chainId": CHAIN_ID, "pool": p.id, "dex": DEX, "pair": format!("{}-{}", c[0].symbol, c[1].symbol),
        "token0": { "address": c[0].kind, "symbol": c[0].symbol, "decimals": c[0].decimals }, "token1": { "address": c[1].kind, "symbol": c[1].symbol, "decimals": c[1].decimals },
        "price1Per0": price, "price0Per1": if price > 0.0 { 1.0 / price } else { 0.0 }, "tick": p.tick, "tickSpacing": p.spacing, "feePct": p.fee_ppm / 10_000.0,
        "source": "Read from the pool on Sui just now.",
    }))
}

async fn both(http: &reqwest::Client, p: &Pool) -> Result<[Coin; 2], String> {
    let m = coins(http, &p.coins).await;
    let get = |i: usize| m.get(&p.coins[i]).cloned().ok_or_else(|| format!("The coin {} could not be read.", p.coins[i]));
    Ok([get(0)?, get(1)?])
}
/// Whole coins of the second for one of the first.
fn price(p: &Pool, c: &[Coin; 2]) -> f64 {
    p.root().powi(2) * 10f64.powi(c[0].decimals as i32 - c[1].decimals as i32)
}

// ---- positions ----

#[derive(Clone, Debug)]
struct Pos {
    obj: Obj,
    pool: String,
    lower: i32,
    upper: i32,
    /// What the position itself says until `record` has read the pool's own number.
    liquidity: u128,
    recorded: bool,
    /// The pool has less on record than the position says. Cetus lets its owner take everything out, but not close it.
    cut: bool,
}
fn position_of(o: &Obj) -> Option<Pos> {
    if o.kind != format!("{FIRST}::position::Position") {
        return None;
    }
    let j = &o.json;
    Some(Pos { pool: crate::sui::address(j["pool"].as_str()?)?, lower: bits(&j["tick_lower_index"])?, upper: bits(&j["tick_upper_index"])?, liquidity: int(&j["liquidity"])?, recorded: false, cut: false, obj: o.clone() })
}

/// Where a pool keeps its record of a position.
fn record_id(pos: &str, p: &Pool) -> Option<String> {
    Some(hex(&crate::sui::bcs::field_id(&addr(&p.table)?, &addr(pos)?, &Type::parse("0x2::object::ID")?)))
}
/// The liquidity the pool has on record. In 2025 Cetus cut part of the positions of some pools: the position still shows
/// the old number, but only the pool's one can be taken out.
fn recorded(o: &Obj, pos: &str) -> Option<u128> {
    let v = &o.json["value"]["value"];
    (v["position_id"].as_str().and_then(crate::sui::address).as_deref() == Some(pos)).then(|| int(&v["liquidity"]))?
}
async fn record(http: &reqwest::Client, list: &mut [Pos], pools: &HashMap<String, Pool>) -> Result<(), String> {
    let ids: Vec<Option<String>> = list.iter().map(|x| record_id(&x.obj.id, pools.get(&x.pool)?)).collect();
    let got = objects(http, &ids.iter().flatten().cloned().collect::<Vec<_>>()).await?;
    for (x, id) in list.iter_mut().zip(ids) {
        if let Some(n) = id.and_then(|i| got.get(&i)).and_then(|o| recorded(o, &x.obj.id)) {
            (x.liquidity, x.recorded, x.cut) = (n, true, n != x.liquidity);
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Earned {
    fees: [u64; 2],
    /// One for each reward coin of the pool, in its order.
    rewards: Vec<u64>,
}

struct Contract {
    now: [u8; 32],
    config: Obj,
    vault: Obj,
}
async fn contract(http: &reqwest::Client) -> Result<Contract, String> {
    let ids = [CONFIG.to_string(), REWARDS.to_string()];
    let (now, objs) = futures::join!(package(http, FIRST), objects(http, &ids));
    let mut o = objs?;
    let mut get = |id: &str| o.remove(id).ok_or("Cetus's settings could not be read from Sui.");
    Ok(Contract { now: now?, config: get(CONFIG)?, vault: get(REWARDS)? })
}
fn types(p: &Pool) -> Result<Vec<Type>, String> {
    p.coins.iter().map(|c| Type::parse(c).ok_or_else(|| "a wrong coin type".to_string())).collect()
}

fn u64s(b: &[u8]) -> Option<u64> {
    Some(u64::from_le_bytes(b.try_into().ok()?))
}
/// A list of u64 as contracts give it back.
fn u64_list(b: &[u8]) -> Option<Vec<u64>> {
    let (n, rest) = b.split_first()?;
    // Pools have at most three rewards: a length of more than one byte is not one.
    if *n >= 128 || rest.len() != *n as usize * 8 {
        return None;
    }
    rest.chunks(8).map(u64s).collect()
}

/// What each position earned and has not collected, asked from the contract. None for one it did not answer for.
async fn earned(http: &reqwest::Client, c: &Contract, list: &[(&Pos, &Pool)]) -> Vec<Option<Earned>> {
    let read = |o: &[Vec<Vec<u8>>]| Some(Earned { fees: [u64s(o.first()?.first()?)?, u64s(o.first()?.get(1)?)?], rewards: u64_list(o.get(1)?.first()?)? });
    let mut out = Vec::new();
    for part in list.chunks(40) {
        let all = match question(c, part) { Ok(t) => view(http, &t).await.ok(), Err(_) => None };
        match all {
            Some(o) => out.extend((0..part.len()).map(|i| o.get(i * 2..i * 2 + 2).and_then(read))),
            // One bad position (a paused pool) fails the whole question: ask for each alone.
            None => {
                let each: Vec<Option<Ptb>> = part.iter().map(|x| question(c, std::slice::from_ref(x)).ok()).collect();
                out.extend(futures::future::join_all(each.into_iter().map(|t| async move { view(http, &t?).await.ok() })).await.into_iter().map(|o| o.and_then(|o| read(&o))));
            }
        }
    }
    out
}

fn question(c: &Contract, part: &[(&Pos, &Pool)]) -> Result<Ptb, String> {
    let mut t = Ptb::default();
    for (pos, pool) in part {
        let cfg = c.config.input(&mut t, false)?;
        let pl = pool.obj.input(&mut t, true)?;
        let id = t.address(&addr(&pos.obj.id).ok_or("a wrong id")?);
        let clock = clock(&mut t);
        t.call(&c.now, "pool", "calculate_and_update_fee", types(pool)?, vec![cfg, pl, id]);
        t.call(&c.now, "pool", "calculate_and_update_rewards", types(pool)?, vec![cfg, pl, id, clock]);
    }
    Ok(t)
}

fn clock(t: &mut Ptb) -> Arg {
    let mut id = [0u8; 32];
    id[31] = 6;
    t.shared(id, 1, false)
}

/// The position as wallet_positions shows it on every chain.
fn shown(pos: &Pos, p: &Pool, e: Option<&Earned>, wallet: &str, c: &HashMap<String, Coin>, px: &HashMap<String, f64>) -> Option<Value> {
    let (c0, c1) = (c.get(&p.coins[0])?, c.get(&p.coins[1])?);
    let (a0, a1) = amounts(pos.liquidity as f64, p.root(), sqrt_at(pos.lower), sqrt_at(pos.upper));
    let held = [a0 / 10f64.powi(c0.decimals as i32), a1 / 10f64.powi(c1.decimals as i32)];
    let fees = e.map(|e| [whole(e.fees[0], c0.decimals), whole(e.fees[1], c1.decimals)]);
    let usd = |x: [f64; 2]| Some(x[0] * px.get(&c0.kind)? + x[1] * px.get(&c1.kind)?);
    let k = 10f64.powi(c0.decimals as i32 - c1.decimals as i32);
    let full = pos.lower <= usable(-MAX_TICK, p.spacing) && pos.upper >= usable(MAX_TICK, p.spacing);
    let mut am = Map::new();
    am.insert(c0.symbol.clone(), sig(held[0]));
    am.insert(c1.symbol.clone(), sig(held[1]));
    let mut fe = Map::new();
    if let Some(f) = fees {
        fe.insert(c0.symbol.clone(), sig(f[0]));
        fe.insert(c1.symbol.clone(), sig(f[1]));
    }
    let rewards: Vec<Value> = e.map(|e| p.rewards.iter().zip(&e.rewards).filter(|(_, v)| **v > 0).filter_map(|(t, v)| {
        let c = c.get(t)?;
        let n = whole(*v, c.decimals);
        Some(json!({ "token": t, "symbol": c.symbol, "amount": sig(n), "usd": px.get(t).map(|x| cents(x * n)) }))
    }).collect()).unwrap_or_default();
    let mut r = json!({
        "chain": CHAIN, "chainId": CHAIN_ID, "dex": DEX, "pair": format!("{}-{}", c0.symbol, c1.symbol), "pool": format!("sui:{}", p.id), "token0": c0.kind, "token1": c1.kind,
        "feePct": p.fee_ppm / 10_000.0, "tokenId": pos.obj.id, "positionManager": FIRST, "heldBy": "wallet", "owner": wallet,
        "inRange": pos.liquidity > 0 && p.tick >= pos.lower && p.tick < pos.upper,
        "price": crate::positions::price_json(p.root().powi(2) * k, (!full).then(|| (sqrt_at(pos.lower).powi(2) * k, sqrt_at(pos.upper).powi(2) * k)), None, format!("{} per {}", c1.symbol, c0.symbol)),
        "amounts": am, "uncollectedFees": if fees.is_some() { json!(fe) } else { Value::Null },
        "valueUsd": usd(held).map(cents), "uncollectedFeesUsd": fees.and_then(usd).map(cents), "poolRewards": rewards,
        "closed": pos.liquidity == 0,
    });
    if !pos.recorded {
        r["amounts"] = Value::Null;
        r["valueUsd"] = Value::Null;
        r["note"] = json!("How much is in this position could not be read now.");
    } else if fees.is_none() {
        r["note"] = json!("The fees not collected yet could not be read now.");
    }
    Some(r)
}

/// Every Cetus position in a wallet. Positions put into a Cetus farm or vault are not in the wallet and not read.
pub async fn positions(http: &reqwest::Client, wallet: &str) -> Result<Vec<Value>, String> {
    let own = owned(http, wallet, &format!("{FIRST}::position::Position"), MOST).await?;
    let mut list: Vec<Pos> = own.iter().filter_map(position_of).collect();
    if list.is_empty() {
        return Ok(vec![]);
    }
    let ids: Vec<String> = list.iter().map(|p| p.pool.clone()).collect();
    let (objs, c) = futures::join!(objects(http, &ids), contract(http));
    let pools: HashMap<String, Pool> = objs?.values().filter_map(pool_of).map(|p| (p.id.clone(), p)).collect();
    record(http, &mut list, &pools).await?;
    let on: Vec<(&Pos, &Pool)> = list.iter().filter_map(|p| Some((p, pools.get(&p.pool)?))).collect();
    let mut kinds: Vec<String> = pools.values().flat_map(|p| p.coins.iter().chain(&p.rewards).cloned()).collect();
    kinds.sort();
    kinds.dedup();
    let (e, meta, px) = futures::join!(async { match &c { Ok(c) => earned(http, c, &on).await, Err(_) => vec![None; on.len()] } }, coins(http, &kinds), prices(http, &kinds));
    let mut rows: Vec<Value> = on.iter().zip(&e).filter_map(|((pos, p), e)| shown(pos, p, e.as_ref(), wallet, &meta, &px)).collect();
    // An empty one stays only while something can be collected from it.
    rows.retain(|r| r["closed"] == false || r["uncollectedFeesUsd"].as_f64().unwrap_or(0.0) > 0.0);
    rows.sort_by(|x, y| y["valueUsd"].as_f64().unwrap_or(-1.0).total_cmp(&x["valueUsd"].as_f64().unwrap_or(-1.0)));
    Ok(rows)
}

/// `wallet_positions` for a Sui wallet.
pub async fn positions_tool(http: &reqwest::Client, wallet: &str) -> Result<Value, String> {
    let rows = positions(http, wallet).await?;
    let sum = |k: &str| cents(rows.iter().filter_map(|r| r[k].as_f64()).sum());
    Ok(json!({
        "address": wallet, "chain": CHAIN,
        "totals": { "positions": rows.len(), "inRange": rows.iter().filter(|r| r["inRange"] == true).count(), "valueUsd": sum("valueUsd"), "uncollectedFeesUsd": sum("uncollectedFeesUsd"), "unpriced": rows.iter().filter(|r| r["valueUsd"].is_null()).count() },
        "positions": rows,
        "sources": ["Read from Cetus's contracts on Sui: the positions in the wallet, with their fees and rewards. Positions put into a Cetus farm or vault, and other exchanges on Sui, are not read yet."],
    }))
}

struct Found {
    pos: Pos,
    pool: Pool,
    coins: [Coin; 2],
    c: Contract,
    earned: Option<Earned>,
}
async fn find(http: &reqwest::Client, a: &Map<String, Value>) -> Result<(String, Found), ToolError> {
    let wallet = crate::sui::lend::wallet_arg(a)?;
    let id = opt_str(a, "tokenId")?.and_then(|x| crate::sui::address(&x)).ok_or_else(|| bad("tokenId is required: on Sui it is the position's id from wallet_positions (0x and 64 letters or digits)"))?;
    let (o, c) = futures::join!(object(http, &id), contract(http));
    let (o, c) = (o.map_err(ToolError)?, c.map_err(ToolError)?);
    let mut pos = position_of(&o).ok_or_else(|| ToolError("This is not a Cetus position.".into()))?;
    if o.owner != crate::sui::Owner::Wallet(wallet.clone()) {
        return Err(ToolError("This position is not in this wallet. One that was put into a Cetus farm or vault has to be taken out on Cetus's own site first.".into()));
    }
    let pool = read_pool(http, &pos.pool).await.map_err(ToolError)?;
    let of = HashMap::from([(pool.id.clone(), pool.clone())]);
    record(http, std::slice::from_mut(&mut pos), &of).await.map_err(ToolError)?;
    if !pos.recorded {
        return Err(ToolError("What Cetus has on record for this position could not be read now. Try again in a moment.".into()));
    }
    let coins = both(http, &pool).await.map_err(ToolError)?;
    let earned = earned(http, &c, &[(&pos, &pool)]).await.pop().flatten();
    Ok((wallet, Found { pos, pool, coins, c, earned }))
}

/// `position_details` for a Cetus position.
pub async fn details(http: &reqwest::Client, a: &Map<String, Value>) -> Result<Value, ToolError> {
    let (wallet, f) = find(http, a).await?;
    let kinds: Vec<String> = f.pool.coins.iter().chain(&f.pool.rewards).cloned().collect();
    let (meta, px) = futures::join!(coins(http, &kinds), prices(http, &kinds));
    let mut r = shown(&f.pos, &f.pool, f.earned.as_ref(), &wallet, &meta, &px).ok_or_else(|| ToolError("Could not read this position.".into()))?;
    r["pool"] = json!(f.pool.id);
    let some = f.earned.as_ref().is_some_and(|e| e.fees.iter().chain(&e.rewards).any(|x| *x > 0));
    let mut acts = Vec::new();
    if some && !f.pool.paused { acts.push("collect"); }
    if f.pos.liquidity > 0 && !f.pool.paused { acts.push("remove"); }
    if !f.pool.paused { acts.push("close"); }
    r["actions"] = json!(acts);
    if f.pool.paused { r["note"] = json!("Cetus has stopped this pool for now, so nothing can be done with the position."); }
    Ok(r)
}

// ---- transactions ----

/// The wallet's own change of each coin in a dry run, the network fee taken out of SUI again.
fn change(s: &Sim, wallet: &str, kind: &str) -> i128 {
    s.changes.iter().filter(|c| c.0 == wallet && c.1 == kind).map(|c| c.2).sum::<i128>() + if kind == SUI { s.fee as i128 } else { 0 }
}

/// Everything the dry run took from the wallet is one of these coins, and no more than its limit.
fn only(s: &Sim, wallet: &str, most: &[(&str, u64)]) -> Result<(), ToolError> {
    for (_, kind, v) in s.changes.iter().filter(|c| c.0 == wallet) {
        let limit = most.iter().filter(|m| m.0 == kind).map(|m| m.1 as i128).sum::<i128>() + if kind == SUI { s.fee.max(0) as i128 } else { 0 };
        if *v < -limit {
            return Err(ToolError(format!("The dry run took more {kind} than asked, so no sign link was made.")));
        }
    }
    Ok(())
}

/// (lower tick, upper tick, percent each way, custom)
type Range = (i32, i32, Option<f64>, bool);

/// The range a call asks for, with the same arguments as on every other chain.
fn range_of(a: &Map<String, Value>, p: &Pool, k: f64) -> Result<Range, String> {
    let pct = match a.get("rangePct") {
        Some(Value::Null) => None,
        Some(v) if v.as_f64() == Some(0.0) => None,
        Some(v) => Some(v.as_f64().unwrap_or(5.0).clamp(0.1, 500.0)),
        None => Some(5.0),
    };
    let n = |k: &str| a.get(k).and_then(|v| v.as_f64().or_else(|| v.as_str()?.parse().ok())).filter(|x: &f64| x.is_finite());
    let ln = 1.0001f64.ln();
    let edge = usable(MAX_TICK, p.spacing);
    let (lo, hi, custom) = match (n("minPrice"), n("maxPrice")) {
        (Some(lo), Some(hi)) if lo > 0.0 && hi > lo => (((lo / k).ln() / ln).round() as i32, ((hi / k).ln() / ln).round() as i32, true),
        (None, None) => match pct {
            None => (-edge, edge, false),
            Some(x) => (if x >= 100.0 { -edge } else { p.tick + ((1.0 - x / 100.0).ln() / ln).round() as i32 }, p.tick + ((1.0 + x / 100.0).ln() / ln).round() as i32, false),
        },
        _ => return Err("give both minPrice and maxPrice (minPrice above zero and below maxPrice), or neither".into()),
    };
    let lower = usable(lo, p.spacing);
    let upper = usable(hi, p.spacing).max(lower + p.spacing);
    let (lower, upper) = crate::builders::shape_range(a, p.tick, p.spacing, lower, upper)?;
    Ok((lower, upper, pct, custom))
}

fn slip(a: &Map<String, Value>) -> u64 {
    a.get("slippageBps").and_then(|v| v.as_u64()).map_or(100, |b| b.clamp(1, 3000))
}

/// `build_add_liquidity` for a Cetus pool: opens a new position. `listed` says whether the pool is in BTB's list.
pub async fn build_add(http: &reqwest::Client, a: &Map<String, Value>, pool: &str, listed: bool) -> Result<Value, ToolError> {
    let wallet = crate::sui::lend::wallet_arg(a)?;
    let want = opt_str(a, "token")?.ok_or_else(|| bad("token is required: which of the pool's two tokens the amount is in"))?;
    let amount = opt_str(a, "amount")?.ok_or_else(|| bad("amount is required"))?;
    let p = read_pool(http, pool).await.map_err(ToolError)?;
    let c = both(http, &p).await.map_err(ToolError)?;
    let is = |i: usize| coin_type(&want).map_or_else(|| want.trim().eq_ignore_ascii_case(&c[i].symbol), |t| t == p.coins[i]);
    let side = match (is(0), is(1)) {
        (true, false) => 0,
        (false, true) => 1,
        _ => return Err(bad(&format!("token must be {} ({}) or {} ({})", c[0].symbol, p.coins[0], c[1].symbol, p.coins[1]))),
    };
    let fixed = raw(&amount, c[side].decimals).filter(|x| *x > 0).ok_or_else(|| bad(&format!("amount must be a number above 0 with at most {} decimals", c[side].decimals)))?;
    if p.paused {
        return Err(ToolError("Cetus has stopped this pool for now, so nothing can be added.".into()));
    }
    let k = 10f64.powi(c[0].decimals as i32 - c[1].decimals as i32);
    let (tl, tu, pct, custom) = range_of(a, &p, k).map_err(ToolError)?;
    let (root, lo, hi) = (p.root(), sqrt_at(tl), sqrt_at(tu));
    let l = liquidity_for(side, fixed as f64, root, lo, hi).ok_or_else(|| ToolError("The range is entirely on the other side of the price: deposit the other token instead.".into()))?;
    let need = { let (x, y) = amounts(l, root, lo, hi); [x, y] };
    let bps = slip(a);
    let other = 1 - side;
    let cap = (need[other] * (1.0 + bps as f64 / 10_000.0)).ceil();
    if !cap.is_finite() || cap > 1e19 {
        return Err(ToolError("This amount is too large for the pool.".into()));
    }
    let mut most = [0u64; 2];
    most[side] = fixed;
    most[other] = if need[other] > 0.0 { cap as u64 + 1 } else { 0 };

    let pair_has_sui = p.coins.iter().any(|x| x == SUI);
    let third = async { if pair_has_sui { Ok(Purse::default()) } else { purse(http, &wallet, SUI).await } };
    let (p0, p1, gas, px, con) = futures::join!(purse(http, &wallet, &p.coins[0]), purse(http, &wallet, &p.coins[1]), third, prices(http, &p.coins), contract(http));
    let bag = [p0.map_err(ToolError)?, p1.map_err(ToolError)?];
    let sui = if pair_has_sui { bag[(p.coins[1] == SUI) as usize].clone() } else { gas.map_err(ToolError)? };
    let con = con.map_err(ToolError)?;
    let free = |i: usize| if p.coins[i] == SUI { bag[i].total.saturating_sub(SUI_KEEP) } else { bag[i].total };
    // The margin of the other coin stops at what the wallet has: only what is really needed must be there.
    let must = if need[other] > 0.0 { need[other].ceil() as u64 } else { 0 };
    if free(other) >= must {
        most[other] = most[other].min(free(other));
    }
    let short: Vec<String> = (0..2).filter(|i| free(*i) < most[*i]).map(|i| c[i].symbol.clone()).collect();

    // A pool far from the market price loses the deposit to the first trader who evens it out.
    let now = price(&p, &c);
    let mut warnings: Vec<String> = Vec::new();
    let pair = format!("{}-{}", c[0].symbol, c[1].symbol);
    match (px.get(&p.coins[0]), px.get(&p.coins[1])) {
        (Some(x), Some(y)) => {
            let off = (now * y / x - 1.0).abs() * 100.0;
            if off > 10.0 {
                return Err(ToolError(format!("The {pair} pool trades {off:.0}% away from the market price. A deposit there would lose money at once, so no link was made. Choose another pool.")));
            }
            if off > 3.0 {
                warnings.push(format!("The {pair} pool trades {off:.1}% away from the market price, which can cost you part of the deposit."));
            }
        }
        _ => warnings.push("The market price of one of these coins is not known, so the pool's price could not be compared with it.".into()),
    }
    if !listed {
        warnings.push(format!("This pool is not in BTB's list. Anyone can make a coin with a known name on Sui: check both coin types, {} and {}.", p.coins[0], p.coins[1]));
    }

    let full = pct.is_none() && !custom;
    let label = crate::builders::range_words(a, pct, custom);
    let title = |x: &[u64; 2]| {
        let parts: Vec<String> = (0..2).filter(|i| x[*i] > 0).map(|i| format!("{} {}", text(x[i], c[i].decimals), c[i].symbol)).collect();
        format!("Add {} to {pair} on {DEX}", parts.join(" and "))
    };
    let answer = |give: &[u64; 2], warnings: Vec<String>| {
        let mut dep = Map::new();
        for i in 0..2 {
            dep.insert(c[i].symbol.clone(), json!({ "address": c[i].kind, "amount": text(give[i], c[i].decimals), "max": text(most[i], c[i].decimals), "walletBalance": text(bag[i].total, c[i].decimals) }));
        }
        let mut r = json!({
            "pool": format!("sui:{}", p.id), "poolAddress": p.id, "pair": pair, "dex": DEX, "chain": CHAIN, "chainId": CHAIN_ID, "wallet": wallet, "price1Per0": now,
            "deposit": dep, "range": { "rangePct": pct, "tickLower": tl, "tickUpper": tu, "currentTick": p.tick, "tickSpacing": p.spacing, "inRangeNow": p.tick >= tl && p.tick < tu,
                "priceLow": if full { Value::Null } else { sig(lo * lo * k) }, "priceHigh": if full { Value::Null } else { sig(hi * hi * k) } },
            "slippageBps": bps, "missingTokens": short, "warnings": warnings,
            "steps": [format!("Open the {pair} position on {DEX} ({label}) and deposit both coins, in one transaction")],
            "afterwards": "The position goes to the wallet as an object. wallet_positions shows it with its fees; build_manage_position collects, reduces or closes it.",
            "notes": ["Concentrated ranges earn more but leave the range when the price moves; impermanent loss applies to pairs that are not both dollars.", "Nothing was signed or sent. Not financial advice."],
        });
        crate::builders::describe_range(a, &mut r["range"], custom, now, format!("{} per {}", c[1].symbol, c[0].symbol));
        r
    };
    let mut about = most;
    about[other] = must;
    if !short.is_empty() {
        let mut r = answer(&about, warnings);
        let why = format!("The wallet does not hold enough {}{}.", short.join(" and "), if short.iter().any(|s| s == "SUI") { " (0.03 SUI stays for the network fee)" } else { "" });
        r["simulation"] = json!({ "status": "skipped", "reason": why });
        r["preview"] = crate::preview::build(&r, &title(&about));
        r["signLinkWithheld"] = json!(why);
        return Ok(r);
    }

    let build = || -> Result<(Ptb, usize), String> {
        let mut t = Ptb::default();
        let ty = types(&p)?;
        let to = addr(&wallet).ok_or("not a Sui wallet")?;
        let mut coin: [Option<Arg>; 2] = [None; 2];
        for i in (0..2).filter(|i| most[*i] > 0) {
            coin[i] = Some(bag[i].take(&mut t, most[i])?);
        }
        let cfg = con.config.input(&mut t, false)?;
        let pl = p.obj.input(&mut t, true)?;
        let (lo, hi) = (t.u32(tl as u32), t.u32(tu as u32));
        let pos = t.call(&con.now, "pool", "open_position", ty.clone(), vec![cfg, pl, lo, hi]);
        let (n, fix, clock) = (t.u64(fixed), t.bool(side == 0), clock(&mut t));
        let receipt = t.call(&con.now, "pool", "add_liquidity_fix_coin", ty.clone(), vec![cfg, pl, pos, n, fix, clock]);
        let at = t.commands();
        let pay = t.call(&con.now, "pool", "add_liquidity_pay_amount", ty.clone(), vec![receipt]);
        let mut give = [Arg::Gas; 2];
        let mut back = vec![pos];
        for i in 0..2 {
            // Exactly what the pool asks for: more than the coin holds, and the whole transaction stops. The side with
            // the typed amount goes in whole, and the pool refuses it when it asks for anything else.
            let part = match coin[i] {
                None => no_coin(&mut t, &ty[i]),
                Some(c) if i == side => c,
                Some(c) => {
                    back.push(c);
                    t.split(c, vec![pay.nth(i as u16)]).nth(0)
                }
            };
            give[i] = into_balance(&mut t, &ty[i], part);
        }
        t.call(&con.now, "pool", "repay_add_liquidity", ty.clone(), vec![cfg, pl, give[0], give[1], receipt]);
        t.transfer(back, &to);
        Ok((t, at))
    };
    let (t, at) = build().map_err(ToolError)?;
    let spent = (0..2).filter(|i| p.coins[*i] == SUI).map(|i| most[i]).sum();
    let built = finish(http, &t, &wallet, &sui, spent).await.map_err(ToolError)?;
    let mut give = about;
    if built.sim.ok {
        let o = built.sim.outputs.get(at).filter(|o| o.len() == 2).ok_or_else(|| ToolError("The dry run did not say what goes in, so no sign link was made.".into()))?;
        give = [u64s(&o[0]), u64s(&o[1])].map(|x| x.unwrap_or(u64::MAX));
        if give[side] != fixed || give[other] > most[other] {
            return Err(ToolError("The dry run took another amount than asked, so no sign link was made.".into()));
        }
        only(&built.sim, &wallet, &[(p.coins[0].as_str(), give[0]), (p.coins[1].as_str(), give[1])])?;
        for i in 0..2 {
            if change(&built.sim, &wallet, &p.coins[i]) != -(give[i] as i128) {
                return Err(ToolError(format!("The dry run moved another amount of {} than the pool asked for, so no sign link was made.", c[i].symbol)));
            }
        }
    }
    let mut r = answer(&give, warnings);
    r["moves"] = json!((0..2).filter(|i| give[*i] > 0).map(|i| [c[i].symbol.clone(), format!("-{}", text(give[i], c[i].decimals))]).collect::<Vec<_>>());
    Ok(crate::sui::link::answer(r, built, &title(&give), &wallet, "build_add_liquidity", a))
}

/// `build_manage_position` for a Cetus position: collect, remove (a share), close.
pub async fn build_manage(http: &reqwest::Client, a: &Map<String, Value>) -> Result<Value, ToolError> {
    let action = opt_str(a, "action")?.ok_or_else(|| bad("action is required"))?;
    let pct = a.get("percent").and_then(|v| v.as_f64().or_else(|| v.as_str()?.parse().ok())).unwrap_or(100.0);
    match action.as_str() {
        "collect" | "close" => {}
        "remove" if pct > 0.0 && pct <= 100.0 => {}
        "remove" => return Err(bad("percent must be above 0 and at most 100")),
        _ => return Err(bad("on Sui action must be collect, remove or close")),
    }
    let (wallet, f) = find(http, a).await?;
    if f.pool.paused {
        return Err(ToolError("Cetus has stopped this pool for now, so nothing can be done with the position.".into()));
    }
    let share = match action.as_str() { "close" => 1.0, "remove" => pct / 100.0, _ => 0.0 };
    let out: u128 = if share >= 1.0 { f.pos.liquidity } else { (f.pos.liquidity as f64 * share) as u128 }.min(f.pos.liquidity);
    if action == "remove" && out == 0 {
        return Err(ToolError("There is no liquidity left in this position to take out.".into()));
    }
    let e = f.earned.clone().ok_or_else(|| ToolError("What this position earned could not be read now. Try again in a moment.".into()))?;
    if action == "close" && f.pos.cut && out == 0 && e.fees.iter().chain(&e.rewards).all(|x| *x == 0) {
        return Err(ToolError("This position is already empty. Cetus cut its liquidity in 2025 and does not let such a position be closed.".into()));
    }
    if action == "collect" && e.fees.iter().chain(&e.rewards).all(|x| *x == 0) {
        return Err(ToolError("This position has nothing to collect yet.".into()));
    }
    let (p, c) = (&f.pool, &f.coins);
    let bps = slip(a);
    let (x, y) = amounts(out as f64, p.root(), sqrt_at(f.pos.lower), sqrt_at(f.pos.upper));
    // The contract itself has no lower limit for a removal: the transaction checks it and stops when less comes out.
    let least = [x, y].map(|v| (v * (1.0 - bps as f64 / 10_000.0)).floor() as u64);
    let sui = purse(http, &wallet, SUI).await.map_err(ToolError)?;

    let build = || -> Result<Ptb, String> {
        let mut t = Ptb::default();
        let ty = types(p)?;
        let to = addr(&wallet).ok_or("not a Sui wallet")?;
        let cfg = f.c.config.input(&mut t, false)?;
        let pl = p.obj.input(&mut t, true)?;
        let pos = f.pos.obj.input(&mut t, true)?;
        let clock = clock(&mut t);
        let mut got: Vec<Arg> = Vec::new();
        if out > 0 {
            let n = t.u128(out);
            let b = t.call(&f.c.now, "pool", "remove_liquidity", ty.clone(), vec![cfg, pl, pos, n, clock]);
            for i in 0..2 {
                let coin = from_balance(&mut t, &ty[i], b.nth(i as u16));
                if least[i] > 0 {
                    let n = t.u64(least[i]);
                    let part = t.split(coin, vec![n]).nth(0);
                    t.merge(coin, vec![part]);
                }
                got.push(coin);
            }
        }
        let yes = t.bool(true);
        let b = t.call(&f.c.now, "pool", "collect_fee", ty.clone(), vec![cfg, pl, pos, yes]);
        for i in 0..2 {
            let coin = from_balance(&mut t, &ty[i], b.nth(i as u16));
            if got.len() > i { t.merge(got[i], vec![coin]) } else { got.push(coin) }
        }
        let vault = f.c.vault.input(&mut t, true)?;
        for (kind, v) in p.rewards.iter().zip(&e.rewards) {
            if *v == 0 {
                continue;
            }
            let r = Type::parse(kind).ok_or("a wrong coin type")?;
            let b = t.call(&f.c.now, "pool", "collect_reward", vec![ty[0].clone(), ty[1].clone(), r.clone()], vec![cfg, pl, pos, vault, yes, clock]);
            let coin = from_balance(&mut t, &r, b);
            match p.coins.iter().position(|c| c == kind) { Some(i) => t.merge(got[i], vec![coin]), None => got.push(coin) }
        }
        if action == "close" && !f.pos.cut {
            t.call(&f.c.now, "pool", "close_position", ty, vec![cfg, pl, pos]);
        }
        t.transfer(got, &to);
        Ok(t)
    };
    let t = build().map_err(ToolError)?;
    let built = finish(http, &t, &wallet, &sui, 0).await.map_err(ToolError)?;
    let pair = format!("{}-{}", c[0].symbol, c[1].symbol);
    let mut receive = Map::new();
    let mut rewards = Vec::new();
    if built.sim.ok {
        only(&built.sim, &wallet, &[])?;
        let got = |kind: &str| change(&built.sim, &wallet, kind).max(0) as u64;
        for i in 0..2 {
            let g = got(&p.coins[i]);
            if g < least[i] {
                return Err(ToolError(format!("The dry run gave back less {} than expected, so no sign link was made.", c[i].symbol)));
            }
            receive.insert(c[i].symbol.clone(), sig(whole(g, c[i].decimals)));
        }
        let meta = coins(http, &p.rewards).await;
        for kind in p.rewards.iter().filter(|k| !p.coins.contains(k)) {
            let g = got(kind);
            if let Some(m) = meta.get(kind).filter(|_| g > 0) {
                receive.insert(m.symbol.clone(), sig(whole(g, m.decimals)));
                rewards.push(m.symbol.clone());
            }
        }
    }
    let title = match action.as_str() {
        "collect" => format!("Collect fees from {pair}"),
        "remove" if pct < 100.0 => format!("Take {pct}% out of {pair}"),
        "remove" => format!("Take everything out of {pair}"),
        _ => format!("Close {pair}"),
    };
    let moves: Vec<[String; 2]> = receive.iter().filter(|(_, v)| v.as_f64().is_some_and(|x| x > 0.0)).map(|(k, v)| [k.clone(), v.to_string()]).collect();
    let r = json!({
        "moves": moves, "chain": CHAIN, "chainId": CHAIN_ID, "wallet": wallet, "action": action, "pair": pair, "dex": DEX, "pool": format!("sui:{}", p.id), "tokenId": f.pos.obj.id, "positionManager": FIRST, "heldBy": "wallet",
        "slippageBps": bps, "receive": receive, "rewardCoins": rewards, "warnings": if f.pos.cut && action == "close" { json!(["Everything is taken out, but the empty position stays in the wallet: Cetus cut its liquidity in 2025 and does not let such a position be closed."]) } else { json!([]) },
        "notes": ["Fees and rewards that are waiting come along with every action.", "Nothing was signed or sent. Not financial advice."],
    });
    Ok(crate::sui::link::answer(r, built, &title, &wallet, "build_manage_position", a))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(kind: &str, json: Value) -> Obj {
        Obj { id: format!("0x{}", "5".repeat(64)), version: 1, digest: [0; 32], owner: crate::sui::Owner::Shared(1), kind: kind.into(), json }
    }
    /// The USDC-SUI pool as the chain gave it on 2026-12-29, cut to the fields that are read.
    fn usdc_sui() -> Obj {
        obj(&format!("{FIRST}::pool::Pool<0xdba34672e30cb065b1f93e3ab55318768fd6fef66c15942c9f7cb846e2f900e7::usdc::USDC,0x2::sui::SUI>"), json!({
            "tick_spacing": 10, "fee_rate": "500", "liquidity": "80829756326124", "current_sqrt_price": "777828551653437901273", "current_tick_index": { "bits": 74836 }, "is_pause": false, "position_manager": { "positions": { "id": "0x858dace9b6058b2821785add787f0d9dbd5f8f0314d56beba68c3bffeeae4d7f" } },
            "rewarder_manager": { "rewarders": [{ "reward_coin": "06864a6f921804860930db6ddbe2e16acdf8504495ea7481637a1c8b9a8fe54b::cetus::CETUS" }] } }))
    }

    #[test]
    fn a_pool_from_the_chain() {
        let p = pool_of(&usdc_sui()).unwrap();
        assert_eq!((p.coins[1].as_str(), p.tick, p.spacing, p.fee_ppm, p.paused, p.rewards.len()), (SUI, 74_836, 10, 500.0, false, 1));
        // The square root and the tick are two views of one price.
        assert!((p.root() / sqrt_at(p.tick) - 1.0).abs() < 1e-4);
        assert!(p.rewards[0].starts_with("0x06864a6f") || p.rewards[0].starts_with("0x6864a6f"), "{}", p.rewards[0]);
    }

    #[test]
    fn a_pool_of_another_contract_is_refused() {
        let mut o = usdc_sui();
        o.kind = o.kind.replacen("0x1eabed", "0x2eabed", 1);
        assert!(pool_of(&o).is_none());
        let mut o = usdc_sui();
        o.kind = o.kind.replacen("::pool::Pool<", "::pool::Fake<", 1);
        assert!(pool_of(&o).is_none());
        // Without its price there is no pool, and without its state it counts as stopped.
        let mut o = usdc_sui();
        o.json["current_sqrt_price"] = Value::Null;
        assert!(pool_of(&o).is_none());
        let mut o = usdc_sui();
        o.json["is_pause"] = Value::Null;
        assert!(pool_of(&o).unwrap().paused);
        let mut o = obj(&format!("{FIRST}::position::Position"), json!({ "pool": format!("0x{}", "1".repeat(64)), "tick_lower_index": { "bits": 4294523716u64 }, "tick_upper_index": { "bits": 443580 }, "liquidity": "7" }));
        let pos = position_of(&o).unwrap();
        assert_eq!((pos.lower, pos.upper, pos.liquidity), (-443_580, 443_580, 7));
        o.kind = "0x2::position::Position".into();
        assert!(position_of(&o).is_none());
    }

    #[test]
    fn the_pools_record_counts_not_the_position() {
        let id = "0x0136b4c347b69bb8416ce4b375598c950678afd78283797842b2480a7b0ef5c6";
        assert_eq!(record_id(id, &pool_of(&usdc_sui()).unwrap()).unwrap(), "0x5db1624f1990105cf4bd23570274092a17a8f2e4437492f41e037d66a5358c38");
        // The position itself still says 788893607028.
        let mut o = obj("0x2::dynamic_field::Field", json!({ "name": id, "value": { "value": { "position_id": id, "liquidity": "676083399010" } } }));
        assert_eq!(recorded(&o, id), Some(676_083_399_010));
        o.json["value"]["value"]["position_id"] = json!(format!("0x{}", "1".repeat(64)));
        assert_eq!(recorded(&o, id), None);
    }

    #[test]
    fn both_sides_of_a_range() {
        let (p, a, b) = (1.0, sqrt_at(-1000), sqrt_at(1000));
        let l = liquidity_for(0, 1_000.0, p, a, b).unwrap();
        let (x, y) = amounts(l, p, a, b);
        assert!((x - 1_000.0).abs() < 1e-6 && (y - 1_000.0).abs() < 1e-6, "{x} {y}");
        // Above the price only the first coin goes in, below it only the second.
        assert!(liquidity_for(1, 5.0, p, sqrt_at(10), sqrt_at(20)).is_none() && liquidity_for(0, 5.0, p, sqrt_at(-20), sqrt_at(-10)).is_none());
        assert_eq!(amounts(9.0, p, sqrt_at(10), sqrt_at(20)).1, 0.0);
    }

    #[test]
    fn a_range_lands_on_ticks_the_pool_has() {
        let p = pool_of(&usdc_sui()).unwrap();
        let k = 1e-3;
        let go = |v: Value| range_of(v.as_object().unwrap(), &p, k);
        let (l, u, pct, custom) = go(json!({})).unwrap();
        assert!(l % 10 == 0 && u % 10 == 0 && l < p.tick && p.tick < u && pct == Some(5.0) && !custom);
        assert_eq!(go(json!({ "rangePct": null })).unwrap().0, -443_630);
        assert_eq!(go(json!({ "rangePct": 150 })).unwrap().0, -443_630);
        let now = p.root().powi(2) * k;
        let (l, u, _, custom) = go(json!({ "minPrice": now * 0.9, "maxPrice": now * 1.1 })).unwrap();
        assert!(custom && (sqrt_at(l).powi(2) * k / now - 0.9).abs() < 0.001 && (sqrt_at(u).powi(2) * k / now - 1.1).abs() < 0.001);
        assert!(go(json!({ "minPrice": 1.0 })).is_err() && go(json!({ "minPrice": 2.0, "maxPrice": 1.0 })).is_err());
        let above = go(json!({ "oneSide": "above" })).unwrap();
        assert!(above.0 > p.tick);
    }

    #[test]
    fn a_row_has_only_known_coins_and_the_lps_share() {
        let c = |t: &str, s: &str, ok: bool| json!({ "coinType": t, "symbol": s, "isVerified": ok });
        let mut v = json!({ "pool": format!("0x{}", "a".repeat(64)), "feeRate": 500, "tvl": "500000", "coinA": c("0xdba34672e30cb065b1f93e3ab55318768fd6fef66c15942c9f7cb846e2f900e7::usdc::USDC", "USDC", true), "coinB": c("0x2::sui::SUI", "SUI", true),
            "stats": [{ "dateType": "24H", "vol": "1000000", "fee": "500", "apr": "0.365" }], "miningRewarders": [{ "display": true, "apr": "0.14" }, { "display": false, "apr": "9" }] });
        let r = row(&v, 0.2, 50_000.0, 0.005).unwrap();
        let f = |k: &str| r[k].as_f64().unwrap();
        assert!((f("apyBase") - 29.2).abs() < 1e-9 && (f("apyReward") - 14.0).abs() < 1e-9 && (f("apy") - 43.2).abs() < 1e-9 && f("fees24hUsd") == 400.0);
        assert_eq!((r["pair"].as_str(), r["chain"].as_str(), r["underlyingTokens"][1].as_str()), (Some("USDC-SUI"), Some("Sui"), Some(SUI)));
        assert!(row(&v, 0.2, 600_000.0, 0.005).is_none());
        // No volume known is no row, never a zero rate.
        let mut x = v.clone();
        x["stats"][0]["vol"] = Value::Null;
        assert!(row(&x, 0.2, 0.0, 0.0).is_none());
        v["coinA"]["isVerified"] = json!(false);
        assert!(row(&v, 0.2, 0.0, 0.0).is_none());
    }

    #[test]
    fn numbers_a_contract_gives_back() {
        assert_eq!(u64_list(&[1, 5, 0, 0, 0, 0, 0, 0, 0]), Some(vec![5]));
        assert_eq!(u64_list(&[0]), Some(vec![]));
        assert!(u64_list(&[2, 5, 0]).is_none() && u64_list(&[]).is_none() && u64s(&[1, 2]).is_none());
        assert_eq!(split_types("0x1::a::B<0x2::c::D,0x2::e::F>, 0x2::sui::SUI"), Some(["0x1::a::B<0x2::c::D,0x2::e::F>", "0x2::sui::SUI"]));
    }

    #[test]
    fn a_dry_run_that_takes_more_is_refused() {
        let w = "0xaa";
        let s = |v: i128, k: &str| Sim { ok: true, fee: 5, changes: vec![(w.into(), k.into(), v)], ..Default::default() };
        assert!(only(&s(-105, SUI), w, &[(SUI, 100)]).is_ok() && only(&s(-106, SUI), w, &[(SUI, 100)]).is_err());
        assert!(only(&s(-1, "0x9::x::X"), w, &[(SUI, 100)]).is_err() && only(&s(7, "0x9::x::X"), w, &[]).is_ok());
        assert_eq!(change(&s(-105, SUI), w, SUI), -100);
    }
}
