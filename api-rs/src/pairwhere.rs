//! where_to_lp: two tokens in, every pool that pairs them on every chain and DEX out, side by side, with the pick for the
//! amount. Answered from the pool list in memory: fees, liquidity and what a range really earned (realapr.rs, and
//! aerostaked.rs for staked Aero positions) are already on each row.

use crate::pools::{brief, is_usd_stable, num, pool_risk_ref, real_apr_pct, round2, Pool, Risk};
use crate::snapshot::Snapshot;
use crate::tools::{bad, opt_num, opt_str, ToolError};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

/// Names for the same coin: the wrapped and the bridged forms count as the coin itself.
const SAME: &[&[&str]] = &[
    &["ETH", "WETH", "WETH.E"], &["USDC", "USDC.E", "USDBC"], &["USDT", "USDT0", "USD₮0", "USD₮", "USDT.E"], &["BNB", "WBNB"], &["SOL", "WSOL"], &["POL", "WPOL", "MATIC", "WMATIC"],
    &["AVAX", "WAVAX"], &["HYPE", "WHYPE"], &["MON", "WMON"], &["S", "WS"],
];
const BTC: &[&str] = &["BTC", "WBTC", "CBBTC", "BTCB", "TBTC", "WBTC.E", "UBTC"];
/// A pool worth a pick holds this much, or fifty times the amount if that is more.
const SOLID_USD: f64 = 1e6;
const LEAST_DAYS: f64 = 14.0;
/// A range earns several times the pool's average, not more than this many times: beyond it the 30 days were made by a
/// short burst that the fees of today do not go on paying (a stable pool with 31% earned $35 a day on $3 million).
const BURST: f64 = 15.0;

/// Does a pool's token answer to what the person said?
fn is_it(asked: &str, sym: &str) -> bool {
    let (a, s) = (asked.to_uppercase(), sym.trim().to_uppercase());
    // "BTC" means any of them; WBTC only itself.
    a == s || (a == "BTC" && BTC.contains(&s.as_str())) || SAME.iter().any(|g| g.contains(&a.as_str()) && g.contains(&s.as_str()))
}

/// Another coin of the same kind: a different dollar or a different bitcoin.
fn is_like(asked: &str, sym: &str) -> bool {
    let (a, s) = (asked.to_uppercase(), sym.trim().to_uppercase());
    is_it(asked, sym) || (is_usd_stable(&a) && is_usd_stable(&s)) || (BTC.contains(&a.as_str()) && BTC.contains(&s.as_str()))
}

/// "ETH and USDC", "eth/usdc", ["ETH","USDC"]: the two tokens.
fn two(a: &Map<String, Value>) -> Result<(String, String), ToolError> {
    let text = match a.get("tokens") {
        Some(Value::Array(l)) => l.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" "),
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    };
    let words: Vec<String> = text.split(|c: char| c.is_whitespace() || matches!(c, ',' | '/' | '-' | '+' | '&')).filter(|w| !w.is_empty() && !["and", "with", "or"].contains(&w.to_lowercase().as_str())).map(str::to_string).collect();
    match words.as_slice() {
        [x, y] if x.len() <= 64 && y.len() <= 64 => Ok((x.clone(), y.clone())),
        _ => Err(bad("tokens must name two tokens, like ETH,USDC")),
    }
}

/// The pool pairs the two, by symbol or by address, in any order.
fn pairs(p: &Pool, x: &str, y: &str, same: fn(&str, &str) -> bool) -> bool {
    let syms: Vec<&str> = p.pair.split('-').collect();
    let [a, b] = syms.as_slice() else { return false };
    let hit = |want: &str, i: usize, sym: &str| if want.starts_with("0x") && want.len() == 42 { p.tokens().get(i).is_some_and(|t| t.eq_ignore_ascii_case(want)) } else { same(want, sym) };
    (hit(x, 0, a) && hit(y, 1, b)) || (hit(x, 1, b) && hit(y, 0, a))
}

