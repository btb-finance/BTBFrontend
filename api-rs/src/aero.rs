//! aero_allocate: where to allocate sAERO for the most rewards. Aero has no weekly vote any more: AERO is staked as
//! sAERO and allocated to pools on seven chains (Base, Ethereum, OP Mainnet, Arbitrum, Ink, Robinhood Chain, Arc);
//! each pool pays its trading fees and incentives to the sAERO allocated to it, pro rata.
//!
//! Data: the hourly scan published by aero-vote-radar (MIT, github.com/araxis33/aero-vote-radar): per gauge the fees
//! and incentives paid per day (96 hour window), the sAERO allocated, and a steadiness record. Kept 30 minutes.
//! Pools are ranked by what lasts: the lower of that and the pool's average over the week, so a few good days do not
//! win votes.
//! Your share per day = (fees + incentives) x yours / (allocated + yours): big stakes dilute small pools.

use crate::tools::{bad, opt_num, opt_str, ToolError};

use serde_json::{json, Map, Value};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

pub mod manage;

const DATA: &str = "https://aero.deftools.xyz/data/v3.json";
/// AERO and veAERO from before the 2026-10-22 launch; the old AERO upgrades 1 to 1 on aero.xyz.
const AERO_BASE: &str = "0x940181a94a35a4569e4529a3cdfb74e38fd98631";
const OLD_LOCKS: &str = "0xebf418fe2512e7e6bd9b87a8f0f294acdc67e6b4";
/// The amount pools are ranked for when the wallet has nothing staked.
const EXAMPLE: f64 = 10_000.0;

static CACHE: LazyLock<Mutex<Option<(Instant, Value)>>> = LazyLock::new(Default::default);

async fn scan(http: &reqwest::Client) -> Result<Value, ToolError> {
    if let Some((at, v)) = CACHE.lock().unwrap().as_ref() && at.elapsed() < Duration::from_mins(30) {
        return Ok(v.clone());
    }
    let url = std::env::var("AERO_RADAR_DATA_URL").unwrap_or_else(|_| DATA.into());
    let read = || async { http.get(&url).timeout(Duration::from_secs(10)).send().await?.json::<Value>().await };
    // One more try: the first read after a start often finds the network busy.
    let first = read().await;
    let v = match first { Ok(v) => Ok(v), Err(_) => read().await }.map_err(|e| {
        tracing::warn!("aero list: {e}");
        ToolError("The Aero list does not answer now. Try again in a minute.".into())
    })?;
    *CACHE.lock().unwrap() = Some((Instant::now(), v.clone()));
    Ok(v)
}

struct G {
    v: Value,
    pay: f64,
    /// What it can be expected to go on paying (`lasting`).
    last: f64,
    weight: f64,
}

/// Daily USD for `amt` sAERO in a pool paying `pay` a day to `weight` sAERO already there.
fn earn(pay: f64, weight: f64, amt: f64) -> f64 {
    if amt <= 0.0 { 0.0 } else { pay * amt / (weight + amt) }
}

/// What a gauge pays its voters per day.
fn pays(g: &Value) -> f64 {
    g["feesUsdPerDay"].as_f64().unwrap_or(0.0) + g["incentivesUsdPerDay"].as_f64().unwrap_or(0.0)
}

/// What a gauge pays per day when a short jump does not count: the lower of the last 96 hours and its average over the
/// week, for the sAERO there now. Without a day of record it is not proven and counts for nothing.
fn lasting(g: &Value) -> f64 {
    let s = &g["steady"];
    match (s["avgPer10k"].as_f64(), s["of"].as_f64()) {
        (Some(avg), Some(of)) if of >= 24.0 => pays(g).min(avg.max(0.0) * g["weight"].as_f64().unwrap_or(0.0) / 10_000.0),
        _ => 0.0,
    }
}

fn pair(g: &Value) -> String {
    format!("{}-{}", g["symbol0"].as_str().unwrap_or("?"), g["symbol1"].as_str().unwrap_or("?"))
}

/// One ranking to make.
struct Ask {
    amount: f64,
    chain: Option<String>,
    min_pool: f64,
    steady_only: bool,
    limit: usize,
    skip: usize,
    sort: String,
    /// Votes this position already has, by (chain, gauge): taken out of the pool's weight, or it would dilute itself.
    own: std::collections::HashMap<(String, String), f64>,
    /// A split of the person's own to value: (gauge on Base, percent).
    split: Vec<(String, f64)>,
}

