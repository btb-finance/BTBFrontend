//! Auto-management tools (what a wallet has under BTB auto-management, what it costs, how to turn it on) and the one-token
//! zap into a liquidity position. What an owner signs to start or stop it is in src/autostart.rs. These were the last tools the old app answered; the stored data is read from Convex,
//! which stays for now.

use crate::signlink::with_sign_link;
use crate::tools::{bad, opt_str, Ctx, ToolError};
use serde_json::{json, Map, Value};

use crate::btbbal::{BTB_USD, FREE_ACTIONS};
const INTERVALS: [u64; 6] = [5, 15, 30, 60, 240, 1440];
/// What one rebalance costs in USD, per chain.
const REBALANCE_USD: [(i64, &str, f64); 2] = [(8453, "Base", 0.1), (4663, "Robinhood Chain", 0.5)];
/// The wallet's own tolerance on the swap rate: covers slippage and the price moving before signing.
const RATE_MARGIN: f64 = 0.015;

pub(crate) fn interval_label(min: u64) -> String {
    if min < 60 { format!("{min} min") } else if min < 1440 { format!("{} h", min / 60) } else { format!("{} day", min / 1440) }
}

fn daily_check_btb(min: u64) -> u64 {
    (1440.0 / min as f64).round() as u64
}

fn rebalance_btb(usd: f64) -> u64 {
    (usd / BTB_USD).round() as u64
}

fn is_addr(a: &str) -> bool {
    a.len() == 42 && a.starts_with("0x") && a[2..].chars().all(|c| c.is_ascii_hexdigit())
}

