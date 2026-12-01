//! aero_allocate: where to allocate sAERO for the most rewards. Aero has no weekly vote any more: AERO is staked as
//! sAERO and allocated to pools on seven chains (Base, Ethereum, OP Mainnet, Arbitrum, Ink, Robinhood Chain, Arc);
//! each pool pays its trading fees and incentives to the sAERO allocated to it, pro rata.
//!
//! Data: the hourly scan published by aero-vote-radar (MIT, github.com/araxis33/aero-vote-radar): per gauge the fees
//! and incentives paid per day (96 hour window), the sAERO allocated, and a steadiness record. Kept 30 minutes.
//! Your share per day = (fees + incentives) x yours / (allocated + yours): big stakes dilute small pools.

use crate::tools::{bad, opt_num, opt_str, ToolError};
use serde_json::{json, Map, Value};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const DATA: &str = "https://aero.deftools.xyz/data/v3.json";
const AERO_BASE: &str = "0x940181a94a35a4569e4529a3cdfb74e38fd98631";

static CACHE: LazyLock<Mutex<Option<(Instant, Value)>>> = LazyLock::new(Default::default);

async fn scan(http: &reqwest::Client) -> Result<Value, ToolError> {
    if let Some((at, v)) = CACHE.lock().unwrap().as_ref() && at.elapsed() < Duration::from_mins(30) {
        return Ok(v.clone());
    }
    let url = std::env::var("AERO_RADAR_DATA_URL").unwrap_or_else(|_| DATA.into());
    let v: Value = http.get(url).timeout(Duration::from_secs(20)).send().await.map_err(|e| ToolError(format!("Aero data unavailable: {e}")))?.json().await.map_err(|e| ToolError(format!("Aero data unavailable: {e}")))?;
    *CACHE.lock().unwrap() = Some((Instant::now(), v.clone()));
    Ok(v)
}

struct G {
    v: Value,
    pay: f64,
    weight: f64,
}

/// Daily USD for `amt` sAERO in a pool paying `pay` a day to `weight` sAERO already there.
fn earn(pay: f64, weight: f64, amt: f64) -> f64 {
    if amt <= 0.0 { 0.0 } else { pay * amt / (weight + amt) }
}

