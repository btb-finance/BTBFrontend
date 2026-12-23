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
        let apr = top["spreadAprPct"].as_f64().or_else(|| top["aprPct"].as_f64()).unwrap_or(0.0);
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
.fhead{display:flex;align-items:flex-end;justify-content:space-between;gap:14px;flex-wrap:wrap;margin:4px 0 14px}
.fhead h1{margin:0;font-size:var(--t-title);font-family:"Inter Tight",Inter,sans-serif;letter-spacing:var(--tight)}
.fhead .sub{margin:4px 0 0;font-size:var(--t-sub);color:var(--mute)}
.fseg{display:inline-flex;gap:3px;padding:3px;background:var(--well);border:1px solid var(--line);border-radius:10px}
.fseg a{height:30px;padding:0 12px;border-radius:7px;display:inline-flex;align-items:center;font-size:var(--t-foot);font-weight:600;color:var(--soft);white-space:nowrap}
.fseg a:hover{color:var(--text)}
.fseg a.on{background:var(--card);color:var(--text);box-shadow:0 1px 2px rgba(0,0,0,.08);border:1px solid var(--line)}
.ftray{background:var(--well);border:1px solid var(--line);border-radius:16px;padding:6px;margin:0 0 16px}
.fkpi{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));background:var(--card);border:1px solid var(--line);border-radius:11px;overflow:hidden}
.fkpi>div{padding:14px 16px;border-right:1px dashed var(--line)}
.fkpi>div:last-child{border-right:0}
.fkpi .k{font-size:var(--t-cap);color:var(--mute);font-weight:400}
.fkpi .v{font-size:var(--t-title2);font-weight:600;font-family:var(--font);margin-top:4px;font-variant-numeric:tabular-nums;letter-spacing:var(--tight)}
.fkpi .v.up{color:var(--green)}
.fcard{background:var(--card);border:1px solid var(--line);border-radius:11px;overflow:hidden}
.fbar{display:flex;align-items:center;justify-content:space-between;gap:10px;flex-wrap:wrap;padding:12px 16px;border-bottom:1px solid var(--line)}
.fbar h2{margin:0;font-size:var(--t-head);font-weight:600}
.fbar .fmeta{font-size:var(--t-foot);color:var(--mute)}
.fq{height:32px!important;padding:0 11px!important;border-radius:8px!important;border:1px solid var(--line2)!important;background:var(--bg2)!important;color:var(--text)!important;font-size:var(--t-sub)!important;width:210px;max-width:100%}
.fscroll{overflow-x:auto;-webkit-overflow-scrolling:touch}
.ftbl{width:100%;border-collapse:collapse;font-size:var(--t-sub);min-width:680px}
.ftbl th,.ftbl td{padding:11px 14px;border-bottom:1px dashed var(--line);text-align:left;vertical-align:middle}
.ftbl th{color:var(--mute);font-weight:400;font-size:var(--t-cap);border-bottom:1px solid var(--line);white-space:nowrap}
.ftbl tr:last-child td{border-bottom:0}
.ftbl tbody tr:hover{background:var(--well)}
.ftbl td.num,.ftbl th.num{text-align:right;font-family:var(--font);font-variant-numeric:tabular-nums;font-variant-numeric:tabular-nums;white-space:nowrap}
.fsym{display:inline-flex;align-items:center;gap:8px;font-weight:600;font-size:var(--t-sub)}
.fbadge{display:inline-flex;align-items:center;padding:2px 7px;border-radius:6px;font-size:var(--t-cap);font-weight:600;background:var(--well);color:var(--soft);border:1px solid var(--line);white-space:nowrap}
.fbadge.spot{background:color-mix(in srgb,var(--blue) 10%,transparent);color:var(--blue);border-color:color-mix(in srgb,var(--blue) 24%,transparent)}
.fleg{display:inline-flex;align-items:center;gap:6px;white-space:nowrap}
.fleg a{color:var(--text);font-weight:400;text-transform:capitalize}.fleg a:hover{color:var(--blue)}
.fleg span{font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-foot);color:var(--mute)}
.fapr{display:inline-block;padding:3px 8px;border-radius:7px;font-family:var(--font);font-variant-numeric:tabular-nums;font-size:var(--t-foot);font-weight:600;background:rgba(16,185,129,.12);color:var(--green)}
.fneg{color:var(--red)}
.fpos{color:var(--green)}
.fmob{display:none}
.frisk{background:var(--card);border:1px solid var(--line);border-left:3px solid var(--amber);border-radius:11px;padding:14px 16px}
.frisk b{font-size:var(--t-sub)}
.frisk ul{margin:6px 0 0;padding-left:18px;color:var(--soft);font-size:var(--t-sub);line-height:1.55}
@media (max-width:760px){
  .fkpi{grid-template-columns:repeat(2,minmax(0,1fr))}
  .fkpi>div:nth-child(2){border-right:0}
  .fkpi>div:nth-child(1),.fkpi>div:nth-child(2){border-bottom:1px dashed var(--line)}
  .fscroll{display:none}
  .fmob{display:block}
  .fmcard{padding:12px 14px;border-bottom:1px dashed var(--line);display:grid;grid-template-columns:minmax(0,1fr) auto;gap:6px 10px;align-items:start}
  .fmcard:last-child{border-bottom:0}
  .fmtop{display:flex;align-items:center;gap:7px;flex-wrap:wrap}
  .fmlegs{grid-column:1/-1;display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:6px;margin-top:2px;padding:8px 10px;background:var(--well);border-radius:8px;font-size:var(--t-foot)}
  .fmlegs>div span.lbl{display:block;font-size:var(--t-cap2);color:var(--mute);margin-bottom:2px}
  .fmmeta{grid-column:1/-1;display:flex;justify-content:space-between;gap:8px;font-size:var(--t-cap);color:var(--mute);font-family:var(--font);font-variant-numeric:tabular-nums}
  .fq{width:100%}
}
</style>"#,
    );

    let mode_on = |m: &str| if (m.is_empty() && mode.is_empty()) || mode == m { " class=\"on\"" } else { "" };
    body.push_str(&format!(
        r#"<div class="fhead"><div><h1>Funding rate arbitrage</h1><p class="sub">Normalized 8h funding rates and simple APR (no compounding). {}</p></div><nav class="fseg" aria-label="Arbitrage mode"><a href="/funding"{}>All</a><a href="/funding?mode=perp_vs_perp"{}>Perp vs Perp</a><a href="/funding?mode=spot_vs_perp"{}>Spot vs Perp</a></nav></div>"#,
        esc(if coverage.is_empty() { "Collector warming up" } else { coverage }),
        mode_on(""),
        mode_on("perp_vs_perp"),
        mode_on("spot_vs_perp"),
    ));

    let top_apr_str = opps
        .first()
        .and_then(|o| o["spreadAprPct"].as_f64())
        .map(|a| format!("{a:.1}%"))
        .unwrap_or_else(|| "n/a".into());
    body.push_str(&format!(
        r#"<div class="ftray"><div class="fkpi"><div><div class="k">Top spread APR</div><div class="v up">{top_apr_str}</div></div><div><div class="k">Venues live</div><div class="v">{} / {}</div></div><div><div class="k">Opportunities</div><div class="v">{}</div></div><div><div class="k">Markets tracked</div><div class="v">{}</div></div></div></div>"#,
        arb["reporting"].as_u64().unwrap_or(0),
        arb["tracked"].as_u64().unwrap_or(15),
        arb["matched"].as_u64().unwrap_or(0),
        rates["matched"].as_u64().unwrap_or(0),
    ));

    body.push_str(r#"<div class="ftray"><div class="fcard"><div class="fbar"><div><h2>Top arbitrage opportunities</h2><div class="fmeta">Long lowest funding, short highest funding across venues</div></div><input id="fq" class="fq" type="search" aria-label="Filter symbol or venue" placeholder="Filter symbol or venue..."></div>"#);
    if opps.is_empty() {
        body.push_str(r#"<div class="pad muted">No funding arbitrage opportunities above the threshold yet. The collector refreshes every 5 minutes.</div>"#);
    } else {
        let mut desk = String::from(r#"<div class="fscroll"><table class="ftbl" data-nostack="1"><thead><tr><th>Symbol</th><th>Strategy</th><th>Long leg</th><th>Short leg</th><th class="num">Spread APR</th><th class="num">Gap / Basis</th><th class="num">Fees</th><th class="num">Break even</th></tr></thead><tbody>"#);
        let mut mob = String::from(r#"<div class="fmob" data-fold>"#);
        for o in &opps {
            let sym = s(o, "symbol");
            let kind = s(o, "kind");
            let is_spot = kind == "spot_vs_perp";
            let kind_lbl = if is_spot { "Spot vs Perp" } else { "Perp vs Perp" };
            let badge_cls = if is_spot { "fbadge spot" } else { "fbadge" };
            let lv = if is_spot { "On-chain spot" } else { s(o, "longVenue") };
            let sv = s(o, "shortVenue");
            let lapr = o["longAprPct"].as_f64().unwrap_or(0.0);
            let sapr = o["shortAprPct"].as_f64().unwrap_or(0.0);
            let spread = o["spreadAprPct"].as_f64().unwrap_or(0.0);
            let fees = o["estRoundTripFeesPct"].as_f64().unwrap_or(0.0);
            let be = o["breakEvenDays"].as_f64().unwrap_or(0.0);
            let gap = o["priceGapPct"].as_f64().or_else(|| o["basisPct"].as_f64()).map(|g| format!("{g:+.2}%")).unwrap_or_else(|| "n/a".into());
            let long_leg = if is_spot {
                r#"<span class="fleg"><span>On-chain spot</span></span>"#.to_string()
            } else {
                format!(r#"<span class="fleg"><a href="{}" target="_blank" rel="noopener">{}</a><span>{:+.1}%</span></span>"#, esc(s(o, "longTradeUrl")), esc(lv), lapr)
            };
            let short_leg = format!(r#"<span class="fleg"><a href="{}" target="_blank" rel="noopener">{}</a><span>{:+.1}%</span></span>"#, esc(s(o, "shortTradeUrl")), esc(sv), sapr);
            let filter_key = format!("{} {} {}", sym, lv, sv).to_lowercase();
            desk.push_str(&format!(
                r#"<tr data-fk="{}"><td><span class="fsym">{}</span></td><td><span class="{badge_cls}">{kind_lbl}</span></td><td>{long_leg}</td><td>{short_leg}</td><td class="num"><span class="fapr">{spread:.1}%</span></td><td class="num">{gap}</td><td class="num">{fees:.2}%</td><td class="num">{be:.1}d</td></tr>"#,
                esc(&filter_key), esc(sym)
            ));
            mob.push_str(&format!(
                r#"<div class="fmcard" data-fk="{}"><div class="fmtop"><span class="fsym">{}</span><span class="{badge_cls}">{kind_lbl}</span></div><span class="fapr">{spread:.1}%</span><div class="fmlegs"><div><span class="lbl">Long</span>{long_leg}</div><div><span class="lbl">Short</span>{short_leg}</div></div><div class="fmmeta"><span>Gap {gap}</span><span>Fees {fees:.2}%</span><span>Break-even {be:.1}d</span></div></div>"#,
                esc(&filter_key), esc(sym)
            ));
        }
        desk.push_str("</tbody></table></div>");
        mob.push_str("</div>");
        body.push_str(&desk);
        body.push_str(&mob);
    }
    body.push_str("</div></div>");

    body.push_str(r#"<div class="ftray"><div class="fcard"><div class="fbar"><div><h2>Normalized funding rates</h2><div class="fmeta">All venues normalized to 8h rate and simple annualized APR</div></div></div>"#);
    if rate_rows.is_empty() {
        body.push_str(r#"<div class="pad muted">Waiting for first venue funding snapshot.</div>"#);
    } else {
        let mut desk = String::from(r#"<div class="fscroll"><table class="ftbl" data-nostack="1"><thead><tr><th>Symbol</th><th>Venue</th><th>Interval</th><th class="num">8h rate</th><th class="num">Simple APR</th><th class="num">24h earned</th><th class="num">7d earned</th><th class="num">Open interest</th></tr></thead><tbody>"#);
        let mut mob = String::from(r#"<div class="fmob" data-fold>"#);
        for r in &rate_rows {
            let sym = s(r, "symbol");
            let venue = s(r, "venue");
            let iv = r["intervalHours"].as_f64().unwrap_or(8.0) as u64;
            let r8 = r["rate8hPct"].as_f64().unwrap_or(0.0);
            let apr = r["aprPct"].as_f64().unwrap_or(0.0);
            let e24 = r["earned24hPct"].as_f64().unwrap_or(0.0);
            let e7 = r["earned7dPct"].as_f64().unwrap_or(0.0);
            let oi = r["openInterestUsd"].as_f64().map(usd).unwrap_or_else(|| "n/a".into());
            let tone = if apr >= 0.0 { "fpos" } else { "fneg" };
            let fk = format!("{} {}", sym, venue).to_lowercase();
            desk.push_str(&format!(
                r#"<tr data-fk="{}"><td><span class="fsym">{}</span></td><td><span class="fleg"><a href="{}" target="_blank" rel="noopener">{}</a></span></td><td><span class="fbadge">{iv}h</span></td><td class="num">{r8:+.4}%</td><td class="num {tone}"><b>{apr:+.1}%</b></td><td class="num">{e24:+.3}%</td><td class="num">{e7:+.3}%</td><td class="num">{oi}</td></tr>"#,
                esc(&fk), esc(sym), esc(s(r, "tradeUrl")), esc(venue)
            ));
            mob.push_str(&format!(
                r#"<div class="fmcard" data-fk="{}"><div class="fmtop"><span class="fsym">{}</span><span class="fleg"><a href="{}" target="_blank" rel="noopener">{}</a></span><span class="fbadge">{iv}h</span></div><b class="tnum {tone}" style="font-size:var(--t-sub)">{apr:+.1}%</b><div class="fmmeta"><span>8h {r8:+.4}%</span><span>24h {e24:+.3}%</span><span>OI {oi}</span></div></div>"#,
                esc(&fk), esc(sym), esc(s(r, "tradeUrl")), esc(venue)
            ));
        }
        desk.push_str("</tbody></table></div>");
        mob.push_str("</div>");
        body.push_str(&desk);
        body.push_str(&mob);
    }
    body.push_str("</div></div>");

    if !risks.is_empty() {
        let items: String = risks.iter().filter_map(|r| r.as_str()).map(|r| format!("<li>{}</li>", esc(r))).collect();
        body.push_str(&format!(r#"<div class="ftray"><div class="frisk"><b>Key risks</b><ul>{items}</ul></div></div>"#));
    }

    body.push_str(r#"<script>(function(){var q=document.getElementById('fq');if(!q)return;q.addEventListener('input',function(){var v=q.value.trim().toLowerCase();document.querySelectorAll('[data-fk]').forEach(function(el){el.style.display=!v||el.dataset.fk.indexOf(v)>=0?'':'none'})})})();</script>"#);

    ok(pg.render(&body), "public, max-age=30")
}
