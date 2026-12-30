//! `/market/funding`: pairs of exchanges that pay a funding difference, with what they really earned first and the rate of
//! this moment second. A row opens `/market/funding/pair`: the pair explained, its past as a chart, a calculator and the
//! steps. Every number and sentence is an answer of `funding_arb`, `funding_calc`, `funding_past` or `funding_rates`.

use super::*;

const TITLE: &str = "Funding Rate Arbitrage: What Pairs Really Earned";
const DESC: &str = "Perp exchanges that pay different funding for the same coin: what each pair really earned after fees in 24 hours, 7 and 30 days, the rate now, a calculator and past rates.";
const WHAT: &str = "Perp exchanges make buyers and sellers of a coin pay each other every few hours, and the rate differs: buy where it is low, sell where it is high, and the difference is yours while it lasts.";
const RISK: &str = "Main risk: the payments can turn at any hour, and each side can be liquidated alone.";
const SORTS: [(&str, &str); 5] = [("proven", "Proven first"), ("earned24h", "Last 24 hours"), ("earned7d", "Last 7 days"), ("earned30d", "Last 30 days"), ("now", "Rate now")];
const KINDS: [(&str, &str); 3] = [("", "All"), ("perp_vs_perp", "Two exchanges"), ("spot_vs_perp", "Coin and one exchange")];
/// The smallest market shown: what is chosen and what the tool is asked for.
const SIZES: [(&str, &str, u32); 4] = [("", "Over $1M", 1_000_000), ("10m", "Over $10M", 10_000_000), ("100k", "Over $100,000", 100_000), ("all", "Every size", 0)];
const WINDOWS: [(&str, &str); 3] = [("last24h", "24 hours"), ("last7d", "7 days"), ("last30d", "30 days")];

fn items<'a>(v: &'a Value, k: &str) -> &'a [Value] { v[k].as_array().map_or(&[], |a| a) }

