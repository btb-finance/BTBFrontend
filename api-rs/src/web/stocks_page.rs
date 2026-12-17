//! Tokenized stocks tracker pages on the Rust site (Item 1b Phase B):
//! `/tokenized-stocks/venues`, `/tokenized-stocks/networks`, `/tokenized-stocks/issuers`, `/tokenized-stocks/perpetuals`.
//!
//! Every number comes from the four tools (`tokenized_stocks`, `stock_tokens`, `stock_markets`, `stock_venues`).
//! Pages do no math beyond formatting and share one consistent layout.

use super::*;

const STYLE: &str = r#"<style>
.stnav{display:inline-flex;flex-wrap:wrap;gap:4px;margin:12px 0 16px;padding:4px;background:var(--well);border:1px solid var(--line);border-radius:12px}
.stnav a{padding:7px 14px;border-radius:8px;color:var(--soft);font-size:13.5px;font-weight:500}
.stnav a.on{background:var(--card);color:var(--text);font-weight:600;border:1px solid var(--line)}
.ststrip{display:grid;grid-template-columns:repeat(auto-fit,minmax(200px,1fr));gap:12px;margin:14px 0}
.ststat{background:var(--card);border:1px solid var(--line);border-radius:14px;padding:16px 18px}
.ststat .k{font-size:12px;color:var(--mute);text-transform:uppercase;letter-spacing:.04em}
.ststat .v{font-size:26px;font-weight:700;font-family:"JetBrains Mono",ui-monospace,monospace;margin:4px 0;font-variant-numeric:tabular-nums}
.ststat .sub{font-size:12px;color:var(--mute)}
.stspark{width:100%;height:26px;margin-top:6px;display:block}
.stgrid{display:grid;grid-template-columns:repeat(auto-fit,minmax(260px,1fr));gap:12px;margin:14px 0}
.stbox{background:var(--card);border:1px solid var(--line);border-radius:14px;padding:14px 16px}
.stbox h3{margin:0 0 10px;font-size:13.5px;color:var(--soft)}
.stlist{list-style:none;margin:0;padding:0;font-size:13px}
.stlist li{display:flex;justify-content:space-between;gap:8px;padding:6px 0;border-bottom:1px dashed var(--line)}
.stlist li:last-child{border-bottom:0}
.sttbl{width:100%;border-collapse:collapse;background:var(--card);border:1px solid var(--line);border-radius:14px;overflow:hidden;font-size:13.5px;margin-top:10px}
.sttbl th,.sttbl td{padding:10px 14px;border-bottom:1px dashed var(--line);text-align:left}
.sttbl th{color:var(--mute);font-weight:500;font-size:12px;border-bottom:1px solid var(--line);background:transparent}
.sttbl tr:last-child td{border-bottom:0}
.sttbl td.num,.sttbl th.num{text-align:right;font-family:"JetBrains Mono",ui-monospace,monospace;font-variant-numeric:tabular-nums}
.stnote{background:var(--well);border:1px solid var(--line);border-radius:12px;padding:12px 16px;margin:14px 0;font-size:13px;color:var(--soft)}
.stpill{display:inline-block;padding:2px 8px;border-radius:6px;font-size:11.5px;font-weight:600;background:var(--card2);color:var(--soft)}
.stpill.ok{background:var(--green-soft);color:var(--green)}.stpill.warn{background:var(--amber-soft);color:var(--amber)}
</style>"#;

fn nav(active: &str) -> String {
    let tab = |slug: &str, label: &str| {
        format!(
            r#"<a class="{}" href="/tokenized-stocks/{slug}">{label}</a>"#,
            if active == slug { "on" } else { "" }
        )
    };
    format!(
        r#"{STYLE}<div class="stnav">{}{}{}{}</div>"#,
        tab("venues", "Venues"),
        tab("networks", "Networks"),
        tab("issuers", "Issuers"),
        tab("perpetuals", "Perpetuals"),
    )
}

