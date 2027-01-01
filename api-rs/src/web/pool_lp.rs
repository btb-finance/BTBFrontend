//! The Add liquidity page (`/pools/{chain}/{id}/add`), laid out like the old app: a price range (presets, min and max
//! with steppers, a range strip), then a deposit of both tokens (type either, the other is paired for the range), what
//! it should earn, and a button that sends it to your own wallet. If the wallet lacks the other token, the same button
//! swaps into it first.
//!
//! Every number comes from an API tool: `pool_price`, `token_price`, `lp_range_sim` and `build_add_liquidity`.

use super::*;

fn reply(status: StatusCode, v: Value) -> Response {
    (status, [("content-type", "application/json"), ("cache-control", "no-store")], v.to_string()).into_response()
}

/// A token amount as text with `dp` decimals, rounded down, no trailing zeros.
fn trunc(x: f64, dp: i32) -> String {
    let f = 10f64.powi(dp);
    let t = ((x * f).floor() / f).max(0.0);
    let s = format!("{:.*}", dp as usize, t);
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}

fn num(v: &Value) -> f64 {
    v.as_str().and_then(|s| s.parse().ok()).or_else(|| v.as_f64()).unwrap_or(0.0)
}

/// The ranges the panel offers: percent each way, "tick" (the tightest the pool allows) or "full". Pairs of stable coins
/// barely move, so theirs are much tighter.
fn offered(stable: bool) -> [&'static str; 4] {
    if stable { ["tick", "0.1", "0.5", "full"] } else { ["1", "5", "10", "full"] }
}

/// The ranges for a pool that says how wide one deposit can be (Meteora's price bins): the widest four that fit, with the
/// tightest first for pairs that barely move. Any other pool: the usual ones.
fn offers_for(stable: bool, widest: Option<f64>) -> [&'static str; 4] {
    let Some(w) = widest else { return offered(stable) };
    let w = if stable { w.min(1.0) } else { w };
    let fit: Vec<&'static str> = ["tick", "0.1", "0.25", "0.5", "1", "2", "5", "10", "20", "50"].into_iter().filter(|r| r.parse::<f64>().map_or(true, |r| r <= w)).collect();
    let last = fit.len().saturating_sub(if stable { 3 } else { 4 });
    let mut l: Vec<&'static str> = fit[last..].to_vec();
    if stable && l.first() != Some(&"tick") {
        l.insert(0, "tick");
    }
    std::array::from_fn(|i| l.get(i).copied().unwrap_or("tick"))
}

/// The range a page opens with: the tightest for stable pairs, else 5% or the widest offered below it.
fn opens_with(stable: bool, widest: Option<f64>) -> &'static str {
    if stable { return "tick"; }
    if widest.is_none_or(|w| w >= 5.0) { "5" } else { offers_for(false, widest)[3] }
}

/// Half the width of a range in percent (0 is full range); one tick is half a step each way.
fn half_pct(range: &str, spacing: f64) -> f64 {
    match range {
        "full" => 0.0,
        "tick" => (1.0001f64.powf(spacing.max(1.0) / 2.0) - 1.0) * 100.0,
        x => x.parse().ok().filter(|x: &f64| x.is_finite() && *x > 0.0).unwrap_or(5.0),
    }
}

/// The page's range as the API's arguments: `mode=custom` with `min` and `max`, else `range`; and `one` for one side.
fn put_range(a: &mut Map<String, Value>, qm: &HashMap<String, String>, custom: Option<(f64, f64)>) {
    match (custom, q(qm, "range")) {
        (Some((lo, hi)), _) => {
            a.insert("minPrice".into(), json!(lo));
            a.insert("maxPrice".into(), json!(hi));
        }
        (None, "tick") => {
            a.insert("rangeTicks".into(), json!(1));
        }
        (None, "full") => {
            a.insert("rangePct".into(), Value::Null);
        }
        (None, r) => {
            a.insert("rangePct".into(), json!(half_pct(r, 1.0)));
        }
    }
    if let Some(one) = one_side(qm) {
        a.insert("oneSide".into(), json!(one));
    }
}

/// How the wrapped side is paid: ETH or WETH as the person chose, else whichever the wallet can.
fn pay_arg(qm: &HashMap<String, String>) -> &str {
    Some(q(qm, "pay")).filter(|x| ["native", "wrapped"].contains(x)).unwrap_or("auto")
}

fn one_side(qm: &HashMap<String, String>) -> Option<&str> {
    Some(q(qm, "one")).filter(|x| ["above", "below"].contains(x))
}

const PREVIEW: &str = "0x000000000000000000000000000000000000dEaD";
/// A Solana address that holds nothing, for building previews before a wallet is connected.
const PREVIEW_SOL: &str = "11111111111111111111111111111111";
const PREVIEW_SUI: &str = "0x000000000000000000000000000000000000000000000000000000000000dead";

