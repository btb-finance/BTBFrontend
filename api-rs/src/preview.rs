//! The preview every build tool returns: what will change, what it costs, when it arrives and what was checked, in one fixed
//! shape. An AI reads it to tell the person what they are about to sign, and the Ask page draws it as an approval card.
//!
//! `preview = { title, chainId, chain, changes: [{ label, detail, amount, usd?, tone, before?, after? }], rows: [{ label, value }],
//! scope, checks: [{ label, state }], warnings, footnote }`. Amounts are text with their symbol; `tone` is "out" or "in".

use serde_json::{json, Value};

fn txt<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

fn dollars(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

pub(crate) fn usd(x: f64) -> String {
    if x.abs() >= 100.0 {
        let d = (x.abs().round() as u64).to_string();
        let mut out = String::new();
        for (i, c) in d.chars().enumerate() {
            if i > 0 && (d.len() - i) % 3 == 0 {
                out.push(',');
            }
            out.push(c);
        }
        format!("${out}")
    } else {
        format!("${:.2}", x.abs())
    }
}

/// A balance as short text: up to 6 significant digits.
pub(crate) fn short(x: f64) -> String {
    if x == 0.0 { return "0".into(); }
    let s = if x.abs() >= 1000.0 { format!("{:.0}", x) } else if x.abs() >= 1.0 { format!("{:.4}", x) } else { format!("{:.6}", x) };
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    if s.is_empty() { "0".into() } else { s }
}

/// A price to 6 significant digits, however small ("0.0000334894").
fn price(x: f64) -> String {
    if x == 0.0 || !x.is_finite() { return "0".into(); }
    let d = (5 - x.abs().log10().floor() as i32).clamp(0, 18) as usize;
    let s = format!("{x:.d$}");
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}

/// A deposit's range: how far each end is from the price now, and the two prices themselves (none for a full range).
fn range(r: &Value) -> (String, Option<String>) {
    let (Some(lo), Some(hi), Some(a), Some(b)) = (r["priceLow"].as_f64(), r["priceHigh"].as_f64(), r["lowPct"].as_f64(), r["highPct"].as_f64()) else {
        return ("Full range".into(), None);
    };
    let pct = |x: f64| format!("{}{}%", if x > 0.0 { "+" } else { "" }, short((x * 100.0).round() / 100.0));
    (format!("{} to {} from the price now", pct(a), pct(b)), Some(format!("{} to {} {}", price(lo), price(hi), txt(r, "unit"))))
}

fn num(s: &str) -> Option<f64> {
    s.split_whitespace().next().and_then(|x| x.replace(',', "").parse().ok())
}

fn change(label: &str, detail: String, amount: String, tone: &str, usd_v: Option<f64>, before: Option<f64>, spend: Option<f64>) -> Value {
    let mut c = json!({ "label": label, "detail": detail, "amount": amount, "tone": tone });
    if let Some(u) = usd_v { c["usd"] = json!(format!("{}{}", if tone == "out" { "-" } else { "+" }, usd(u))); }
    if let (Some(b), Some(s)) = (before, spend) {
        c["before"] = json!(short(b));
        // A wallet that is short has no "after": the check line says so.
        if b >= s {
            c["after"] = json!(short(b - s));
        }
    }
    c
}

pub fn build(r: &Value, title: &str) -> Value {
    let chain = crate::tokens::chain_name(r["chainId"].as_i64().unwrap_or(0));
    let q = &r["quote"];
    let mut changes: Vec<Value> = Vec::new();
    let mut rows: Vec<Value> = Vec::new();
    let mut spend_text = String::new();
    let before = dollars(&r["balanceIn"]);
    if q["symbolIn"].is_string() && q["symbolOut"].is_string() {
        // A swap.
        let (ain, sin, aout, sout) = (txt(q, "amountIn"), txt(q, "symbolIn"), txt(q, "amountOut"), txt(q, "symbolOut"));
        changes.push(change("You send", format!("{sin} on {chain}"), format!("-{ain} {sin}"), "out", dollars(&q["amountInUsd"]), before, num(ain)));
        changes.push(change("You get", format!("{sout} on {chain}"), format!("+{aout} {sout}"), "in", dollars(&q["amountOutUsd"]), None, None));
        if let Some(g) = dollars(&q["gasUsd"]) { rows.push(json!({ "label": "Network fee", "value": format!("about {} in gas", usd(g)) })); }
        if let Some(f) = dollars(&q["btbFeePct"]) { rows.push(json!({ "label": "BTB fee", "value": format!("{}%, already in the price", short(f)) })); }
        if let Some(i) = dollars(&q["priceImpactPct"]) { rows.push(json!({ "label": "Price impact", "value": format!("{}%", short(i)) })); }
        if !txt(q, "minReceived").is_empty() { rows.push(json!({ "label": "You receive at least", "value": format!("{} {sout}", txt(q, "minReceived")) })); }
        if !txt(q, "route").is_empty() { rows.push(json!({ "label": "Route", "value": txt(q, "route") })); }
        spend_text = format!("{ain} {sin}");
    } else if q["send"].is_string() && q["receive"].is_string() {
        // A bridge.
        let send = txt(q, "send");
        let (amt, from) = send.split_once(" on ").unwrap_or((send, ""));
        changes.push(change("You send", format!("on {from}"), format!("-{amt}"), "out", dollars(&q["sendUsd"]), before, num(amt)));
        changes.push(change("You get", format!("on {}", txt(q, "onChain")), format!("+{}", txt(q, "receive")), "in", dollars(&q["receiveUsd"]), dollars(&r["balanceOut"]), num(txt(q, "receive")).map(|x| -x)));
        if !txt(q, "eta").is_empty() { rows.push(json!({ "label": "Arrives", "value": txt(q, "eta") })); }
        let (f, g) = (dollars(&q["feesUsd"]).unwrap_or(0.0), dollars(&q["gasUsd"]).unwrap_or(0.0));
        rows.push(json!({ "label": "Fees", "value": format!("{} bridge, {} gas", usd(f), usd(g)) }));
        if !txt(q, "receiveAtLeast").is_empty() { rows.push(json!({ "label": "You receive at least", "value": txt(q, "receiveAtLeast") })); }
        if !txt(q, "route").is_empty() { rows.push(json!({ "label": "Route", "value": txt(q, "route") })); }
        spend_text = amt.to_string();
    } else if let Some(dep) = r["deposit"].as_object() {
        // A liquidity deposit: each token goes in, a position comes out.
        for (sym, d) in dep {
            let a = txt(d, "amount");
            changes.push(change("You deposit", format!("{sym} on {chain}"), format!("-{a} {sym}"), "out", None, dollars(&d["walletBalance"]), num(a)));
        }
        let (words, prices) = range(&r["range"]);
        changes.push(json!({ "label": "You get", "detail": "A liquidity position", "amount": words, "tone": "in" }));
        if let Some(p) = prices {
            rows.push(json!({ "label": "Price range", "value": p }));
            rows.push(json!({ "label": "Price now", "value": format!("{} {}", price(r["range"]["priceNow"].as_f64().unwrap_or(0.0)), txt(&r["range"], "unit")) }));
        }
        spend_text = dep.iter().map(|(s, d)| format!("{} {s}", txt(d, "amount"))).collect::<Vec<_>>().join(" and ");
    } else if let (Some(sym), Some(a)) = (r["token"]["symbol"].as_str().or_else(|| r["token"].as_str()), r["amount"].as_str().or_else(|| r["amount"].as_f64().map(|_| "").filter(|x| !x.is_empty()))) {
        // Lending, withdrawals, vaults: one token moves.
        let out = !title.to_lowercase().starts_with("withdraw") && !title.to_lowercase().starts_with("take");
        changes.push(change(if out { "You send" } else { "You get" }, format!("{sym} on {chain}"), format!("{}{a} {sym}", if out { "-" } else { "+" }), if out { "out" } else { "in" }, None, None, None));
        if let Some(apy) = dollars(&r["supplyApyPct"]) { rows.push(json!({ "label": "Rate", "value": format!("{}% a year", short(apy)) })); }
        spend_text = format!("{a} {sym}");
    }
    let n = r["transactions"].as_array().map(|t| t.len()).unwrap_or(0);
    let scope = if spend_text.is_empty() {
        format!("This signs {n} step{}, once.", if n == 1 { "" } else { "s" })
    } else {
        format!("This signs {n} step{} for exactly {spend_text}, once. Approvals are for that amount only.", if n == 1 { "" } else { "s" })
    };
    let sim = &r["simulation"];
    let (label, state) = match txt(sim, "status") {
        "passed" => ("Dry run passed".to_string(), "ok"),
        "skipped" if r["balanceOk"] == false => ("Dry run skipped: not enough balance".to_string(), "bad"),
        "skipped" => ("Dry run runs after the approval".to_string(), "wait"),
        "reverted" => ("Dry run failed".to_string(), "bad"),
        _ => ("No dry run".to_string(), "wait"),
    };
    let warnings: Vec<Value> = r["warnings"].as_array().into_iter().flatten().filter(|w| w.is_string()).take(3).cloned().collect();
    json!({ "title": title, "chainId": r["chainId"], "chain": chain, "changes": changes, "rows": rows, "scope": scope, "checks": [{ "label": label, "state": state }], "warnings": warnings, "footnote": "The dry run reads your balances first." })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_swap_shows_what_changes_with_balances() {
        let r = json!({ "chainId": 8453, "balanceIn": "1.71", "balanceOk": true,
            "quote": { "amountIn": "1.5", "symbolIn": "USDC", "amountOut": "0.001", "symbolOut": "ETH", "amountInUsd": 1.5, "amountOutUsd": 1.48, "gasUsd": 0.01, "btbFeePct": 1, "priceImpactPct": 0, "minReceived": "0.00099", "route": "kyber" },
            "transactions": [{}, {}], "simulation": { "status": "passed" }, "warnings": [] });
        let p = build(&r, "Swap 1.5 USDC for ETH");
        assert_eq!(p["changes"][0]["amount"], "-1.5 USDC");
        assert_eq!(p["changes"][0]["before"], "1.71");
        assert_eq!(p["changes"][0]["after"], "0.21");
        assert_eq!(p["changes"][0]["usd"], "-$1.50");
        assert_eq!(p["changes"][1]["amount"], "+0.001 ETH");
        assert_eq!(p["rows"][1]["value"], "1%, already in the price");
        assert!(p["scope"].as_str().unwrap().contains("2 steps for exactly 1.5 USDC"));
        assert_eq!(p["checks"][0]["state"], "ok");
    }

    #[test]
    fn a_bridge_shows_both_chains_and_arrival() {
        let r = json!({ "chainId": 8453, "balanceIn": "5", "balanceOk": true,
            "quote": { "send": "1 USDC on Base", "receive": "0.99 USDC", "receiveAtLeast": "0.99 USDC", "onChain": "Arbitrum", "route": "across", "sendUsd": 1, "receiveUsd": 0.99, "feesUsd": 0.01, "gasUsd": 0, "eta": "under a minute" },
            "transactions": [{}], "simulation": { "status": "skipped" }, "warnings": ["Slow chain"] });
        let p = build(&r, "Bridge 1 USDC to Arbitrum");
        assert_eq!(p["changes"][0]["detail"], "on Base");
        assert_eq!(p["changes"][1]["detail"], "on Arbitrum");
        assert_eq!(p["changes"][0]["after"], "4");
        assert_eq!(p["rows"][0]["value"], "under a minute");
        assert_eq!(p["checks"][0]["state"], "wait");
        assert_eq!(p["warnings"][0], "Slow chain");
    }

    #[test]
    fn missing_balance_is_called_out() {
        let r = json!({ "chainId": 1, "balanceOk": false, "quote": { "amountIn": "1", "symbolIn": "ETH", "amountOut": "1", "symbolOut": "USDC" }, "transactions": [{}], "simulation": { "status": "skipped" } });
        assert_eq!(build(&r, "Swap")["checks"][0]["state"], "bad");
    }

    #[test]
    fn a_deposit_lists_each_token() {
        let r = json!({ "chainId": 8453, "deposit": { "WETH": { "amount": "0.001", "walletBalance": "0.5" }, "USDC": { "amount": "1.5", "walletBalance": "10" } }, "range": { "rangePct": 5.0, "tickLower": -10, "priceLow": 1425.0, "priceHigh": 1575.0, "priceNow": 1500.0, "lowPct": -5.0, "highPct": 5.0, "unit": "USDC per WETH" }, "transactions": [{}, {}, {}], "simulation": { "status": "passed" } });
        let p = build(&r, "Open a position");
        assert_eq!(p["changes"].as_array().unwrap().len(), 3);
        assert_eq!(p["changes"][0]["after"], "0.499");
        assert_eq!(p["changes"][2]["amount"], "-5% to +5% from the price now");
        assert_eq!(p["rows"][0]["value"], "1425 to 1575 USDC per WETH");
        assert_eq!(p["rows"][1]["value"], "1500 USDC per WETH");
    }

    #[test]
    fn a_custom_range_shows_its_own_prices_not_the_default_percent() {
        let args = |v: Value| v.as_object().unwrap().clone();
        let base = || json!({ "rangePct": 5.0, "tickLower": 1, "tickUpper": 2, "priceLow": 0.0001625, "priceHigh": 0.0002025 });
        let mut r = base();
        crate::builders::describe_range(&args(json!({ "minPrice": 0.0001625, "maxPrice": 0.0002025 })), &mut r, true, 0.00018, "WETH per AERO".into());
        assert!(r["rangePct"].is_null());
        assert_eq!((&r["kind"], &r["lowPct"], &r["highPct"]), (&json!("custom"), &json!(-9.72), &json!(12.5)));
        let p = build(&json!({ "chainId": 8453, "deposit": { "WETH": { "amount": "0.001" } }, "range": r, "transactions": [{}] }), "Open");
        assert_eq!(p["changes"][1]["amount"], "-9.72% to +12.5% from the price now");
        assert_eq!(p["rows"][0]["value"], "0.0001625 to 0.0002025 WETH per AERO");
        // One sided and tick ranges ignored rangePct too; a percent range keeps it, a full one has no ends.
        let kind = |a: Value, pct: Value| { let mut r = base(); r["rangePct"] = pct; crate::builders::describe_range(&args(a), &mut r, false, 0.00018, "x".into()); (r["kind"].clone(), r["rangePct"].clone(), range(&r).0) };
        assert_eq!(kind(json!({ "oneSide": "above" }), json!(5.0)).0, "oneSided");
        assert_eq!(kind(json!({ "rangeTicks": 3 }), json!(5.0)), (json!("ticks"), Value::Null, "-9.72% to +12.5% from the price now".into()));
        assert_eq!(kind(json!({}), json!(5.0)).1, 5.0);
        assert_eq!(kind(json!({}), Value::Null), (json!("full"), Value::Null, "Full range".into()));
    }
}
