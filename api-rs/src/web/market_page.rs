//! `/market`: what needs attention right now (`market_now`), then one list at a time: gas, stablecoins, funding, price gaps
//! and hacks. `/intel`, `/scanners` and `/funding` lead here. Every number comes from an API tool.

use super::*;

/// Path under /market, name on the pill, what the list is for (page title and description).
const VIEWS: [(&str, &str, &str, &str); 5] = [
    ("", "Gas", "Crypto Market Today: Lost Pegs, Hacks and Gas Fees", "What needs attention in crypto right now: stablecoins off their peg, fresh hacks, big price gaps, and what a swap costs on each chain."),
    ("stablecoins", "Stablecoins", "Stablecoin Prices, Supply and Lost Pegs", "Every big stablecoin with its live price, its supply and how that changed in 7 days, and staked ETH tokens that trade off their value."),
    ("funding", "Funding", "Funding Rate Arbitrage and Perp Funding Rates Today", "Where funding rates differ most between perp exchanges, what the difference pays a year, and how long the fees take to come back."),
    ("price-gaps", "Price gaps", "Crypto Price Gaps Between Chains, Live", "Tokens that cost more on one chain than on another, with the gap and what is left of a $5,000 trade after gas and price impact."),
    ("hacks", "Hacks", "Recent DeFi Hacks and What They Cost", "The latest DeFi hacks: which protocol, when, how it was done and how much was lost."),
];

pub async fn index(app: State<App>, qm: Q) -> Response {
    render(app, String::new(), qm).await
}
pub async fn view(app: State<App>, Path(v): Path<String>, qm: Q) -> Response {
    if v == "gas" {
        return redirect_perm("/market");
    }
    if !VIEWS.iter().any(|x| x.0 == v) {
        return StatusCode::NOT_FOUND.into_response();
    }
    render(app, v, qm).await
}

/// The old pages. `/funding` keeps its filters and its search.
pub async fn from_intel() -> Response {
    redirect_perm("/market")
}
pub async fn from_funding(Query(qm): Q) -> Response {
    let rest = qs(&[("q", if q(&qm, "q").is_empty() { q(&qm, "symbol") } else { q(&qm, "q") }.to_string()), ("mode", q(&qm, "mode").to_string())]);
    redirect_perm(&format!("/market/funding{}{rest}", if rest.is_empty() { "" } else { "?" }))
}

