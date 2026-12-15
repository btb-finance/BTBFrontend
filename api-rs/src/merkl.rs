//! Merkl incentives: who pays extra rewards for which pool, vault, loan or token (most of the yield on chains like
//! Robinhood), and what a wallet has earned and can claim, with the claim built ready to sign.
//! Data: api.merkl.xyz v4. Claims go to Merkl's Distributor, which pays cumulative amounts against a Merkle proof.

use crate::lite::token_chain_id;
use crate::tools::{bad, opt_num, opt_str, ToolError};
use serde_json::{json, Map, Value};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

pub const CHAINS: &[i64] = &[1, 8453, 56, 4663, 42161, 10, 130, 137, 5042, 43114, 59144, 999, 9745];
const DISTRIBUTOR: &str = "0x3Ef3D8bA38EBe18DB133cEc108f4D14CE00Dd9Ae";

#[derive(Clone)]
pub struct Opp {
    pub chain: i64,
    pub address: String,
    pub action: String,
    pub name: String,
    pub protocol: Option<String>,
    pub apr: f64,
    pub tvl: f64,
    pub daily: f64,
    pub rewards: Vec<String>,
    pub restricted: bool,
    pub ends: Option<i64>,
}

static CACHE: LazyLock<Mutex<Option<(Instant, Arc<Vec<Opp>>)>>> = LazyLock::new(Default::default);
static REFRESH_LOCK: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));

/// Every live Merkl campaign on BTB's chains, kept 15 minutes (singleflight so concurrent callers never stampede).
pub async fn opportunities(http: &reqwest::Client) -> Arc<Vec<Opp>> {
    if let Some((at, v)) = CACHE.lock().unwrap().as_ref() && at.elapsed() < Duration::from_mins(15) {
        return v.clone();
    }
    let _guard = REFRESH_LOCK.lock().await;
    if let Some((at, v)) = CACHE.lock().unwrap().as_ref() && at.elapsed() < Duration::from_mins(15) {
        return v.clone();
    }
    let pages = futures::future::join_all(CHAINS.iter().flat_map(|c| (0..4).map(move |p| (*c, p))).map(|(c, page)| async move {
        let url = format!("https://api.merkl.xyz/v4/opportunities?chainId={c}&status=LIVE&items=100&page={page}");
        let rows: Vec<Value> = http.get(url).timeout(Duration::from_secs(12)).send().await.ok()?.json().await.ok()?;
        Some((c, rows))
    }))
    .await;
    let mut out = Vec::new();
    for (c, rows) in pages.into_iter().flatten() {
        for o in rows {
            let apr = o["apr"].as_f64().unwrap_or(0.0);
            if !(apr > 0.0 && apr.is_finite()) {
                continue;
            }
            let id = o["identifier"].as_str().unwrap_or("");
            let addr = if id.starts_with("0x") && id.len() >= 42 { id[..if id.len() == 66 { 66 } else { 42 }].to_lowercase() } else { id.to_lowercase() };
            let name = o["name"].as_str().unwrap_or("").to_string();
            let mut rewards: Vec<String> = Vec::new();
            for b in o["rewardsRecord"]["breakdowns"].as_array().into_iter().flatten() {
                if let Some(s) = b["token"]["symbol"].as_str() && !rewards.iter().any(|x| x == s) {
                    rewards.push(s.to_string());
                }
            }
            out.push(Opp {
                chain: c,
                restricted: id.contains("WHITELIST") || name.to_lowercase().contains("only"),
                address: addr,
                action: o["action"].as_str().unwrap_or("").to_string(),
                protocol: o["protocol"]["name"].as_str().map(String::from),
                apr,
                tvl: o["tvl"].as_f64().unwrap_or(0.0),
                daily: o["dailyRewards"].as_f64().unwrap_or(0.0),
                rewards,
                ends: o["latestCampaignEnd"].as_i64(),
                name,
            });
        }
    }
    let v = Arc::new(out);
    if !v.is_empty() {
        *CACHE.lock().unwrap() = Some((Instant::now(), v.clone()));
        crate::feedgen::bump();
    }
    v
}

/// Live incentives paid for depositing into one contract (a vault, a lending market, a pool).
pub async fn for_address(http: &reqwest::Client, chain: i64, address: &str) -> Vec<Opp> {
    let a = address.to_lowercase();
    opportunities(http).await.iter().filter(|o| o.chain == chain && o.address == a).cloned().collect()
}

fn row(o: &Opp) -> Value {
    json!({
        "chainId": o.chain, "chain": crate::tokens::chain_name(o.chain), "what": o.name, "action": o.action, "protocol": o.protocol,
        "address": o.address, "rewardAprPct": crate::pools::num((o.apr * 100.0).round() / 100.0), "rewards": o.rewards,
        "tvlUsd": crate::pools::num(o.tvl.round()), "dailyRewardsUsd": crate::pools::num(o.daily.round()),
        "restricted": o.restricted.then_some("Only some users qualify (a whitelist, e.g. Robinhood users): check before counting on it."),
        "endsAt": o.ends.and_then(|e| chrono::DateTime::from_timestamp(e, 0)).map(|d| d.format("%Y-%m-%d").to_string()),
    })
}

