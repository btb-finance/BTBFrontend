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

/// The range widths the panel offers, in percent each way (0 is full range).
const RANGES: [f64; 6] = [1.0, 2.0, 5.0, 10.0, 25.0, 0.0];


const PREVIEW: &str = "0x000000000000000000000000000000000000dEaD";
/// A Solana address that holds nothing, for building previews before a wallet is connected.
const PREVIEW_SOL: &str = "11111111111111111111111111111111";

/// The live price of a pool (cached 15s so range tweaks & typing don't re-run on-chain RPCs).
/// Pools listed by a DefiLlama id have none under that id, so they are found through the
/// builder (which reads the DEX's factory), and priced by their pool address.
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

/// One bound of a custom range moved by `dir` percent (a stepper press); the range stays valid (min below max).
fn nudged(lo: f64, hi: f64, min_side: bool, dir: i32) -> (f64, f64) {
    let f = 1.0 + dir.clamp(-1, 1) as f64 * 0.01;
    let (nlo, nhi) = if min_side { (lo * f, hi) } else { (lo, hi * f) };
    if nhi > nlo { (nlo, nhi) } else { (lo, hi) }
}

/// Where the range band and the current price sit on the strip, in percent of its width: (left, width, mark).
/// The strip is logarithmic and shows the range with room on both sides (a full range is shown against 8 times the price).
fn band(low: Option<f64>, high: Option<f64>, p: f64) -> (f64, f64, f64) {
    let both = low.zip(high).filter(|(l, h)| *l > 0.0 && *h > 0.0);
    let w = both.map(|(l, h)| (h / l).ln()).unwrap_or_else(|| 8f64.ln());
    let (l0, h0) = match both {
        Some((l, h)) => (l.min(p).ln() - w, h.max(p).ln() + w),
        None => (p.ln() - w, p.ln() + w),
    };
    let x = |v: f64| ((v.ln() - l0) / (h0 - l0) * 100.0).clamp(0.0, 100.0);
    let bl = low.map(|l| x(l)).unwrap_or(0.0);
    let bh = high.map(|h| x(h)).unwrap_or(100.0);
    (bl, (bh - bl).max(1.0), x(p))
}

fn fnum(qm: &HashMap<String, String>, k: &str) -> Option<f64> {
    qm.get(k).and_then(|v| v.parse::<f64>().ok()).filter(|x| x.is_finite() && *x > 0.0)
}

