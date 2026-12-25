//! Borrowing: where a token can be borrowed against (borrow_options), how safe a loan is (loan_health), and Aave V3
//! borrow and repay ready to sign (build_borrow, build_repay).
//!
//! Markets: BTB's own reads of the pooled lending markets (src/ownrates.rs: Aave, Compound, Spark, HyperLend, Fluid,
//! Moonwell, Venus, Kamino, Jupiter Lend: max LTV, borrow APY, what is left to borrow), plus every listed Morpho Blue
//! market (one collateral, one loan token, its LLTV; src/morpho_blue.rs). Kept 30 minutes.

use crate::lite::token_chain_id;
use crate::tools::{bad, opt_num, opt_str, Ctx, ToolError};
use alloy_dyn_abi::{DynSolValue, FunctionExt, JsonAbiExt};
use alloy_json_abi::Function;
use alloy_primitives::{Address, U256};
use serde_json::{json, Map, Value};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

type Cached = LazyLock<Mutex<Option<(Instant, Arc<Vec<Value>>)>>>;
static MORPHO: Cached = LazyLock::new(Default::default);

async fn cached(c: &Cached, f: impl std::future::Future<Output = Option<Vec<Value>>>) -> Arc<Vec<Value>> {
    if let Some((at, v)) = c.lock().unwrap().as_ref() && at.elapsed() < Duration::from_mins(30) {
        return v.clone();
    }
    let v = Arc::new(f.await.unwrap_or_default());
    if !v.is_empty() {
        *c.lock().unwrap() = Some((Instant::now(), v.clone()));
        crate::feedgen::bump();
    }
    v
}

async fn morpho_markets(http: &reqwest::Client) -> Arc<Vec<Value>> {
    cached(&MORPHO, crate::morpho_blue::markets(http)).await
}

/// Whether a market's symbol is the token asked for: exact, ETH and BTC families, and a stock's tokenized versions
/// ("NVDA" finds NVDAx, NVDAon, NVDAb, NVDAc).
fn token_match(sym: &str, addr: Option<&str>, q: &str) -> bool {
    let s = sym.to_lowercase();
    let q = q.trim().to_lowercase();
    if q.starts_with("0x") {
        return addr.is_some_and(|a| a.eq_ignore_ascii_case(&q));
    }
    if s == q {
        return true;
    }
    match q.as_str() {
        "eth" => s == "weth",
        // Some vaults hold the coin itself (Fluid): the same loan as its wrapped form.
        "weth" => s == "eth",
        "hype" => s == "whype",
        "btc" => matches!(s.as_str(), "wbtc" | "cbbtc" | "tbtc" | "lbtc" | "btcb" | "btc.b"),
        "usd" | "stable" | "stablecoin" => crate::pools::is_usd_stable(sym),
        _ => q.len() >= 2 && ["x", "on", "b", "c", ".m"].iter().any(|suf| s == format!("{q}{suf}")),
    }
}

