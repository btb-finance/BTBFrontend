//! lp_range_sim: what a concentrated LP position earns and risks for a chosen range width: fee APR while in range,
//! how much of the time it stays in range, how often it would need a rebalance, impermanent loss at price moves,
//! and the net against simply holding.
//!
//! Model: the pool's measured ±5% range APR (or its fee APR) scaled by how concentrated the range is, and a price
//! that moves like a random walk with a daily volatility read from how often a ±5% range stayed in range (or a
//! default by pair type). It is an estimate to compare ranges, not a promise.

use crate::pools::{headline_apr, num, Pool};
use serde_json::{json, Value};

/// How many times more liquidity a range of ±r (as a price ratio 1+r each way) gives than the full range.
fn concentration(r: f64) -> f64 {
    let k = (1.0 + r).sqrt();
    1.0 / (1.0 - 1.0 / k)
}

/// Standard normal CDF.
fn phi(x: f64) -> f64 {
    0.5 * (1.0 + erf(x / std::f64::consts::SQRT_2))
}
fn erf(x: f64) -> f64 {
    // Abramowitz and Stegun 7.1.26.
    let t = 1.0 / (1.0 + 0.3275911 * x.abs());
    let y = 1.0 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * (-x * x).exp();
    if x >= 0.0 { y } else { -y }
}

/// Share of `days` the price stays within ±r, for a random walk with daily volatility `vol`.
fn time_in_range(r: f64, vol: f64, days: f64) -> f64 {
    let b = (1.0 + r).ln();
    let steps = 60;
    (1..=steps).map(|i| { let t = days * i as f64 / steps as f64; 2.0 * phi(b / (vol * t.sqrt())) - 1.0 }).sum::<f64>() / steps as f64
}

/// Impermanent loss of a ±r range when the price moves by `m` (e.g. 0.2 = +20%), against holding: negative %.
fn il(r: f64, m: f64) -> f64 {
    let k = 1.0 + m;
    let pa = 1.0 / (1.0 + r);
    let pb = 1.0 + r;
    // Value of one unit of liquidity at price p (starting price 1), and of holding the starting amounts.
    let value = |p: f64| {
        let sp = p.sqrt().clamp(pa.sqrt(), pb.sqrt());
        let x = 1.0 / sp - 1.0 / pb.sqrt();
        let y = sp - pa.sqrt();
        x * p + y
    };
    let (x0, y0) = (1.0 - 1.0 / pb.sqrt(), 1.0 - pa.sqrt());
    let hold = x0 * k + y0;
    (value(k) / hold - 1.0) * 100.0
}

/// Daily volatility: solved from how long a ±5% range stayed in range over the measured days, or a default.
fn daily_vol(p: &Pool) -> (f64, &'static str) {
    if let Some(ry) = p.range_yield.as_ref() && let (Some(inr), Some(days)) = (ry.in_range_pct, ry.days) && inr > 1.0 && inr < 99.5 && days >= 3.0 {
        let target = inr / 100.0;
        let (mut lo, mut hi) = (0.0005, 0.5);
        for _ in 0..50 {
            let mid = (lo + hi) / 2.0;
            if time_in_range(0.05, mid, days) > target { lo = mid } else { hi = mid }
        }
        return ((lo + hi) / 2.0, "from how often a ±5% range stayed in range");
    }
    if p.stable() {
        (0.001, "default for a stablecoin pair")
    } else {
        let majors = ["WETH", "ETH", "WBTC", "CBBTC", "BTC", "SOL", "WSOL", "USDC", "USDT", "USDG", "DAI", "WSTETH", "STETH", "WEETH", "CBETH", "RETH"];
        let syms: Vec<String> = p.pair.split('-').map(|s| s.to_uppercase()).collect();
        if syms.iter().all(|s| majors.contains(&s.as_str())) { (0.03, "default for a major pair") } else { (0.07, "default for a smaller token") }
    }
}

/// Above this share of the pool an amount would have changed what the pool paid.
const MOST_OF_POOL: f64 = 0.02;

/// Whole dollars, and cents where a dollar is a big part of it.
fn whole(x: f64) -> f64 {
    if x.abs() < 20.0 { cents(x) } else { x.round() }
}