/// `/pools/lp/plan`: everything the page shows for the chosen side, amount and range.
/// `side` is the token the amount is in (0 or 1); the other side is paired for the range.
pub async fn lp_plan(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let pool = q(&qm, "pool").to_string();
    let side: usize = if q(&qm, "side") == "1" { 1 } else { 0 };
    let amount = fnum(&qm, "amount").unwrap_or(0.0);
    let mut custom = if q(&qm, "mode") == "custom" { fnum(&qm, "min").zip(fnum(&qm, "max")).filter(|(lo, hi)| hi > lo) } else { None };
    let range: f64 = if q(&qm, "range") == "full" { 0.0 } else { q(&qm, "range").parse().unwrap_or(5.0) };
    let sol = crate::soldex_key(&args(&[("pool", json!(pool))])).is_some();
    let wallet = if sol { cookie_sol(&h) } else { cookie_wallet(&h).filter(|w| is_evm(w)) };
    let price = match live_price(&app, &pool).await {
        Ok(p) => p,
        Err(e) => return reply(StatusCode::BAD_REQUEST, json!({ "error": e })),
    };
    // A stepper press (`nudge=min|max`, `dir=1|-1`) moves one bound by 1 percent; the other starts from the range shown.
    let nudge = q(&qm, "nudge");
    if nudge == "min" || nudge == "max" {
        let p0 = price["price1Per0"].as_f64().unwrap_or(0.0);
        let (lo, hi) = custom.or_else(|| (range > 0.0).then(|| (p0 * (1.0 - range / 100.0), p0 * (1.0 + range / 100.0)))).or_else(|| fnum(&qm, "min").zip(fnum(&qm, "max"))).unwrap_or((p0 * 0.95, p0 * 1.05));
        let (lo, hi) = nudged(lo, hi, nudge == "min", q(&qm, "dir").parse().unwrap_or(0));
        custom = Some((lo, hi));
    }
    let chain = s(&price, "chain").to_string();
    let syms = [s(&price["token0"], "symbol").to_string(), s(&price["token1"], "symbol").to_string()];
    let token = syms[side].clone();
    let usd = if sol {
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
    let bw = wallet.clone().unwrap_or_else(|| if sol { PREVIEW_SOL } else { PREVIEW }.to_string());
    let mut a = args(&[("pool", json!(pool)), ("wallet", json!(bw)), ("token", json!(token)), ("amount", json!(if probe { "1".to_string() } else { q(&qm, "amount").to_string() }))]);
    match custom {
        Some((lo, hi)) => {
            a.insert("minPrice".into(), json!(lo));
            a.insert("maxPrice".into(), json!(hi));
        }
        None => {
            a.insert("rangePct".into(), if range == 0.0 { Value::Null } else { json!(range) });
        }
    }
    let built = api_uncounted(&app, "build_add_liquidity", a).await;
    // What to simulate: the deposit's value when known, else the typed USD amount.
    let dep_usd = built.as_ref().ok().filter(|_| !probe).map(|b| (0..2).map(|i| num(&b["deposit"][&syms[i]]["amount"]) * usd[i]).sum::<f64>()).filter(|x| *x > 0.0);
    let usd_in = dep_usd.unwrap_or_else(|| fnum(&qm, "usd").unwrap_or(1000.0));
    let mut ranges_pct: Vec<Value> = RANGES.iter().map(|r| json!(if *r == 0.0 { 999.0 } else { *r })).collect();
    if let Some((lo, hi)) = custom {
        ranges_pct.push(json!((((hi / lo).sqrt() - 1.0) * 100.0).clamp(0.1, 500.0)));
    }
    let sim = api_uncounted(&app, "lp_range_sim", args(&[("pool", json!(pool)), ("amountUsd", json!(usd_in)), ("rangesPct", Value::Array(ranges_pct))])).await;
    let rows = sim.as_ref().ok().and_then(|v| v["ranges"].as_array().cloned()).unwrap_or_default();
    let presets: Vec<Value> = RANGES.iter().enumerate().map(|(i, r)| json!({
        "range": if *r == 0.0 { "full".to_string() } else { trunc(*r, 0) }, "feeAprPct": rows.get(i).map(|x| x["feeAprPct"].clone()),
        "low": if *r == 0.0 { Value::Null } else { json!(p * (1.0 - r / 100.0)) }, "high": if *r == 0.0 { Value::Null } else { json!(p * (1.0 + r / 100.0)) },
    })).collect();
    let idx = if custom.is_some() { RANGES.len() } else { RANGES.iter().position(|r| (*r - range).abs() < 1e-9).unwrap_or(2) };
    let (low, high, in_range) = match built.as_ref().ok().map(|b| &b["range"]) {
        Some(r) if r["tickLower"].is_i64() => {
            let (tl, tu, tc) = (r["tickLower"].as_f64().unwrap_or(0.0), r["tickUpper"].as_f64().unwrap_or(0.0), r["currentTick"].as_f64().unwrap_or(0.0));
            (Some(p * 1.0001f64.powf(tl - tc)), Some(p * 1.0001f64.powf(tu - tc)), r["inRangeNow"].as_bool())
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
        "range": { "full": custom.is_none() && range == 0.0, "pct": if custom.is_some() || range == 0.0 { Value::Null } else { json!(range) }, "low": low, "high": high, "inRange": in_range },
        "presets": presets, "sim": rows.get(idx).cloned().unwrap_or(Value::Null), "simAmountUsd": usd_in, "wallet": wallet,
    });
    match &built {
        Ok(b) => {
            out["balances"] = json!({ syms[0].clone(): b["deposit"][&syms[0]]["walletBalance"], syms[1].clone(): b["deposit"][&syms[1]]["walletBalance"] });
            let mx = |k: &str| crate::builders::spend_max(&chain.to_lowercase(), s(&b["deposit"][k], "address"), s(&b["deposit"][k], "walletBalance"));
            out["max"] = json!({ syms[0].clone(): mx(&syms[0]), syms[1].clone(): mx(&syms[1]) });
            if !probe {
                out["deposit"] = b["deposit"].clone();
                let missing: Vec<String> = b["missingTokens"].as_array().into_iter().flatten().filter_map(|m| m.as_str().map(String::from)).collect();
                if wallet.is_some() && !missing.is_empty() {
                    let other = syms[1 - side].clone();
                    if missing.iter().any(|m| m.eq_ignore_ascii_case(&token)) {
                        out["short"] = json!({ "symbol": token, "have": trunc(num(&b["deposit"][&token]["walletBalance"]), 8), "need": b["deposit"][&token]["amount"] });
                    } else if missing.iter().any(|m| m.eq_ignore_ascii_case(&other)) {
                        // Convert the required amount of the other token into units of the budget token.
                        let m_amt = num(&b["deposit"][&other]["amount"]);
                        let m_in_t = if side == 0 { price["price0Per1"].as_f64().unwrap_or(f64::NAN) } else { price["price1Per0"].as_f64().unwrap_or(f64::NAN) };
                        let ratio = m_amt * m_in_t / amount;
                        if ratio.is_finite() && ratio > 0.0 {
                            let dp = if usd[side] >= 100.0 { 8 } else { 6 };
                            let lp = trunc(amount / (1.0 + ratio * 1.03), dp);
                            let swap = trunc(amount - lp.parse::<f64>().unwrap_or(0.0), dp);
                            out["zap"] = json!({ "from": token, "to": other, "swapAmount": swap, "lpAmount": lp });
                        }
                    }
                }
            }
        }
        Err(e) => out["buildError"] = json!(e),
    }
    let amounts_usd: Vec<f64> = (0..2).map(|i| if probe { 0.0 } else { built.as_ref().ok().map(|b| num(&b["deposit"][&syms[i]]["amount"]) * usd[i]).unwrap_or(0.0) }).collect();
    let (band_left, band_width, mark) = band(low, high, p);
    let apr = rows.get(idx).and_then(|x| x["feeAprPct"].as_f64());
    out["view"] = json!({
        "minDistancePct": low.map(|l| (l / p - 1.0) * 100.0), "maxDistancePct": high.map(|h| (h / p - 1.0) * 100.0),
        "bandLeftPct": band_left, "bandWidthPct": band_width, "markPct": mark,
        "depositUsd": dep_usd.unwrap_or(0.0), "amountsUsd": amounts_usd,
        "earn": apr.map(|a| json!({ "dayUsd": usd_in * a / 100.0 / 365.0, "monthUsd": usd_in * a / 100.0 / 12.0, "yearUsd": usd_in * a / 100.0 })),
    });
    reply(StatusCode::OK, out)
}

/// `/pools/lp/build`: the deposit's steps for the connected wallet, for the page to send to the wallet itself.
pub async fn lp_build(State(app): State<App>, h: HeaderMap, Query(qm): Q) -> Response {
    let sol = crate::soldex_key(&args(&[("pool", json!(q(&qm, "pool")))])).is_some();
    let wallet = if sol { cookie_sol(&h) } else { cookie_wallet(&h).filter(|w| is_evm(w)) };
    let Some(wallet) = wallet else { return reply(StatusCode::BAD_REQUEST, json!({ "error": "Connect a wallet first." })) };
    if !swap_page::valid_amount(q(&qm, "amount")) {
        return reply(StatusCode::BAD_REQUEST, json!({ "error": "Enter an amount." }));
    }
    let custom = if q(&qm, "mode") == "custom" { fnum(&qm, "min").zip(fnum(&qm, "max")) } else { None };
    let range: Option<f64> = if q(&qm, "range") == "full" { None } else { Some(q(&qm, "range").parse().unwrap_or(5.0)) };
    let mut a = args(&[("pool", json!(q(&qm, "pool"))), ("wallet", json!(wallet)), ("token", json!(q(&qm, "token"))), ("amount", json!(q(&qm, "amount")))]);
    match custom {
        Some((lo, hi)) => {
            a.insert("minPrice".into(), json!(lo));
            a.insert("maxPrice".into(), json!(hi));
        }
        None => {
            a.insert("rangePct".into(), range.map(|r| json!(r)).unwrap_or(Value::Null));
        }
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
        match if q(&qm, "mode") == "custom" { fnum(&qm, "min").zip(fnum(&qm, "max")) } else { None } {
            Some((lo, hi)) => {
                a.insert("minPrice".into(), json!(lo));
                a.insert("maxPrice".into(), json!(hi));
            }
            None => {
                a.insert("rangePct".into(), if q(&qm, "range") == "full" { Value::Null } else { json!(q(&qm, "range").parse::<f64>().unwrap_or(5.0)) });
            }
        }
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
    let range: Option<f64> = if q(&qm, "range") == "full" { None } else { Some(q(&qm, "range").parse().unwrap_or(5.0)) };
    let mut a = args(&[("pool", json!(q(&qm, "pool"))), ("wallet", json!(wallet)), ("token", json!(q(&qm, "token"))), ("amount", json!(q(&qm, "amount")))]);
    match custom {
        Some((lo, hi)) => {
            a.insert("minPrice".into(), json!(lo));
            a.insert("maxPrice".into(), json!(hi));
        }
        None => {
            a.insert("rangePct".into(), range.map(|r| json!(r)).unwrap_or(Value::Null));
        }
    }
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
    let Some(wallet) = cookie_wallet(&h).filter(|w| is_evm(w)) else { return reply(StatusCode::BAD_REQUEST, json!({ "error": "Connect a wallet first." })) };
    if !swap_page::valid_amount(q(&qm, "amount")) {
        return reply(StatusCode::BAD_REQUEST, json!({ "error": "Enter an amount." }));
    }
    let a = args(&[("fromChain", json!(q(&qm, "fromChain"))), ("toChain", json!(q(&qm, "toChain"))), ("tokenIn", json!(q(&qm, "tokenIn"))), ("tokenOut", json!(q(&qm, "tokenOut"))), ("amount", json!(q(&qm, "amount"))), ("wallet", json!(wallet))]);
    let r = match api_uncounted(&app, "build_bridge", a).await {
        Ok(r) => r,
        Err(e) => return reply(StatusCode::BAD_REQUEST, json!({ "error": e })),
    };
    swap_page::plan_response(&app, &wallet, &r).await
}

/// `/pools/{chain}/{id}/add`: answers instantly from the warm in-memory pool snapshot (zero RPCs);
/// live price, balances, and range estimates fill in asynchronously from `/pools/lp/plan`.
pub async fn add_page(State(app): State<App>, Path((chain, id)): Path<(String, String)>) -> Response {
    let key = format!("{chain}:{id}");
    let canon = format!("/pools/{}/{}/add", urlenc(&chain), urlenc(&id));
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
    let tlogo = |addr: &str, sym: &str| {
        let letter = sym.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into());
        // EVM logos come through BTB's logo proxy; Solana pools carry the DEX's own logo links.
        let listed = toks.iter().position(|t| t == addr).and_then(|i| p.token_logos.as_ref().and_then(|l| l.get(i).cloned().flatten())).filter(|u| u.starts_with("https://"));
        let img = if addr.starts_with("0x") || chain.eq_ignore_ascii_case("solana") { format!(r#"<img src="/logo/token/{}/{}" alt="" width="24" height="24" loading="lazy" decoding="async" onerror="this.remove()">"#, urlenc(&chain), urlenc(addr)) } else if let Some(u) = listed { format!(r#"<img src="{}" alt="" width="24" height="24" loading="lazy" decoding="async" referrerpolicy="no-referrer" onerror="this.remove()">"#, esc(&u)) } else { String::new() };
        format!(r#"<span class="ulogo"><em>{}</em>{img}</span>"#, esc(&letter))
    };
    let box_ = |i: usize, sym: &str, addr: &str| format!(r#"<div class="fld"><div class="fh"><label for="al-amt{i}">{}</label><span class="bal" id="al-bal{i}"></span></div><div class="rw"><input id="al-amt{i}" class="big" inputmode="decimal" autocomplete="off" placeholder="0" aria-label="{} amount"><span class="tkb stat">{}{}</span></div><div class="usd" id="al-usd{i}"></div></div>"#, esc(sym), esc(sym), tlogo(addr, sym), esc(sym));
    let chips: String = RANGES.iter().map(|r| {
        let v = if *r == 0.0 { "full".to_string() } else { trunc(*r, 0) };
        format!(r#"<button type="button" class="alr{}" data-r="{v}"><b>{}</b><i></i></button>"#, if (*r - 5.0).abs() < 1e-9 { " on" } else { "" }, if *r == 0.0 { "Full".to_string() } else { format!("&plusmn;{v}%") })
    }).collect();
    let bound = |k: &str, label: &str| format!(r#"<div class="bnd"><div class="bh"><span>{label}</span><em id="al-{k}d"></em></div><div class="bi"><button type="button" class="stp" data-n="{k}" data-d="-1" aria-label="{label} down">&minus;</button><input id="al-{k}" inputmode="decimal" autocomplete="off" aria-label="{label}"><button type="button" class="stp" data-n="{k}" data-d="1" aria-label="{label} up">+</button></div></div>"#);
    let body = format!(r#"{}<style>{STYLE}</style>
<section class="bar addhead"><a class="muted" href="{back}">&larr; Pool</a><div class="ah"><h1>Add liquidity</h1><b class="pr">{} / {}</b><span class="chip fee">{}</span></div><span class="muted">{} on {}</span></section>
<div id="lp" data-pool="{}" data-s0="{}" data-s1="{}" data-a0="{}" data-a1="{}" data-chain="{chain}" data-cname="{}"><div class="addgrid">
<div class="col"><section class="acard"><div class="ach"><b>Price range</b><span id="al-state" class="st"></span></div>
<div class="strip2"><div class="band" id="al-band"><i class="hd hl"></i><i class="hd hr"></i></div><div class="mark" id="al-mark"></div></div>
<div class="alx"><span id="al-lo"></span><span id="al-now"></span><span id="al-hi"></span></div>
<div class="alchips">{chips}</div>
<div class="bnds">{}{}</div><div class="unit muted" id="al-unit"></div></section>
<section class="acard" id="sim"><div class="ach"><b>Estimated earnings</b><span id="al-aprh" class="st"></span></div>
<div class="simrow" id="al-simrow"><span class="muted">If you invest</span><div class="simchips"><button type="button" data-u="100">$100</button><button type="button" data-u="1000" class="on">$1,000</button><button type="button" data-u="10000">$10,000</button></div></div>
<div class="earn" id="al-earn"></div></section></div>
<div class="col"><section class="acard"><div class="ach"><b>Deposit</b><span class="muted" id="al-total"></span></div>{}{}<div id="al-zap" class="zapnote"></div>
<button type="button" id="al-bring" class="bgbtn">Zap from any token (this chain or another)</button><button type="button" id="al-go" class="btn go" style="height:52px;width:100%" disabled>Enter an amount</button><div id="al-msg" class="swmsg" role="status" aria-live="polite"></div></section></div></div>
<div class="pick" id="bg" hidden><div class="pk"><div class="pkh"><b style="flex:1;align-self:center;font-size:var(--t-head)">Zap into {} / {}</b><button type="button" id="bg-x" class="btn" style="height:32px;padding:0 12px;font-size:var(--t-sub)">Close</button></div><div id="bg-list"></div><div id="bg-form" class="bgform" hidden><div class="fld"><div class="fh"><label id="bg-lbl" for="bg-amt"></label><span id="bg-bal"></span></div><div class="rw"><input id="bg-amt" class="big" inputmode="decimal" autocomplete="off" placeholder="0" aria-label="Zap amount"></div></div><div class="bgto" id="bg-to"></div><button type="button" id="bg-go" class="btn go" style="height:44px;font-size:var(--t-sub)" disabled>Zap</button><div id="bg-msg" class="swmsg" role="status" aria-live="polite"></div></div></div></div></div>"#,
        swap_page::STYLE, esc(&s0), esc(&s1), esc(&fee), esc(&dex_lbl), esc(&cname), esc(&key), esc(&s0), esc(&s1), esc(&a0), esc(&a1), esc(&cname), bound("min", "Min price"), bound("max", "Max price"), box_(0, &s0, &a0), box_(1, &s1, &a1), esc(&s0), esc(&s1));
    ok(pg.render(&body), "public, max-age=30")
}

const STYLE: &str = r#".addhead .ah{display:flex;align-items:baseline;gap:12px;flex-wrap:wrap}.addhead h1{margin:0;font-size:var(--t-title2)}.addhead .pr{font-size:var(--t-title3);color:var(--soft)}.chip.fee{font-size:var(--t-foot);font-weight:600;padding:2px 8px;border-radius:7px;background:var(--card2);color:var(--green)}
.addgrid{display:grid;grid-template-columns:minmax(0,1fr) minmax(0,440px);gap:16px;align-items:start}.addgrid .col{display:grid;gap:16px;min-width:0}
.acard{background:var(--card);border:1px solid var(--line);border-radius:16px;padding:16px 16px;display:grid;gap:12px}.ach{display:flex;justify-content:space-between;align-items:center;gap:12px}.ach b{font-size:var(--t-head)}.st{font-size:var(--t-foot);font-weight:600;padding:3px 12px;border-radius:999px;background:var(--card2);color:var(--soft)}.st.in{color:var(--green)}.st.out{color:var(--amber)}
.strip2{position:relative;height:40px;border-radius:12px;background:var(--card2);overflow:hidden}.band{position:absolute;top:0;bottom:0;background:color-mix(in srgb,var(--blue) 28%,transparent);border-left:2px solid var(--blue);border-right:2px solid var(--blue)}.mark{position:absolute;top:0;bottom:0;width:2px;background:var(--text)}
.band{cursor:grab;touch-action:none}.band.drag{cursor:grabbing}.hd{position:absolute;top:0;bottom:0;width:26px;cursor:ew-resize;touch-action:none}.hd.hl{left:-14px}.hd.hr{right:-14px}.hd::after{content:"";position:absolute;left:50%;top:50%;transform:translate(-50%,-50%);width:4px;height:20px;border-radius:2px;background:var(--text);transition:height .15s,background .15s}.band:hover .hd::after,.band.drag .hd::after{height:28px}.band.drag .hd::after{background:var(--blue)}
.alx{display:flex;justify-content:space-between;font-family:var(--mono);font-size:var(--t-foot);color:var(--mute)}
.alchips{display:flex;gap:8px;flex-wrap:wrap}.alchips button,.simchips button{height:auto!important;padding:8px 12px;border:1px solid var(--line2);border-radius:999px;background:none;color:var(--soft);font:inherit;font-weight:600;cursor:pointer}.alchips button{display:flex;flex-direction:column;align-items:center;min-width:64px;gap:1px}.alchips button.on,.simchips button.on{background:var(--card2);color:var(--text);border-color:var(--mute)}.alchips button i{font-style:normal;font-size:var(--t-cap);color:var(--green);font-weight:400;min-height:14px}
.bnds{display:grid;grid-template-columns:1fr 1fr;gap:12px}.bnd{background:var(--card2);border-radius:12px;padding:12px 12px}.bh{display:flex;justify-content:space-between;font-size:var(--t-foot);color:var(--mute);margin-bottom:8px}.bh em{font-style:normal}.bi{display:flex;align-items:center;gap:8px}.bi input{flex:1;min-width:0;width:100%;background:transparent!important;border:0!important;box-shadow:none!important;padding:0!important;height:auto!important;text-align:center;font-size:var(--t-head);font-weight:600;font-family:var(--font);font-variant-numeric:tabular-nums;color:var(--text)}.stp{flex:none;width:30px;height:30px!important;padding:0!important;border-radius:50%;border:1px solid var(--line2);background:var(--card);color:var(--text);font-size:var(--t-title3);line-height:1;cursor:pointer}
.unit{font-size:var(--t-foot);text-align:center}.simrow{display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap}.simchips{display:flex;gap:8px}
.earn .qr b{font-family:var(--font);font-variant-numeric:tabular-nums}.fld .usd{color:var(--mute);font-size:var(--t-foot);min-height:16px;margin-top:4px}.fld .bal{color:var(--mute);font-size:var(--t-foot);font-family:var(--font);font-variant-numeric:tabular-nums}.fld .bal a{color:var(--blue);font-weight:600;margin-left:8px;cursor:pointer}.tkb.stat{cursor:default}.zapnote{font-size:var(--t-sub);color:var(--soft);min-height:0}.zapnote:empty{display:none}
/* polish */
.bgform[hidden],#bg[hidden],#bg-to[hidden]{display:none!important}#bg .pk{margin-bottom:76px;border-radius:18px;max-height:min(82vh,560px);display:flex;flex-direction:column;overflow:hidden}#bg-list{overflow-y:auto;flex:1;min-height:0;-webkit-overflow-scrolling:touch;padding:4px 8px 10px}@media (min-width:1001px){#bg .pk{margin-bottom:0;align-self:center}#bg{align-items:center}}
.e3{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:8px}.e3>div{background:var(--card2);border-radius:12px;padding:8px 12px;display:flex;flex-direction:column;gap:1px}.e3 span{font-size:var(--t-cap);font-weight:600;letter-spacing:0;text-transform:none;color:var(--mute)}.e3 b{font-size:var(--t-head);font-weight:600;font-family:var(--font);font-variant-numeric:tabular-nums}.earn .qdet{margin:0;border:0;background:none;padding:0}
.bgbtn{width:100%;height:42px;border-radius:11px;border:1.5px dashed var(--line2);background:none;color:var(--text);font:inherit;font-size:var(--t-sub);font-weight:600;cursor:pointer}.bgbtn:hover{border-color:var(--mute);background:var(--card2)}.bgrow{display:flex;justify-content:space-between;align-items:center;gap:10px;width:100%;height:auto!important;min-height:48px;padding:8px 10px;border:0;background:none;color:var(--text);border-radius:10px;cursor:pointer;font:inherit;text-align:left}.bgrow:hover{background:var(--card)}.bgrow .bgl{display:flex;align-items:center;gap:10px;min-width:0}.bgrow b{display:block;font-size:var(--t-sub);line-height:1.2}.bgrow i{display:block;font-style:normal;color:var(--mute);font-size:var(--t-foot)}.bgrow .tr{text-align:right;font-family:var(--font);font-variant-numeric:tabular-nums}.bgform{padding:14px;display:grid;gap:10px}.bgform .fld input.big{width:100%}
.ulogo{position:relative;flex:none;width:20px;height:20px;border-radius:50%;background:var(--card2);border:1px solid var(--line);overflow:hidden;display:inline-flex;align-items:center;justify-content:center}.ulogo em{font-style:normal;font-size:var(--t-cap2);font-weight:600;color:var(--mute)}.ulogo img{position:absolute;inset:0;width:100%;height:100%;object-fit:cover;background:#fff}
.ulogo.md{width:28px;height:28px}.ulogo.md em{font-size:var(--t-cap)}.bgico{position:relative;flex:none;width:28px;height:28px}.bgico .cbg{position:absolute;right:-3px;bottom:-2px;width:14px;height:14px;border-radius:50%;border:1.5px solid var(--card);background:var(--card);object-fit:cover}
.bgto{display:grid;grid-template-columns:1fr 1fr;gap:8px}.bgto button{display:inline-flex;align-items:center;justify-content:center;gap:7px;height:38px!important;padding:0 12px!important;border-radius:10px!important;border:1.5px solid var(--line2)!important;background:var(--card2)!important;color:var(--soft);font:inherit;font-size:var(--t-sub);font-weight:600;cursor:pointer}.bgto button:hover{border-color:var(--mute)!important;color:var(--text)}.bgto button.on{background:color-mix(in srgb,var(--blue) 12%,transparent)!important;border-color:var(--blue)!important;color:var(--text)}
.tkb.stat{display:inline-flex;align-items:center;gap:6px}
.addhead h1{font-size:var(--t-title);font-weight:600;letter-spacing:var(--tight)}.addhead .pr{font-size:var(--t-head);font-weight:600;padding:4px 12px;border-radius:999px;background:var(--card2);color:var(--text)}.addhead .muted{font-size:var(--t-sub)}
.ach b{font-size:var(--t-title3);font-weight:600;letter-spacing:var(--tight)}.st{font-size:var(--t-foot);font-weight:600;letter-spacing:0;padding:4px 12px}.st.in{background:color-mix(in srgb,var(--blue) 14%,transparent)}.st.out{background:rgba(220,150,40,.16)}
.strip2{height:46px;border-radius:14px;background:linear-gradient(180deg,var(--card2),var(--card))}.band{background:linear-gradient(180deg,color-mix(in srgb,var(--blue) 34%,transparent),color-mix(in srgb,var(--blue) 18%,transparent))}.mark{width:3px;border-radius:2px}
.alx{font-size:var(--t-foot);font-weight:400}.alx span:nth-child(2){color:var(--text);font-weight:600}
.alchips{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:8px}.alchips button{min-width:0;padding:12px 4px!important;border-radius:14px!important;background:var(--card2)!important;border:1.5px solid transparent!important;gap:3px}.alchips button b{font-size:var(--t-head);font-weight:600;letter-spacing:var(--tight);color:var(--text)}.alchips button i{font-size:var(--t-foot);font-weight:600}
.alchips button.on{background:color-mix(in srgb,var(--blue) 12%,transparent)!important;border-color:var(--blue)!important}
.bnd{border-radius:14px;padding:12px 16px}.bh{font-size:var(--t-cap);font-weight:600;letter-spacing:0;text-transform:none}.bh em{letter-spacing:0;text-transform:none;font-weight:600;color:var(--soft)}.bi input{font-size:var(--t-title3);font-weight:600}.stp{width:34px;height:34px!important;border:0!important;background:var(--card)!important;box-shadow:0 1px 3px rgba(0,0,0,.18);font-weight:600}
.unit{font-size:var(--t-sub);font-weight:600;letter-spacing:0}
.simrow>.muted{font-weight:600;color:var(--soft)}.simchips{flex:1;justify-content:flex-end}.simchips button{padding:8px 16px!important;border-radius:12px!important;background:var(--card2)!important;border:1.5px solid transparent!important;font-weight:600}.simchips button.on{background:color-mix(in srgb,var(--blue) 12%,transparent)!important;border-color:var(--blue)!important;color:var(--text)}
.earn .qr span{font-size:var(--t-sub)}.earn .qr b{font-size:var(--t-head);font-weight:600}
.fld>label,.fh label{font-size:var(--t-foot);font-weight:600;letter-spacing:0}.tkb.stat{font-weight:600}
@media (max-width:900px){.addgrid{grid-template-columns:minmax(0,1fr)}.acard{border-radius:0;border-left:0;border-right:0;margin:0 -6px}.bnds{grid-template-columns:1fr 1fr}}
/* No dead space: a one line header, the range and the deposit side by side, the earnings full width underneath. */
.addhead{display:flex!important;flex-direction:row!important;justify-content:flex-start!important;text-align:left;align-items:center;flex-wrap:wrap;gap:4px 12px;padding:4px 0 8px!important;margin:0!important;min-height:0!important}.addhead .ah{display:flex;align-items:center;gap:8px;flex-wrap:wrap}.addhead h1{font-size:var(--t-title2)!important;margin:0}.addhead>span.muted{margin-left:auto}
.addgrid{align-items:stretch!important}.addgrid>.col:first-child{display:contents}.addgrid>.col:last-child{display:contents}
.addgrid .acard{align-content:start}@media (min-width:901px){.addgrid .acard:not(#sim){grid-row:1}}
.addgrid>.col:first-child>.acard:not(#sim){grid-column:1;order:1}.addgrid>.col:last-child>.acard{grid-column:2;order:2}
.addgrid #sim{grid-column:1/-1;order:3}@media (min-width:901px){.addgrid #sim{grid-row:2}}
.addgrid #sim .e3{grid-template-columns:repeat(3,minmax(0,1fr))}
@media (max-width:900px){.addgrid{grid-template-columns:minmax(0,1fr)!important}.addgrid>.col:first-child>.acard:not(#sim),.addgrid>.col:last-child>.acard,.addgrid #sim{grid-column:1;grid-row:auto}.addhead>span.muted{margin-left:0;width:100%}}
"#;

pub const JS: &str = r##"(function(){var r=document.getElementById('lp');if(!r||r.dataset.init)return;r.dataset.init='1';
var $=function(i){return document.getElementById(i)},enc=encodeURIComponent,POOL=r.dataset.pool;
var nudge='',wasN=false,st={side:0,amt:['',''],mode:'range',range:'5',min:'',max:'',usd:'1000'},plan=null,ctl=null,timer=null,busy=false,seq=0;
var SOL=String(r.dataset.chain).toLowerCase()==='solana';
var cw=function(){var g=function(n){var m=document.cookie.match(new RegExp('(?:^|; )'+n+'=([^;]+)'));return m?decodeURIComponent(m[1]):''};if(!SOL)return g('btb_wallet');var s=g('btb_sol')||g('btb_wallet');return /^[1-9A-HJ-NP-Za-km-z]{32,44}$/.test(s)?s:''};
var px=function(x){x=+x;if(!isFinite(x))return '-';if(x>=1000)return Math.round(x).toLocaleString('en-US');return String(parseFloat(x.toPrecision(5)))};
var amt=function(x){x=+x;if(!isFinite(x))return '0';if(x>=1000)return Math.round(x).toLocaleString('en-US');return String(parseFloat(x.toPrecision(6)))};
var usd=function(x){x=+x;if(!isFinite(x))return '-';var a=Math.abs(x);return (x<0?'-':'')+'$'+(a>=100?Math.round(a).toLocaleString('en-US'):a.toFixed(2))};
var pc=function(x){x=+x;return isFinite(x)?(x>=100?Math.round(x).toLocaleString('en-US'):x.toFixed(1))+'%':'-'};
function say(t,c){var m=$('al-msg');m.textContent=t||'';m.className='swmsg'+(c?' '+c:'')}
function go(t,dis){[0,1].forEach(function(k){$('al-amt'+k).setAttribute('aria-invalid',!!plan&&t==='Not enough '+(plan.syms||[])[k])});var b=$('al-go');b.textContent=t;b.disabled=!!dis}
function rangeQ(){return st.mode==='custom'&&parseFloat(st.min)>0&&parseFloat(st.max)>0?'&mode=custom&min='+enc(st.min)+'&max='+enc(st.max):'&range='+enc(st.range)}
r._rangeQ=rangeQ;
function qs(){var n=nudge?'&nudge='+nudge:'';wasN=!!nudge;nudge='';return n+'&pool='+enc(POOL)+'&side='+st.side+'&amount='+enc(st.amt[st.side]||'')+'&usd='+enc(st.usd)+rangeQ()}
function paint(){var P=plan;if(!P)return;var s0=P.syms[0],s1=P.syms[1],rg=P.range;
 $('al-now').textContent='Now '+px(P.price1Per0);$('al-unit').textContent=s1+' per '+s0;
 $('al-lo').textContent=rg.low==null?'0':px(rg.low);$('al-hi').textContent=rg.high==null?'no limit':px(rg.high);
 var V=P.view;$('al-band').style.left=V.bandLeftPct+'%';$('al-band').style.width=V.bandWidthPct+'%';$('al-mark').style.left=V.markPct+'%';
 var stt=$('al-state');stt.textContent=rg.full?'Full range':rg.inRange===false?'Out of range':'In range';stt.className='st '+(rg.inRange===false?'out':'in');
 if(document.activeElement!==$('al-min')&&document.activeElement!==$('al-max')){if(st.mode==='range'){$('al-min').value=rg.low==null?'0':px(rg.low).replace(/,/g,'');$('al-max').value=rg.high==null?'':px(rg.high).replace(/,/g,'');if(rg.high==null)$('al-max').value='∞'}}
 $('al-mind').textContent=V.minDistancePct==null?'':pc(V.minDistancePct).replace(/^(\d)/,'+$1');$('al-maxd').textContent=V.maxDistancePct==null?'':pc(V.maxDistancePct).replace(/^(\d)/,'+$1');
 var chips=r.querySelectorAll('.alr');for(var i=0;i<chips.length;i++){var pp=P.presets[i];chips[i].querySelector('i').textContent=pp&&pp.feeAprPct!=null?pc(pp.feeAprPct):'';chips[i].classList.toggle('on',st.mode==='range'&&chips[i].dataset.r===st.range)}
 for(var k=0;k<2;k++){var other=k!==st.side||!st.amt[st.side];var d=P.deposit;
  if(k!==st.side){$('al-amt'+k).value=d&&d[P.syms[k]]&&parseFloat(st.amt[st.side])>0?amt(d[P.syms[k]].amount).replace(/,/g,''):''}
  $('al-usd'+k).textContent=V.amountsUsd[k]>0?usd(V.amountsUsd[k]):'';
  var bal=P.balances&&P.balances[P.syms[k]];$('al-bal'+k).innerHTML=(cw()&&bal!=null)?'Balance '+amt(bal)+' <a data-max="'+k+'">Max</a>':''}
 var tot=V.depositUsd;$('al-total').textContent=tot>0?usd(tot):'';
 var sim=P.sim||{},U=P.simAmountUsd,apr=sim.feeAprPct,E=V.earn||{};$('al-aprh').textContent=apr!=null?(tot>0?'on '+usd(U)+' · ':'')+pc(apr)+' APR':'';
 $('al-simrow').style.display=tot>0?'none':'flex';
 $('al-earn').innerHTML=apr==null?'':('<div class="e3"><div><span>Day</span><b>'+usd(E.dayUsd)+'</b></div><div><span>Month</span><b>'+usd(E.monthUsd)+'</b></div><div><span>Year</span><b>'+usd(E.yearUsd)+'</b></div></div><details class="qdet"><summary><span>Risk and details</span><span class="chev"></span></summary><div class="qr"><span>Time in range</span><b>'+pc(sim.timeInRangePct)+'</b></div><div class="qr"><span>Rebalances in 30 days</span><b>'+(sim.expectedRebalances==null?'-':sim.expectedRebalances)+'</b></div><div class="qr"><span>Loss at a typical move</span><b>'+pc(sim.impermanentLossAtTypicalMovePct)+'</b></div><div class="qr"><span>Net against holding</span><b class="'+(sim.netVsHoldUsd>=0?'ok':'warn')+'">'+usd(sim.netVsHoldUsd)+'</b></div></details>');
 var z=P.zap;$('al-zap').textContent=z?('You hold no '+z.to+'. Swaps '+amt(z.swapAmount)+' '+z.from+' for '+z.to+' first, then adds both.'):'';
 var has=parseFloat(st.amt[st.side])>0;
 if(!cw())go('Connect wallet',false);else if(!has)go('Enter an amount',true);else if(P.buildError)go('Not available',true),say(P.buildError,'err');else if(P.short)go('Not enough '+P.short.symbol,true),say('You hold '+amt(P.short.have)+' '+P.short.symbol+'.','err');else{say('');go(z?'Swap and add liquidity':'Add liquidity',false)}}
async function load(){var my=++seq;if(ctl)ctl.abort();ctl=new AbortController();try{var x=await fetch('/pools/lp/plan?'+qs(),{signal:ctl.signal,credentials:'same-origin',cache:'no-store'});var j=await x.json();if(my!==seq)return;if(!x.ok){say(j.error||'Could not load','err');return}plan=j;if(wasN&&j.range.low!=null&&j.range.high!=null){st.min=String(j.range.low);st.max=String(j.range.high);$('al-min').value=px(j.range.low).replace(/,/g,'');$('al-max').value=px(j.range.high).replace(/,/g,'')}paint()}catch(e){}}
function later(){clearTimeout(timer);timer=setTimeout(load,300)}
function onAmt(k){return function(e){var v=e.target.value.replace(/[^0-9.]/g,'');if(e.target.value!==v)e.target.value=v;st.side=k;st.amt[k]=v;st.amt[1-k]='';if(!v)$('al-amt'+(1-k)).value='';later();if(plan)paint()}}
$('al-amt0').addEventListener('input',onAmt(0));$('al-amt1').addEventListener('input',onAmt(1));
(function(){var band=$('al-band'),strip=band.parentNode,D=null;
function setV(lo,hi,L){var x=function(v){return Math.max(0,Math.min(100,D.bl+(Math.log(v)-Math.log(D.lo0))*D.k))};var a=x(lo),b=x(hi);band.style.left=a+'%';band.style.width=Math.max(1,b-a)+'%';$('al-min').value=px(lo).replace(/,/g,'');$('al-max').value=px(hi).replace(/,/g,'');$('al-lo').textContent=px(lo);$('al-hi').textContent=px(hi);var dl=(lo/D.p-1)*100,dh=(hi/D.p-1)*100;$('al-mind').textContent=(dl>=0?'+':'')+pc(dl).replace(/^-?/,function(m){return dl<0?'-':''});$('al-maxd').textContent=(dh>=0?'+':'')+pc(dh).replace(/^-?/,function(m){return dh<0?'-':''});D.lo=lo;D.hi=hi}
function snap(v){var d=(v/D.p-1)*100;var sn=Math.abs(d)<10?Math.round(d*4)/4:Math.round(d*2)/2;var r=D.p*(1+sn/100);return r>0?r:v}
band.addEventListener('pointerdown',function(e){var P=plan;if(!P||P.range.low==null||P.range.high==null||e.button)return;e.preventDefault();var V=P.view,lo=P.range.low,hi=P.range.high;
 D={mode:e.target.classList.contains('hl')?'l':e.target.classList.contains('hr')?'r':'b',x0:e.clientX,w:strip.getBoundingClientRect().width,lo0:lo,hi0:hi,lo:lo,hi:hi,bl:V.bandLeftPct,k:V.bandWidthPct/Math.log(hi/lo),p:P.price1Per0};
 if(ctl)ctl.abort();seq++;band.classList.add('drag');try{band.setPointerCapture(e.pointerId)}catch(_){}});
band.addEventListener('pointermove',function(e){if(!D)return;var dln=((e.clientX-D.x0)/D.w*100)/D.k,lo=D.lo0,hi=D.hi0;
 if(D.mode==='l')lo=snap(D.lo0*Math.exp(dln));else if(D.mode==='r')hi=snap(D.hi0*Math.exp(dln));else{lo=snap(D.lo0*Math.exp(dln));hi=lo*(D.hi0/D.lo0)}
 if(D.mode==='l')lo=Math.min(lo,hi*0.999);if(D.mode==='r')hi=Math.max(hi,lo*1.001);if(!(lo>0)||!(hi>lo))return;setV(lo,hi)});
function end(){if(!D)return;band.classList.remove('drag');var d=D;D=null;if(d.lo===d.lo0&&d.hi===d.hi0){load();return}st.mode='custom';st.min=String(d.lo);st.max=String(d.hi);load()}
band.addEventListener('pointerup',end);band.addEventListener('pointercancel',end)})();
function custom(){st.mode='custom';st.min=$('al-min').value.replace(/,/g,'');st.max=$('al-max').value.replace(/,/g,'');later()}
$('al-min').addEventListener('input',custom);$('al-max').addEventListener('input',custom);
r.addEventListener('click',function(e){var b=e.target.closest('button,a');if(!b)return;
 if(b.classList.contains('alr')){st.mode='range';st.range=b.dataset.r;load()}
 else if(b.classList.contains('stp')){nudge=b.dataset.n+'&dir='+b.dataset.d;st.mode='custom';st.min=$('al-min').value.replace(/,/g,'');st.max=$('al-max').value.replace(/,/g,'');load()}
 else if(b.dataset.u){st.usd=b.dataset.u;var cs=r.querySelectorAll('.simchips button');for(var i=0;i<cs.length;i++)cs[i].classList.toggle('on',cs[i]===b);load()}
 else if(b.dataset.max!=null&&plan){var k=parseInt(b.dataset.max,10),bal=(plan.max&&plan.max[plan.syms[k]])||(plan.balances&&plan.balances[plan.syms[k]]);if(bal!=null){st.side=k;st.amt[k]=String(bal);st.amt[1-k]='';$('al-amt'+k).value=String(bal);load()}}});
async function add(){if(busy)return;busy=true;var done=false;say('');
 try{var side=st.side,amtv=st.amt[side];var sym=function(k){return plan.syms[k]};
  if(SOL&&plan&&plan.zap){go('Preparing...',true);var rz=await fetch('/pools/lp/zap?pool='+enc(POOL)+'&token='+enc(sym(side))+'&amount='+enc(amtv)+rangeQ(),{credentials:'same-origin',cache:'no-store'});var Pz=await rz.json();if(!rz.ok)throw new Error(Pz.error||'Could not build the zap');location.href=Pz.fallback;return}
  if(plan&&plan.zap){var z=plan.zap;go('Preparing swap...',true);var r1=await fetch('/swap/build?chain='+plan.chainId+'&from='+enc(z.from)+'&to='+enc(z.to)+'&amount='+enc(z.swapAmount),{credentials:'same-origin',cache:'no-store'});var P1=await r1.json();if(!r1.ok)throw new Error(P1.error||'Could not build the swap');
   if(P1.fallback){location.href=P1.fallback;return}
   say('Swap '+amt(z.swapAmount)+' '+z.from+' for '+z.to);await window.btbRun(P1,{go:go,say:say});amtv=z.lpAmount;go('Waiting for balances...',true);await new Promise(function(f){setTimeout(f,3500)})}
  go('Preparing...',true);var r2=await fetch('/pools/lp/build?pool='+enc(POOL)+'&token='+enc(sym(side))+'&amount='+enc(amtv)+rangeQ(),{credentials:'same-origin',cache:'no-store'});var P2=await r2.json();if(!r2.ok)throw new Error(P2.error||'Could not build the deposit');
  if(P2.fallback){location.href=P2.fallback;return}
  await window.btbRun(P2,{go:go,say:say});done=true;go('Added',true);say('Done. Your position will show in Portfolio.','ok');fetch('/swap/done',{credentials:'same-origin'})
 }catch(e){say(e&&e.code===4001?'Cancelled in your wallet. Nothing more was sent.':((e&&(e.shortMessage||e.message))||'Stopped'),'err')}
 finally{busy=false;if(!done)load()}}
$('al-go').addEventListener('click',function(){if(!cw()){var w=$('walletbtn');if(w)w.click();return}add()});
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
function ready(){var a=parseFloat($('bg-amt').value);if(!sel||!(a>0)){go('Enter an amount',true);return}go(sameChain(sel)?'Zap '+sel.symbol+' into pool':'Bridge to '+CNAME+' & Zap',false)}
function close(){$('bg').hidden=true}
var SOLP=CH==='solana';if(SOLP){var bb=$('al-bring');if(bb)bb.textContent='Zap from any Solana token'}
$('al-bring').addEventListener('click',async function(){if(!document.cookie.match(SOLP?/btb_sol=|btb_wallet=[1-9A-HJ-NP-Za-km-z]{32}/:/btb_wallet=0x/)){var w=$('walletbtn');if(w)w.click();return}
 $('bg').hidden=false;$('bg-form').hidden=true;say('');$('bg-list').innerHTML='<div class="ph2">Loading your wallet tokens...</div><div class="skel" style="height:48px;margin:6px"></div><div class="skel" style="height:48px;margin:6px"></div>';
 try{var x=await fetch('/swap/tokens?minUsd=0.05'+(SOLP?'&vm=solana':'&vm=evm'),{credentials:'same-origin',cache:'no-store'});var j=await x.json();var list=j.tokens||[];
  var same=[],other=[];list.forEach(function(t,i){t._i=i;(sameChain(t)?same:other).push(t)});
  var mk=function(t){var ico='<span class="bgico">'+tlogo(t.chain,t.address,t.symbol,'md')+'<img class="cbg" src="/logo/chain/'+enc(t.chain)+'" alt="" loading="lazy" onerror="this.remove()"></span>';
   return '<button type="button" class="bgrow" data-i="'+t._i+'"><span class="bgl">'+ico+'<span><b>'+esc(t.symbol)+'</b><i>'+esc(cn(t.chain))+'</i></span></span><span class="tr"><b>'+esc(amt(t.balance))+'</b><i>'+usd(t.usd)+'</i></span></button>'};
  var h='';
  if(same.length)h+='<div class="ph2">On '+esc(CNAME)+' &middot; instant zap</div>'+same.map(mk).join('');
  if(other.length)h+='<div class="ph2">On other chains &middot; bridge &amp; zap</div>'+other.map(mk).join('');
  if(!h)h='<div class="muted" style="padding:16px">'+(j.state==='ready'?'No tokens found in your wallet.':'Still reading your wallet. Try again in a moment.')+'</div>';
  $('bg-list').innerHTML=h;$('bg-list')._l=list}catch(e){$('bg-list').innerHTML='<div class="muted" style="padding:16px">Could not load your tokens.</div>'}});
$('bg-x').addEventListener('click',close);$('bg').addEventListener('click',function(e){if(e.target===$('bg'))close()});
$('bg-list').addEventListener('click',function(e){var b=e.target.closest('.bgrow');if(!b)return;sel=$('bg-list')._l[+b.dataset.i];$('bg-list').innerHTML='';$('bg-form').hidden=false;say('');
 var sc=sameChain(sel);
 $('bg-lbl').textContent=sc?('Zap '+sel.symbol+' on '+cn(sel.chain)+' into '+S[0]+' / '+S[1]):('Bridge '+sel.symbol+' from '+cn(sel.chain)+' to '+CNAME);
 $('bg-bal').innerHTML='Balance '+esc(amt(sel.balance))+' <a id="bg-max" style="color:var(--blue);font-weight:600;margin-left:8px;cursor:pointer">Max</a>';$('bg-amt').value='';
 $('bg-to').hidden=sc;
 if(!sc){$('bg-to').innerHTML=S.map(function(t,i){return '<button type="button" data-t="'+esc(t)+'" class="'+(t===to?'on':'')+'">'+tlogo(CH,A[i],t,'')+'<span>Get '+esc(t)+'</span></button>'}).join('')}
 ready()});
$('bg-form').addEventListener('click',function(e){if(e.target.id==='bg-max'&&sel){$('bg-amt').value=sel.max||sel.balance;ready();return}var b=e.target.closest('#bg-to button');if(b){to=b.dataset.t;var cs=$('bg-to').children;for(var i=0;i<cs.length;i++)cs[i].classList.toggle('on',cs[i]===b)}});
$('bg-amt').addEventListener('input',function(e){var v=e.target.value.replace(/[^0-9.]/g,'');if(v!==e.target.value)e.target.value=v;ready()});
$('bg-go').addEventListener('click',async function(){if(busy||!sel)return;busy=true;var done=false;say('');
 try{var native=/^0x0+$/.test(sel.address),tok=native?sel.symbol:sel.address;
  if(sameChain(sel)){
   go('Preparing zap...',true);var rq=r._rangeQ?r._rangeQ():'&range=5';
   var uz='/pools/lp/zap?pool='+enc(POOL)+'&token='+enc(tok)+'&amount='+enc($('bg-amt').value)+rq;
   var xz=await fetch(uz,{credentials:'same-origin',cache:'no-store'});var Pz=await xz.json();if(!xz.ok)throw new Error(Pz.error||'Could not build the zap');if(Pz.fallback){location.href=Pz.fallback;return}
   await window.btbRun(Pz,{go:go,say:say});done=true;go('Zapped!',true);say('Done. Your LP position will show in Portfolio.','ok');fetch('/swap/done',{credentials:'same-origin'});
   setTimeout(function(){close();var m=$('al-msg');m.textContent='Zap complete. Your position will show in Portfolio.';m.className='swmsg ok'},1500);
  }else{
   go('Preparing bridge...',true);var u='/pools/lp/bridge?fromChain='+enc(sel.chain)+'&toChain='+enc(CH)+'&tokenIn='+enc(tok)+'&tokenOut='+enc(to)+'&amount='+enc($('bg-amt').value);
   var x=await fetch(u,{credentials:'same-origin',cache:'no-store'});var P=await x.json();if(!x.ok)throw new Error(P.error||'Could not build the bridge');if(P.fallback){location.href=P.fallback;return}
   await window.btbRun(P,{go:go,say:say});done=true;go('Bridged',true);say('Bridge sent. Arrives in a few minutes; balances here update automatically so you can 1-click Zap into the pool.','ok');fetch('/swap/done',{credentials:'same-origin'});
   setTimeout(function(){close();var m=$('al-msg');m.textContent='Bridge sent. Funds arrive in a few minutes; balances here update automatically so you can Swap & add liquidity.';m.className='swmsg ok';var n=0,iv=setInterval(function(){n++;if(n>24)clearInterval(iv);var a=$('al-amt0');a&&a.dispatchEvent(new Event('input',{bubbles:true}))},20000)},1800)
  }
 }catch(e){say(e&&e.code===4001?'Cancelled in your wallet. Nothing was sent.':((e&&(e.shortMessage||e.message))||'Stopped'),'err')}
 finally{busy=false;if(!done)ready()}})})();
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn band_and_nudge() {
        let (l, w, m) = band(Some(95.0), Some(105.0), 100.0);
        assert!(l > 0.0 && l < 50.0 && w > 1.0 && (m - 50.0).abs() < 5.0 && l + w < 100.0);
        let (l2, w2, m2) = band(None, None, 100.0);
        assert_eq!((l2, w2.round() as i32, m2.round() as i32), (0.0, 100, 50));
        let (nlo, nhi) = nudged(95.0, 105.0, true, 1);
        assert!((nlo - 95.95).abs() < 1e-9 && nhi == 105.0);
        assert_eq!(nudged(100.0, 100.5, true, 1), (100.0, 100.5));
    }
}