fn row(p: &Pool, r: &Risk, amount: f64) -> Value {
    let mut b = brief(p, r);
    // The range tables are for a pool's own page.
    for k in ["measured", "stakedMeasured"] {
        b.as_object_mut().unwrap().remove(k);
    }
    let real = real_apr_pct(p);
    b["bestRealAprPct"] = if real.is_finite() { num(round2(real)) } else { Value::Null };
    b["earnedWith"] = match (b["realApr"]["aprPct"].as_f64(), b["realStakedApr"]["aprPct"].as_f64()) {
        (f, Some(s)) if f.is_none_or(|f| s > f) => json!("staking"),
        (Some(_), _) => json!("fees"),
        _ => Value::Null,
    };
    b["yearlyUsdAtRealApr"] = if real.is_finite() { num(round2(amount * real / 100.0)) } else { Value::Null };
    let average = p.fees_24h_usd.filter(|_| p.tvl() > 0.0).map(|f| f / p.tvl() * 36_500.0);
    b["poolFeeAprTodayPct"] = average.map_or(Value::Null, |x| num(round2(x)));
    if b["earnedWith"] == "fees" && average.is_some_and(|x| real > BURST * x) {
        b["burst"] = json!("Most of this was earned in a short burst: the fees of the last day pay far less, so do not count on it.");
    }
    b["yourSharePct"] = num(round2(amount / (p.tvl() + amount) * 100.0));
    b
}

fn days(v: &Value) -> f64 {
    let r = if v["earnedWith"] == "staking" { &v["realStakedApr"] } else { &v["realApr"] };
    r["days"].as_f64().unwrap_or(0.0)
}

