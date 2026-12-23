//! `/scanners` page: live DeFi opportunity & risk scanners (depeg watch, cross-chain price gaps,
//! lending market stress / upcoming liquidations, and new pool listings) with plain-English notes.

use super::*;

const STYLE: &str = r#"<style>
.shead{display:flex;align-items:flex-end;justify-content:space-between;gap:14px;flex-wrap:wrap;margin:4px 0 14px}
.shead h1{margin:0;font-size:var(--t-title);font-family:"Inter Tight",Inter,sans-serif;letter-spacing:var(--tight)}
.shead .sub{margin:4px 0 0;font-size:var(--t-sub);color:var(--mute)}
.sseg{display:inline-flex;gap:3px;padding:3px;background:var(--well);border:1px solid var(--line);border-radius:10px;flex-wrap:wrap}
.sseg a{height:30px;padding:0 11px;border-radius:7px;display:inline-flex;align-items:center;font-size:var(--t-foot);font-weight:600;color:var(--soft);white-space:nowrap}
.sseg a:hover{background:var(--card);color:var(--text)}
.stray{background:var(--well);border:1px solid var(--line);border-radius:16px;padding:6px;margin:0 0 16px;scroll-margin-top:70px}
.skpi{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));background:var(--card);border:1px solid var(--line);border-radius:11px;overflow:hidden}
.skpi>div{padding:14px 16px;border-right:1px dashed var(--line)}
.skpi>div:last-child{border-right:0}
.skpi .k{font-size:var(--t-cap);color:var(--mute);font-weight:400}
.skpi .v{font-size:var(--t-title2);font-weight:600;font-family:var(--font);margin-top:4px;font-variant-numeric:tabular-nums}
.scard{background:var(--card);border:1px solid var(--line);border-radius:11px;overflow:hidden}
.sbar{padding:12px 16px;border-bottom:1px solid var(--line);display:flex;align-items:flex-start;justify-content:space-between;gap:12px;flex-wrap:wrap}
.sbar h2{margin:0;font-size:var(--t-head);font-weight:600}
.sbar .sexp{margin:3px 0 0;font-size:var(--t-foot);color:var(--mute);max-width:74ch;line-height:1.45}
.sscroll{overflow-x:auto;-webkit-overflow-scrolling:touch}
.stbl{width:100%;border-collapse:collapse;font-size:var(--t-sub);min-width:640px}
.stbl th,.stbl td{padding:10px 14px;border-bottom:1px dashed var(--line);text-align:left;vertical-align:middle}
.stbl th{color:var(--mute);font-weight:400;font-size:var(--t-cap);border-bottom:1px solid var(--line);white-space:nowrap}
.stbl tr:last-child td{border-bottom:0}
.stbl tbody tr:hover{background:var(--well)}
.stbl td.num,.stbl th.num{text-align:right;font-family:var(--font);font-variant-numeric:tabular-nums;font-variant-numeric:tabular-nums;white-space:nowrap}
.spill{display:inline-flex;align-items:center;padding:2px 7px;border-radius:6px;font-size:var(--t-cap);font-weight:600;background:var(--well);color:var(--soft);border:1px solid var(--line);white-space:nowrap}
.spill.up{background:var(--green-soft);color:var(--green);border-color:transparent}
.spill.warn{background:color-mix(in srgb,var(--amber) 12%,transparent);color:var(--amber);border-color:color-mix(in srgb,var(--amber) 25%,transparent)}
.spill.bad{background:rgba(239,68,68,.12);color:var(--red);border-color:rgba(239,68,68,.25)}
.smob{display:none}
@media (max-width:760px){
  .skpi{grid-template-columns:repeat(2,minmax(0,1fr))}
  .skpi>div:nth-child(2){border-right:0}
  .skpi>div:nth-child(1),.skpi>div:nth-child(2){border-bottom:1px dashed var(--line)}
  .sscroll{display:none}
  .smob{display:block}
  .smcard{padding:12px 14px;border-bottom:1px dashed var(--line);display:grid;grid-template-columns:minmax(0,1fr) auto;gap:6px 10px;align-items:start}
  .smcard:last-child{border-bottom:0}
  .smmeta{grid-column:1/-1;display:flex;justify-content:space-between;gap:8px;flex-wrap:wrap;font-size:var(--t-cap);color:var(--mute);font-family:var(--font);font-variant-numeric:tabular-nums}
}
</style>"#;