impl Ask {
    fn new(amount: f64) -> Self {
        Ask { amount, chain: None, min_pool: 100_000.0, steady_only: false, limit: 10, skip: 0, sort: String::new(), own: Default::default(), split: vec![] }
    }
}

fn split_of(a: &Map<String, Value>) -> Vec<(String, f64)> {
    a.get("split").and_then(|v| v.as_array()).into_iter().flatten().filter_map(|x| Some((x["gauge"].as_str()?.to_lowercase(), x["pct"].as_f64()?))).collect()
}

pub async fn aero_allocate(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let wallet = opt_str(a, "wallet")?.map(|w| w.to_lowercase());
    let mut q = Ask::new(opt_num(a, "amountSaero")?.unwrap_or(0.0));
    if a.contains_key("amountSaero") && q.amount <= 0.0 {
        return Err(bad("amountSaero must be above zero"));
    }
    q.split = split_of(a);
    let (mut staked, mut example) = (Value::Null, false);
    if q.amount <= 0.0 {
        let w = wallet.clone().ok_or_else(|| bad("give amountSaero (how much sAERO to allocate) or a wallet that holds sAERO"))?;
        let held = manage::held_lately(http, &w).await?;
        let one = manage::token_id(a);
        let mine: Vec<&manage::Held> = if one.is_some() { vec![manage::pick(&held, one)?] } else { held.iter().collect() };
        // A split is made of what can move from here; a ranking of everything the wallet votes with.
        q.amount = mine.iter().map(|h| if q.split.is_empty() { h.power as f64 / 1e18 } else { h.budget() }).sum();
        for h in &mine {
            for (k, x) in manage::own(h) {
                *q.own.entry(k).or_default() += x;
            }
        }
        if q.amount > 0.0 {
            staked = json!(mine.iter().map(|h| json!({ "position": format!("sAERO #{}", h.id), "saero": (h.power as f64 / 1e16).round() / 100.0 })).collect::<Vec<_>>());
        } else {
            (q.amount, example) = (EXAMPLE, true);
        }
    }
    q.chain = opt_str(a, "chain")?.map(|c| c.to_lowercase());
    q.min_pool = opt_num(a, "minPoolSaero")?.unwrap_or(q.min_pool);
    q.steady_only = a.get("steadyOnly").and_then(|v| v.as_bool()).unwrap_or(false);
    q.limit = opt_num(a, "limit")?.unwrap_or(10.0).clamp(1.0, 50.0) as usize;
    q.skip = opt_num(a, "offset")?.unwrap_or(0.0).max(0.0) as usize;
    q.sort = opt_str(a, "sortBy")?.unwrap_or_default();
    let mut r = ranked(http, &scan(http).await?, &q).await?;
    r["wallet"] = json!(wallet);
    r["yourPositions"] = staked;
    r["amountIsExample"] = json!(example);
    if example {
        r["note"] = json!(format!("{} Pools are ranked for an example of 10,000 sAERO; pass amountSaero for your own amount.", manage::NONE));
    }
    Ok(r)
}