pub fn where_to_lp(a: &Map<String, Value>, snap: &Snapshot) -> Result<Value, ToolError> {
    let (x, y) = two(a)?;
    let amount = opt_num(a, "amountUsd")?.unwrap_or(1000.0);
    let least = opt_num(a, "minTvlUsd")?.unwrap_or(50_000.0);
    let most = opt_num(a, "limit")?.unwrap_or(30.0).clamp(1.0, 100.0) as usize;
    if !(amount > 0.0 && amount < 1e12) || least < 0.0 {
        return Err(bad("amountUsd must be above zero and minTvlUsd not below it"));
    }
    let chain = opt_str(a, "chain")?.map(|c| crate::pools::chain_key(&c));
    let find = |same: fn(&str, &str) -> bool| -> Vec<Value> {
        snap.pools
            .iter()
            .filter(|p| p.tvl() >= least && chain.as_ref().is_none_or(|c| &crate::pools::chain_key(&p.chain) == c) && pairs(p, &x, &y, same))
            .map(|p| (p, pool_risk_ref(p)))
            .filter(|(p, r)| !crate::tools::is_poisoned_pool(p, r))
            .map(|(p, r)| row(p, r, amount))
            .collect()
    };
    let f = |v: &Value, k: &str| v[k].as_f64().unwrap_or(f64::NEG_INFINITY);
    let mut all = find(is_it);
    let good = |v: &&Value| matches!(v["risk"].as_str(), Some("A" | "B"));
    let mut like: Vec<Value> = find(is_like).into_iter().filter(|v| good(&v) && v["burst"].is_null() && days(v) >= LEAST_DAYS && f(v, "tvlUsd") >= SOLID_USD.max(amount * 50.0) && !all.iter().any(|w| w["key"] == v["key"])).collect();
    like.sort_by(|v, w| f(w, "bestRealAprPct").total_cmp(&f(v, "bestRealAprPct")));
    like.truncate(5);
    if all.is_empty() && like.is_empty() {
        return Err(ToolError(format!("No pool with {x} and {y} holds at least ${least:.0}. Try a smaller minTvlUsd, or check the names with find_token.")));
    }
    // What was really earned decides; then pools without a measurement, by size; bursts last.
    all.sort_by(|v, w| v["burst"].is_string().cmp(&w["burst"].is_string()).then(f(w, "bestRealAprPct").total_cmp(&f(v, "bestRealAprPct"))).then(f(w, "tvlUsd").total_cmp(&f(v, "tvlUsd"))));

    let solid = |least: f64| all.iter().filter(good).filter(|v| v["burst"].is_null() && days(v) >= LEAST_DAYS && f(v, "tvlUsd") >= least.max(amount * 50.0)).max_by(|v, w| f(v, "bestRealAprPct").total_cmp(&f(w, "bestRealAprPct")));
    let best = solid(SOLID_USD).or_else(|| solid(100_000.0));
    let top = |k: &str| all.iter().filter(good).filter(|v| f(v, k) > 0.0).max_by(|v, w| f(v, k).total_cmp(&f(w, k)));
    let (big, busy) = (top("tvlUsd"), top("fees24hUsd"));
    let short = |v: Option<&Value>| v.map_or(Value::Null, |v| json!({ "key": v["key"], "chain": v["chain"], "dex": v["dex"], "pair": v["pair"], "feePct": v["feePct"], "bestRealAprPct": v["bestRealAprPct"], "earnedWith": v["earnedWith"], "poolFeeAprTodayPct": v["poolFeeAprTodayPct"], "yearlyUsdAtRealApr": v["yearlyUsdAtRealApr"], "tvlUsd": v["tvlUsd"], "fees24hUsd": v["fees24hUsd"], "risk": v["risk"], "link": v["link"] }));
    let name = |v: &Value| format!("{} on {}", v["dex"].as_str().unwrap_or("?"), v["chain"].as_str().unwrap_or("?"));
    // The same in one short line, and the pools worth seeing side by side: the pick, the biggest, the busiest, then the next solid ones.
    let say = |v: &Value| format!("{} on {}", crate::web::shown_dex(v["dex"].as_str().unwrap_or("?")), v["chain"].as_str().unwrap_or("?"));
    let brief_words = match (best, big) {
        (None, None) => "No pool of this pair has a good risk grade.".to_string(),
        (None, Some(g)) => format!("Too little history for a pick. The biggest is {}.", say(g)),
        (Some(b), _) => format!("{} earned the most: {:.1}% a year.", say(b), b["bestRealAprPct"].as_f64().unwrap_or(0.0)),
    };
    let mut side: Vec<&Value> = Vec::new();
    for v in [best, big, busy].into_iter().flatten().chain(all.iter().filter(good).filter(|v| v["burst"].is_null() && f(v, "tvlUsd") >= SOLID_USD)) {
        if side.len() < 3 && !side.iter().any(|k| **k == v["key"]) {
            side.push(&v["key"]);
        }
    }
    let words = match (best, big) {
        (None, None) => "No pool of this pair has a risk grade of A or B, so there is no honest pick.".to_string(),
        (None, Some(g)) => format!("No pool of this pair is both solid and measured for two weeks yet, so there is no honest pick. The biggest is {}.", name(g)),
        (Some(b), Some(g)) if g["bestRealAprPct"].is_null() && f(g, "tvlUsd") > 5.0 * f(b, "tvlUsd") => format!("Most of the money is in {}, and what a range earned there is not measured yet. Among the measured pools {} earned the most: {}% a year, but it is much smaller.", name(g), name(b), b["bestRealAprPct"]),
        (Some(b), Some(g)) if b["key"] == g["key"] => format!("{} earned the most among the solid pools and is also the biggest.", name(b)),
        (Some(b), Some(g)) if f(g, "bestRealAprPct") >= 0.85 * f(b, "bestRealAprPct") => format!("{} earned the most among the solid pools ({}%), but {}, the biggest, earned almost the same ({}%). A chain where the money already is saves the bridge.", name(b), b["bestRealAprPct"], name(g), g["bestRealAprPct"]),
        (Some(b), _) => format!("{} earned the most among the solid pools: {}% a year.", name(b), b["bestRealAprPct"]),
    };

    let mut by: BTreeMap<String, (usize, f64, f64, f64, Value)> = BTreeMap::new();
    for v in &all {
        let e = by.entry(v["chain"].as_str().unwrap_or("").to_string()).or_insert((0, 0.0, 0.0, f64::NEG_INFINITY, Value::Null));
        (e.0, e.1, e.2) = (e.0 + 1, e.1 + f(v, "tvlUsd").max(0.0), e.2 + f(v, "fees24hUsd").max(0.0));
        if good(&v) && v["burst"].is_null() && days(v) >= LEAST_DAYS && f(v, "tvlUsd") >= 100_000.0_f64.max(amount * 50.0) && f(v, "bestRealAprPct") > e.3 {
            (e.3, e.4) = (f(v, "bestRealAprPct"), v["key"].clone());
        }
    }
    let mut chains: Vec<Value> = by.into_iter().map(|(c, e)| json!({ "chain": c, "pools": e.0, "tvlUsd": num(e.1.round()), "fees24hUsd": num(e.2.round()), "bestRealAprPct": if e.3.is_finite() { num(e.3) } else { Value::Null }, "bestPool": e.4 })).collect();
    chains.sort_by(|v, w| f(w, "tvlUsd").total_cmp(&f(v, "tvlUsd")));
    Ok(json!({
        "tokens": [x, y], "amountUsd": num(amount), "matches": all.len(), "chainCount": chains.len(),
        "answer": { "words": words, "short": brief_words, "compare": side, "best": short(best), "biggest": short(big), "mostFees": short(busy) },
        "chains": chains, "pools": all.iter().take(most).collect::<Vec<_>>(),
        "similar": like.iter().map(|v| short(Some(v))).collect::<Vec<_>>(),
        "updatedAt": snap.updated_at.map(crate::tools::iso),
        "notes": [
            "bestRealAprPct is what a range of 5% each way (1% for two dollars) really earned over up to 30 days, opened once and never moved, as a yearly rate: in fees, or staked in the pool's gauge where that was more. Null: not measured.",
            "best is the highest of these among pools with grade A or B, at least two weeks measured and at least $1 million inside ($100,000 when there is none), at most a fiftieth of which is your amount.",
            "poolFeeAprTodayPct is the last day's fees over all the money in the pool, as a yearly rate: known for every pool, and lower than what a narrow range gets while the price is in it. burst marks pools whose 30 days were made by a short rush; they are listed last and never picked.",
            "Gas is not counted: on Ethereum opening, moving and closing a position can cost more than a small amount earns. Bridging costs too.",
            "The two tokens and their price are the same everywhere, so the loss against holding is about the same in every one of these pools for the same range. The past does not promise the future. Not financial advice.",
        ],
    }))
}