pub async fn aero_allocate(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let wallet = opt_str(a, "wallet")?;
    let mut amount = opt_num(a, "amountSaero")?;
    let mut staked = Value::Null;
    if amount.is_none() {
        let w = wallet.clone().ok_or_else(|| bad("give amountSaero (how much sAERO to allocate) or a wallet that holds sAERO"))?;
        let held = crate::extra::saero_of(http, &w).await;
        let total: f64 = held.iter().map(|(_, x)| x).sum();
        if total <= 0.0 {
            return Err(ToolError("This wallet holds no sAERO on Base. Stake AERO on app.aero.xyz first, or pass amountSaero to plan.".into()));
        }
        staked = json!(held.iter().map(|(n, x)| json!({ "position": n, "saero": (x * 100.0).round() / 100.0 })).collect::<Vec<_>>());
        amount = Some(total);
    }
    let amount = amount.unwrap_or(0.0);
    if amount <= 0.0 {
        return Err(bad("amountSaero must be above zero"));
    }
    let chain = opt_str(a, "chain")?.map(|c| c.to_lowercase());
    let min_pool = opt_num(a, "minPoolSaero")?.unwrap_or(100_000.0);
    let steady_only = a.get("steadyOnly").and_then(|v| v.as_bool()).unwrap_or(false);
    let data = scan(http).await?;
    let mut gs: Vec<G> = data["gauges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|g| chain.as_ref().is_none_or(|c| g["chain"].as_str().is_some_and(|x| x.eq_ignore_ascii_case(c) || (c == "op" && x == "optimism"))))
        .filter(|g| g["weight"].as_f64().unwrap_or(0.0) >= min_pool && g["partial"] != true)
        .filter(|g| !steady_only || steady(g))
        .map(|g| G { pay: g["feesUsdPerDay"].as_f64().unwrap_or(0.0) + g["incentivesUsdPerDay"].as_f64().unwrap_or(0.0), weight: g["weight"].as_f64().unwrap_or(0.0), v: g.clone() })
        .filter(|g| g.pay > 0.0)
        .collect();
    if gs.is_empty() {
        return Err(ToolError("No pools pass these filters right now.".into()));
    }
    gs.sort_by(|x, y| earn(y.pay, y.weight, amount).total_cmp(&earn(x.pay, x.weight, amount)));
    // Split: 5% steps, each to the pool where it adds the most (dilution included), across at most three pools.
    let top: Vec<&G> = gs.iter().take(12).collect();
    let mut alloc = vec![0.0f64; top.len()];
    let step = amount / 20.0;
    for _ in 0..20 {
        let used = alloc.iter().filter(|x| **x > 0.0).count();
        let best = (0..top.len())
            .filter(|i| alloc[*i] > 0.0 || used < 3)
            .max_by(|i, j| {
                let gain = |k: usize| earn(top[k].pay, top[k].weight, alloc[k] + step) - earn(top[k].pay, top[k].weight, alloc[k]);
                gain(*i).total_cmp(&gain(*j))
            })
            .unwrap_or(0);
        alloc[best] += step;
    }
    let price = crate::portfolio::prices(http, &[(8453, AERO_BASE.to_string())]).await.get(&(8453, AERO_BASE.to_string())).copied();
    let value = price.map(|p| p * amount);
    let row = |g: &G, amt: f64| {
        let day = earn(g.pay, g.weight, amt);
        json!({
            "chain": g.v["chain"], "pair": format!("{}-{}", g.v["symbol0"].as_str().unwrap_or("?"), g.v["symbol1"].as_str().unwrap_or("?")), "kind": g.v["kind"],
            "pool": g.v["pool"], "gauge": g.v["gauge"],
            "poolPaysUsdPerDay": (g.pay * 100.0).round() / 100.0, "feesUsdPerDay": (g.v["feesUsdPerDay"].as_f64().unwrap_or(0.0) * 100.0).round() / 100.0, "incentivesUsdPerDay": (g.v["incentivesUsdPerDay"].as_f64().unwrap_or(0.0) * 100.0).round() / 100.0,
            "saeroAllocatedNow": g.weight.round(),
            "yoursUsdPerDay": (day * 100.0).round() / 100.0,
            "aprPct": price.filter(|p| *p > 0.0 && amt > 0.0).map(|p| (day * 365.0 / (amt * p) * 10000.0).round() / 100.0),
            "steady": steady(&g.v), "steadyRecord": g.v["steady"],
        })
    };
    let plan: Vec<Value> = top.iter().zip(&alloc).filter(|(_, x)| **x > 0.0).map(|(g, x)| { let mut r = row(g, *x); r["allocateSaero"] = json!(x.round()); r["sharePct"] = json!((x / amount * 100.0).round()); r }).collect();
    let plan_day: f64 = top.iter().zip(&alloc).map(|(g, x)| earn(g.pay, g.weight, *x)).sum();
    let n = opt_num(a, "limit")?.unwrap_or(10.0).clamp(1.0, 50.0) as usize;
    Ok(json!({
        "amountSaero": amount.round(), "wallet": wallet, "yourPositions": staked,
        "aeroPriceUsd": price, "valueUsd": value.map(|v| v.round()),
        "plan": { "split": plan, "usdPerDay": (plan_day * 100.0).round() / 100.0, "aprPct": value.filter(|v| *v > 0.0).map(|v| (plan_day * 365.0 / v * 10000.0).round() / 100.0) },
        "ranked": gs.iter().take(n).map(|g| row(g, amount)).collect::<Vec<_>>(),
        "moveCostUsd": data["moveCostUsd"],
        "dataAsOf": data["checkedAt"], "windowHours": data["windowHours"],
        "how": "Allocate on app.aero.xyz/markets/allocate (enter the split). A stake can be moved again about 47 hours after it was last allocated on a network; moving across chains costs the moveCostUsd fee.",
        "notes": [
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
        "description": "Aero rewards: where staked AERO (sAERO) earns the most when allocated to pools on Base, Ethereum, OP Mainnet, Arbitrum, Ink, Robinhood Chain and Arc. For an amount (or a wallet's own sAERO) it ranks pools by what that amount would earn per day after diluting the pool, gives APR, marks steady pools, and recommends a split across up to three pools. Answers \"where should I allocate my AERO\" and \"how do I earn more fees with sAERO\".",
        "inputSchema": { "type": "object", "properties": {
            "amountSaero": { "type": "number", "description": "How much sAERO to place. Leave out to use the wallet's sAERO." },
            "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$" },
            "chain": { "type": "string", "description": "Only this chain: base, ethereum, optimism, arbitrum, ink, robinhood, arc." },
            "steadyOnly": { "type": "boolean", "description": "Only pools that paid steadily over the last week." },
            "minPoolSaero": { "type": "number", "description": "Leave out pools with less sAERO allocated. Default 100000." },
            "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
        } }, "annotations": read })
}