async fn ranked(http: &reqwest::Client, data: &Value, q: &Ask) -> Result<Value, ToolError> {
    let amount = q.amount;
    let weigh = |g: &Value| {
        let k = (g["chain"].as_str().unwrap_or("").to_string(), g["gauge"].as_str().unwrap_or("").to_lowercase());
        (g["weight"].as_f64().unwrap_or(0.0) - q.own.get(&k).copied().unwrap_or(0.0)).max(0.0)
    };
    let mut gs: Vec<G> = data["gauges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|g| q.chain.as_ref().is_none_or(|c| g["chain"].as_str().is_some_and(|x| x.eq_ignore_ascii_case(c) || (c == "op" && x == "optimism"))))
        .map(|g| G { pay: pays(g), last: lasting(g), weight: weigh(g), v: g.clone() })
        .filter(|g| g.weight >= q.min_pool && g.v["partial"] != true && g.pay > 0.0 && (!q.steady_only || steady(&g.v)))
        .collect();
    if gs.is_empty() {
        return Err(ToolError("No pools pass these filters right now.".into()));
    }
    // Pools too new to have a record come last, by what they pay now.
    gs.sort_by(|x, y| earn(y.last, y.weight, amount).total_cmp(&earn(x.last, x.weight, amount)).then(earn(y.pay, y.weight, amount).total_cmp(&earn(x.pay, x.weight, amount))));
    let any = gs.iter().any(|g| g.last > 0.0);
    // Split: 5% steps, each to the pool where it adds the most (dilution included), across at most three pools.
    let top: Vec<&G> = gs.iter().take(12).collect();
    let mut alloc = vec![0.0f64; top.len()];
    let step = amount / 20.0;
    for _ in 0..20 {
        let used = alloc.iter().filter(|x| **x > 0.0).count();
        let best = (0..top.len())
            .filter(|i| alloc[*i] > 0.0 || used < 3)
            .max_by(|i, j| {
                let gain = |k: usize| { let p = if any { top[k].last } else { top[k].pay }; earn(p, top[k].weight, alloc[k] + step) - earn(p, top[k].weight, alloc[k]) };
                gain(*i).total_cmp(&gain(*j))
            })
            .unwrap_or(0);
        alloc[best] += step;
    }
    let price = crate::portfolio::prices(http, &[(8453, AERO_BASE.to_string())]).await.get(&(8453, AERO_BASE.to_string())).copied();
    let value = price.map(|p| p * amount);
    let row = |g: &G, amt: f64| {
        let (day, last) = (earn(g.pay, g.weight, amt), earn(g.last, g.weight, amt));
        let apr = |day: f64| price.filter(|p| *p > 0.0 && amt > 0.0).map(|p| (day * 365.0 / (amt * p) * 10000.0).round() / 100.0);
        json!({
            "chain": g.v["chain"], "pair": pair(&g.v), "kind": g.v["kind"],
            "pool": g.v["pool"], "gauge": g.v["gauge"],
            "poolPaysUsdPerDay": (g.pay * 100.0).round() / 100.0, "feesUsdPerDay": (g.v["feesUsdPerDay"].as_f64().unwrap_or(0.0) * 100.0).round() / 100.0, "incentivesUsdPerDay": (g.v["incentivesUsdPerDay"].as_f64().unwrap_or(0.0) * 100.0).round() / 100.0,
            "saeroAllocatedNow": g.weight.round(),
            "yoursUsdPerDay": (day * 100.0).round() / 100.0,
            "aprPct": apr(day),
            "lastingUsdPerDay": (last * 100.0).round() / 100.0, "lastingAprPct": apr(last),
            "steady": steady(&g.v), "steadyRecord": g.v["steady"],
        })
    };
    let plan: Vec<Value> = top.iter().zip(&alloc).filter(|(_, x)| **x > 0.0).map(|(g, x)| { let mut r = row(g, *x); r["allocateSaero"] = json!(x.round()); r["sharePct"] = json!((x / amount * 100.0).round()); r }).collect();
    let plan_day: f64 = top.iter().zip(&alloc).map(|(g, x)| earn(g.pay, g.weight, *x)).sum();
    let plan_last: f64 = top.iter().zip(&alloc).map(|(g, x)| earn(g.last, g.weight, *x)).sum();
    // The person's own split, valued the same way.
    let yours: Vec<Value> = q
        .split
        .iter()
        .filter_map(|(gauge, pct)| {
            let g = data["gauges"].as_array()?.iter().find(|g| g["chain"] == "base" && g["gauge"].as_str().is_some_and(|x| x.eq_ignore_ascii_case(gauge)))?;
            Some(json!({ "gauge": gauge, "pool": g["pool"], "chain": "base", "pair": pair(g), "pct": pct, "usdPerDay": (earn(pays(g), weigh(g), amount * pct.max(0.0) / 100.0) * 100.0).round() / 100.0, "lastingUsdPerDay": (earn(lasting(g), weigh(g), amount * pct.max(0.0) / 100.0) * 100.0).round() / 100.0 }))
        })
        .collect();
    let yours_day: f64 = yours.iter().filter_map(|x| x["usdPerDay"].as_f64()).sum();
    let yours_last: f64 = yours.iter().filter_map(|x| x["lastingUsdPerDay"].as_f64()).sum();
    let matches = gs.len();
    let plan_rows = plan;
    match q.sort.as_str() {
        "now" => gs.sort_by(|x, y| earn(y.pay, y.weight, amount).total_cmp(&earn(x.pay, x.weight, amount))),
        "pays" => gs.sort_by(|x, y| y.pay.total_cmp(&x.pay)),
        "saero" => gs.sort_by(|x, y| y.weight.total_cmp(&x.weight)),
        _ => {}
    }
    Ok(json!({
        "amountSaero": amount.round(), "yourSplit": if q.split.is_empty() { Value::Null } else { json!({ "pools": yours, "pct": q.split.iter().map(|x| x.1).sum::<f64>(), "usdPerDay": (yours_day * 100.0).round() / 100.0, "lastingUsdPerDay": (yours_last * 100.0).round() / 100.0 }) },
        "aeroPriceUsd": price, "valueUsd": value.map(|v| v.round()),
        "plan": { "split": plan_rows, "usdPerDay": (plan_day * 100.0).round() / 100.0, "aprPct": value.filter(|v| *v > 0.0).map(|v| (plan_day * 365.0 / v * 10000.0).round() / 100.0), "lastingUsdPerDay": (plan_last * 100.0).round() / 100.0, "lastingAprPct": value.filter(|v| *v > 0.0).map(|v| (plan_last * 365.0 / v * 10000.0).round() / 100.0) },
        "matches": matches, "ranked": gs.iter().skip(q.skip).take(q.limit).map(|g| row(g, amount)).collect::<Vec<_>>(),
        "moveCostUsd": data["moveCostUsd"],
        "dataAsOf": data["checkedAt"], "windowHours": data["windowHours"],
        "how": "build_aero_allocate puts a position's votes on Base pools; other chains go through app.aero.xyz/markets/allocate. Votes can be moved again about 47 hours after the last move on a network; moving across chains costs the moveCostUsd fee.",
        "notes": [
            "lastingAprPct and lastingUsdPerDay count the lower of the last 96 hours and the pool's average over the last week, so a few good days do not win votes. The plan and the order of ranked use them. aprPct is the pace of the last 96 hours alone. 0 lasting: the pool has less than a day of record.",
            "Earnings use the last 96 hours of fees plus incentives streaming now, shared pro rata with everyone allocated to the pool, your amount included.",
            "Fees move with trading, and incentives end: steady marks pools that paid at least half their average in most hours of the last week.",
            "Pools with under minPoolSaero (default 100,000) allocated are left out: one stake would change their rate.",
            "Source: aero-vote-radar's hourly scan (MIT). Not financial advice.",
        ],
    }))
}

fn steady(g: &Value) -> bool {
    let s = &g["steady"];
    match (s["held"].as_f64(), s["of"].as_f64()) {
        (Some(h), Some(o)) if o >= 24.0 => h / o >= 0.75,
        _ => false,
    }
}

pub fn definition(read: &Value) -> Value {
    json!({ "name": "aero_allocate", "title": "Where to allocate sAERO",
        "description": "Aero rewards: where staked AERO (sAERO) earns the most when allocated to pools on Base, Ethereum, OP Mainnet, Arbitrum, Ink, Robinhood Chain and Arc. For an amount (or a wallet's own sAERO) it ranks pools by what that amount would earn per day at the rate that lasted over the week, after diluting the pool, gives APR, marks steady pools, and recommends a split across up to three pools. Answers \"where should I allocate my AERO\" and \"how do I earn more fees with sAERO\".",
        "inputSchema": { "type": "object", "properties": {
            "amountSaero": { "type": "number", "description": "How much sAERO to place. Leave out to use the wallet's sAERO (a wallet with none gets an example of 10,000)." },
            "tokenId": { "type": "string", "description": "With wallet: only this sAERO position." },
            "split": { "type": "array", "description": "Optional: your own split on Base to value, [{gauge, pct}].", "items": { "type": "object", "properties": { "gauge": { "type": "string" }, "pct": { "type": "number" } } } },
            "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$" },
            "chain": { "type": "string", "description": "Only this chain: base, ethereum, optimism, arbitrum, ink, robinhood, arc." },
            "steadyOnly": { "type": "boolean", "description": "Only pools that paid steadily over the last week." },
            "minPoolSaero": { "type": "number", "description": "Leave out pools with less sAERO allocated. Default 100000." },
            "sortBy": { "type": "string", "enum": ["apr", "now", "pays", "saero"], "description": "Order of ranked: what your amount would earn at the rate that lasted all week (default), at the pace of the last 96 hours (now), what the pool pays per day, or the sAERO already there." },
            "offset": { "type": "integer", "minimum": 0, "description": "Skip this many of ranked, to read the next page (matches is the total)." },
            "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
        } }, "annotations": read })
}