pub async fn borrow_options(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let coll = opt_str(a, "collateral")?.filter(|s| !s.trim().is_empty()).ok_or_else(|| bad("collateral is required (the token to borrow against, e.g. \"WETH\", \"cbBTC\", \"NVDA\")"))?;
    let want = opt_str(a, "borrow")?.unwrap_or_else(|| "stable".into());
    let chain = match opt_str(a, "chain")? {
        Some(c) => Some(token_chain_id(&c).or_else(|| (c.to_lowercase() == "solana").then_some(-1)).ok_or_else(|| ToolError(format!("Unknown chain \"{c}\".")))?),
        None => None,
    };
    let min_liq = opt_num(a, "minAvailableUsd")?.unwrap_or(1_000.0);
    let n = opt_num(a, "limit")?.unwrap_or(15.0).clamp(1.0, 50.0) as usize;
    let (pooled, morpho) = futures::join!(crate::ownrates::markets(ctx.http), morpho_markets(ctx.http));
    let mut out: Vec<(f64, Value)> = Vec::new();
    let mut thin = 0usize;
    // Pooled lending markets: a collateral and a loan token inside the same market.
    for m in pooled.iter() {
        let cid = m["chainId"].as_i64().unwrap_or(0);
        if chain.is_some_and(|c| c != cid) {
            continue;
        }
        let project = m["project"].as_str().unwrap_or("");
        let assets = || m["assets"].as_array().into_iter().flatten();
        let fits = |a: &Value, q: &str| token_match(a["symbol"].as_str().unwrap_or(""), a["address"].as_str(), q);
        for c in assets().filter(|a| a["ltv"].as_f64().unwrap_or(0.0) > 0.0 && fits(a, &coll)) {
            for b in assets().filter(|a| a["borrowable"].as_bool() == Some(true) && fits(a, &want) && a["address"] != c["address"]) {
                let avail = b["availableUsd"].as_f64().unwrap_or(0.0);
                // A minted dollar (Felix feUSD) is made when it is borrowed: there is no pool to run empty.
                let minted = b["minted"] == json!(true);
                if !minted && avail < min_liq {
                    thin += 1;
                    continue;
                }
                let base = b["borrowApy"].as_f64().unwrap_or(0.0);
                let reward = b["borrowReward"].as_f64().unwrap_or(0.0);
                out.push((base - reward, json!({
                    "protocol": crate::rates::project_label(project), "chain": m["chain"], "market": m["market"],
                    "collateral": c["symbol"], "borrow": b["symbol"],
                    "maxLtvPct": crate::pools::num((c["ltv"].as_f64().unwrap_or(0.0) * 1000.0).round() / 10.0),
                    "borrowApyPct": crate::pools::num((base * 100.0).round() / 100.0),
                    "borrowRewardApyPct": (reward > 0.0).then(|| crate::pools::num((reward * 100.0).round() / 100.0)),
                    "availableToBorrowUsd": if minted { Value::Null } else { crate::pools::num(avail.round()) },
                    "rateNote": minted.then_some("You choose your own rate; this is what borrowers pay on average. The dollar is minted for you, so no pool can run out. The lowest rates are redeemed first."),
                    "debtCeilingUsd": Value::Null, "collateralSuppliedUsd": c["suppliedUsd"].as_f64().map(|x| crate::pools::num(x.round())),
                    "howTo": if project == "aave-v3" && m["market"].is_null() { "build_borrow (Aave V3): supply the collateral and borrow in one link" } else { "get_protocol for its contracts, then build_tx" },
                })));
            }
        }
    }
    // Morpho Blue: isolated markets, one collateral and one loan token each.
    for m in morpho.iter() {
        let c = &m["collateralAsset"];
        if c.is_null() || !token_match(c["symbol"].as_str().unwrap_or(""), c["address"].as_str(), &coll) {
            continue;
        }
        if !token_match(m["loanAsset"]["symbol"].as_str().unwrap_or(""), m["loanAsset"]["address"].as_str(), &want) {
            continue;
        }
        let cid = m["chain"]["id"].as_i64();
        if chain.is_some_and(|ch| cid != Some(ch)) {
            continue;
        }
        let apy = m["state"]["netBorrowApy"].as_f64().or(m["state"]["borrowApy"].as_f64()).unwrap_or(0.0) * 100.0;
        let liq = m["state"]["liquidityAssetsUsd"].as_f64().unwrap_or(0.0);
        if !(0.0..300.0).contains(&apy) {
            continue; // broken or abandoned market
        }
        if liq < min_liq {
            thin += 1;
            continue;
        }
        let lltv = m["lltv"].as_str().and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.0) / 1e16;
        out.push((apy, json!({
            "protocol": "Morpho", "chain": cid.map(crate::tokens::chain_name), "market": m["marketId"],
            "collateral": c["symbol"], "collateralName": c["name"], "collateralAddress": c["address"], "borrow": m["loanAsset"]["symbol"],
            "maxLtvPct": crate::pools::num((lltv * 10.0).round() / 10.0), "ltvNote": "Morpho's LLTV is the liquidation line itself: borrow well under it.",
            "borrowApyPct": crate::pools::num((apy * 100.0).round() / 100.0),
            "availableToBorrowUsd": crate::pools::num(liq.round()),
            "collateralSuppliedUsd": m["state"]["collateralAssetsUsd"],
            "listed": m["listed"],
            "howTo": "get_protocol(\"morpho\") for Morpho Blue's supplyCollateral and borrow calls with this market id, then build_tx",
        })));
    }
    out.sort_by(|x, y| x.0.total_cmp(&y.0));
    // One row per distinct offer (Fluid lists each vault on its own with the same terms).
    let mut seen = std::collections::HashSet::new();
    out.retain(|(_, v)| seen.insert(format!("{}|{}|{}|{}|{}|{}|{}", v["protocol"], v["chain"], v["collateral"], v["borrow"], v["maxLtvPct"], v["borrowApyPct"], v["availableToBorrowUsd"])));
    let total = out.len();
    let markets: Vec<Value> = out.into_iter().take(n).map(|(_, v)| v).collect();
    let mut r = json!({
        "collateral": coll, "borrow": want, "matches": total, "markets": markets,
        "notes": [
            "Cheapest borrow rate first. maxLtvPct is the most that can be borrowed against the collateral's value; liquidation comes a little above it. Borrow well under it: loan_health shows the liquidation price.",
            "Rates are variable and rise when a market is busy. availableToBorrowUsd is what is not lent out right now.",
            "Not financial advice.",
        ],
    });
    if thin > 0 {
        r["thinMarketsLeftOut"] = json!(format!("{thin} market(s) with less than ${} available to borrow were left out (set minAvailableUsd to 0 to see them).", crate::pools::num_text(min_liq)));
    }
    if total == 0 {
        r["answer"] = json!(format!("No lending market with at least ${} to borrow takes {coll} as collateral for {want} right now{}. Options: lower minAvailableUsd to see tiny markets, use another version of the token (rwa_tokens lists them), or swap into a token with deep borrowing markets.", crate::pools::num_text(min_liq), chain.map(|c| if c == -1 { " on Solana".to_string() } else { format!(" on {}", crate::tokens::chain_name(c)) }).unwrap_or_default()));
    }
    Ok(r)
}

// ---- loan_health ----

/// Everything a wallet owes on one chain, as rows: the same fields as loan_health's own answer, for every market.
fn position(chain: i64, x: crate::loans::Row) -> Value {
    let mut base = json!({ "chain": crate::tokens::chain_name(chain), "chainId": chain, "protocol": x.protocol, "market": x.market });
    if let (Some(b), Value::Object(d)) = (base.as_object_mut(), x.details) {
        b.extend(d);
    }
    let mut r = summary(base, x.collateral, x.debt, x.threshold, x.max_ltv, x.health.unwrap_or(f64::INFINITY), x.can_borrow);
    // Said once for the whole answer.
    r.as_object_mut().unwrap().remove("note");
    r
}