/// merkl_incentives: live reward campaigns, filtered by chain, text and size.
pub async fn incentives(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let chain = match opt_str(a, "chain")? {
        Some(c) => Some(token_chain_id(&c).ok_or_else(|| ToolError(format!("Unknown chain \"{c}\".")))?),
        None => None,
    };
    let q = opt_str(a, "search")?.map(|s| s.to_lowercase());
    let min_tvl = opt_num(a, "minTvlUsd")?.unwrap_or(10_000.0);
    let n = opt_num(a, "limit")?.unwrap_or(25.0).clamp(1.0, 100.0) as usize;
    let all = opportunities(http).await;
    let mut hits: Vec<&Opp> = all
        .iter()
        .filter(|o| chain.is_none_or(|c| o.chain == c) && o.tvl >= min_tvl)
        .filter(|o| q.as_ref().is_none_or(|q| q.split_whitespace().all(|w| format!("{} {} {}", o.name, o.protocol.clone().unwrap_or_default(), o.rewards.join(" ")).to_lowercase().contains(w))))
        .collect();
    hits.sort_by(|x, y| y.apr.total_cmp(&x.apr));
    let total = hits.len();
    Ok(json!({
        "matches": total,
        "campaigns": hits.iter().take(n).map(|o| row(o)).collect::<Vec<_>>(),
        "notes": [
            "Rewards are paid by the campaign's sponsor on top of the base yield, in the reward tokens listed, and end on endsAt unless renewed.",
            "rewardAprPct is Merkl's estimate at today's prices and TVL: it falls as more money joins.",
            "Earned rewards are claimed with build_merkl_claim. Not financial advice.",
        ],
    }))
}

struct Claimable {
    token: String,
    symbol: String,
    decimals: u32,
    price: f64,
    amount: u128,
    claimed: u128,
    pending: u128,
    proofs: Vec<String>,
}

async fn claimable(http: &reqwest::Client, wallet: &str, chain: i64) -> Vec<Claimable> {
    let url = format!("https://api.merkl.xyz/v4/users/{wallet}/rewards?chainId={chain}");
    let Ok(r) = http.get(url).timeout(Duration::from_secs(12)).send().await else { return vec![] };
    let Ok(v) = r.json::<Value>().await else { return vec![] };
    let mut out = Vec::new();
    for c in v.as_array().into_iter().flatten() {
        for r in c["rewards"].as_array().into_iter().flatten() {
            let u = |k: &str| r[k].as_str().and_then(|s| s.parse::<u128>().ok()).unwrap_or(0);
            out.push(Claimable {
                token: r["token"]["address"].as_str().unwrap_or("").to_string(),
                symbol: r["token"]["symbol"].as_str().unwrap_or("?").to_string(),
                decimals: r["token"]["decimals"].as_u64().unwrap_or(18) as u32,
                price: r["token"]["price"].as_f64().unwrap_or(0.0),
                amount: u("amount"),
                claimed: u("claimed"),
                pending: u("pending"),
                proofs: r["proofs"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(String::from)).collect(),
            });
        }
    }
    out
}

/// What a wallet has earned on Merkl on every chain: claimable now, and pending (earned, not yet in a claim root).
pub async fn wallet_rewards(http: &reqwest::Client, wallet: &str) -> Value {
    let per = futures::future::join_all(CHAINS.iter().map(|c| async move { (*c, claimable(http, wallet, *c).await) })).await;
    let mut rows = Vec::new();
    let mut total = 0.0;
    for (c, list) in per {
        for r in list {
            let now = r.amount.saturating_sub(r.claimed);
            if now == 0 && r.pending == 0 {
                continue;
            }
            let f = |x: u128| x as f64 / 10f64.powi(r.decimals as i32);
            let usd = f(now) * r.price;
            total += usd;
            rows.push(json!({ "chainId": c, "chain": crate::tokens::chain_name(c), "token": r.symbol, "tokenAddress": r.token,
                "claimable": crate::lite::format_units(&now.to_string(), r.decimals as usize), "claimableUsd": crate::pools::num((usd * 100.0).round() / 100.0),
                "pending": crate::lite::format_units(&r.pending.to_string(), r.decimals as usize) }));
        }
    }
    json!({ "wallet": wallet, "claimableUsd": crate::pools::num((total * 100.0).round() / 100.0), "rewards": rows })
}