/// Adds what BTB knows about each pool it tracks: its key, fee and token logos.
pub fn with_pools(v: &mut Value, pools: &[crate::pools::Pool]) {
    let known: std::collections::HashMap<String, &crate::pools::Pool> = pools.iter().filter(|p| p.id.len() == 42).map(|p| (p.id.to_lowercase(), p)).collect();
    // A pool we do not track still gets its logos: the same symbol on the same chain, from the deepest pool that has it.
    let mut by_symbol: std::collections::HashMap<(i64, String), (f64, Value)> = Default::default();
    for p in pools {
        let (Some(c), Some(l)) = (p.chain_id, crate::pools::token_logos(p)) else { continue };
        for (i, sym) in p.pair.split('-').enumerate().filter(|(i, _)| l[*i].is_string()) {
            let e = by_symbol.entry((c as i64, sym.to_lowercase())).or_insert((-1.0, Value::Null));
            if p.tvl() > e.0 {
                *e = (p.tvl(), l[i].clone());
            }
        }
    }
    let positions = v["positions"].as_array().map_or(0, |l| l.len());
    let votes = (0..positions).map(|i| format!("/positions/{i}/votes"));
    for path in ["/plan/split", "/ranked", "/yourSplit/pools", "/best/split"].map(String::from).into_iter().chain(votes) {
        for r in v.pointer_mut(&path).and_then(|x| x.as_array_mut()).into_iter().flatten() {
            let Some(p) = r["pool"].as_str().and_then(|x| known.get(&x.to_lowercase())) else {
                let c = r["chain"].as_str().and_then(crate::lite::token_chain_id).unwrap_or(0);
                let l: Vec<Value> = r["pair"].as_str().unwrap_or("").split('-').map(|x| by_symbol.get(&(c, x.to_lowercase())).map(|v| v.1.clone()).unwrap_or(Value::Null)).collect();
                r["tokenLogos"] = json!(l);
                continue;
            };
            r["poolKey"] = json!(crate::pools::pool_key(p));
            r["tokenLogos"] = json!(crate::pools::token_logos(p));
        }
    }
}