/// The loans of a wallet on the main lending chains, the one closest to liquidation first.
async fn everywhere(wallet: &str, http: &reqwest::Client) -> Value {
    let all = futures::future::join_all(crate::loans::MAIN_CHAINS.iter().map(|&c| async move {
        let (p, l) = crate::loans::recent(http, c, wallet).await;
        let missing = crate::loans::not_read(&p, &l);
        let (rows, unpriced) = crate::loans::rows(http, c, &l).await;
        let name = crate::tokens::chain_name(c);
        let holes: Vec<String> = missing.iter().map(|m| format!("{m} on {name}: could not be read right now")).chain(unpriced.iter().map(|m| format!("{m} ({name})"))).collect();
        (rows.into_iter().filter(|r| r.debt > 0.0 || r.collateral > 0.0).map(|r| (r.health.unwrap_or(f64::INFINITY), position(c, r))).collect::<Vec<_>>(), holes)
    })).await;
    let mut rows: Vec<(f64, Value)> = Vec::new();
    let mut holes = Vec::new();
    for (r, h) in all {
        rows.extend(r);
        holes.extend(h);
    }
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut r = json!({
        "wallet": wallet, "chains": crate::loans::MAIN_CHAINS.iter().map(|c| crate::tokens::chain_name(*c)).collect::<Vec<_>>(),
        "positions": rows.into_iter().map(|x| x.1).collect::<Vec<_>>(),
        "note": "Aave V3, SparkLend, Compound V3 and the listed Morpho markets, closest to liquidation first. Health factor = collateral x liquidation threshold / debt. Under 1 the loan is liquidated. crash_test shows what a price drop does. Not financial advice.",
    });
    if !holes.is_empty() {
        r["notRead"] = json!(holes);
    }
    r
}

/// A wallet's live position: Aave V3 as always, and what it owes elsewhere on the chain. Without a chain: everywhere.
async fn live(w: &str, chain_in: Option<String>, http: &reqwest::Client) -> Result<Value, ToolError> {
    addr(w)?;
    let Some(chain_in) = chain_in.filter(|c| !c.trim().is_empty()) else {
        return Ok(everywhere(w.trim(), http).await);
    };
    let chain = token_chain_id(&chain_in).ok_or_else(|| ToolError(format!("Unknown chain \"{chain_in}\".")))?;
    let pool = aave_pool(chain).await;
    let (p, l) = crate::loans::recent(http, chain, w.trim()).await;
    if let Err(e) = &pool && p.pools.is_empty() && p.comets.is_empty() && p.ids.is_empty() {
        return Err(ToolError(e.0.clone()));
    }
    let (rows, unpriced) = crate::loans::rows(http, chain, &l).await;
    let missing = crate::loans::not_read(&p, &l);
    let main = pool.ok().map(|x| x.to_lowercase());
    // Aave's own account data: from the one request, or asked alone as before.
    let read_here = l.aave.iter().flatten().find(|x| Some(&x.pool) == main.as_ref()).map(|x| x.account);
    let account: Option<[f64; 5]> = match (&main, read_here) {
        (Some(_), Some(x)) => Some(std::array::from_fn(|i| crate::loans::f(x[i]))),
        (Some(pool), None) => {
            let d = read(http, chain, pool, "function getUserAccountData(address) returns (uint256,uint256,uint256,uint256,uint256,uint256)", vec![addr(w)?]).await?;
            Some(std::array::from_fn(|i| d.get(i).and_then(|v| v.as_uint()).map(|x| x.0.to::<u128>() as f64).unwrap_or(0.0)))
        }
        (None, _) => None,
    };
    let mut others: Vec<Value> = Vec::new();
    let mut assets = Value::Null;
    for r in rows {
        if account.is_some() && r.protocol == "Aave V3" {
            assets = r.details["assets"].clone();
        } else if r.debt > 0.0 || r.collateral > 0.0 {
            others.push(position(chain, r));
        }
    }
    let mut r = match account {
        Some([coll, debt, avail, lt, ltv]) if coll > 0.0 || debt > 0.0 => {
            let (coll, debt, avail, lt, ltv) = (coll / 1e8, debt / 1e8, avail / 1e8, lt / 100.0, ltv / 100.0);
            let hf = if debt > 0.0 { coll * lt / 100.0 / debt } else { f64::INFINITY };
            summary(json!({ "wallet": w, "chainId": chain, "protocol": "Aave V3" }), coll, debt, lt, ltv, hf, Some(avail))
        }
        Some(_) => json!({ "wallet": w, "chainId": chain, "protocol": "Aave V3", "position": null, "note": "No Aave V3 position on this chain: nothing supplied as collateral and nothing borrowed. Supplied assets that are not enabled as collateral do not count here." }),
        None => json!({ "wallet": w, "chainId": chain, "position": null, "note": "Aave V3 is not read on this chain; otherLoans has the other lending markets." }),
    };
    if assets.as_array().is_some_and(|x| !x.is_empty()) {
        r["assets"] = assets;
    }
    if !others.is_empty() {
        r["otherLoans"] = json!(others);
    }
    let holes: Vec<String> = missing.into_iter().map(|m| format!("{m}: could not be read right now")).chain(unpriced).collect();
    if !holes.is_empty() {
        r["notRead"] = json!(holes);
    }
    Ok(r)
}

