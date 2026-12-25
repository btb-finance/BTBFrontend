//! `/where`: two tokens and an amount, every pool that pairs them on every chain. All of it is the `where_to_lp` answer.

use super::*;

const TRY: [&str; 6] = ["ETH-USDC", "BTC-USDC", "ETH-BTC", "SOL-USDC", "USDC-USDT", "ETH-USDT"];

pub async fn page(State(app): State<App>, Query(qm): Q) -> Response {
    let get = |k: &str| qm.get(k).map(|x| x.trim().to_string()).filter(|x| !x.is_empty());
    let (tokens, amount) = (get("tokens").unwrap_or_else(|| "ETH-USDC".into()), get("amount").unwrap_or_else(|| "1000".into()));
    let mut pg = Page::new("Where to put your tokens", "where", None);
    pg.desc = Some("Two tokens in, every pool on every chain out: liquidity, daily fees and what a position really earned over 30 days, with an honest pick.");
    pg.tools.push("where_to_lp");
    let chips: String = TRY.iter().map(|t| format!(r#"<a class="btn" href="/where?{}">{t}</a>"#, esc(&qs(&[("tokens", t.to_string()), ("amount", amount.clone())])))).collect();
    let mut body = format!(
        r#"<h1>Where should I put my tokens?</h1><p class="sub">Name two tokens. You get every pool that pairs them, on every chain.</p>
<form action="/where" class="panel pad" style="display:flex;gap:12px;flex-wrap:wrap;align-items:end"><label>Tokens<br><input class="input" name="tokens" value="{}" autocomplete="off"></label><label>Amount in $<br><input class="input" name="amount" inputmode="decimal" value="{}"></label><button class="btn go">Compare</button></form><div style="display:flex;gap:8px;flex-wrap:wrap;margin:12px 0">{chips}</div>"#,
        esc(&tokens), esc(&amount)
    );
    let mut a = args(&[("tokens", json!(tokens)), ("limit", json!(100))]);
    if let Ok(x) = amount.replace([',', '$'], "").parse::<f64>() {
        a.insert("amountUsd".into(), json!(x));
    }
    match api(&app, "where_to_lp", a).await {
        Ok(v) => body.push_str(&render(&v)),
        Err(e) => body.push_str(&note(&e, true)),
    }
    ok(pg.render(&body), "public, max-age=120")
}

fn earned(v: &Value) -> String {
    if v.is_null() { "not measured".into() } else { pct(v) }
}

/// Under it what the whole pool pays today, or that the figure came from a short burst.
fn cell(p: &Value) -> String {
    let under = if p["burst"].is_string() { "a short burst".to_string() } else if p["poolFeeAprTodayPct"].is_null() { String::new() } else { format!("pool average {}", pct(&p["poolFeeAprTodayPct"])) };
    format!(r#"{}<div class="muted sub2" style="font-size:var(--t-foot)">{under}</div>"#, earned(&p["bestRealAprPct"]))
}

fn render(v: &Value) -> String {
    let ans = &v["answer"];
    let pick = |title: &str, p: &Value| {
        if p.is_null() {
            return String::new();
        }
        format!(
            r#"<tr><td class="muted">{title}</td><td><a href="{}"><b>{} on {}</b></a></td><td class="n up">{}</td><td class="n">{}</td><td class="n hide">{}</td><td class="n hide">{}</td></tr>"#,
            pool_href(s(p, "key")), esc(&shown_dex(s(p, "dex"))), esc(s(p, "chain")), earned(&p["bestRealAprPct"]), usd_v(&p["yearlyUsdAtRealApr"]), usd_v(&p["tvlUsd"]), usd_v(&p["fees24hUsd"])
        )
    };
    let mut h = format!(
        r#"<section class="panel"><div class="ph"><h2>The answer</h2></div><div class="pad">{}</div><div class="scroll"><table><thead><tr><th></th><th>Pool</th><th class="n">Really earned</th><th class="n">A year</th><th class="n hide">Liquidity</th><th class="n hide">Fees 24h</th></tr></thead><tbody>{}{}{}</tbody></table></div></section>"#,
        esc(s(ans, "words")), pick("Best earner", &ans["best"]), pick("Biggest", &ans["biggest"]), pick("Most fees", &ans["mostFees"])
    );
    let chains: String = v["chains"].as_array().into_iter().flatten().map(|c| format!(r#"<tr><td><b>{}</b></td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n up">{}</td></tr>"#, esc(s(c, "chain")), c["pools"], usd_v(&c["tvlUsd"]), usd_v(&c["fees24hUsd"]), earned(&c["bestRealAprPct"]))).collect();
    h.push_str(&format!(r#"<section class="panel"><div class="ph"><h2>By chain</h2></div><div class="scroll"><table><thead><tr><th>Chain</th><th class="n">Pools</th><th class="n">Liquidity</th><th class="n">Fees 24h</th><th class="n">Best earned</th></tr></thead><tbody>{chains}</tbody></table></div></section>"#));
    let rows: String = v["pools"].as_array().into_iter().flatten().map(|p| {
        format!(
            r#"<tr><td><div class="pc">{}<div><a href="{}"><b>{}</b></a><div class="muted" style="font-size:var(--t-foot)">{} <span class="sep">·</span> {}{}</div></div></div></td><td class="n up">{}</td><td class="n">{}</td><td class="n">{}</td><td class="n hide">{}</td><td class="n">{}</td></tr>"#,
            pair_logos(p), pool_href(s(p, "key")), esc(s(p, "pair")), esc(s(p, "chain")), esc(&shown_dex(s(p, "dex"))), p["feePct"].as_f64().map(|f| format!(" · {}%", pct_plain(f))).unwrap_or_default(),
            cell(p), usd_v(&p["tvlUsd"]), usd_v(&p["fees24hUsd"]), usd_v(&p["yearlyUsdAtRealApr"]), esc(s(p, "risk"))
        )
    }).collect();
    h.push_str(&format!(r#"<section class="panel"><div class="ph"><h2>All {} pools</h2></div><div class="scroll"><table><thead><tr><th>Pool</th><th class="n">Really earned</th><th class="n">Liquidity</th><th class="n">Fees 24h</th><th class="n hide">A year</th><th class="n">Risk</th></tr></thead><tbody>{rows}</tbody></table></div></section>"#, v["matches"]));
    let like: String = v["similar"].as_array().into_iter().flatten().map(|p| pick(&esc(s(p, "pair")), p)).collect();
    if !like.is_empty() {
        h.push_str(&format!(r#"<section class="panel"><div class="ph"><h2>Similar pairs</h2></div><div class="scroll"><table><thead><tr><th>Pair</th><th>Pool</th><th class="n">Really earned</th><th class="n">A year</th><th class="n hide">Liquidity</th><th class="n hide">Fees 24h</th></tr></thead><tbody>{like}</tbody></table></div></section>"#));
    }
    h.push_str(r#"<p class="muted" style="font-size:var(--t-foot)">"Really earned" is a ±5% range (±1% for two dollars) opened once and never moved, over up to 30 days, as a yearly rate. "Pool average" is the last day's fees over all the money in the pool. "A short burst": most of it came in a rush that is over. "A year" is that rate on your amount. Gas and bridges are not counted; on Ethereum they can cost more than a small amount earns. The past does not promise the future. Not financial advice.</p>"#);
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shows_the_answer_first() {
        let p = json!({ "key": "base:0xab", "pair": "WETH-USDC", "chain": "Base", "dex": "Uniswap V3", "bestRealAprPct": 40.68, "yearlyUsdAtRealApr": 406.8, "tvlUsd": 7e7, "fees24hUsd": 1.5e5, "risk": "A" });
        let mut q = p.clone();
        q["bestRealAprPct"] = Value::Null;
        let h = render(&json!({ "matches": 2, "answer": { "words": "Take <this>", "best": p, "biggest": null, "mostFees": p }, "chains": [{ "chain": "Base", "pools": 2, "tvlUsd": 7e7, "fees24hUsd": 1e5, "bestRealAprPct": 40.68 }], "pools": [p, q], "similar": [] }));
        for want in ["Take &lt;this&gt;", "Best earner", "Uniswap V3 on Base", "All 2 pools", "not measured", "40.7%"] {
            assert!(h.contains(want), "missing {want}");
        }
        assert!(!h.contains("Biggest<") && !h.contains("Similar pairs"));
    }
}