pub async fn page(State(app): State<App>) -> Response {
    static CACHE: std::sync::LazyLock<std::sync::RwLock<Option<(std::time::Instant, String)>>> =
        std::sync::LazyLock::new(|| std::sync::RwLock::new(None));
    if let Some(hit) = CACHE.read().ok().and_then(|g| g.as_ref().filter(|(t, _)| t.elapsed().as_secs() < 30).map(|(_, s)| s.clone())) {
        return ok(hit, "public, max-age=30");
    }

    let (depeg, gaps, liqs, listings) = futures::join!(
        api_uncounted(&app, "depeg_watch", args(&[("limit", json!(20))])),
        api_uncounted(&app, "price_gap_scan", args(&[("limit", json!(20))])),
        api_uncounted(&app, "liquidations_upcoming", args(&[("limit", json!(20))])),
        api_uncounted(&app, "new_listings", args(&[("limit", json!(20))])),
    );
    let depeg = depeg.unwrap_or_else(|_| json!({}));
    let gaps = gaps.unwrap_or_else(|_| json!({}));
    let liqs = liqs.unwrap_or_else(|_| json!({}));
    let listings = listings.unwrap_or_else(|_| json!({}));

    let alerts = depeg["alerts"].as_array().cloned().unwrap_or_default();
    let gap_rows = gaps["opportunities"].as_array().cloned().unwrap_or_default();
    let liq_rows = liqs["opportunities"].as_array().cloned().unwrap_or_default();
    let list_rows = listings["listings"].as_array().cloned().unwrap_or_default();

    let mut body = String::from(STYLE);
    body.push_str(
        r##"<div class="shead"><div><h1>Live DeFi scanners</h1><p class="sub">Real-time opportunity and risk monitors across 50+ chains: depeg watch, cross-chain price gaps, lending stress, and new pool listings.</p></div><nav class="sseg" aria-label="Scanner sections"><a href="#depeg">Depeg watch</a><a href="#gaps">Price gaps</a><a href="#liquidations">Liquidations</a><a href="#listings">New listings</a></nav></div>"##,
    );

    body.push_str(&format!(
        r#"<div class="stray"><div class="skpi"><div><div class="k">Depeg alerts</div><div class="v">{}</div></div><div><div class="k">Price gaps</div><div class="v">{}</div></div><div><div class="k">Lending stress</div><div class="v">{}</div></div><div><div class="k">New listings</div><div class="v">{}</div></div></div></div>"#,
        alerts.len(),
        gap_rows.len(),
        liq_rows.len(),
        list_rows.len(),
    ));

    // 1. Depeg watch
    body.push_str(&format!(
        r#"<section class="stray" id="depeg"><div class="scard"><div class="sbar"><div><h2>Stablecoin &amp; LST depeg watch</h2><p class="sexp">Tracks pegged stablecoins and liquid staking tokens trading away from their target peg or exchange rate. {}</p></div><a class="btn" href="/try?tool=depeg_watch">API JSON</a></div>"#,
        esc(s(&depeg, "coverage"))
    ));
    if alerts.is_empty() {
        // No price read yet is not the same as "all is well".
        let none = s(&depeg, "coverage").is_empty() || s(&depeg, "coverage").starts_with("0 of ");
        body.push_str(if none { r#"<div class="pad muted">Prices are still loading. Check again in a minute.</div>"# } else { r#"<div class="pad muted">All tracked stablecoins and LSTs are currently trading within normal peg bounds.</div>"# });
    } else {
        let mut desk = String::from(r#"<div class="sscroll"><table class="stbl"><thead><tr><th>Asset</th><th>Category</th><th>Chain</th><th class="num">Price</th><th class="num">Deviation</th><th>Direction</th><th></th></tr></thead><tbody>"#);
        let mut mob = String::from(r#"<div class="smob" data-fold>"#);
        for a in &alerts {
            let sym = s(a, "symbol");
            let cat = s(a, "category");
            let ch = s(a, "chain");
            let addr = s(a, "address");
            let px = a["priceUsd"].as_f64().unwrap_or(0.0);
            let dev = a["deviationPct"].as_f64().unwrap_or(0.0);
            let dir = s(a, "direction");
            let pcls = if dev.abs() >= 2.0 { "spill bad" } else { "spill warn" };
            let scan_href = format!("/scan?token={}&chain={}", urlenc(addr), urlenc(&ch.to_lowercase()));
            desk.push_str(&format!(
                r#"<tr><td><b>{}</b></td><td><span class="spill">{}</span></td><td>{}</td><td class="num">${px:.4}</td><td class="num"><span class="{pcls}">{dev:+.2}%</span></td><td>{}</td><td class="num"><a class="btn" href="{scan_href}">Scan</a></td></tr>"#,
                esc(sym), esc(cat), esc(ch), esc(dir)
            ));
            mob.push_str(&format!(
                r#"<div class="smcard"><div><b>{}</b> <span class="spill">{}</span> <span class="muted">{}</span></div><span class="{pcls}">{dev:+.2}%</span><div class="smmeta"><span>${px:.4} · {}</span><a href="{scan_href}">Scan &rarr;</a></div></div>"#,
                esc(sym), esc(cat), esc(ch), esc(dir)
            ));
        }
        desk.push_str("</tbody></table></div>");
        mob.push_str("</div>");
        body.push_str(&desk);
        body.push_str(&mob);
    }
    body.push_str("</div></section>");

    // 2. Price gaps
    body.push_str(r#"<section class="stray" id="gaps"><div class="scard"><div class="sbar"><div><h2>Cross-chain &amp; DEX price gaps</h2><p class="sexp">Finds the same token trading at different prices across DEX pools or chains. Always check bridge time, pool TVL, and token safety before trading.</p></div><a class="btn" href="/try?tool=price_gap_scan">API JSON</a></div>"#);
    if gap_rows.is_empty() {
        body.push_str(r#"<div class="pad muted">No significant cross-venue price gaps detected right now.</div>"#);
    } else {
        let mut desk = String::from(r#"<div class="sscroll"><table class="stbl"><thead><tr><th>Token</th><th>Buy chain</th><th>Sell chain</th><th class="num">Gap</th><th class="num">Buy pool TVL</th><th></th></tr></thead><tbody>"#);
        let mut mob = String::from(r#"<div class="smob" data-fold>"#);
        for g in &gap_rows {
            let sym = s(g, "symbol");
            let gap = g["gapPct"].as_f64().unwrap_or(0.0);
            let bch = s(&g["buy"], "chain");
            let sch = s(&g["sell"], "chain");
            let btvl = g["buy"]["poolTvlUsd"].as_f64().map(usd).unwrap_or_else(|| "n/a".into());
            let baddr = s(&g["buy"], "address");
            let scan_href = format!("/scan?token={}&chain={}", urlenc(baddr), urlenc(&bch.to_lowercase()));
            desk.push_str(&format!(
                r#"<tr><td><b>{}</b></td><td>{}</td><td>{}</td><td class="num"><span class="spill up">{gap:.2}%</span></td><td class="num">{btvl}</td><td class="num"><a class="btn" href="{scan_href}">Inspect</a></td></tr>"#,
                esc(sym), esc(bch), esc(sch)
            ));
            mob.push_str(&format!(
                r#"<div class="smcard"><div><b>{}</b><div class="muted" style="font-size:var(--t-foot)">{} &rarr; {}</div></div><span class="spill up">{gap:.2}%</span><div class="smmeta"><span>Buy TVL {btvl}</span><a href="{scan_href}">Inspect &rarr;</a></div></div>"#,
                esc(sym), esc(bch), esc(sch)
            ));
        }
        desk.push_str("</tbody></table></div>");
        mob.push_str("</div>");
        body.push_str(&desk);
        body.push_str(&mob);
    }
    body.push_str("</div></section>");

    // 3. Lending stress & liquidations
    body.push_str(r#"<section class="stray" id="liquidations"><div class="scard"><div class="sbar"><div><h2>Lending stress &amp; liquidation watch</h2><p class="sexp">Highlights lending markets experiencing elevated utilization and spike APYs where borrower liquidations and rate resets are most likely.</p></div><a class="btn" href="/try?tool=liquidations_upcoming">API JSON</a></div>"#);
    if liq_rows.is_empty() {
        body.push_str(r#"<div class="pad muted">No elevated lending market stress detected right now.</div>"#);
    } else {
        let mut desk = String::from(r#"<div class="sscroll"><table class="stbl"><thead><tr><th>Asset</th><th>Protocol</th><th>Chain</th><th class="num">Supply APY</th><th class="num">TVL</th><th>Stress</th></tr></thead><tbody>"#);
        let mut mob = String::from(r#"<div class="smob" data-fold>"#);
        for l in &liq_rows {
            let asset = s(l, "asset");
            let proto = s(l, "protocol");
            let ch = s(l, "chain");
            let apy = l["supplyApyPct"].as_f64().unwrap_or(0.0);
            let tvl = l["tvlUsd"].as_f64().map(usd).unwrap_or_else(|| "n/a".into());
            let lvl = s(l, "stressLevel");
            let pcls = if lvl == "high" { "spill bad" } else { "spill warn" };
            desk.push_str(&format!(
                r#"<tr><td><b>{}</b></td><td>{}</td><td>{}</td><td class="num"><span class="spill up">{apy:.2}%</span></td><td class="num">{tvl}</td><td><span class="{pcls}">{}</span></td></tr>"#,
                esc(asset), esc(proto), esc(ch), esc(lvl)
            ));
            mob.push_str(&format!(
                r#"<div class="smcard"><div><b>{}</b> <span class="muted">{} · {}</span></div><span class="{pcls}">{}</span><div class="smmeta"><span>Supply {apy:.2}%</span><span>TVL {tvl}</span></div></div>"#,
                esc(asset), esc(proto), esc(ch), esc(lvl)
            ));
        }
        desk.push_str("</tbody></table></div>");
        mob.push_str("</div>");
        body.push_str(&desk);
        body.push_str(&mob);
    }
    body.push_str("</div></section>");

    // 4. New listings
    body.push_str(r#"<section class="stray" id="listings"><div class="scard"><div class="sbar"><div><h2>New pool &amp; token listings</h2><p class="sexp">Newly active liquidity pools above $25K TVL ranked by volume-to-TVL velocity. High velocity means high fees and higher rug/volatility risk.</p></div><a class="btn" href="/try?tool=new_listings">API JSON</a></div>"#);
    if list_rows.is_empty() {
        body.push_str(r#"<div class="pad muted">No new pool listings above the TVL floor right now.</div>"#);
    } else {
        let mut desk = String::from(r#"<div class="sscroll"><table class="stbl"><thead><tr><th>Pair</th><th>DEX &amp; Chain</th><th class="num">TVL</th><th class="num">24h Volume</th><th class="num">APR</th><th></th></tr></thead><tbody>"#);
        let mut mob = String::from(r#"<div class="smob" data-fold>"#);
        for n in &list_rows {
            let pair = s(n, "pair");
            let ch = s(n, "chain");
            let dex = shown_dex(s(n, "dex"));
            let pid = s(n, "poolId");
            let tvl = n["tvlUsd"].as_f64().map(usd).unwrap_or_else(|| "n/a".into());
            let vol = n["volume24hUsd"].as_f64().map(usd).unwrap_or_else(|| "n/a".into());
            let apy = n["apyPct"].as_f64().unwrap_or(0.0);
            let href = format!("/pools/{}/{}", urlenc(&ch.to_lowercase()), urlenc(pid));
            desk.push_str(&format!(
                r#"<tr><td><a href="{href}"><b>{}</b></a></td><td>{} · {}</td><td class="num">{tvl}</td><td class="num">{vol}</td><td class="num"><span class="spill up">{apy:.1}%</span></td><td class="num"><a class="btn" href="{href}">Pool</a></td></tr>"#,
                esc(pair), esc(&dex), esc(ch)
            ));
            mob.push_str(&format!(
                r#"<div class="smcard"><div><a href="{href}"><b>{}</b></a><div class="muted" style="font-size:var(--t-foot)">{} · {}</div></div><span class="spill up">{apy:.1}%</span><div class="smmeta"><span>TVL {tvl}</span><span>Vol {vol}</span><a href="{href}">Pool &rarr;</a></div></div>"#,
                esc(pair), esc(&dex), esc(ch)
            ));
        }
        desk.push_str("</tbody></table></div>");
        mob.push_str("</div>");
        body.push_str(&desk);
        body.push_str(&mob);
    }
    body.push_str("</div></section>");

    let mut pg = Page::new("Live DeFi Scanners: Depeg Watch, Price Gaps, Liquidations & New Listings", "scanners", None);
    pg.desc = Some("Real-time DeFi opportunity and risk scanners on BTB: stablecoin and LST depeg watch, cross-chain price gaps, lending liquidation stress, and new token pool listings.");
    pg.canonical = Some("/scanners");
    pg.tools.extend(["depeg_watch", "price_gap_scan", "liquidations_upcoming", "new_listings"]);
    let html = pg.render(&body);
    if let Ok(mut g) = CACHE.write() {
        *g = Some((std::time::Instant::now(), html.clone()));
    }
    ok(html, "public, max-age=30")
}