pub async fn loan_health(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    if let Some(w) = opt_str(a, "wallet")? {
        return live(&w, opt_str(a, "chain")?, ctx.http).await;
    }
    // A loan described by numbers.
    let coll = opt_num(a, "collateralUsd")?.ok_or_else(|| bad("give wallet (its live loans), or collateralUsd and debtUsd with liquidationThresholdPct"))?;
    let debt = opt_num(a, "debtUsd")?.unwrap_or(0.0);
    let lt = opt_num(a, "liquidationThresholdPct")?.or(opt_num(a, "maxLtvPct")?.map(|l| l + 3.0)).ok_or_else(|| bad("liquidationThresholdPct (or maxLtvPct) is required: borrow_options gives it"))?;
    let ltv = opt_num(a, "maxLtvPct")?.unwrap_or(lt - 3.0);
    let hf = if debt > 0.0 { coll * lt / 100.0 / debt } else { f64::INFINITY };
    let mut r = summary(json!({}), coll, debt, lt, ltv, hf, None);
    // Looping: borrow against a staked token to buy more of it.
    if let (Some(earn), Some(cost)) = (opt_num(a, "collateralApyPct")?, opt_num(a, "borrowApyPct")?) {
        let max_lev = 1.0 / (1.0 - ltv / 100.0);
        let rows: Vec<Value> = [1.5, 2.0, 3.0, 5.0, 8.0]
            .into_iter()
            .filter(|l| *l < max_lev)
            .map(|lev| {
                let net = earn * lev - cost * (lev - 1.0);
                let hf_l = lev * lt / 100.0 / (lev - 1.0);
                json!({ "leverage": lev, "netApyPct": crate::pools::num((net * 100.0).round() / 100.0), "healthFactor": crate::pools::num((hf_l * 100.0).round() / 100.0), "dropToLiquidationPct": crate::pools::num(((1.0 - 1.0 / hf_l) * 1000.0).round() / 10.0) })
            })
            .collect();
        r["loop"] = json!({ "maxLeverage": crate::pools::num((max_lev * 100.0).round() / 100.0), "byLeverage": rows,
            "note": if earn > cost { "The loop earns while the collateral's yield stays above the borrow rate. If the borrow rate rises above it, every step of leverage loses money." } else { "The borrow rate is above what the collateral earns: looping loses money at every leverage." } });
    }
    Ok(r)
}

fn summary(mut base: Value, coll: f64, debt: f64, lt: f64, ltv: f64, hf: f64, avail: Option<f64>) -> Value {
    let r2 = |x: f64| crate::pools::num((x * 100.0).round() / 100.0);
    let drop = if hf.is_finite() && hf > 0.0 { (1.0 - 1.0 / hf) * 100.0 } else { 100.0 };
    let max_borrow = coll * ltv / 100.0;
    let at_hf = |h: f64| (coll * lt / 100.0 / h - debt).max(0.0);
    let state = if !hf.is_finite() { "no debt" } else if hf < 1.0 { "LIQUIDATABLE NOW" } else if hf < 1.2 { "danger: a small price drop liquidates it" } else if hf < 1.5 { "thin: a normal market drop could liquidate it" } else if hf < 2.0 { "moderate" } else { "comfortable" };
    let m = base.as_object_mut().unwrap();
    m.insert("collateralUsd".into(), r2(coll));
    m.insert("debtUsd".into(), r2(debt));
    m.insert("healthFactor".into(), if hf.is_finite() { r2(hf) } else { json!("no debt") });
    m.insert("state".into(), json!(state));
    m.insert("liquidationThresholdPct".into(), r2(lt));
    m.insert("maxLtvPct".into(), r2(ltv));
    m.insert("currentLtvPct".into(), if coll > 0.0 { r2(debt / coll * 100.0) } else { Value::Null });
    m.insert("collateralDropToLiquidationPct".into(), r2(drop.clamp(0.0, 100.0)));
    m.insert("liquidationNote".into(), json!(if hf.is_finite() { format!("If the collateral's value falls {}% (with the debt in stablecoins), the position can be liquidated and loses a liquidation bonus of about 5 to 10% of what is sold.", crate::pools::num_text((drop.clamp(0.0, 100.0) * 10.0).round() / 10.0)) } else { "Nothing borrowed: nothing to liquidate.".into() }));
    m.insert("canStillBorrowUsd".into(), r2(avail.unwrap_or((max_borrow - debt).max(0.0))));
    m.insert("borrowMoreUpTo".into(), json!({ "toHealthFactor2": r2(at_hf(2.0)), "toHealthFactor1_5": r2(at_hf(1.5)) }));
    m.insert("note".into(), json!("Health factor = collateral x liquidation threshold / debt. Under 1 the loan is liquidated. Keeping it above 1.5 to 2 leaves room for price swings. Not financial advice."));
    base
}

// ---- Aave V3 borrow and repay ----

async fn aave_pool(chain: i64) -> Result<String, ToolError> {
    let mut a = Map::new();
    a.insert("protocol".into(), json!("aave-v3"));
    a.insert("chain".into(), json!(crate::tokens::chain_name(chain)));
    let p = crate::registry::detail(&a)?;
    p["contracts"].as_array().into_iter().flatten().find(|c| c["chainId"].as_i64() == Some(chain) && c["role"].as_str() == Some("pool")).and_then(|c| c["address"].as_str().map(String::from)).ok_or_else(|| ToolError(format!("Aave V3 is not in the BTB registry on {}.", crate::tokens::chain_name(chain))))
}

fn addr(s: &str) -> Result<DynSolValue, ToolError> {
    Ok(DynSolValue::Address(s.trim().parse::<Address>().map_err(|_| bad(format!("\"{s}\" is not a 0x address")))?))
}
fn uint(x: u128) -> DynSolValue {
    DynSolValue::Uint(U256::from(x), 256)
}

async fn read(http: &reqwest::Client, chain: i64, to: &str, sig: &str, args: Vec<DynSolValue>) -> Result<Vec<DynSolValue>, ToolError> {
    let f = Function::parse(sig).map_err(|e| ToolError(e.to_string()))?;
    let data = format!("0x{}", hex(&f.abi_encode_input(&args).map_err(|e| ToolError(e.to_string()))?));
    let out = crate::swap::eth_call(http, chain, to, &data, None).await.map_err(ToolError)?;
    f.abi_decode_output(&unhex(&out)).map_err(|e| ToolError(format!("unexpected answer from {to}: {e}")))
}
fn encode(sig: &str, args: Vec<DynSolValue>) -> String {
    let f = Function::parse(sig).expect("signature");
    format!("0x{}", hex(&f.abi_encode_input(&args).expect("encode")))
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn unhex(h: &str) -> Vec<u8> {
    let h = h.trim_start_matches("0x");
    (0..h.len() / 2).filter_map(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).ok()).collect()
}
fn u128_of(v: Option<&DynSolValue>) -> u128 {
    v.and_then(|x| x.as_uint()).map(|x| x.0.saturating_to::<u128>()).unwrap_or(0)
}
fn units(raw: u128, dec: u32) -> String {
    crate::lite::format_units(&raw.to_string(), dec as usize)
}

