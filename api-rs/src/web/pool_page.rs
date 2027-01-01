//! `/pools/{chain}/{id}`, one pool, around one question: what happens to money put here. The amount, the range and the
//! days are one tool (`lp_range_sim`). First what that range really did over the last days, then, named as such, the
//! estimate for other days or where nothing was measured. The pool's facts stand beside it, the rest is behind
//! "Show more", with an own range of a staked Aero pool (`staked_yield`).

use super::*;

/// Dollars without a sign, cents only where they matter.
fn dollars(x: f64) -> String {
    let x = x.abs();
    if x >= 1000.0 { format!("${}", thousands(x.round() as u64)) } else { format!("${x:.2}").trim_end_matches(".00").to_string() }
}

/// A share with one decimal at most and its sign.
fn signed(v: &Value) -> Option<String> {
    v.as_f64().map(|x| (x * 10.0).round() / 10.0).map(|x| format!("{}{}%", if x > 0.0 { "+" } else { "" }, pct_plain(x)))
}

/// "$4 ahead of just holding the two coins".
fn against(v: &Value) -> Option<String> {
    let x = v.as_f64()?;
    Some(match x {
        x if x.abs() < 0.005 => "level with just holding the two coins".into(),
        x if x > 0.0 => format!(r#"<span class="pos">{} ahead</span> of just holding the two coins"#, dollars(x)),
        x => format!(r#"<span class="neg">{} behind</span> just holding the two coins"#, dollars(x)),
    })
}

/// The three parts of a result: what came in, what the price took, and how long the money worked.
fn parts(earned: (&str, &Value, String), moves: &Value, inside: &Value) -> String {
    let money = |v: &Value| v.as_f64().map_or("Not known".to_string(), |x| format!("{}{}", if x > 0.0 { "+" } else if x < 0.0 { "-" } else { "" }, dollars(x)));
    let one = |k: &str, v: String, sub: &str| format!("<div><dt>{k}</dt><dd>{v}</dd><small>{sub}</small></div>");
    let time = inside.as_f64().map_or("Not known".to_string(), |x| format!("{}%", pct_plain((x * 10.0).round() / 10.0)));
    format!(r#"<dl class="p3">{}{}{}</dl>"#, one(earned.0, money(earned.1), &earned.2), one("Price moves", money(moves), "against just holding"), one("In the range", time, "of the time, earning"))
}

/// What a range really did with the amount. None when it was not measured, or gives no dollars for this amount.
fn real_answer(r: &Value, amount: f64) -> Option<String> {
    let days = r["days"].as_f64()?;
    let staked = r.get("unstakedFeeAprPct").is_some();
    // Of a pool with staking the way that paid more leads, and the other one is said too.
    let stake = staked && r["earnedUsd"].is_number() && r["unstakedFeesUsd"].as_f64().is_none_or(|f| r["earnedUsd"].as_f64().unwrap_or(0.0) >= f);
    let (got, net, apr) = if staked && !stake { (&r["unstakedFeesUsd"], &r["unstakedVsHoldUsd"], &r["unstakedFeeAprPct"]) } else { (&r["earnedUsd"], &r["vsHoldUsd"], &r["aprPct"]) };
    let earned = got.as_f64()?;
    let what = if stake { "in AERO, staked," } else if staked { "in fees, not staked," } else { "in fees" };
    let other = match (staked, stake) {
        (false, _) => String::new(),
        (_, true) => match r["unstakedFeesUsd"].as_f64() { Some(f) => format!("Not staked it earned {} in fees{}.", dollars(f), against(&r["unstakedVsHoldUsd"]).map(|a| format!(", {a}")).unwrap_or_default()), None => "Not staked: not certain.".into() },
        _ => match r["earnedUsd"].as_f64() { Some(f) => format!("Staked it earned {} in AERO{}.", dollars(f), against(&r["vsHoldUsd"]).map(|a| format!(", {a}")).unwrap_or_default()), None => "Staked: not certain.".into() },
    };
    Some(format!(
        r#"<p class="pl">What really happened, last {days:.0} days</p><h2>{} earned {} {what}{}.</h2>{}{}"#,
        dollars(amount), dollars(earned), against(net).map(|a| format!(" and ended {a}")).unwrap_or_default(),
        if other.is_empty() { other } else { format!(r#"<p class="po">{other}</p>"#) },
        parts((if stake { "AERO" } else { "Fees" }, got, format!("{} a year", pct(apr))), &r["priceMovesUsd"], &r["inRangePct"])
    ))
}

/// How the price moved with the range as a band. The range is drawn where the measured positions were opened.
fn chart(h: &Value, r: &Value, tokens: &Value) -> Option<String> {
    let mut list: Vec<f64> = h["changePct"].as_array()?.iter().filter_map(Value::as_f64).collect();
    if list.len() < 2 { return None; }
    let wide = r["range"].as_str()?.trim_start_matches('±').trim_end_matches('%').parse::<f64>().ok();
    let mut band = wide.map(|w| (-w, w));
    // The chain orders the two coins by address and prices the first in the second. A dollar coin is never the one priced.
    let coin = |i: usize| (s(&tokens[i], "address").to_lowercase(), s(&tokens[i], "symbol").to_string());
    let (mut a, mut b) = (coin(0), coin(1));
    if a.0.is_empty() || b.0.is_empty() { return None; }
    if a.0 > b.0 { std::mem::swap(&mut a, &mut b); }
    if crate::pools::is_usd_stable(&a.1) && !crate::pools::is_usd_stable(&b.1) {
        let turn = |x: f64| (1.0 / (1.0 + x / 100.0) - 1.0) * 100.0;
        list.iter_mut().for_each(|x| *x = turn(*x));
        band = band.map(|(lo, hi)| (turn(hi), turn(lo)));
        std::mem::swap(&mut a, &mut b);
    }
    let (mut lo, mut hi) = list.iter().fold(band.unwrap_or((f64::MAX, f64::MIN)), |(l, h), x| (l.min(*x), h.max(*x)));
    let room = ((hi - lo) * 0.16).max(0.02);
    (lo, hi) = (lo - room, hi + room);
    let y = |v: f64| (hi - v) / (hi - lo) * 100.0;
    let line: String = list.iter().enumerate().map(|(i, v)| format!("{}{:.1} {:.2}", if i == 0 { "M" } else { "L" }, i as f64 / (list.len() - 1) as f64 * 600.0, y(*v))).collect();
    let share = |x: f64| signed(&json!(if x.abs() < 1.0 { x } else { (x * 10.0).round() / 10.0 })).unwrap_or_default();
    let (top, low) = band.map_or((0.0, 100.0), |(l, h)| (y(h), y(l)));
    let id = format!("cp{}", wide.map_or(100.0, |w| w * 10.0));
    let edges = band.map(|(l, h)| format!(r#"<span style="bottom:{:.2}%">{}</span><span style="top:{low:.2}%">{}</span>"#, 100.0 - top, share(h), share(l))).unwrap_or_default();
    let day = |k: &str| h[k].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|t| t.format("%-d %b").to_string()).unwrap_or_default();
    let key = if band.is_some() { r#"<span class="k1">Inside the range, earning</span><span class="k2">Outside, earning nothing</span>"# } else { r#"<span class="k1">The full range earns at every price</span>"# };
    let (a, b, tall, end) = (esc(&a.1), esc(&b.1), low - top, share(*list.last()?));
    let (from, to, days) = (day("from"), day("to"), h["days"].as_f64().unwrap_or(0.0).round());
    let words = band.map(|_| format!(" {} of the time inside the range.", pct(&r["inRangePct"]))).unwrap_or_default();
    Some(format!(
        r#"<figure class="pcx"><figcaption>Price of {a} in {b}, {end} in {days} days</figcaption><div class="pcv" role="img" aria-label="The price of {a} in {b} over {days} days, {end} at the end.{words}"><svg viewBox="0 0 600 100" preserveAspectRatio="none" aria-hidden="true"><clipPath id="{id}"><rect x="0" y="{top:.2}" width="600" height="{tall:.2}"/></clipPath><rect class="bd" x="0" y="{top:.2}" width="600" height="{tall:.2}"/><path class="off" d="{line}"/><path class="on" d="{line}" clip-path="url(#{id})"/></svg>{edges}</div><div class="pcd"><span>{from}</span><span>{to}</span></div><p class="pck">{key}</p></figure>"#
    ))
}

/// One line of a grouped list.
fn line(k: &str, v: &str, sub: &str) -> String {
    format!(r#"<div><span>{k}{}</span><b>{}</b></div>"#, if sub.is_empty() { String::new() } else { format!("<small>{sub}</small>") }, esc(v))
}

/// What the range would do if the price went up or down by so much.
fn if_moved(r: &Value) -> String {
    let moves: String = r["lossAtMoves"].as_array().into_iter().flatten().filter_map(|m| {
        let by = m["priceMovePct"].as_f64()?;
        (by.abs() >= 10.0).then(|| format!(r#"<div><span>{by:+.0}%</span><b>{}</b></div>"#, signed(&m["vsHoldPct"]).unwrap_or_default()))
    }).collect();
    if moves.is_empty() {
        return String::new();
    }
    format!(r#"<h3>If the price moves by this much, against just holding</h3><div class="smv">{moves}</div><p class="snote">Before the fees you earn.</p>"#)
}

fn span_of(days: &str) -> String {
    if days == "365" { "a year".into() } else { format!("{days} days") }
}

/// The tool and its answer. `d` is the pool, `sv` the tool's answer. A range only shows its own part.
fn simulator(d: &Value, sv: &Value, amount: f64, days: &str, embed: bool) -> String {
    let list = sv["ranges"].as_array().cloned().unwrap_or_default();
    let on = first_range(d, &list);
    let when = span_of(days);
    let (mut tabs, mut panes, mut pictures, mut css) = (String::new(), String::new(), String::new(), String::new());
    for (i, r) in list.iter().enumerate() {
        let name = s(r, "range");
        tabs.push_str(&format!(r#"<label class="tbp"><input type="radio" class="sr" name="sr" id="sr{i}" value="{0}"{1}>{2}</label>"#, esc(name), if i == on { " checked" } else { "" }, if name == "full range" { "Full".to_string() } else { esc(name) }));
        css.push_str(&format!(".pdw:has(#sr{i}:checked) .rg{i}{{display:block}}"));
        let row = measured(sv, name);
        let real = row.and_then(|m| real_answer(m, amount));
        let picture = row.filter(|_| real.is_some()).and_then(|m| chart(&sv["priceHistory"], m, &d["tokens"]));
        // A pool whose range moves with the price (Metric) has no daily move to assume.
        let follows = sv["rangeFollowsPrice"] == true;
        let usual = if follows { "The estimate is what the whole pool earned over the last 7 days. Losses from price moves are not in it.".into() } else { format!("The estimate assumes the price moves as it usually does, about {}% a day.", sv["dailyVolatilityPct"]) };
        let (fees, end) = (r["feesUsd"].as_f64().map_or("an unknown amount".into(), dollars), against(&r["netVsHoldUsd"]));
        let body = match &real {
            // The same time is covered: the estimate would only stand against the fact.
            Some(x) if days == "30" && row.is_some_and(|m| m["days"].as_f64().unwrap_or(0.0) >= 25.0) => x.clone(),
            Some(x) => format!(r#"{x}<div class="pe"><p class="pl">Estimate for the next {when}</p><p>About {fees} in fees{}. {usual}</p></div>"#, end.map(|e| format!(", ending {e}")).unwrap_or_default()),
            None => {
                let why = if follows { "The range is set around an oracle's price and moves with it." } else if sv["measuredTooBig"].is_string() { "This amount is a large part of the pool. With it inside everyone would have earned less, so the past gives no figure for it." } else if row.is_some() || d["measured"].is_array() { "What this range really earned is not known yet." } else { "What this pool really earned is not known: BTB measures only the biggest pools it can read." };
                format!(r#"<p class="pl">Estimate for the next {when}, not a real result</p><h2>{} could earn about {fees} in fees{}.</h2><p class="po">{why} {usual}</p>{}"#, dollars(amount), end.map(|e| format!(" and end {e}")).unwrap_or_default(),
                    parts(("Fees", &r["feesUsd"], format!("{} a year", pct(&r["feeAprPct"]))), &r["lossFromPriceMovesUsd"], &r["timeInRangePct"]))
            }
        };
        let rest = picture.unwrap_or_else(|| if_moved(r));
        panes.push_str(&format!(r#"<div class="rg rg{i}">{body}</div>"#));
        pictures.push_str(&format!(r#"<div class="rg rg{i}">{rest}</div>"#));
    }
    let times: String = [("7", "7 days"), ("30", "30 days"), ("90", "90 days"), ("365", "1 year")].iter().map(|(v, n)| format!(r#"<label class="tbp"><input type="radio" class="sr" name="days" value="{v}"{}>{n}</label>"#, if *v == days { " checked" } else { "" })).collect();
    let track = |k: &str, what: &str| format!(r#"<div class="pk"><span>{k}</span><div class="trk1" role="radiogroup" aria-label="{k}">{what}</div></div>"#);
    format!(
        r##"<section class="panel pd" id="sim"><style>.rg{{display:none}}{css}</style><div class="pt"><form action="#sim" id="simf">{}<div class="pk"><span>If you put in</span><label class="samt"><i>$</i><input name="amount" id="sima" inputmode="decimal" autocomplete="off" aria-label="Amount in dollars" value="{}"></label></div>{}</form>{}</div><div class="pa" aria-live="polite">{panes}</div><div class="pa">{pictures}</div></section>"##,
        if embed { r#"<input type="hidden" name="embed" value="1">"# } else { "" }, pct_plain(amount), track("For how long", &times),
        if list.len() > 1 { track("Price range, up and down", &tabs) } else { format!(r#"<div class="pk pk1"><span>Price range</span><b>{}</b><div hidden>{tabs}</div></div>"#, if sv["rangeFollowsPrice"] == true { "Set around an oracle's price. It moves with it." } else { "Every price. This pool has no ranges." }) }
    )
}

/// The measured row of a range: staked and not staked where staking has a fair figure, else the fees.
fn measured<'a>(sv: &'a Value, name: &str) -> Option<&'a Value> {
    let find = |l: &'a Value| l.as_array().into_iter().flatten().find(|m| s(m, "range") == name);
    find(&sv["stakedMeasured"]["ranges"]).filter(|r| r["aprPct"].is_number() || r["unstakedFeeAprPct"].is_number()).or_else(|| find(&sv["measured"]))
}

/// The range that is open first: the one whose APR the lists show, else the second narrowest.
fn first_range(d: &Value, list: &[Value]) -> usize {
    let want = s(shown_real(d), "range");
    list.iter().position(|r| s(r, "range") == want).unwrap_or(usize::from(list.len() > 1))
}

/// The ranges asked for: the ones that are measured, so there is one row of them. A pool without ranges has one.
fn widths(d: &Value, fixed: bool) -> Value {
    if fixed { json!([1000]) } else if d["stablePair"] == true { json!([0.2, 1, 5, 1000]) } else { json!([5, 10, 30, 1000]) }
}

/// The estimate of each range in full: behind "Show more".
fn estimate(sv: &Value, days: &str) -> String {
    let panes: String = sv["ranges"].as_array().into_iter().flatten().enumerate().map(|(i, r)| {
        let name = s(r, "range");
        let drawn = !sv["priceHistory"].is_null() && measured(sv, name).is_some_and(|m| m["earnedUsd"].is_number() || m["unstakedFeesUsd"].is_number());
        format!(
            r#"<div class="rg rg{i}"><h3>Estimate for the next {}, {}</h3><div class="glist">{}{}{}{}</div>{}</div>"#,
            span_of(days), esc(name),
            line("Fees", &r["feesUsd"].as_f64().map_or("Not known".into(), |x| format!("+{}", dollars(x))), ""),
            line("Loss from price moves", &r["lossFromPriceMovesUsd"].as_f64().map_or("Not known".into(), |x| format!("-{}", dollars(x))), "One coin is sold for the other while the price moves, so you hold less of the one that went up."),
            line("Time in the range", &pct(&r["timeInRangePct"]), ""),
            if sv["rangeFollowsPrice"] == true { String::new() } else { line("Times you would move the range", &pct_plain(r["expectedRebalances"].as_f64().unwrap_or(0.0).round()), "Network fees for this are not counted.") },
            if drawn { if_moved(r) } else { String::new() }
        )
    }).collect();
    if sv["rangeFollowsPrice"] == true {
        return format!(r#"<div id="simm">{panes}<p class="snote">What one range earned against another is not known. Real results can be far from it.</p></div>"#);
    }
    format!(r#"<div id="simm">{panes}<p class="snote">An estimate assumes the price moves {}% a day. Real results can be far from it.</p></div>"#, sv["dailyVolatilityPct"])
}

/// The pool in one quiet list.
fn facts(d: &Value, chain: &str) -> String {
    let why: String = reasons(d).iter().map(|r| format!("<li>{r}</li>")).collect();
    let logos = d["tokenLogos"].as_array();
    let coins: String = d["tokens"].as_array().into_iter().flatten().take(4).enumerate().map(|(i, t)| {
        let img = logos.and_then(|l| l.get(i)).and_then(|u| u.as_str());
        format!(r#"<div class="pfc"><span>{}{}</span>{}</div>"#, mini(img), esc(s(t, "symbol")), token_links(chain, s(t, "address"), s(t, "symbol"), ""))
    }).collect();
    let id = s(d, "poolAddressOrId");
    let short = if id.len() > 16 { format!("{}...{}", &id.get(..6).unwrap_or(id), id.get(id.len() - 4..).unwrap_or("")) } else { id.to_string() };
    format!(
        r#"<section class="panel pf" aria-label="About this pool"><div class="pfs"><span>Safety grade<small>A is the safest, E the least</small></span><b>{}</b><ul>{}</ul></div>{}{}{}{}{coins}<div><span>Pool address<small class="mono">{}</small></span><span id="pda" class="sr">{}</span><button type="button" class="btn" data-copy="pda">Copy</button></div></section>"#,
        esc(s(d, "risk")), if why.is_empty() { "<li>Nothing found against it</li>".into() } else { why },
        line("In the pool", &usd_v(&d["tvlUsd"]), ""),
        line("Fees paid, 24 hours", &usd_v(&d["fees24hUsd"]), ""),
        line("Traded, 24 hours", &usd_v(&d["volume24hUsd"]), ""),
        line("Fee on each trade", &d["feePct"].as_f64().map_or("Not known".into(), |f| format!("{}%", pct_plain(f))), ""),
        esc(&short), esc(id)
    )
}

/// The reasons come as "-5: TVL under $10M"; the points are for programs, and the words are made simple here.
pub(super) fn reasons(d: &Value) -> Vec<String> {
    d["riskReasons"].as_array().into_iter().flatten().filter_map(|r| r.as_str()).filter(|r| *r != "no deductions").map(|r| {
        let words = r.split_once(": ").filter(|(n, _)| n.chars().any(|c| c.is_ascii_digit()) && n.chars().count() < 6).map_or(r, |x| x.1);
        let words = if let Some(x) = words.strip_prefix("TVL under ") { format!("less than {} in the pool", x.replace("100k", "100K")) }
            else if words.starts_with("not a stable pair") { "the two prices can move apart, which can cost you".into() }
            else if words.starts_with("a ±5 % range was in range") { words.replace("a ±5 % range was in range only", "the price stayed within 5% only").replace("a ±5 % range was in range", "the price stayed within 5%").replace(" %", "%") }
            else if words.starts_with("APR of ") { words.replacen("APR of", "the latest daily rate,", 1).replacen(" % is", "% a year, is", 1) }
            else if let Some(x) = words.strip_suffix(" is an upgradeable proxy") { format!("the owner of {x} can change its code") }
            else if let Some(x) = words.strip_suffix(" has no safety scan") { format!("{x} was not checked in the last day") }
            else { words.replace("TVL a day", "the pool's size a day") };
        let mut c = words.chars();
        // A coin's name keeps its letters.
        let coin = d["tokens"].as_array().into_iter().flatten().any(|t| words.starts_with(s(t, "symbol")) && !s(t, "symbol").is_empty());
        esc(&if coin { words.clone() } else { c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default() })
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
fetch(u,{credentials:'same-origin'}).then(r=>{if(!r.ok)throw 0;return r.text()}).then(t=>{if(me!==n)return;const D=new DOMParser().parseFromString(t,'text/html'),x=D.getElementById('sim'),y=D.getElementById('simm'),o=document.getElementById('simm');if(!x)throw 0;if(y&&o)o.replaceWith(y);x.querySelectorAll('[name=sr]').forEach(i=>{if(i.value===keep)i.checked=true});b.replaceWith(x);bind();xp()}).catch(()=>{if(me===n)location.href=u})};
const bind=()=>{const f=document.getElementById('simf');if(!f)return;f.addEventListener('submit',e=>{e.preventDefault();document.activeElement&&document.activeElement.blur();run()});f.addEventListener('change',run)};bind()})();"##;

/// The rest: the estimate in full, daily figures, taxes of the coins, an own staked range, for programs.
fn more(d: &Value, sv: Option<&Value>, days: &str, chain: &str, key: &str, own: &str, open: bool) -> String {
    let note = d["aprNote"].as_str().map(|n| format!(r#"<span class="warn">{}</span>"#, esc(n))).unwrap_or_default();
    let mut daily = String::new();
    let shown = |v: &Value| v.as_f64().map(|_| pct(v));
    if d["aprSource"] == "measured" { daily.push_str(&line("Range of 5% moved every day", &pct(&d["aprPct"]), &note)); }
    if let Some(x) = shown(&d["baseAprPct"]) { daily.push_str(&line("From today's volume", &x, if d["aprSource"] == "measured" { "" } else { &note })); }
    if let Some(x) = shown(&d["rewardAprPct"]).filter(|_| d["rewardAprPct"].as_f64() != Some(0.0)) { daily.push_str(&line("Extra rewards", &x, "")); }
    if let Some(c) = signed(&d["apyChange1dPct"]) { daily.push_str(&line("Change since yesterday", &c, "")); }
    let sure = s(d, "aprConfidence");
    if !daily.is_empty() && !sure.is_empty() { daily.push_str(&line("How sure these are", &(sure[..1].to_uppercase() + &sure[1..]), "")); }
    let list = d["tokens"].as_array().cloned().unwrap_or_default();
    let join = |k: &str| list.iter().take(4).map(|t| urlenc(s(t, k))).collect::<Vec<_>>().join(",");
    let ask = format!("Is {} on {} ({}) a good pool for $1,000?", s(d, "pair"), shown_dex(s(d, "dex")), s(d, "chain"));
    let daily = if daily.is_empty() { daily } else { format!(r#"<h3>Yearly rates, as of today</h3><div class="glist">{daily}</div>"#) };
    format!(
        r#"<details class="show" id="own"{}><summary>Show more</summary>{own}<div class="ppm">{}<div>{daily}<h3>The coins</h3><div id="simtok" data-u="/simulate/data?chain={}&amp;t={}&amp;n={}" aria-live="polite"><div class="skel" style="height:200px"></div></div></div></div><div class="cgo noembed"><a class="btn" href="/ask?q={}">Ask BTB</a><a class="btn" href="/try?tool=pool_details&amp;args={}">Data as JSON</a></div><p class="snote">A result is the average of positions opened in the first two of the days and never moved. The past is no promise. Not financial advice.</p></details>"#,
        if open { " open" } else { "" }, sv.map(|v| estimate(v, days)).unwrap_or_default(),
        esc(&urlenc(chain)), esc(&join("address")), esc(&join("symbol")), esc(&urlenc(&ask)), esc(&urlenc(&json!({ "pool": key }).to_string()))
    )
}

pub async fn page(State(app): State<App>, Path((chain, id)): Path<(String, String)>, Query(qm): Q, axum::extract::RawQuery(raw): axum::extract::RawQuery) -> Response {
    if let Some(r) = other_chain_name(&chain, &id, "", raw.as_deref()) {
        return r;
    }
    let canon = crate::pools::page_path(&chain, &id);
    let mut pg = Page::new("Pool", "pools", None);
    pg.canonical = Some(&canon);
    let key = format!("{chain}:{id}");
    let get = |k: &str| qm.get(k).map(|x| x.trim().replace([',', '$'], "")).unwrap_or_default();
    let amt: f64 = get("amount").parse().ok().filter(|a: &f64| *a > 0.0 && *a < 1e12).unwrap_or(1000.0);
    let days = ["7", "30", "90", "365"].into_iter().find(|d| *d == get("days")).unwrap_or("30");
    // The own range of a staked pool is read from the chain, so only when it is asked for.
    let asked = qm.contains_key("range") || get("own") == "1";
    let own = async { if asked { Some(aero_page::one(&app, &key, &get("range"), amt).await) } else { None } };
    // The ranges to ask for depend on the pool, so its sheet is read first; both are answered from memory.
    let d = api(&app, "pool_details", args(&[("pool", json!(key))])).await;
    // Metric's ranges move with the price, and what one width earns is not known: one row says it all.
    let fixed = d.as_ref().is_ok_and(|d| s(d, "liquidityModel") == "AMM" || s(d, "dex") == "Metric");
    let wide = d.as_ref().map(|d| widths(d, fixed)).unwrap_or(Value::Null);
    let (sim, link, own, today) = futures::join!(
        api_uncounted(&app, "lp_range_sim", args(&[("pool", json!(key)), ("amountUsd", json!(amt)), ("days", json!(days.parse::<f64>().unwrap_or(30.0))), ("rangesPct", wide)])),
        api_uncounted(&app, "add_liquidity_link", args(&[("pool", json!(key)), ("amountUsd", json!(amt))])),
        own,
        api_uncounted(&app, "pools_by_key", args(&[("pools", json!([key]))])),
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
    static WITH_FOLLOW: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("{}{JS}", follow_page::BUTTON_JS.as_str()));
    pg.extra_js = Some(WITH_FOLLOW.as_str());

    let can = d["canAddOnBtb"] == true;
    let add = if can { Some((format!("{canon}/add"), "Add liquidity".to_string())) } else { link.as_ref().ok().and_then(|l| l["link"].as_str()).filter(|l| l.starts_with("https://") && !l.contains("btb.finance")).map(|l| (l.to_string(), format!("Add on {dex_s}"))) };
    let own_part = if d["stakedMeasured"].is_object() {
        let shown = match own { Some(Ok(h)) => h, Some(Err(e)) => note(&e, true), None => String::new() };
        format!("{}{shown}", aero_page::form(amt, &get("range")))
    } else { String::new() };
    let tool = match &sim {
        Ok(sv) => simulator(&d, sv, amt, days, get("embed") == "1"),
        Err(e) => format!(r#"<section class="panel pd" id="sim">{}</section>"#, note(e, true)),
    };
    let body = format!(
        r##"<div class="pdw"><section class="bar pph"><div class="ppt">{}<div><h1>{}</h1><p class="muted">{}{} <span class="sep">·</span> {}{} {}</p></div></div><div class="cgo noembed">{}{}</div></section><div class="pdg">{tool}{}</div>{}{}</div>"##,
        pair_logos(&d), esc(pair), mini(d["chainLogo"].as_str()), esc(chain_s), mini(d["dexLogo"].as_str()), esc(&dex_s), if fee.is_empty() { String::new() } else { format!(r#"<span class="sep">·</span> {fee}"#) },
        add.clone().map(|(u, w)| format!(r#"<a class="btn go" href="{}">{}</a>"#, esc(&u), esc(&w))).unwrap_or_else(|| r#"<span class="muted">Cannot be added here yet</span>"#.into()),
        today.as_ref().map(follow_page::button).unwrap_or_default(),
        facts(&d, &chain), more(&d, sim.as_ref().ok(), days, &chain, &key, &own_part, asked),
        add.map(|(u, w)| format!(r#"<div class="sadd onlyembed"><a class="btn go" href="{}">{}</a></div>"#, esc(&u), esc(&w))).unwrap_or_default(),
    );
    let body = body + &ui::answers(&format!("About {pair}"), &answers::pool(&d));
    ok(pg.render(&body), "public, max-age=60")
}

pub const CSS: &str = "
.pph{display:flex;flex-direction:row;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:12px 24px;padding-bottom:4px}.ppt{display:flex;align-items:center;gap:14px;min-width:0}.ppt>div{min-width:0}.ppt h1{font-size:var(--t-title);overflow-wrap:anywhere}.ppt p{display:flex;flex-wrap:wrap;align-items:center;gap:0 5px;margin:2px 0 0;font-size:var(--t-sub)}.ppt .tli{width:36px;height:36px}.pph .cgo{margin:0;align-items:center;font-size:var(--t-foot)}
.pdg{display:grid;grid-template-columns:minmax(0,1fr) 380px;gap:16px;margin-top:10px}section.panel.pd,section.panel.pf{margin:0;padding:20px}.pd{display:flex;flex-direction:column;gap:20px;scroll-margin-top:72px}.pd.load .pa{opacity:.45;transition:opacity .15s .15s}
.pt{display:grid;gap:14px}.pt form{display:grid;grid-template-columns:minmax(0,200px) minmax(0,1fr);gap:14px}.pk{display:block;min-width:0}.pk .trk1.trk1{margin:0}.pk>span:first-child{display:block;margin:0 0 6px;font-size:var(--t-foot);color:var(--mute)}.pk1 b{font-weight:400}
.samt{display:flex;align-items:center;gap:4px;height:var(--ctl);padding:0 16px;border-radius:999px;background:var(--fill);font-weight:600}.samt i{font-style:normal;color:var(--mute)}.samt input{flex:1;min-width:0;width:100%;height:100%;padding:0;border:0!important;outline:0;background:none!important;box-shadow:none!important;color:var(--text);font:inherit;font-variant-numeric:tabular-nums}.samt:focus-within{outline:2px solid var(--blue)}
.trk1{margin-top:10px}
.trk1{position:relative;display:flex;padding:3px;border-radius:999px;background:var(--fill);overflow-x:auto;scrollbar-width:none}.trk1.trk1 .tbp{flex:1 0 auto;justify-content:center;height:calc(var(--ctl) - 6px);padding:0 9px;background:none;color:var(--text);font-weight:400;white-space:nowrap;cursor:pointer}.trk1.trk1 .tbp:has(:checked){background:var(--seg);font-weight:600;box-shadow:0 1px 4px rgba(0,0,0,.13)}.trk1 .tbp:has(:focus-visible){outline:2px solid var(--blue)}
.pl.pl{margin:0;font-size:var(--t-foot);color:var(--mute)}.pa h2{margin:4px 0 0;font-size:var(--t-title);line-height:1.25;letter-spacing:var(--tight);text-wrap:balance}.pa .po{margin:6px 0 0;font-size:var(--t-sub);color:var(--soft)}.pdw .pos{color:var(--green)}.pdw .neg{color:var(--red)}.pdw .warn{color:var(--amber)}.pe{margin-top:16px;padding-top:14px;border-top:.5px solid var(--sep);font-size:var(--t-sub);color:var(--soft)}.pe p{margin:2px 0 0}
.p3{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:12px;margin:16px 0 0}.p3 dt,.p3 small{display:block;font-size:var(--t-foot);color:var(--mute)}.p3 dd{margin:2px 0;font-size:var(--t-title3);font-weight:600;font-variant-numeric:tabular-nums}
.pcx{margin:0}.pa h3:first-child{margin-top:0}.pcx figcaption{font-size:var(--t-foot);color:var(--mute)}.pcv{position:relative;height:200px;margin-top:6px}.pcv svg{display:block;width:100%;height:100%;overflow:visible}.pcv path{fill:none;stroke-width:2;stroke-linejoin:round;stroke-linecap:round;vector-effect:non-scaling-stroke}.pcv .bd{fill:var(--blue-soft)}.pcv .on{stroke:var(--blue)}.pcv .off{stroke:var(--amber)}.pcv span{position:absolute;left:0;font-size:var(--t-cap);line-height:18px;color:var(--mute);font-variant-numeric:tabular-nums}.pcd{display:flex;justify-content:space-between;margin-top:4px;font-size:var(--t-cap);color:var(--mute)}.pck{display:flex;flex-wrap:wrap;gap:2px 18px;margin:8px 0 0;font-size:var(--t-foot);color:var(--soft)}.pck span:before{content:'';display:inline-block;width:14px;height:3px;margin-right:7px;border-radius:2px;vertical-align:middle;background:var(--blue)}.pck .k2:before{background:var(--amber)}
.pdw h3{margin:18px 0 6px;font-size:var(--t-foot);font-weight:400;color:var(--mute)}.snote{margin:10px 0 0;color:var(--mute);font-size:var(--t-foot)}
.pf{display:flex;flex-direction:column}.pf>div{display:flex;flex:1 0 auto;align-items:center;justify-content:space-between;gap:4px 16px;min-height:44px;padding:8px 0;border-top:.5px solid var(--sep);font-size:var(--t-body)}.pf>div:first-child{border-top:0;padding-top:0}.pf>div:last-child{padding-bottom:0}.pf b{font-weight:600;font-variant-numeric:tabular-nums}.pf small{display:block;margin-top:1px;font-size:var(--t-foot);color:var(--mute)}.pf .pfs,.pf .pfc{flex-wrap:wrap}.pfs b{font-size:var(--t-title)}.pfs ul{flex:1 0 100%;margin:4px 0 0;padding:0;list-style:none;font-size:var(--t-foot);color:var(--soft)}.pfs li{padding:2px 0}.pfc>span{display:flex;align-items:center;gap:6px;min-width:0;overflow-wrap:anywhere}.pfc .tkn{margin:0}
.glist{border-radius:var(--r);background:var(--card);overflow:hidden}.glist>div{display:flex;align-items:center;justify-content:space-between;gap:20px;min-height:48px;margin:0 18px;padding:8px 0;box-sizing:border-box;border-top:.5px solid var(--sep);font-size:var(--t-body)}.glist>div:first-child{border-top:0}.glist b{flex:none;font-weight:600;font-variant-numeric:tabular-nums}.glist small{display:block;margin-top:1px;color:var(--mute);font-size:var(--t-foot);line-height:1.35}
.smv{display:grid;grid-template-columns:repeat(6,minmax(0,1fr));gap:1px;border-radius:var(--r);overflow:hidden;background:var(--sep)}.smv>div{padding:12px 4px;background:var(--card);text-align:center}.smv span{display:block;color:var(--mute);font-size:var(--t-foot)}.smv b{display:block;margin-top:2px;font-size:var(--t-sub);font-weight:600;font-variant-numeric:tabular-nums}
.stk1.stk1 table{width:100%;border-collapse:collapse;background:none}.stk1.stk1 :is(th,td){position:static;height:46px;padding:0 18px;border:0;border-top:.5px solid var(--sep);background:none;text-align:right;font-size:var(--t-body);font-weight:600;color:var(--text);font-variant-numeric:tabular-nums;white-space:nowrap}.stk1.stk1 th:first-child{text-align:left;font-weight:400}.stk1.stk1 thead th{border-top:0;color:var(--mute)}.stk1 thead a{color:var(--blue)}.stk1.stk1 td.neg{color:var(--red)}.stk1.stk1 td.muted{font-weight:400;color:var(--mute)}
.sfl{margin:10px 0 0;padding:0;list-style:none;color:var(--amber);font-size:var(--t-foot)}.sfl li{padding:2px 0}html:not(.embed) .onlyembed{display:none}.sadd{position:sticky;bottom:0;margin:20px calc(var(--pad)*-1) 0;padding:12px var(--pad) calc(12px + env(safe-area-inset-bottom));background:var(--bg)}.sadd .btn{display:flex;width:100%;height:var(--ctl-l)}
.pa .smv>div{background:var(--card2)}.ppm{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:0 16px}.ownf{display:flex;flex-wrap:wrap;align-items:center;gap:8px;margin:4px 0 12px}.ownf>span{font-weight:600}.ownf .tb-q{flex:0 0 128px;min-width:0;color:var(--text)}
@media (max-width:900px){.pdg,.ppm{grid-template-columns:minmax(0,1fr)}}
@media (max-width:640px){.pd .pt{order:1}.pd .pa+.pa{order:2}.pph .cgo{flex:1 0 100%}.pph .cgo .btn{flex:none}.pph .cgo .go{flex:1}section.panel.pd,section.panel.pf{padding:16px}.pt form{grid-template-columns:minmax(0,1fr)}.smv{grid-template-columns:repeat(3,minmax(0,1fr))}.stk1.stk1 :is(th,td){padding:0 14px}.pcv{height:170px}.p3{gap:8px}}
@media (max-width:350px){.pd .trk1.trk1 .tbp{padding:0 5px}.p3 dd{font-size:var(--t-body)}}
";

#[cfg(test)]
mod tests {
    use super::*;

    fn pool() -> Value {
        json!({ "tokens": [{ "address": "0xb", "symbol": "WETH" }, { "address": "0xa", "symbol": "USDC" }], "measured": [], "realApr": { "aprPct": 40, "range": "±5%", "days": 30 } })
    }
    fn sim(measured: Value) -> Value {
        json!({ "dailyVolatilityPct": 3.1, "measured": measured,
            "priceHistory": { "days": 30.0, "from": "2026-11-27T00:00:00Z", "to": "2026-12-27T00:00:00Z", "changePct": [0.0, 25.0, -20.0] },
            "ranges": [{ "range": "±5%", "feesUsd": 40, "netVsHoldUsd": 30.0, "lossFromPriceMovesUsd": -10, "timeInRangePct": 50, "lossAtMoves": [{ "priceMovePct": -20, "vsHoldPct": -10 }] }, { "range": "full range", "feesUsd": 5, "netVsHoldUsd": -27.0 }] })
    }

    #[test]
    fn the_real_past_leads_and_is_never_mixed_with_the_estimate() {
        let sv = sim(json!([{ "range": "±5%", "days": 30.0, "aprPct": 44.9, "inRangePct": 24.3, "earnedUsd": 36.9, "priceMovesUsd": -32.7, "vsHoldUsd": 4.2 }]));
        let h = simulator(&pool(), &sv, 1000.0, "30", false);
        assert!(h.contains(r#"What really happened, last 30 days</p><h2>$1,000 earned $36.90 in fees and ended <span class="pos">$4.20 ahead</span> of just holding the two coins.</h2>"#), "{h}");
        assert!(h.contains("+$36.90") && h.contains("-$32.70") && h.contains("24.3%") && h.contains(r#"value="±5%" checked"#));
        // The range that was not measured says so.
        assert!(h.contains("What this range really earned is not known yet") && h.contains(r#"$1,000 could earn about $5 in fees and end <span class="neg">$27 behind</span> just holding"#), "{h}");
        assert_eq!(h.matches("Estimate for").count(), 1, "no estimate beside a real result for the same days");
        let h = simulator(&pool(), &sv, 1000.0, "90", true);
        assert!(h.find("What really happened").unwrap() < h.find("Estimate for the next 90 days").unwrap() && h.contains(r#"name="embed""#) && h.contains(r#"value="90" checked"#), "{h}");
    }

    #[test]
    fn nothing_measured_says_so() {
        let mut d = pool();
        d.as_object_mut().unwrap().remove("measured");
        let mut sv = sim(Value::Null);
        assert!(simulator(&d, &sv, 500.0, "30", false).contains("What this pool really earned is not known"));
        assert!(!simulator(&d, &sv, 500.0, "30", false).contains("What really happened"));
        sv["measuredTooBig"] = json!("x");
        assert!(simulator(&d, &sv, 500.0, "30", false).contains("large part of the pool"));
        // One range only: no choice is offered, the answer is still there.
        sv["ranges"] = json!([{ "range": "full range", "feesUsd": 5, "netVsHoldUsd": 1.0 }]);
        let h = simulator(&d, &sv, 500.0, "30", false);
        assert!(h.contains("This pool has no ranges") && h.contains(r#"id="sr0" value="full range" checked"#), "{h}");
        assert_eq!((widths(&d, true), widths(&json!({ "stablePair": true }), false)), (json!([1000]), json!([0.2, 1, 5, 1000])));
    }

    #[test]
    fn staked_and_not_staked_are_both_said() {
        let mut r = json!({ "range": "±5%", "days": 30.0, "aprPct": 94.0, "unstakedFeeAprPct": 47.0, "inRangePct": 40, "earnedUsd": 77.0, "unstakedFeesUsd": 38.6, "priceMovesUsd": -60.0, "vsHoldUsd": 17.0, "unstakedVsHoldUsd": -21.4 });
        let h = real_answer(&r, 1000.0).unwrap();
        assert!(h.contains("earned $77 in AERO, staked, and ended") && h.contains("Not staked it earned $38.60 in fees") && h.contains("$21.40 behind"), "{h}");
        r["unstakedFeesUsd"] = json!(90.0);
        assert!(real_answer(&r, 1000.0).unwrap().contains("earned $90 in fees, not staked,"));
        (r["earnedUsd"], r["vsHoldUsd"], r["priceMovesUsd"]) = (Value::Null, Value::Null, Value::Null);
        let h = real_answer(&r, 1000.0).unwrap();
        assert!(h.contains("Staked: not certain.") && h.contains("Not known") && !h.contains("$0"), "an unknown figure is never a number: {h}");
        r["unstakedFeesUsd"] = Value::Null;
        assert!(real_answer(&r, 1000.0).is_none() && real_answer(&json!({}), 1.0).is_none());
    }

    #[test]
    fn the_price_is_drawn_in_the_dollar_coin() {
        let d = pool();
        let h = sim(Value::Null)["priceHistory"].clone();
        // The chain prices USDC in WETH here; people read it the other way round: -20% there is +25% here.
        let c = chart(&h, &json!({ "range": "±5%", "inRangePct": 20 }), &d["tokens"]).unwrap();
        assert!(c.contains("Price of WETH in USDC, +25% in 30 days") && c.contains("+5.3%") && c.contains("-4.8%") && c.contains("27 Nov") && c.contains("k2"), "{c}");
        assert!(!c.contains("NaN") && !c.contains("inf"));
        let c = chart(&h, &json!({ "range": "full range" }), &d["tokens"]).unwrap();
        assert!(c.contains("earns at every price") && !c.contains("k2") && !c.contains("NaN"));
        // Nothing to draw from: no picture.
        for (h, r) in [(Value::Null, json!({ "range": "±5%" })), (json!({ "changePct": [1] }), json!({ "range": "±5%" })), (h.clone(), json!({}))] {
            assert!(chart(&h, &r, &d["tokens"]).is_none());
        }
        assert!(chart(&h, &json!({ "range": "±5%" }), &json!([])).is_none());
    }

    #[test]
    fn reasons_in_simple_words() {
        let r = reasons(&json!({ "tokens": [{ "symbol": "cbBTC" }], "riskReasons": ["\u{2212}5: TVL under $10M", "\u{2212}15: a ±5 % range was in range only 24 % of the time", "\u{2212}5: cbBTC has no safety scan", "\u{2212}10: APR of 320 % is unlikely to last", "<b>odd"] }));
        assert_eq!(r, ["Less than $10M in the pool", "The price stayed within 5% only 24% of the time", "cbBTC was not checked in the last day", "The latest daily rate, 320% a year, is unlikely to last", "&lt;b&gt;odd"]);
        assert!(reasons(&json!({ "riskReasons": ["no deductions"] })).is_empty());
        let h = facts(&json!({ "risk": "B", "poolAddressOrId": "0xd0b53d9277642d899df5c87a3966a349a798f224" }), "base");
        assert!(h.contains("0xd0b5...f224") && h.contains(">0xd0b53d9277642d899df5c87a3966a349a798f224<") && h.contains("Nothing found against it") && h.contains("Not known"), "{h}");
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