/// The live price of a pool (cached 15s so range tweaks & typing don't re-run on-chain RPCs).
/// Pools listed by a DefiLlama id have none under that id, so they are found through the
/// builder (which reads the DEX's factory), and priced by their pool address.
/// The plan the page opens with, inside the page itself, so price, range and APRs are there at once; the wallet's part
/// follows. Empty when the price is not known quickly.
async fn first_plan(app: &App, key: &str, stable: bool, range: &str) -> String {
    let qm = [("pool", key), ("quick", "1"), ("range", range), ("stable", if stable { "1" } else { "" })].map(|(k, v)| (k.to_string(), v.to_string())).into();
    // On its own task: a price that takes longer is still kept for the page's own request a moment later.
    let read = tokio::spawn(lp_plan(State(app.clone()), HeaderMap::new(), Query(qm)));
    let Some(r) = tokio::time::timeout(std::time::Duration::from_millis(150), read).await.ok().and_then(|r| r.ok()).filter(|r| r.status() == StatusCode::OK) else { return String::new() };
    let b = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap_or_default();
    format!(r#"<script type="application/json" id="lp0">{}</script>"#, String::from_utf8_lossy(&b).replace('<', "\\u003c"))
}

async fn live_price(app: &App, pool: &str) -> Result<Value, String> {
    static CACHE: std::sync::LazyLock<std::sync::RwLock<HashMap<String, (std::time::Instant, Value)>>> =
        std::sync::LazyLock::new(|| std::sync::RwLock::new(HashMap::new()));
    let ck = pool.to_lowercase();
    if let Some(hit) = CACHE.read().ok().and_then(|g| g.get(&ck).filter(|(t, _)| t.elapsed().as_secs() < 15).map(|(_, v)| v.clone())) {
        return Ok(hit);
    }
    let save = |v: Value| -> Result<Value, String> {
        if let Ok(mut g) = CACHE.write() {
            if g.len() > 256 {
                g.retain(|_, (t, _)| t.elapsed().as_secs() < 15);
            }
            g.insert(ck.clone(), (std::time::Instant::now(), v.clone()));
        }
        Ok(v)
    };
    let first = api_uncounted(app, "pool_price", args(&[("pool", json!(pool))])).await;
    if let Ok(v) = first {
        return save(v);
    }
    let det = api_uncounted(app, "pool_details", args(&[("pool", json!(pool))])).await?;
    let sym = s(&det["tokens"][0], "symbol").to_string();
    let b = api_uncounted(app, "build_add_liquidity", args(&[("pool", json!(pool)), ("wallet", json!(PREVIEW)), ("token", json!(sym)), ("amount", json!("1"))])).await?;
    let addr = s(&b, "poolAddress").to_string();
    if let (Some(p10), Some(dep)) = (b["price1Per0"].as_f64().filter(|x| *x > 0.0), b["deposit"].as_object()) {
        // Pools the build reads straight from the chain (Uniswap V4) carry their own price.
        let toks: Vec<(String, String)> = dep.iter().map(|(k, v)| (k.clone(), s(v, "address").to_string())).collect();
        if toks.len() == 2 {
            return save(json!({
                "chainId": b["chainId"], "chain": det["chain"], "pool": addr, "pair": b["pair"], "dex": det["dex"],
                "token0": { "address": toks[0].1, "symbol": toks[0].0 }, "token1": { "address": toks[1].1, "symbol": toks[1].0 },
                "price1Per0": p10, "price0Per1": 1.0 / p10, "source": "pool",
            }));
        }
    }
    if !addr.is_empty() {
        let chain_id = b["chainId"].as_i64().unwrap_or(0).to_string();
        if let Ok(p) = api_uncounted(app, "pool_price", args(&[("pool", json!(addr)), ("chain", json!(chain_id))])).await {
            return save(p);
        }
    }
    // Not on the live price feed: price it from its two tokens' own prices.
    let dep = b["deposit"].as_object().ok_or_else(|| "This pool has no live price yet.".to_string())?;
    let toks: Vec<(String, String)> = dep.iter().map(|(k, v)| (k.clone(), s(v, "address").to_string())).collect();
    if toks.len() != 2 {
        return Err("This pool has no live price yet.".into());
    }
    let chain_id = b["chainId"].as_i64().unwrap_or(0).to_string();
    let (u0, u1) = futures::join!(
        api_uncounted(app, "token_price", args(&[("chain", json!(chain_id)), ("token", json!(toks[0].1))])),
        api_uncounted(app, "token_price", args(&[("chain", json!(chain_id)), ("token", json!(toks[1].1))])),
    );
    let (a0, a1) = (u0.ok().and_then(|t| t["priceUsd"].as_f64()).unwrap_or(0.0), u1.ok().and_then(|t| t["priceUsd"].as_f64()).unwrap_or(0.0));
    if a0 <= 0.0 || a1 <= 0.0 {
        return Err("This pool has no live price yet.".into());
    }
    save(json!({
        "chainId": b["chainId"], "chain": det["chain"], "pool": addr, "pair": b["pair"], "dex": det["dex"],
        "token0": { "address": toks[0].1, "symbol": toks[0].0 }, "token1": { "address": toks[1].1, "symbol": toks[1].0 },
        "price1Per0": a0 / a1, "price0Per1": a1 / a0, "source": "token prices",
    }))
}

fn fnum(qm: &HashMap<String, String>, k: &str) -> Option<f64> {
    qm.get(k).and_then(|v| v.parse::<f64>().ok()).filter(|x| x.is_finite() && *x > 0.0)
}

/// `/pools/lp/plan`: everything the page shows for the chosen side, amount and range.
/// `side` is the token the amount is in (0 or 1); the other side is paired for the range.
pub async fn lp_plan(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let pool = q(&qm, "pool").to_string();
    let one = one_side(&qm);
    let side: usize = match one { Some("above") => 0, Some(_) => 1, None => (q(&qm, "side") == "1") as usize };
    let stable = q(&qm, "stable") == "1";
    let amount = fnum(&qm, "amount").unwrap_or(0.0);
    let mut custom = if q(&qm, "mode") == "custom" { fnum(&qm, "min").zip(fnum(&qm, "max")).filter(|(lo, hi)| hi > lo) } else { None };
    let mut range = half_pct(q(&qm, "range"), 1.0);
    let sol = crate::soldex_key(&args(&[("pool", json!(pool))])).is_some();
    let sui = pool.starts_with("sui:");
    let wallet = if sui { cookie_sui(&h) } else if sol { cookie_sol(&h) } else { cookie_wallet(&h).filter(|w| is_evm(w)) };
    let price = match live_price(&app, &pool).await {
        Ok(p) => p,
        Err(e) => return reply(StatusCode::BAD_REQUEST, json!({ "error": e })),
    };
    // A copied range comes as percents from today's price.
    if let Some((lo, hi)) = rel_range(q(&qm, "lowPct"), q(&qm, "highPct")).filter(|(lo, _)| *lo > -99.0) {
        let p0 = price["price1Per0"].as_f64().unwrap_or(0.0);
        custom = Some((p0 * (1.0 + lo / 100.0), p0 * (1.0 + hi / 100.0)));
    }
    let chain = s(&price, "chain").to_string();
    let syms = [s(&price["token0"], "symbol").to_string(), s(&price["token1"], "symbol").to_string()];
    let token = syms[side].clone();
    // `quick`: only what is known without the wallet, for the page to open with.
    let quick = q(&qm, "quick") == "1";
    let usd = if (sol || sui) && quick {
        [0.0, 0.0]
    } else if sui {
        crate::sui::usd_of(&app.http, [s(&price["token0"], "address"), s(&price["token1"], "address")]).await
    } else if sol {
        let mints = [s(&price["token0"], "address").to_string(), s(&price["token1"], "address").to_string()];
        let px = crate::solana::prices(&app.http, &mints).await;
        [px.get(&mints[0]).copied().unwrap_or(0.0), px.get(&mints[1]).copied().unwrap_or(0.0)]
    } else {
        let (u0, u1) = futures::join!(
            api_uncounted(&app, "token_price", args(&[("chain", json!(chain)), ("token", json!(syms[0]))])),
            api_uncounted(&app, "token_price", args(&[("chain", json!(chain)), ("token", json!(syms[1]))])),
        );
        [u0.ok().and_then(|t| t["priceUsd"].as_f64()).unwrap_or(0.0), u1.ok().and_then(|t| t["priceUsd"].as_f64()).unwrap_or(0.0)]
    };
    let p = price["price1Per0"].as_f64().unwrap_or(0.0);
    // A build needs an amount; without one it still runs on 1 unit (for balances), and its amounts are not shown.
    let probe = amount <= 0.0;
    let bw = wallet.clone().unwrap_or_else(|| if sui { PREVIEW_SUI } else if sol { PREVIEW_SOL } else { PREVIEW }.to_string());
    let mut a = args(&[("pool", json!(pool)), ("wallet", json!(bw)), ("token", json!(token)), ("amount", json!(if probe { "1".to_string() } else { q(&qm, "amount").to_string() }))]);
    put_range(&mut a, &qm, custom);
    if !sol {
        a.insert("payWith".into(), json!(pay_arg(&qm)));
    }
    let built = if quick { Err(String::new()) } else { api_uncounted(&app, "build_add_liquidity", a).await };
    let spacing = built.as_ref().ok().and_then(|b| b["range"]["tickSpacing"].as_f64()).unwrap_or(1.0);
    if q(&qm, "range") == "tick" {
        range = half_pct("tick", spacing);
    }
    let offers = offers_for(stable, price["widestRangePct"].as_f64());
    let widths = offers.map(|r| half_pct(r, spacing));
    // What to simulate: the deposit's value when known, else the typed USD amount.
    let dep_usd = built.as_ref().ok().filter(|_| !probe).map(|b| (0..2).map(|i| num(&b["deposit"][&syms[i]]["amount"]) * usd[i]).sum::<f64>()).filter(|x| *x > 0.0);
    let usd_in = dep_usd.unwrap_or_else(|| fnum(&qm, "usd").unwrap_or(1000.0));
    let mut ranges_pct: Vec<Value> = widths.iter().chain([&range]).map(|r| json!(if *r == 0.0 { 999.0 } else { *r })).collect();
    if let Some((lo, hi)) = custom {
        ranges_pct.push(json!((((hi / lo).sqrt() - 1.0) * 100.0).clamp(0.005, 500.0)));
    }
    let sim = api_uncounted(&app, "lp_range_sim", args(&[("pool", json!(pool)), ("amountUsd", json!(usd_in)), ("rangesPct", Value::Array(ranges_pct))])).await;
    let rows = sim.as_ref().ok().and_then(|v| v["ranges"].as_array().cloned()).unwrap_or_default();
    let presets: Vec<Value> = widths.iter().enumerate().map(|(i, r)| json!({
        "range": offers[i], "feeAprPct": rows.get(i).map(|x| x["feeAprPct"].clone()),
        "low": if *r == 0.0 { Value::Null } else { json!(p * (1.0 - r / 100.0)) }, "high": if *r == 0.0 { Value::Null } else { json!(p * (1.0 + r / 100.0)) },
    })).collect();
    let idx = widths.len() + custom.is_some() as usize;
    let (low, high, in_range) = match built.as_ref().ok().map(|b| &b["range"]) {
        Some(r) if r["binLower"].is_i64() => (r["priceLow"].as_f64(), r["priceHigh"].as_f64(), r["inRangeNow"].as_bool()),
        Some(r) if r["tickLower"].is_i64() => {
            let (tl, tu, tc) = (r["tickLower"].as_f64().unwrap_or(0.0), r["tickUpper"].as_f64().unwrap_or(0.0), r["currentTick"].as_f64().unwrap_or(0.0));
            let at = |k: &str, t: f64| r[k].as_f64().unwrap_or(p * 1.0001f64.powf(t - tc));
            // An end at the pool's own limit is no limit at all.
            ((tl > -443_000.0).then(|| at("priceLow", tl)), (tu < 443_000.0).then(|| at("priceHigh", tu)), r["inRangeNow"].as_bool())
        }
        _ => match custom {
            Some((lo, hi)) => (Some(lo), Some(hi), Some(p >= lo && p <= hi)),
            None if range > 0.0 => (Some(p * (1.0 - range / 100.0)), Some(p * (1.0 + range / 100.0)), Some(true)),
            None => (None, None, Some(true)),
        },
    };
    let mut out = json!({
        "pool": pool, "chain": chain, "chainId": price["chainId"], "pair": price["pair"], "dex": price["dex"], "syms": syms,
        "price1Per0": price["price1Per0"], "price0Per1": price["price0Per1"], "usd": usd, "side": side,
        "tickSpacing": spacing,
        "range": { "one": one, "full": custom.is_none() && range == 0.0 && one.is_none(), "pct": if custom.is_some() || range == 0.0 { Value::Null } else { json!(range) }, "low": low, "high": high, "inRange": in_range },
        "presets": presets, "sim": rows.get(idx).filter(|_| one.is_none()).cloned().unwrap_or(Value::Null), "simAmountUsd": usd_in, "wallet": wallet,
    });
    match &built {
        Ok(b) => {
            // The wrapped side can be paid with the chain's own coin: show and use whichever the wallet has more of.
            let coin = |k: &str| { let d = &b["deposit"][k]; (match pay_arg(&qm) { "native" => true, "wrapped" => false, _ => d["paidWithNative"] == json!(true) || num(&d["nativeBalance"]) >= num(&d["walletBalance"]) }).then(|| (s(d, "nativeSymbol").to_string(), s(d, "nativeBalance").to_string())).filter(|(c, _)| !c.is_empty()) };
            let have = |k: &str| coin(k).map(|(_, x)| json!(x)).unwrap_or_else(|| b["deposit"][k]["walletBalance"].clone());
            out["balances"] = json!({ syms[0].clone(): have(&syms[0]), syms[1].clone(): have(&syms[1]) });
            out["heldAs"] = json!({ syms[0].clone(): coin(&syms[0]).map(|c| c.0), syms[1].clone(): coin(&syms[1]).map(|c| c.0) });
            // The side that takes the coin or its wrapped token, and which of them is used.
            out["payChoice"] = syms.iter().find(|k| b["deposit"][k.as_str()]["nativeSymbol"].is_string()).map_or(Value::Null, |k| json!({ "symbol": k, "native": b["deposit"][k.as_str()]["nativeSymbol"], "used": if coin(k).is_some() { "native" } else { "wrapped" }, "have": { "native": b["deposit"][k.as_str()]["nativeBalance"], "wrapped": b["deposit"][k.as_str()]["walletBalance"] }, "max": { "native": crate::builders::spend_max(&chain.to_lowercase(), "native", s(&b["deposit"][k.as_str()], "nativeBalance")), "wrapped": crate::builders::spend_max(&chain.to_lowercase(), s(&b["deposit"][k.as_str()], "address"), s(&b["deposit"][k.as_str()], "walletBalance")) } }));
            let paid = syms.iter().find(|k| b["deposit"][k.as_str()]["paidWithNative"] == json!(true));
            out["payWith"] = json!(paid.map(|k| s(&b["deposit"][k.as_str()], "nativeSymbol")));
            // On Solana the build says exactly what opening this position takes.
            let to_open = b["solToOpen"]["sol"].as_f64().filter(|_| chain.eq_ignore_ascii_case("solana"));
            let is_sol = |k: &str| s(&b["deposit"][k], "address") == crate::solana::SOL_MINT;
            let mx = |k: &str| match coin(k) {
                None if sui && s(&b["deposit"][k], "address") == crate::sui::SUI => crate::builders::keep_back(num(&b["deposit"][k]["walletBalance"]), crate::sui::SUI_KEEP as f64 / 1e9),
                None if is_sol(k) && to_open.is_some() => crate::builders::keep_back(num(&b["deposit"][k]["walletBalance"]), to_open.unwrap_or(0.0)),
                Some((_, x)) => crate::builders::spend_max(&chain.to_lowercase(), "native", &x),
                None => crate::builders::spend_max(&chain.to_lowercase(), s(&b["deposit"][k], "address"), s(&b["deposit"][k], "walletBalance")),
            };
            let (m0, m1) = (mx(&syms[0]), mx(&syms[1]));
            out["parts"] = json!({ syms[0].clone(): crate::builders::spend_parts(&m0), syms[1].clone(): crate::builders::spend_parts(&m1) });
            out["max"] = json!({ syms[0].clone(): m0, syms[1].clone(): m1 });
            if !probe {
                out["deposit"] = b["deposit"].clone();
                let missing: Vec<String> = b["missingTokens"].as_array().into_iter().flatten().filter_map(|m| m.as_str().map(|m| syms.iter().find(|k| b["deposit"][k.as_str()]["nativeSymbol"] == json!(m)).cloned().unwrap_or_else(|| m.to_string()))).collect();
                if wallet.is_some() && !missing.is_empty() {
                    let other = syms[1 - side].clone();
                    if missing.iter().any(|m| m.eq_ignore_ascii_case(&token)) {
                        out["short"] = json!({ "symbol": token, "have": trunc(num(&have(&token)), 8), "as": coin(&token).map(|c| c.0), "need": b["deposit"][&token]["amount"], "toOpen": to_open.filter(|_| is_sol(&token) && num(&have(&token)) >= num(&b["deposit"][&token]["amount"])).map(|x| (x * 1e4).ceil() / 1e4), "keptByPool": (num(&b["solToOpen"]["newPriceRangeSol"]) * 1e4).ceil() / 1e4, "max": mx(&token) });
                    } else if sui {
                        // No swap on Sui here: both coins have to be in the wallet.
                        out["short"] = json!({ "symbol": other, "have": trunc(num(&have(&other)), 8), "need": b["deposit"][&other]["amount"], "max": mx(&other) });
                    } else if missing.iter().any(|m| m.eq_ignore_ascii_case(&other)) {
                        // Convert the required amount of the other token into units of the budget token.
                        let m_amt = num(&b["deposit"][&other]["amount"]);
                        let m_in_t = if side == 0 { price["price0Per1"].as_f64().unwrap_or(f64::NAN) } else { price["price1Per0"].as_f64().unwrap_or(f64::NAN) };
                        let ratio = m_amt * m_in_t / amount;
                        if ratio.is_finite() && ratio > 0.0 {
                            let dp = if usd[side] >= 100.0 { 8 } else { 6 };
                            let lp = trunc(amount / (1.0 + ratio * 1.03), dp);
                            let swap = trunc(amount - lp.parse::<f64>().unwrap_or(0.0), dp);
                            let from = if paid == Some(&token) || coin(&token).is_some() { s(&b["deposit"][&token], "nativeSymbol").to_string() } else { token.clone() };
                            out["zap"] = json!({ "from": from, "to": other, "swapAmount": swap, "lpAmount": lp });
                        }
                    }
                }
            }
        }
        Err(_) if quick => {}
        Err(e) => out["buildError"] = json!(e),
    }
    let amounts_usd: Vec<f64> = (0..2).map(|i| if probe { 0.0 } else { built.as_ref().ok().map(|b| num(&b["deposit"][&syms[i]]["amount"]) * usd[i]).unwrap_or(0.0) }).collect();
    let apr = rows.get(idx).filter(|_| one.is_none()).and_then(|x| x["feeAprPct"].as_f64());
    out["view"] = json!({
        "minDistancePct": low.map(|l| (l / p - 1.0) * 100.0), "maxDistancePct": high.map(|h| (h / p - 1.0) * 100.0),
        "notes": { "above": format!("Only {}. It starts to earn when the price rises into the range, and is sold for {} on the way up.", syms[0], syms[1]), "below": format!("Only {}. It starts to earn when the price falls into the range, and buys {} on the way down.", syms[1], syms[0]) },
        "depositUsd": dep_usd.unwrap_or(0.0), "amountsUsd": amounts_usd,
        "earn": apr.map(|a| json!({ "dayUsd": usd_in * a / 100.0 / 365.0, "monthUsd": usd_in * a / 100.0 / 12.0, "yearUsd": usd_in * a / 100.0 })),
    });
    reply(StatusCode::OK, out)
}

/// `/pools/lp/build`: the deposit's steps for the connected wallet, for the page to send to the wallet itself.
pub async fn lp_build(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let sol = crate::soldex_key(&args(&[("pool", json!(q(&qm, "pool")))])).is_some();
    let wallet = if q(&qm, "pool").starts_with("sui:") { cookie_sui(&h) } else if sol { cookie_sol(&h) } else { cookie_wallet(&h).filter(|w| is_evm(w)) };
    let Some(wallet) = wallet else { return reply(StatusCode::BAD_REQUEST, json!({ "error": "Connect a wallet first." })) };
    if !swap_page::valid_amount(q(&qm, "amount")) {
        return reply(StatusCode::BAD_REQUEST, json!({ "error": "Enter an amount." }));
    }
    let custom = if q(&qm, "mode") == "custom" { fnum(&qm, "min").zip(fnum(&qm, "max")) } else { None };
    let mut a = args(&[("pool", json!(q(&qm, "pool"))), ("wallet", json!(wallet)), ("token", json!(q(&qm, "token"))), ("amount", json!(q(&qm, "amount")))]);
    put_range(&mut a, &qm, custom);
    if !sol {
        a.insert("payWith".into(), json!(pay_arg(&qm)));
    }
    let r = match api_uncounted(&app, "build_add_liquidity", a).await {
        Ok(r) => r,
        Err(e) => return reply(StatusCode::BAD_REQUEST, json!({ "error": e })),
    };
    if let Some(m) = r["missingTokens"].as_array().and_then(|m| m.first()).and_then(|m| m.as_str()) {
        return reply(StatusCode::BAD_REQUEST, json!({ "error": format!("The wallet does not hold enough {m} yet.") }));
    }
    if sol {
        // Solana is signed on the sign page, which builds the transaction fresh when the wallet signs.
        if r["simulation"]["status"] == "reverted" {
            return reply(StatusCode::BAD_REQUEST, json!({ "error": "The dry run failed on Solana, so nothing was prepared. Try a different amount or range." }));
        }
        return match r["signLink"].as_str() {
            Some(link) => reply(StatusCode::OK, json!({ "fallback": link })),
            None => reply(StatusCode::BAD_REQUEST, json!({ "error": r["signLinkWithheld"].as_str().unwrap_or("No sign link could be made on this server.") })),
        };
    }
    swap_page::plan_response(&app, &wallet, &r).await
}

/// `/pools/lp/zap`: zap from any single token on the pool's chain (including 3rd tokens) directly into the LP position.
pub async fn lp_zap(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    if q(&qm, "pool").starts_with("sui:") {
        return reply(StatusCode::BAD_REQUEST, json!({ "error": "On Sui both coins of the pool have to be in the wallet: BTB does not swap there yet." }));
    }
    if let Some(pool_id) = crate::soldex_key(&args(&[("pool", json!(q(&qm, "pool")))])) {
        // Solana: Jupiter swaps into the pool's tokens, then the deposit, as one multi-step sign link.
        let Some(wallet) = cookie_sol(&h) else { return reply(StatusCode::BAD_REQUEST, json!({ "error": "Connect a Solana wallet first." })) };
        let amount: f64 = q(&qm, "amount").parse().unwrap_or(0.0);
        let tok = q(&qm, "token").to_string();
        let from = if crate::solana::is_address(&tok) { tok.clone() } else if tok.eq_ignore_ascii_case("SOL") || tok.eq_ignore_ascii_case("WSOL") { crate::solana::SOL_MINT.to_string() } else {
            match api_uncounted(&app, "pool_price", args(&[("pool", json!(q(&qm, "pool")))])).await {
                Ok(pp) => (0..2).map(|i| &pp[format!("token{i}").as_str()]).find(|t| s(t, "symbol").eq_ignore_ascii_case(&tok)).map(|t| s(t, "address").to_string()).unwrap_or_default(),
                Err(_) => String::new(),
            }
        };
        if from.is_empty() {
            return reply(StatusCode::BAD_REQUEST, json!({ "error": "Pick a Solana token to zap from." }));
        }
        let mut a = args(&[("wallet", json!(wallet))]);
        put_range(&mut a, &qm, if q(&qm, "mode") == "custom" { fnum(&qm, "min").zip(fnum(&qm, "max")) } else { None });
        return match crate::soldex::zap_link(&app.http, &a, &pool_id, &from, amount).await {
            Ok(r) => reply(StatusCode::OK, json!({ "fallback": r["signLink"] })),
            Err(e) => reply(StatusCode::BAD_REQUEST, json!({ "error": e })),
        };
    }
    let Some(wallet) = cookie_wallet(&h).filter(|w| is_evm(w)) else { return reply(StatusCode::BAD_REQUEST, json!({ "error": "Connect a wallet first." })) };
    if !swap_page::valid_amount(q(&qm, "amount")) {
        return reply(StatusCode::BAD_REQUEST, json!({ "error": "Enter an amount." }));
    }
    let custom = if q(&qm, "mode") == "custom" { fnum(&qm, "min").zip(fnum(&qm, "max")) } else { None };
    let mut a = args(&[("pool", json!(q(&qm, "pool"))), ("wallet", json!(wallet)), ("token", json!(q(&qm, "token"))), ("amount", json!(q(&qm, "amount")))]);
    put_range(&mut a, &qm, custom);
    let r = match api_uncounted(&app, "build_zap_liquidity", a).await {
        Ok(r) => r,
        Err(e) => return reply(StatusCode::BAD_REQUEST, json!({ "error": e })),
    };
    if let Some(why) = r["signLinkWithheld"].as_str() {
        return reply(StatusCode::BAD_REQUEST, json!({ "error": why }));
    }
    swap_page::plan_response(&app, &wallet, &r).await
}

/// `/pools/lp/bridge`: bring a token from another chain to this pool's chain, as steps for the page to send to the wallet.
pub async fn lp_bridge(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let (a, wallet) = swap_page::bridge_args(&h, &qm);
    let Some(wallet) = wallet else { return reply(StatusCode::BAD_REQUEST, json!({ "error": "Connect a wallet first." })) };
    if !swap_page::valid_amount(q(&qm, "amount")) {
        return reply(StatusCode::BAD_REQUEST, json!({ "error": "Enter an amount." }));
    }
    let r = match api_uncounted(&app, "build_bridge", a).await {
        Ok(r) => r,
        Err(e) => return reply(StatusCode::BAD_REQUEST, json!({ "error": e })),
    };
    swap_page::plan_response(&app, &wallet, &r).await
}

/// The range a link asks the page to open with: `low` and `high` in percent from today's price, or `range` each way.
fn start_range(qm: &HashMap<String, String>, stable: bool, usual: &str) -> String {
    let kept = if stable { r#" data-stable="1""# } else { "" };
    let range = match rel_range(q(qm, "low"), q(qm, "high")) {
        Some((lo, _)) if lo <= -99.0 => "full".to_string(),
        Some((lo, hi)) => return format!(r#"{kept} data-low="{lo}" data-high="{hi}""#),
        None => match q(qm, "range") {
            "0" | "full" => "full".into(),
            "tick" => "tick".into(),
            r => r.parse::<f64>().ok().filter(|r| (0.1..=500.0).contains(r)).map(|r| r.to_string()).unwrap_or_else(|| usual.into()),
        },
    };
    format!(r#"{kept} data-range="{range}""#)
}

/// Two percents from today's price that make a range: the low below the high, and above losing everything.
fn rel_range(low: &str, high: &str) -> Option<(f64, f64)> {
    let (lo, hi) = (low.parse::<f64>().ok()?, high.parse::<f64>().ok()?);
    (lo.is_finite() && hi.is_finite() && (-100.0..=1e6).contains(&lo) && hi > lo && hi <= 1e6).then_some((lo, hi))
}

/// Two (symbol, address) sides in the order an EVM pool keeps them; as given when an address is not known.
fn chain_order(a: (String, String), b: (String, String)) -> ((String, String), (String, String)) {
    if is_evm(&a.1) && is_evm(&b.1) && b.1.to_lowercase() < a.1.to_lowercase() { (b, a) } else { (a, b) }
}

/// `/pools/{chain}/{id}/add`: answers instantly from the warm in-memory pool snapshot (zero RPCs);
/// live price, balances, and range estimates fill in asynchronously from `/pools/lp/plan`.
pub async fn add_page(State(app): State<App>, Path((chain, id)): Path<(String, String)>, Query(qm): Q, axum::extract::RawQuery(raw): axum::extract::RawQuery) -> Response {
    if let Some(r) = other_chain_name(&chain, &id, "/add", raw.as_deref()) {
        return r;
    }
    let key = format!("{chain}:{id}");
    // The pool's own page is the one search engines list: this form says little that is not there.
    let canon = crate::pools::page_path(&chain, &id);
    let mut pg = Page::new("Add liquidity", "pools", None);
    pg.canonical = Some(&canon);
    pg.tools.extend(["pool_details", "pool_price", "lp_range_sim", "build_add_liquidity"]);
    let back = format!("/pools/{}/{}", urlenc(&chain), urlenc(&id));
    let snap = crate::snapshot_now(&app).await;
    let ql = key.to_lowercase();
    let p_opt = snap.as_ref().and_then(|sn| {
        sn.pools.iter().find(|p| crate::pools::pool_key(p).to_lowercase() == ql || p.id.eq_ignore_ascii_case(&id))
    });
    let Some(p) = p_opt else {
        pg.noindex = true;
        return (StatusCode::NOT_FOUND, [("content-type", "text/html; charset=utf-8"), ("cache-control", "no-store")], pg.render(&format!(r#"<section class="bar"><h1>Pool not found</h1></section>{}<a class="btn" href="/pools">All pools</a>"#, note("Pool not found in the current snapshot.", true)))).into_response();
    };
    if !crate::pools::addable(p) {
        pg.noindex = true;
        return ok(pg.render(&format!(r#"<section class="bar"><a class="muted" href="{back}">&larr; Pool</a><h1>Add liquidity</h1></section>{}<a class="btn" href="{back}">Back to the pool</a>"#, note("Liquidity cannot be added to this pool here yet.", true))), "no-store");
    }
    let mut parts = p.pair.split(['-', '/']);
    let s0 = parts.next().unwrap_or("Token0").to_string();
    let s1 = parts.next().unwrap_or("Token1").to_string();
    let toks = p.underlying_tokens.as_deref().unwrap_or(&[]);
    let a0 = toks.first().cloned().unwrap_or_default();
    let a1 = toks.get(1).cloned().unwrap_or_default();
    let cname = p.chain.clone();
    let dex_lbl = shown_dex(&format!("{} {}", p.dex.as_deref().unwrap_or(&p.project), p.version.as_deref().unwrap_or("")).trim());
    let fee = crate::pools::fee_pct(p).map(|f| format!("{}%", pct_plain(f))).unwrap_or_default();
    let tvl_s = usd(p.tvl_usd.unwrap_or(0.0));
    let apr_s = format!("{}%", pct_plain(p.apy.unwrap_or(0.0)));
    let title = format!("Add Liquidity {s0}/{s1} on {dex_lbl} ({cname}) {fee} | LP Range Simulator");
    let desc = format!("Simulate concentrated LP earnings and deposit into {s0}/{s1} ({fee}) on {dex_lbl} ({cname}). Live {apr_s} APR, {tvl_s} TVL, impermanent loss preview, and one-click zap from any token.");
    pg.title = &title;
    pg.desc = Some(&desc);
    pg.extra_js = Some(JS);
    // The boxes follow the pool's own order (token0 is the lower address), as amounts and prices do; a listing may name
    // the pair the other way round.
    let ((s0, a0), (s1, a1)) = chain_order((s0, a0), (s1, a1));
    let tlogo = |addr: &str, sym: &str| {
        let letter = sym.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into());
        // EVM logos come through BTB's logo proxy; Solana pools carry the DEX's own logo links.
        let listed = toks.iter().position(|t| t == addr).and_then(|i| p.token_logos.as_ref().and_then(|l| l.get(i).cloned().flatten())).filter(|u| u.starts_with("https://"));
        let img = if addr.starts_with("0x") || chain.eq_ignore_ascii_case("solana") { format!(r#"<img src="/logo/token/{}/{}" alt="" width="24" height="24" loading="lazy" decoding="async" onerror="this.remove()">"#, urlenc(&chain), urlenc(addr)) } else if let Some(u) = listed { format!(r#"<img src="{}" alt="" width="24" height="24" loading="lazy" decoding="async" referrerpolicy="no-referrer" onerror="this.remove()">"#, esc(&u)) } else { String::new() };
        format!(r#"<span class="ulogo"><em>{}</em>{img}</span>"#, esc(&letter))
    };
    let box_ = |i: usize, sym: &str, addr: &str| format!(r#"<div class="fld"><div class="fh"><label class="sr" for="al-amt{i}">{}</label><span class="bal" id="al-bal{i}"></span></div><div class="rw"><input id="al-amt{i}" class="big" inputmode="decimal" autocomplete="off" placeholder="0" aria-label="{} amount"><span class="tkb stat">{}{}</span><span class="seg2" id="al-pay{i}" role="group" aria-label="Pay with" hidden></span></div><div class="usd" id="al-usd{i}"></div></div>"#, esc(sym), esc(sym), tlogo(addr, sym), esc(sym));
    let stable = p.stable();
    // A Meteora position is a row of price bins: how wide one can be depends on the pool's step. Not known in time: the tightest pool's.
    let widest = if p.project == "metric" {
        Some(crate::metric::widest(&app.http, p).await)
    } else if p.project == "meteora-dlmm" {
        let read = crate::meteora::read_pool(&app.http, &p.id);
        Some(tokio::time::timeout(std::time::Duration::from_millis(1500), read).await.ok().and_then(|r| r.ok()).map_or(0.7, |x| x.widest_pct()))
    } else { None };
    let words = if p.project == "metric" { crate::metric::words(p).iter().map(|x| format!(r#"<p class="muted">{}</p>"#, esc(x))).collect() } else { String::new() };
    let usual = opens_with(stable, widest);
    let first = first_plan(&app, &key, stable, usual).await;
    let chip = |v: &str| {
        let label = match v { "full" => "Full".to_string(), "tick" => if widest.is_some() { "1 bin" } else { "1 tick" }.into(), x => format!("&plusmn;{x}%") };
        format!(r#"<button type="button" class="alr" data-r="{v}"><b>{label}</b><i></i></button>"#)
    };
    let only = |one: &str, sym: &str, note: &str| format!(r#"<button type="button" class="als {one}" data-one="{one}" aria-pressed="false" title="All in one token, {note}"><b>Only <span>{}</span></b></button>"#, esc(sym));
    let [c1, c2, c3, c4] = offers_for(stable, widest).map(chip);
    let chips = format!(r#"<div class="alchips" role="group" aria-label="Range">{c1}{c2}{c3}{c4}</div><div class="alchips one" role="group" aria-label="One token only">{}{}</div>"#, only("below", &s1, "below the price"), only("above", &s0, "above the price"));
    let bound = |k: &str, label: &str| format!(r#"<div class="bnd"><div class="bh"><span>{label}</span><em id="al-{k}d"></em></div><div class="bi"><input id="al-{k}" inputmode="decimal" autocomplete="off" aria-label="{label}"><span class="stpr"><button type="button" class="stp" data-n="{k}" data-d="-1" aria-label="{label} down"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12h14"/></svg></button><button type="button" class="stp" data-n="{k}" data-d="1" aria-label="{label} up"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12h14M12 5v14"/></svg></button></span></div></div>"#);
    let body = format!(r#"{}<style>{STYLE}</style>{first}
<section class="bar addhead"><a class="muted noembed" href="/pools">&larr; Pools</a><div class="ah"><span class="alogos">{}{}</span><div><h1><span class="sr">Add liquidity to </span>{} / {}</h1><span class="muted">{} &middot; {} &middot; {}</span></div></div></section>
<div id="lp" data-pool="{}" data-s0="{}" data-s1="{}" data-a0="{}" data-a1="{}" data-chain="{chain}" data-cname="{}"{}><div class="addgrid">
<div class="col"><section class="acard"><div class="alnow"><span id="al-now"></span><span id="al-state" class="st out" hidden>Out of range</span></div>
<div class="rng" id="al-rng"><div class="rail"></div><div class="fill" id="al-band"></div><div class="mark"></div><div class="th" data-h="lo" role="slider" tabindex="0" aria-label="Min price"></div><div class="th" data-h="hi" role="slider" tabindex="0" aria-label="Max price"></div></div>
<div class="rngl"><span id="al-lo"></span><span id="al-hi"></span></div>
<div class="bnds">{}{}</div>
{chips}</section>
<section class="acard" id="sim"><div class="ach"><b>Estimated earnings</b><span id="al-aprh" class="st"></span></div>
<div class="simrow" id="al-simrow"><div class="simchips"><button type="button" data-u="100">$100</button><button type="button" data-u="1000" class="on">$1,000</button><button type="button" data-u="10000">$10,000</button></div></div>
<div class="earn" id="al-earn"></div></section></div>
<div class="col"><section class="acard">{}{}<div id="al-zap" class="zapnote"></div>
<button type="button" id="al-bring" class="bgbtn">Pay with any token</button><button type="button" id="al-go" class="btn go" style="height:var(--ctl-l);width:100%" disabled>Enter an amount</button><div id="al-msg" class="swmsg" role="status" aria-live="polite"></div></section></div></div>{}
<div class="pick" id="bg" hidden><div class="pk"><div class="pkh"><b><span class="sr">Add to {} / {}. </span>Pay with any token</b><button type="button" id="bg-x" aria-label="Close"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6l12 12M18 6 6 18"/></svg></button></div><div id="bg-list"></div><div id="bg-form" class="bgform" hidden><div class="fld"><div class="fh"><label id="bg-lbl" for="bg-amt"></label><span id="bg-bal"></span></div><div class="rw"><input id="bg-amt" class="big" inputmode="decimal" autocomplete="off" placeholder="0" aria-label="Amount to pay"><button type="button" id="bg-tok" class="tkb" aria-label="Choose another token"></button></div></div><div class="bgto" id="bg-to"></div><button type="button" id="bg-go" class="btn go" style="height:var(--ctl-l)" disabled>Enter an amount</button><div id="bg-msg" class="swmsg" role="status" aria-live="polite"></div></div></div></div></div>"#,
        swap_page::STYLE, tlogo(&a0, &s0), tlogo(&a1, &s1), esc(&s0), esc(&s1), esc(&dex_lbl), esc(&cname), esc(&fee), esc(&key), esc(&s0), esc(&s1), esc(&a0), esc(&a1), esc(&cname), start_range(&qm, stable, usual), bound("min", "Min price"), bound("max", "Max price"), box_(0, &s0, &a0), box_(1, &s1, &a1), words, esc(&s0), esc(&s1));
    ok(pg.render(&body), "public, max-age=30")
}

const STYLE: &str = r#".addgrid{display:grid;grid-template-columns:minmax(0,1fr) minmax(0,440px);gap:16px;align-items:start}.addgrid .col{display:grid;gap:16px;min-width:0}
.acard{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:16px 16px;display:grid;gap:12px}.ach{display:flex;justify-content:space-between;align-items:center;gap:12px}.ach b{font-size:var(--t-head)}.st{font-size:var(--t-foot);font-weight:600;padding:3px 12px;border-radius:999px;background:var(--card2);color:var(--soft)}.st.in{color:var(--green)}.st.out{color:var(--amber)}
.alchips{display:flex;gap:8px;flex-wrap:wrap}.alchips button,.simchips button{height:auto!important;padding:8px 12px;border:0;border-radius:999px;background:var(--fill);color:var(--soft);font:inherit;font-weight:600;cursor:pointer}.alchips button{display:flex;flex-direction:column;align-items:center;min-width:64px;gap:1px}.alchips button.on,.simchips button.on{background:var(--blue-soft);color:var(--blue)}.alchips button i{font-style:normal;font-size:var(--t-cap);color:var(--green);font-weight:400;min-height:14px}
.bnds{display:grid;grid-template-columns:1fr 1fr;gap:12px}.bnd{background:var(--card2);border-radius:var(--r-in);padding:12px 12px}.bh{display:flex;justify-content:space-between;font-size:var(--t-foot);color:var(--mute);margin-bottom:8px}.bh em{font-style:normal}.bi{display:flex;align-items:center;gap:8px}.bi input{flex:1;min-width:0;width:100%;background:transparent!important;border:0!important;box-shadow:none!important;padding:0!important;height:auto!important;text-align:center;font-size:var(--t-head);font-weight:600;font-family:var(--font);font-variant-numeric:tabular-nums;color:var(--text)}.stp{flex:none;width:30px;height:30px!important;padding:0!important;border-radius:50%;border:1px solid var(--line2);background:var(--card);color:var(--text);font-size:var(--t-title3);line-height:1;cursor:pointer}
.st[hidden]{display:none}.simrow{display:flex;justify-content:flex-start;align-items:center;gap:12px;flex-wrap:wrap}.simchips{display:flex;gap:8px}
.earn .qr b{font-family:var(--font);font-variant-numeric:tabular-nums}.fld .usd{color:var(--mute);font-size:var(--t-foot);min-height:16px;margin-top:4px}.fld .bal{color:var(--mute);font-size:var(--t-foot);font-family:var(--font);font-variant-numeric:tabular-nums}.fld .bal a{color:var(--blue);font-weight:600;margin-left:8px;cursor:pointer}.tkb.stat{cursor:default}.zapnote{font-size:var(--t-sub);color:var(--soft);min-height:0}.zapnote:empty{display:none}
/* polish */
.bgform[hidden],#bg[hidden],#bg-to[hidden]{display:none!important}#bg .pk{margin-bottom:76px;border-radius:var(--r);max-height:min(82vh,560px);display:flex;flex-direction:column;overflow:hidden}#bg-list{overflow-y:auto;flex:1;min-height:0;-webkit-overflow-scrolling:touch;padding:4px 8px 10px}@media (min-width:1001px){#bg .pk{margin-bottom:0;align-self:center}#bg{align-items:center}}
.e3{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:8px}.e3>div{background:var(--card2);border-radius:var(--r-in);padding:8px 12px;display:flex;flex-direction:column;gap:1px}.e3 span{font-size:var(--t-cap);font-weight:600;letter-spacing:0;text-transform:none;color:var(--mute)}.e3 b{font-size:var(--t-head);font-weight:600;font-family:var(--font);font-variant-numeric:tabular-nums}.earn .qdet{margin:0;border:0;background:none;padding:0}
.bgbtn{width:100%;height:var(--ctl);border-radius:999px;border:0;background:var(--fill);color:var(--text);font:inherit;font-size:var(--t-sub);font-weight:600;cursor:pointer}.bgbtn:hover{border-color:var(--mute);background:var(--card2)}.bgrow{display:flex;justify-content:space-between;align-items:center;gap:10px;width:100%;height:auto!important;min-height:48px;padding:8px 10px;border:0;background:none;color:var(--text);border-radius:var(--r-in);cursor:pointer;font:inherit;text-align:left}.bgrow:hover{background:var(--card)}.bgrow .bgl{display:flex;align-items:center;gap:10px;min-width:0}.bgrow b{display:block;font-size:var(--t-sub);line-height:1.2}.bgrow i{display:block;font-style:normal;color:var(--mute);font-size:var(--t-foot)}.bgrow .tr{text-align:right;font-family:var(--font);font-variant-numeric:tabular-nums}.bgform{padding:14px;display:grid;gap:10px}.bgform .fld input.big{width:100%}
.ulogo{position:relative;flex:none;width:20px;height:20px;border-radius:50%;background:var(--card2);border:1px solid var(--line);overflow:hidden;display:inline-flex;align-items:center;justify-content:center}.ulogo em{font-style:normal;font-size:var(--t-cap2);font-weight:600;color:var(--mute)}.ulogo img{position:absolute;inset:0;width:100%;height:100%;object-fit:cover;background:#fff}
.ulogo.md{width:28px;height:28px}.ulogo.md em{font-size:var(--t-cap)}.bgico{position:relative;flex:none;width:28px;height:28px}.bgico .cbg{position:absolute;right:-3px;bottom:-2px;width:14px;height:14px;border-radius:50%;border:1.5px solid var(--card);background:var(--card);object-fit:cover}
.bgto{display:grid;grid-template-columns:1fr 1fr;gap:2px;padding:3px;border-radius:999px;background:var(--fill)}.bgto button{display:inline-flex;align-items:center;justify-content:center;gap:7px;height:34px!important;min-height:0;padding:0 12px!important;border-radius:999px!important;border:0!important;background:none!important;color:var(--soft);font:inherit;font-size:var(--t-sub);font-weight:600;cursor:pointer}.bgto button:hover{color:var(--text)}.bgto button.on{background:var(--seg)!important;color:var(--text)}
.tkb.stat{display:inline-flex;align-items:center;gap:6px}
.ach b{font-size:var(--t-title3);font-weight:600;letter-spacing:var(--tight)}.st{font-size:var(--t-foot);font-weight:600;letter-spacing:0;padding:4px 12px}.st.in{background:color-mix(in srgb,var(--blue) 14%,transparent)}.st.out{background:rgba(220,150,40,.16)}
.alchips{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:8px}.alchips button{min-width:0;padding:12px 4px!important;border-radius:var(--r)!important;background:var(--card2)!important;border:1.5px solid transparent!important;gap:3px}.alchips button b{font-size:var(--t-head);font-weight:600;letter-spacing:var(--tight);color:var(--text)}.alchips button i{font-size:var(--t-foot);font-weight:600}
.alchips button.on{background:var(--blue-soft)!important;color:var(--blue)}
.bnd{border-radius:var(--r);padding:12px 16px}.bh{font-size:var(--t-cap);font-weight:600;letter-spacing:0;text-transform:none}.bh em{letter-spacing:0;text-transform:none;font-weight:600;color:var(--soft)}.bi input{font-size:var(--t-title3);font-weight:600}.stp{width:34px;height:34px!important;border:0!important;background:var(--card)!important;box-shadow:0 1px 3px rgba(0,0,0,.18);font-weight:600}
.simchips{flex:1;display:grid;grid-template-columns:repeat(3,minmax(0,1fr))}.simchips button{padding:8px 4px!important;border-radius:var(--r-in)!important;background:var(--fill)!important;border:0!important;font-weight:600}.simchips button.on{background:var(--blue-soft)!important;color:var(--blue)}
.earn .qr span{font-size:var(--t-sub)}.earn .qr b{font-size:var(--t-head);font-weight:600}
.fld>label,.fh label{font-size:var(--t-foot);font-weight:600;letter-spacing:0}.tkb.stat{font-weight:600}
@media (max-width:900px){.addgrid{grid-template-columns:minmax(0,1fr)}.acard{border-radius:0;border-left:0;border-right:0;margin:0 -6px}.bnds{grid-template-columns:1fr 1fr}}
.seg2{display:inline-flex;flex:none;gap:2px;padding:3px;border-radius:999px;background:var(--fill)}.seg2[hidden],.tkb[hidden]{display:none!important}.seg2 button{height:34px!important;padding:0 12px!important;border:0!important;border-radius:999px!important;background:none!important;color:var(--mute);font:inherit;font-size:var(--t-sub);font-weight:600;cursor:pointer}.seg2 button.on{background:var(--seg)!important;color:var(--text);box-shadow:0 1px 3px rgba(0,0,0,.25)}
/* The range bar: the price stays in the middle, the two thumbs move on their own (blue: what is held in the second token, below the price; green: the first token, above it; amber: out of range), the scale only changes when a range no longer fits. */
.alnow{display:flex;justify-content:center;align-items:center;gap:8px;flex-wrap:wrap;font-size:var(--t-sub);font-weight:600;color:var(--text);font-variant-numeric:tabular-nums}
.rng{position:relative;height:44px;touch-action:pan-y;user-select:none;-webkit-user-select:none}.rng .rail{position:absolute;left:0;right:0;top:18px;height:8px;border-radius:4px;background:var(--card2)}
.rng .fill{position:absolute;top:18px;height:8px;border-radius:4px;background:linear-gradient(90deg,var(--blue) var(--at,50%),var(--green) var(--at,50%));transition:left .12s,width .12s}.rng.out .fill{background:var(--amber)}
.rng .mark{position:absolute;left:50%;top:6px;width:2px;height:32px;margin-left:-1px;border-radius:1px;background:var(--text)}
.rng .th{position:absolute;top:0;width:44px;height:44px;margin-left:-22px;cursor:ew-resize;touch-action:none;transition:left .12s;outline:0}.rng .th::after{content:"";position:absolute;left:11px;top:11px;width:22px;height:22px;box-sizing:border-box;border-radius:50%;background:#fff;border:4px solid var(--blue);box-shadow:0 2px 6px rgba(0,0,0,.35)}.rng .th[data-h=hi]::after{border-color:var(--green)}.rng.out .th::after{border-color:var(--amber)}
.rng .th:focus-visible::after{outline:2px solid var(--text);outline-offset:2px}
.rng:has(#al-band:not([style])) :is(.th,.mark){visibility:hidden}.rng .th[data-h=lo]{clip-path:inset(0 var(--cut,0px) 0 0)}.rng .th[data-h=hi]{clip-path:inset(0 0 0 var(--cut,0px))}.rng.drag .fill,.rng.drag .th{transition:none}
.rngl{position:relative;height:18px;font-size:var(--t-foot);font-weight:600;color:var(--soft);font-variant-numeric:tabular-nums}.rngl span{position:absolute;top:0;white-space:nowrap;transform:translateX(-50%)}
.rngl{margin-top:-10px}html.embed .acard{padding:14px;gap:10px}html.embed .alchips button{min-height:54px;padding:6px 8px}html.embed .bnd{padding:9px 10px}html.embed .bh{margin-bottom:4px}
.alchips button{min-height:64px;justify-content:center}.als.on{border-color:var(--blue)!important;background:color-mix(in srgb,var(--blue) 12%,transparent)!important}.alchips .als i{color:var(--mute)}.alchips .als b{font-size:var(--t-sub);overflow:hidden;text-overflow:ellipsis;white-space:nowrap;max-width:100%}
/* No dead space: a one line header, the range and the deposit side by side, the earnings full width underneath. */
.addhead{display:flex!important;flex-direction:row!important;justify-content:flex-start!important;text-align:left;align-items:center;flex-wrap:wrap;gap:4px 12px;padding:4px 0 8px!important;margin:0!important;min-height:0!important}
.addgrid{align-items:stretch!important}.addgrid>.col:first-child{display:contents}.addgrid>.col:last-child{display:contents}
.addgrid .acard{align-content:start}@media (min-width:901px){.addgrid .acard:not(#sim){grid-row:1}}
.addgrid>.col:first-child>.acard:not(#sim){grid-column:1;order:1}.addgrid>.col:last-child>.acard{grid-column:2;order:2}
.addgrid #sim{grid-column:1/-1;order:3}@media (min-width:901px){.addgrid #sim{grid-row:2}}
.addgrid #sim .e3{grid-template-columns:repeat(3,minmax(0,1fr))}
@media (max-width:900px){.addgrid{grid-template-columns:minmax(0,1fr)!important}.addgrid>.col:first-child>.acard:not(#sim),.addgrid>.col:last-child>.acard,.addgrid #sim{grid-column:1;grid-row:auto}}
/* Words the way ui.rs has them: one title, semibold for names, prices and amounts, regular for everything that explains them. */
.addhead .ah{display:flex;align-items:center;gap:12px;min-width:0}.addhead h1{margin:0;font-size:var(--t-title3)!important;font-weight:600;line-height:1.25;letter-spacing:var(--tight)}.addhead .ah .muted{display:block;font-size:var(--t-foot);line-height:1.35}.alogos{display:flex;flex:none}.alogos .ulogo{width:34px;height:34px;box-shadow:0 0 0 2px var(--bg)}.alogos .ulogo+.ulogo{margin-left:-10px}html.embed .addhead{padding:0 48px 12px 2px!important}
.alnow{font-weight:400;color:var(--soft)}.alnow b{font-weight:600;color:var(--text);font-size:var(--t-body)}
.rngl,.bh,.bh em,.fld .fh label,.e3 span,.alchips button i,.alchips .als i,.fld .bal,.fld .usd{font-size:var(--t-foot);font-weight:400;letter-spacing:0;color:var(--mute)}.rngl{color:var(--soft)}.fld .fh label{color:var(--text)}.alchips button:not(.als) i{color:var(--green)}
.alchips button b,.alchips .als b{font-size:var(--t-sub);font-weight:600;letter-spacing:0;line-height:1.25}.alchips button i{line-height:1.25}
.bi input,.e3 b,.earn .qr b{font-size:var(--t-body);font-weight:600}.stp{font-size:var(--t-body);font-weight:400}
.ach b{font-size:var(--t-body);letter-spacing:0}.st{font-weight:400}.seg2 button,.simchips button,.bgbtn{font-size:var(--t-sub);font-weight:600}.seg2 button.on,.simchips button.on{font-weight:600}
/* The range as on a phone: the two prices with one stepper each, then one track to pick a width and one for a single token. */
.rngl{display:none}.alnow b{font-size:var(--t-sub)}.addgrid .acard:has(.rng){gap:10px}
.bnds{gap:8px}.bnds.long .bi{flex-wrap:wrap}.bnds.long .bi input{flex:1 0 100%}.bnds.long .stpr{width:100%}.bnds.long .stpr .stp{flex:1}.bnd,html.embed .bnd{padding:10px 10px 10px 14px;background:var(--fill)}.bh,html.embed .bh{margin:0 0 2px}.bi{gap:6px}.bi input{text-align:left;font-size:var(--t-title3)}
.stpr{display:inline-flex;flex:none;align-items:center;height:32px;border-radius:999px;background:var(--card);overflow:hidden}.stpr .stp{width:38px;height:32px!important;min-height:0;border-radius:0;background:none!important;box-shadow:none;transform:none}.stpr .stp+.stp{box-shadow:inset 1px 0 0 var(--line)}.stpr .stp:hover{background:var(--fill)!important}.stpr svg{width:15px;height:15px;fill:none;stroke:currentColor;stroke-width:2.4;stroke-linecap:round}
.alchips{grid-template-columns:repeat(4,minmax(0,1fr));gap:2px;padding:3px;border-radius:var(--r);background:var(--fill)}.alchips.one{grid-template-columns:repeat(2,minmax(0,1fr));border-radius:999px}
.alchips button,html.embed .alchips button{min-height:46px;padding:4px!important;gap:0;border:0!important;border-radius:calc(var(--r) - 3px)!important;background:none!important}.alchips.one button,html.embed .alchips.one button{min-height:34px;border-radius:999px!important}
.alchips button.on,html.embed .alchips button.on,.alchips .als.on{background:var(--seg)!important;box-shadow:0 1px 3px rgba(0,0,0,.18)}.alchips button:not(.on) b{color:var(--soft)}
/* Pay with any token: a sheet that stands on the bottom edge, one box like Swap, one button. */
#bg{align-items:flex-end}#bg .pk{width:100%;max-width:520px;background:var(--bg);border-width:1px 0 0;border-radius:var(--r) var(--r) 0 0;padding-bottom:env(safe-area-inset-bottom)}html.embed #bg .pk{max-width:none;margin-bottom:0}#bg .pkh{align-items:center;justify-content:space-between;padding:14px 14px 6px 16px;border:0}#bg .pkh b{font-size:var(--t-head);font-weight:600}
#bg-x{width:32px;height:32px;min-height:0;padding:0;border-radius:50%}#bg-x svg{width:14px;height:14px;fill:none;stroke:currentColor;stroke-width:2.6;stroke-linecap:round}#bg-list:empty,#bg-msg:empty{display:none}#bg-list .bgrow:hover{background:var(--fill)}
#bg .bgform{padding:8px 14px 18px;gap:12px;grid-template-columns:minmax(0,1fr)}#bg-bal{color:var(--mute);font-size:var(--t-foot);font-variant-numeric:tabular-nums}#bg-max{color:var(--blue);font-weight:600;margin-left:8px;cursor:pointer}#bg-lbl{font-weight:400;color:var(--mute)}#bg-form .fld input.big{font-size:var(--t-title);width:auto;flex:1;min-width:0}#bg-tok{max-width:60%}#bg-tok span{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
@media (min-width:1001px){html:not(.embed) #bg{align-items:center}html:not(.embed) #bg .pk{border-width:1px;border-radius:var(--r)}}
.fld .usd{margin-top:0}.acard .fld{border:0;background:var(--card2)}.acard .fld:focus-within{box-shadow:0 0 0 2px var(--blue)}.fh:has(>.bal){margin-bottom:2px}.fh>.bal{display:flex;align-items:center;flex:1;min-width:0;white-space:nowrap}.fh>.bal a:first-of-type{margin-left:auto}.fh:has(>.bal:empty){display:none}#al-msg:empty{display:none}html.embed .addhead{position:sticky;top:-1px;z-index:20;background:var(--bg)}.fld .usd:empty::before{content:"$0"}
"#;

pub const JS: &str = r##"(function(){var r=document.getElementById('lp');if(!r||r.dataset.init)return;r.dataset.init='1';
var $=function(i){return document.getElementById(i)},enc=encodeURIComponent,POOL=r.dataset.pool;
var wasN=false,st={side:0,amt:['',''],mode:'range',range:'5',min:'',max:'',usd:'1000'},plan=null,ctl=null,timer=null,busy=false,seq=0,rel=r.dataset.low?'&lowPct='+enc(r.dataset.low)+'&highPct='+enc(r.dataset.high):'',one='',payAs='',stale=false,refit=true,W=0,STB=r.dataset.stable?'&stable=1':'';if(r.dataset.range)st.range=r.dataset.range;
var CHN=String(r.dataset.chain).toLowerCase(),SOL=CHN==='solana',SUI=CHN==='sui';
var cw=function(){var g=function(n){var m=document.cookie.match(new RegExp('(?:^|; )'+n+'=([^;]+)'));return m?decodeURIComponent(m[1]):''};if(SUI){var u=g('btb_sui');return /^0x[0-9a-fA-F]{64}$/.test(u)?u:''}if(!SOL)return g('btb_wallet');var s=g('btb_sol')||g('btb_wallet');return /^[1-9A-HJ-NP-Za-km-z]{32,44}$/.test(s)?s:''};
var px=function(x){x=+x;if(!isFinite(x))return '-';if(x>=1000)return Math.round(x).toLocaleString('en-US');return String(parseFloat(x.toPrecision(5)))};
var amt=function(x){x=+x;if(!isFinite(x))return '0';if(x>=1000)return Math.round(x).toLocaleString('en-US');return String(parseFloat(x.toPrecision(6)))};
var usd=function(x){x=x==null?NaN:+x;if(!isFinite(x))return '-';var a=Math.abs(x);return (x<0?'-':'')+'$'+(a>=100?Math.round(a).toLocaleString('en-US'):a.toFixed(2))};
var pc=function(x){x=x==null?NaN:+x;return isFinite(x)?(x>=100?Math.round(x).toLocaleString('en-US'):x.toFixed(1))+'%':'-'};
function say(t,c){var m=$('al-msg');m.textContent=t||'';m.className='swmsg'+(c?' '+c:'')}
function go(t,dis){[0,1].forEach(function(k){$('al-amt'+k).setAttribute('aria-invalid',!!plan&&t==='Not enough '+(plan.syms||[])[k])});var b=$('al-go');b.textContent=t;b.disabled=!!dis}
function rangeQ(){return (st.mode==='custom'&&parseFloat(st.min)>0?'&mode=custom&min='+enc(st.min)+'&max='+enc(parseFloat(st.max)>0?st.max:1e30):'&range='+enc(st.range))+(one?'&one='+one:'')}
r._rangeQ=rangeQ;
function qs(){var n=rel;wasN=!!rel;return n+'&pool='+enc(POOL)+'&side='+st.side+'&amount='+enc(st.amt[st.side]||'')+'&usd='+enc(st.usd)+STB+(payAs?'&pay='+payAs:'')+rangeQ()}
var turned=false;function up(x){return String(x||'').toUpperCase()}
function sides(P){if(turned||up(r.dataset.s0)===up(P.syms[0])||up(r.dataset.s0)!==up(P.syms[1]))return;turned=true;var f=function(k){return $('al-amt'+k).closest('.fld')},a=f(0),b=f(1);['label','.tkb'].forEach(function(q){var x=a.querySelector(q),y=b.querySelector(q),h=x.innerHTML;x.innerHTML=y.innerHTML;y.innerHTML=h});var o=r.querySelectorAll('.als span'),t=o[0].textContent;o[0].textContent=o[1].textContent;o[1].textContent=t}
var dp=function(x){x=+x;var a=Math.abs(x);if(a<0.005)return '0%';return (x>0?'+':'')+(a>=1000?Math.round(x).toLocaleString('en-US'):x.toFixed(a<1?2:1))+'%'};
function paint(){var P=plan;if(!P)return;sides(P);var s0=P.syms[0],s1=P.syms[1],rg=P.range;
 $('al-now').innerHTML='Now <b>'+px(P.price1Per0)+'</b> '+(s1+' per '+s0).replace(/[<&]/g,'');
 var V=P.view;if(!drag)bar(rg.low,rg.high);
 var os=r.querySelectorAll('.als');for(var q=0;q<2;q++){var isOn=os[q].dataset.one===one;os[q].classList.toggle('on',isOn);os[q].setAttribute('aria-pressed',isOn)}
 for(var f=0;f<2;f++)$('al-amt'+f).closest('.fld').hidden=one==='above'?f===1:one==='below'?f===0:false;
 $('al-state').hidden=!!one||rg.full||rg.inRange!==false;
 if(document.activeElement!==$('al-min')&&document.activeElement!==$('al-max')){if(st.mode==='range'||one){$('al-min').value=rg.low==null?'0':px(rg.low).replace(/,/g,'');$('al-max').value=rg.high==null?'':px(rg.high).replace(/,/g,'');if(rg.high==null)$('al-max').value='∞'}}
 $('al-mind').textContent=V.minDistancePct==null?'':dp(V.minDistancePct);$('al-maxd').textContent=V.maxDistancePct==null?'':dp(V.maxDistancePct);
 var chips=r.querySelectorAll('.alr');for(var i=0;i<chips.length;i++){var pp=P.presets.filter(function(z){return z.range===chips[i].dataset.r})[0];chips[i].querySelector('i').textContent=pp&&pp.feeAprPct!=null?pc(pp.feeAprPct):'';chips[i].classList.toggle('on',!one&&st.mode==='range'&&chips[i].dataset.r===st.range)}
 for(var k=0;k<2;k++){var other=k!==st.side||!st.amt[st.side];var d=P.deposit;
  if(k!==st.side){$('al-amt'+k).value=d&&d[P.syms[k]]&&parseFloat(st.amt[st.side])>0?amt(d[P.syms[k]].amount).replace(/,/g,''):''}
  $('al-usd'+k).textContent=V.amountsUsd[k]>0?usd(V.amountsUsd[k]):'';
  var bal=P.balances&&P.balances[P.syms[k]];$('al-bal'+k).innerHTML=(cw()&&bal!=null)?'Balance '+amt(bal)+(P.heldAs&&P.heldAs[P.syms[k]]?' '+P.heldAs[P.syms[k]]:'')+(P.parts&&P.parts[P.syms[k]]?' <a data-max="'+k+'" data-part="0">25%</a> <a data-max="'+k+'" data-part="1">50%</a>':'')+' <a data-max="'+k+'">Max</a>':''}
 var pc2=P.payChoice;if(pc2&&cw()&&!payAs)payAs=pc2.used;for(var w=0;w<2;w++){var sg=$('al-pay'+w),me=!!(pc2&&P.syms[w]===pc2.symbol);sg.hidden=!me;sg.parentNode.querySelector('.tkb').hidden=me;if(me){var us=payAs||pc2.used,mk=function(v,t){return '<button type="button" data-pay="'+v+'" aria-pressed="'+(us===v)+'"'+(us===v?' class="on"':'')+'>'+String(t).replace(/[<&]/g,'')+'</button>'},ht=mk('native',pc2.native)+mk('wrapped',pc2.symbol);if(sg._h!==ht){sg._h=ht;sg.innerHTML=ht}}}
 var tot=V.depositUsd;
 var sim=P.sim||{},U=P.simAmountUsd,apr=sim.feeAprPct,E=V.earn||{};$('al-aprh').textContent=apr!=null?(tot>0?'on '+usd(U)+' · ':'')+pc(apr)+' APR':'';
 $('al-simrow').style.display=tot>0||one?'none':'flex';
 $('al-earn').innerHTML=one?'<p class="muted" style="margin:0">'+V.notes[one].replace(/[<&]/g,'')+'</p>':apr==null?'':('<div class="e3"><div><span>Day</span><b>'+usd(E.dayUsd)+'</b></div><div><span>Month</span><b>'+usd(E.monthUsd)+'</b></div><div><span>Year</span><b>'+usd(E.yearUsd)+'</b></div></div><details class="qdet"><summary><span>Risk and details</span><span class="chev"></span></summary><div class="qr"><span>Time in range</span><b>'+pc(sim.timeInRangePct)+'</b></div><div class="qr"><span>Rebalances in 30 days</span><b>'+(sim.expectedRebalances==null?'-':sim.expectedRebalances)+'</b></div><div class="qr"><span>Loss at a typical move</span><b>'+pc(sim.impermanentLossAtTypicalMovePct)+'</b></div><div class="qr"><span>Net against holding</span><b class="'+(sim.netVsHoldUsd==null?'':sim.netVsHoldUsd>=0?'ok':'warn')+'">'+usd(sim.netVsHoldUsd)+'</b></div></details>');
 var z=P.zap;$('al-zap').textContent=z?('You hold no '+z.to+'. Swaps '+amt(z.swapAmount)+' '+z.from+' for '+z.to+' first, then adds both.'):P.payWith&&P.deposit?('Paid with '+P.payWith+' from your wallet. Whatever is not used comes back.'):'';
 var has=parseFloat(st.amt[st.side])>0;
 if(!cw())go('Connect wallet',false);else if(!has)go('Enter an amount',true);else if(P.buildError)go('Not available',true),say(P.buildError,'err');else if(P.short){var sh=P.short;go('Not enough '+sh.symbol,true);say(sh.toOpen?'Opening this also takes about '+amt(sh.toOpen)+' SOL. '+(sh.keptByPool>0?amt(sh.keptByPool)+' of it opens a new price range and does not come back. ':'Most of it comes back when you close. ')+(parseFloat(sh.max)>0?'You can add up to '+amt(sh.max)+' SOL.':''):'You hold '+amt(sh.have)+' '+(sh.as||sh.symbol)+'.','err')}else if(stale)$('al-go').disabled=true;else{say('');go(z?'Swap and add liquidity':'Add liquidity',false)}}
/* The change is shown at once, worked out here from the last price; the server's exact answer follows and only then can it be sent. */
function guess(){var P=plan;if(!P)return;var p=P.price1Per0,t=Math.pow(1.0001,P.tickSpacing||1),h=Math.sqrt(t),lo=null,hi=null,V=P.view;
 if(st.mode==='custom'){lo=parseFloat(st.min);hi=parseFloat(st.max);if(!(lo>p*1e-12))lo=null;if(!(hi<p*1e12))hi=null}else if(st.range==='tick'){lo=p/h;hi=p*h}else if(st.range!=='full'){lo=p*(1-st.range/100);hi=p*(1+st.range/100)}
 if(lo!=null&&lo<=0)lo=null;if(lo!=null&&hi!=null&&hi<=lo)return;
 var wd=lo!=null&&hi!=null?Math.max(hi/lo,t):t;if(one==='above'){lo=Math.max(lo||0,p*h);if(hi!=null&&hi<=lo)hi=lo*wd}else if(one==='below'){hi=Math.min(hi==null?1/0:hi,p/h);if(lo!=null&&lo>=hi)lo=hi/wd}
 P.range={one:one,full:lo==null&&hi==null,low:lo,high:hi,inRange:!one&&(lo==null||lo<=p)&&(hi==null||hi>=p)};
 V.minDistancePct=lo==null?null:(lo/p-1)*100;V.maxDistancePct=hi==null?null:(hi/p-1)*100;
 if(st.mode==='custom'){if(document.activeElement!==$('al-min'))$('al-min').value=lo==null?'0':px(lo).replace(/,/g,'');if(document.activeElement!==$('al-max'))$('al-max').value=hi==null?'∞':px(hi).replace(/,/g,'')}
 var x=parseFloat(st.amt[st.side]),A=[0,0],a=Math.sqrt(lo||0),b=hi==null?1/0:Math.sqrt(hi),q=Math.max(a,Math.min(b,Math.sqrt(p))),n0=1/q-1/b,n1=q-a;P.deposit=null;
 if(x>0&&(st.side?n1:n0)>0){A=st.side?[x/n1*n0,x]:[x,x/n0*n1];P.deposit={};P.syms.forEach(function(s,i){P.deposit[s]={amount:A[i]}})}
 V.amountsUsd=[A[0]*P.usd[0],A[1]*P.usd[1]];V.depositUsd=V.amountsUsd[0]+V.amountsUsd[1];var U=P.simAmountUsd=V.depositUsd||+st.usd;
 var pr=st.mode==='range'&&P.presets.filter(function(z){return z.range===st.range})[0],apr=one?null:pr?pr.feeAprPct:(P.sim||{}).feeAprPct;
 P.sim=Object.assign({},P.sim,{feeAprPct:apr});V.earn=apr==null?null:{dayUsd:U*apr/36500,monthUsd:U*apr/1200,yearUsd:U*apr/100};
 P.zap=P.short=P.buildError=null;stale=true;paint()}
async function load(){var my=++seq;if(ctl)ctl.abort();ctl=new AbortController();try{var x=await fetch('/pools/lp/plan?'+qs(),{signal:ctl.signal,credentials:'same-origin',cache:'no-store'});var j=await x.json();if(my!==seq)return;if(!x.ok){say(j.error||'Could not load','err');return}plan=j;stale=false;if(wasN&&j.range.low!=null&&j.range.high!=null){rel='';st.mode='custom';st.min=String(j.range.low);st.max=String(j.range.high);$('al-min').value=px(j.range.low).replace(/,/g,'');$('al-max').value=px(j.range.high).replace(/,/g,'')}paint();clearTimeout(prep);prep=setTimeout(ready,700)}catch(e){if(my===seq&&stale)say('Could not update. Check your connection and tap again.','err')}}
function later(){clearTimeout(timer);timer=setTimeout(load,300)}
function onAmt(k){return function(e){var v=e.target.value.replace(/[^0-9.]/g,'');if(e.target.value!==v)e.target.value=v;st.side=k;st.amt[k]=v;st.amt[1-k]='';if(!v)$('al-amt'+(1-k)).value='';later();guess()}}
$('al-amt0').addEventListener('input',onAmt(0));$('al-amt1').addEventListener('input',onAmt(1));
/* The bar: W is half its width in log price, with the price in the middle. */
var rng=$('al-rng'),TH=rng.querySelectorAll('.th'),drag=null;
function xOf(v){return Math.max(0,Math.min(100,50+Math.log(v/plan.price1Per0)/W*50))}
/* A price too long for its box gets the whole line, with minus and plus under it. Both boxes change together, and never back while a hand is on them. */
var pen=document.createElement('canvas').getContext('2d'),fitq=false;
function fit(){if(fitq)return;fitq=true;Promise.resolve().then(function(){fitq=false;var I=[$('al-min'),$('al-max')],B=I[0].closest('.bnds'),was=B.classList.contains('long');if(!I[0].offsetWidth)return;B.classList.remove('long');
 var c=getComputedStyle(I[0]);pen.font=c.fontWeight+' '+c.fontSize+' '+c.fontFamily;var long=I.some(function(i){return pen.measureText(i.value).width+4>i.clientWidth});if(long||was&&(drag||I.indexOf(document.activeElement)>=0))B.classList.add('long')})}
addEventListener('resize',fit);['al-min','al-max'].forEach(function(i){$(i).addEventListener('input',fit)});
function bar(lo,hi){fit();var p=plan.price1Per0,a=lo==null?null:Math.log(lo/p),b=hi==null?null:Math.log(hi/p),need=Math.max(a==null?0:Math.abs(a),b==null?0:Math.abs(b));
 if(!drag){if(refit||!W||need>W*0.96||(need&&need<W*0.12)){W=(need||0.4)*1.45}refit=false}
 var x=a==null?0:xOf(lo),y=b==null?100:xOf(hi);$('al-band').style.left=x+'%';$('al-band').style.width=Math.max(0.6,y-x)+'%';$('al-band').style.setProperty('--at',(one==='above'?0:one==='below'?100:Math.max(0,Math.min(100,(50-x)/Math.max(0.6,y-x)*100)))+'%');TH[0].style.left=x+'%';TH[1].style.left=y+'%';
 var gap=(y-x)/100*rng.clientWidth;rng.style.setProperty('--cut',Math.max(0,22-gap/2)>0?Math.min(11,22-gap/2)+'px':'0px');
 rng.classList.toggle('out',!one&&(a>0||b!=null&&b<0));
 var L=$('al-lo'),H=$('al-hi');L.textContent=a==null?'No limit':dp((lo/p-1)*100);H.textContent=b==null?'No limit':dp((hi/p-1)*100);
 [[L,x],[H,y]].forEach(function(q){var w=rng.clientWidth,h=q[0].offsetWidth/2;q[0].style.left=Math.max(h,Math.min(w-h,q[1]/100*w))+'px'});
 var c=L.offsetLeft,e=H.offsetLeft,g=(L.offsetWidth+H.offsetWidth)/2+8-(e-c);if(g>0){L.style.left=Math.max(L.offsetWidth/2,c-g/2)+'px';H.style.left=Math.min(rng.clientWidth-H.offsetWidth/2,e+g/2)+'px'}}
function round(v){var p=plan.price1Per0,d=(v/p-1)*100,s=W<0.02?0.01:W<0.2?0.1:0.5,o=p*(1+Math.round(d/s)*s/100);return o>0?o:v}
function put(lo,hi){bar(lo,hi);$('al-min').value=lo==null?'0':px(lo).replace(/,/g,'');$('al-max').value=hi==null?'∞':px(hi).replace(/,/g,'');var p=plan.price1Per0;$('al-mind').textContent=lo==null?'':dp((lo/p-1)*100);$('al-maxd').textContent=hi==null?'':dp((hi/p-1)*100)}
function keep(lo,hi){rel='';st.mode='custom';st.min=String(lo==null?1e-30:lo);st.max=String(hi==null?1e30:hi);guess();load()}
[0,1].forEach(function(k){var t=TH[k];
 t.addEventListener('pointerdown',function(e){if(!plan||e.button)return;e.preventDefault();var g=plan.range,b=rng.getBoundingClientRect();if(ctl)ctl.abort();seq++;clearTimeout(timer);drag={k:k,dx:e.clientX-(b.left+parseFloat(t.style.left)/100*b.width),b:b,lo:g.low,hi:g.high,moved:false};rng.classList.add('drag');try{t.setPointerCapture(e.pointerId)}catch(_){}});
 t.addEventListener('pointermove',function(e){if(!drag||drag.k!==k)return;var f=Math.max(0,Math.min(1,(e.clientX-drag.dx-drag.b.left)/drag.b.width)),v=round(plan.price1Per0*Math.exp((f*2-1)*W)),h1=Math.pow(1.0001,(plan.tickSpacing||1)/2);if(one==='above')v=Math.max(v,plan.price1Per0*h1);if(one==='below')v=Math.min(v,plan.price1Per0/h1);drag.moved=true;
  if(k===0)drag.lo=drag.hi==null?v:Math.min(v,drag.hi*0.9999);else drag.hi=drag.lo==null?v:Math.max(v,drag.lo*1.0001);put(drag.lo,drag.hi)});
 var end=function(){if(!drag||drag.k!==k)return;var d=drag;drag=null;rng.classList.remove('drag');if(d.moved)keep(d.lo,d.hi);else load()};
 t.addEventListener('pointerup',end);t.addEventListener('pointercancel',end);
 t.addEventListener('keydown',function(e){var d=/Right|Up/.test(e.key)?1:/Left|Down/.test(e.key)?-1:0;if(!d||!/^Arrow/.test(e.key))return;e.preventDefault();r.querySelector('.stp[data-n="'+(k?'max':'min')+'"][data-d="'+d+'"]').click()})});
function custom(){rel='';st.mode='custom';st.min=$('al-min').value.replace(/,/g,'');st.max=$('al-max').value.replace(/,/g,'');guess();later()}
$('al-min').addEventListener('input',custom);$('al-max').addEventListener('input',custom);
r.addEventListener('click',function(e){var b=e.target.closest('button,a');if(!b)return;
 if(b.classList.contains('als')){if(one&&st.mode==='custom')st.mode='range';one=one===b.dataset.one?'':b.dataset.one;rel='';refit=true;if(one){var w=one==='above'?0:1;if(st.side!==w){st.side=w;st.amt=['','']}$('al-amt0').value=st.amt[0];$('al-amt1').value=st.amt[1]}guess();load()}
 else if(b.classList.contains('alr')){rel='';one='';refit=true;st.mode='range';st.range=b.dataset.r;guess();load()}
 else if(b.classList.contains('stp')){if(!plan)return;var p0=plan.price1Per0,lo=plan.range.low,hi=plan.range.high,f=Math.pow(1.0001,plan.tickSpacing||1)-1;if(!STB)f=Math.max(f,0.01);f=1+b.dataset.d*f;if(lo==null&&hi==null){lo=p0*0.95;hi=p0*1.05}if(b.dataset.n==='min'){if(lo!=null)lo*=f}else if(hi!=null)hi*=f;if(lo==null||hi==null||hi>lo){rel='';st.mode='custom';st.min=String(lo==null?1e-30:lo);st.max=String(hi==null?1e30:hi);guess();later()}}
 else if(b.dataset.pay){payAs=b.dataset.pay;var c=plan&&plan.payChoice;if(c){c.used=payAs;plan.balances[c.symbol]=c.have[payAs];plan.max[c.symbol]=c.max[payAs];plan.heldAs[c.symbol]=payAs==='native'?c.native:null;guess()}load()}
 else if(b.dataset.u){st.usd=b.dataset.u;var cs=r.querySelectorAll('.simchips button');for(var i=0;i<cs.length;i++)cs[i].classList.toggle('on',cs[i]===b);guess();load()}
 else if(b.dataset.max!=null&&plan){var k=parseInt(b.dataset.max,10),pt=b.dataset.part!=null&&plan.parts&&plan.parts[plan.syms[k]],bal=(pt&&pt[b.dataset.part])||(plan.max&&plan.max[plan.syms[k]])||(plan.balances&&plan.balances[plan.syms[k]]);if(bal!=null){st.side=k;st.amt[k]=String(bal);st.amt[1-k]='';$('al-amt'+k).value=String(bal);guess();load()}}});
async function add(){if(busy)return;busy=true;var done=false,pay=payAs?'&pay='+payAs:'';say('');
 try{var side=st.side,amtv=st.amt[side];var sym=function(k){return plan.syms[k]};
  if(SOL&&plan&&plan.zap){go('Preparing...',true);var Pz=await window.btbPlan('/pools/lp/zap?pool='+enc(POOL)+'&token='+enc(sym(side))+'&amount='+enc(amtv)+rangeQ());window.__leave(Pz.fallback);return}
  if(plan&&plan.zap&&await window.btbCan(plan.chainId)){go('Preparing...',true);var Pa=await window.btbPlan('/pools/lp/zap?pool='+enc(POOL)+'&token='+enc(plan.zap.from)+'&amount='+enc(amtv)+rangeQ()).catch(function(){return null});
   if(Pa&&!Pa.fallback){await window.btbRun(Pa,{go:go,say:say});done=true;try{window.parent.__drDirty=1}catch(_){}go('Added',true);say('Done. Your position will show in Portfolio.','ok');fetch('/swap/done',{credentials:'same-origin'});return}}
  if(plan&&plan.zap){var z=plan.zap;go('Preparing swap...',true);var r1=await fetch('/swap/build?chain='+plan.chainId+'&from='+enc(z.from)+'&to='+enc(z.to)+'&amount='+enc(z.swapAmount),{credentials:'same-origin',cache:'no-store'});var P1=await r1.json();if(!r1.ok)throw new Error(P1.error||'Could not build the swap');
   if(P1.fallback){window.__leave(P1.fallback);return}
   say('Swap '+amt(z.swapAmount)+' '+z.from+' for '+z.to);await window.btbRun(P1,{go:go,say:say});amtv=z.lpAmount;if(plan.payChoice&&z.to===plan.payChoice.symbol)pay='&pay=wrapped';go('Waiting for balances...',true);await new Promise(function(f){setTimeout(f,3500)})}
  go('Preparing...',true);var P2=await window.btbPlan('/pools/lp/build?pool='+enc(POOL)+'&token='+enc(sym(side))+'&amount='+enc(amtv)+pay+rangeQ());
  if(P2.fallback){window.__leave(P2.fallback);return}
  await window.btbRun(P2,{go:go,say:say});done=true;try{window.parent.__drDirty=1}catch(_){}go('Added',true);say('Done. Your position will show in Portfolio.','ok');fetch('/swap/done',{credentials:'same-origin'})
 }catch(e){say(e&&e.code===4001?'Cancelled in your wallet. Nothing more was sent.':((e&&(e.shortMessage||e.message))||'Stopped'),'err')}
 finally{busy=false;if(!done)load()}}
/* Built and dry run while the person looks at the numbers, so the wallet opens on the press. */
var prep=null;function ready(){if(busy||stale||!plan||!cw()||$('al-go').disabled||!(parseFloat(st.amt[st.side])>0))return;var s=plan.syms[st.side],a=st.amt[st.side],z=plan.zap,tail='&amount='+enc(a);
 if(z&&SOL)return window.btbReady('/pools/lp/zap?pool='+enc(POOL)+'&token='+enc(s)+tail+rangeQ());
 if(z)return window.btbCan(plan.chainId).then(function(c){if(c&&!busy&&!stale)window.btbReady('/pools/lp/zap?pool='+enc(POOL)+'&token='+enc(z.from)+tail+rangeQ())});
 if(!SOL&&!SUI)window.btbCan(plan.chainId);window.btbReady('/pools/lp/build?pool='+enc(POOL)+'&token='+enc(s)+tail+(payAs?'&pay='+payAs:'')+rangeQ())}
['pointerenter','pointerdown','focus'].forEach(function(n){$('al-go').addEventListener(n,ready)});
$('al-go').addEventListener('click',function(){if(!cw()){var w=$('walletbtn');if(w)w.click();return}add()});
try{var f0=$('lp0');if(f0){plan=JSON.parse(f0.textContent);var L0=parseFloat(r.dataset.low),H0=parseFloat(r.dataset.high),m0=st.mode;if(L0<H0){st.mode='custom';st.min=String(plan.price1Per0*(1+L0/100));st.max=String(plan.price1Per0*(1+H0/100))}guess();st.mode=m0}}catch(e){plan=null}
load()})();
/* zap from any token: same chain (instant zap) or other chain (bridge + zap) */
(function(){var r=document.getElementById('lp');if(!r)return;var $=function(i){return document.getElementById(i)},enc=encodeURIComponent,POOL=r.dataset.pool,CH=String(r.dataset.chain).toLowerCase(),CNAME=r.dataset.cname||CH,S=[r.dataset.s0,r.dataset.s1],A=[r.dataset.a0||'',r.dataset.a1||''],sel=null,busy=false;
var majors=['USDC','USDT','WETH','ETH','DAI','WBTC','CBBTC','WBNB','BNB','USDG','USDE'];
var to=majors.indexOf(S[0].toUpperCase())>=0?S[0]:(majors.indexOf(S[1].toUpperCase())>=0?S[1]:S[0]);
var esc=function(x){return String(x==null?'':x).replace(/[&<>"']/g,function(c){return {'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]})};
var amt=function(x){x=+x;if(!isFinite(x))return '0';if(x>=1000)return Math.round(x).toLocaleString('en-US');return String(parseFloat(x.toPrecision(6)))};
var usd=function(x){x=+x;return isFinite(x)?'$'+(x>=100?Math.round(x).toLocaleString('en-US'):x.toFixed(2)):''};
var cn=function(c){c=String(c||'');if(c.toLowerCase()==='robinhoodchain')return 'Robinhood Chain';if(c.toLowerCase()==='bnb')return 'BNB Chain';return c.charAt(0).toUpperCase()+c.slice(1)};
var norm=function(c){return String(c||'').toLowerCase().replace(/[^a-z0-9]/g,'').replace(/(chain|mainnet)$/,'')};
var sameChain=function(t){return t&&norm(t.chain)===norm(CH)};
var tlogo=function(ch,addr,sym,cls){var l=esc((sym||'?').charAt(0).toUpperCase());var src=(addr&&/^0x[0-9a-fA-F]{40}$/.test(addr))?('/logo/token/'+enc(ch)+'/'+enc(addr)):(sym?('/logo/token/'+enc(ch)+'/'+enc(sym)):'');return '<span class="ulogo'+(cls?' '+cls:'')+'"><em>'+l+'</em>'+(src?'<img src="'+src+'" alt="" loading="lazy" onerror="this.remove()">':'')+'</span>'};
function say(t,c){var m=$('bg-msg');m.textContent=t||'';m.className='swmsg'+(c?' '+c:'')}
function go(t,d){var b=$('bg-go');b.textContent=t;b.disabled=!!d}
function ready(){var a=parseFloat($('bg-amt').value),l=$('bg-amt').value.length;/* A long number gets smaller, never cut. */$('bg-amt').style.fontSize=l>9?Math.max(15,Math.round(28*9/l))+'px':'';if(!sel||!(a>0)){go('Enter an amount',true);return}go(sameChain(sel)?'Add '+sel.symbol+' to the pool':'Move to '+CNAME+' and add',false);
 /* Built and dry run once the amount rests, so the wallet opens on the press. */
 clearTimeout(soon);soon=setTimeout(function(){if(!busy&&sel&&!$('bg').hidden&&parseFloat($("bg-amt").value)>0&&(SOLP||window.__eth()))window.btbReady(planUrl())},500)}
var soon=0;function planUrl(){var t=/^0x0+$/.test(sel.address)?sel.symbol:sel.address,a=enc($('bg-amt').value);
 return sameChain(sel)?'/pools/lp/zap?pool='+enc(POOL)+'&token='+enc(t)+'&amount='+a+(r._rangeQ?r._rangeQ():'&range=5'):'/pools/lp/bridge?fromChain='+enc(sel.chain)+'&toChain='+enc(CH)+'&tokenIn='+enc(t)+'&tokenOut='+enc(to)+'&amount='+a}
/* One close button at a time: the panel's own goes while this sheet is open. */
function outer(v){try{var x=window.parent!==window&&window.parent.document.getElementById('drx');if(x)x.style.visibility=v}catch(_){}}
function close(){$('bg').hidden=true;outer('')}
var SOLP=CH==='solana';if(SOLP){var bb=$('al-bring');if(bb)bb.textContent='Pay with any Solana token'}if(CH==='sui'&&$('al-bring'))$('al-bring').style.display='none';
var tries=0;$('al-bring').addEventListener('click',async function(){if(!document.cookie.match(SOLP?/btb_sol=|btb_wallet=[1-9A-HJ-NP-Za-km-z]{32}/:/btb_wallet=0x/)){var w=$('walletbtn');if(w)w.click();return}
 $('bg').hidden=false;outer('hidden');$('bg-form').hidden=true;say('');$('bg-list').innerHTML='<div class="ph2">Your tokens</div><div class="skel" style="height:48px;margin:6px"></div><div class="skel" style="height:48px;margin:6px"></div>';
 try{var x=await fetch('/swap/tokens?minUsd=0.05'+(SOLP?'&vm=solana':'&vm=evm'),{credentials:'same-origin',cache:'no-store'});var j=await x.json();var list=j.tokens||[];
  var same=[],other=[];list.forEach(function(t,i){t._i=i;(sameChain(t)?same:other).push(t)});
  var mk=function(t){var ico='<span class="bgico">'+tlogo(t.chain,t.address,t.symbol,'md')+'<img class="cbg" src="/logo/chain/'+enc(t.chain)+'" alt="" loading="lazy" onerror="this.remove()"></span>';
   return '<button type="button" class="bgrow" data-i="'+t._i+'"><span class="bgl">'+ico+'<span><b>'+esc(t.symbol)+'</b><i>'+esc(cn(t.chain))+'</i></span></span><span class="tr"><b>'+esc(amt(t.balance))+'</b><i>'+usd(t.usd)+'</i></span></button>'};
  if(!list.length&&j.state!=='ready'&&!$('bg').hidden&&(tries=(tries||0)+1)<20){setTimeout(function(){if(!$('bg').hidden&&$('bg-form').hidden)$('al-bring').click()},2000);return}tries=0;
  var h='';
  if(same.length)h+='<div class="ph2">On '+esc(CNAME)+'</div>'+same.map(mk).join('');
  if(other.length)h+='<div class="ph2">On other networks, moved to '+esc(CNAME)+' first</div>'+other.map(mk).join('');
  if(!h)h='<div class="muted" style="padding:16px">'+(j.state==='ready'?'No tokens found in your wallet.':'Still reading your wallet. Try again in a moment.')+'</div>';
  $('bg-list').innerHTML=h;$('bg-list')._l=list}catch(e){$('bg-list').innerHTML='<div class="muted" style="padding:16px">Could not load your tokens.</div>'}});
$('bg-x').addEventListener('click',close);$('bg-tok').addEventListener('click',function(){$('al-bring').click()});$('bg').addEventListener('click',function(e){if(e.target===$('bg'))close()});
$('bg-list').addEventListener('click',function(e){var b=e.target.closest('.bgrow');if(!b)return;sel=$('bg-list')._l[+b.dataset.i];$('bg-list').innerHTML='';$('bg-form').hidden=false;say('');
 var sc=sameChain(sel);
 $('bg-lbl').textContent='You pay';$('bg-tok').innerHTML=tlogo(sel.chain,sel.address,sel.symbol,'')+'<span>'+esc(sel.symbol)+'</span><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 9 6 6 6-6"/></svg>';
 $('bg-bal').innerHTML='Balance '+esc(amt(sel.balance))+' <a id="bg-max">Max</a>';$('bg-amt').value='';
 $('bg-to').hidden=sc;
 if(!sc){$('bg-to').innerHTML=S.map(function(t,i){return '<button type="button" data-t="'+esc(t)+'" class="'+(t===to?'on':'')+'">'+tlogo(CH,A[i],t,'')+'<span>Get '+esc(t)+'</span></button>'}).join('')}
 ready()});
$('bg-form').addEventListener('click',function(e){if(e.target.id==='bg-max'&&sel){$('bg-amt').value=sel.max||sel.balance;ready();return}var b=e.target.closest('#bg-to button');if(b){to=b.dataset.t;var cs=$('bg-to').children;for(var i=0;i<cs.length;i++)cs[i].classList.toggle('on',cs[i]===b);ready()}});
$('bg-amt').addEventListener('input',function(e){var v=e.target.value.replace(/[^0-9.]/g,'');if(v!==e.target.value)e.target.value=v;ready()});
$('bg-go').addEventListener('click',async function(){if(busy||!sel)return;busy=true;clearTimeout(soon);var done=false;say('');
 try{if(!SOLP&&!window.__eth())throw new Error('No wallet found in this browser. Open this page in your wallet app.');
  if(sameChain(sel)){
   go('Preparing zap...',true);var Pz=await window.btbPlan(planUrl());if(Pz.fallback){window.__leave(Pz.fallback);return}
   await window.btbRun(Pz,{go:go,say:say});done=true;try{window.parent.__drDirty=1}catch(_){}go('Zapped!',true);say('Done. Your LP position will show in Portfolio.','ok');fetch('/swap/done',{credentials:'same-origin'});
   setTimeout(function(){close();var m=$('al-msg');m.textContent='Zap complete. Your position will show in Portfolio.';m.className='swmsg ok'},1500);
  }else{
   go('Preparing bridge...',true);var P=await window.btbPlan(planUrl());if(P.fallback){window.__leave(P.fallback);return}
   await window.btbRun(P,{go:go,say:say});done=true;try{window.parent.__drDirty=1}catch(_){}go('Bridged',true);say('Bridge sent. Arrives in a few minutes; balances here update automatically so you can 1-click Zap into the pool.','ok');fetch('/swap/done',{credentials:'same-origin'});
   setTimeout(function(){close();var m=$('al-msg');m.textContent='Bridge sent. Funds arrive in a few minutes; balances here update automatically so you can Swap & add liquidity.';m.className='swmsg ok';var n=0,iv=setInterval(function(){n++;if(n>24)clearInterval(iv);var a=$('al-amt0');a&&a.dispatchEvent(new Event('input',{bubbles:true}))},20000)},1800)
  }
 }catch(e){say(e&&e.code===4001?'Cancelled in your wallet. Nothing was sent.':((e&&(e.shortMessage||e.message))||'Stopped'),'err')}
 finally{busy=false;if(!done)ready()}})})();
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_can_set_the_range() {
        let m = |l: &[(&str, &str)]| start_range(&l.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(), false, "5");
        assert_eq!(start_range(&HashMap::new(), true, "tick"), r#" data-stable="1" data-range="tick""#);
        assert_eq!(m(&[("low", "-16.25"), ("high", "24.94")]), r#" data-low="-16.25" data-high="24.94""#);
        assert_eq!([m(&[("low", "-100"), ("high", "900000")]), m(&[("range", "0")])], [r#" data-range="full""#; 2]);
        assert_eq!(m(&[("range", "20.6")]), r#" data-range="20.6""#);
        assert_eq!([m(&[]), m(&[("low", "5"), ("high", "1")]), m(&[("low", "\"><x"), ("high", "1")]), m(&[("range", "NaN")])], [r#" data-range="5""#; 4]);
    }

    #[test]
    fn boxes_follow_the_pool_not_the_listing() {
        let x = |s: &str, a: &str| (s.to_string(), a.to_string());
        let (u, w) = (x("USDC", "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913"), x("WETH", "0x4200000000000000000000000000000000000006"));
        assert_eq!(chain_order(u.clone(), w.clone()), (w.clone(), u.clone()));
        assert_eq!(chain_order(w.clone(), u.clone()), (w, u));
        let (a, b) = (x("B", ""), x("A", "0x4200000000000000000000000000000000000006"));
        assert_eq!(chain_order(a.clone(), b.clone()), (a, b), "unknown address: as listed");
    }

    #[test]
    fn offers_and_range_args() {
        assert_eq!([offered(false)[1], offered(true)[0]], ["5", "tick"]);
        assert_eq!(offers_for(false, None), offered(false));
        assert_eq!([offers_for(false, Some(14.7)), offers_for(false, Some(0.7)), offers_for(true, Some(3.1))], [["1", "2", "5", "10"], ["tick", "0.1", "0.25", "0.5"], ["tick", "0.25", "0.5", "1"]]);
        assert_eq!([opens_with(false, Some(7.6)), opens_with(false, Some(3.1)), opens_with(false, None), opens_with(true, Some(0.7))], ["5", "2", "5", "tick"]);
        assert!((half_pct("tick", 1.0) - 0.005).abs() < 1e-4 && half_pct("full", 1.0) == 0.0 && half_pct("x", 1.0) == 5.0);
        let m = |l: &[(&str, &str)], c| { let mut a = Map::new(); put_range(&mut a, &l.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(), c); Value::Object(a) };
        assert_eq!(m(&[("range", "tick"), ("one", "above")], None), json!({ "rangeTicks": 1, "oneSide": "above" }));
        assert_eq!(m(&[("range", "full"), ("one", "x")], None), json!({ "rangePct": null }));
        assert_eq!(m(&[("range", "5")], Some((1.0, 2.0))), json!({ "minPrice": 1.0, "maxPrice": 2.0 }));
    }
}
