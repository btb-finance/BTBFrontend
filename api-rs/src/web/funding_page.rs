//! `/funding` page on the Rust site: funding rate arbitrage and normalized funding rates across venues.
//! Draws purely from `funding_rates` and `funding_arb` tools with explicit risk disclosures.

use super::*;

pub async fn page(State(app): State<App>, Query(qm): Q) -> Response {
    let mode = q(&qm, "mode");
    let sym = q(&qm, "symbol");
    let mut arb_args = Map::new();
    if !mode.is_empty() {
        arb_args.insert("mode".into(), json!(mode));
    }
    arb_args.insert("limit".into(), json!(40));
    let mut rate_args = Map::new();
    rate_args.insert("view".into(), json!("list"));
    if !sym.is_empty() {
        rate_args.insert("symbol".into(), json!(sym));
    }
    rate_args.insert("limit".into(), json!(50));

    let arb = api_uncounted(&app, "funding_arb", arb_args).await.unwrap_or_else(|_| json!({}));
    let rates = api_uncounted(&app, "funding_rates", rate_args).await.unwrap_or_else(|_| json!({}));

    let coverage = s(&arb, "coverage");
    let opps = arb["opportunities"].as_array().cloned().unwrap_or_default();
    let rate_rows = rates["rates"].as_array().cloned().unwrap_or_default();
    let risks = arb["risks"].as_array().cloned().unwrap_or_default();

    let (title_s, desc_s) = if let Some(top) = opps.first() {
        let sym = s(top, "symbol");
        let apr = top["aprPct"].as_f64().unwrap_or(0.0);
        let lv = s(top, "longVenue");
        let sv = s(top, "shortVenue");
        (
            format!("Live Crypto Funding Rate Arbitrage Today (Up to {apr:.1}% APR)"),
            format!("Top live perp funding arbitrage today: Long {sym} on {lv} and Short on {sv} for {apr:.1}% APR. Normalized 8h funding rates across {} live CEX and DEX perp venues on BTB.", arb["reporting"].as_u64().unwrap_or(0)),
        )
    } else {
        (
            "Live Crypto Funding Rate Arbitrage & Perp Funding Rates".to_string(),
            "Compare live normalized 8h perpetual funding rates and delta-neutral arbitrage spreads across 15 CEX and DEX venues on BTB.".to_string(),
        )
    };
    let mut pg = Page::new(&title_s, "funding", None);
    pg.desc = Some(&desc_s);
    pg.tools.push("funding_arb");
    pg.tools.push("funding_rates");

    let mut body = String::from(
        r#"<style>
.fgrid{display:grid;grid-template-columns:repeat(auto-fit,minmax(220px,1fr));gap:12px;margin:14px 0}
.fcard{background:var(--well);border:1px solid var(--line);border-radius:14px;padding:5px}
.fcard>div{background:var(--card);border:1px solid var(--line);border-radius:10px;padding:14px 16px}
.fcard .k{font-size:12px;color:var(--mute);text-transform:uppercase;letter-spacing:.04em}
.fcard .v{font-size:26px;font-weight:700;font-family:"JetBrains Mono",ui-monospace,monospace;margin-top:4px;font-variant-numeric:tabular-nums}
.ftray{background:var(--well);border:1px solid var(--line);border-radius:16px;padding:6px;margin:16px 0}
.ftbl{width:100%;border-collapse:collapse;background:var(--card);border:1px solid var(--line);border-radius:12px;overflow:hidden;font-size:13.5px}
.ftbl th,.ftbl td{padding:10px 14px;border-bottom:1px dashed var(--line);text-align:left}
.ftbl th{color:var(--mute);font-weight:500;font-size:12px;border-bottom:1px solid var(--line);background:transparent}
.ftbl tr:last-child td{border-bottom:0}
.ftbl td.num,.ftbl th.num{text-align:right;font-family:"JetBrains Mono",ui-monospace,monospace;font-variant-numeric:tabular-nums}
.riskbox{background:var(--card);border:1px solid var(--line);border-left:3px solid var(--amber);border-radius:12px;padding:14px 16px;margin:16px 0}
.riskbox ul{margin:8px 0 0;padding-left:18px;color:var(--soft);font-size:13.5px}
</style>"#,
    );

    body.push_str(&format!(
        r#"<section class="bar"><div><h1>Funding rate arbitrage</h1><p class="muted">Normalized to 8h rate and simple APR (no compounding). {}</p></div><div><a class="btn" href="/funding">All</a> <a class="btn" href="/funding?mode=perp_vs_perp">Perp vs Perp</a> <a class="btn" href="/funding?mode=spot_vs_perp">Spot vs Perp</a></div></section>"#,
        esc(if coverage.is_empty() { "Collector warming up" } else { coverage })
    ));

    body.push_str(&format!(
        r#"<div class="fgrid"><div class="fcard"><div><div class="k">Venues reporting</div><div class="v">{} of {}</div></div></div><div class="fcard"><div><div class="k">Opportunities</div><div class="v">{}</div></div></div><div class="fcard"><div><div class="k">Markets tracked</div><div class="v">{}</div></div></div></div>"#,
        arb["reporting"].as_u64().unwrap_or(0),
        arb["tracked"].as_u64().unwrap_or(15),
        arb["matched"].as_u64().unwrap_or(0),
        rates["matched"].as_u64().unwrap_or(0),
    ));

    body.push_str(r#"<h2>Top funding arbitrage opportunities</h2>"#);
    if opps.is_empty() {
        body.push_str(r#"<div class="pad muted">No funding arbitrage opportunities above the threshold yet. The collector refreshes every 5 minutes.</div>"#);
    } else {
        body.push_str(r#"<table class="ftbl"><thead><tr><th>Symbol</th><th>Strategy</th><th>Long leg</th><th>Short leg</th><th class="num">Spread APR</th><th class="num">Gap / Basis</th><th class="num">Fees</th><th class="num">Break even</th></tr></thead><tbody>"#);
        for o in &opps {
            let kind = s(o, "kind");
            let long_leg = if kind == "spot_vs_perp" {
                "On-chain spot".to_string()
            } else {
                format!(r#"<a href="{}" target="_blank" rel="noopener">{}</a> ({:+.1}%)"#, esc(s(o, "longTradeUrl")), esc(s(o, "longVenue")), o["longAprPct"].as_f64().unwrap_or(0.0))
            };
            let short_leg = format!(r#"<a href="{}" target="_blank" rel="noopener">{}</a> ({:+.1}%)"#, esc(s(o, "shortTradeUrl")), esc(s(o, "shortVenue")), o["shortAprPct"].as_f64().unwrap_or(0.0));
            let gap = o["priceGapPct"].as_f64().or_else(|| o["basisPct"].as_f64()).map(|g| format!("{g:+.2}%")).unwrap_or_else(|| "n/a".into());
            body.push_str(&format!(
                r#"<tr><td><b>{}</b></td><td>{}</td><td>{long_leg}</td><td>{short_leg}</td><td class="num">{:.2}%</td><td class="num">{gap}</td><td class="num">{:.2}%</td><td class="num">{:.1}d</td></tr>"#,
                esc(s(o, "symbol")),
                esc(if kind == "spot_vs_perp" { "Spot vs Perp" } else { "Perp vs Perp" }),
                o["spreadAprPct"].as_f64().unwrap_or(0.0),
                o["estRoundTripFeesPct"].as_f64().unwrap_or(0.0),
                o["breakEvenDays"].as_f64().unwrap_or(0.0),
            ));
        }
        body.push_str("</tbody></table>");
    }

    body.push_str(r#"<h2 style="margin-top:24px">Normalized funding rates</h2>"#);
    if rate_rows.is_empty() {
        body.push_str(r#"<div class="pad muted">Waiting for first venue funding snapshot.</div>"#);
    } else {
        body.push_str(r#"<table class="ftbl"><thead><tr><th>Symbol</th><th>Venue</th><th>Interval</th><th class="num">8h rate</th><th class="num">Simple APR</th><th class="num">24h earned</th><th class="num">7d earned</th><th class="num">Open interest</th></tr></thead><tbody>"#);
        for r in &rate_rows {
            let oi = r["openInterestUsd"].as_f64().map(usd).unwrap_or_else(|| "n/a".into());
            body.push_str(&format!(
                r#"<tr><td><b>{}</b></td><td><a href="{}" target="_blank" rel="noopener">{}</a></td><td>{}h</td><td class="num">{:+.4}%</td><td class="num">{:+.2}%</td><td class="num">{:+.3}%</td><td class="num">{:+.3}%</td><td class="num">{oi}</td></tr>"#,
                esc(s(r, "symbol")),
                esc(s(r, "tradeUrl")),
                esc(s(r, "venue")),
                r["intervalHours"].as_f64().unwrap_or(8.0) as u64,
                r["rate8hPct"].as_f64().unwrap_or(0.0),
                r["aprPct"].as_f64().unwrap_or(0.0),
                r["earned24hPct"].as_f64().unwrap_or(0.0),
                r["earned7dPct"].as_f64().unwrap_or(0.0),
            ));
        }
        body.push_str("</tbody></table>");
    }

    if !risks.is_empty() {
        let items: String = risks.iter().filter_map(|r| r.as_str()).map(|r| format!("<li>{}</li>", esc(r))).collect();
        body.push_str(&format!(r#"<div class="riskbox"><b>Key risks</b><ul>{items}</ul></div>"#));
    }

    ok(pg.render(&body), "public, max-age=30")
}