fn cents(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// A measured range in dollars for an amount: `earnedUsd` (staked rewards on a staked row, else trading fees),
/// `priceMovesUsd` (what price moves took against holding) and `vsHoldUsd` (both together). A staked row also says what
/// the fees would have been without staking. A figure that was not measured stays null.
fn in_dollars(r: &mut Value, amount: f64) {
    let year = |v: &Value, days: f64| v.as_f64().map(|a| amount * a / 100.0 * days / 365.0);
    let Some(days) = r["days"].as_f64() else { return };
    let earned = year(&r["aprPct"], days);
    let net = r["netPct"].as_f64().map(|n| amount * n / 100.0);
    let moves = earned.zip(net).map(|(e, n)| n - e);
    let set = |x: Option<f64>| x.map_or(Value::Null, |x| num(cents(x)));
    let fees = year(&r["unstakedFeeAprPct"], days);
    if r.get("unstakedFeeAprPct").is_some() {
        r["unstakedFeesUsd"] = set(fees);
        r["unstakedVsHoldUsd"] = set(fees.zip(moves).map(|(f, m)| f + m));
    }
    // The three shown together add up to the cent.
    r["earnedUsd"] = set(earned);
    r["vsHoldUsd"] = set(net);
    r["priceMovesUsd"] = set(earned.zip(net).map(|(e, n)| cents(n) - cents(e)));
}

pub fn simulate(p: &Pool, amount: f64, days: f64, ranges: &[f64]) -> Value {
    if p.project == "metric" {
        return crate::metric::simulate(p, amount, days, ranges);
    }
    let (vol, vol_src) = daily_vol(p);
    // The ±5% measured APR is the anchor; without it, the pool's fee APR as if full range.
    let measured = p.apr_range.filter(|r| r.is_finite() && *r > 0.0);
    let base_full = p.apy_base.unwrap_or_else(|| headline_apr(p)).max(0.0);
    let (anchor, anchor_r, anchor_src): (f64, f64, &str) = match measured {
        Some(a) => (a, 0.05, "the pool's measured ±5% range APR"),
        // The pool's fee APR is what its average LP earns, and on a concentrated pool the average LP sits in a
        // range of roughly ±10% (±1% for a stable pair), not full range.
        None => (base_full, if p.stable() { 0.01 } else { 0.10 }, "the pool's fee APR (what its average LP earns)"),
    };
    let anchor_conc = if anchor_r.is_finite() { concentration(anchor_r) } else { 1.0 };
    let anchor_tir = if anchor_r.is_finite() { time_in_range(anchor_r, vol, days.min(30.0)).max(0.05) } else { 1.0 };
    // Fee APR while in range scales with concentration; it cannot exceed the plausible share of the pool's fees.
    let fees_year = p.fees_24h_usd.map(|f| f * 365.0);
    let rows: Vec<Value> = ranges
        .iter()
        .map(|&r| {
            let full = r >= 9.99;
            let conc = if full { 1.0 } else { concentration(r) };
            let in_range_apr = anchor / anchor_tir * conc / anchor_conc;
            let tir = if full { 1.0 } else { time_in_range(r, vol, days) };
            let mut apr = in_range_apr * tir;
            let mut capped = false;
            if let Some(fy) = fees_year && fy > 0.0 {
                // A deposit cannot take more than its weight in the in-range liquidity: at most about half the fees.
                let cap = fy * 0.5 / amount * 100.0;
                if apr > cap {
                    apr = cap;
                    capped = true;
                }
            }
            let earned = amount * apr / 100.0 * days / 365.0;
            let exit_days = if full { f64::INFINITY } else { ((1.0 + r).ln() / vol).powi(2) };
            let rebalances = if full { 0.0 } else { (days / exit_days).floor() };
            let moves: Vec<Value> = [-0.5, -0.2, -0.1, -0.05, 0.05, 0.1, 0.2, 0.5]
                .iter()
                .map(|m| json!({ "priceMovePct": num((m * 100.0_f64).round()), "vsHoldPct": num((il(if full { 1e9 } else { r }, *m) * 10.0).round() / 10.0) }))
                .collect();
            let typical = vol * days.sqrt();
            let il_typ = (il(if full { 1e9 } else { r }, typical) + il(if full { 1e9 } else { r }, -typical)) / 2.0;
            json!({
                "range": if full { "full range".to_string() } else { format!("±{}%", num(r * 100.0)) },
                "feeAprPct": num((apr * 10.0).round() / 10.0), "cappedAtPoolFees": capped,
                "timeInRangePct": num((tir * 1000.0).round() / 10.0),
                "feesUsd": num(whole(earned)),
                "expectedRebalances": if full { json!(0) } else { json!(rebalances) },
                "typicalMovePct": num((typical * 1000.0).round() / 10.0),
                "impermanentLossAtTypicalMovePct": num((il_typ * 10.0).round() / 10.0),
                "lossFromPriceMovesUsd": num(whole(amount * il_typ / 100.0)),
                "netVsHoldUsd": num(whole(earned + amount * il_typ / 100.0)),
                "lossAtMoves": moves,
            })
        })
        .collect();
    let mut out = json!({
        "pool": crate::pools::pool_key(p), "pair": p.pair, "chain": p.chain, "amountUsd": amount, "days": days,
        "liquidityModel": p.liquidity_model,
        "dailyVolatilityPct": num((vol * 10000.0).round() / 100.0), "volatilitySource": vol_src, "aprAnchor": anchor_src,
        "ranges": rows,
        "notes": [
            "Narrow ranges earn more while in range but leave it sooner: each exit means a rebalance (gas, a swap, and the loss locked in) or earning nothing until the price comes back.",
            "netVsHoldUsd = fees minus impermanent loss at a typical price move for the period. Big moves cost far more: see lossAtMoves.",
            "Estimates from recent data, not promises. Not financial advice.",
        ],
    });
    // Beside the estimate: what fixed ranges really did, and what that was for this amount.
    let fits = amount <= p.tvl() * MOST_OF_POOL;
    for (k, v) in [("measured", &p.measured), ("stakedMeasured", &p.staked_measured)] {
        if let Some(v) = v {
            let mut v = v.clone();
            let rows = if k == "measured" { v.as_array_mut() } else { v["ranges"].as_array_mut() };
            if fits {
                rows.into_iter().flatten().for_each(|r| in_dollars(r, amount));
            }
            out[k] = v;
        }
    }
    if let Some(h) = crate::pools::chain_id_of(p).and_then(|c| crate::realapr::price_history(c, &p.id)) {
        out["priceHistory"] = h;
    }
    if !fits && (p.measured.is_some() || p.staked_measured.is_some()) {
        out["measuredTooBig"] = json!("This amount is a large part of the pool: with it inside, everyone's earnings would have been lower, so the measured past gives no dollar figures for it.");
    }
    if p.measured.is_some()
        && let Some(n) = out["notes"].as_array_mut()
    {
        n.push(json!("measured: what ranges opened that many days ago and never moved really earned, from the pool's own fee counters (aprPct from fees, netPct the whole result against holding). earnedUsd, priceMovesUsd and vsHoldUsd are that for this amount. lp_history does the same for any width and amount."));
    }
    out
}

/// APR of a ±20% range left alone for a year (no resets): the honest figure for money nobody manages.
pub fn passive_apr(p: &Pool) -> f64 {
    let v = simulate(p, 1000.0, 365.0, &[0.2]);
    v["ranges"][0]["feeAprPct"].as_f64().unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_measured_past_in_dollars() {
        let mut r = json!({ "aprPct": 36.5, "netPct": 0.5, "days": 30.0 });
        in_dollars(&mut r, 1000.0);
        assert_eq!((&r["earnedUsd"], &r["priceMovesUsd"], &r["vsHoldUsd"]), (&json!(30), &json!(-25), &json!(5)));
        assert!(r.get("unstakedFeesUsd").is_none());
        // Staked: both ways with the same price moves.
        let mut r = json!({ "aprPct": 73.0, "unstakedFeeAprPct": 36.5, "netPct": 1.0, "days": 30.0 });
        in_dollars(&mut r, 1000.0);
        assert_eq!((&r["earnedUsd"], &r["unstakedFeesUsd"], &r["vsHoldUsd"], &r["unstakedVsHoldUsd"]), (&json!(60), &json!(30), &json!(10), &json!(-20)));
        // Not measured is never zero.
        let mut r = json!({ "aprPct": null, "unstakedFeeAprPct": 36.5, "netPct": null, "days": 30.0 });
        in_dollars(&mut r, 1000.0);
        assert_eq!((&r["earnedUsd"], &r["vsHoldUsd"], &r["unstakedVsHoldUsd"], &r["unstakedFeesUsd"]), (&Value::Null, &Value::Null, &Value::Null, &json!(30)));
        let mut r = json!({ "aprPct": 5.0 });
        in_dollars(&mut r, 1000.0);
        assert!(r.get("earnedUsd").is_none());
    }

    #[test]
    fn a_big_amount_gets_no_measured_dollars() {
        let mut p: Pool = serde_json::from_value(json!({ "id": "0xa", "project": "uniswap", "chain": "Base", "chainId": 8453, "pair": "WETH-USDC", "tvlUsd": 100_000.0, "apy": 20.0 })).unwrap();
        p.measured = Some(json!([{ "range": "±5%", "aprPct": 36.5, "netPct": 0.5, "days": 30.0 }]));
        let v = simulate(&p, 1000.0, 30.0, &[0.05]);
        assert!(v["measured"][0]["earnedUsd"] == 30 && v["measuredTooBig"].is_null(), "{v}");
        let v = simulate(&p, 5000.0, 30.0, &[0.05]);
        assert!(v["measured"][0]["earnedUsd"].is_null() && v["measured"][0]["aprPct"] == 36.5 && v["measuredTooBig"].is_string(), "{v}");
        assert!(v["ranges"][0]["lossFromPriceMovesUsd"].as_f64().unwrap() < 0.0);
        assert_eq!((whole(1.234), whole(123.4)), (1.23, 123.0));
    }
}