struct Aave {
    pool: String,
    provider: String,
    oracle: String,
}
async fn aave(http: &reqwest::Client, chain: i64) -> Result<Aave, ToolError> {
    let pool = aave_pool(chain).await?;
    let ap = read(http, chain, &pool, "function ADDRESSES_PROVIDER() returns (address)", vec![]).await?;
    let ap = ap.first().and_then(|v| v.as_address()).map(|a| a.to_string()).ok_or_else(|| ToolError("Aave addresses provider not found".into()))?;
    let (dp, or) = futures::join!(read(http, chain, &ap, "function getPoolDataProvider() returns (address)", vec![]), read(http, chain, &ap, "function getPriceOracle() returns (address)", vec![]));
    let a = |r: Result<Vec<DynSolValue>, ToolError>| r.ok().and_then(|v| v.first().and_then(|x| x.as_address()).map(|a| a.to_string())).unwrap_or_default();
    Ok(Aave { pool, provider: a(dp), oracle: a(or) })
}

async fn token(ctx: &Ctx<'_>, chain: i64, t: &str) -> Result<(String, String, u32), ToolError> {
    let addr = crate::swap::resolve_token(ctx.http, ctx.tokens, t, &chain.to_string()).await?;
    if !addr.starts_with("0x") || addr.len() != 42 {
        return Err(ToolError("Aave works with the wrapped coin: use WETH (or WBNB, WPOL), not the native coin.".into()));
    }
    let (sym, dec, _) = crate::swap::token_meta(ctx.http, ctx.tokens, chain, &addr).await.map_err(ToolError)?;
    Ok((addr, sym, dec))
}

fn wallet_of(a: &Map<String, Value>) -> Result<String, ToolError> {
    let w = opt_str(a, "wallet")?.ok_or_else(|| bad("wallet is required"))?;
    if !(w.len() == 42 && w.starts_with("0x")) {
        return Err(bad("wallet must be a 0x address."));
    }
    Ok(w.to_lowercase())
}

/// What a wallet still owes on Aave V3 on a chain, in dollars; None when it cannot be read. One request: the pool's
/// address is in the registry, so nothing has to be looked up first.
pub async fn owed_usd(http: &reqwest::Client, chain: i64, wallet: &str) -> Option<f64> {
    let pool = aave_pool(chain).await.ok()?;
    let a = read(http, chain, &pool, "function getUserAccountData(address) returns (uint256,uint256,uint256,uint256,uint256,uint256)", vec![addr(wallet).ok()?]).await.ok()?;
    a.get(1)?;
    Some(u128_of(a.get(1)) as f64 / 1e8)
}

/// How the warning of every loan starts.
pub const MUST_REPAY: &str = "You must repay this with interest.";

