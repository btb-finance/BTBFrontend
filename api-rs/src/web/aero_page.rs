//! `/aero-staking`: for every Aero pool that is measured, what a position earned staked and not staked over the last
//! 30 days, and which was better. Every number and every answer comes from the `staked_yield` tool.

use super::*;

const SORTS: [(&str, &str); 5] = [("size", "Biggest pools"), ("gain", "Staking won by most"), ("loss", "Fees won by most"), ("apr", "Best staked APR"), ("aero", "Most AERO paid")];
const CHAINS: [&str; 6] = ["Base", "Ethereum", "OP Mainnet", "Arbitrum", "Ink", "Arc"];

/// The tool's answer in two words, with its color.
fn answer(v: &Value) -> (&'static str, &'static str) {
    match v["better"].as_str() {
        Some("stake") => ("Stake", "ok"),
        Some("dont_stake") => ("Don't stake", "warn"),
        Some("same") => ("About the same", ""),
        _ => ("Not certain", "muted"),
    }
}
fn apr(v: &Value) -> String {
    if v.is_null() { "not certain".into() } else { pct(v) }
}

/// The average, and under it what the unluckiest and the luckiest opening got.
fn spread(x: &Value, v: &Value) -> String {
    match (v["aprLowPct"].is_number(), v["aprHighPct"].is_number()) {
        (true, true) if v["aprLowPct"] != v["aprHighPct"] => format!(r#"{}<div class="muted" style="font-size:var(--t-foot)">{} to {}</div>"#, apr(x), pct(&v["aprLowPct"]), pct(&v["aprHighPct"])),
        _ => apr(x),
    }
}

pub async fn page(State(app): State<App>, Query(qm): Q) -> Response {
    let get = |k: &str| qm.get(k).map(|x| x.trim().to_string()).unwrap_or_default();
    let (chain, sort, pool) = (get("chain"), get("sort"), get("pool"));
    let sort = if SORTS.iter().any(|x| x.0 == sort) { sort } else { "size".into() };
    let mut pg = Page::new("Aero: stake or not?", "aero-staking", None);
    pg.desc = Some("What Aero LP positions really earned over the last 30 days: staked for AERO, or not staked for trading fees, side by side for every measured pool.");
    pg.tools.push("staked_yield");
    let mut body = String::from(r#"<h1>Aero: stake or not?</h1><p class="sub">Staked positions get AERO, the others keep the trading fees. This is what each one really earned over the last 30 days.</p>"#);
    if !pool.is_empty() {
        body.push_str(&one(&app, &pool, &get("range"), &get("amount")).await);
        return ok(pg.render(&body), "no-store");
    }
    let chains: Vec<(String, String)> = std::iter::once((String::new(), "All chains".to_string())).chain(CHAINS.iter().map(|c| (c.to_string(), c.to_string()))).collect();
    let sorts: Vec<(String, String)> = SORTS.iter().map(|x| (x.0.to_string(), x.1.to_string())).collect();
    body.push_str(&ui::Bar { action: "/aero-staking", filters: vec![ui::Pick { name: "chain", title: "Chain", cur: &chain, none: "", opts: &chains, logos: &[] }], settings: vec![ui::Pick { name: "sort", title: "Sort", cur: &sort, none: "size", opts: &sorts, logos: &[] }], ..Default::default() }.html());
    let mut a = args(&[("sortBy", json!(sort)), ("limit", json!(300))]);
    if !chain.is_empty() {
        a.insert("chain".into(), json!(chain));
    }
    match api(&app, "staked_yield", a).await {
        Ok(v) => body.push_str(&list(&v)),
        Err(e) => body.push_str(&note(&e, true)),
    }
    ok(pg.render(&body), "public, max-age=120")
}

fn list(v: &Value) -> String {
    let rows: String = v["pools"].as_array().into_iter().flatten().map(|p| {
        let (a, key) = (&p["answer"], format!("{}:{}", s(p, "chain").to_lowercase(), s(p, "pool")));
        let (word, color) = answer(a);
        let href = format!("/aero-staking?{}", qs(&[("pool", p["poolKey"].as_str().unwrap_or(&key).to_string())]));
        format!(
            r#"<tr><td><div class="pc">{}<div><a href="{}"><b>{}</b></a><div class="muted" style="font-size:var(--t-foot)">{} <span class="sep">·</span> {}</div></div></div></td><td class="n {color}"><b>{word}</b></td><td class="n">{}</td><td class="n">{}</td><td class="n hide">{}</td><td class="n hide">{}</td></tr>"#,
            pair_logos(p), esc(&href), esc(s(p, "pair")), esc(s(p, "chain")), a["range"].as_str().map(esc).unwrap_or_else(|| "too new or almost empty".into()),
            spread(&a["stakedAprPct"], a), apr(&a["feeAprPct"]), pct(&a["dayAprPct"]), usd_v(&p["tvlUsd"])
        )
    }).collect();
    let c = &v["answers"];
    let waiting = v["notReadYet"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ");
    format!(
        r#"<section class="panel"><div class="ph"><h2>{} pools</h2><span class="muted" style="font-size:var(--t-foot)">staking won in {}, fees in {}, about the same in {}, not certain in {}</span></div><div class="scroll"><table><thead><tr><th>Pool</th><th class="n">Last 30 days</th><th class="n">Staked</th><th class="n">Not staked</th><th class="n hide">Last 24 hours</th><th class="n hide">TVL</th></tr></thead><tbody>{rows}</tbody></table></div></section>
<p class="muted" style="font-size:var(--t-foot)">Yearly rates for a position opened once and never moved, in the range under the pool's name: the narrowest one with a certain figure. The hour you open changes the result, so eight openings are averaged; the small numbers are the lowest and the highest of them. "Last 24 hours" is the staking pace while the price stays in the range. The past does not promise the future. Not financial advice.{}</p>"#,
        v["poolsMeasured"], c["stake"], c["dontStake"], c["same"], c["notCertain"],
        if waiting.is_empty() { String::new() } else { format!(" Not read yet: {}.", esc(&waiting)) }
    )
}

/// One pool: every range, or the person's own range and amount.
async fn one(app: &App, pool: &str, range: &str, amount: &str) -> String {
    let mut a = args(&[("pool", json!(pool))]);
    for (k, x) in [("rangePct", range), ("amountUsd", amount)] {
        if let Ok(x) = x.parse::<f64>() {
            a.insert(k.into(), json!(x));
        }
    }
    let form = format!(
        r#"<form action="/aero-staking" class="panel pad" style="display:flex;gap:12px;flex-wrap:wrap;align-items:end"><input type="hidden" name="pool" value="{}"><label>Amount in $<br><input class="input" name="amount" inputmode="decimal" value="{}"></label><label>Range, % each way<br><input class="input" name="range" inputmode="decimal" placeholder="all" value="{}"></label><button class="btn go">Show</button></form>"#,
        esc(pool), esc(if amount.is_empty() { "1000" } else { amount }), esc(range)
    );
    let back = r#"<p><a href="/aero-staking">All pools</a></p>"#;
    match api(app, "staked_yield", a).await {
        Ok(v) => format!("{back}{form}{}", ranges(&v, pool)),
        Err(e) => format!("{back}{form}{}", note(&e, true)),
    }
}

fn ranges(v: &Value, key: &str) -> String {
    if v["ranges"].as_array().is_none_or(Vec::is_empty) {
        return note(s(v, "why"), false);
    }
    let rows: String = v["ranges"].as_array().into_iter().flatten().map(|r| {
        let (word, color) = answer(r);
        let mine = &r["forAmount"];
        format!(
            r#"<tr><td><b>{}</b></td><td class="n {color}"><b>{word}</b></td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n hide">{}</td><td class="n hide">{}</td></tr>"#,
            esc(s(r, "range")), spread(&r["aprPct"], r), apr(&r["unstakedFeeAprPct"]), mine["earnedUsd"].as_f64().map(|x| format!("${x:.2}")).unwrap_or_else(|| "not certain".into()), pct(&r["dayAprPct"]), pct(&r["inRangePct"])
        )
    }).collect();
    format!(
        r#"<section class="panel"><div class="ph"><h2><a href="{}">{}</a></h2><span class="muted" style="font-size:var(--t-foot)">last {} days on {}</span></div><div class="scroll"><table><thead><tr><th>Range</th><th class="n">Better</th><th class="n">Staked</th><th class="n">Not staked</th><th class="n">You would have got</th><th class="n hide">Last 24 hours</th><th class="n hide">In range</th></tr></thead><tbody>{rows}</tbody></table></div><div class="pad muted" style="font-size:var(--t-foot)">"You would have got" is the AERO for your amount, staked the whole time, in dollars. Your own money makes everybody's share smaller, which is counted there. Not certain: the rewards came in a jump, or the pool was almost empty for a while, so a yearly rate could be far off. Not financial advice.</div></section>"#,
        esc(&pool_href(key)), esc(s(v, "pair")), pct_plain(v["days"].as_f64().unwrap_or(0.0)), esc(s(v, "chain"))
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn says_which_was_better() {
        let row = |b: Value, st: Value| json!({ "pair": "A-B", "chain": "Base", "pool": "0xab", "poolKey": "base:0xab", "tvlUsd": 5e6, "answer": { "range": "±5%", "better": b, "stakedAprPct": st, "feeAprPct": 12.0, "dayAprPct": 69.0 } });
        let h = list(&json!({ "poolsMeasured": 3, "answers": { "stake": 1, "dontStake": 1, "same": 0, "notCertain": 1 }, "pools": [row(json!("stake"), json!(40.0)), row(json!("dont_stake"), json!(5.0)), row(Value::Null, Value::Null)] }));
        for want in [">Stake<", ">Don't stake<", ">Not certain<", "not certain", "/aero-staking?pool=base", "staking won in 1, fees in 1"] {
            assert!(h.contains(want), "missing {want}");
        }
        let h = ranges(&json!({ "pair": "A-B", "chain": "Base", "days": 30, "ranges": [{ "range": "±5%", "better": "same", "aprPct": 10.0, "aprLowPct": 7.0, "aprHighPct": 14.0, "unstakedFeeAprPct": 10.2, "inRangePct": 90, "forAmount": { "earnedUsd": 8.2 } }] }), "base:0xab");
        assert!(h.contains("About the same") && h.contains("$8.20") && h.contains(" to 14"));
    }
}
