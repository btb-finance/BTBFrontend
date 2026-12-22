//! `/intel` page: live crypto market intelligence (Fear & Greed sentiment, multi-chain gas costs,
//! stablecoin supply flows, Polymarket prediction markets, and recent DeFi hacks) with plain-English notes.

use super::*;

const STYLE: &str = r#"<style>
.ihead{display:flex;align-items:flex-end;justify-content:space-between;gap:14px;flex-wrap:wrap;margin:4px 0 14px}
.ihead h1{margin:0;font-size:var(--t-title);font-family:"Inter Tight",Inter,sans-serif;letter-spacing:var(--tight)}
.ihead .sub{margin:4px 0 0;font-size:var(--t-sub);color:var(--mute)}
.iseg{display:inline-flex;gap:3px;padding:3px;background:var(--well);border:1px solid var(--line);border-radius:10px;flex-wrap:wrap}
.iseg a{height:30px;padding:0 11px;border-radius:7px;display:inline-flex;align-items:center;font-size:var(--t-foot);font-weight:600;color:var(--soft);white-space:nowrap}
.iseg a:hover{background:var(--card);color:var(--text)}
.itray{background:var(--well);border:1px solid var(--line);border-radius:16px;padding:6px;margin:0 0 16px;scroll-margin-top:70px}
.ikpi{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));background:var(--card);border:1px solid var(--line);border-radius:11px;overflow:hidden}
.ikpi>div{padding:14px 16px;border-right:1px dashed var(--line)}
.ikpi>div:last-child{border-right:0}
.ikpi .k{font-size:var(--t-cap);color:var(--mute);font-weight:400}
.ikpi .v{font-size:var(--t-title2);font-weight:600;font-family:var(--font);margin-top:4px;font-variant-numeric:tabular-nums}
.ikpi .s{font-size:var(--t-cap);color:var(--mute);margin-top:2px}
.icard{background:var(--card);border:1px solid var(--line);border-radius:11px;overflow:hidden}
.ibar{padding:12px 16px;border-bottom:1px solid var(--line);display:flex;align-items:flex-start;justify-content:space-between;gap:12px;flex-wrap:wrap}
.ibar h2{margin:0;font-size:var(--t-head);font-weight:600}
.ibar .iexp{margin:3px 0 0;font-size:var(--t-foot);color:var(--mute);max-width:74ch;line-height:1.45}
.iscroll{overflow-x:auto;-webkit-overflow-scrolling:touch}
.itbl{width:100%;border-collapse:collapse;font-size:var(--t-sub);min-width:600px}
.itbl th,.itbl td{padding:10px 14px;border-bottom:1px dashed var(--line);text-align:left;vertical-align:middle}
.itbl th{color:var(--mute);font-weight:400;font-size:var(--t-cap);border-bottom:1px solid var(--line);white-space:nowrap}
.itbl tr:last-child td{border-bottom:0}
.itbl tbody tr:hover{background:var(--well)}
.itbl td.num,.itbl th.num{text-align:right;font-family:var(--font);font-variant-numeric:tabular-nums;font-variant-numeric:tabular-nums;white-space:nowrap}
.ipill{display:inline-flex;align-items:center;padding:2px 7px;border-radius:6px;font-size:var(--t-cap);font-weight:600;background:var(--well);color:var(--soft);border:1px solid var(--line);white-space:nowrap}
.ipill.up{background:rgba(16,185,129,.12);color:var(--green);border-color:rgba(16,185,129,.25)}
.ipill.bad{background:rgba(239,68,68,.12);color:var(--red);border-color:rgba(239,68,68,.25)}
.imob{display:none}
@media (max-width:760px){
  .ikpi{grid-template-columns:repeat(2,minmax(0,1fr))}
  .ikpi>div:nth-child(2){border-right:0}
  .ikpi>div:nth-child(1),.ikpi>div:nth-child(2){border-bottom:1px dashed var(--line)}
  .iscroll{display:none}
  .imob{display:block}
  .imcard{padding:12px 14px;border-bottom:1px dashed var(--line);display:grid;grid-template-columns:minmax(0,1fr) auto;gap:6px 10px;align-items:start}
  .imcard:last-child{border-bottom:0}
  .immeta{grid-column:1/-1;display:flex;justify-content:space-between;gap:8px;flex-wrap:wrap;font-size:var(--t-cap);color:var(--mute);font-family:var(--font);font-variant-numeric:tabular-nums}
}
</style>"#;