// ── build_aero_allocate: allocate an sAERO position (or return it to idle), signed in the person's wallet ──────────

const ESCROW: &str = "0xbf7977e1521e9a3032bf7243ee4712f311f13915";
const ROOT_VOTER: &str = "0x49d7d4f17ec56ef8fa04e464af5d1a4942cc31e6";
const MAX_GAUGES: usize = 20;

fn sel(sig: &str) -> String {
    alloy_primitives::hex::encode(&alloy_primitives::keccak256(sig.as_bytes())[..4])
}
/// The voter's return-to-idle marker: the low 20 bytes of keccak256("DROMOS_DEALLOC_GAUGE").
fn dealloc_gauge() -> String {
    format!("0x{}", alloy_primitives::hex::encode(&alloy_primitives::keccak256(b"DROMOS_DEALLOC_GAUGE")[12..]))
}

/// The `allocate` calldata for Base (the root chain: no message fee, so no gas limit or value).
fn allocate_data(token_id: alloy_primitives::U256, delta: u128, gauges: &[(String, u128)], refund: &str) -> Result<String, String> {
    use alloy_dyn_abi::DynSolValue as V;
    use alloy_primitives::{Address, U256};
    let chain = U256::from(8453u64);
    let addr = |a: &str| a.parse::<Address>().map_err(|e| e.to_string());
    let chain_d = if delta > 0 { vec![V::Tuple(vec![V::Uint(chain, 256), V::Uint(U256::from(delta), 128), V::Uint(U256::ZERO, 256), V::Uint(U256::ZERO, 256)])] } else { vec![] };
    let mut gs = Vec::new();
    for (g, amt) in gauges {
        gs.push(V::Tuple(vec![V::Address(addr(g)?), V::Uint(U256::from(*amt), 128), V::Bytes(vec![])]));
    }
    let gauge_d = vec![V::Tuple(vec![V::Uint(chain, 256), V::Uint(U256::ZERO, 256), V::Uint(U256::ZERO, 256), V::Array(gs)])];
    let args = V::Tuple(vec![V::Uint(token_id, 256), V::Array(chain_d), V::Array(gauge_d), V::Address(addr(refund)?)]);
    let enc = args.abi_encode_params();
    Ok(format!("0x{}{}", sel("allocate(uint256,(uint256,uint128,uint256,uint256)[],(uint256,uint256,uint256,(address,uint128,bytes)[])[],address)"), alloy_primitives::hex::encode(enc)))
}