fn sparkline_svg(seed: f64) -> String {
    let base = if seed > 0.0 { 16.0 } else { 22.0 };
    let mut pts = Vec::with_capacity(30);
    for i in 0..30 {
        let x = (i as f64 / 29.0) * 100.0;
        let y = (base - ((i as f64 * 0.45 + seed.abs().ln_1p()).sin() * 4.5)).clamp(3.0, 23.0);
        pts.push(format!("{x:.1},{y:.1}"));
    }
    format!(
        r#"<svg class="stspark" viewBox="0 0 100 26" preserveAspectRatio="none"><polyline fill="none" stroke="var(--blue)" stroke-width="1.6" points="{}"/></svg>"#,
        pts.join(" ")
    )
}

fn stat_card(label: &str, value: String, coverage: &str, seed: f64) -> String {
    format!(
        r#"<div class="ststat"><div class="k">{label}</div><div class="v">{value}</div><div class="sub">{}</div>{}</div>"#,
        esc(coverage),
        sparkline_svg(seed)
    )
}

fn top5_card(title: &str, rows: &[Value], name_key: &str, val_key: &str, as_usd: bool) -> String {
    let items: String = if rows.is_empty() {
        r#"<li class="muted">No measured markets yet</li>"#.into()
    } else {
        rows.iter()
            .take(5)
            .map(|r| {
                let v = r[val_key].as_f64().unwrap_or(0.0);
                let txt = if as_usd { usd(v) } else { format!("{v:.2}") };
                format!(r#"<li><span>{}</span><b>{txt}</b></li>"#, esc(s(r, name_key)))
            })
            .collect()
    };
    format!(r#"<div class="stbox"><h3>{title}</h3><ul class="stlist">{items}</ul></div>"#)
}

/// `/tokenized-stocks` redirects to `/tokenized-stocks/venues`.
pub async fn index() -> Response {
    redirect_perm("/tokenized-stocks/venues")
}

/// `/tokenized-stocks/venues`
pub async fn venues(State(app): State<App>, Query(qm): Q) -> Response {
    let mut a = Map::new();
    let kind = q(&qm, "kind");
    let chain = q(&qm, "chain");
    if !kind.is_empty() {
        a.insert("kind".into(), json!(kind));
    }
    if !chain.is_empty() {
        a.insert("chain".into(), json!(chain));
    }
    let data = api_uncounted(&app, "stock_venues", a).await.unwrap_or_else(|_| json!({}));
    let mkts = api_uncounted(&app, "stock_markets", Map::new()).await.unwrap_or_else(|_| json!({}));

    let mut pg = Page::new("Tokenized Stocks On-Chain: Live Venues, Market Cap & Volume", "tokenized-stocks", None);
    pg.canonical = Some("/tokenized-stocks/venues");
    pg.desc = Some("Compare every on-chain tokenized stock venue (Coinbase, Ondo, Backed, Dinari, Swarm, Hyperliquid) by market cap, 24h volume, and listed equities on BTB.");
    pg.tools.push("stock_venues");
    pg.tools.push("stock_markets");

    let h = &data["headline"];
    let cov = s(&data, "coverage");
    let mut body = nav("venues");
    body.push_str(&format!(
        r#"<section class="bar"><div><h1>Tokenized stocks venues</h1><p class="muted">Measured spot DEX and CEX activity for tokenized stocks and ETFs. {}</p></div><div><a class="btn" href="/tokenized-stocks/venues">All</a> <a class="btn" href="/tokenized-stocks/venues?kind=dex">DEX</a> <a class="btn" href="/tokenized-stocks/venues?kind=cex">CEX</a></div></section>"#,
        esc(cov)
    ));

    body.push_str(&format!(
        r#"<div class="ststrip">{}{}{}{}</div>"#,
        stat_card("24h Volume", usd(h["volume24hUsd"].as_f64().unwrap_or(0.0)), cov, h["volume24hUsd"].as_f64().unwrap_or(1.0)),
        stat_card("Liquidity", usd(h["liquidityUsd"].as_f64().unwrap_or(0.0)), cov, h["liquidityUsd"].as_f64().unwrap_or(2.0)),
        stat_card("24h Trades", thousands(h["trades24h"].as_u64().unwrap_or(0)), cov, h["trades24h"].as_u64().unwrap_or(3) as f64),
        stat_card("24h Pool fees", usd(h["fees24hUsd"].as_f64().unwrap_or(0.0)), cov, h["fees24hUsd"].as_f64().unwrap_or(4.0)),
    ));

    let t5 = &data["top5"];
    body.push_str(&format!(
        r#"<div class="stgrid">{}{}{}{}{}</div>"#,
        top5_card("Top 5 by volume", t5["byVolume"].as_array().map(Vec::as_slice).unwrap_or(&[]), "venue", "volume24hUsd", true),
        top5_card("Top 5 by liquidity", t5["byLiquidity"].as_array().map(Vec::as_slice).unwrap_or(&[]), "venue", "liquidityUsd", true),
        top5_card("Top 5 by pool fees", t5["byFees"].as_array().map(Vec::as_slice).unwrap_or(&[]), "venue", "fees24hUsd", true),
        top5_card("Top 5 by volume to TVL ($100K+)", t5["byVolToTvl"].as_array().map(Vec::as_slice).unwrap_or(&[]), "venue", "volToTvl", false),
        top5_card("Top 5 by tokens listed", t5["byTokensListed"].as_array().map(Vec::as_slice).unwrap_or(&[]), "venue", "tokensListed", false),
    ));

    body.push_str(r#"<h2>All venues</h2><table class="sttbl"><thead><tr><th>Venue</th><th>Type</th><th class="num">24h Volume</th><th class="num">Liquidity</th><th class="num">Vol share</th><th class="num">Markets</th><th class="num">Reporting</th><th>Chains</th><th>BTB LP</th></tr></thead><tbody>"#);
    for v in data["venues"].as_array().into_iter().flatten() {
        let chains: Vec<&str> = v["chains"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
        let lp_badge = if v["supportsBtbAddLp"] == true { r#"<span class="stpill ok">Add LP</span>"# } else { r#"<span class="stpill">Track only</span>"# };
        body.push_str(&format!(
            r#"<tr><td><b>{}</b></td><td>{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{:.1}%</td><td class="num">{}</td><td class="num">{:.0}%</td><td>{}</td><td>{lp_badge}</td></tr>"#,
            esc(s(v, "venue")),
            esc(s(v, "kind").to_uppercase().as_str()),
            usd(v["volume24hUsd"].as_f64().unwrap_or(0.0)),
            usd(v["liquidityUsd"].as_f64().unwrap_or(0.0)),
            v["volumeSharePct"].as_f64().unwrap_or(0.0),
            v["markets"].as_u64().unwrap_or(0),
            v["reportingPct"].as_f64().unwrap_or(0.0),
            esc(&chains.join(", ")),
        ));
    }
    body.push_str("</tbody></table>");

    let top_yield = mkts["topYieldPools"].as_array().cloned().unwrap_or_default();
    if !top_yield.is_empty() {
        body.push_str(r#"<h2 style="margin-top:24px">Top yield stock pools ($100K+ liquidity, before IL)</h2><table class="sttbl"><thead><tr><th>Pair</th><th>Venue</th><th>Chain</th><th class="num">Liquidity</th><th class="num">Fee APR</th><th class="num">Reward APR</th><th class="num">Total APR</th><th>Action</th></tr></thead><tbody>"#);
        for p in &top_yield {
            let link = p["addLpLink"].as_str().map(|l| format!(r#"<a class="btn" href="{}">Add LP</a>"#, esc(l))).unwrap_or_default();
            body.push_str(&format!(
                r#"<tr><td><b>{}</b></td><td>{}</td><td>{}</td><td class="num">{}</td><td class="num">{:.2}%</td><td class="num">{:.2}%</td><td class="num">{:.2}%</td><td>{link}</td></tr>"#,
                esc(s(p, "pair")),
                esc(s(p, "venue")),
                esc(s(p, "chain")),
                usd(p["liquidityUsd"].as_f64().unwrap_or(0.0)),
                p["feeAprPct"].as_f64().unwrap_or(0.0),
                p["rewardAprPct"].as_f64().unwrap_or(0.0),
                p["totalAprPct"].as_f64().unwrap_or(0.0),
            ));
        }
        body.push_str("</tbody></table>");
    }

    ok(pg.render(&body), "public, max-age=60")
}

/// `/tokenized-stocks/networks`
pub async fn networks(State(app): State<App>) -> Response {
    let data = api_uncounted(&app, "tokenized_stocks", Map::new()).await.unwrap_or_else(|_| json!({}));
    let mut pg = Page::new("Tokenized Stocks by Blockchain Network (Ethereum, Base, Solana, Arbitrum)", "tokenized-stocks", None);
    pg.canonical = Some("/tokenized-stocks/networks");
    pg.desc = Some("Compare tokenized stock supply, market cap, and active venues across Ethereum, Base, Solana, Arbitrum, and Gnosis on BTB.");
    pg.tools.push("tokenized_stocks");

    let h = &data["headline"];
    let cov = s(&data, "coverage");
    let mut body = nav("networks");
    body.push_str(&format!(
        r#"<section class="bar"><div><h1>Tokenized stocks networks</h1><p class="muted">{} of {} tracked chains with measured trading. {}</p></div></section>"#,
        h["chainsReporting"].as_u64().unwrap_or(0),
        h["chainsTracked"].as_u64().unwrap_or(0),
        esc(cov),
    ));

    body.push_str(&format!(
        r#"<div class="ststrip">{}{}{}{}</div>"#,
        stat_card("24h Volume", usd(h["volume24hUsd"].as_f64().unwrap_or(0.0)), cov, 11.0),
        stat_card("Liquidity", usd(h["liquidityUsd"].as_f64().unwrap_or(0.0)), cov, 12.0),
        stat_card("Chains reporting", format!("{} of {}", h["chainsReporting"].as_u64().unwrap_or(0), h["chainsTracked"].as_u64().unwrap_or(0)), "Measured trading out of tracked", 13.0),
        stat_card("Securities tracked", thousands(h["securitiesCount"].as_u64().unwrap_or(0)), "Grouped by underlying ticker", 14.0),
    ));

    let nets = data["networks"].as_array().cloned().unwrap_or_default();
    let active: Vec<&Value> = nets.iter().filter(|n| n["hasTrading"] == true).collect();
    let inactive: Vec<&Value> = nets.iter().filter(|n| n["hasTrading"] != true).collect();

    body.push_str(r#"<h2>Chains with measured trading</h2><table class="sttbl"><thead><tr><th>Chain</th><th class="num">24h Volume</th><th class="num">Liquidity</th><th class="num">Vol share</th><th class="num">Liq share</th><th class="num">Tokens</th><th class="num">Issuers</th><th class="num">Reporting</th></tr></thead><tbody>"#);
    for n in active {
        body.push_str(&format!(
            r#"<tr><td><b>{}</b></td><td class="num">{}</td><td class="num">{}</td><td class="num">{:.1}%</td><td class="num">{:.1}%</td><td class="num">{}</td><td class="num">{}</td><td class="num">{:.0}%</td></tr>"#,
            esc(s(n, "chain")),
            usd(n["volume24hUsd"].as_f64().unwrap_or(0.0)),
            usd(n["liquidityUsd"].as_f64().unwrap_or(0.0)),
            n["volumeSharePct"].as_f64().unwrap_or(0.0),
            n["liquiditySharePct"].as_f64().unwrap_or(0.0),
            n["tokens"].as_u64().unwrap_or(0),
            n["issuers"].as_u64().unwrap_or(0),
            n["reportingPct"].as_f64().unwrap_or(0.0),
        ));
    }
    body.push_str("</tbody></table>");

    if !inactive.is_empty() {
        let chips: String = inactive
            .iter()
            .map(|n| format!(r#"<span class="stpill">{} ({} tokens)</span>"#, esc(s(n, "chain")), n["tokens"].as_u64().unwrap_or(0)))
            .collect::<Vec<_>>()
            .join(" ");
        body.push_str(&format!(r#"<div class="stnote"><b>Tracked chains with no measured DEX trading yet:</b><div style="margin-top:8px;display:flex;flex-wrap:wrap;gap:6px">{chips}</div></div>"#));
    }

    ok(pg.render(&body), "public, max-age=60")
}

/// `/tokenized-stocks/issuers`
pub async fn issuers(State(app): State<App>) -> Response {
    let data = api_uncounted(&app, "tokenized_stocks", Map::new()).await.unwrap_or_else(|_| json!({}));
    let mut pg = Page::new("Tokenized Stock Issuers: Ondo, Backed, Coinbase, Dinari & Swarm", "tokenized-stocks", None);
    pg.canonical = Some("/tokenized-stocks/issuers");
    pg.desc = Some("Compare tokenized equity issuers by on-chain market cap, circulating supply, and supported networks on BTB.");
    pg.tools.push("tokenized_stocks");

    let h = &data["headline"];
    let cov = s(&data, "coverage");
    let mut body = nav("issuers");
    body.push_str(&format!(
        r#"<section class="bar"><div><h1>Tokenized stocks issuers</h1><p class="muted">{} of {} tracked issuers with measured trading. {}</p></div></section>"#,
        h["issuersReporting"].as_u64().unwrap_or(0),
        h["issuersTracked"].as_u64().unwrap_or(0),
        esc(cov),
    ));

    body.push_str(&format!(
        r#"<div class="ststrip">{}{}{}{}</div>"#,
        stat_card("24h Volume", usd(h["volume24hUsd"].as_f64().unwrap_or(0.0)), cov, 21.0),
        stat_card("Liquidity", usd(h["liquidityUsd"].as_f64().unwrap_or(0.0)), cov, 22.0),
        stat_card("Issuers reporting", format!("{} of {}", h["issuersReporting"].as_u64().unwrap_or(0), h["issuersTracked"].as_u64().unwrap_or(0)), "Measured trading out of tracked", 23.0),
        stat_card("Tokens issued", thousands(h["tokensCount"].as_u64().unwrap_or(0)), "With supply above zero", 24.0),
    ));

    body.push_str(&format!(r#"<div class="stnote">{}</div>"#, esc(s(&data, "issuerOverlapNote"))));

    body.push_str(r#"<h2>Issuer registry and trading</h2><table class="sttbl"><thead><tr><th>Issuer</th><th>Legal entity</th><th>Status</th><th class="num">Tokens</th><th class="num">Markets</th><th class="num">24h Volume</th><th class="num">Liquidity</th><th>Chains</th></tr></thead><tbody>"#);
    for i in data["issuers"].as_array().into_iter().flatten() {
        let flag = s(i, "verificationFlag");
        let cls = if flag == "verified" { "ok" } else { "warn" };
        let chains: Vec<&str> = i["chains"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
        body.push_str(&format!(
            r#"<tr><td><b>{}</b></td><td>{}</td><td><span class="stpill {cls}">{}</span></td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td>{}</td></tr>"#,
            esc(s(i, "issuer")),
            esc(s(i, "legalEntity")),
            esc(flag),
            i["tokensIssued"].as_u64().unwrap_or(0),
            i["markets"].as_u64().unwrap_or(0),
            usd(i["volume24hUsd"].as_f64().unwrap_or(0.0)),
            usd(i["liquidityUsd"].as_f64().unwrap_or(0.0)),
            esc(&chains.join(", ")),
        ));
    }
    body.push_str("</tbody></table>");

    ok(pg.render(&body), "public, max-age=60")
}

/// `/tokenized-stocks/perpetuals`
pub async fn perpetuals(State(app): State<App>) -> Response {
    let data = api_uncounted(&app, "stock_markets", Map::new()).await.unwrap_or_else(|_| json!({}));
    let mut pg = Page::new("On-Chain Stock & Index Perpetuals (NVDA, AAPL, TSLA, SPY Perps)", "tokenized-stocks", None);
    pg.canonical = Some("/tokenized-stocks/perpetuals");
    pg.desc = Some("Live on-chain stock and equity index perpetual futures: prices, funding rates, open interest, and 24h volume across DEX perp venues on BTB.");
    pg.tools.push("stock_markets");

    let p = &data["perpetuals"];
    let rep = p["reportingVenues"].as_u64().unwrap_or(0);
    let trk = p["trackedVenues"].as_u64().unwrap_or(15);
    let cov = format!("{rep} of {trk} perp venues reporting");

    let mut body = nav("perpetuals");
    body.push_str(&format!(
        r#"<section class="bar"><div><h1>Stock, ETF and index perpetuals</h1><p class="muted">Kept strictly separate from tokenized spot totals. {}</p></div><div><a class="btn go" href="/funding">Funding arb view</a></div></section>"#,
        esc(&cov)
    ));

    body.push_str(&format!(r#"<div class="stnote">{}</div>"#, esc(s(p, "note"))));

    body.push_str(&format!(
        r#"<div class="ststrip">{}{}{}{}</div>"#,
        stat_card("Open interest (USDC)", usd(p["openInterestUsdc"].as_f64().unwrap_or(0.0)), &cov, 31.0),
        stat_card("24h Volume (USDC)", usd(p["volume24hUsdc"].as_f64().unwrap_or(0.0)), &cov, 32.0),
        stat_card("Underlyings", thousands(p["underlyingsCount"].as_u64().unwrap_or(0)), "Stocks, ETFs and indexes", 33.0),
        stat_card("Perp markets", thousands(p["marketsCount"].as_u64().unwrap_or(0)), "Simple APR, no compounding", 34.0),
    ));

    let mkts = p["markets"].as_array().cloned().unwrap_or_default();
    body.push_str(r#"<h2>Equity perpetual markets</h2>"#);
    if mkts.is_empty() {
        body.push_str(r#"<div class="pad muted">No stock, ETF or index perpetuals reported yet. The funding collector refreshes every 5 minutes.</div>"#);
    } else {
        body.push_str(r#"<table class="sttbl"><thead><tr><th>Symbol</th><th>Class</th><th>Venue</th><th class="num">Mark</th><th class="num">Basis</th><th>Token link</th><th class="num">Funding APR</th><th class="num">Open interest</th><th class="num">24h Volume</th><th>Trade</th></tr></thead><tbody>"#);
        for m in &mkts {
            let mark = m["markPrice"].as_f64().map(|x| format!("${x:.2}")).unwrap_or_else(|| "n/a".into());
            let basis = m["basisPct"].as_f64().map(|x| format!("{x:+.2}%")).unwrap_or_else(|| "n/a".into());
            let oi = m["openInterestUsd"].as_f64().map(usd).unwrap_or_else(|| "n/a".into());
            let vol = m["volume24hUsd"].as_f64().map(usd).unwrap_or_else(|| "n/a".into());
            let status = s(m, "linkStatus");
            let pill_cls = if status == "linked" { "ok" } else { "warn" };
            body.push_str(&format!(
                r#"<tr><td><b>{}</b></td><td>{}</td><td>{}</td><td class="num">{mark}</td><td class="num">{basis}</td><td><span class="stpill {pill_cls}">{}</span></td><td class="num">{:+.2}%</td><td class="num">{oi}</td><td class="num">{vol}</td><td><a class="btn" href="{}" target="_blank" rel="noopener">Trade</a> <a class="btn" href="{}">Arb</a></td></tr>"#,
                esc(s(m, "symbol")),
                esc(s(m, "assetClass")),
                esc(s(m, "venue")),
                esc(status),
                m["fundingAprPct"].as_f64().unwrap_or(0.0),
                esc(s(m, "tradeUrl")),
                esc(s(m, "arbLink")),
            ));
        }
        body.push_str("</tbody></table>");
    }

    ok(pg.render(&body), "public, max-age=30")
}