/// A cost in dollars, short: cents need no more than two digits that say something.
fn cost(v: &Value) -> String {
    match v.as_f64() {
        None => "not known".into(),
        Some(x) if x < 0.0001 => "<$0.0001".into(),
        Some(x) if x < 0.01 => format!("${x:.4}"),
        Some(x) => format!("${x:.2}"),
    }
}
fn price(v: &Value) -> String {
    match v.as_f64().filter(|x| *x > 0.0) {
        None => "not known".into(),
        Some(x) if x >= 100.0 => usd(x),
        Some(x) if x >= 0.1 => format!("${x:.4}"),
        Some(x) if x >= 0.001 => format!("${x:.5}"),
        // Too small for a fixed number of places: as many as it needs.
        Some(x) => format!("${x:.0$}", (3 - x.log10().floor() as i32).clamp(4, 14) as usize),
    }
}
fn known(v: &Value) -> String {
    v.as_f64().filter(|x| *x > 0.0).map(usd).unwrap_or_else(|| "not known".into())
}
fn signed(v: &Value) -> String {
    v.as_f64().map(|x| if x.abs() < 0.05 { "0%".to_string() } else { format!("{x:+.1}%") }).unwrap_or_else(|| "not known".into())
}
fn rows(v: &Value, k: &str) -> Vec<Value> {
    v[k].as_array().cloned().unwrap_or_default()
}
fn none(text: &str) -> String {
    format!(r#"<p class="lean-0">{}</p>"#, esc(text))
}
fn foot(text: &str) -> String {
    format!(r#"<p class="lean-n">{}</p>"#, esc(text))
}
fn chain_cell(name: &str, sub: &str) -> String {
    format!(r#"<img src="/logo/chain/{}" alt="" width="20" height="20" loading="lazy" onerror="this.remove()">{}{}"#, urlenc(name), esc(name), if sub.is_empty() { String::new() } else { format!("<small>{}</small>", esc(sub)) })
}

/// The news on top. On the first view the worst one leads and the rest follow; on the other views one line keeps it in sight.
fn news(v: &Result<Value, String>, first: bool) -> String {
    let Ok(v) = v else { return if first { r#"<section class="now"><p class="now-m">Could not check the market just now. Try again in a minute.</p></section>"#.into() } else { String::new() } };
    let all = rows(v, "alerts");
    let words = |k: &str| v[k].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect::<Vec<_>>();
    let join = |l: &[&str], last: &str| match l { [] => String::new(), [a] => a.to_string(), [a @ .., z] => format!("{} {last} {z}", a.join(", ")) };
    if !first {
        let Some(a) = all.first() else { return String::new() };
        let more = if all.len() > 1 { format!(", and {} more", all.len() - 1) } else { String::new() };
        return format!(r#"<a class="now-s {}" href="/market">{}{more}</a>"#, esc(s(a, "level")), esc(s(a, "title")));
    }
    let row = |a: &Value| format!(r#"<a class="{}" href="{}"><b>{}</b><span>{}</span></a>"#, esc(s(a, "level")), esc(s(a, "link")), esc(s(a, "title")), esc(s(a, "detail")));
    let missing = words("notChecked");
    let mut h = String::from(r#"<section class="now">"#);
    if all.is_empty() {
        let seen = words("checked");
        h.push_str(&if seen.is_empty() { r#"<p class="now-q">Still reading the market</p>"#.to_string() } else { format!(r#"<p class="now-q">{}</p><p class="now-m">Nothing unusual in {}.</p>"#, if missing.is_empty() { "All quiet" } else { "Quiet so far" }, esc(&join(&seen, "or"))) });
    } else {
        h.push_str(&all.iter().take(5).map(row).collect::<String>());
        if all.len() > 5 {
            h.push_str(&format!(r#"<details><summary>Show {} more</summary>{}</details>"#, all.len() - 5, all[5..].iter().map(row).collect::<String>()));
        }
    }
    let mut quiet = Vec::new();
    if let (Some(x), label) = (v["mood"]["value"].as_u64(), s(&v["mood"], "classification")) {
        quiet.push(format!("Market mood: {}, {x} of 100.", label.to_lowercase()));
    }
    if !missing.is_empty() {
        quiet.push(format!("Not read yet: {}.", join(&missing, "and")));
    }
    if !quiet.is_empty() {
        h.push_str(&format!(r#"<p class="now-m">{}</p>"#, esc(&quiet.join(" "))));
    }
    h.push_str("</section>");
    h
}

fn gas(v: &Value) -> String {
    let body: Vec<String> = rows(v, "chains").iter().map(|c| {
        let e = &c["estCostUsd"];
        format!(r#"<tr><td>{}</td><td class="n"><b>{}</b></td><td class="n">{}</td><td class="n xs">{}</td><td class="n xs">{}</td></tr>"#, chain_cell(s(c, "chain"), ""), cost(&e["swap"]), cost(&e["lpMint"]), cost(&e["transfer"]),
            c["gasPriceGwei"].as_f64().map(|g| if g < 0.001 { "<0.001 gwei".into() } else { format!("{} gwei", crate::pools::num_text((g * 1000.0).round() / 1000.0)) }).unwrap_or_default())
    }).collect();
    if body.is_empty() { return none("Gas could not be read just now."); }
    ui::lean(r#"<th>Chain</th><th class="n">Swap</th><th class="n">Add liquidity</th><th class="n xs">Send</th><th class="n xs">Gas price</th>"#, &body, 12)
}

fn stablecoins(v: &Value, pegs: &Value) -> String {
    let body: Vec<String> = rows(v, "stablecoins").iter().map(|c| format!(r#"<tr><td><b>{}</b><small>{}</small></td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td></tr>"#, esc(s(c, "symbol")), esc(s(c, "name")), price(&c["priceUsd"]), known(&c["mcapUsd"]), signed(&c["change7dPct"]))).collect();
    let mut h = if body.is_empty() { none("Stablecoins could not be read just now.") } else { ui::lean(r#"<th>Stablecoin</th><th class="n">Price</th><th class="n">Supply</th><th class="n">In 7 days</th>"#, &body, 10) };
    if let Some(t) = v["totalStablecoinMcapUsd"].as_f64().filter(|x| *x > 0.0) {
        h.push_str(&foot(&format!("All stablecoins together: {}.", usd(t))));
    }
    let off: Vec<String> = rows(pegs, "alerts").iter().filter(|a| a["category"] != "stablecoin").map(|a| format!(r#"<tr><td><a href="/scan?chain={}&amp;token={}"><b>{}</b></a><small>{}</small></td><td class="n">{}</td><td class="n">{}</td></tr>"#, urlenc(crate::scanners::site_chain(s(a, "chain")).as_str()), urlenc(s(a, "address")), esc(s(a, "symbol")), esc(s(a, "chain")), price(&a["priceUsd"]), signed(&a["deviationPct"]))).collect();
    if !off.is_empty() {
        h.push_str("<h2>Staked ETH off its value</h2>");
        h.push_str(&ui::lean(r#"<th>Token</th><th class="n">Price</th><th class="n">Off by</th>"#, &off, 10));
    }
    h
}

fn funding(v: &Value, rates: &Value, coin: &str) -> String {
    let leg = |name: &str, url: &str, apr: &Value| format!(r#"<a href="{}" target="_blank" rel="noopener">{}</a><small>{}</small>"#, esc(url), esc(&cap(name)), signed(apr));
    let body: Vec<String> = rows(v, "opportunities").iter().map(|o| {
        let spot = s(o, "kind") == "spot_vs_perp";
        let days = o["breakEvenDays"].as_f64().map(|d| if d < 1.0 { ui::count((d * 24.0).ceil().max(1.0) as usize, "hour") } else { ui::count(d.ceil() as usize, "day") }).unwrap_or_else(|| "not known".into());
        format!(r#"<tr><td><b>{}</b></td><td>{}</td><td>{}</td><td class="n"><b>{}</b></td><td class="n xs">{days}</td></tr>"#, esc(s(o, "symbol")),
            if spot { r#"The coin itself<small>pays nothing</small>"#.to_string() } else { leg(s(o, "longVenue"), s(o, "longTradeUrl"), &o["longAprPct"]) },
            leg(s(o, "shortVenue"), s(o, "shortTradeUrl"), &o["shortAprPct"]), pct(&o["spreadAprPct"]))
    }).collect();
    let live = v["reporting"].as_u64().unwrap_or(0);
    let mut h = if !body.is_empty() {
        ui::lean(r#"<th>Coin</th><th>Go long</th><th>Go short</th><th class="n">Pays a year</th><th class="n xs">Fees back in</th>"#, &body, 12)
    } else if live == 0 {
        none("No exchange has been read yet. The first rates take a few minutes.")
    } else if coin.is_empty() {
        none("No difference worth a trade right now.")
    } else {
        none(&format!("No difference worth a trade for {coin}."))
    };
    if !body.is_empty() && coin.is_empty() {
        h.push_str(&foot("Left out: coins whose two prices differ by more than 3%."));
    }
    let each: Vec<String> = rows(rates, "rates").iter().map(|r| format!(r#"<tr><td><a href="{}" target="_blank" rel="noopener">{}</a></td><td class="n"><b>{}</b></td><td class="n">{}</td><td class="n xs">{}</td></tr>"#, esc(s(r, "tradeUrl")), esc(&cap(s(r, "venue"))), signed(&r["aprPct"]), r["rate8hPct"].as_f64().map(|x| format!("{x:+.4}%")).unwrap_or_default(), known(&r["openInterestUsd"]))).collect();
    if !each.is_empty() {
        h.push_str(&format!("<h2>{} on each exchange</h2>", esc(coin)));
        h.push_str(&ui::lean(r#"<th>Exchange</th><th class="n">Rate a year</th><th class="n">In 8 hours</th><th class="n xs">Open interest</th>"#, &each, 20));
    }
    let risks: String = rows(v, "risks").iter().filter_map(|r| r.as_str()).map(|r| format!("<li>{}</li>", esc(r))).collect();
    if !risks.is_empty() {
        h.push_str(&format!(r#"<details class="lean-d"><summary>What can go wrong</summary><ul>{risks}</ul></details>"#));
    }
    h
}

fn gaps(v: &Value, live: bool) -> String {
    let body: Vec<String> = rows(v, "opportunities").iter().filter(|g| g["kind"] == "chain_to_chain").map(|g| {
        let (b, e) = (&g["buy"], &g["sell"]);
        format!(r#"<tr><td><a href="/scan?chain={}&amp;token={}"><b>{}</b></a></td><td>{}</td><td>{}</td><td class="n"><b>{}</b></td><td class="n xs">{}</td></tr>"#, urlenc(&crate::scanners::site_chain(s(b, "chain"))), urlenc(s(b, "address")), esc(s(g, "symbol")),
            chain_cell(s(b, "chain"), &price(&b["priceUsd"])), chain_cell(s(e, "chain"), &price(&e["priceUsd"])), pct(&g["gapPct"]), usd_v(&g["estNetProfitUsd"]))
    }).collect();
    if body.is_empty() { return none(if live { "No gap worth a trade right now." } else { "Prices are not read yet. Look again in a minute." }); }
    ui::lean(&format!(r#"<th>Token</th><th>Cheaper on</th><th>Dearer on</th><th class="n">Gap</th><th class="n xs">Left on {}</th>"#, v["tradeSizeUsd"].as_f64().map(|x| format!("${}", thousands(x as u64))).unwrap_or_default()), &body, 12)
        + &foot("Pool and bridge fees still come off. Check that both are the same token.")
}

fn hacks(v: &Value) -> String {
    let body: Vec<String> = rows(v, "hacks").iter().map(|k| {
        let day = k["timestamp"].as_i64().and_then(|t| chrono::DateTime::from_timestamp(t, 0)).map(|d| d.format("%-d %b").to_string()).unwrap_or_default();
        let how = sentence(if s(k, "technique").is_empty() { s(k, "classification") } else { s(k, "technique") });
        let name = if s(k, "source").starts_with("http") { format!(r#"<a href="{}" target="_blank" rel="noopener nofollow"><b>{}</b></a>"#, esc(s(k, "source")), esc(s(k, "protocol"))) } else { format!("<b>{}</b>", esc(s(k, "protocol"))) };
        format!(r#"<tr><td>{name}<small>{}{day}</small></td><td class="w xs">{}</td><td class="n"><b>{}</b></td></tr>"#, if how.is_empty() { String::new() } else { format!(r#"<span class="us in">{}, </span>"#, esc(&how)) }, esc(&how), known(&k["amountUsd"]).replace("not known", "Not known"))
    }).collect();
    if body.is_empty() { return none("The list of hacks could not be read just now."); }
    ui::lean(r#"<th>Protocol</th><th class="xs">How</th><th class="n">Lost</th>"#, &body, 12)
}

/// "Missing Input Validation" to "Missing input validation"; short names in capitals stay, and "Unknown" says nothing.
fn sentence(x: &str) -> String {
    if x.eq_ignore_ascii_case("unknown") { return String::new(); }
    x.split_whitespace().enumerate().map(|(i, w)| if i > 0 && w.chars().skip(1).all(|c| !c.is_uppercase()) { w.to_lowercase() } else { w.to_string() }).collect::<Vec<_>>().join(" ")
}

/// "hyperliquid" to "Hyperliquid"; names with their own capitals stay.
fn cap(n: &str) -> String {
    let mut c = n.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

async fn render(State(app): State<App>, view: String, Query(qm): Q) -> Response {
    static CACHE: std::sync::LazyLock<std::sync::RwLock<HashMap<String, (std::time::Instant, String)>>> = std::sync::LazyLock::new(Default::default);
    let (coin, mode) = if view == "funding" { (q(&qm, "q").to_uppercase(), q(&qm, "mode")) } else { (String::new(), "") };
    let mode = if ["perp_vs_perp", "spot_vs_perp"].contains(&mode) { mode } else { "" };
    let plain = coin.is_empty() && mode.is_empty();
    if plain && let Some(hit) = CACHE.read().ok().and_then(|g| g.get(&view).filter(|(t, _)| t.elapsed().as_secs() < 60).map(|(_, h)| h.clone())) {
        return ok(hit, "public, max-age=60");
    }
    let one = |tool: &'static str, a: Map<String, Value>| { let app = &app; async move { api_uncounted(app, tool, a).await.unwrap_or_else(|_| json!({})) } };
    let list = async {
        match view.as_str() {
            "stablecoins" => {
                let (v, p) = futures::join!(one("stablecoin_flows", args(&[("limit", json!(30))])), one("depeg_watch", Map::new()));
                (stablecoins(&v, &p), vec!["stablecoin_flows", "depeg_watch"], None)
            }
            "funding" => {
                let mut a = args(&[("mode", json!(mode)), ("symbol", json!(coin)), ("limit", json!(40))]);
                if coin.is_empty() { a.insert("maxPriceGapPct".into(), json!(3)); }
                let rates = async { if coin.is_empty() { json!({}) } else { one("funding_rates", args(&[("symbol", json!(coin)), ("limit", json!(50))])).await } };
                let (v, r) = futures::join!(one("funding_arb", a), rates);
                let top = v["opportunities"][0].clone();
                (funding(&v, &r, &coin), vec!["funding_arb", "funding_rates"], Some(top).filter(|t| plain && t.is_object()))
            }
            "price-gaps" => {
                let (v, p) = futures::join!(one("price_gap_scan", args(&[("minGapPct", json!(1)), ("minNetProfitUsd", json!(1)), ("minPoolTvlUsd", json!(100_000)), ("limit", json!(40))])), one("depeg_watch", Map::new()));
                (gaps(&v, p["reporting"].as_u64().unwrap_or(0) > 0), vec!["price_gap_scan"], None)
            }
            "hacks" => (hacks(&one("defi_hacks", args(&[("limit", json!(40))])).await), vec!["defi_hacks"], None),
            _ => (gas(&one("gas_prices", Map::new()).await), vec!["gas_prices"], None),
        }
    };
    let (now, (list, tools, top)) = futures::join!(api_uncounted(&app, "market_now", Map::new()), list);

    let (_, name, title, desc) = VIEWS.iter().find(|x| x.0 == view).copied().unwrap_or(VIEWS[0]);
    let pills: String = VIEWS.iter().map(|(p, n, ..)| format!(r#"<a href="/market{}{p}"{}>{n}</a>"#, if p.is_empty() { "" } else { "/" }, if *p == view { r#" class="on" aria-current="page""# } else { "" })).collect();
    let bar = if view == "funding" {
        let kinds: Vec<(String, String)> = [("", "All"), ("perp_vs_perp", "Perp and perp"), ("spot_vs_perp", "Coin and perp")].iter().map(|(k, l)| (k.to_string(), l.to_string())).collect();
        ui::Bar { action: "/market/funding", search: Some((&coin, "Coin, like BTC")), filters: vec![ui::Pick { name: "mode", title: "Pair", cur: mode, none: "", opts: &kinds, logos: &[] }], ..Default::default() }.html()
    } else {
        String::new()
    };
    let body = format!(
        r#"<h1 class="sr">Market: {name}</h1>{}<div class="lean-top"><nav class="picks" aria-label="Lists">{pills}</nav>{bar}</div>{list}<p class="lean-n"><a href="/try?tool={}">Get this by API</a></p>"#,
        news(&now, view.is_empty()), if view.is_empty() { "market_now" } else { tools[0] }
    );

    let canon = if view.is_empty() { "/market".to_string() } else { format!("/market/{view}") };
    let top_title = top.as_ref().and_then(|t| t["spreadAprPct"].as_f64()).map(|x| format!("Funding Rate Arbitrage Today: Up to {x:.0}% APR"));
    let mut pg = Page::new(top_title.as_deref().unwrap_or(title), "market", None);
    pg.desc = Some(desc);
    pg.canonical = Some(&canon);
    pg.tools.push("market_now");
    pg.tools.extend(tools);
    let html = pg.render(&body);
    // A list that could not be read is asked for again at the next visit.
    if plain && !list.contains("lean-0") && now.is_ok_and(|v| v["notChecked"].as_array().is_some_and(|a| a.is_empty())) && let Ok(mut g) = CACHE.write() {
        g.insert(view, (std::time::Instant::now(), html.clone()));
    }
    ok(html, "public, max-age=30")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn news_never_calls_unread_quiet() {
        let quiet = json!({ "alerts": [], "checked": ["lost pegs", "gas"], "notChecked": [], "mood": null });
        assert!(news(&Ok(quiet), true).contains("All quiet"));
        let part = json!({ "alerts": [], "checked": ["gas"], "notChecked": ["lost pegs", "hacks"] });
        let h = news(&Ok(part), true);
        assert!(h.contains("Quiet so far") && h.contains("Not read yet: lost pegs and hacks.") && !h.contains("All quiet"));
        let nothing = json!({ "alerts": [], "checked": [], "notChecked": ["gas"] });
        assert!(news(&Ok(nothing), true).contains("Still reading"));
    }

    #[test]
    fn unknown_is_never_zero() {
        assert_eq!(cost(&Value::Null), "not known");
        assert_eq!(known(&json!(0)), "not known");
        assert_eq!(cost(&json!(0.00001)), "<$0.0001");
        assert!(gaps(&json!({}), false).contains("not read yet") && gaps(&json!({}), true).contains("No gap"));
    }
}