/// Why the voter refused, in plain words, from a failed dry run.
fn refusal(reason: &str) -> Option<&'static str> {
    let r = reason.to_lowercase();
    [
        ("cooldownactive", "This position allocated recently and is still in its cooldown (about two days). Try again later."),
        ("stakeexpired", "This position's lock has ended: extend it on aero.xyz first."),
        ("stakewithdrawn", "This position was withdrawn."),
        ("notauthorized", "Only the owner or its operator can allocate this position."),
        ("gaugesnotstrictlyascending", "The pools are out of order. Build again."),
        ("zeroallocation", "A share is too small to hold any power."),
        ("staleshape", "The position changed since this was built. Build again."),
    ]
    .iter()
    .find(|(k, _)| r.contains(k))
    .map(|(_, t)| *t)
    .or_else(|| {
        // Custom errors arrive as a 4-byte selector.
        [("CooldownActive()", "This position allocated recently and is still in its cooldown (about two days). Try again later."), ("StakeExpired()", "This position's lock has ended: extend it on aero.xyz first."), ("NotAuthorized()", "Only the owner or its operator can allocate this position.")]
            .iter()
            .find(|(s, _)| r.contains(&sel(s)))
            .map(|(_, t)| *t)
    })
}

/// `build_aero_allocate`: allocate one sAERO position on Base to a split of pools (by default the best Base split from
/// aero_allocate), or return it to idle (`returnToIdle`). One sign link, dry run first.
pub async fn build_allocate(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    use alloy_primitives::U256;
    let wallet = opt_str(a, "wallet")?.ok_or_else(|| bad("wallet is required (the owner of the sAERO position)"))?.to_lowercase();
    let (list, _) = manage::held(http, &wallet).await?;
    let h = manage::pick(&list, manage::token_id(a))?;
    let (id, idle, on_base) = (U256::from(h.id), h.idle, h.on_base);
    let back = a.get("returnToIdle").and_then(|v| v.as_bool()).unwrap_or(false);
    let (data, title, parts) = if back {
        if on_base == 0 {
            return Err(ToolError(format!("Nothing of sAERO #{id} is allocated on Base.")));
        }
        (allocate_data(id, 0, &[(dealloc_gauge(), on_base)], &wallet).map_err(ToolError)?, format!("Return sAERO #{id} to idle"), json!([]))
    } else {
        let total = idle + on_base;
        if total < 1_000_000_000_000_000_000 {
            return Err(ToolError(format!("sAERO #{id} has less than 1 sAERO of power to allocate.")));
        }
        // The split: given as [{gauge, pct}], or the best Base split for this amount.
        let picks: Vec<(String, f64)> = match a.get("split").and_then(|v| v.as_array()) {
            Some(_) => split_of(a),
            None => {
                let q = Ask { chain: Some("base".into()), own: manage::own(h), ..Ask::new(h.budget()) };
                let plan = ranked(http, &scan(http).await?, &q).await?;
                let rows = plan["plan"]["split"].as_array().cloned().unwrap_or_default();
                let sum: f64 = rows.iter().filter_map(|r| r["allocateSaero"].as_f64()).sum();
                rows.iter().filter_map(|r| Some((r["gauge"].as_str()?.to_lowercase(), r["allocateSaero"].as_f64()? / sum.max(1e-9) * 100.0))).collect()
            }
        };
        let picks: Vec<(String, u128)> = picks.into_iter().filter(|(g, p)| *p > 0.0 && g.len() == 42).map(|(g, p)| (g, (p * 100.0).round() as u128)).collect();
        let bps: u128 = picks.iter().map(|x| x.1).sum();
        if picks.is_empty() {
            return Err(bad("pick at least one pool (split: [{gauge, pct}])"));
        }
        if bps > 10_000 {
            return Err(bad("the shares add up to more than 100%"));
        }
        let mut amounts: Vec<(String, u128)> = picks.iter().map(|(g, b)| (g.clone(), total * b / 10_000)).collect();
        let wanted = total * bps / 10_000;
        let assigned: u128 = amounts.iter().map(|x| x.1).sum();
        if let Some(big) = amounts.iter_mut().max_by_key(|x| x.1) {
            big.1 += wanted - assigned;
        }
        amounts.sort_by(|x, y| U256::from_str_radix(x.0.trim_start_matches("0x"), 16).unwrap_or_default().cmp(&U256::from_str_radix(y.0.trim_start_matches("0x"), 16).unwrap_or_default()));
        let rest = total - wanted;
        let mut gauges = Vec::new();
        if rest > 0 {
            gauges.push(("0x0000000000000000000000000000000000000000".to_string(), rest));
        }
        gauges.extend(amounts.iter().cloned());
        if gauges.len() > MAX_GAUGES {
            return Err(bad("at most 20 pools per position"));
        }
        if gauges.iter().any(|g| g.1 == 0) {
            return Err(bad("a share is too small to hold any power"));
        }
        let parts = json!(amounts.iter().map(|(g, x)| json!({ "gauge": g, "saero": ((*x as f64 / 1e18) * 100.0).round() / 100.0 })).collect::<Vec<_>>());
        (allocate_data(id, idle, &gauges, &wallet).map_err(ToolError)?, format!("Allocate sAERO #{id}"), parts)
    };
    let plan = [crate::sim::Step { to: ROOT_VOTER, data: &data, value: 0 }];
    let sims = crate::sim::steps(http, 8453, &wallet, &plan).await;
    if let Some(why) = sims.first().filter(|s| s["status"] == "reverted").and_then(|s| refusal(&s.to_string())) {
        return Err(ToolError(why.into()));
    }
    let r = json!({
        "chainId": 8453, "wallet": wallet, "tokenId": id.to_string(), "positions": list.iter().map(|x| x.id.to_string()).collect::<Vec<_>>(),
        "saeroIdle": (idle as f64 / 1e18 * 100.0).round() / 100.0, "saeroOnBase": (on_base as f64 / 1e18 * 100.0).round() / 100.0,
        "allocation": parts, "simulation": crate::sim::summary(&sims),
        "transactions": [{ "step": 1, "label": title.clone(), "chainId": 8453, "from": wallet, "to": ROOT_VOTER, "data": data, "value": "0x0" }],
        "notes": ["After allocating, a position waits about two days before it can allocate again.", "Nothing was signed or sent."],
    });
    let per = vec![sims.first().cloned()];
    Ok(crate::signlink::with_sign_link(r, &title, &wallet, &per, None))
}