// ---- pools the person chose, with their amount and range ----

/// "5", "±5%", "full": the name a measured range carries.
fn range_name(v: &str) -> Result<String, ToolError> {
    let t = v.trim().trim_start_matches('±').trim_end_matches('%').trim().to_lowercase();
    if t.starts_with("full") {
        return Ok("full range".into());
    }
    t.parse::<f64>().ok().filter(|x| *x > 0.0 && *x <= 1000.0).map(|x| format!("±{x}%")).ok_or_else(|| bad("range must be a width like 5 or 10, or full"))
}

fn width(name: &str) -> f64 {
    name.trim_start_matches('±').trim_end_matches('%').parse().unwrap_or(f64::INFINITY)
}

/// What the amount really earned in this range of this pool, left alone: in fees, and staked where the pool has a gauge.
fn earned_with(p: &Pool, range: &str, amount: f64) -> Value {
    let find = |l: &Value| l.as_array().and_then(|l| l.iter().find(|r| r["range"] == range && r["aprPct"].as_f64().is_some() && r["days"].as_f64().is_some_and(|d| d >= 7.0)).cloned());
    let way = |r: Option<Value>| -> Value {
        let Some(r) = r else { return Value::Null };
        let (apr, days) = (r["aprPct"].as_f64().unwrap_or(0.0), r["days"].as_f64().unwrap_or(0.0));
        json!({ "aprPct": r["aprPct"], "earnedUsd": num(round2(amount * apr / 100.0 * days / 365.0)), "vsHoldUsd": r["netPct"].as_f64().map(|n| num(round2(amount * n / 100.0))), "inRangePct": r["inRangePct"], "days": r["days"] })
    };
    let fees = way(p.measured.as_ref().and_then(find));
    let staked = way(p.staked_measured.as_ref().and_then(|s| find(&s["ranges"])));
    let apr = |v: &Value| v["aprPct"].as_f64();
    let better = match (apr(&fees), apr(&staked)) {
        (None, None) => Value::Null,
        (f, Some(s)) if f.is_none_or(|f| s > f) => json!("staked"),
        _ => json!("fees"),
    };
    let average = p.fees_24h_usd.filter(|_| p.tvl() > 0.0).map(|f| f / p.tvl() * 36_500.0);
    let warn = if amount > p.tvl() / 50.0 {
        json!("Your amount is big for this pool, so you would earn less than this.")
    } else if better == "fees" && average.is_some_and(|x| apr(&fees).unwrap_or(0.0) > BURST * x) {
        json!("Most of this was earned in a short burst, so do not count on it.")
    } else {
        Value::Null
    };
    json!({ "fees": fees, "staked": staked, "canStake": p.staked_measured.is_some(), "better": better, "warning": warn })
}