/// Convex answers every number as a float; whole ones are shown as integers (8453, not 8453.0).
fn tidy(v: &mut Value) {
    match v {
        Value::Number(n) => {
            if let Some(f) = n.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 9e15 && !n.is_i64() && !n.is_u64()) {
                *v = json!(f as i64);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(tidy),
        Value::Object(m) => m.values_mut().for_each(tidy),
        _ => {}
    }
}

fn iso(ms: &Value) -> Value {
    match ms.as_i64().or_else(|| ms.as_f64().map(|x| x as i64)).filter(|t| *t > 0).and_then(chrono::DateTime::<chrono::Utc>::from_timestamp_millis) {
        Some(d) => json!(d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
        None => Value::Null,
    }
}

/// Where an owner sees and changes it: this site.
pub(crate) fn manage_link() -> String {
    format!("{}/portfolio/auto", std::env::var("PUBLIC_URL").unwrap_or_else(|_| "https://mcp.btb.finance".into()).trim_end_matches('/'))
}
/// `auto_manage_status`: the positions a wallet has under auto-management.
pub async fn status(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let address = opt_str(a, "address")?.ok_or_else(|| bad("address is required"))?;
    if !is_addr(address.trim()) {
        return Err(bad("address must be a 0x wallet address."));
    }
    let address = address.trim().to_lowercase();
    // The jobs live in this server's database; one without it says so instead of guessing.
    let kept = crate::autolp::jobs_of(&address).await;
    let here = kept.is_some();
    let jobs = kept.unwrap_or_default();
    let have = if here { crate::autolp::balance_of(ctx.http, ctx.convex, &address).await } else { None };
    let (free, btb) = (json!(have.map(|b| b.0)), json!(have.map(|b| b.1)));
    // Asked for by the page: what the chain says now, and which positions could be started.
    let flag = |k: &str| a.get(k).is_some_and(|v| v == true || v.as_str() == Some("true"));
    let (now, wallets, can_start) = futures::join!(
        async { if flag("live") { crate::autostart::in_range(ctx.http, &jobs).await } else { vec![] } },
        async { if flag("live") { crate::autostart::wallets(ctx.http, &address, &jobs).await } else { vec![] } },
        async { if flag("canStart") { crate::autostart::can_start(ctx, &address, &jobs).await } else { vec![] } },
    );
    let positions: Vec<Value> = jobs
        .iter()
        .enumerate()
        .map(|(i, j)| {
            let in_range = now.get(i).copied().flatten();
            let (state, tone) = crate::autostart::state(j, in_range);
            let every = j["intervalMin"].as_u64().unwrap_or(60);
            let spent = j["spentBtb"].as_f64().map(|b| b * BTB_USD);
            let over = spent.zip(j["valueUsd"].as_f64()).filter(|(s, v)| s >= v).map(|(s, v)| format!("Managing this position has cost about ${s:.2}; it is worth about ${v:.2}. Consider pausing it, a wider range or closing it."));
            json!({
                "id": j["id"], "label": j["label"], "chainId": j["chainId"], "tokenId": j["tokenId"], "positionManager": j["positionManager"], "staked": j["gauge"].as_str().map(|g| !g.is_empty()).unwrap_or(false),
                "active": j["active"], "status": j["status"], "note": j["note"], "lastInRange": j["lastInRange"],
                "checkEvery": interval_label(every), "checkBtbPerDay": daily_check_btb(every),
                "lastCheckedAt": iso(&j["lastCheckedAt"]), "lastRebalancedAt": iso(&j["lastRebalancedAt"]), "nextCheckAt": iso(&j["nextCheckAt"]),
                "checks": j["checks"], "rebalances": j["rebalances"], "compound": j["compound"], "compounds": j["compounds"], "spentBtb": j["spentBtb"], "rebalanceBtb": j["rebalanceBtb"],
                "spentUsd": spent.map(|s| (s * 100.0).round() / 100.0), "valueUsd": j["valueUsd"].as_f64().map(|v| (v * 100.0).round() / 100.0), "costWarning": over,
                "intervalMin": every, "state": state, "tone": tone, "inRangeNow": in_range, "smartWallet": j["wallet"],
            })
        })
        .collect();
    let note = if !here { "Auto-managed positions are not available on this server right now." } else if jobs.is_empty() { "No auto-managed positions. See auto_manage_setup." } else { "Pause, stop or change it at manageLink after signing in with the wallet." };
    let mut out = json!({ "address": address, "btbBalance": btb, "freeActionsLeft": free, "positions": positions, "manageLink": manage_link(), "note": note });
    out["topUp"] = crate::btbbal::accepted();
    if flag("live") {
        out["smartWallets"] = json!(wallets);
    }
    if flag("canStart") {
        out["canStart"] = json!(can_start);
    }
    tidy(&mut out);
    Ok(out)
}

/// `auto_manage_setup`: how it works, what it costs, and where to turn it on.
pub fn setup(a: &Map<String, Value>) -> Result<Value, ToolError> {
    let want = opt_str(a, "chain")?.map(|c| c.to_lowercase().replace([' ', '-', '_'], ""));
    let chains: Vec<Value> = REBALANCE_USD
        .iter()
        .filter(|(_, name, _)| want.as_ref().map(|w| name.to_lowercase().replace(' ', "") == *w || w.starts_with(&name.to_lowercase().replace(' ', "")[..4.min(name.len())])).unwrap_or(true))
        .map(|(id, name, usd)| json!({ "chainId": id, "chain": name, "rebalanceUsd": usd, "rebalanceBtb": rebalance_btb(*usd), "compoundBtb": rebalance_btb(*usd), "compoundMinUsd": crate::autolp::plan::compound_min_usd(*id), "positionManagers": crate::autostart::managers(*id) }))
        .collect();
    let chains_v = if chains.is_empty() { json!(format!("Auto-management runs on Base and Robinhood Chain; not on {}.", opt_str(a, "chain")?.unwrap_or_default())) } else { json!(chains) };
    Ok(json!({
        "what": "The position sits in a BTB smart wallet that you own. The BTB agent checks it on your schedule; when price leaves the range it moves the liquidity to a new range around the current price, and it can compound earned fees. The agent can only run the wallet's approved actions (rebalance, compound, stake) and only ever sends tokens back to you; withdrawing is yours alone.",
        "chains": chains_v,
        "checks": { "btbPerCheck": 1, "intervals": INTERVALS.iter().map(|m| json!({ "every": interval_label(*m), "btbPerDay": daily_check_btb(*m) })).collect::<Vec<_>>() },
        "freeTrial": format!("The first {FREE_ACTIONS} rebalances and compounds per owner are free, and checks are free while any are left."),
        "btbUsd": BTB_USD,
        "steps": ["Open the link and connect your wallet.", "Pick a position (or add one first with add_liquidity_link) and choose Start.", "Pick the check interval and whether to compound fees, then sign the wallet setup in your wallet.", "Check on it any time with auto_manage_status."],
        "link": manage_link(),
        "build": "build_auto_manage",
    }))
}

fn fmt6(n: f64) -> String {
    let s = format!("{:.6}", (n * 1e6).floor() / 1e6);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn num_of(v: &Value) -> f64 {
    v.as_str().map(|s| s.replace(',', "")).and_then(|s| s.parse().ok()).or_else(|| v.as_f64()).unwrap_or(0.0)
}

/// The two deposit sides of an add liquidity result: (symbol, address, amount).
fn sides(d: &Value) -> Vec<(String, String, f64)> {
    d["deposit"].as_object().map(|m| m.iter().map(|(sym, v)| (sym.clone(), v["address"].as_str().unwrap_or("").to_string(), num_of(&v["amount"]))).collect()).unwrap_or_default()
}

/// `build_zap_liquidity`: open a position from one token. The right share is swapped into the pool's other token first, both
/// built as one list of steps. The split comes from the deposit math for the range and a live swap rate with a margin.
pub async fn zap(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let wallet = opt_str(a, "wallet")?.ok_or_else(|| bad("wallet is required"))?;
    let token = opt_str(a, "token")?.ok_or_else(|| bad("token is required: the token you hold and want to start from"))?;
    let amount = opt_str(a, "amount")?.ok_or_else(|| bad("amount is required"))?;
    let total: f64 = amount.parse().map_err(|_| bad("amount must be a number."))?;
    if !(total > 0.0) {
        return Err(bad("amount must be above zero."));
    }
    let with = |amount: String, token: &str| -> Map<String, Value> {
        let mut m = a.clone();
        m.insert("amount".into(), json!(amount));
        m.insert("token".into(), json!(token));
        m
    };
    // 1. Try probing with the user's token directly (fast path when it's already one of the pool's two tokens).
    let probe_direct = crate::builders::build_add_liquidity(&with(amount.clone(), &token), ctx).await;
    let (probe, third_token) = match probe_direct {
        Ok(p) => (p, false),
        Err(direct_err) => {
            // Check if the user is zapping from a 3rd token on the same chain (e.g. USDC into a WETH/CPANC pool).
            let ql = opt_str(a, "pool")?.unwrap_or_default().trim().to_lowercase();
            let pool_meta = ctx.snap.pools.iter().find(|p| crate::pools::pool_key(p).to_lowercase() == ql || p.id.eq_ignore_ascii_case(&ql));
            let tok0 = pool_meta
                .and_then(|p| p.underlying_tokens.as_ref().and_then(|ts| ts.first()).cloned())
                .or_else(|| pool_meta.and_then(|p| p.pair.split(['-', '/']).next().map(String::from)));
            match tok0 {
                Some(t0) => {
                    let p0 = match crate::builders::build_add_liquidity(&with("1".into(), &t0), ctx).await {
                        Ok(p) => p,
                        // A range on the other token's side only takes that one.
                        Err(_) => {
                            let t1 = pool_meta.and_then(|p| p.underlying_tokens.as_ref().and_then(|ts| ts.get(1)).cloned().or_else(|| p.pair.split(['-', '/']).nth(1).map(String::from)));
                            let Some(t1) = t1 else { return Err(direct_err) };
                            crate::builders::build_add_liquidity(&with("1".into(), &t1), ctx).await.map_err(|_| direct_err)?
                        }
                    };
                    (p0, true)
                }
                None => return Err(direct_err),
            }
        }
    };
    let s = sides(&probe);
    if s.len() != 2 {
        return Err(ToolError("Could not read the deposit sides of this pool.".into()));
    }
    let chain = probe["chainId"].as_i64().unwrap_or(0).to_string();

    // 3rd-token same-chain zap: split `token` into both pool tokens (s[0] and s[1]), then deposit.
    if third_token {
        let swap_from_third = |tok_out: &str, amt: f64| -> Map<String, Value> {
            let mut m = Map::new();
            for (k, v) in [("chain", json!(chain)), ("tokenIn", json!(token)), ("tokenOut", json!(tok_out)), ("amount", json!(fmt6(amt))), ("wallet", json!(wallet))] {
                m.insert(k.into(), v);
            }
            if let Some(b) = a.get("slippageBps") {
                m.insert("slippageBps".into(), b.clone());
            }
            m
        };
        let ratio = if s[0].2 > 0.0 { s[1].2 / s[0].2 } else { 0.0 };
        let (txs, swap_desc, sim0, warns, deposit) = if !(ratio > 0.0) {
            let only = if s[0].2 > 0.0 { &s[0] } else { &s[1] };
            let sw = crate::builders::build_swap(&swap_from_third(&only.1, total), ctx).await?;
            let out0 = num_of(&sw["quote"]["amountOut"]) * (1.0 - RATE_MARGIN);
            if !(out0 > 0.0) {
                return Err(ToolError(format!("No swap route from {token} to {} on this chain.", only.0)));
            }
            let dep = crate::builders::build_add_liquidity(&with(fmt6(out0), &only.1), ctx).await?;
            let mut txs: Vec<Value> = sw["transactions"].as_array().cloned().unwrap_or_default();
            txs.extend(dep["transactions"].as_array().cloned().unwrap_or_default());
            (txs, format!("{amount} {token} for about {} {}", sw["quote"]["amountOut"].as_str().unwrap_or(""), only.0), sw["simulation"].clone(), sw["warnings"].clone(), dep)
        } else {
            let qa0 = swap_from_third(&s[0].1, total / 2.0);
            let qa1 = swap_from_third(&s[1].1, total / 2.0);
            let (q0, q1) = futures::join!(
                crate::builders::build_swap(&qa0, ctx),
                crate::builders::build_swap(&qa1, ctx),
            );
            let q0 = q0?;
            let q1 = q1?;
            let p0 = num_of(&q0["quote"]["amountOut"]) / (total / 2.0);
            let p1 = num_of(&q1["quote"]["amountOut"]) / (total / 2.0);
            if !(p0 > 0.0) || !(p1 > 0.0) {
                return Err(ToolError(format!("No swap routes from {token} to {} and {} on this chain.", s[0].0, s[1].0)));
            }
            let amt0 = total * p1 / (p1 + p0 * ratio);
            let amt1 = total - amt0;
            let sa0 = swap_from_third(&s[0].1, amt0);
            let sa1 = swap_from_third(&s[1].1, amt1);
            let (sw0, sw1) = futures::join!(
                crate::builders::build_swap(&sa0, ctx),
                crate::builders::build_swap(&sa1, ctx),
            );
            let sw0 = sw0?;
            let sw1 = sw1?;
            let out0 = num_of(&sw0["quote"]["amountOut"]) * (1.0 - RATE_MARGIN);
            let dep = crate::builders::build_add_liquidity(&with(fmt6(out0), &s[0].1), ctx).await?;
            let mut txs: Vec<Value> = sw0["transactions"].as_array().cloned().unwrap_or_default();
            txs.extend(sw1["transactions"].as_array().cloned().unwrap_or_default());
            txs.extend(dep["transactions"].as_array().cloned().unwrap_or_default());
            let desc = format!("{} {token} -> {} {} and {} {token} -> {} {}", fmt6(amt0), sw0["quote"]["amountOut"].as_str().unwrap_or(""), s[0].0, fmt6(amt1), sw1["quote"]["amountOut"].as_str().unwrap_or(""), s[1].0);
            (txs, desc, sw0["simulation"].clone(), sw0["warnings"].clone(), dep)
        };
        let mut txs = txs;
        for (i, t) in txs.iter_mut().enumerate() {
            t["step"] = json!(i + 1);
        }
        let n = txs.len();
        let sims: Vec<Option<Value>> = (0..n).map(|i| if i == 0 { Some(sim0.clone()) } else { Some(json!({ "status": "skipped", "reason": "Runs once the previous swap/approval steps are on chain." })) }).collect();
        let mut r = json!({
            "pool": deposit["pool"], "pair": deposit["pair"], "dex": deposit["dex"], "chainId": deposit["chainId"], "wallet": wallet,
            "zap": { "from": format!("{amount} {token}"), "swap": swap_desc, "deposit": deposit["deposit"] },
            "range": deposit["range"], "simulation": sim0, "warnings": warns, "transactions": txs, "afterwards": deposit["afterwards"],
            "notes": ["Sign the steps in order: swaps first, then approvals and the LP deposit.", "Nothing was signed or sent. Not financial advice."],
        });
        let sim_status = sim0["status"].as_str().unwrap_or("");
        if sim_status == "skipped" || sim_status == "reverted" || sim_status == "failed" {
            r["signLinkWithheld"] = json!(sim0["reason"].as_str().unwrap_or("The swap dry run did not pass, so no sign link was made."));
            return Ok(r);
        }
        let title = format!("Zap {} into {}", token, deposit["pair"].as_str().unwrap_or("pool"));
        return Ok(with_sign_link(r, &title, &wallet, &sims, None));
    }

    let want = token.trim().to_lowercase();
    // Paid with the chain's own coin: the wrapped side, swapped from and deposited as the coin.
    let coin = s.iter().position(|x| probe["deposit"][&x.0]["paidWithNative"] == json!(true));
    let mi = coin.unwrap_or(if want == s[0].1.to_lowercase() || want == s[0].0.to_lowercase() { 0 } else { 1 });
    let native = coin.map(|i| (probe["deposit"][&s[i].0]["nativeSymbol"].as_str().unwrap_or("ETH").to_string(), "ETH".to_string(), s[i].2));
    let (mine, other) = (native.as_ref().unwrap_or(&s[mi]), &s[1 - mi]);
    let other_per_mine = other.2 / total;
    if !(other_per_mine > 0.0) {
        let mut r = probe.clone();
        r["zap"] = json!({ "swapped": null, "note": "The range only takes this token: deposited as is, no swap." });
        return Ok(r);
    }
    let swap_args = |amt: f64| -> Map<String, Value> {
        let mut m = Map::new();
        for (k, v) in [("chain", json!(chain)), ("tokenIn", json!(mine.1)), ("tokenOut", json!(other.1)), ("amount", json!(fmt6(amt))), ("wallet", json!(wallet))] {
            m.insert(k.into(), v);
        }
        if let Some(b) = a.get("slippageBps") {
            m.insert("slippageBps".into(), b.clone());
        }
        m
    };
    // 2. A live rate for the swap: half the amount as a sample, with a margin.
    let sample = crate::builders::build_swap(&swap_args(total / 2.0), ctx).await?;
    let rate = num_of(&sample["quote"]["amountOut"]) / (total / 2.0) * (1.0 - RATE_MARGIN);
    if !(rate > 0.0) {
        return Err(ToolError(format!("No swap route from {} to {} on this chain.", mine.0, other.0)));
    }
    // 3. Keep x, swap the rest: x * otherPerMine = (total - x) * rate.
    let keep = total * rate / (other_per_mine + rate);
    let swap_amount = total - keep;
    let swap = crate::builders::build_swap(&swap_args(swap_amount), ctx).await?;
    let deposit = crate::builders::build_add_liquidity(&with(fmt6(keep), &mine.1), ctx).await?;
    // 4. One list of steps: the swap (with its approval), then the deposit (with its approvals).
    let st: Vec<Value> = swap["transactions"].as_array().cloned().unwrap_or_default();
    let dt: Vec<Value> = deposit["transactions"].as_array().cloned().unwrap_or_default();
    let n_swap = st.len();
    let mut txs: Vec<Value> = st.into_iter().chain(dt).collect();
    for (i, t) in txs.iter_mut().enumerate() {
        t["step"] = json!(i + 1);
    }
    let ds = sides(&deposit);
    let need_other = ds.iter().find(|x| x.1.eq_ignore_ascii_case(&other.1)).map(|x| x.2).unwrap_or(0.0);
    let swap_out = num_of(&swap["quote"]["amountOut"]);
    let n = txs.len();
    let sims: Vec<Option<Value>> = (0..n)
        .map(|i| if i + 1 == n_swap { Some(swap["simulation"].clone()) } else if i + 1 == n { Some(json!({ "status": "skipped", "reason": "Runs once the swap and approvals before it are on chain." })) } else { None })
        .collect();
    let mut r = json!({
        "pool": deposit["pool"], "pair": deposit["pair"], "dex": deposit["dex"], "chainId": deposit["chainId"], "wallet": wallet,
        "zap": {
            "from": format!("{amount} {}", mine.0),
            "swap": format!("{} {} for about {} {}", fmt6(swap_amount), mine.0, swap["quote"]["amountOut"].as_str().unwrap_or(""), other.0),
            "deposit": deposit["deposit"],
            "leftoverAbout": format!("{:.3} {} (the safety margin, stays in the wallet)", (swap_out - need_other).max(0.0), other.0),
            "swapPriceImpactPct": swap["quote"]["priceImpactPct"],
        },
        "range": deposit["range"],
        "simulation": swap["simulation"],
        "warnings": swap["warnings"],
        "transactions": txs,
        "afterwards": deposit["afterwards"],
        "notes": ["Sign the steps in order: the swap first, then the approvals and the deposit.", "Nothing was signed or sent. Not financial advice."],
    });
    let sim_status = swap["simulation"]["status"].as_str().unwrap_or("");
    if sim_status == "skipped" || sim_status == "reverted" || sim_status == "failed" {
        r["signLinkWithheld"] = json!(swap["simulation"]["reason"].as_str().unwrap_or("The swap dry run did not pass, so no sign link was made."));
        return Ok(r);
    }
    let title = format!("Add liquidity to {} from {}", deposit["pair"].as_str().unwrap_or("the pool"), mine.0);
    Ok(with_sign_link(r, &title, &wallet, &sims, None))
}

/// `smart_lps`: the LPs who stayed in range and beat just holding, across every pool the daily job tracks, best first.
/// The ranking is our own daily scan (rangeyield/smart.rs); pool names and the Add LP link come from the pool snapshot.
pub async fn smart_lps(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let limit = a.get("limit").and_then(|v| v.as_u64()).unwrap_or(40).clamp(1, 100) as usize;
    let skip = a.get("offset").and_then(|v| v.as_f64()).unwrap_or(0.0).max(0.0) as usize;
    let chain = match opt_str(a, "chain")? {
        Some(c) => Some(crate::lite::token_chain_id(&c).ok_or_else(|| bad(format!("Unknown chain \"{c}\".")))?),
        None => None,
    };
    let dex = opt_str(a, "dex")?.map(|d| d.to_lowercase());
    let now_only = a.get("inRangeNow").and_then(|v| v.as_bool()).unwrap_or(false);
    let min_value = a.get("minValueUsd").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let sort = opt_str(a, "sortBy")?.unwrap_or_default();
    let r = crate::rangeyield::smart::top().ok_or_else(|| ToolError("Smart LP data is not available right now.".into()))?;
    let mut rows: Vec<Value> = Vec::new();
    for lp in r["lps"].as_array().into_iter().flatten() {
        let cid = lp["chainId"].as_f64().unwrap_or(0.0) as i64;
        let pool = lp["pool"].as_str().unwrap_or("");
        let Some(p) = ctx.snap.pools.iter().find(|p| p.chain_id.map(|x| x as i64) == Some(cid) && p.id.eq_ignore_ascii_case(pool)) else { continue };
        let owner = lp["owner"].as_str().unwrap_or("");
        let (low, high) = (lp["lowPct"].as_f64().unwrap_or(0.0), lp["highPct"].as_f64().unwrap_or(0.0));
        rows.push(json!({
            "pool": crate::pools::pool_key(p), "pair": p.pair, "dex": p.dex.clone().unwrap_or_else(|| p.project.clone()), "chain": p.chain, "chainId": cid,
            "netPct": lp["netPct"], "netApr": lp["netApr"], "feeAprPct": lp["feeApr"], "lowPct": low, "highPct": high, "days": lp["days"].as_f64().map(|d| d.round()),
            "inRangePct": lp["inRangePct"], "nowInRange": lp["nowInRange"], "valueUsd": lp["valueUsd"],
            "owner": if owner.len() > 10 { format!("{}...{}", &owner[..6], &owner[owner.len() - 4..]) } else { owner.to_string() },
            "halfWidthPct": ((low.abs() + high.abs()) / 2.0 * 10.0).round() / 10.0,
            "canAddOnBtb": crate::pools::addable(p),
            "tokenLogos": crate::pools::token_logos(p), "dexLogo": p.dex_logo,
        }));
    }
    let mut out = smart_lps_pick(rows, chain, dex.as_deref(), now_only, min_value, &sort, skip, limit);
    // Every chain is measured on its own: a list of one chain has that chain's date.
    out["updatedAt"] = iso(chain.map_or(&r["updatedAt"], |c| &r["dates"][c.to_string()]));
    for c in out["chains"].as_array_mut().into_iter().flatten() {
        let id = c["name"].as_str().and_then(crate::lite::rpc_chain_id);
        c["updatedAt"] = id.map_or(Value::Null, |id| iso(&r["dates"][id.to_string()]));
    }
    out["note"] = json!("Smart LPs stayed in range and beat just holding the two tokens. halfWidthPct is a range around the price to copy: pass it as rangePct to build_add_liquidity.");
    tidy(&mut out);
    Ok(out)
}

/// Filter, sort and page the rows; `chains` and `dexes` count the whole list, so a menu can offer every choice.
#[allow(clippy::too_many_arguments)]
fn smart_lps_pick(mut rows: Vec<Value>, chain: Option<i64>, dex: Option<&str>, now_only: bool, min_value: f64, sort: &str, skip: usize, limit: usize) -> Value {
    let tally = |k: &str| {
        let mut n: std::collections::BTreeMap<&str, usize> = Default::default();
        for x in rows.iter().filter_map(|r| r[k].as_str()) {
            *n.entry(x).or_default() += 1;
        }
        let mut l: Vec<_> = n.into_iter().collect();
        l.sort_by_key(|x| std::cmp::Reverse(x.1));
        json!(l.iter().map(|(name, n)| json!({ "name": name, "count": n })).collect::<Vec<_>>())
    };
    let (chains, dexes) = (tally("chain"), tally("dex"));
    let n = |r: &Value, k: &str| r[k].as_f64().unwrap_or(f64::MIN);
    rows.retain(|r| {
        chain.is_none_or(|c| r["chainId"] == c) && dex.is_none_or(|d| r["dex"].as_str().is_some_and(|x| x.to_lowercase() == d)) && (!now_only || r["nowInRange"] == true) && (min_value <= 0.0 || n(r, "valueUsd") >= min_value)
    });
    // The scan's own order is the yearly gain over holding.
    if let Some(k) = match sort { "vsHold" => Some("netPct"), "feeApr" => Some("feeAprPct"), "value" => Some("valueUsd"), "days" => Some("days"), _ => None } {
        rows.sort_by(|a, b| n(b, k).total_cmp(&n(a, k)));
    }
    let matches = rows.len();
    let lps: Vec<Value> = rows.into_iter().skip(skip).take(limit).collect();
    json!({ "count": lps.len(), "matches": matches, "lps": lps, "chains": chains, "dexes": dexes })
}

/// `build_bridge_and_zap`: move funds from any of LI.FI's chains directly into a BTB LP pool.
/// Stage 1 builds the cross-chain bridge (live signLink); Stage 2 gives the exact pre-filled `build_zap_liquidity` call
/// to run once `bridge_status` confirms arrival. If already on the pool's chain, delegates directly to `build_zap_liquidity`.
pub async fn bridge_and_zap(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let from_chain = opt_str(a, "fromChain")?.ok_or_else(|| bad("fromChain is required"))?;
    let token_in = opt_str(a, "tokenIn")?.ok_or_else(|| bad("tokenIn is required"))?;
    let amount = opt_str(a, "amount")?.ok_or_else(|| bad("amount is required"))?;
    let pool_q = opt_str(a, "pool")?.ok_or_else(|| bad("pool is required (e.g. base:0x...)"))?;
    let wallet = opt_str(a, "wallet")?.ok_or_else(|| bad("wallet is required"))?;
    let ql = pool_q.trim().to_lowercase();
    let p = ctx
        .snap
        .pools
        .iter()
        .find(|p| crate::pools::pool_key(p).to_lowercase() == ql || p.id.eq_ignore_ascii_case(&ql))
        .ok_or_else(|| ToolError(format!("Pool \"{pool_q}\" not found. Use top_pools or search_pools for pool keys.")))?;
    let to_chain_id = p.chain_id.map(|x| x as i64).or_else(|| crate::lite::token_chain_id(&p.chain)).ok_or_else(|| ToolError(format!("Unsupported destination chain {}.", p.chain)))?;
    let from_resolved = crate::builders::resolve_lifi_chain(ctx.http, &from_chain).await.ok_or_else(|| ToolError(format!("Unknown source chain \"{from_chain}\".")))?;

    // Prefer a liquid major token (WETH/ETH/USDC/USDT/DAI/WBTC/cbBTC/WBNB/USDG) as bridge destination so LI.FI routes succeed.
    let syms: Vec<&str> = p.pair.split(['-', '/']).collect();
    let majors = ["USDC", "USDT", "WETH", "ETH", "DAI", "WBTC", "CBBTC", "WBNB", "BNB", "USDG", "USDE"];
    let ts = p.underlying_tokens.as_deref().unwrap_or(&[]);
    let target_tok = ts
        .iter()
        .enumerate()
        .find(|(i, _)| syms.get(*i).is_some_and(|sym| majors.iter().any(|m| m.eq_ignore_ascii_case(sym))))
        .or_else(|| ts.first().map(|t| (0, t)))
        .map(|(_, t)| t.clone())
        .ok_or_else(|| ToolError("Pool does not expose underlying token addresses.".into()))?;
    let pool_key = crate::pools::pool_key(p);

    if from_resolved.id == to_chain_id {
        let mut za = Map::new();
        za.insert("pool".into(), json!(pool_key));
        za.insert("wallet".into(), json!(wallet));
        za.insert("token".into(), json!(token_in));
        za.insert("amount".into(), json!(amount));
        if let Some(rp) = a.get("rangePct") {
            za.insert("rangePct".into(), rp.clone());
        }
        if let Some(sb) = a.get("slippageBps") {
            za.insert("slippageBps".into(), sb.clone());
        }
        return zap(&za, ctx).await;
    }

    let mut ba = Map::new();
    ba.insert("fromChain".into(), json!(from_resolved.id.to_string()));
    ba.insert("toChain".into(), json!(to_chain_id.to_string()));
    ba.insert("tokenIn".into(), json!(token_in));
    ba.insert("tokenOut".into(), json!(target_tok));
    ba.insert("amount".into(), json!(amount));
    ba.insert("wallet".into(), json!(wallet));
    if let Some(sb) = a.get("slippageBps") {
        ba.insert("slippageBps".into(), sb.clone());
    }
    let bridge = crate::builders::build_bridge(&ba, ctx).await?;
    let min_recv = bridge["quote"]["receiveAtLeast"]
        .as_str()
        .and_then(|s| s.split_whitespace().next())
        .unwrap_or("0")
        .to_string();

    let mut next_args = json!({
        "pool": pool_key,
        "wallet": wallet,
        "token": target_tok,
        "amount": min_recv,
    });
    if let Some(rp) = a.get("rangePct") {
        next_args["rangePct"] = rp.clone();
    }
    Ok(json!({
        "flow": "bridge_and_zap",
        "targetPool": { "pool": pool_key, "pair": p.pair, "chain": p.chain, "chainId": to_chain_id, "aprPct": crate::pools::round2(crate::pools::headline_apr(p)) },
        "stage1Bridge": bridge,
        "stage2Deposit": {
            "tool": "build_zap_liquidity",
            "when": "Call once bridge_status confirms the source transaction arrived on the destination chain.",
            "args": next_args
        },
        "signLink": bridge.get("signLink").cloned().unwrap_or(Value::Null),
        "signQrUrl": bridge.get("signQrUrl").cloned().unwrap_or(Value::Null),
        "note": "Sign Stage 1 (the bridge) now. Once bridge_status shows done, call Stage 2 (build_zap_liquidity) with the pre-filled args to open the LP position."
    }))
}

pub fn definitions(read: &Value, write: &Value) -> Vec<Value> {
    let addr = json!({ "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$" });
    let mut zap_props = json!({
        "pool": { "type": "string", "description": "Pool key from top_pools or search_pools (\"base:0x...\"), or its address or id." },
        "chain": { "type": "string", "description": "Chain, when pool is a bare address or id." },
        "wallet": addr.clone(),
        "token": { "type": "string", "description": "The token you hold and want to start from: one of the pool's two tokens (address or symbol)." },
        "amount": { "type": "string", "pattern": "^\\d+(\\.\\d+)?$", "description": "Amount of that token in whole units. The right share is swapped into the other token." },
        "rangePct": { "type": "number", "minimum": 0, "maximum": 500, "description": "Half width of the range around the price in %. 0 (or null) = full range. Default 5." },
        "rangeTicks": { "type": "integer", "minimum": 1, "maximum": 1000, "description": "The range as this many of the pool's own price steps around the price, instead of rangePct. 1 is the tightest there is, for stable pairs." },
        "oneSide": { "type": "string", "enum": ["above", "below"], "description": "Deposit one token only: the chosen range is cut at the step closest to the price. above: token0 only (it is sold as the price rises); below: token1 only (it buys as the price falls). It earns nothing until the price moves into the range." },
        "slippageBps": { "type": "integer", "minimum": 1, "maximum": 3000, "description": "Slippage tolerance in bps. Default 50 (500 on Robinhood Chain)." }
    });
    let _ = &mut zap_props;
    vec![
        json!({ "name": "smart_lps", "title": "Smart LPs",
            "description": "The liquidity providers who stayed in range and beat just holding the two tokens, across every pool BTB tracks, best first, with the range they used (percent below and above the price) and how to copy it. Read-only.",
            "inputSchema": { "type": "object", "properties": {
                "chain": { "type": "string", "description": "Only this chain (name or id)." },
                "limit": { "type": "integer", "minimum": 1, "maximum": 100, "description": "How many to return. Default 40." },
                "offset": { "type": "integer", "minimum": 0, "description": "Skip this many, to read the next page (matches is the total)." },
                "dex": { "type": "string", "description": "Only this DEX, as named in the answer's dexes list." },
                "inRangeNow": { "type": "boolean", "description": "Only positions that are in range now." },
                "minValueUsd": { "type": "number", "minimum": 0, "description": "Skip smaller positions." },
                "sortBy": { "type": "string", "enum": ["best", "vsHold", "feeApr", "value", "days"], "description": "best (default): yearly gain over holding. vsHold: gain over holding so far." } } },
            "annotations": read.clone() }),
        json!({ "name": "auto_manage_status", "title": "Auto-managed positions",
            "description": "The LP positions a wallet has under BTB auto-management (automatic range resets and fee compounding): status, last in-range check, rebalances, costs and BTB balance. Read-only, public data.",
            "inputSchema": { "type": "object", "properties": { "address": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$", "description": "The owner wallet address." },
                "live": { "type": "boolean", "description": "Also read the chain now: whether each position is in range (inRangeNow) and the state of the owner's BTB smart wallets." },
                "canStart": { "type": "boolean", "description": "Also list the wallet's positions that could be put under auto-management. Slower." } }, "required": ["address"] },
            "annotations": read.clone() }),
        json!({ "name": "auto_manage_setup", "title": "Turn on auto-management",
            "description": "How BTB auto-management works, what it costs on each chain, and the link where the user turns it on for a position with their own wallet.",
            "inputSchema": { "type": "object", "properties": { "chain": { "type": "string", "description": "Chain name, to see its costs only." } } },
            "annotations": read.clone() }),
        json!({ "name": "build_zap_liquidity", "title": "Add liquidity from one token (unsigned)",
            "description": "Open a concentrated liquidity position starting from one token: the right share is swapped into the pool's other token first, then the position is opened, built together as one list of steps with one sign link. Nothing is signed or sent.",
            "inputSchema": { "type": "object", "properties": zap_props, "required": ["pool", "wallet", "token", "amount"] },
            "annotations": write.clone() }),
        json!({ "name": "build_bridge_and_zap", "title": "Cross-chain bridge + LP deposit (unsigned)",
            "description": "Move a token from any of LI.FI's EVM chains into any BTB liquidity pool in one flow: builds Stage 1 (bridge signLink into the destination pool's token) and returns the pre-filled Stage 2 (build_zap_liquidity) call to execute once the bridge arrives.",
            "inputSchema": { "type": "object", "properties": {
                "fromChain": { "type": "string", "description": "Source chain name, key, or ID (any LI.FI chain, e.g. base, arbitrum, scroll, zksync)." },
                "tokenIn": { "type": "string", "description": "Token you hold on fromChain (symbol or 0x address)." },
                "amount": { "type": "string", "pattern": "^\\d+(\\.\\d+)?$", "description": "Whole units of tokenIn to bridge and deposit." },
                "pool": { "type": "string", "description": "Destination pool key (e.g. robinhood:0x... or base:0x...)." },
                "wallet": addr,
                "rangePct": { "type": "number", "minimum": 0, "maximum": 500, "description": "Half width of LP range in %. Default 5." },
                "slippageBps": { "type": "integer", "minimum": 10, "maximum": 3000 }
            }, "required": ["fromChain", "tokenIn", "amount", "pool", "wallet"] },
            "annotations": write.clone() }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smart_lps_filter_sort_and_page() {
        let r = |c: i64, dex: &str, net: f64, v: f64, now: bool| json!({ "chain": c.to_string(), "chainId": c, "dex": dex, "netPct": net, "valueUsd": v, "nowInRange": now });
        let all = || vec![r(1, "Uniswap", 5.0, 100.0, true), r(8453, "Uniswap", 9.0, 50.0, false), r(8453, "Pancake", 1.0, 900.0, true)];
        let v = smart_lps_pick(all(), None, None, false, 0.0, "vsHold", 0, 2);
        assert_eq!((v["matches"].as_u64(), v["lps"][0]["netPct"].as_f64(), v["count"].as_u64()), (Some(3), Some(9.0), Some(2)));
        let v = smart_lps_pick(all(), Some(8453), None, true, 0.0, "", 0, 10);
        assert_eq!((v["matches"].as_u64(), v["lps"][0]["dex"].as_str()), (Some(1), Some("Pancake")));
        assert_eq!(v["dexes"][0], json!({ "name": "Uniswap", "count": 2 }), "menus keep every choice");
        assert_eq!(smart_lps_pick(all(), None, Some("uniswap"), false, 60.0, "", 0, 10)["matches"], 1);
        assert_eq!(smart_lps_pick(all(), None, None, false, 0.0, "", 2, 10)["count"], 1);
    }
}