/// build_merkl_claim: one transaction claiming every Merkl reward the wallet can claim on a chain.
pub async fn build_claim(a: &Map<String, Value>, http: &reqwest::Client) -> Result<Value, ToolError> {
    let wallet = opt_str(a, "wallet")?.ok_or_else(|| bad("wallet is required"))?;
    if !(wallet.len() == 42 && wallet.starts_with("0x")) {
        return Err(bad("wallet must be a 0x address."));
    }
    let Some(chain_in) = opt_str(a, "chain")? else {
        let r = wallet_rewards(http, &wallet).await;
        return Ok(json!({ "wallet": wallet, "overview": r, "next": "Call again with chain to build the claim for that chain (one transaction per chain)." }));
    };
    let chain = token_chain_id(&chain_in).ok_or_else(|| ToolError(format!("Unknown chain \"{chain_in}\".")))?;
    let list: Vec<Claimable> = claimable(http, &wallet, chain).await.into_iter().filter(|r| r.amount > r.claimed && !r.proofs.is_empty()).collect();
    if list.is_empty() {
        return Err(ToolError(format!("Nothing to claim on Merkl on {} for this wallet right now (rewards still pending are claimable after Merkl's next update, usually within hours).", crate::tokens::chain_name(chain))));
    }
    use alloy_dyn_abi::{DynSolValue, JsonAbiExt};
    use alloy_primitives::{Address, B256, U256};
    let w: Address = wallet.parse().map_err(|_| bad("wallet must be a 0x address."))?;
    let f = alloy_json_abi::Function::parse("function claim(address[] users, address[] tokens, uint256[] amounts, bytes32[][] proofs)").map_err(|e| ToolError(e.to_string()))?;
    let addrs = |x: Vec<Address>| DynSolValue::Array(x.into_iter().map(DynSolValue::Address).collect());
    let args = vec![
        addrs(list.iter().map(|_| w).collect()),
        addrs(list.iter().filter_map(|r| r.token.parse().ok()).collect()),
        DynSolValue::Array(list.iter().map(|r| DynSolValue::Uint(U256::from(r.amount), 256)).collect()),
        DynSolValue::Array(list.iter().map(|r| DynSolValue::Array(r.proofs.iter().filter_map(|p| p.parse::<B256>().ok()).map(|b| DynSolValue::FixedBytes(b, 32)).collect())).collect()),
    ];
    let data = format!("0x{}", f.abi_encode_input(&args).map_err(|e| ToolError(e.to_string()))?.iter().map(|b| format!("{b:02x}")).collect::<String>());
    let items: Vec<Value> = list
        .iter()
        .map(|r| {
            let now = r.amount - r.claimed;
            json!({ "token": r.symbol, "amount": crate::lite::format_units(&now.to_string(), r.decimals as usize), "usd": crate::pools::num(((now as f64 / 10f64.powi(r.decimals as i32)) * r.price * 100.0).round() / 100.0) })
        })
        .collect();
    let total: f64 = items.iter().filter_map(|i| i["usd"].as_f64()).sum();
    let label = format!("Claim Merkl rewards: {}", items.iter().map(|i| format!("{} {}", i["amount"].as_str().unwrap_or(""), i["token"].as_str().unwrap_or(""))).collect::<Vec<_>>().join(", "));
    let sims = crate::sim::steps(http, chain, &wallet, &[crate::sim::Step { to: DISTRIBUTOR, data: &data, value: 0 }]).await;
    let r = json!({
        "chainId": chain, "wallet": wallet, "claim": items, "claimUsd": crate::pools::num((total * 100.0).round() / 100.0),
        "simulation": crate::sim::summary(&sims),
        "transactions": [{ "step": 1, "label": label, "chainId": chain, "from": wallet.to_lowercase(), "to": DISTRIBUTOR, "data": data, "value": "0x0" }],
        "btbFee": "None: claiming through BTB is free.",
        "notes": ["Merkl's Distributor pays the rewards straight to the wallet. Nothing was signed or sent."],
    });
    Ok(crate::signlink::with_sign_link(r, &format!("Claim ${} of Merkl rewards", crate::pools::num_text((total * 100.0).round() / 100.0)), &wallet, &[Some(sims[0].clone())], None))
}

pub fn definitions(read: &Value, write: &Value) -> Vec<Value> {
    vec![
        json!({ "name": "merkl_incentives", "title": "Reward campaigns (Merkl)",
            "description": "Live Merkl reward campaigns: extra rewards sponsors pay for providing liquidity to a pool, lending, holding or looping a token, by chain, with the reward APR, reward tokens, TVL, end date and whether only some users qualify. Answers \"which pools pay rewards on Robinhood Chain\", \"what does the Spiral loop pay\", \"is there an incentive on USDG\".",
            "inputSchema": { "type": "object", "properties": {
                "chain": { "type": "string", "description": "Chain name or id, e.g. \"robinhood\", \"base\". Omit for all." },
                "search": { "type": "string", "description": "Words in the campaign, protocol or reward token, e.g. \"USDG\", \"SPY\", \"morpho\"." },
                "minTvlUsd": { "type": "number", "description": "Default 10000." },
                "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
            } }, "annotations": read }),
        json!({ "name": "build_merkl_claim", "title": "Claim Merkl rewards (unsigned)",
            "description": "What a wallet has earned in Merkl rewards on every chain (claimable and pending, in USD), and with chain, one unsigned transaction to the Merkl Distributor claiming all of it there, with a dry run and a signLink. Free.",
            "inputSchema": { "type": "object", "properties": {
                "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$" },
                "chain": { "type": "string", "description": "Chain to claim on. Omit to see what is claimable everywhere." }
            }, "required": ["wallet"] }, "annotations": write }),
    ]
}