pub async fn build_borrow(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let http = ctx.http;
    let chain_in = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required"))?;
    let chain = token_chain_id(&chain_in).ok_or_else(|| ToolError(format!("Unknown chain \"{chain_in}\".")))?;
    let wallet = wallet_of(a)?;
    let amount = opt_str(a, "amount")?.ok_or_else(|| bad("amount is required (of the token to borrow)"))?;
    let (asset, sym, dec) = token(ctx, chain, &opt_str(a, "token")?.ok_or_else(|| bad("token is required (what to borrow, e.g. \"USDC\")"))?).await?;
    let raw = crate::swap::to_base_units(&amount, dec).parse::<u128>().map_err(|_| bad("amount must be a number"))?;
    let av = aave(http, chain).await?;
    let mut steps: Vec<(String, String, String)> = Vec::new(); // to, data, label
    // Optional collateral supplied in the same link.
    let mut add_coll_base = 0.0;
    let mut add_lt = 0.0;
    if let (Some(st), Some(sa)) = (opt_str(a, "supplyToken")?, opt_str(a, "supplyAmount")?) {
        let (sasset, ssym, sdec) = token(ctx, chain, &st).await?;
        let sraw = crate::swap::to_base_units(&sa, sdec).parse::<u128>().map_err(|_| bad("supplyAmount must be a number"))?;
        let (allow, cfg, price) = futures::join!(
            read(http, chain, &sasset, "function allowance(address,address) returns (uint256)", vec![addr(&wallet)?, addr(&av.pool)?]),
            read(http, chain, &av.provider, "function getReserveConfigurationData(address) returns (uint256,uint256,uint256,uint256,uint256,bool,bool,bool,bool,bool)", vec![addr(&sasset)?]),
            read(http, chain, &av.oracle, "function getAssetPrice(address) returns (uint256)", vec![addr(&sasset)?]),
        );
        let cfg = cfg?;
        if !cfg.get(5).and_then(|v| v.as_bool()).unwrap_or(false) {
            return Err(ToolError(format!("{ssym} cannot be used as collateral on Aave V3 here (its collateral setting is off).")));
        }
        add_lt = u128_of(cfg.get(2)) as f64 / 10_000.0;
        add_coll_base = sraw as f64 / 10f64.powi(sdec as i32) * u128_of(price?.first()) as f64 / 1e8;
        if u128_of(allow?.first()) < sraw {
            steps.push((sasset.clone(), encode("function approve(address,uint256)", vec![addr(&av.pool)?, uint(sraw)]), format!("Approve exactly {sa} {ssym} for Aave")));
        }
        steps.push((av.pool.clone(), encode("function supply(address,uint256,address,uint16)", vec![addr(&sasset)?, uint(sraw), addr(&wallet)?, DynSolValue::Uint(U256::ZERO, 16)]), format!("Supply {sa} {ssym} to Aave as collateral")));
    }
    let (acct, price, cfg, rates) = futures::join!(
        read(http, chain, &av.pool, "function getUserAccountData(address) returns (uint256,uint256,uint256,uint256,uint256,uint256)", vec![addr(&wallet)?]),
        read(http, chain, &av.oracle, "function getAssetPrice(address) returns (uint256)", vec![addr(&asset)?]),
        read(http, chain, &av.provider, "function getReserveConfigurationData(address) returns (uint256,uint256,uint256,uint256,uint256,bool,bool,bool,bool,bool)", vec![addr(&asset)?]),
        read(http, chain, &av.provider, "function getReserveData(address) returns (uint256,uint256,uint256,uint256,uint256,uint256,uint256,uint256,uint256,uint256,uint256,uint40)", vec![addr(&asset)?]),
    );
    let acct = acct?;
    // Aave gives a yearly rate that compounds every second.
    let apy = rates.ok().map(|r| u128_of(r.get(6)) as f64 / 1e27).filter(|r| *r > 0.0).map(|r| (r.exp_m1() * 10_000.0).round() / 100.0);
    if !cfg?.get(6).and_then(|v| v.as_bool()).unwrap_or(false) {
        return Err(ToolError(format!("{sym} cannot be borrowed on Aave V3 here.")));
    }
    let coll = u128_of(acct.first()) as f64 / 1e8;
    let debt = u128_of(acct.get(1)) as f64 / 1e8;
    let lt = u128_of(acct.get(3)) as f64 / 10_000.0;
    let borrow_usd = raw as f64 / 10f64.powi(dec as i32) * u128_of(price?.first()) as f64 / 1e8;
    let new_coll = coll + add_coll_base;
    let weighted = coll * lt + add_coll_base * add_lt;
    let new_debt = debt + borrow_usd;
    let hf_after = if new_debt > 0.0 { weighted / new_debt } else { f64::INFINITY };
    let min_hf = opt_num(a, "minHealthFactor")?.unwrap_or(1.3);
    if weighted <= 0.0 {
        return Err(ToolError(format!("This wallet has no collateral on Aave V3 on {} (nothing supplied, or supplied but not enabled as collateral). Supply some in the same link: add supplyToken and supplyAmount (e.g. WETH). borrow_options shows what counts as collateral.", crate::tokens::chain_name(chain))));
    }
    if hf_after < min_hf {
        let room = (weighted / min_hf - debt).max(0.0);
        return Err(ToolError(format!(
            "Refused: after this borrow the health factor would be {:.2}, under {min_hf} (a {:.0}% drop in the collateral would liquidate it). At most about ${:.0} of {sym} keeps it at {min_hf}{}. Borrow less or supply more collateral (supplyToken and supplyAmount).",
            hf_after, (1.0 - 1.0 / hf_after.max(0.0001)) * 100.0, room, if coll == 0.0 && add_coll_base == 0.0 { "; this wallet has no collateral on Aave here yet" } else { "" }
        )));
    }
    steps.push((av.pool.clone(), encode("function borrow(address,uint256,uint256,uint16,address)", vec![addr(&asset)?, uint(raw), uint(2), DynSolValue::Uint(U256::ZERO, 16), addr(&wallet)?]), format!("Borrow {amount} {sym} from Aave (variable rate)")));
    let drop = (1.0 - 1.0 / hf_after) * 100.0;
    let cents = |x: f64| crate::pools::num((x * 100.0).round() / 100.0);
    let plan: Vec<crate::sim::Step> = steps.iter().map(|(to, data, _)| crate::sim::Step { to, data, value: 0 }).collect();
    let sims = crate::sim::steps(http, chain, &wallet, &plan).await;
    let txs: Vec<Value> = steps.iter().enumerate().map(|(i, (to, data, label))| json!({ "step": i + 1, "label": label, "chainId": chain, "from": wallet, "to": to, "data": data, "value": "0x0" })).collect();
    let r = json!({
        "chainId": chain, "wallet": wallet, "protocol": "Aave V3",
        "borrow": { "token": sym, "amount": amount, "usd": cents(borrow_usd), "apyPct": apy, "rate": "variable" },
        "after": { "collateralUsd": cents(new_coll), "debtUsd": cents(new_debt), "healthFactor": crate::pools::num((hf_after * 100.0).round() / 100.0), "collateralDropToLiquidationPct": crate::pools::num(((1.0 - 1.0 / hf_after) * 1000.0).round() / 10.0) },
        "simulation": crate::sim::summary(&sims),
        "transactions": txs,
        "warnings": [format!("{MUST_REPAY} If your collateral falls about {drop:.0}%, it can be sold.")],
        "notes": ["Variable rate: the interest changes with demand. Repay with build_repay. Watch the health factor with loan_health; under 1 the collateral is sold at a discount.", "Nothing was signed or sent. Not financial advice."],
    });
    let per: Vec<Option<Value>> = sims.iter().map(|s| Some(s.clone())).collect();
    let mut r = crate::signlink::with_sign_link(r, &format!("Borrow {amount} {sym} on Aave"), &wallet, &per, None);
    if let Some(rows) = r["preview"]["rows"].as_array_mut() {
        let row = |k: &str, v: String| json!({ "label": k, "value": v });
        rows.push(row("Borrow rate", apy.map_or("Variable. The rate could not be read right now".into(), |a| format!("{a}% a year now. It is variable, so it can change"))));
        rows.push(row("Health factor after", format!("{hf_after:.2}. Under 1, the collateral can be sold")));
        rows.push(row("Room before that", format!("Your collateral can fall {drop:.1}%")));
    }
    Ok(r)
}

