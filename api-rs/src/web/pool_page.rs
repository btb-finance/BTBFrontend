//! `/pools/{chain}/{id}`, one pool: what ranges of it really earned and its risk, then "Try your amount" (`lp_range_sim`),
//! and the rest behind one "Show more", with an own range of a staked Aero pool (`staked_yield`).

use super::*;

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

/// One range on one line: how long the price stayed inside, what it did against holding, and the yearly rate.
fn range_row(name: &str, fees: &Value, staked: &Value, can_stake: bool) -> String {
    let rate = |v: String, label: &str| format!(r#"<span class="rv"><b>{v}</b>{}</span>"#, if label.is_empty() { String::new() } else { format!("<small>{label}</small>") });
    let rates = if can_stake { rate(pct(&fees["aprPct"]), "Fees") + &rate(if staked["aprPct"].is_null() { UNSURE.to_string() } else { pct(&staked["aprPct"]) }, "Staked") } else { rate(pct(&fees["aprPct"]), "") };
    let hold = if can_stake { signed(&staked["netPct"]).map(|x| format!("Staked against holding {x}")) } else { signed(&fees["netPct"]).map(|x| format!("Against holding {x}")) };
    format!(
        r#"<li class="rr"><div><b>{}</b><small>In range {}{}</small></div>{rates}</li>"#,
        esc(name), pct(&fees["inRangePct"]), hold.map(|h| format!(", {}", h.to_lowercase())).unwrap_or_default()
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

/// One line of a grouped list.
fn line(k: &str, v: &str, sub: &str) -> String {
    format!(r#"<div><span>{k}{}</span><b>{}</b></div>"#, if sub.is_empty() { String::new() } else { format!("<small>{sub}</small>") }, esc(v))
}

/// "Try your amount": pick the days and a range, and one answer stands below with everything behind it.
/// Every number is the tool's own; a range only shows its own part.
fn simulator(sv: &Value, first: &str, amount: f64, days: &str, embed: bool) -> String {
    let list = sv["ranges"].as_array().cloned().unwrap_or_default();
    let on = list.iter().position(|r| s(r, "range") == first).unwrap_or(0);
    let short = |x: f64| where_page::money(x).trim_end_matches(".00").to_string();
    let when = match days { "365" => "a year".to_string(), d => format!("{d} days") };
    let (mut tabs, mut panes, mut css) = (String::new(), String::new(), String::new());
    for (i, r) in list.iter().enumerate() {
        let name = s(r, "range");
        tabs.push_str(&format!(r#"<label class="tbp"><input type="radio" class="sr" name="sr" id="sr{i}" value="{0}"{1}>{2}</label>"#, esc(name), if i == on { " checked" } else { "" }, if name == "full range" { "Full".to_string() } else { esc(name) }));
        css.push_str(&format!("#sim:has(#sr{i}:checked) .sp{i}{{display:block}}"));
        let n = r["netVsHoldUsd"].as_f64();
        let (big, say) = match n {
            Some(n) if n < 0.0 => (short(n), format!("less than just holding, after {when}")),
            Some(n) => (short(n), format!("more than just holding, after {when}")),
            None => ("Not known".into(), String::new()),
        };
        let real = sv["measured"].as_array().into_iter().flatten().find(|m| s(m, "range") == name).and_then(|m| Some(line(&format!("Last {} days for real", pct_plain(m["days"].as_f64()?)), &signed(&m["netPct"])?, &format!("against holding, in range {}", pct(&m["inRangePct"]))))).unwrap_or_default();
        let moves: String = r["lossAtMoves"].as_array().into_iter().flatten().filter_map(|m| {
            let by = m["priceMovePct"].as_f64()?;
            (by.abs() >= 10.0).then(|| format!(r#"<div><span>{by:+.0}%</span><b>{}</b></div>"#, signed(&m["vsHoldPct"]).unwrap_or_default()))
        }).collect();
        panes.push_str(&format!(
            r#"<div class="sp sp{i}"><p class="sbig{}">{big}</p><p class="ssay">{say}</p><div class="glist">{}{}{}{}{real}</div><h3>If the price moves</h3><div class="smv">{moves}</div><p class="snote">Your result against holding, before fees.</p></div>"#,
            if n.unwrap_or(0.0) < 0.0 { " neg" } else { "" },
            line("Fees you earn", usd_v(&r["feesUsd"]).trim_end_matches(".00"), ""),
            line("Loss from price moves", &signed(&r["impermanentLossAtTypicalMovePct"]).unwrap_or_default(), ""),
            line("Time in range", &pct(&r["timeInRangePct"]), ""),
            line("Times you move the range", &pct_plain(r["expectedRebalances"].as_f64().unwrap_or(0.0).round()), "gas not counted"),
        ));
    }
    let times: String = [("7", "7 days"), ("30", "30 days"), ("90", "90 days"), ("365", "1 year")].iter().map(|(v, n)| format!(r#"<label class="tbp"><input type="radio" class="sr" name="days" value="{v}"{}>{n}</label>"#, if *v == days { " checked" } else { "" })).collect();
    format!(
        r##"<section class="simx" id="sim"><style>.sp{{display:none}}{css}</style><h2>Try your amount</h2><form action="#sim" id="simf">{}<label class="samt"><span>$</span><input name="amount" id="sima" inputmode="decimal" autocomplete="off" aria-label="Amount in dollars" value="{}"></label><div class="trk1" role="radiogroup" aria-label="For how long">{times}</div></form><h3>Price range</h3><div class="trk1" role="radiogroup" aria-label="Price range">{tabs}</div>{panes}<p class="snote">An estimate, from {}% price moves a day.</p></section>"##,
        if embed { r#"<input type="hidden" name="embed" value="1">"# } else { "" }, pct_plain(amount), sv["dailyVolatilityPct"]
    )
}

/// The pool in numbers and its tokens (taxes and warnings arrive a moment later): the rest of the answer in the sheet.
fn facts(d: &Value, chain: &str) -> String {
    let why: Vec<String> = reasons(d);
    let list = d["tokens"].as_array().cloned().unwrap_or_default();
    let join = |k: &str| list.iter().take(4).map(|t| urlenc(s(t, k))).collect::<Vec<_>>().join(",");
    format!(
        r#"<div class="simx onlyembed"><h3>The pool</h3><div class="glist">{}{}{}{}{}</div></div><div class="simx"><h3>The tokens</h3><div id="simtok" data-u="/simulate/data?chain={}&amp;t={}&amp;n={}" aria-live="polite"><div class="skel" style="height:200px"></div></div></div>"#,
        line("Trading volume, 24h", &usd_v(&d["volume24hUsd"]), ""),
        line("Fees, 24h", &usd_v(&d["fees24hUsd"]), ""),
        line("In the pool", &usd_v(&d["tvlUsd"]), ""),
        line("APR", &shown_apr(d).0, ""),
        line("Risk grade", s(d, "risk"), &why.join(". ")),
        esc(&urlenc(chain)), esc(&join("address")), esc(&join("symbol"))
    )
}

/// The reasons come as "-5: TVL under $10M"; the points are for programs.
fn reasons(d: &Value) -> Vec<String> {
    d["riskReasons"].as_array().into_iter().flatten().filter_map(|r| r.as_str()).map(|r| {
        let words = r.split_once(": ").filter(|(n, _)| n.chars().any(|c| c.is_ascii_digit()) && n.chars().count() < 6).map_or(r, |x| x.1);
        let mut c = words.chars();
        esc(&c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default())
    }).collect()
}

/// `/simulate/data`: taxes, the sale test and warnings of a pool's tokens, side by side.
pub async fn tokens(State(app): State<App>, Query(qm): Q) -> Response {
    let chain = q(&qm, "chain").to_string();
    let names: Vec<String> = q(&qm, "n").split(',').map(String::from).collect();
    let list: Vec<(String, String)> = q(&qm, "t").split(',').filter(|a| !a.is_empty() && a.len() <= 80).take(4).enumerate().map(|(i, a)| (a.to_string(), names.get(i).cloned().unwrap_or_default())).collect();
    type Check<'a> = std::pin::Pin<Box<dyn Future<Output = Result<Value, String>> + Send + 'a>>;
    let jobs: Vec<Check> = list.iter().map(|(a, _)| Box::pin(token_check(&app.http, &chain, a)) as Check).collect();
    let got = futures::future::join_all(jobs).await;
    super::swap_page::fragment(token_table(&chain, &list, &got))
}

/// The same check as the `quick_token_check` tool, called straight: through the tool list each job would carry every
/// other tool with it, and the build takes minutes longer.
async fn token_check(http: &reqwest::Client, chain: &str, token: &str) -> Result<Value, String> {
    if native(token) { return Ok(Value::Null); }
    if chain.eq_ignore_ascii_case("solana") { return crate::jup::token_check(token, http).await.map_err(|e| e.0); }
    let ask = args(&[("chain", json!(chain)), ("token", json!(token))]);
    if let Ok(v) = crate::lite::quick_token_check(&ask, http).await { return Ok(v); }
    // The free check refuses now and then when asked for several tokens at once: ask it once more.
    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    crate::lite::quick_token_check(&ask, http).await.map_err(|e| e.0)
}

fn native(a: &str) -> bool {
    a.eq_ignore_ascii_case("0x0000000000000000000000000000000000000000") || a.eq_ignore_ascii_case("0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee")
}

/// What was not read says so and never looks safe.
fn token_table(chain: &str, list: &[(String, String)], got: &[Result<Value, String>]) -> String {
    let all: Vec<(&(String, String), &Value)> = list.iter().zip(got).map(|(t, r)| (t, r.as_ref().unwrap_or(&Value::Null))).collect();
    let row = |label: &str, f: &dyn Fn(&Value) -> Option<(String, bool)>| {
        let cells: String = all.iter().map(|((a, _), v)| match f(v) {
            Some((x, bad)) => format!(r#"<td class="{}">{}</td>"#, if bad { "neg" } else { "" }, esc(&x)),
            None if native(a) => "<td>None</td>".into(),
            None => r#"<td class="muted">Not known</td>"#.into(),
        }).collect();
        format!("<tr><th>{label}</th>{cells}</tr>")
    };
    let tax = |k: &'static str| move |v: &Value| v[k].as_f64().map(|x| (format!("{}%", pct_plain(x)), x > 0.0));
    let head: String = all.iter().map(|((a, n), v)| {
        let name = if n.is_empty() { s(v, "symbol") } else { n.as_str() };
        if native(a) { format!("<th>{}</th>", esc(name)) } else { format!(r#"<th><a href="/scan?chain={}&amp;token={}">{}</a></th>"#, esc(&urlenc(chain)), esc(&urlenc(a)), esc(name)) }
    }).collect();
    let sold = |v: &Value| match (v["honeypot"].as_bool(), v["saleTest"]["couldBeSold"].as_bool()) {
        (Some(true), _) | (_, Some(false)) => Some(("No".to_string(), true)),
        (_, Some(true)) | (Some(false), _) => Some(("Yes".to_string(), false)),
        _ => None,
    };
    let flags: String = all.iter().flat_map(|((_, n), v)| v["flags"].as_array().into_iter().flatten().filter_map(|f| f.as_str()).map(move |f| format!("<li>{}: {}</li>", esc(n), esc(f)))).collect();
    // A coin of the network itself can always be sold.
    let can: String = all.iter().map(|((a, _), v)| if native(a) { "<td>Yes</td>".into() } else { match sold(v) { Some((x, bad)) => format!(r#"<td class="{}">{x}</td>"#, if bad { "neg" } else { "" }), None => r#"<td class="muted">Not known</td>"#.into() } }).collect();
    let holders: String = all.iter().map(|((a, _), v)| match v["holders"].as_u64() { Some(n) => format!("<td>{}</td>", thousands(n)), None if native(a) => "<td>Everyone</td>".into(), None => r#"<td class="muted">Not known</td>"#.into() }).collect();
    format!(
        r#"<div class="glist stk1"><table class="asis"><thead><tr><th></th>{head}</tr></thead><tbody>{}{}<tr><th>Can be sold</th>{can}</tr><tr><th>Holders</th>{holders}</tr></tbody></table></div>{}"#,
        row("Buy tax", &tax("buyTaxPct")), row("Sell tax", &tax("sellTaxPct")),
        if flags.is_empty() { String::new() } else { format!(r#"<ul class="sfl">{flags}</ul>"#) }
    )
}

/// The page's script: the reward for a simulation (decided by the server, only for a connected wallet).
const JS: &str = r##"(()=>{const tk=document.getElementById('simtok');if(tk)fetch(tk.dataset.u,{credentials:'same-origin'}).then(r=>{if(!r.ok)throw 0;return r.text()}).then(h=>{tk.innerHTML=h}).catch(()=>{tk.innerHTML='<p class="snote">The token check did not load.</p>'});
const xp=()=>{if(/(?:^|; )btb_wallet=0x/.test(document.cookie))fetch('/simulate/xp',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({chain:location.pathname.split('/')[2]})}).catch(()=>{})};
if(/[?&]amount=/.test(location.search))xp();
let n=0;const run=()=>{const f=document.getElementById('simf'),b=document.getElementById('sim'),me=++n,keep=(b.querySelector('[name=sr]:checked')||{}).value,u=location.pathname+'?'+new URLSearchParams(new FormData(f));b.classList.add('load');
fetch(u,{credentials:'same-origin'}).then(r=>{if(!r.ok)throw 0;return r.text()}).then(t=>{if(me!==n)return;const x=new DOMParser().parseFromString(t,'text/html').getElementById('sim');if(!x)throw 0;x.querySelectorAll('[name=sr]').forEach(i=>{if(i.value===keep)i.checked=true});b.replaceWith(x);bind();xp()}).catch(()=>{if(me===n)location.href=u})};
const bind=()=>{const f=document.getElementById('simf');if(!f)return;f.addEventListener('submit',e=>{e.preventDefault();document.activeElement&&document.activeElement.blur();run()});f.addEventListener('change',run)};bind()})();"##;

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
    let rows: String = all.iter().map(|(n, f, k)| range_row(n, f, k, can_stake)).collect();
    let why: String = reasons(&d).iter().map(|r| format!("<li>{r}</li>")).collect();
    let mut body = format!(
        r##"<section class="bar pph"><div class="ppt">{}<div><h1>{}</h1><p class="muted">{}{} <span class="sep">·</span> {}{} {}</p></div></div><div class="cgo noembed">{}{}</div></section>
<section class="panel cmp pp noembed"><div><h2>{}</h2><p class="muted">{}</p>{}{}</div><aside><div><span class="k">Risk</span><b>{}</b><ul>{}</ul></div><div><span class="k">In the pool</span><b>{tvl}</b></div><div><span class="k">Fees, 24h</span><b>{fees}</b></div></aside></section>"##,
        pair_logos(&d), esc(pair), mini(d["chainLogo"].as_str()), esc(chain_s), mini(d["dexLogo"].as_str()), esc(&dex_s), if fee.is_empty() { String::new() } else { format!(r#"<span class="sep">·</span> {fee}"#) },
        add.clone().map(|(u, w)| format!(r#"<a class="btn go" href="{}">{}</a>"#, esc(&u), esc(&w))).unwrap_or_else(|| r#"<span class="muted">Cannot be added here yet</span>"#.into()),
        if sim.is_ok() { r##"<a class="btn" href="#sim">Simulate</a>"## } else { "" },
        esc(&say), esc(&under),
        d["aprNote"].as_str().map(|n| format!(r#"<p class="warn">{}</p>"#, esc(n))).unwrap_or_default(),
        if rows.is_empty() { String::new() } else { format!("<ol>{rows}</ol>") },
        esc(risk), if why.is_empty() { "<li>Nothing found against it</li>".into() } else { why },
    );
    if let Ok(sv) = &sim {
        body.push_str(&simulator(sv, s(shown_real(&d), "range"), amt, days, get("embed") == "1"));
    }
    body.push_str(&facts(&d, &chain));
    if let Some((u, w)) = add {
        body.push_str(&format!(r#"<div class="sadd onlyembed"><a class="btn go" href="{}">{}</a></div>"#, esc(&u), esc(&w)));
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
.pp ol{list-style:none;margin:14px 0 0;padding:0}main .cmp li.rr.rr{display:flex;align-items:center;gap:20px;min-height:58px;padding:8px 0;border:0;border-top:.5px solid var(--sep)}.rr:first-child{border-top:0!important}.rr>div{flex:1;min-width:0}.rr b{font-size:var(--t-body);font-weight:600}.rr small{display:block;font-size:var(--t-foot);color:var(--mute);font-weight:400}.rv{text-align:right;font-variant-numeric:tabular-nums}
.pp aside{display:flex;flex-direction:column;gap:20px}.pp aside b{display:block;margin-top:2px;font-size:var(--t-title2)}.pp aside ul{margin:6px 0 0;padding:0;list-style:none;font-size:var(--t-foot);color:var(--soft)}.pp aside li{display:block;padding:2px 0}
.simx{max-width:720px;margin:28px 0 0;scroll-margin-top:72px}.simx.simx h2{margin:0 0 14px;font-size:var(--t-title2)}.simx.simx h3{margin:26px 0 8px;font-size:var(--t-foot);font-weight:400;color:var(--mute)}.simx.load .sp{opacity:.45;transition:opacity .15s .15s}
.samt{display:flex;align-items:baseline;gap:4px;padding:12px 18px;border-radius:var(--r);background:var(--card);font-size:var(--t-title);font-weight:600}.samt span{color:var(--mute)}.samt input{flex:1;min-width:0;width:100%;height:44px;padding:0;border:0!important;outline:0;background:none!important;box-shadow:none!important;color:var(--text);font:inherit;font-variant-numeric:tabular-nums}.simx form .trk1{margin-top:10px}
.trk1{position:relative;display:flex;padding:3px;border-radius:999px;background:var(--fill);overflow-x:auto;scrollbar-width:none}.trk1.trk1 .tbp{flex:1 0 auto;justify-content:center;height:calc(var(--ctl) - 6px);padding:0 9px;background:none;color:var(--text);font-weight:400;white-space:nowrap;cursor:pointer}.trk1.trk1 .tbp:has(:checked){background:var(--seg);font-weight:600;box-shadow:0 1px 4px rgba(0,0,0,.13)}.trk1 .tbp:has(:focus-visible){outline:2px solid var(--blue)}
.simx .sbig{margin:26px 0 0;text-align:center;font-size:clamp(44px,8vw,60px);font-weight:600;letter-spacing:var(--tight);line-height:1.05;font-variant-numeric:tabular-nums}.simx .ssay{margin:6px 0 22px;text-align:center;color:var(--soft);font-size:var(--t-body)}.simx .neg{color:var(--red)}.simx .snote{margin:10px 0 0;color:var(--mute);font-size:var(--t-foot)}
.glist{border-radius:var(--r);background:var(--card);overflow:hidden}.glist>div{display:flex;align-items:center;justify-content:space-between;gap:20px;min-height:48px;margin:0 18px;padding:8px 0;box-sizing:border-box;border-top:.5px solid var(--sep);font-size:var(--t-body)}.glist>div:first-child{border-top:0}.glist b{flex:none;font-weight:600;font-variant-numeric:tabular-nums}.glist small{display:block;margin-top:1px;color:var(--mute);font-size:var(--t-foot);line-height:1.35}
.smv{display:grid;grid-template-columns:repeat(6,minmax(0,1fr));gap:1px;border-radius:var(--r);overflow:hidden;background:var(--sep)}.smv>div{padding:12px 4px;background:var(--card);text-align:center}.smv span{display:block;color:var(--mute);font-size:var(--t-foot)}.smv b{display:block;margin-top:2px;font-size:var(--t-sub);font-weight:600;font-variant-numeric:tabular-nums}
.stk1.stk1 table{width:100%;border-collapse:collapse;background:none}.stk1.stk1 :is(th,td){position:static;height:46px;padding:0 18px;border:0;border-top:.5px solid var(--sep);background:none;text-align:right;font-size:var(--t-body);font-weight:600;color:var(--text);font-variant-numeric:tabular-nums;white-space:nowrap}.stk1.stk1 th:first-child{text-align:left;font-weight:400}.stk1.stk1 thead th{border-top:0;color:var(--mute)}.stk1 thead a{color:var(--blue)}.stk1.stk1 td.neg{color:var(--red)}.stk1.stk1 td.muted{font-weight:400;color:var(--mute)}
.sfl{margin:10px 0 0;padding:0;list-style:none;color:var(--amber);font-size:var(--t-foot)}.sfl li{padding:2px 0}html:not(.embed) .onlyembed{display:none}.sadd{position:sticky;bottom:0;margin:20px calc(var(--pad)*-1) 0;padding:12px var(--pad) calc(12px + env(safe-area-inset-bottom));background:var(--bg)}.sadd .btn{display:flex;width:100%;height:var(--ctl-l)}html.embed .simx{max-width:none;margin-top:18px}html.embed .simx#sim h2{display:none}
.ppm{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:8px 40px}.ownf{display:flex;flex-wrap:wrap;align-items:center;gap:8px;margin:4px 0 12px}.ownf>span{font-weight:600}.ownf .tb-q{flex:0 0 128px;min-width:0;color:var(--text)}
@media (max-width:900px){.pp{grid-template-columns:minmax(0,1fr);gap:16px}.pp aside{flex-direction:row;flex-wrap:wrap;gap:12px 28px;border-top:1px solid var(--line);padding-top:12px}.pp aside>div:first-child{flex:1 1 100%}.ppm{grid-template-columns:minmax(0,1fr)}}
@media (max-width:640px){.pph .cgo .btn{flex:none}.smv{grid-template-columns:repeat(3,minmax(0,1fr))}.stk1.stk1 :is(th,td){padding:0 14px}.rr{gap:12px!important}}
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
        let h = range_row(&l[0].0, &l[0].1, &l[0].2, true);
        assert!(h.contains("94.0%") && h.contains("47.0%") && h.contains("staked against holding +1.5%"), "{h}");
        let h = range_row(&l[1].0, &l[1].1, &l[1].2, true);
        assert!(h.contains("Not certain") && !h.contains("<b>0.00%"), "an unknown rate is never a number: {h}");
        assert_eq!(headline(&d).0, "Staking paid more: 94.0% a year, fees 47.0%");
        d["stakedMeasured"]["ranges"] = json!([r("±5%", Value::Null)]);
        assert!(both(&d).is_empty() && !headline(&d).0.contains("taking"), "no fair figure, no answer");
        assert!(headline(&json!({ "aprPct": 26.0 })).1.contains("estimate"));
    }

    #[test]
    fn each_range_has_its_own_answer() {
        let h = simulator(&json!({ "ranges": [{ "range": "±2%", "netVsHoldUsd": -10.0, "feesUsd": 5 }, { "range": "±5%", "netVsHoldUsd": 30.0, "feesUsd": 40, "lossAtMoves": [{ "priceMovePct": -20, "vsHoldPct": -10 }] }],
            "measured": [{ "range": "±5%", "days": 30.0, "netPct": 0.08, "inRangePct": 22.0 }] }), "±5%", 500.0, "90", false);
        assert!(h.contains(r#"class="sbig neg">-$10</p><p class="ssay">less than just holding, after 90 days"#) && h.contains("more than just holding"), "{h}");
        assert!(h.contains(r#"value="±5%" checked"#) && h.contains(r#"value="90" checked"#) && h.contains(r#"value="500""#), "{h}");
        assert!(h.contains("<span>-20%</span><b>-10%</b>") && h.contains("Last 30 days for real") && h.contains("+0.1%"), "{h}");
    }

    #[test]
    fn a_token_that_was_not_read_never_looks_safe() {
        let zero = "0x0000000000000000000000000000000000000000".to_string();
        let list = [(zero, "ETH".to_string()), ("0xa".into(), "BAD".into()), ("0xb".into(), "GONE".into())];
        let h = token_table("base", &list, &[Ok(Value::Null), Ok(json!({ "buyTaxPct": 0, "sellTaxPct": 99, "honeypot": true, "holders": 1200, "flags": ["owner can mint more"] })), Err("down".into())]);
        assert!(h.contains(r#"<td class="neg">99%</td>"#) && h.contains(r#"<td>Yes</td><td class="neg">No</td><td class="muted">Not known</td>"#), "{h}");
        assert!(h.contains("BAD: owner can mint more") && h.contains("1,200") && !h.contains("token=0x0000"), "{h}");
    }
}
