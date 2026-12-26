//! `/pools/{chain}/{id}`, one pool: what ranges of it really earned and its risk, then "Try your amount" (`lp_range_sim`),
//! and the rest behind one "Show more", with an own range of a staked Aero pool (`staked_yield`).

use super::*;
use where_page::bar;

/// Fees and staking of each range from the same record. Empty where staking has no fair figure.
fn both(d: &Value) -> Vec<(String, Value, Value)> {
    let list = d["stakedMeasured"]["ranges"].as_array().cloned().unwrap_or_default();
    if !list.iter().any(|r| r["aprPct"].is_f64() && r["unstakedFeeAprPct"].is_f64()) { return vec![]; }
    list.iter().map(|r| (s(r, "range").to_string(), json!({ "aprPct": r["unstakedFeeAprPct"], "inRangePct": r["inRangePct"] }), r.clone())).collect()
}

/// A share with one decimal at most and its sign.
fn signed(v: &Value) -> Option<String> {
    v.as_f64().map(|x| (x * 10.0).round() / 10.0).map(|x| format!("{}{}%", if x > 0.0 { "+" } else { "" }, pct_plain(x)))
}

/// One range: a bar for the fees, one for staking where the pool has it, and under them what decides.
fn range_row(name: &str, fees: &Value, staked: &Value, can_stake: bool, top: f64) -> String {
    let one = |r: &Value, label: &str| {
        let n = r["aprPct"].as_f64();
        bar(n, (0.0, top), label, if n == Some(top) { "best" } else { "" }, false, &pct(&r["aprPct"]))
    };
    let bars = if can_stake { one(fees, "Fees") + &if staked["aprPct"].is_null() { format!(r#"<div class="cb"><span>Staked</span><span class="ct"></span><b>{UNSURE}</b></div>"#) } else { one(staked, "Staked") } } else { one(fees, "") };
    let hold = if can_stake { signed(&staked["netPct"]).map(|x| format!("Staked against holding {x}")) } else { signed(&fees["netPct"]).map(|x| format!("Against holding {x}")) };
    format!(
        r#"<li><b class="rn">{}</b><div class="cbs">{bars}</div><div class="cf"><span>In range {}</span>{}</div></li>"#,
        esc(name), pct(&fees["inRangePct"]), hold.map(|h| format!("<span>{h}</span>")).unwrap_or_default()
    )
}

/// The sentence on top, and the quiet line under it. With a fair staking figure it answers "stake or not".
fn headline(d: &Value) -> (String, String) {
    let r = shown_real(d);
    let a = &d["stakedMeasured"]["answer"];
    if !both(d).is_empty() && a["stakedAprPct"].is_f64() && a["feeAprPct"].is_f64() {
        let (st, fee) = (pct(&a["stakedAprPct"]), pct(&a["feeAprPct"]));
        let say = match a["better"].as_str() {
            Some("stake") => format!("Staking paid more: {st} a year, fees {fee}"),
            Some("dont_stake") => format!("Fees paid more: {fee} a year, staked {st}"),
            _ => format!("Staked or not, about the same: {st} a year"),
        };
        return (say, format!("{} range, left alone for 30 days", s(a, "range")));
    }
    match r["aprPct"].as_f64() {
        Some(_) => (format!("Earned {} a year", pct(&r["aprPct"])), format!("{} range, left alone for {:.0} days", s(r, "range"), r["days"].as_f64().unwrap_or(0.0))),
        None => (format!("About {} a year", pct(&d["aprPct"])), "An estimate, not measured yet".into()),
    }
}

/// "Try your amount": each range for the amount, the best result against holding first seen.
fn simulator(sv: &Value, amount: f64, days: &str, embed: bool) -> String {
    let list = sv["ranges"].as_array().cloned().unwrap_or_default();
    let nets = || list.iter().filter_map(|r| r["netVsHoldUsd"].as_f64());
    let (low, high) = (nets().fold(0.0, f64::min), nets().fold(0.0, f64::max));
    let rows: String = list.iter().map(|r| {
        let n = r["netVsHoldUsd"].as_f64();
        let color = if n.unwrap_or(0.0) < 0.0 { "neg" } else if n == Some(high) { "best" } else { "" };
        format!(
            r#"<li><b class="rn">{}</b><div class="cbs">{}</div><div class="cf"><span>{} in fees</span><span>In range {}</span><span>Moved {} times</span><span>Price loss {}</span></div></li>"#,
            esc(s(r, "range")), bar(n, (low, high), "", color, false, &n.map(where_page::money).unwrap_or_default()), usd_v(&r["feesUsd"]), pct(&r["timeInRangePct"]), pct_plain(r["expectedRebalances"].as_f64().unwrap_or(0.0).round()), pct(&r["impermanentLossAtTypicalMovePct"])
        )
    }).collect();
    let opts: Vec<(String, String)> = [("7", "7 days"), ("30", "30 days"), ("90", "90 days"), ("365", "1 year")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    format!(
        r##"<section class="panel cmp" id="sim"><div class="simh"><h2>Try your amount</h2><form class="tb cmpf" action="#sim" id="simf">{}<div class="tb-l"><label class="tb-q">$<input name="amount" id="sima" inputmode="decimal" autocomplete="off" aria-label="Amount in dollars" value="{}"></label>{}<button class="tbp">Simulate</button></div></form></div><ol>{rows}</ol><p class="muted">An estimate against just holding, from {}% price moves a day.</p></section>"##,
        if embed { r#"<input type="hidden" name="embed" value="1">"# } else { "" }, pct_plain(amount),
        ui::Pick { name: "days", title: "For", cur: days, none: "", opts: &opts, logos: &[] }.setting(), sv["dailyVolatilityPct"]
    )
}

/// The page's script: the reward for a simulation (decided by the server, only for a connected wallet).
const JS: &str = r##"(()=>{const f=document.getElementById('simf'),a=document.getElementById('sima');if(!f)return;a.addEventListener('change',()=>f.requestSubmit());
if(/[?&]amount=/.test(location.search)&&/(?:^|; )btb_wallet=0x/.test(document.cookie))fetch('/simulate/xp',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({chain:location.pathname.split('/')[2]})}).catch(()=>{})})();"##;

/// The rest: numbers, tokens, an own staked range, for programs.
fn more(d: &Value, chain: &str, key: &str, own: &str, open: bool) -> String {
    let mut facts = vec![
        ("Volume, 24h", usd_v(&d["volume24hUsd"])),
        ("If moved daily", if d["aprSource"] == "measured" { pct(&d["aprPct"]) } else { "n/a".into() }),
        ("From today's volume", pct(&d["baseAprPct"])),
        ("Extra rewards", pct(&d["rewardAprPct"])),
        ("How sure", s(d, "aprConfidence").to_string()),
    ];
    if let Some(c) = d["apyChange1dPct"].as_f64() { facts.push(("Change in a day", format!("{}%", pct_plain(c)))); }
    let facts: String = facts.iter().filter(|(_, v)| v != "n/a" && !v.is_empty()).map(|(k, v)| format!(r#"<tr><td class="muted">{k}</td><td class="n">{}</td></tr>"#, esc(v))).collect();
    let tokens: String = d["tokens"].as_array().into_iter().flatten().map(|t| {
        let addr = s(t, "address");
        format!(
            r#"<tr><td><b>{}</b><div class="mono muted" style="font-size:var(--t-cap);overflow-wrap:anywhere">{}</div>{}</td><td class="n muted">{}</td></tr>"#,
            esc(s(t, "symbol")), esc(addr), token_links(chain, addr, s(t, "symbol"), ""), t["safety"]["score"].as_f64().map(|x| format!("Safety {x}")).unwrap_or_else(|| "Not checked today".into())
        )
    }).collect();
    let ask = format!("Is {} on {} ({}) a good pool for $1,000?", s(d, "pair"), shown_dex(s(d, "dex")), s(d, "chain"));
    format!(
        r#"<details class="show noembed" id="own"{}><summary>Show more</summary>{own}<div class="ppm"><div class="scroll"><table><tbody>{facts}</tbody></table></div><div class="scroll"><table><tbody>{tokens}</tbody></table></div></div><p class="muted plf">Pool <span class="mono" style="overflow-wrap:anywhere">{}</span></p><div class="cgo"><a class="btn" href="/ask?q={}">Ask BTB</a><a class="btn" href="/try?tool=pool_details&amp;args={}">Data as JSON</a></div></details>"#,
        if open { " open" } else { "" }, esc(s(d, "poolAddressOrId")), esc(&urlenc(&ask)), esc(&urlenc(&json!({ "pool": key }).to_string()))
    )
}

pub async fn page(State(app): State<App>, Path((chain, id)): Path<(String, String)>, Query(qm): Q) -> Response {
    let canon = format!("/pools/{}/{}", urlenc(&chain), urlenc(&id));
    let mut pg = Page::new("Pool", "pools", None);
    pg.canonical = Some(&canon);
    let key = format!("{chain}:{id}");
    let get = |k: &str| qm.get(k).map(|x| x.trim().replace([',', '$'], "")).unwrap_or_default();
    let amt: f64 = get("amount").parse().ok().filter(|a: &f64| *a > 0.0 && *a < 1e12).unwrap_or(1000.0);
    let days = ["7", "30", "90", "365"].into_iter().find(|d| *d == get("days")).unwrap_or("30");
    // The own range of a staked pool is read from the chain, so only when it is asked for.
    let asked = qm.contains_key("range") || get("own") == "1";
    let own = async { if asked { Some(aero_page::one(&app, &key, &get("range"), amt).await) } else { None } };
    let (d, sim, link, own) = futures::join!(
        api(&app, "pool_details", args(&[("pool", json!(key))])),
        api_uncounted(&app, "lp_range_sim", args(&[("pool", json!(key)), ("amountUsd", json!(amt)), ("days", json!(days.parse::<f64>().unwrap_or(30.0)))])),
        api_uncounted(&app, "add_liquidity_link", args(&[("pool", json!(key)), ("amountUsd", json!(amt))])),
        own,
    );
    pg.tools.extend(["pool_details", "lp_range_sim", "add_liquidity_link"]);
    let d = match d {
        Ok(d) => d,
        Err(e) => {
            pg.noindex = true;
            // An Aero pool too small for the list may still have its staking measured.
            let body = match aero_page::one(&app, &key, &get("range"), amt).await {
                Ok(h) => return ok(pg.render(&format!(r#"<h1 class="sr">Aero pool</h1><section class="panel cmp">{h}</section>"#)), "no-store"),
                Err(_) => format!(r#"<section class="bar"><h1>Pool not found</h1></section>{}<a class="btn" href="/pools">All pools</a>"#, note(&e, true)),
            };
            return (StatusCode::NOT_FOUND, [("content-type", "text/html; charset=utf-8"), ("cache-control", "no-store")], pg.render(&body)).into_response();
        }
    };
    let (pair, chain_s, dex_s, risk) = (s(&d, "pair"), s(&d, "chain"), shown_dex(s(&d, "dex")), s(&d, "risk"));
    let (tvl, fees) = (usd_v(&d["tvlUsd"]), usd_v(&d["fees24hUsd"]));
    let fee = d["feePct"].as_f64().map(|f| format!("{}% fee", pct_plain(f))).unwrap_or_default();
    let apr = shown_apr(&d).0;
    let title = format!("{pair} ({dex_s} on {chain_s}) {apr} APR, {tvl} TVL");
    let desc = format!("Live {pair} liquidity pool on {dex_s} ({chain_s}, {}): {apr} APR, {tvl} TVL, {fees} 24h fees, Risk Grade {risk}. Simulate LP range earnings and add liquidity in one click.", if fee.is_empty() { "n/a fee" } else { &fee });
    pg.title = &title;
    pg.desc = Some(&desc);
    pg.extra_js = Some(JS);

    let can = d["canAddOnBtb"] == true;
    let add = if can { Some((format!("{canon}/add"), "Add liquidity".to_string())) } else { link.as_ref().ok().and_then(|l| l["link"].as_str()).filter(|l| l.starts_with("https://") && !l.contains("btb.finance")).map(|l| (l.to_string(), format!("Add on {dex_s}"))) };
    let (say, under) = headline(&d);
    let fair = both(&d);
    let can_stake = !fair.is_empty();
    let all = if can_stake { fair } else { d["measured"].as_array().into_iter().flatten().map(|r| (s(r, "range").to_string(), r.clone(), Value::Null)).collect() };
    let top = all.iter().flat_map(|(_, f, k)| [f["aprPct"].as_f64(), k["aprPct"].as_f64()]).flatten().fold(0.0, f64::max);
    let rows: String = all.iter().map(|(n, f, k)| range_row(n, f, k, can_stake, top)).collect();
    // The reasons come as "-5: TVL under $10M"; the points are for programs.
    let reasons: String = d["riskReasons"].as_array().into_iter().flatten().filter_map(|r| r.as_str()).map(|r| {
        let words = r.split_once(": ").filter(|(n, _)| n.chars().any(|c| c.is_ascii_digit()) && n.chars().count() < 6).map_or(r, |x| x.1);
        let mut c = words.chars();
        format!("<li>{}</li>", esc(&c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()))
    }).collect();
    let mut body = format!(
        r##"<section class="bar pph"><div class="ppt">{}<div><h1>{}</h1><p class="muted">{}{} <span class="sep">·</span> {}{} {}</p></div></div><div class="cgo noembed">{}{}</div></section>
<section class="panel cmp pp noembed"><div><h2>{}</h2><p class="muted">{}</p>{}{}</div><aside><div><span class="k">Risk</span><b>{}</b><ul>{}</ul></div><div><span class="k">In the pool</span><b>{tvl}</b></div><div><span class="k">Fees, 24h</span><b>{fees}</b></div></aside></section>"##,
        pair_logos(&d), esc(pair), mini(d["chainLogo"].as_str()), esc(chain_s), mini(d["dexLogo"].as_str()), esc(&dex_s), if fee.is_empty() { String::new() } else { format!(r#"<span class="sep">·</span> {fee}"#) },
        add.map(|(u, w)| format!(r#"<a class="btn go" href="{}">{}</a>"#, esc(&u), esc(&w))).unwrap_or_else(|| r#"<span class="muted">Cannot be added here yet</span>"#.into()),
        if sim.is_ok() { r##"<a class="btn" href="#sim">Simulate</a>"## } else { "" },
        esc(&say), esc(&under),
        d["aprNote"].as_str().map(|n| format!(r#"<p class="warn">{}</p>"#, esc(n))).unwrap_or_default(),
        if rows.is_empty() { String::new() } else { format!("<ol>{rows}</ol>") },
        esc(risk), if reasons.is_empty() { "<li>Nothing found against it</li>".into() } else { reasons },
    );
    if let Ok(sv) = &sim {
        body.push_str(&simulator(sv, amt, days, get("embed") == "1"));
    }
    let own_part = if d["stakedMeasured"].is_object() {
        let shown = match own { Some(Ok(h)) => h, Some(Err(e)) => note(&e, true), None => String::new() };
        format!("{}{shown}", aero_page::form(amt, &get("range")))
    } else { String::new() };
    body.push_str(&more(&d, &chain, &key, &own_part, asked));
    body.push_str(r#"<p class="muted plf noembed">Yearly rates, the average of positions opened in the first two of the 30 days. The past is no promise. Not financial advice.</p>"#);
    ok(pg.render(&body), "public, max-age=60")
}

pub const CSS: &str = "
.pph{display:flex;flex-direction:row;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:12px 24px;padding-bottom:4px}.ppt{display:flex;align-items:center;gap:14px;min-width:0}.ppt h1{font-size:var(--t-title)}.ppt p{display:flex;flex-wrap:wrap;align-items:center;gap:0 5px;margin:2px 0 0;font-size:var(--t-sub)}.ppt .tli{width:36px;height:36px}.pph .cgo{margin:0;align-items:center;font-size:var(--t-foot)}
.pp{display:grid;grid-template-columns:minmax(0,1fr) 260px;gap:40px}.pp h2{font-size:var(--t-title);letter-spacing:var(--tight)}.pp>div>p{margin:6px 0 0;font-size:var(--t-sub)}.pp .warn{color:var(--amber)}
.pp ol,#sim ol{list-style:none;margin:12px 0 0;padding:0}main .cmp :is(li):has(>.rn){grid-template-columns:84px minmax(0,1fr);padding:10px 0}.pp .cb .ct,.pp .cb+.cb .ct{height:16px}.pp .cb>b,.pp .cb+.cb>b{font-size:var(--t-body);font-weight:600;color:var(--text)}.rn{font-size:var(--t-sub);align-self:start;line-height:24px}
.pp aside{display:flex;flex-direction:column;gap:20px}.pp aside b{display:block;margin-top:2px;font-size:var(--t-title2)}.pp aside ul{margin:6px 0 0;padding:0;list-style:none;font-size:var(--t-foot);color:var(--soft)}.pp aside li{display:block;padding:2px 0}
.simh{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:8px 24px}.simh .cmpf{margin:0}#sim{scroll-margin-top:72px}#sim>p{margin:8px 0 0;font-size:var(--t-foot)}#sim .cf{margin-top:4px}
.ppm{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:8px 40px}.ownf{display:flex;flex-wrap:wrap;align-items:center;gap:8px;margin:4px 0 12px}.ownf>span{font-weight:600}.ownf .tb-q{flex:0 0 128px;min-width:0;color:var(--text)}
@media (max-width:900px){.pp{grid-template-columns:minmax(0,1fr);gap:16px}.pp aside{flex-direction:row;flex-wrap:wrap;gap:12px 28px;border-top:1px solid var(--line);padding-top:12px}.pp aside>div:first-child{flex:1 1 100%}.ppm{grid-template-columns:minmax(0,1fr)}}
@media (max-width:640px){.pph .cgo .btn{flex:none}.simh .cmpf{width:100%}main .cmp li:has(>.rn){grid-template-columns:72px minmax(0,1fr);column-gap:8px}main .cmp li:has(>.rn) :is(.cbs,.cf){grid-column:2;margin-top:0}main .cmp li:has(>.rn) .cf{margin-top:4px}main .cmp li:has(>.rn) .cbs{grid-row:1}main .cmp li:has(>.rn) .cb>b{flex-basis:76px}}
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fees_and_staked_side_by_side() {
        let r = |n: &str, a: Value| json!({ "range": n, "aprPct": a, "unstakedFeeAprPct": 47.0, "inRangePct": 40.0, "netPct": 1.53 });
        let mut d = json!({ "measured": [{ "range": "±5%", "aprPct": 99.8 }], "realApr": { "aprPct": 99.8, "range": "±5%", "days": 30 },
            "stakedMeasured": { "answer": { "better": "stake", "stakedAprPct": 94.0, "feeAprPct": 47.0, "range": "±5%" }, "ranges": [r("±5%", json!(94.0)), r("±10%", Value::Null)] } });
        let l = both(&d);
        let h = range_row(&l[0].0, &l[0].1, &l[0].2, true, 94.0);
        assert!(h.contains(r#"class="best" style="left:0.00%;width:100.00%""#) && h.contains("width:50.00%") && h.contains("47.0%") && h.contains("Staked against holding +1.5%"), "{h}");
        let h = range_row(&l[1].0, &l[1].1, &l[1].2, true, 94.0);
        assert!(h.contains("Not certain") && !h.contains("0.00%</b>"), "an unknown rate is never a number: {h}");
        assert_eq!(headline(&d).0, "Staking paid more: 94.0% a year, fees 47.0%");
        d["stakedMeasured"]["ranges"] = json!([r("±5%", Value::Null)]);
        assert!(both(&d).is_empty() && !headline(&d).0.contains("taking"), "no fair figure, no answer");
        assert!(headline(&json!({ "aprPct": 26.0 })).1.contains("estimate"));
    }

    #[test]
    fn a_loss_is_left_of_zero() {
        let h = simulator(&json!({ "ranges": [{ "range": "±2%", "netVsHoldUsd": -10.0, "feesUsd": 5 }, { "range": "±20%", "netVsHoldUsd": 30.0, "feesUsd": 40 }] }), 500.0, "90", false);
        assert!(h.contains(r#"class="neg" style="left:0.00%;width:25.00%""#) && h.contains("-$10.00") && h.contains("For: 90 days") && h.contains(r#"value="500""#), "{h}");
    }
}