/// The part of `compare_pools` that answers for the person's own amount and range: put on each row, and the verdict.
pub fn compare_for(a: &Map<String, Value>, pools: &[&Pool], rows: &mut [Value]) -> Result<Value, ToolError> {
    let amount = opt_num(a, "amountUsd")?.unwrap_or(1000.0);
    if !(amount > 0.0 && amount < 1e12) {
        return Err(bad("amountUsd must be above zero"));
    }
    let mut choices: Vec<String> = Vec::new();
    for p in pools {
        for l in [p.measured.as_ref(), p.staked_measured.as_ref().map(|s| &s["ranges"])].into_iter().flatten() {
            choices.extend(l.as_array().into_iter().flatten().filter_map(|r| r["range"].as_str().map(str::to_string)));
        }
    }
    choices.sort_by(|x, y| width(x).total_cmp(&width(y)));
    choices.dedup();
    let range = match a.get("range") {
        Some(Value::Number(n)) => range_name(&n.to_string())?,
        Some(Value::String(t)) if !t.trim().is_empty() => range_name(t)?,
        _ => if pools.iter().all(|p| p.stable()) { "±1%".into() } else { "±5%".into() },
    };
    for (p, r) in pools.iter().zip(rows.iter_mut()) {
        r["yours"] = earned_with(p, &range, amount);
    }
    let way = |r: &Value| r["yours"][r["yours"]["better"].as_str().unwrap_or("fees")].clone();
    let net = |r: &Value| way(r)["vsHoldUsd"].as_f64();
    let fair: Vec<&Value> = rows.iter().filter(|r| r["yours"]["warning"].is_null() && net(r).is_some()).collect();
    let best = fair.iter().max_by(|x, y| net(x).unwrap().total_cmp(&net(y).unwrap()));
    // Within a tenth of each other, or a fifth of a percent of the money: tomorrow the other one can be first.
    let level = best.and_then(|b| {
        let n = net(b)?;
        let next = fair.iter().filter(|r| r["key"] != b["key"]).max_by(|x, y| net(x).unwrap().total_cmp(&net(y).unwrap()))?;
        (n - net(next)? <= (n.abs() * 0.1).max(amount * 0.002)).then_some(*next)
    });
    let words = match best {
        None if rows.iter().any(|r| net(r).is_some()) => "No fair winner here: read the note on each pool.".to_string(),
        None if rows.len() == 1 => "We have not measured this pool for this range yet.".to_string(),
        None => "We have not measured these pools for this range yet, so there is no honest winner.".to_string(),
        Some(b) => {
            let (w, n) = (way(b), net(b).unwrap());
            let name = format!("{} on {} ({})", b["pair"].as_str().unwrap_or("?"), b["dex"].as_str().unwrap_or("?"), b["chain"].as_str().unwrap_or("?"));
            let got = format!("${:.2} {} in {:.0} days", w["earnedUsd"].as_f64().unwrap_or(0.0), if b["yours"]["better"] == "staked" { "in rewards" } else { "in fees" }, w["days"].as_f64().unwrap_or(0.0));
            let end = if n >= 0.0 { format!("After price moves that is ${n:.2} more than just holding the tokens.") } else { format!("But price moves cost more than that: you would have ${:.2} less than by just holding.", -n) };
            let lead = if fair.len() < 2 { format!("{name} earned {got}.") } else if n >= 0.0 { format!("{name} did best: {got}.") } else { format!("None of these beat just holding. {name} came closest: {got}.") };
            let left = rows.len() - fair.len();
            format!("{lead} {end}{}", if left > 0 { format!(" {left} of {} could not be judged fairly.", rows.len()) } else { String::new() })
        }
    };
    // One line for a headline: which pool, and the dollars against just holding.
    let brief_words = best.filter(|_| !fair.is_empty()).map(|b| {
        let n = net(b).unwrap();
        let pair = |r: &Value| { let mut l: Vec<String> = r["pair"].as_str().unwrap_or("").split('-').map(|x| x.to_uppercase()).collect(); l.sort(); l };
        let place = format!("{} on {}", crate::web::shown_dex(b["dex"].as_str().unwrap_or("?")), b["chain"].as_str().unwrap_or("?"));
        let name = if rows.iter().all(|r| pair(r) == pair(b)) { place } else { format!("{} ({place})", b["pair"].as_str().unwrap_or("?")) };
        if let Some(l) = level {
            let m = net(l).unwrap();
            let l = format!("{} on {}", crate::web::shown_dex(l["dex"].as_str().unwrap_or("?")), l["chain"].as_str().unwrap_or("?"));
            let sum = |x: f64| format!("{}${:.2}", if x < 0.0 { "-" } else { "+" }, x.abs());
            return format!("About the same: {name} and {l}. {} and {} against just holding.", sum(n), sum(m));
        }
        match (fair.len() > 1, n >= 0.0) {
            (true, true) => format!("{name} did best: ${n:.2} more than just holding."),
            (true, false) => format!("Just holding was better. {name} came closest: ${:.2} less.", -n),
            (false, true) => format!("{name} made ${n:.2} more than just holding."),
            (false, false) => format!("{name} made ${:.2} less than just holding.", -n),
        }
    }).unwrap_or_else(|| words.clone());
    // Best first; then those that cannot be judged fairly; then those without a figure. The scale holds every figure and zero.
    let place = |r: &Value| (net(r).is_none(), !r["yours"]["warning"].is_null());
    let mut order: Vec<&Value> = rows.iter().collect();
    order.sort_by(|x, y| place(x).cmp(&place(y)).then(net(y).unwrap_or(0.0).total_cmp(&net(x).unwrap_or(0.0))));
    let order: Vec<Value> = order.iter().map(|r| r["key"].clone()).collect();
    let nets = || rows.iter().flat_map(|r| [r["yours"]["fees"]["vsHoldUsd"].as_f64(), r["yours"]["staked"]["vsHoldUsd"].as_f64()]).flatten();
    let scale = json!({ "lowUsd": num(nets().fold(0.0, f64::min)), "highUsd": num(nets().fold(0.0, f64::max)) });
    Ok(json!({ "short": brief_words, "order": order, "scale": scale, "amountUsd": num(amount), "range": range, "rangeChoices": choices, "best": best.filter(|_| fair.len() > 1 && level.is_none()).map(|b| b["key"].clone()), "words": words,
        "note": "yours is what the amount really earned in this range over up to 30 days, opened once and never moved. staked: gauge rewards in place of fees, never both. vsHoldUsd is the whole result against just holding the two tokens. Null: not measured. Gas is not counted. The past does not promise the future. Not financial advice." }))
}