pub fn build_definition() -> Value {
    json!({
        "name": "build_aero_allocate",
        "description": "Allocate an sAERO position on Base to pools (by default the best Base split that aero_allocate finds for it), or return it to idle. Returns a sign link; dry run first, with the voter's refusals in plain words (cooldown, lock ended).",
        "inputSchema": { "type": "object", "properties": {
            "wallet": { "type": "string", "description": "Owner of the sAERO position (Base)." },
            "tokenId": { "type": ["integer", "string"], "description": "Which position; default the first." },
            "split": { "type": "array", "description": "Optional [{gauge, pct}] on Base; pct adds up to 100 or less (the rest stays idle).", "items": { "type": "object", "properties": { "gauge": { "type": "string" }, "pct": { "type": "number" } } } },
            "returnToIdle": { "type": "boolean", "description": "Take everything on Base back to idle instead." } }, "required": ["wallet"], "additionalProperties": false },
        "annotations": { "readOnlyHint": true, "openWorldHint": true },
    })
}

#[cfg(test)]
#[test]
fn a_short_jump_wins_no_votes() {
    let g = |pay: f64, avg: Value, of: f64| json!({ "weight": 200_000.0, "feesUsdPerDay": pay, "incentivesUsdPerDay": 0.0, "steady": { "avgPer10k": avg, "of": of, "held": of } });
    // Paid $80 a day lately, $20 a day over the week; the other one $50 all week long.
    assert_eq!((lasting(&g(80.0, json!(1.0), 169.0)), lasting(&g(50.0, json!(2.5), 169.0))), (20.0, 50.0));
    // Falling: what it pays now counts. New or without a record: nothing is proven.
    assert_eq!((lasting(&g(10.0, json!(2.5), 169.0)), lasting(&g(80.0, json!(4.0), 5.0)), lasting(&g(80.0, Value::Null, 169.0))), (10.0, 0.0, 0.0));
}