pub async fn page(State(app): State<App>) -> Response {
    static CACHE: std::sync::LazyLock<std::sync::RwLock<Option<(std::time::Instant, String)>>> =
        std::sync::LazyLock::new(|| std::sync::RwLock::new(None));
    if let Some(hit) = CACHE.read().ok().and_then(|g| g.as_ref().filter(|(t, _)| t.elapsed().as_secs() < 60).map(|(_, s)| s.clone())) {
        return ok(hit, "public, max-age=60");
    }

    let (sent, gas, stables, preds, hacks) = futures::join!(
        api_uncounted(&app, "market_sentiment", Map::new()),
        api_uncounted(&app, "gas_prices", Map::new()),
        api_uncounted(&app, "stablecoin_flows", Map::new()),
        api_uncounted(&app, "prediction_markets", args(&[("limit", json!(15))])),
        api_uncounted(&app, "recent_hacks", args(&[("limit", json!(15))])),
    );
    let sent = sent.unwrap_or_else(|_| json!({}));
    let gas = gas.unwrap_or_else(|_| json!({}));
    let stables = stables.unwrap_or_else(|_| json!({}));
    let preds = preds.unwrap_or_else(|_| json!({}));
    let hacks = hacks.unwrap_or_else(|_| json!({}));

    let fg_val = sent["fearAndGreed"]["value"].as_u64().unwrap_or(0);
    let fg_cls = s(&sent["fearAndGreed"], "classification");
    let stable_mcap = stables["totalStablecoinMcapUsd"].as_f64().map(usd).unwrap_or_else(|| "n/a".into());
    let gas_chains = gas["chains"].as_array().cloned().unwrap_or_default();
    let eth_swap = gas_chains
        .iter()
        .find(|c| s(c, "chain").eq_ignore_ascii_case("ethereum"))
        .and_then(|c| c["estCostUsd"]["swap"].as_f64())
        .map(|v| format!("${v:.2}"))
        .unwrap_or_else(|| "n/a".into());
    let hack_count = hacks["matched"].as_u64().unwrap_or(0);

    let mut body = String::from(STYLE);
    body.push_str(
        r##"<div class="ihead"><div><h1>Market intelligence</h1><p class="sub">Live crypto sentiment, multi-chain gas costs, stablecoin capital flows, prediction markets, and security incidents.</p></div><nav class="iseg" aria-label="Intel sections"><a href="#gas">Gas</a><a href="#stables">Stablecoins</a><a href="#predictions">Predictions</a><a href="#hacks">Hacks</a></nav></div>"##,
    );

    body.push_str(&format!(
        r#"<div class="itray"><div class="ikpi"><div><div class="k">Fear &amp; Greed</div><div class="v">{fg_val} / 100</div><div class="s">{}</div></div><div><div class="k">Stablecoin supply</div><div class="v">{stable_mcap}</div><div class="s">Total circulating</div></div><div><div class="k">ETH swap cost</div><div class="v">{eth_swap}</div><div class="s">Live gas estimate</div></div><div><div class="k">Tracked exploits</div><div class="v">{}</div><div class="s">DefiLlama feed</div></div></div></div>"#,
        esc(if fg_cls.is_empty() { "Live index" } else { fg_cls }),
        thousands(hack_count)
    ));

    // 1. Multi-chain gas
    body.push_str(r#"<section class="itray" id="gas"><div class="icard"><div class="ibar"><div><h2>Live gas &amp; swap costs across chains</h2><p class="iexp">Real-time base fees and estimated USD cost for a token transfer, DEX swap, and LP mint across major EVM networks and Solana.</p></div><a class="btn" href="/try?tool=gas_prices">API JSON</a></div>"#);
    if !gas_chains.is_empty() {
        let mut desk = String::from(r#"<div class="iscroll"><table class="itbl"><thead><tr><th>Chain</th><th class="num">Gas price</th><th class="num">Transfer</th><th class="num">Swap</th><th class="num">LP mint</th></tr></thead><tbody>"#);
        let mut mob = String::from(r#"<div class="imob" data-fold>"#);
        for c in &gas_chains {
            let ch = s(c, "chain");
            let gwei = c["gasPriceGwei"].as_f64().map(|g| format!("{g:.4} gwei")).unwrap_or_else(|| "n/a".into());
            let tr = c["estCostUsd"]["transfer"].as_f64().map(|v| format!("${v:.4}")).unwrap_or_else(|| "n/a".into());
            let sw = c["estCostUsd"]["swap"].as_f64().map(|v| format!("${v:.4}")).unwrap_or_else(|| "n/a".into());
            let lp = c["estCostUsd"]["lpMint"].as_f64().map(|v| format!("${v:.4}")).unwrap_or_else(|| "n/a".into());
            desk.push_str(&format!(
                r#"<tr><td><b>{}</b></td><td class="num">{gwei}</td><td class="num">{tr}</td><td class="num"><b>{sw}</b></td><td class="num">{lp}</td></tr>"#,
                esc(ch)
            ));
            mob.push_str(&format!(
                r#"<div class="imcard"><div><b>{}</b><div class="muted" style="font-size:var(--t-foot)">{gwei}</div></div><b class="tnum">{sw}</b><div class="immeta"><span>Transfer {tr}</span><span>LP mint {lp}</span></div></div>"#,
                esc(ch)
            ));
        }
        desk.push_str("</tbody></table></div>");
        mob.push_str("</div>");
        body.push_str(&desk);
        body.push_str(&mob);
    }
    body.push_str("</div></section>");

    // 2. Stablecoin flows
    let st_rows = stables["stablecoins"].as_array().cloned().unwrap_or_default();
    body.push_str(r#"<section class="itray" id="stables"><div class="icard"><div class="ibar"><div><h2>Stablecoin supply &amp; 7d capital flows</h2><p class="iexp">Net stablecoin minting and burning over the last 7 days. Rising supply typically signals fresh capital entering DeFi.</p></div><a class="btn" href="/try?tool=stablecoin_flows">API JSON</a></div>"#);
    if !st_rows.is_empty() {
        let mut desk = String::from(r#"<div class="iscroll"><table class="itbl"><thead><tr><th>Stablecoin</th><th>Backing</th><th class="num">Price</th><th class="num">Market cap</th><th class="num">7d change</th></tr></thead><tbody>"#);
        let mut mob = String::from(r#"<div class="imob" data-fold>"#);
        for st in st_rows.iter().take(15) {
            let sym = s(st, "symbol");
            let name = s(st, "name");
            let mech = s(st, "pegMechanism");
            let px = st["priceUsd"].as_f64().unwrap_or(1.0);
            let mc = st["mcapUsd"].as_f64().map(usd).unwrap_or_else(|| "n/a".into());
            let chg = st["change7dPct"].as_f64().unwrap_or(0.0);
            let cls = if chg >= 0.0 { "ipill up" } else { "ipill bad" };
            desk.push_str(&format!(
                r#"<tr><td><b>{}</b> <span class="muted">{}</span></td><td><span class="ipill">{}</span></td><td class="num">${px:.4}</td><td class="num">{mc}</td><td class="num"><span class="{cls}">{chg:+.2}%</span></td></tr>"#,
                esc(sym), esc(name), esc(mech)
            ));
            mob.push_str(&format!(
                r#"<div class="imcard"><div><b>{}</b> <span class="muted">{}</span></div><span class="{cls}">{chg:+.2}%</span><div class="immeta"><span>MCap {mc}</span><span>${px:.4}</span></div></div>"#,
                esc(sym), esc(name)
            ));
        }
        desk.push_str("</tbody></table></div>");
        mob.push_str("</div>");
        body.push_str(&desk);
        body.push_str(&mob);
    }
    body.push_str("</div></section>");

    // 3. Prediction markets
    let pm_rows = preds["markets"].as_array().cloned().unwrap_or_default();
    body.push_str(r#"<section class="itray" id="predictions"><div class="icard"><div class="ibar"><div><h2>Active prediction markets (Polymarket)</h2><p class="iexp">Highest-volume live prediction markets with implied crowd probabilities.</p></div><a class="btn" href="/try?tool=prediction_markets">API JSON</a></div>"#);
    if !pm_rows.is_empty() {
        let mut desk = String::from(r#"<div class="iscroll"><table class="itbl"><thead><tr><th>Market question</th><th class="num">Lead odds</th><th class="num">24h volume</th></tr></thead><tbody>"#);
        let mut mob = String::from(r#"<div class="imob" data-fold>"#);
        for m in &pm_rows {
            let q = s(m, "question");
            let url = s(m, "url");
            let vol = m["volume24hUsd"].as_f64().or_else(|| m["volumeUsd"].as_f64()).map(usd).unwrap_or_else(|| "n/a".into());
            let odds = m["odds"]
                .as_array()
                .and_then(|a| a.first())
                .map(|o| format!("{} {:.1}%", s(o, "outcome"), o["probabilityPct"].as_f64().unwrap_or(0.0)))
                .unwrap_or_else(|| "n/a".into());
            desk.push_str(&format!(
                r#"<tr><td><a href="{}" target="_blank" rel="noopener"><b>{}</b></a></td><td class="num"><span class="ipill">{}</span></td><td class="num">{vol}</td></tr>"#,
                esc(url), esc(q), esc(&odds)
            ));
            mob.push_str(&format!(
                r#"<div class="imcard"><div><a href="{}" target="_blank" rel="noopener"><b>{}</b></a></div><span class="ipill">{}</span><div class="immeta"><span>24h Vol {vol}</span></div></div>"#,
                esc(url), esc(q), esc(&odds)
            ));
        }
        desk.push_str("</tbody></table></div>");
        mob.push_str("</div>");
        body.push_str(&desk);
        body.push_str(&mob);
    }
    body.push_str("</div></section>");

    // 4. Recent DeFi hacks
    let hk_rows = hacks["hacks"].as_array().cloned().unwrap_or_default();
    body.push_str(r#"<section class="itray" id="hacks"><div class="icard"><div class="ibar"><div><h2>Recent DeFi hacks &amp; security incidents</h2><p class="iexp">Latest reported smart contract and bridge exploits so you can check protocol exposure before depositing.</p></div><a class="btn" href="/try?tool=recent_hacks">API JSON</a></div>"#);
    if !hk_rows.is_empty() {
        let mut desk = String::from(r#"<div class="iscroll"><table class="itbl"><thead><tr><th>Protocol</th><th>Date</th><th>Vector</th><th class="num">Amount lost</th></tr></thead><tbody>"#);
        let mut mob = String::from(r#"<div class="imob" data-fold>"#);
        for hk in &hk_rows {
            let proto = s(hk, "protocol");
            let date = s(hk, "date");
            let vec_s = s(hk, "technique");
            let cls_s = s(hk, "classification");
            let label = if !vec_s.is_empty() { vec_s } else { cls_s };
            let amt = hk["amountUsd"].as_f64().map(usd).unwrap_or_else(|| "n/a".into());
            desk.push_str(&format!(
                r#"<tr><td><b>{}</b></td><td class="muted">{}</td><td><span class="ipill">{}</span></td><td class="num"><span class="ipill bad">{amt}</span></td></tr>"#,
                esc(proto), esc(date), esc(label)
            ));
            mob.push_str(&format!(
                r#"<div class="imcard"><div><b>{}</b><div class="muted" style="font-size:var(--t-foot)">{} · {}</div></div><span class="ipill bad">{amt}</span></div>"#,
                esc(proto), esc(date), esc(label)
            ));
        }
        desk.push_str("</tbody></table></div>");
        mob.push_str("</div>");
        body.push_str(&desk);
        body.push_str(&mob);
    }
    body.push_str("</div></section>");

    let mut pg = Page::new("Crypto Market Intelligence: Sentiment, Gas, Stablecoin Flows & Hacks", "intel", None);
    pg.desc = Some("Live crypto market intelligence on BTB: Fear and Greed index, multi-chain gas and swap costs, 7-day stablecoin supply flows, Polymarket prediction odds, and recent DeFi hacks.");
    pg.canonical = Some("/intel");
    pg.tools.extend(["market_sentiment", "gas_prices", "stablecoin_flows", "prediction_markets", "recent_hacks"]);
    let html = pg.render(&body);
    if let Ok(mut g) = CACHE.write() {
        *g = Some((std::time::Instant::now(), html.clone()));
    }
    ok(html, "public, max-age=60")
}