pub fn definition(read: &Value) -> Value {
    json!({ "name": "where_to_lp", "title": "Where to put two tokens",
        "description": "I have ETH and USDC, where should I provide liquidity? Every pool that pairs two tokens, on every chain and DEX, in one answer: liquidity, fees of the last day, what a range really earned (fees or staking), risk grade, what an amount would make in a year, totals per chain, and an honest pick: the best earner among solid pools, the biggest and the busiest. Wrapped and bridged forms count as the same coin (ETH and WETH); similar pairs with another dollar or bitcoin are listed apart.",
        "inputSchema": { "type": "object", "properties": {
            "tokens": { "description": "Two tokens by symbol or address: \"ETH,USDC\" or [\"ETH\",\"USDC\"]. BTC means any wrapped bitcoin.", "anyOf": [{ "type": "string" }, { "type": "array", "items": { "type": "string" }, "minItems": 2, "maxItems": 2 }] },
            "amountUsd": { "type": "number", "exclusiveMinimum": 0, "description": "What you want to put in. Default 1000." },
            "chain": { "type": "string", "description": "Only this chain. Leave out for all." },
            "minTvlUsd": { "type": "number", "minimum": 0, "description": "Default 50000." },
            "limit": { "type": "integer", "minimum": 1, "maximum": 100, "description": "Pools listed. Default 30." }
        }, "required": ["tokens"] }, "annotations": read })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool(id: &str, chain: &str, pair: &str, tvl: f64, fees: f64, real: Option<f64>) -> Pool {
        let m = real.map(|r| json!([{ "range": "±5%", "aprPct": r, "netPct": 1.0, "inRangePct": 40.0, "days": 30.0 }]));
        serde_json::from_value(json!({ "id": id, "chain": chain, "pair": pair, "project": "uniswap-v3", "dex": "Uniswap", "version": "V3", "tvlUsd": tvl, "fees24hUsd": fees, "volume24hUsd": fees * 300.0, "feeTier": 500, "measured": m })).unwrap()
    }
    fn ask(v: Value, pools: Vec<Pool>) -> Result<Value, String> {
        where_to_lp(v.as_object().unwrap(), &Snapshot { pools, updated_at: None, chains: vec![] }).map_err(|e| e.0)
    }

    #[test]
    fn finds_the_pair_everywhere_and_picks_a_solid_one() {
        let l = || vec![
            pool("0x1", "Base", "WETH-USDC", 5e7, 9e4, Some(40.0)), pool("0x2", "Ethereum", "USDC-WETH", 9e7, 5e4, Some(30.0)),
            pool("0x3", "Arbitrum", "ETH-USDC.e", 2e5, 400.0, Some(300.0)), pool("0x4", "Optimism", "WETH-USDC", 3e6, 900.0, None),
            pool("0x5", "Base", "WETH-USDT", 4e6, 900.0, Some(35.0)), pool("0x6", "Base", "WETH-DEGEN", 4e6, 900.0, Some(90.0)),
        ];
        for t in [json!("eth and usdc"), json!("USDC/ETH"), json!(["WETH", "USDC"])] {
            let v = ask(json!({ "tokens": t, "amountUsd": 1000 }), l()).unwrap();
            assert_eq!((v["matches"].as_u64(), v["chainCount"].as_u64()), (Some(4), Some(4)));
            // The tiny pool earned the most and leads the list, but is not the pick.
            assert_eq!((&v["pools"][0]["chain"], &v["pools"][3]["chain"]), (&json!("Arbitrum"), &json!("Optimism")));
            assert_eq!((&v["answer"]["best"]["chain"], &v["answer"]["biggest"]["chain"], &v["answer"]["mostFees"]["chain"]), (&json!("Base"), &json!("Ethereum"), &json!("Base")));
            assert_eq!(v["pools"][1]["yearlyUsdAtRealApr"], 400.0);
            assert_eq!(v["answer"]["compare"].as_array().unwrap().len(), 3, "the pick, the biggest, then the next solid one");
            assert_eq!((v["similar"].as_array().unwrap().len(), &v["similar"][0]["pair"]), (1, &json!("WETH-USDT")));
        }
        // A lucky burst, and a big pool nobody measured.
        let v = ask(json!({ "tokens": "USDC,USDT" }), vec![pool("0x7", "Base", "USDC-USDT", 3e6, 35.0, None), { let mut p = pool("0x8", "Ethereum", "USDC-USDT", 3e6, 35.0, Some(31.5)); p.measured = Some(json!([{ "range": "±1%", "aprPct": 31.5, "netPct": 1.0, "inRangePct": 99.0, "days": 30.0 }])); p }]).unwrap();
        assert!(v["answer"]["best"].is_null() && v["pools"][1]["burst"].is_string() && v["pools"][1]["chain"] == "Ethereum");
        let v = ask(json!({ "tokens": "ETH,USDC" }), vec![pool("0x7", "Solana", "ETH-USDC", 3e7, 3e4, None), pool("0x8", "Base", "WETH-USDC", 1.5e6, 2e3, Some(40.0))]).unwrap();
        assert!(v["answer"]["words"].as_str().unwrap().starts_with("Most of the money is in") && v["answer"]["best"]["chain"] == "Base");
        // More money than the small pools can take.
        assert_eq!(ask(json!({ "tokens": "ETH,USDC", "amountUsd": 1_500_000 }), l()).unwrap()["answer"]["best"]["chain"], "Ethereum");
        assert!(ask(json!({ "tokens": "ETH" }), l()).is_err() && ask(json!({ "tokens": "ETH,NOPE" }), l()).is_err());
    }

    #[test]
    fn compares_what_the_person_chose() {
        let mut aero = pool("0x1", "Base", "WETH-USDC", 5e7, 9e4, Some(40.0));
        aero.staked_measured = Some(json!({ "ranges": [{ "range": "±5%", "aprPct": 60, "netPct": 3.0, "inRangePct": 40.0, "days": 30.0 }] }));
        let l = [aero, pool("0x2", "Ethereum", "USDC-WETH", 9e7, 5e4, Some(30.0)), pool("0x3", "Base", "WETH-USDC", 2e4, 1e3, Some(500.0))];
        let run = |a: Value| {
            let ps: Vec<&Pool> = l.iter().collect();
            let mut rows: Vec<Value> = l.iter().map(|p| json!({ "key": p.id, "pair": p.pair, "dex": "D", "chain": p.chain })).collect();
            compare_for(a.as_object().unwrap(), &ps, &mut rows).map(|v| (v, rows)).map_err(|e| e.0)
        };
        let (v, rows) = run(json!({ "amountUsd": 1000 })).unwrap();
        assert_eq!((&v["range"], &v["best"], &rows[0]["yours"]["better"]), (&json!("±5%"), &json!("0x1"), &json!("staked")));
        assert_eq!((&rows[0]["yours"]["staked"]["earnedUsd"], &rows[0]["yours"]["fees"]["earnedUsd"], &rows[0]["yours"]["staked"]["vsHoldUsd"]), (&json!(49.32), &json!(32.88), &json!(30)));
        // Best first, the pool that cannot be judged last, and a scale that holds zero and every figure.
        assert_eq!((&v["order"], &v["scale"]["lowUsd"]), (&json!(["0x1", "0x2", "0x3"]), &json!(0)));
        assert!(v["short"].as_str().unwrap().contains("did best: $30.00 more than just holding"), "{}", v["short"]);
        // Two results close together have no winner.
        let mut twin = pool("0x4", "Ethereum", "USDC-WETH", 9e7, 5e4, Some(40.0));
        twin.measured = l[0].measured.clone();
        let two = [&l[0], &twin].map(|p| { let mut p = p.clone(); p.staked_measured = None; p });
        let mut r2: Vec<Value> = two.iter().map(|p| json!({ "key": p.id, "pair": p.pair, "dex": "D", "chain": p.chain })).collect();
        let v2 = compare_for(json!({ "amountUsd": 1000 }).as_object().unwrap(), &two.iter().collect::<Vec<_>>(), &mut r2).map_err(|e| e.0).unwrap();
        assert!(v2["best"].is_null() && v2["short"].as_str().unwrap().starts_with("About the same: D on "), "{}", v2["short"]);
        // Small pool, big amount: shown, never the winner.
        assert!(rows[2]["yours"]["warning"].is_string() && v["words"].as_str().unwrap().contains("1 of 3 could not"));
        // Measured, but the amount is too big for all of them.
        assert!(run(json!({ "amountUsd": 1e10 })).unwrap().0["words"].as_str().unwrap().starts_with("No fair winner"));
        // A range nobody measured has no winner and no made up number.
        let (v, rows) = run(json!({ "range": "full" })).unwrap();
        assert!(v["best"].is_null() && rows[0]["yours"]["fees"].is_null() && v["words"].as_str().unwrap().contains("no honest winner"));
        assert_eq!(run(json!({ "range": "±5%" })).unwrap().0["range"], run(json!({ "range": 5 })).unwrap().0["range"]);
        assert!(run(json!({ "range": "wide" })).is_err());
    }

    #[test]
    fn names_of_the_same_coin() {
        assert!(is_it("ETH", "WETH") && is_it("usdt", "USD₮0") && is_it("BTC", "cbBTC") && !is_it("WBTC", "cbBTC") && !is_it("ETH", "wstETH") && !is_it("USDC", "USDT"));
        assert!(is_like("USDC", "USDT") && is_like("WBTC", "cbBTC") && !is_like("ETH", "USDC"));
    }
}