pub async fn build_repay(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let http = ctx.http;
    let chain_in = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required"))?;
    let chain = token_chain_id(&chain_in).ok_or_else(|| ToolError(format!("Unknown chain \"{chain_in}\".")))?;
    let wallet = wallet_of(a)?;
    let (asset, sym, dec) = token(ctx, chain, &opt_str(a, "token")?.ok_or_else(|| bad("token is required (the borrowed token)"))?).await?;
    let amount_in = opt_str(a, "amount")?.unwrap_or_else(|| "max".into());
    let av = aave(http, chain).await?;
    let (ud, bal, allow) = futures::join!(
        read(http, chain, &av.provider, "function getUserReserveData(address,address) returns (uint256,uint256,uint256,uint256,uint256,uint256,uint256,uint40,bool)", vec![addr(&asset)?, addr(&wallet)?]),
        read(http, chain, &asset, "function balanceOf(address) returns (uint256)", vec![addr(&wallet)?]),
        read(http, chain, &asset, "function allowance(address,address) returns (uint256)", vec![addr(&wallet)?, addr(&av.pool)?]),
    );
    let debt = u128_of(ud?.get(2));
    if debt == 0 {
        return Err(ToolError(format!("This wallet owes no {sym} on Aave V3 on {}: nothing to repay.", crate::tokens::chain_name(chain))));
    }
    let bal = u128_of(bal?.first());
    let all = amount_in == "max";
    // Interest keeps adding up between building and signing: "max" approves a little extra and repays type(uint).max.
    let pay = if all { debt + debt / 1000 + 1 } else { crate::swap::to_base_units(&amount_in, dec).parse::<u128>().map_err(|_| bad("amount must be a number or \"max\""))?.min(debt) };
    if bal < pay.min(debt) {
        return Err(ToolError(format!("The wallet holds {} {sym}, less than the {} to repay. Repay that much with amount, or get more {sym} first (build_swap).", units(bal, dec), units(pay.min(debt), dec))));
    }
    let mut steps: Vec<(String, String, String)> = Vec::new();
    if u128_of(allow?.first()) < pay {
        steps.push((asset.clone(), encode("function approve(address,uint256)", vec![addr(&av.pool)?, uint(pay)]), format!("Approve {} {sym} for Aave", units(pay, dec))));
    }
    let amt = if all { DynSolValue::Uint(U256::MAX, 256) } else { uint(pay) };
    steps.push((av.pool.clone(), encode("function repay(address,uint256,uint256,address)", vec![addr(&asset)?, amt, uint(2), addr(&wallet)?]), if all { format!("Repay all {sym} debt on Aave (about {})", units(debt, dec)) } else { format!("Repay {} {sym} on Aave", units(pay, dec)) }));
    let plan: Vec<crate::sim::Step> = steps.iter().map(|(to, data, _)| crate::sim::Step { to, data, value: 0 }).collect();
    let sims = crate::sim::steps(http, chain, &wallet, &plan).await;
    let txs: Vec<Value> = steps.iter().enumerate().map(|(i, (to, data, label))| json!({ "step": i + 1, "label": label, "chainId": chain, "from": wallet, "to": to, "data": data, "value": "0x0" })).collect();
    let r = json!({
        "chainId": chain, "wallet": wallet, "protocol": "Aave V3",
        "debtNow": format!("{} {sym}", units(debt, dec)), "repay": if all { "all".to_string() } else { units(pay, dec) },
        "simulation": crate::sim::summary(&sims), "transactions": txs,
        "notes": ["Repaying raises the health factor. Collateral stays supplied: take it back with build_withdraw.", "Nothing was signed or sent."],
    });
    let per: Vec<Option<Value>> = sims.iter().map(|s| Some(s.clone())).collect();
    Ok(crate::signlink::with_sign_link(r, &format!("Repay {sym} on Aave"), &wallet, &per, None))
}

