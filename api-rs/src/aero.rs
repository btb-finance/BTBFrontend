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

// ── build_aero_allocate: allocate an sAERO position (or return it to idle), signed in the person's wallet ──────────

const ESCROW: &str = "0xbf7977e1521e9a3032bf7243ee4712f311f13915";
const ROOT_VOTER: &str = "0x49d7d4f17ec56ef8fa04e464af5d1a4942cc31e6";
const MAX_GAUGES: usize = 20;

fn sel(sig: &str) -> String {
    alloy_primitives::hex::encode(&alloy_primitives::keccak256(sig.as_bytes())[..4])
}
fn w(a: &str) -> String {
    format!("{:0>64}", a.trim_start_matches("0x").to_lowercase())
}
fn u(n: u64) -> String {
    format!("{n:064x}")
}
async fn base_call(http: &reqwest::Client, to: &str, data: String) -> Option<alloy_primitives::U256> {
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_call", "params": [{ "to": to, "data": format!("0x{data}") }, "latest"] });
    let v = crate::rpcpool::post(http, 8453, &body, Duration::from_secs(10)).await.ok()?;
    let s = v["result"].as_str()?.trim_start_matches("0x");
    alloy_primitives::U256::from_str_radix(s.get(..64)?, 16).ok()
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
    let n = base_call(http, ESCROW, format!("{}{}", sel("balanceOf(address)"), w(&wallet))).await.unwrap_or_default().to::<u64>();
    if n == 0 {
        return Err(ToolError("This wallet holds no sAERO position on Base. Stake AERO on app.aero.xyz first.".into()));
    }
    let mut ids = Vec::new();
    for i in 0..n.min(20) {
        if let Some(id) = base_call(http, ESCROW, format!("{}{}{}", sel("tokenOfOwnerByIndex(address,uint256)"), w(&wallet), u(i))).await {
            ids.push(id);
        }
    }
    let want = a.get("tokenId").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
    let id = match want {
        Some(t) => *ids.iter().find(|x| x.to::<u64>() == t).ok_or_else(|| ToolError(format!("This wallet does not hold sAERO #{t}. It holds {}.", ids.iter().map(|x| format!("#{x}")).collect::<Vec<_>>().join(", "))))?,
        None => ids[0],
    };
    let idw = format!("{id:064x}");
    let (idle, on_base) = futures::join!(
        base_call(http, ROOT_VOTER, format!("{}{idw}{}", sel("allocationChainAmounts(uint256,uint256)"), u(0))),
        base_call(http, ROOT_VOTER, format!("{}{idw}{}", sel("allocationChainAmounts(uint256,uint256)"), u(8453))),
    );
    let (idle, on_base) = (idle.unwrap_or_default().to::<u128>(), on_base.unwrap_or_default().to::<u128>());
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
            Some(list) => list.iter().filter_map(|x| Some((x["gauge"].as_str()?.to_lowercase(), x["pct"].as_f64()?))).collect(),
            None => {
                let mut pa = Map::new();
                pa.insert("amountSaero".into(), json!(total as f64 / 1e18));
                pa.insert("chain".into(), json!("base"));
                let plan = aero_allocate(&pa, http).await?;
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
        "chainId": 8453, "wallet": wallet, "tokenId": id.to_string(), "positions": ids.iter().map(|x| x.to_string()).collect::<Vec<_>>(),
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
            "tokenId": { "type": "integer", "description": "Which position; default the first." },
            "split": { "type": "array", "description": "Optional [{gauge, pct}] on Base; pct adds up to 100 or less (the rest stays idle).", "items": { "type": "object", "properties": { "gauge": { "type": "string" }, "pct": { "type": "number" } } } },
            "returnToIdle": { "type": "boolean", "description": "Take everything on Base back to idle instead." } }, "required": ["wallet"], "additionalProperties": false },
        "annotations": { "readOnlyHint": true, "openWorldHint": true },
    })
}
