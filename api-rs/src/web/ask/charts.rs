//! Charts for Ask answers. A chart is built from a tool's own result, never from the model's words, so every number on it
//! is real. The server also does the scaling: each point carries `h`, its height from 0 to 100, so the page only draws.
//!
//! Spec: `{ title, headline, sub, kind: "bars" | "line", points: [{ l, t, h }], zero?, x?: [first, last], open?: { label, href }, csv }`.

use serde_json::{json, Map, Value};

fn f(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).filter(|x| x.is_finite())
}

fn txt<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

/// $1,234 / $1.2M / $3.4B.
pub fn usd(x: f64) -> String {
    let a = x.abs();
    let (n, s) = if a >= 1e9 { (a / 1e9, "B") } else if a >= 1e6 { (a / 1e6, "M") } else if a >= 1e4 { (a / 1e3, "K") } else { (a, "") };
    let body = if s.is_empty() { if a >= 100.0 { group(n.round() as u64) } else { format!("{:.2}", n) } } else { format!("{:.1}", n) };
    format!("{}${body}{s}", if x < 0.0 { "-" } else { "" })
}

/// 1234567 as "1,234,567".
fn group(n: u64) -> String {
    let d = n.to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn pct(x: f64) -> String {
    if x.abs() >= 100.0 { format!("{:.0}%", x) } else { format!("{:.1}%", x) }
}

fn short(s: &str, n: usize) -> String {
    let t: String = s.chars().take(n).collect();
    if s.chars().count() > n { format!("{t}...") } else { t }
}

/// Ranked bars: the largest value is 100.
fn bars(title: &str, headline: String, sub: &str, rows: Vec<(String, f64, String)>, open: Option<(&str, String)>) -> Option<Value> {
    let rows: Vec<_> = rows.into_iter().filter(|r| r.1.is_finite()).collect();
    if rows.len() < 2 {
        return None;
    }
    let max = rows.iter().map(|r| r.1.abs()).fold(0.0, f64::max).max(f64::MIN_POSITIVE);
    let csv = std::iter::once("label,value".to_string()).chain(rows.iter().map(|r| format!("\"{}\",{}", r.0.replace('"', ""), r.1))).collect::<Vec<_>>().join("\n");
    let points: Vec<Value> = rows.iter().map(|r| json!({ "l": r.0, "t": r.2, "h": (r.1.abs() / max * 100.0 * 10.0).round() / 10.0 })).collect();
    Some(json!({ "title": title, "headline": headline, "sub": sub, "kind": "bars", "points": points, "csv": csv, "open": open.map(|(l, h)| json!({ "label": l, "href": h })) }))
}

/// A line over ordered points; heights run from the lowest to the highest value, and `zero` marks where 0 sits.
fn line(title: &str, headline: String, sub: &str, rows: Vec<(String, f64, String)>, open: Option<(&str, String)>) -> Option<Value> {
    if rows.len() < 3 {
        return None;
    }
    let (min, max) = rows.iter().fold((f64::MAX, f64::MIN), |a, r| (a.0.min(r.1), a.1.max(r.1)));
    let span = (max - min).max(f64::MIN_POSITIVE);
    let csv = std::iter::once("label,value".to_string()).chain(rows.iter().map(|r| format!("\"{}\",{}", r.0, r.1))).collect::<Vec<_>>().join("\n");
    let points: Vec<Value> = rows.iter().map(|r| json!({ "l": r.0, "t": r.2, "h": ((r.1 - min) / span * 100.0 * 10.0).round() / 10.0 })).collect();
    let zero = if min <= 0.0 && max >= 0.0 { Some(((0.0 - min) / span * 100.0 * 10.0).round() / 10.0) } else { None };
    Some(json!({ "title": title, "headline": headline, "sub": sub, "kind": "line", "points": points, "zero": zero, "x": [rows[0].0, rows[rows.len() - 1].0], "csv": csv, "open": open.map(|(l, h)| json!({ "label": l, "href": h })) }))
}

/// The charts for one tool result. Empty when the result has nothing worth drawing.
pub fn for_tool(name: &str, args: &Map<String, Value>, out: &Value) -> Vec<Value> {
    let arr = |k: &str| out[k].as_array().cloned().unwrap_or_default();
    let mut v: Vec<Option<Value>> = Vec::new();
    match name {
        "top_pools" | "search_pools" | "best_pools_for" => {
            let sort = args.get("sortBy").and_then(|s| s.as_str()).unwrap_or("fees");
            let pools: Vec<Value> = arr("pools").into_iter().take(10).collect();
            let (title, key, money) = match sort { "apr" => ("APR by pool", "aprPct", false), "tvl" => ("Liquidity by pool", "tvlUsd", true), "volume" => ("Volume, 24h by pool", "volume24hUsd", true), _ => ("Fees, 24h by pool", "fees24hUsd", true) };
            let rows: Vec<(String, f64, String)> = pools.iter().filter_map(|p| {
                let x = f(&p[key])?;
                Some((format!("{} · {}", txt(p, "pair"), short(txt(p, "chain"), 10)), x, if money { usd(x) } else { pct(x) }))
            }).collect();
            let total: f64 = rows.iter().map(|r| r.1).sum();
            let best = rows.iter().map(|r| r.1).fold(0.0, f64::max);
            let head = if money { usd(total) } else { pct(best) };
            let sub = if money { format!("across the top {} pools", rows.len()) } else { "highest in this list".to_string() };
            let href = format!("/pools?sort={}", match sort { "apr" => "apr", "tvl" => "tvl", "volume" => "volume", _ => "fees" });
            v.push(bars(title, head, &sub, rows, Some(("Open pools", href))));
        }
        "dex_summary" => {
            let rows: Vec<(String, f64, String)> = arr("dexes").iter().take(10).filter_map(|d| { let x = f(&d["feeAprPct"])?; Some((txt(d, "dex").to_string(), x, pct(x))) }).collect();
            let best = rows.iter().map(|r| r.1).fold(0.0, f64::max);
            v.push(bars("Fee APR by DEX", pct(best), "highest in this list", rows, Some(("Open DEXes", "/dexes".into()))));
        }
        "compare_yield" => {
            let rows: Vec<(String, f64, String)> = arr("markets").iter().take(8).filter_map(|m| { let x = f(&m["totalApyPct"])?; Some((format!("{} · {}", txt(m, "protocol"), short(txt(m, "name"), 22)), x, pct(x))) }).collect();
            let best = rows.iter().map(|r| r.1).fold(0.0, f64::max);
            v.push(bars("Yield by option", pct(best), "highest in this list", rows, Some(("Open Earn", format!("/earn?token={}", txt(out, "token"))))));
        }
        "lending_rates" => {
            let rows: Vec<(String, f64, String)> = arr("markets").iter().take(8).filter_map(|m| { let x = f(&m["supplyApyPct"])?; Some((format!("{} · {}", txt(m, "protocol"), short(txt(m, "token"), 16)), x, pct(x))) }).collect();
            let best = rows.iter().map(|r| r.1).fold(0.0, f64::max);
            v.push(bars("Supply rate by market", pct(best), "highest in this list", rows, Some(("Open Earn", "/earn".into()))));
        }
        "staking_rates" => {
            let rows: Vec<(String, f64, String)> = arr("staking").iter().take(8).filter_map(|m| { let x = f(&m["stakingApyPct"])?; Some((format!("{} · {}", txt(m, "protocol"), short(txt(m, "token"), 10)), x, pct(x))) }).collect();
            let best = rows.iter().map(|r| r.1).fold(0.0, f64::max);
            v.push(bars("Staking rate", pct(best), "highest in this list", rows, Some(("Open Earn", "/earn".into()))));
        }
        "wallet_tokens" => {
            let mut toks = arr("tokens");
            toks.sort_by(|a, b| f(&b["usd"]).unwrap_or(0.0).total_cmp(&f(&a["usd"]).unwrap_or(0.0)));
            let rows: Vec<(String, f64, String)> = toks.iter().take(8).filter_map(|t| { let x = f(&t["usd"])?; (x > 0.0).then(|| (format!("{} · {}", txt(t, "symbol"), short(txt(t, "chain"), 10)), x, usd(x))) }).collect();
            let total = f(&out["totalUsd"]).unwrap_or_else(|| rows.iter().map(|r| r.1).sum());
            v.push(bars("Tokens by value", usd(total), "in the wallet", rows, Some(("Open Portfolio", "/portfolio".into()))));
        }
        "lp_range_sim" => {
            let ranges = arr("ranges");
            let rows: Vec<(String, f64, String)> = ranges.iter().filter_map(|r| { let x = f(&r["feeAprPct"])?; Some((txt(r, "range").to_string(), x, pct(x))) }).collect();
            let best = rows.iter().map(|r| r.1).fold(0.0, f64::max);
            v.push(bars("Fee APR by range", pct(best), "for the narrowest range", rows, None));
            // The result against holding, by price move, for the range with the best net result.
            if let Some(r) = ranges.iter().max_by(|a, b| f(&a["netVsHoldUsd"]).unwrap_or(f64::MIN).total_cmp(&f(&b["netVsHoldUsd"]).unwrap_or(f64::MIN))) {
                let pts: Vec<(String, f64, String)> = r["lossAtMoves"].as_array().into_iter().flatten().filter_map(|m| { let mv = f(&m["priceMovePct"])?; let x = f(&m["vsHoldPct"])?; Some((format!("{}{}%", if mv > 0.0 { "+" } else { "" }, mv), x, pct(x))) }).collect();
                let worst = pts.iter().map(|p| p.1).fold(0.0, f64::min);
                v.push(line(&format!("Against holding, {} range", txt(r, "range")), pct(worst), "worst case in this range of price moves", pts, None));
            }
        }
        "estimate_lp_earnings" => {
            let (e, d) = (f(&out["earnUsdAtApr"]), f(&out["days"]));
            if let (Some(e), Some(d)) = (e, d) {
                let per_day = e / d.max(1.0);
                v.push(bars("Estimated fees", usd(per_day * 365.0), "a year at this APR", vec![("Per day".into(), per_day, usd(per_day)), ("Per month".into(), per_day * 30.0, usd(per_day * 30.0)), ("Per year".into(), per_day * 365.0, usd(per_day * 365.0))], None));
            }
        }
        _ => {}
    }
    v.into_iter().flatten().collect()
}

/// How many rows a tool returned: the longest list in the result, or 1.
pub fn rows_of(out: &Value) -> usize {
    out.as_object().map(|o| o.values().filter_map(|x| x.as_array().map(|a| a.len())).max().unwrap_or(1)).unwrap_or(1).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pools_become_bars_scaled_to_the_largest() {
        let out = json!({ "pools": [
            { "pair": "WETH-USDC", "chain": "Base", "fees24hUsd": 200000, "aprPct": 10.0, "tvlUsd": 5 },
            { "pair": "USDC-SUI", "chain": "Sui", "fees24hUsd": 100000, "aprPct": 20.0, "tvlUsd": 5 } ] });
        let c = for_tool("top_pools", &Map::new(), &out);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0]["points"][0]["h"], 100.0);
        assert_eq!(c[0]["points"][1]["h"], 50.0);
        assert_eq!(c[0]["headline"], "$300.0K");
    }

    #[test]
    fn range_sim_gives_bars_and_a_line() {
        let out = json!({ "ranges": [
            { "range": "±2%", "feeAprPct": 250.0, "netVsHoldUsd": 10, "lossAtMoves": [{"priceMovePct": -50, "vsHoldPct": -30.0}, {"priceMovePct": 0, "vsHoldPct": 0.0}, {"priceMovePct": 50, "vsHoldPct": -20.0}] },
            { "range": "±5%", "feeAprPct": 120.0, "netVsHoldUsd": 50, "lossAtMoves": [{"priceMovePct": -50, "vsHoldPct": -10.0}, {"priceMovePct": 0, "vsHoldPct": 0.0}, {"priceMovePct": 50, "vsHoldPct": -5.0}] } ] });
        let c = for_tool("lp_range_sim", &Map::new(), &out);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0]["kind"], "bars");
        assert_eq!(c[1]["kind"], "line");
        assert_eq!(c[1]["title"], "Against holding, ±5% range");
        // 0 sits between the lowest (-10) and highest (0) value: at the top.
        assert_eq!(c[1]["zero"], 100.0);
    }

    #[test]
    fn nothing_to_draw_gives_no_chart() {
        assert!(for_tool("top_pools", &Map::new(), &json!({ "pools": [] })).is_empty());
        assert!(for_tool("token_price", &Map::new(), &json!({ "priceUsd": 1 })).is_empty());
        assert_eq!(rows_of(&json!({ "pools": [1, 2, 3], "x": 1 })), 3);
    }

    #[test]
    fn money_and_percent_formats() {
        assert_eq!(usd(1_234_567.0), "$1.2M");
        assert_eq!(usd(950.4), "$950");
        assert_eq!(usd(2343.2), "$2,343");
        assert_eq!(usd(-12.5), "-$12.50");
        assert_eq!(pct(243.46), "243%");
        assert_eq!(pct(5.67), "5.7%");
    }
}