/// A round picture with the first letter under it, so a missing one leaves the letter and nothing moves.
fn pic(src: &Value, name: &str) -> String {
    let img = src.as_str().map(|u| format!(r#"<img src="{}" alt="" width="32" height="32" loading="lazy" onerror="this.remove()">"#, esc(u))).unwrap_or_default();
    format!(r#"<span class="lgo" aria-hidden="true">{}{img}</span>"#, esc(&name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default()))
}

/// Dollars with their sign and meaning in color: +$22.79.
fn money(v: &Value) -> Option<String> {
    let x = v.as_f64()?;
    let t = if x.abs() < 0.005 { "$0".to_string() } else if x.abs() >= 1000.0 { usd(x.abs()) } else { format!("${:.2}", x.abs()) };
    Some(if x.abs() < 0.005 { t } else { format!(r#"<span class="{}">{}{t}</span>"#, if x < 0.0 { "bad" } else { "ok" }, if x < 0.0 { "-" } else { "+" }) })
}
fn year(v: &Value) -> String {
    v.as_f64().map(|x| if x.abs() < 0.05 { "0%".into() } else if x.abs() < 10.0 { format!("{x:.1}%") } else { format!("{}%", crate::swap::locale_frac(x, 0)) }).unwrap_or_else(|| "not known".into())
}

fn leg_name(leg: &Value) -> &str { leg["venue"].as_str().unwrap_or("The coin itself") }
/// "Long on Gate, you get 5.2% a day".
fn leg_line(way: &str, leg: &Value) -> String {
    match leg["venue"].as_str() { Some(v) => format!("{way} on {v}, {}", s(leg, "nowInWords")), None => "Hold the coin itself, it pays nothing".into() }
}
fn leg_cell(leg: &Value) -> String {
    let now = s(leg, "nowInWords");
    let spot = leg["venue"].is_null();
    format!(r#"<span class="fl">{}<span>{}<small>{}</small></span></span>"#, if spot { String::new() } else { pic(&leg["logo"], leg_name(leg)) }, if spot { "The coin itself".to_string() } else { esc(leg_name(leg)) }, if spot { "it pays nothing".into() } else { esc(now) })
}

/// The size of the smaller side: traded in a day, and open. "not told" where the exchange does not say.
fn market(o: &Value) -> (String, String) {
    let t = |v: &Value| v.as_f64().map(usd).unwrap_or_else(|| "not told".into());
    (t(&o["smallerSideVolume24hUsd"]), t(if o["longVenue"].is_null() { &o["openInterestUsd"] } else { &o["minOpenInterestUsd"] }))
}

fn pair_url(o: &Value) -> String {
    format!("/market/funding/pair?{}", qs(&[("symbol", s(o, "symbol").to_string()), ("long", o["longVenue"].as_str().unwrap_or("spot").to_string()), ("short", s(o, "shortVenue").to_string())]))
}

fn row(o: &Value) -> String {
    let e = &o["earned"];
    let day = money(&e["last24h"]["afterFeesUsd"]);
    let known = esc(s(o, "knownInWords"));
    let cell = |k: &str| money(&e[k]["afterFeesUsd"]).unwrap_or_else(|| r#"<span class="muted">not known</span>"#.into());
    // On a phone the row is a small grid: the coin and its day, then each side with a longer result beside it.
    let small = |k: &str, t: &str| money(&e[k]["afterFeesUsd"]).map(|m| format!("{m} in {t}")).unwrap_or_default();
    let (traded, open) = market(o);
    let phone = format!(
        r#"<td class="n fu">{}</td><td class="fu"><small>{}</small></td><td class="n fu"><small>{}</small></td><td class="fu"><small>{}</small></td><td class="n fu"><small>{}</small></td><td class="fu fm"><small>{traded} traded a day, {open} open</small></td>"#,
        match &day { Some(d) => format!("<b>{d}</b>"), None => format!("<small>{known}</small>") }, esc(&leg_line("Long", &o["long"])), small("last7d", "7d"), esc(&leg_line("Short", &o["short"])), small("last30d", "30d")
    );
    let (sure, turns) = (o["steady"] == true, e["last7d"]["signChanges"].as_u64().unwrap_or(0));
    let gap = items(o, "warnings").iter().filter_map(|w| w.as_str()).find(|w| w.contains("% apart"));
    format!(
        r#"<tr class="fr"><td><a class="fa" href="{}">{}<span><b>{}</b>{}<small class="xs">{}</small></span></a></td><td class="xs">{}</td><td class="xs">{}</td><td class="n xs">{traded}<small>{open} open</small></td><td class="n xs">{}</td><td class="n xs">{}</td><td class="n xs">{}</td><td class="n xs"><span class="muted">{} a year</span></td>{phone}</tr>"#,
        esc(&pair_url(o)), pic(&o["logo"], s(o, "symbol")), esc(s(o, "symbol")), if o["assetKind"] == "fund" { o["assetName"].as_str().map(|n| format!("<small>{}</small>", esc(n))).unwrap_or_default() } else { String::new() }, if gap.is_some() { "Prices far apart".to_string() } else if sure { "Steady for 7 days".into() } else if turns > 4 { format!("Turned {turns} times in 7 days") } else { String::new() },
        leg_cell(&o["long"]), leg_cell(&o["short"]),
        day.map_or(format!(r#"<span class="muted">{}</span>"#, if e["last7d"].is_null() { known.as_str() } else { "not known" }), |d| format!("<b>{d}</b>")), cell("last7d"), cell("last30d"), year(&o["spreadAprPct"])
    )
}

fn table(v: &Value, shown: usize) -> String {
    let body: Vec<String> = items(v, "opportunities").iter().map(row).collect();
    if body.is_empty() { return String::new(); }
    let each = v["opportunities"][0]["perSideUsd"].as_f64().map(|x| format!("${}", thousands(x as u64))).unwrap_or_default();
    format!(r#"<p class="fcap">What {each} on each side really earned, after fees</p>{}"#, ui::lean(r#"<th>Coin</th><th class="xs">Buy (long)</th><th class="xs">Sell (short)</th><th class="n xs">Traded a day</th><th class="n xs">24 hours</th><th class="n xs">7 days</th><th class="n xs">30 days</th><th class="n xs">Rate now</th><th class="n fu">In 24 hours</th>"#, &body, shown))
}

/// A coin's rate on every exchange, for a search.
fn each_rate(rates: &Value, coin: &str) -> String {
    let body: Vec<String> = items(rates, "rates").iter().map(|r| {
        let side = |x: &Value| x.as_f64().map(|x| format!("{x:+.2}%")).unwrap_or_else(|| "not known".into());
        // The last cell is one a phone shows, so it keeps the room at the edge.
        format!(r#"<tr><td><a class="fa" href="{}" target="_blank" rel="noopener">{}<span>{}<small>{}, {}</small></span></a></td><td class="n xs">{}</td><td class="n xs">{}</td><td class="n xs">{}</td><td class="n">{}</td><td class="n"><b>{}</b></td></tr>"#,
            esc(s(r, "tradeUrl")), pic(&r["logo"], s(r, "venue")), esc(s(r, "venue")), esc(s(r, "market")), every(&r["intervalHours"]), r["volume24hUsd"].as_f64().map(usd).unwrap_or_else(|| "not told".into()), r["openInterestUsd"].as_f64().map(usd).unwrap_or_else(|| "not told".into()), side(&r["earned30dPct"]), side(&r["earned7dPct"]), year(&r["aprPct"]))
    }).collect();
    if body.is_empty() { return String::new(); }
    format!(r#"<h2>{} on each exchange</h2>{}<p class="lean-n">Plus: who is short was paid. Minus: who is short paid.</p>"#, esc(coin), ui::lean(r#"<th>Exchange</th><th class="n xs">Traded in 24 hours</th><th class="n xs">Open interest</th><th class="n xs">Paid in 30 days</th><th class="n">Paid in 7 days</th><th class="n">Now a year</th>"#, &body, 12))
}

fn not_there(v: &Value) -> String {
    let l: Vec<String> = items(v, "venues").iter().filter_map(|x| Some(format!("{} {}", s(x, "name"), x["notAvailable"].as_str()?))).collect();
    if l.is_empty() { String::new() } else { format!(r#"<p class="lean-n">Not available now: {}.</p>"#, esc(&l.join("; "))) }
}

fn risks(v: &Value) -> String {
    let l: String = items(v, "risks").iter().filter_map(|r| r.as_str()).map(|r| format!("<li>{}</li>", esc(r))).collect();
    if l.is_empty() { String::new() } else { format!(r#"<details class="lean-d"><summary>What can go wrong</summary><ul>{l}</ul></details>"#) }
}

/// `funding_rates` of one coin. What it paid before takes seconds the first time: a page waits a moment for it, and the
/// reading goes on for the next visit.
pub(super) async fn rates_of(sym: &str) -> Value {
    let a = args(&[("symbol", json!(sym)), ("limit", json!(200))]);
    let b = a.clone();
    let read = tokio::spawn(async move { crate::funding::funding_rates_tool(&b).await });
    match tokio::time::timeout(std::time::Duration::from_millis(900), read).await {
        Ok(Ok(Ok(v))) => v,
        _ => crate::funding::funding_rates(&a).unwrap_or_default(),
    }
}

/// One market a row: exchange, price, what it pays now and what it paid.
pub(super) fn rate_table(l: &[&Value]) -> String {
    let rate = |v: &Value, d: usize| v.as_f64().map_or("not known".to_string(), |x| format!("{x:+.d$}%"));
    let rows: Vec<String> = l.iter().map(|x| format!(
        r#"<tr><td><a href="{}" target="_blank" rel="noopener nofollow">{}</a><small class="muted"> {}</small></td><td class="n">{}</td><td class="n">{}</td><td class="n xs">{}</td><td class="n xs">{}</td></tr>"#,
        esc(s(x, "tradeUrl")), esc(s(x, "venue")), esc(s(x, "market")), x["markPrice"].as_f64().map_or("not known".into(), |p| esc(&scan_page::fmt_price(p))), rate(&x["aprPct"], 1), rate(&x["earned30dPct"], 2), x["openInterestUsd"].as_f64().map_or("not known".into(), usd)
    )).collect();
    ui::lean(r#"<th>Exchange</th><th class="n">Price</th><th class="n">Funding a year</th><th class="n xs">Paid in 30 days</th><th class="n xs">Open interest</th>"#, &rows, 99)
}

/// Coins with a page of their own in the sitemap: the most money in perps.
pub(super) const COINS: [&str; 24] = ["BTC", "ETH", "SOL", "XRP", "BNB", "DOGE", "HYPE", "SUI", "ADA", "LINK", "AVAX", "LTC", "ZEC", "TAO", "AAVE", "UNI", "ENA", "NEAR", "DOT", "TON", "TRX", "PEPE", "WLD", "ARB"];

/// `/funding/btc`: the funding of one coin on every exchange.
pub async fn coin(Path(c): Path<String>) -> Response {
    if c.len() > 20 || !c.chars().all(|x| x.is_ascii_alphanumeric()) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if c != c.to_lowercase() {
        return redirect_perm(&format!("/funding/{}", c.to_lowercase()));
    }
    let sym = c.to_uppercase();
    let r = rates_of(&sym).await;
    let mut l: Vec<&Value> = items(&r, "rates").iter().filter(|x| s(x, "symbol").eq_ignore_ascii_case(&sym)).collect();
    if l.is_empty() {
        return StatusCode::NOT_FOUND.into_response();
    }
    l.sort_by(|a, b| b["openInterestUsd"].as_f64().unwrap_or(0.0).total_cmp(&a["openInterestUsd"].as_f64().unwrap_or(0.0)));
    let main = l[0]["aprPct"].as_f64().map(|x| format!("{x:.1}% a year on {}", s(l[0], "venue"))).unwrap_or_default();
    let title = format!("{sym} funding rate now: {main}");
    let desc = format!("{sym} perp funding on {}: now {main}. Price, open interest and what each market paid in 30 days.", ui::count(l.len(), "market"));
    let path = format!("/funding/{c}");
    let words: Vec<(String, String)> = answers::funding(&r, &sym).into_iter().collect();
    let body = format!(r#"<h1>{sym} funding rates</h1>{}<p class="lean-n">Above zero, buyers (long) pay sellers (short). <a href="/market/funding?q={sym}">Best pairs for {sym}</a> <a href="/try?tool=funding_rates">Get this by API</a></p>{}"#, rate_table(&l), ui::answers(&format!("About {sym} funding"), &words));
    let mut pg = Page::new(&title, "market", None);
    pg.desc = Some(&desc);
    pg.canonical = Some(&path);
    pg.tools.push("funding_rates");
    ok(pg.render(&body), "public, max-age=60")
}

/// The list under the pills of /market. `pills`: the switch between the lists of that page.
pub(super) async fn list(app: &App, qm: &HashMap<String, String>, pills: &str) -> String {
    static CACHE: std::sync::LazyLock<std::sync::RwLock<Option<(std::time::Instant, String)>>> = std::sync::LazyLock::new(Default::default);
    let coin: String = q(qm, "q").to_uppercase().chars().take(20).collect();
    let mode = KINDS.iter().map(|k| k.0).find(|k| *k == q(qm, "mode")).unwrap_or("");
    let sort = SORTS.iter().map(|k| k.0).find(|k| *k == q(qm, "sort")).unwrap_or("proven");
    let size = SIZES.iter().find(|k| k.0 == q(qm, "size")).unwrap_or(&SIZES[0]);
    let slug = |n: &str| format!("x-{}", n.to_lowercase().replace(' ', "-"));
    let names: Vec<&str> = crate::funding::venues::VENUES.iter().map(|v| v.name).collect();
    let on: Vec<&str> = names.iter().copied().filter(|n| q(qm, &slug(n)) == "1").collect();
    let plain = coin.is_empty() && mode.is_empty() && sort == "proven" && size.0.is_empty() && on.is_empty();
    let hit = plain.then(|| CACHE.read().ok().and_then(|g| g.as_ref().filter(|(t, _)| t.elapsed().as_secs() < 60).map(|(_, h)| h.clone()))).flatten();
    if let Some(h) = hit { return h; }

    let mut a = args(&[("mode", json!(mode)), ("symbol", json!(coin)), ("sort", json!(sort)), ("venues", json!(on.join(","))), ("limit", json!(60))]);
    if coin.is_empty() { a.insert("maxPriceGapPct".into(), json!(3)); a.insert("minMarketUsd".into(), json!(size.2)); } else { a.insert("allPairs".into(), json!(true)); }
    let rates = async { if coin.is_empty() { Ok(json!({})) } else { api_uncounted(app, "funding_rates", args(&[("symbol", json!(coin)), ("limit", json!(50))])).await } };
    let (v, r) = futures::join!(api_uncounted(app, "funding_arb", a), rates);
    let (v, r) = (v.unwrap_or_default(), r.unwrap_or_default());

    let kinds: Vec<(String, String)> = KINDS.iter().map(|(k, l)| ((*k).into(), (*l).into())).collect();
    let sorts: Vec<(String, String)> = SORTS.iter().map(|(k, l)| ((*k).into(), (*l).into())).collect();
    let sizes: Vec<(String, String)> = SIZES.iter().map(|(k, l, _)| ((*k).into(), (*l).into())).collect();
    let slugs: Vec<String> = names.iter().map(|n| slug(n)).collect();
    let labels: Vec<String> = names.iter().map(|n| format!("Only {n}")).collect();
    let bar = ui::Bar {
        action: "/market/funding", search: Some((&coin, "Coin, like BTC")),
        filters: vec![ui::Pick { name: "mode", title: "Pair", cur: mode, none: "", opts: &kinds, logos: &[] }, ui::Pick { name: "size", title: "Market size", cur: size.0, none: "", opts: &sizes, logos: &[] }],
        toggles: names.iter().zip(&slugs).zip(&labels).map(|((n, k), l)| (k.as_str(), l.as_str(), on.contains(n))).collect(),
        settings: vec![ui::Pick { name: "sort", title: "Sort", cur: sort, none: "", opts: &sorts, logos: &[] }], ..Default::default()
    }.html();

    let found = table(&v, if coin.is_empty() { 15 } else { 10 });
    let mut h = if !found.is_empty() { found }
        else if v["reporting"].as_u64().unwrap_or(0) == 0 { r#"<p class="lean-0">No exchange has been read yet. The first rates take a few minutes.</p>"#.into() }
        else if coin.is_empty() { r#"<p class="lean-0">Nothing passes these filters right now.</p>"#.into() }
        else { format!(r#"<p class="lean-0">No pair of exchanges for {} with these filters.</p>"#, esc(&coin)) };
    if !coin.is_empty() && let Some(t) = v["nowInWords"].as_str() { h = format!(r#"<p class="fnow">{}</p>{h}"#, esc(t)); }
    h.push_str(&each_rate(&r, &coin));
    if coin.is_empty() && !h.contains("lean-0") { h.push_str(&format!(r#"<p class="lean-n">Funding only: a change in the gap between the two prices is not counted. Traded a day and open (open interest) are those of the smaller side. Left out: pairs whose prices are more than 3% apart{}. Search a coin to see all of its pairs.</p>"#, if size.2 > 0 { format!(", and markets under ${} (traded in a day, or open)", thousands(size.2 as u64)) } else { String::new() })); }
    h.push_str(&not_there(&v));
    h.push_str(&risks(&v));
    let page = format!(r#"<style>{CSS}</style><div class="lean-top"><nav class="picks" aria-label="Lists">{pills}</nav>{bar}</div><div class="fwhat"><p>{WHAT}</p><p class="muted">{RISK}</p></div>{h}"#);
    // Not kept while the past is still being read after a start.
    if plain && !v["opportunities"][0]["earned"]["last24h"].is_null() && let Ok(mut g) = CACHE.write() { *g = Some((std::time::Instant::now(), page.clone())); }
    page
}
pub(super) const HEAD: (&str, &str) = (TITLE, DESC);

// ---- one pair ----

fn pair_args(qm: &HashMap<String, String>) -> Map<String, Value> {
    args(&[("symbol", json!(q(qm, "symbol"))), ("longVenue", json!(q(qm, "long"))), ("shortVenue", json!(q(qm, "short")))])
}

/// `/market/funding/pair?symbol=INIT&long=Gate&short=KuCoin`, opened as a side panel.
pub async fn pair(State(app): State<App>, Query(qm): Q) -> Response {
    let mut a = pair_args(&qm);
    a.insert("amountUsd".into(), json!(2000));
    let sym: String = q(&qm, "symbol").to_uppercase().chars().take(20).collect();
    let mut pg = Page::new("Funding pair", "market", None);
    pg.noindex = true;
    pg.extra_js = Some(JS);
    pg.tools.extend(["funding_calc", "funding_past", "funding_arb"]);
    let body = match api_uncounted(&app, "funding_calc", a).await {
        Ok(v) => about(&v),
        Err(e) => format!(r#"<h1 class="emh">{}</h1>{}"#, if sym.is_empty() { "Funding".into() } else { format!("{} funding", esc(&sym)) }, note(&e, true)),
    };
    ok(pg.render(&format!("<style>{CSS}</style>{body}")), "no-store")
}

fn about(v: &Value) -> String {
    let p = &v["pair"];
    let (l, sh) = (&p["long"], &p["short"]);
    let leg = |way: &str, x: &Value| {
        let spot = x["venue"].is_null();
        let about = if spot { "In your wallet or on a spot exchange. It pays nothing.".to_string() } else { format!("{}, paid {}", capital(s(x, "nowInWords")), every(&x["everyHours"])) };
        format!(r#"<div class="fleg">{}<div><b>{}</b><small>{}</small></div>{}</div>"#, if spot { pic(&p["logo"], s(p, "symbol")) } else { pic(&x["logo"], leg_name(x)) },
            if spot { format!("Hold {}", esc(s(p, "symbol"))) } else { format!("{way} on {}", esc(leg_name(x))) }, esc(&about),
            x["tradeUrl"].as_str().map(|u| format!(r#"<a class="btn" href="{}" target="_blank" rel="noopener">Open {}</a>"#, esc(u), esc(leg_name(x)))).unwrap_or_default())
    };
    let each = p["perSideUsd"].as_f64().map(|x| format!("${}", thousands(x as u64))).unwrap_or_default();
    let won: String = WINDOWS.iter().map(|(k, t)| {
        let w = &p["earned"][*k];
        let sub = if w.is_null() { String::new() } else { format!("{} before fees, {}", w["beforeFeesUsd"].as_f64().map(|x| format!("{}${:.2}", if x < 0.0 { "-" } else { "" }, x.abs())).unwrap_or_default(), times(w["signChanges"].as_u64().unwrap_or(0))) };
        format!(r#"<div><span>Last {t}<small>{sub}</small></span><b>{}</b></div>"#, money(&w["afterFeesUsd"]).unwrap_or_else(|| r#"<span class="muted">not known yet</span>"#.into()))
    }).collect();
    let warn: String = items(p, "warnings").iter().filter_map(|w| w.as_str()).map(|w| format!("<li>{}</li>", esc(w))).collect();
    let picks = |name: &str, label: &str, l: &[(&str, &str)], on: &str| format!(r#"<div class="ff">{}<div class="picks" data-pick="{name}" role="group" aria-label="{}">{}</div></div>"#, if label.is_empty() { String::new() } else { format!("<span>{label}</span>") }, if label.is_empty() { "Time" } else { label }, l.iter().map(|(v, t)| format!(r#"<button type="button" class="{}" data-v="{v}" aria-pressed="{}">{t}</button>"#, if *v == on { "on" } else { "" }, *v == on)).collect::<String>());
    let field = |id: &str, label: &str, v: &str| format!(r#"<label class="ff"><span>{label}</span><input class="input" id="{id}" inputmode="decimal" value="{v}" autocomplete="off"></label>"#);
    let known = if p["earned"]["last30d"].is_null() { format!(r#"<p class="muted fs">{}.</p>"#, esc(s(p, "knownInWords"))) } else { String::new() };
    let data = |x: &Value| esc(x.as_str().unwrap_or("spot"));
    format!(
        r#"<div id="fp" data-symbol="{}" data-long="{}" data-short="{}"><h1 class="emh">{} funding pair</h1>{}{}
<h2>What {each} on each side earned</h2><p class="muted fs">After {} of fees for opening and closing. Funding only: a change in the gap between the two prices comes on top.</p><div class="glist">{won}</div>{known}<p class="muted fs">Rate now: {} a year. It is the rate of this moment and can be gone in an hour.</p>{}
<h2>Past payments</h2>{}<div id="fp-chart" aria-live="polite"><div class="skel" style="height:190px"></div></div>
<h2>Calculator</h2><div class="fcalc">{}{}{}</div>{}<div id="fp-calc" aria-live="polite">{}</div>
<h2>How it is done</h2><div id="fp-steps">{}</div>{}</div>"#,
        esc(s(p, "symbol")), data(&p["longVenue"]), data(&p["shortVenue"]), esc(s(p, "symbol")), leg("Buy (long)", l), leg("Sell (short)", sh),
        p["estRoundTripFeesPct"].as_f64().zip(p["perSideUsd"].as_f64()).map(|(f, x)| format!("${:.2}", f * x / 100.0)).unwrap_or_default(), year(&p["spreadAprPct"]), if warn.is_empty() { String::new() } else { format!(r#"<ul class="fwarn">{warn}</ul>"#) },
        picks("days", "", &[("1", "24 hours"), ("7", "7 days"), ("30", "30 days")], "30"),
        field("fp-amt", "Your money, both sides", "2000"), field("fp-lev", "Leverage", "1"), field("fp-days", "Days open", "30"), picks("order", "Orders", &[("taker", "At once (taker)"), ("maker", "Waiting (maker)")], "taker"),
        sums(v), steps(v), risks(v)
    )
}
fn every(v: &Value) -> String { match v.as_f64().unwrap_or(0.0) { h if h == 1.0 => "every hour".into(), h => format!("every {h:.0} hours") } }
fn capital(t: &str) -> String { let mut c = t.chars(); c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default() }
fn times(n: u64) -> String { match n { 0 => "never changed direction".into(), 1 => "changed direction once".into(), n => format!("changed direction {n} times") } }

fn steps(v: &Value) -> String { format!("<ol>{}</ol>", items(v, "steps").iter().filter_map(|x| x.as_str()).map(|x| format!("<li>{}</li>", esc(x))).collect::<String>()) }

/// The calculator's answer: the past first, the rate now apart, then each side.
fn sums(v: &Value) -> String {
    let r = &v["atRatesReallyPaid"];
    let days = v["days"].as_f64().unwrap_or(0.0) as usize;
    let line = |t: String, x: &Value, class: &str| format!(r#"<div class="{class}"><span>{t}<small>Fees back: {}</small></span><b>{}</b></div>"#, esc(&s(x, "feesBackInWords").to_lowercase()), money(&x["afterFeesUsd"]).unwrap_or_default());
    let mut h: String = WINDOWS.iter().rev().filter(|(k, _)| !r[*k].is_null()).map(|(k, t)| line(format!("As in the last {t}"), &r[*k], "")).collect();
    if h.is_empty() { h = r#"<div><span>At rates really paid<small>Too little is known of the past of this pair</small></span><b class="muted">not known yet</b></div>"#.into(); }
    h += &line("As at this moment".into(), &v["atRateNow"], "fnowl");
    let cash = |x: &Value| x.as_f64().map(|x| if x >= 10_000.0 { usd(x) } else if x.fract().abs() < 0.005 { format!("${}", thousands(x.round() as u64)) } else { format!("${x:.2}") }).unwrap_or_else(|| "not known".into());
    let price = |x: &Value| x.as_f64().map(|x| format!("${}", crate::swap::locale_sig(x, 5)));
    let side = |x: &Value| {
        let name = match (s(x, "side"), x["venue"].as_str()) { ("long", Some(v)) => format!("Long on {}", esc(v)), (_, Some(v)) => format!("Short on {}", esc(v)), _ => "The coin itself".into() };
        let margin = x["maintenanceMarginPct"].as_f64().filter(|_| !x["liquidationPriceUsd"].is_null()).map(|m| format!(" The exchange wants {}% margin to be left ({}).", crate::swap::locale_sig(m, 3), s(x, "maintenanceMarginIs"))).unwrap_or_default();
        format!(r#"<div><span>{name}<small>{} position, {} of your money, {} fees</small></span></div><div><span>Liquidated at<small>{}.{}</small></span><b>{}</b></div>"#, cash(&x["sizeUsd"]), cash(&x["marginUsd"]), cash(&x["feesUsd"]), esc(s(x, "liquidationInWords")), esc(&margin), price(&x["liquidationPriceUsd"]).unwrap_or_else(|| "never by price".into()))
    };
    let notes: String = items(v, "assumptions").iter().filter_map(|x| x.as_str()).map(|x| format!("<li>{}</li>", esc(x))).collect();
    format!(r#"<p class="fcap">Result after {} and {} of fees</p><div class="glist">{h}</div><div class="glist">{}{}</div><details class="lean-d"><summary>How this is counted</summary><ul>{notes}</ul></details>"#, ui::count(days, "day"), cash(&v["feesUsd"]), side(&v["long"]), side(&v["short"]))
}

/// `/market/funding/calc`: the calculator's answer as a fragment, and the steps with its amounts.
pub async fn calc(State(app): State<App>, Query(qm): Q) -> Response {
    let mut a = pair_args(&qm);
    // Text stays text: the tool says what is wrong with it.
    for (k, name) in [("amount", "amountUsd"), ("leverage", "leverage"), ("days", "days")] { a.insert(name.into(), match q(&qm, k) { "" => json!("nothing"), x => json!(x) }); }
    a.insert("orderType".into(), json!(q(&qm, "order")));
    swap_page::fragment(match api(&app, "funding_calc", a).await { Ok(v) => format!(r#"{}<template>{}</template>"#, sums(&v), steps(&v)), Err(e) => note(&e.replace("amountUsd", "Your money").replace("leverage must", "Leverage must").replace("days must", "Days open must"), true) })
}

/// `/market/funding/chart`: the past as bars. Read from the exchanges only when a person looks.
pub async fn chart(State(app): State<App>, Query(qm): Q) -> Response {
    let mut a = pair_args(&qm);
    a.insert("days".into(), json!(q(&qm, "days").parse::<u32>().unwrap_or(30)));
    swap_page::fragment(match api_uncounted(&app, "funding_past", a).await { Ok(v) => bars(&v), Err(e) => note(&e, true) })
}

fn when(v: &Value, hours: bool) -> String {
    v.as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|d| d.format(if hours { "%-d %b %H:%M" } else { "%-d %b" }).to_string()).unwrap_or_default()
}

fn bars(v: &Value) -> String {
    let l = items(v, "bars");
    let known: Vec<f64> = l.iter().filter_map(|b| b["pct"].as_f64()).collect();
    let again = if v["stillReading"] == true { " data-again" } else { "" };
    if known.is_empty() { return format!(r#"<p class="lean-0"{again}>{}</p>"#, if again.is_empty() { "No past payments known for this pair yet. We note them every hour from now on." } else { "Reading the past from the exchanges..." }); }
    let step = v["barHours"].as_i64().unwrap_or(24);
    let hours = step < 24;
    let (hi, lo) = (known.iter().copied().fold(0.0, f64::max), known.iter().copied().fold(0.0, f64::min));
    let all = (hi - lo).max(1e-9);
    let p = |x: f64| format!("{x:+.2}%");
    let one: String = l.iter().map(|b| {
        let t = when(&b["from"], hours);
        match b["pct"].as_f64() {
            Some(x) => format!(r#"<i class="{}" tabindex="-1" data-t="{t}: {}" style="--h:{:.2}%;--b:{:.2}%"></i>"#, if x < 0.0 { "dn" } else { "up" }, p(x), (x.abs() / all * 100.0).max(0.6), if x < 0.0 { (hi / all) * 100.0 } else { (hi - x) / all * 100.0 }),
            None => format!(r#"<i class="no" tabindex="-1" data-t="{t}: not known"></i>"#),
        }
    }).collect();
    let days = v["days"].as_f64().unwrap_or(0.0);
    let have = v["daysCovered"].as_f64().unwrap_or(0.0);
    let sum = v["sumPct"].as_f64().unwrap_or(0.0);
    let total = format!("{} of one side, before fees, {}", p(sum), if have >= days * 0.95 { format!("in the last {}", if days <= 1.0 { "24 hours".into() } else { format!("{days:.0} days") }) } else { format!("in the {} we know", if have < 1.0 { ui::count((have * 24.0).round() as usize, "hour") } else { ui::count(have.floor() as usize, "day") }) });
    let from: Vec<&str> = [&v["sources"]["long"], &v["sources"]["short"]].iter().filter_map(|x| x.as_str()).collect();
    let from = if from.iter().all(|x| x.starts_with("payments")) { "Payments published by the exchanges" } else if from.iter().any(|x| x.starts_with("payments")) { "One side published by the exchange, the other from our own hourly notes" } else { "Our own hourly notes" };
    let table: String = l.iter().rev().map(|b| format!("<tr><td>{}</td><td class=\"n\">{}</td></tr>", when(&b["from"], hours), b["pct"].as_f64().map(p).unwrap_or_else(|| "not known".into()))).collect();
    format!(
        r#"<p class="fread" data-all="{0}"{again}>{0}</p><div class="fbars" role="img" aria-label="{0}">{one}<u style="top:{1:.2}%"></u></div><div class="fax"><span>{2}</span><span>{3}</span></div><p class="muted fs">Each bar is {4}. Highest {5}, lowest {6}. {from}, known since {7}. Times are UTC.</p><details class="lean-d"><summary>Show as numbers</summary><table class="fnum"><tbody>{table}</tbody></table></details>"#,
        esc(&total), hi / all * 100.0, when(&l[0]["from"], hours), when(&v["to"], hours), if step == 24 { "one day".to_string() } else { ui::count(step as usize, "hour") },
        p(known.iter().copied().fold(f64::MIN, f64::max)), p(known.iter().copied().fold(f64::MAX, f64::min)), when(&v["from"], true)
    )
}

const CSS: &str = "
.fwhat{margin:2px 0 16px;max-width:72ch}.fwhat p{margin:0;line-height:1.5}.fwhat p+p{margin-top:4px;font-size:var(--t-sub)}.fcap{margin:18px 0 8px;font-size:var(--t-sub);font-weight:600}.fnow{margin:0;font-size:var(--t-title3);font-weight:600}
main table.lean tr.fr{position:relative}.fa{display:flex;align-items:center;gap:11px;min-width:0}main table.lean tr.fr .fa::after{content:'';position:absolute;inset:0}main table.lean td .fa span>b{font-weight:600}
.fl{display:flex;align-items:center;gap:10px}main table.lean .fl .lgo{width:24px;height:24px;font-size:var(--t-cap)}main :is(table.lean,.glist) .ok{color:var(--green);font-size:inherit}main :is(table.lean,.glist) .bad{color:var(--red);font-size:inherit}
main table.lean .fa small{overflow-wrap:anywhere}main table.lean .fu{display:none}main table.lean tr.fr td.n small{display:block}@media (min-width:641px) and (max-width:1160px){main table.lean :is(tr:has(.fu),tr.fr)>:is(:nth-child(7),:nth-child(8)){display:none}}main table.lean tbody tr.fr:hover td{cursor:pointer}@media (hover:hover){main table.lean tr.fr:hover b{color:var(--blue)}}
@media (max-width:640px){main table.lean:has(tr.fr),main table.lean:has(tr.fr) :is(thead,tbody){display:block}main table.lean:has(tr.fr) thead tr{display:flex;justify-content:space-between;border-bottom:1px solid var(--sep)}main table.lean:has(tr.fr) thead th{border:0}main table.lean:not(.all) tr.fr.rest{display:none}
main table.lean tr.fr:not(.rest),main table.lean.all tr.fr{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:3px 10px;align-items:center;padding:14px 16px;border-bottom:1px solid var(--sep)}main table.lean tr.fr:last-child{border-bottom:0}main table.lean .fu{display:block}main table.lean tr.fr>td{height:auto;padding:0!important;border:0!important}main table.lean tr.fr td small{margin:0;line-height:1.45}main table.lean tr.fr>td:first-child{margin-bottom:4px}main table.lean tr.fr>td.fm{grid-column:1/-1}}
.fleg{display:flex;align-items:center;gap:12px;margin:14px 0}.fleg>div{flex:1;min-width:0}.fleg small{display:block;margin-top:2px;color:var(--mute);font-size:var(--t-foot);line-height:1.4}.fleg .btn{flex:none}
.fleg .lgo img{position:absolute;inset:0;width:100%;height:100%;background:var(--card)}#fp h2{margin:26px 0 8px;font-size:var(--t-title3)}#fp .glist{margin:8px 0}#fp .glist b{text-align:right;white-space:nowrap}#fp .glist small{white-space:normal;line-height:1.4}.fs{margin:6px 0;font-size:var(--t-foot);line-height:1.5}
#fp .fnowl b,#fp .fnowl b span{color:var(--mute);font-weight:400}
.fwarn{list-style:none;margin:14px 0 0;padding:0;display:grid;gap:8px}.fwarn li{position:relative;padding-left:16px;font-size:var(--t-sub);line-height:1.45}.fwarn li::before{content:'';position:absolute;left:0;top:.5em;width:7px;height:7px;border-radius:50%;background:var(--amber)}
.ff{display:grid;gap:7px;min-width:0;margin:0 0 12px}.ff>span{color:var(--mute);font-size:var(--t-foot)}.ff .input{width:100%;height:var(--ctl);box-sizing:border-box}main .ff .picks{margin:0}.fcalc{display:grid;grid-template-columns:2fr 1fr 1fr;gap:10px}@media (max-width:420px){.fcalc{grid-template-columns:1fr 1fr}.fcalc>:first-child{grid-column:1/-1;margin:0}}
.fread{margin:4px 0 10px;font-size:var(--t-sub);font-weight:600;min-height:1.4em}.fbars{position:relative;display:flex;gap:2px;height:150px;touch-action:pan-y}.fbars i{position:relative;flex:1;min-width:0}.fbars i::before{content:'';position:absolute;left:0;right:0;margin:0 auto;max-width:22px;top:var(--b);height:var(--h)}
.fbars .up::before{background:var(--green);border-radius:var(--r-xs) var(--r-xs) 0 0}.fbars .dn::before{background:var(--red);border-radius:0 0 var(--r-xs) var(--r-xs)}.fbars .on::before{opacity:.6}.fbars .no::before{top:0;height:100%;background:var(--fill)}.fbars u{position:absolute;left:0;right:0;height:1px;background:var(--line2)}
.fax{display:flex;justify-content:space-between;margin-top:6px;color:var(--mute);font-size:var(--t-foot)}.fnum{width:100%;margin-top:8px;font-size:var(--t-sub)}#fp ol{margin:0;padding-left:20px;display:grid;gap:8px;line-height:1.5;font-size:var(--t-sub)}#fp [aria-busy=true]{opacity:.5}
";

const JS: &str = r##"(function(){var root=document.getElementById('fp');if(!root||root.dataset.init)return;root.dataset.init='1';
var $=function(i){return document.getElementById(i)},o={credentials:'same-origin',cache:'no-store'},d=root.dataset,t=0,c1=null,c2=null,tries=0;
function pick(n){var b=root.querySelector('[data-pick="'+n+'"] .on');return b?b.dataset.v:''}
function url(p,x){x.symbol=d.symbol;x.long=d.long;x.short=d.short;return '/market/funding/'+p+'?'+new URLSearchParams(x)}
function calc(){if(c1)c1.abort();var c=c1=new AbortController(),out=$('fp-calc');out.setAttribute('aria-busy','true');
fetch(url('calc',{amount:$('fp-amt').value.replace(/[, $]/g,''),leverage:$('fp-lev').value.replace(/x$/i,'').trim(),days:$('fp-days').value.trim(),order:pick('order')}),Object.assign({signal:c.signal},o)).then(function(r){return r.text()}).then(function(h){out.innerHTML=h;out.removeAttribute('aria-busy');var s=out.querySelector('template');if(s)$('fp-steps').innerHTML=s.innerHTML}).catch(function(e){if(e.name!=='AbortError'){out.removeAttribute('aria-busy');window.toast&&toast('Could not calculate. Check your connection.','err')}})}
function chart(){if(c2)c2.abort();var c=c2=new AbortController(),out=$('fp-chart');out.setAttribute('aria-busy','true');
fetch(url('chart',{days:pick('days')}),Object.assign({signal:c.signal},o)).then(function(r){return r.text()}).then(function(h){out.innerHTML=h;out.removeAttribute('aria-busy');if(out.querySelector('[data-again]')&&tries++<5)setTimeout(function(){if(c2===c)chart()},4000)}).catch(function(e){if(e.name!=='AbortError'){out.innerHTML='<p class="lean-0">The past could not be read. Try again in a minute.</p>';out.removeAttribute('aria-busy')}})}
root.addEventListener('input',function(e){if(e.target.closest('.ff')){clearTimeout(t);t=setTimeout(calc,350)}});
root.addEventListener('click',function(e){var b=e.target.closest('[data-pick] button');if(!b)return;b.parentNode.querySelectorAll('button').forEach(function(x){x.classList.toggle('on',x===b);x.setAttribute('aria-pressed',x===b)});if(b.parentNode.dataset.pick==='days'){tries=0;chart()}else calc()});
/* The bar under the finger or the mouse says its day and number in the line above. */
function read(e){var out=$('fp-chart'),l=out.querySelector('.fread'),w=out.querySelector('.fbars');if(!l||!w)return;var i=null;if(e){var r=w.getBoundingClientRect(),b=w.querySelectorAll('i'),k=Math.floor((e.clientX-r.left)/r.width*b.length);if(e.clientY>=r.top-10&&e.clientY<=r.bottom+10&&k>=0&&k<b.length)i=b[k]}w.querySelectorAll('.on').forEach(function(x){x.classList.remove('on')});if(i)i.classList.add('on');l.textContent=i?i.dataset.t:l.dataset.all}
['pointermove','pointerdown'].forEach(function(n){$('fp-chart').addEventListener(n,read)});$('fp-chart').addEventListener('pointerleave',function(){read()});
chart()})();"##;

#[cfg(test)]
mod tests {
    use super::*;

    fn o() -> Value {
        json!({ "symbol": "XYZ", "longVenue": "Gate", "shortVenue": "KuCoin", "spreadAprPct": 400.0, "perSideUsd": 1000.0, "steady": null, "knownInWords": "Known for 3 hours so far", "earned": { "last24h": null, "last7d": null, "last30d": null }, "warnings": [],
            "long": { "venue": "Gate", "logo": "/logo/exchange/gate", "nowInWords": "you get 5.2% a day" }, "short": { "venue": "KuCoin", "logo": null, "nowInWords": "you pay 0.50% a day" }, "logo": null })
    }

    #[test]
    fn a_row_says_who_pays_and_never_leads_with_the_rate_now() {
        let mut v = o();
        let h = row(&v);
        assert!(h.contains("Long on Gate, you get 5.2% a day") && h.contains("Short on KuCoin, you pay 0.50% a day"));
        // No past: since when we watch, and no number in its place.
        assert!(h.contains("Known for 3 hours so far") && !h.contains("$0"));
        v["earned"]["last24h"] = json!({ "afterFeesUsd": -4.2 });
        v["earned"]["last7d"] = json!({ "afterFeesUsd": 22.0 });
        let h = row(&v);
        assert!(h.contains("-$4.20") && h.contains("+$22.00") && h.find("-$4.20") < h.find("a year"));
        assert!(!h.contains("Turned"));
        v["earned"]["last7d"]["signChanges"] = json!(22);
        assert!(row(&v).contains("Turned 22 times in 7 days"));
        v["long"] = json!({ "venue": null });
        assert!(row(&v).contains("Hold the coin itself, it pays nothing"));
        // The size of the smaller side, and "not told" where an exchange does not say; a fund says what it is.
        (v["smallerSideVolume24hUsd"], v["assetKind"], v["assetName"]) = (json!(5_200_000), json!("fund"), json!("GraniteShares 2x Short NVDA Daily ETF"));
        let h = row(&v);
        assert!(h.contains(&usd(5.2e6)) && h.contains("not told") && h.contains("2x Short NVDA"));
        assert!(table(&json!({ "opportunities": [v] }), 5).contains("What $1,000 on each side"));
    }

    #[test]
    fn names_from_outside_are_escaped() {
        let mut v = o();
        v["symbol"] = json!("<b>&\"");
        v["long"]["venue"] = json!("<i>");
        assert!(!row(&v).contains("<b>&\"") && !row(&v).contains("on <i>"));
        assert!(pic(&json!("\"><script>"), "").contains("&quot;"));
    }

    #[test]
    fn bars_say_what_is_not_known() {
        let bar = |d: u32, p: Value| json!({ "from": format!("2026-12-{d:02}T00:00:00+00:00"), "pct": p });
        let v = json!({ "days": 30, "barHours": 24, "daysCovered": 2.0, "sumPct": 0.5, "from": "2026-12-02T00:00:00+00:00", "to": "2026-12-04T00:00:00+00:00", "sources": { "long": null, "short": "our own hourly notes" }, "bars": [bar(1, Value::Null), bar(2, json!(-0.5)), bar(3, json!(1.0))] });
        let h = bars(&v);
        assert!(h.contains("1 Dec: not known") && h.contains("2 Dec: -0.50%") && h.contains("in the 2 days we know") && h.contains("Our own hourly notes"));
        assert!(bars(&json!({ "bars": [], "stillReading": false })).contains("No past payments known"));
        assert!(bars(&json!({ "bars": [], "stillReading": true })).contains("data-again"));
    }
}
