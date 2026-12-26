//! `/aero-staking` moved: the list is `/pools` with "Aero staking", one pool's ranges are on its own page. This file keeps
//! the table of one pool, from the `staked_yield` tool: staked and not staked, for a person's own range and amount.

use super::*;
use pools_page::answer;

fn apr(v: &Value) -> String {
    if v.is_null() { UNSURE.into() } else { pct(v) }
}

/// The average, and under it what the unluckiest and the luckiest opening got.
fn spread(x: &Value, v: &Value) -> String {
    match (v["aprLowPct"].is_number(), v["aprHighPct"].is_number()) {
        (true, true) if v["aprLowPct"] != v["aprHighPct"] => format!(r#"{}<div class="muted" style="font-size:var(--t-foot)">{} to {}</div>"#, apr(x), pct(&v["aprLowPct"]), pct(&v["aprHighPct"])),
        _ => apr(x),
    }
}

/// The old address, with everything it asked for.
pub async fn moved(Query(qm): Q) -> Response {
    let get = |k: &str| qm.get(k).map(|x| x.trim().to_string()).unwrap_or_default();
    let pool = get("pool").to_lowercase();
    if pool.is_empty() {
        return redirect_perm(&format!("/pools?{}", qs(&[("kind", "aero".into()), ("chain", get("chain")), ("sort", get("sort"))])));
    }
    let key = if pool.contains(':') { pool } else { format!("base:{pool}") };
    redirect_perm(&format!("{}?{}#own", pool_href(&key), qs(&[("own", "1".into()), ("amount", get("amount")), ("range", get("range"))])))
}

/// An own amount and range; the page it is on answers.
pub(super) fn form(amount: f64, range: &str) -> String {
    format!(
        r##"<form class="ownf" action="#own"><span>Your own staked range</span><input type="hidden" name="own" value="1"><label class="tb-q">$<input name="amount" inputmode="decimal" aria-label="Amount in dollars" value="{}"></label><label class="tb-q">±<input name="range" inputmode="decimal" aria-label="Range in percent each way" placeholder="All" value="{}">%</label><button class="tbp">Show</button></form>"##,
        pct_plain(amount), esc(range)
    )
}

/// One pool: every range, or the person's own range and amount.
pub(super) async fn one(app: &App, pool: &str, range: &str, amount: f64) -> Result<String, String> {
    let mut a = args(&[("pool", json!(pool)), ("amountUsd", json!(amount))]);
    if let Ok(x) = range.parse::<f64>() {
        a.insert("rangePct".into(), json!(x));
    }
    api(app, "staked_yield", a).await.map(|v| ranges(&v))
}

fn ranges(v: &Value) -> String {
    if v["ranges"].as_array().is_none_or(Vec::is_empty) {
        return note(s(v, "why"), false);
    }
    let rows: String = v["ranges"].as_array().into_iter().flatten().map(|r| {
        let (word, color) = answer(r);
        let mine = &r["forAmount"];
        format!(
            r#"<tr><td><b>{}</b></td><td class="n {color}"><b>{word}</b></td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td></tr>"#,
            esc(s(r, "range")), spread(&r["aprPct"], r), apr(&r["unstakedFeeAprPct"]), mine["earnedUsd"].as_f64().map(|x| format!("${x:.2}")).unwrap_or_else(|| UNSURE.into()), pct(&r["dayAprPct"]), pct(&r["inRangePct"])
        )
    }).collect();
    format!(r#"<div class="scroll"><table><thead><tr><th>{} days</th><th class="n">Better</th><th class="n">Staked</th><th class="n">Not staked</th><th class="n">Your AERO</th><th class="n">Last 24h</th><th class="n">In range</th></tr></thead><tbody>{rows}</tbody></table></div>"#, pct_plain(v["days"].as_f64().unwrap_or(0.0).round()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn says_which_was_better() {
        let h = ranges(&json!({ "pair": "A-B", "chain": "Base", "days": 30, "ranges": [{ "range": "±5%", "better": "same", "aprPct": 10.0, "aprLowPct": 7.0, "aprHighPct": 14.0, "unstakedFeeAprPct": 10.2, "inRangePct": 90, "forAmount": { "earnedUsd": 8.2 } }] }));
        assert!(h.contains(">Same<") && h.contains("$8.20") && h.contains(" to 14"));
    }
}