pub fn definitions(read: &Value, write: &Value) -> Vec<Value> {
    let w = json!({ "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$" });
    vec![
        json!({ "name": "borrow_options", "title": "Where to borrow against a token",
            "description": "Every lending market that takes a token as collateral and lends another (stablecoins by default): Aave, Compound, Spark, Euler, Fluid, Moonwell, Venus, Silo, Kamino, HyperLend, HypurrFi, Felix and every Morpho Blue market, with max LTV, variable borrow APY, what is left to borrow, cheapest first. Answers \"where can I borrow USDC against my ETH\", \"can I borrow against NVDA stock tokens\". \"NVDA\" also finds NVDAx, NVDAon, NVDAb and NVDAc.",
            "inputSchema": { "type": "object", "properties": {
                "collateral": { "type": "string", "description": "Token to borrow against: symbol (\"WETH\", \"cbBTC\", \"wstETH\", \"NVDA\") or address. \"ETH\" and \"BTC\" cover their wrapped versions." },
                "borrow": { "type": "string", "description": "Token to borrow. Default \"stable\" (any US dollar stablecoin); or a symbol like \"USDC\", \"WETH\"." },
                "chain": { "type": "string", "description": "Only this chain (name or id, or \"solana\")." },
                "minAvailableUsd": { "type": "number", "description": "Leave out markets with less than this to borrow. Default 1000." },
                "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
            }, "required": ["collateral"] }, "annotations": read }),
        json!({ "name": "loan_health", "title": "Loan health and liquidation risk",
            "description": "How safe a loan is: health factor, current LTV, how far the collateral can fall before liquidation, how much more can be borrowed, and what borrowing would keep the health factor at 1.5 or 2. For live loans give wallet and chain (Aave V3 with each asset, and its SparkLend, Morpho and Compound V3 loans on that chain in otherLoans), or only wallet for all main lending chains; for any other loan give collateralUsd, debtUsd and liquidationThresholdPct (or maxLtvPct from borrow_options). Add collateralApyPct and borrowApyPct for loop (leverage) math: net APY and liquidation distance at each leverage.",
            "inputSchema": { "type": "object", "properties": {
                "wallet": w.clone(), "chain": { "type": "string", "description": "Leave out to read all main lending chains." },
                "collateralUsd": { "type": "number" }, "debtUsd": { "type": "number" },
                "liquidationThresholdPct": { "type": "number" }, "maxLtvPct": { "type": "number" },
                "collateralApyPct": { "type": "number", "description": "For loops: what the collateral earns (e.g. wstETH staking)." },
                "borrowApyPct": { "type": "number", "description": "For loops: the borrow rate." }
            } }, "annotations": read }),
        crate::crashtest::definition(read),
        json!({ "name": "build_borrow", "title": "Build an Aave borrow (unsigned)",
            "description": "Borrow on Aave V3, optionally supplying collateral in the same link (supplyToken, supplyAmount): exact approval, supply, then the borrow, with the health factor after it. Refuses a borrow that would leave the health factor under minHealthFactor (default 1.3) and says how much would fit. Every step is dry run in order. Returns a signLink.",
            "inputSchema": { "type": "object", "properties": {
                "chain": { "type": "string" }, "wallet": w.clone(),
                "token": { "type": "string", "description": "What to borrow: symbol or address, e.g. \"USDC\"." },
                "amount": { "type": "string", "pattern": "^\\d+(\\.\\d+)?$" },
                "supplyToken": { "type": "string", "description": "Collateral to supply first, e.g. \"WETH\"." },
                "supplyAmount": { "type": "string", "pattern": "^\\d+(\\.\\d+)?$" },
                "minHealthFactor": { "type": "number", "minimum": 1.05, "description": "Default 1.3." }
            }, "required": ["chain", "wallet", "token", "amount"] }, "annotations": write.clone() }),
        json!({ "name": "build_repay", "title": "Build an Aave repay (unsigned)",
            "description": "Repay an Aave V3 loan: reads the live debt, approves what is needed and repays an amount or all of it (\"max\", the default), with a dry run. Refuses when there is no debt or the wallet holds too little. Returns a signLink.",
            "inputSchema": { "type": "object", "properties": {
                "chain": { "type": "string" }, "wallet": w,
                "token": { "type": "string", "description": "The borrowed token, e.g. \"USDC\"." },
                "amount": { "type": "string", "description": "Whole units, or \"max\" for all of it (default)." }
            }, "required": ["chain", "wallet", "token"] }, "annotations": write.clone() }),
    ]
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_coin_and_its_wrapped_form_are_one_loan() {
        assert!(super::token_match("ETH", None, "WETH") && super::token_match("WETH", None, "eth"));
        assert!(super::token_match("WHYPE", None, "HYPE") && !super::token_match("kHYPE", None, "HYPE"));
        assert!(!super::token_match("wstETH", None, "WETH"));
    }

    /// loan_health against the one plain call it used to be, for wallets that borrowed lately.
    /// cargo test loan_health_live -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "asks public nodes"]
    async fn loan_health_live() {
        use super::*;
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        crate::rpcpool::refresh(&http).await;
        crate::rpcpool::rank(&http).await;
        for chain in [8453i64, 1, 42161] {
            let top = crate::loans::tests::top(&http, chain).await;
            let (mut same, mut all, mut new_ms, mut old_ms) = (0, 0, vec![], vec![]);
            let ws = crate::loans::tests::real(&http, chain, top).await;
            for (i, w) in ws.iter().enumerate() {
                let t = Instant::now();
                let r = live(w, Some(chain.to_string()), &http).await.map_err(|e| e.0).unwrap();
                new_ms.push(t.elapsed().as_millis());
                let t = Instant::now();
                let d = read(&http, chain, &aave_pool(chain).await.ok().unwrap(), "function getUserAccountData(address) returns (uint256,uint256,uint256,uint256,uint256,uint256)", vec![addr(w).ok().unwrap()]).await.ok().unwrap();
                old_ms.push(t.elapsed().as_millis());
                let (c, debt) = (u128_of(d.first()) as f64 / 1e8, u128_of(d.get(1)) as f64 / 1e8);
                all += 1;
                // Not at one block: interest and prices move a little between the two.
                let near = |k: &str, x: f64| (r[k].as_f64().unwrap_or(0.0) - x).abs() <= 0.02 + x * 0.003;
                if near("collateralUsd", c) && near("debtUsd", debt) { same += 1 } else { println!("{chain} {w}: {c} {debt} against {r}") }
                if i == 0 || r["notRead"].is_array() {
                    println!("{r}");
                }
            }
            new_ms.sort();
            old_ms.sort();
            println!("{chain}: same {same} of {all}; now {} ms, the one call alone {} ms (middle)", new_ms[new_ms.len() / 2], old_ms[old_ms.len() / 2]);
            let t = Instant::now();
            let r = live(&ws[0], None, &http).await.map_err(|e| e.0).unwrap();
            println!("everywhere {:?}: {} positions, not read {}", t.elapsed(), r["positions"].as_array().unwrap().len(), r["notRead"]);
        }
    }
}
