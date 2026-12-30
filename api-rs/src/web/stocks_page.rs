//! `/tokenized-stocks`: every stock, gold, bond and fund that exists as a token, with its price, the money in its pools,
//! who may buy it and where. One list (`rwa_tokens`); a row opens to its issuer, its chains and how to buy. The second
//! view, `/tokenized-stocks/perpetuals`, has perps on stocks (`stock_markets`). `/rwa` and the older pages lead here.

use super::*;

/// Path, pill, asset types for the tool, page title, description.
const VIEWS: [(&str, &str, &str, &str, &str); 5] = [
    ("", "All", "", "Tokenized Stocks, Gold, Bonds and Funds: Prices and Where to Buy", "Every stock, gold, bond and fund you can buy as a token: live price, issuer, chain, money in its pools and who is allowed to buy."),
    ("stocks", "Stocks", "stock,etf,pre-ipo", "Tokenized Stocks: NVIDIA, Apple, Tesla and More, Where to Buy", "Tokenized company shares and ETFs from Coinbase, Ondo, xStocks, Robinhood and others: price, chain, money in pools and who may buy."),
    ("gold", "Gold", "gold,silver,commodity", "Tokenized Gold and Silver: Prices and Where to Buy", "Gold, silver and other metals as tokens (XAUT, PAXG and more): live price, issuer, chain, money in pools and who may buy."),
    ("bonds", "Bonds and funds", "treasury,government-bond,money-market-fund,fund,credit", "Tokenized Treasuries, Bonds and Funds: Yield and Who May Buy", "US Treasuries, money market funds, bonds and private credit as tokens: yield, price, issuer, chain and who is allowed to buy."),
    ("perpetuals", "Stock perps", "", "Stock and Index Perps: Prices, Funding and Open Interest", "Perps on stocks, ETFs and indexes: price, funding a year and open interest on each exchange."),
];

pub async fn index(app: State<App>, Query(qm): Q) -> Response {
    assets(app, "", qm).await
}
pub async fn view(app: State<App>, Path(v): Path<String>, Query(qm): Q) -> Response {
    match v.as_str() {
        "perpetuals" => perps(app, q(&qm, "q").to_uppercase()).await,
        "stocks" | "gold" | "bonds" => assets(app, VIEWS.iter().find(|x| x.0 == v).map_or("", |x| x.0), qm).await,
        // The five pages this place had before.
        "venues" | "networks" | "issuers" => {
            let rest = qs(&[("chain", q(&qm, "chain").to_string())]);
            redirect_perm(&format!("/tokenized-stocks{}{rest}", if rest.is_empty() { "" } else { "?" }))
        }
        t => stock(app, t).await,
    }
}

/// The page of one stock, fund or metal with a ticker.
pub(super) fn path_of(ticker: &str) -> String {
    format!("/tokenized-stocks/{}", urlenc(&ticker.to_lowercase()))
}

/// `/tokenized-stocks/nvda`: every issuer's version of one stock, who may buy it, and its perps.
async fn stock(State(app): State<App>, t: &str) -> Response {
    let sym = t.to_uppercase();
    if t.len() > 12 || !t.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
        return StatusCode::NOT_FOUND.into_response();
    }
    if t != t.to_lowercase() {
        return redirect_perm(&path_of(t));
    }
    let (v, r) = futures::join!(
        api(&app, "rwa_tokens", args(&[("query", json!(sym)), ("groupBy", json!("asset")), ("sortBy", json!("pools")), ("limit", json!(100))])),
        funding_page::rates_of(&sym),
    );
    let Some(a) = v.ok().and_then(|v| v["assets"].as_array().and_then(|l| l.iter().find(|a| s(a, "ticker").eq_ignore_ascii_case(&sym)).cloned())) else { return StatusCode::NOT_FOUND.into_response() };
    let name = s(&a, "plainName");
    let versions: Vec<&Value> = a["versions"].as_array().into_iter().flatten().collect();
    let price = a["priceUsd"].as_f64().filter(|x| *x > 0.0).map(usd);
    let title = format!("{name} ({sym}) as a token: {}where to buy", price.as_ref().map(|p| format!("{p}, ")).unwrap_or_default());
    let desc = format!("{name} ({sym}) as a crypto token: {}{}, contract addresses, money in pools, who may buy, and funding of {sym} perps.", price.as_ref().map(|p| format!("{p} now, ")).unwrap_or_default(), ui::count(versions.len(), "version"));
    let rows: Vec<String> = versions.iter().map(|v| version_row(v, true)).collect();
    let head = r#"<th>Issuer</th><th class="n">Price</th><th class="n xs">In pools</th><th class="xs">Chain</th><th class="xs">Who may buy</th><th></th>"#;
    let mut perps: Vec<&Value> = r["rates"].as_array().into_iter().flatten().filter(|x| s(x, "symbol").eq_ignore_ascii_case(&sym)).collect();
    perps.sort_by(|a, b| b["openInterestUsd"].as_f64().unwrap_or(0.0).total_cmp(&a["openInterestUsd"].as_f64().unwrap_or(0.0)));
    let perp = if perps.is_empty() { String::new() } else { format!("<h2>{sym} perps</h2>{}", funding_page::rate_table(&perps)) };
    let path = path_of(&sym);
    let body = format!(
        r#"<h1>{} <span class="muted">{sym}</span></h1>{}{perp}<p class="lean-n">Rules differ per country. Read the issuer's terms before you buy. <a href="/tokenized-stocks">All stocks, gold and bonds</a></p>{}"#,
        esc(name), ui::lean(head, &rows, 99), ui::answers(&format!("About {name} tokens"), &answers::stock(&a, &r, &sym))
    );
    let mut pg = Page::new(&title, "tokenized-stocks", None);
    pg.desc = Some(&desc);
    pg.canonical = Some(&path);
    pg.tools.extend(["rwa_tokens", "funding_rates"]);
    ok(pg.render(&body), "public, max-age=60")
}
/// `/rwa` with its type, chain and search.
pub async fn from_rwa(Query(qm): Q) -> Response {
    let ty = q(&qm, "type").to_lowercase();
    let v = if ty.is_empty() { None } else { VIEWS.iter().find(|x| x.2.split(',').any(|t| t == ty)) };
    let rest = qs(&[("q", q(&qm, "q").to_string()), ("chain", q(&qm, "chain").to_string())]);
    redirect_perm(&format!("/tokenized-stocks{}{}{rest}", v.map(|v| format!("/{}", v.0)).unwrap_or_default(), if rest.is_empty() { "" } else { "?" }))
}

fn pills(view: &str) -> String {
    VIEWS.iter().map(|(p, n, ..)| format!(r#"<a href="/tokenized-stocks{}{p}"{}>{n}</a>"#, if p.is_empty() { "" } else { "/" }, if *p == view { r#" class="on" aria-current="page""# } else { "" })).collect()
}
/// "bsc" as people know it.
fn chain_label(c: &str) -> String {
    crate::overview::chain_name(c)
}
fn who(us: &str) -> &'static str {
    match us { "no" => "Not for US people", "yes" => "US people allowed", "depends" => "Depends", _ => "Not known" }
}
fn money(v: &Value) -> String {
    v.as_f64().filter(|x| *x > 0.0).map(usd).unwrap_or_default()
}

/// The same on a phone, under the name: only a rule that is known. The opened row says the rest.
fn who_line(us: &str) -> &'static str {
    match us { "no" | "yes" => who(us), _ => "" }
}
fn to_chain(c: &str) -> String {
    crate::scanners::site_chain(&chain_label(c))
}
/// The token's logo over its first letter; the letter stays when there is no logo.
fn logo(name: &str, main: &Value) -> String {
    let letter: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
    let img = if s(main, "address").is_empty() { String::new() } else { format!(r#"<img src="/logo/token/{}/{}" alt="" width="32" height="32" loading="lazy" decoding="async" style="opacity:0" onload="this.style.opacity=1" onerror="this.remove()">"#, urlenc(&to_chain(s(main, "chain"))), urlenc(s(main, "address"))) };
    format!(r#"<span class="lgo" aria-hidden="true">{}{img}</span>"#, esc(&letter))
}
fn price_of(v: &Value) -> String {
    v.as_f64().filter(|x| *x > 0.0).map(usd).unwrap_or_else(|| "not known".into())
}
fn swap_of(t: &Value) -> String {
    let main = &t["mainChain"];
    if t["canSwapOnBtb"] == true { format!(r#"<a class="btn" href="/swap?chain={}&amp;to={}">Swap</a>"#, urlenc(&to_chain(s(main, "chain"))), urlenc(s(main, "address"))) } else { String::new() }
}
fn by_issuer(t: &Value) -> String {
    match s(t, "issuer") { "" => esc(s(t, "symbol")), i => format!("{} by {}", esc(s(t, "symbol")), esc(i)) }
}
fn chain_of(first: &str, more: usize) -> String {
    format!(r#"<img src="/logo/chain/{}" alt="" width="20" height="20" loading="lazy" onerror="this.remove()">{}{}"#, urlenc(first), esc(&chain_label(first)), if more > 0 { format!(r#" <span class="muted">and {more} more</span>"#) } else { String::new() })
}

/// What a row of one token opens to: who may buy in full, how, and where the token lives.
fn details(t: &Value) -> String {
    let (acc, main) = (&t["access"], &t["mainChain"]);
    let line = |k: &str, v: &str| if v.is_empty() { String::new() } else { format!("<p><b>{k}:</b> {}</p>", esc(v)) };
    let mut h = if acc["usPersons"].is_string() { format!("{}{}{}", line("US people", s(acc, "usPersons")), line("ID check", s(acc, "kyc")), line("How to buy", s(acc, "howToBuy"))) } else { line("Who may buy", "not known. Check the issuer's terms first") };
    h.push_str(&line("All tokens together", &money(&t["marketCapUsdAllChains"])));
    h.push_str(&line("On", &t["chains"].as_array().into_iter().flatten().map(|c| chain_label(s(c, "chain"))).collect::<Vec<_>>().join(", ")));
    let mut links = String::new();
    let pools = t["poolCount"].as_u64().unwrap_or(0) as usize;
    if pools > 0 { links.push_str(&format!(r#"<a href="/pools?q={}">{}</a>"#, urlenc(s(t, "symbol")), ui::count(pools, "pool"))); }
    if !s(main, "address").is_empty() { links.push_str(&format!(r#"<a href="/scan?chain={}&amp;token={}">Check the token</a>"#, urlenc(&to_chain(s(main, "chain"))), urlenc(s(main, "address")))); }
    format!(r#"{h}<div class="tkn">{links}</div>"#)
}

/// "xStocks, wrapped" beside "xStocks (Backed)", so an issuer does not stand there twice without a reason.
fn issuer_of(t: &Value) -> String {
    let name = t["issuer"].as_str().unwrap_or("Issuer not known");
    if t["wrapped"] == true { format!("{}, wrapped", name.split(" (").next().unwrap_or(name)) } else { name.to_string() }
}

/// One issuer's version inside an opened asset. Who may buy stands here only when the versions differ.
fn version_row(t: &Value, differs: bool) -> String {
    let us = s(&t["access"], "usAllowed");
    let (small, cell) = if differs { (format!(r#"<small class="us">{}</small>"#, who_line(us)), format!(r#"<td class="xs">{}</td>"#, who(us))) } else { Default::default() };
    format!(
        r#"<tr><td><button type="button" class="lean-t" aria-expanded="false"><span><b>{}</b><small>{}<span class="us in">, {}</span></small>{small}</span></button></td><td class="n">{}</td><td class="n xs">{}</td><td class="xs">{}</td>{cell}<td class="n">{}</td></tr><tr class="det"><td colspan="{}">{}</td></tr>"#,
        esc(&issuer_of(t)), esc(s(t, "symbol")), esc(&chain_label(s(&t["mainChain"], "chain"))), price_of(&t["priceUsd"]), money(&t["inPoolsUsd"]),
        chain_of(s(&t["mainChain"], "chain"), t["chains"].as_array().map_or(0, Vec::len).saturating_sub(1)), swap_of(t), if differs { 6 } else { 5 }, details(t)
    )
}

/// One asset: its main version's price and Swap. Several issuers: the row opens to their versions.
fn asset_row(a: &Value, bonds: bool) -> String {
    let versions: Vec<&Value> = a["versions"].as_array().into_iter().flatten().collect();
    let Some(first) = versions.first() else { return String::new() };
    let us = s(a, "usAllowed");
    let (small, det) = if versions.len() == 1 { (by_issuer(first), details(first)) } else {
        let differs = a["rulesDiffer"] == true;
        let rows: Vec<String> = versions.iter().map(|v| version_row(v, differs)).collect();
        let head = format!(r#"<th>Issuer</th><th class="n">Price</th><th class="n xs">In pools</th><th class="xs">Chain</th>{}<th></th>"#, if differs { r#"<th class="xs">Who may buy</th>"# } else { "" });
        (ui::count(versions.len(), "version"), ui::lean(&head, &rows, 99))
    };
    let name = s(a, "plainName");
    let det = if s(a, "ticker").is_empty() { det } else { format!(r#"{det}<div class="tkn"><a href="{}">All about {}</a></div>"#, esc(&path_of(s(a, "ticker"))), esc(name)) };
    let pays = first["yieldFromPrice30dPct"].as_f64().filter(|y| *y > 0.0).map(pct_short).unwrap_or_default();
    format!(
        r#"<tr><td><button type="button" class="lean-t" aria-expanded="false">{}<span><b>{}</b><small>{small}</small><small class="us">{}</small></span></button></td><td class="n"><b>{}</b>{}</td>{}<td class="n xs">{}</td><td class="xs">{}</td><td class="xs">{}</td><td class="n">{}</td></tr><tr class="det"><td colspan="{}">{det}</td></tr>"#,
        logo(name, &a["logoToken"]), esc(name), who_line(us), price_of(&a["priceUsd"]),
        if bonds && !pays.is_empty() { format!(r#"<small class="us">{pays} yield</small>"#) } else { String::new() },
        if bonds { format!(r#"<td class="n xs">{pays}</td>"#) } else { String::new() },
        money(&a["inPoolsUsd"]), chain_of(s(&a["mainChain"], "chain"), a["chains"].as_array().map_or(0, Vec::len).saturating_sub(1)), who(us), swap_of(a), if bonds { 7 } else { 6 }
    )
}

async fn assets(State(app): State<App>, view: &str, qm: HashMap<String, String>) -> Response {
    let (_, name, types, title, desc) = VIEWS.iter().find(|x| x.0 == view).copied().unwrap_or(VIEWS[0]);
    let (query, chain) = (q(&qm, "q"), q(&qm, "chain").to_lowercase());
    let v = api(&app, "rwa_tokens", args(&[("type", json!(types)), ("query", json!(query)), ("chain", json!(chain)), ("sortBy", json!("pools")), ("groupBy", json!("asset")), ("limit", json!(100))])).await;
    let path = if view.is_empty() { "/tokenized-stocks".to_string() } else { format!("/tokenized-stocks/{view}") };
    let mut chains = vec![(String::new(), "All chains".to_string())];
    if let Ok(v) = &v { chains.extend(v["byChain"].as_array().into_iter().flatten().map(|c| (s(c, "chain").to_string(), format!("{} ({})", chain_label(s(c, "chain")), c["tokens"])))); }
    if !chain.is_empty() && !chains.iter().any(|c| c.0 == chain) { chains.push((chain.clone(), chain_label(&chain))); }
    let logos: Vec<String> = chains.iter().map(|c| if c.0.is_empty() { String::new() } else { format!("/logo/chain/{}", urlenc(&c.0)) }).collect();
    let bar = ui::Bar { action: &path, search: Some((query, "NVDA, Apple, gold")), filters: vec![ui::Pick { name: "chain", title: "Chain", cur: &chain, none: "", opts: &chains, logos: &logos }], ..Default::default() }.html();
    let bonds = view == "bonds";
    let words = v.as_ref().map(|v| ui::answers("Questions and answers", &if query.is_empty() && chain.is_empty() { answers::assets(v, view) } else { vec![] })).unwrap_or_default();
    let list = match &v {
        Err(_) => r#"<p class="lean-0">The list is still being built. Look again in a few minutes.</p>"#.to_string(),
        Ok(v) => {
            let rows: Vec<String> = v["assets"].as_array().into_iter().flatten().map(|t| asset_row(t, bonds)).collect();
            let (all, n) = (v["matchedAssets"].as_u64().unwrap_or(0), rows.len());
            if rows.is_empty() {
                r#"<p class="lean-0">Nothing matches. Try a shorter name.</p>"#.to_string()
            } else {
                let head = format!(r#"<th>Asset</th><th class="n">Price</th>{}<th class="n xs">In pools</th><th class="xs">Chain</th><th class="xs">Who may buy</th><th></th>"#, if bonds { r#"<th class="n xs">Yield, 30 days</th>"# } else { "" });
                let rest = if all as usize > n { format!(r#"<p class="lean-n">The {n} with the most money in pools, of {}. Search finds the rest.</p>"#, thousands(all)) } else { String::new() };
                ui::lean(&head, &rows, 15) + &rest
            }
        }
    };
    let body = format!(r#"<h1 class="sr">{}</h1><div class="lean-top"><nav class="picks" aria-label="Kinds">{}</nav>{bar}</div>{list}<p class="lean-n">Rules differ per country. Read the issuer's terms before you buy. <a href="/try?tool=rwa_tokens">Get this by API</a></p>{words}"#, if view.is_empty() { "Stocks, gold, bonds and funds" } else { name }, pills(view));
    let mut pg = Page::new(title, "tokenized-stocks", None);
    pg.desc = Some(desc);
    pg.canonical = Some(&path);
    pg.tools.push("rwa_tokens");
    ok(pg.render(&body), if v.is_ok() { "public, max-age=60" } else { "no-store" })
}

async fn perps(State(app): State<App>, find: String) -> Response {
    let v = api_uncounted(&app, "stock_markets", Map::new()).await.unwrap_or_else(|_| json!({}));
    let p = &v["perpetuals"];
    // The tool lists every market, biggest first: one row for each stock, its exchanges inside.
    let mut by: Vec<(&str, Vec<&Value>)> = Vec::new();
    for m in p["markets"].as_array().into_iter().flatten().filter(|m| find.is_empty() || s(m, "symbol").contains(&find)) {
        match by.iter_mut().find(|x| x.0 == s(m, "symbol")) {
            Some(x) => x.1.push(m),
            None => by.push((s(m, "symbol"), vec![m])),
        }
    }
    let all: HashMap<&str, &Value> = p["underlyings"].as_array().into_iter().flatten().map(|u| (s(u, "symbol"), u)).collect();
    let mark = |m: &Value| m["markPrice"].as_f64().map(usd).unwrap_or_else(|| "not known".into());
    let rate = |x: &Value| x.as_f64().map(|x| if x.abs() < 0.05 { "0%".to_string() } else { format!("{x:+.1}%") }).unwrap_or_else(|| "not known".into());
    let rows: Vec<String> = by.iter().map(|(sym, ms)| {
        let (first, u) = (ms[0], all.get(sym).copied().unwrap_or(&Value::Null));
        let inner: Vec<String> = ms.iter().map(|m| format!(r#"<tr><td><a href="{}" target="_blank" rel="noopener">{}</a></td><td class="n">{}</td><td class="n">{}</td><td class="n xs">{}</td></tr>"#, esc(s(m, "tradeUrl")), esc(s(m, "venue")), mark(m), rate(&m["fundingAprPct"]), m["openInterestUsd"].as_f64().map(usd).unwrap_or_else(|| r#"<span class="muted">not known</span>"#.into()))).collect();
        format!(r#"<tr><td><button type="button" class="lean-t" aria-expanded="false"><span><b>{}</b><small>{}</small></span></button></td><td class="n"><b>{}</b></td><td class="n xs">{} to {}</td><td class="n xs">{}</td><td class="n"><a class="btn" href="{}" target="_blank" rel="noopener">{}</a></td></tr><tr class="det"><td colspan="5">{}<div class="tkn"><a href="/market/funding?q={}">Funding differences</a><a href="/tokenized-stocks?q={}">As a token</a></div></td></tr>"#,
            esc(sym), ui::count(u["venues"].as_array().map_or(ms.len(), Vec::len), "exchange"), mark(first), rate(&u["fundingAprMinPct"]), rate(&u["fundingAprMaxPct"]), money(&u["openInterestUsd"]), esc(s(first, "tradeUrl")), esc(s(first, "venue")),
            ui::lean(r#"<th>Exchange</th><th class="n">Price</th><th class="n">Funding a year</th><th class="n xs">Open interest</th>"#, &inner, 99), urlenc(sym), urlenc(sym))
    }).collect();
    let list = if !rows.is_empty() {
        ui::lean(r#"<th>Stock</th><th class="n">Price</th><th class="n xs">Funding a year</th><th class="n xs">Open interest</th><th></th>"#, &rows, 15)
    } else if p["reportingVenues"].as_u64().unwrap_or(0) == 0 {
        r#"<p class="lean-0">No exchange has been read yet. The first prices take a few minutes.</p>"#.into()
    } else {
        r#"<p class="lean-0">Nothing matches.</p>"#.into()
    };
    let bar = ui::Bar { action: "/tokenized-stocks/perpetuals", search: Some((&find, "NVDA, SPY")), ..Default::default() }.html();
    let body = format!(r#"<h1 class="sr">Stock perps</h1><div class="lean-top"><nav class="picks" aria-label="Kinds">{}</nav>{bar}</div>{list}<p class="lean-n">A perp is a bet on the price. You do not own the stock. <a href="/try?tool=stock_markets">Get this by API</a></p>{}"#, pills("perpetuals"), ui::answers("Questions and answers", &if find.is_empty() { answers::stock_perps(p) } else { vec![] }));
    let (_, _, _, title, desc) = VIEWS[4];
    let mut pg = Page::new(title, "tokenized-stocks", None);
    pg.desc = Some(desc);
    pg.canonical = Some("/tokenized-stocks/perpetuals");
    pg.tools.push("stock_markets");
    ok(pg.render(&body), "public, max-age=30")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(issuer: &str, us: &str, price: Value) -> Value {
        json!({ "plainName": "NVIDIA", "symbol": "NVDAC", "issuer": issuer, "priceUsd": price, "inPoolsUsd": 0, "poolCount": 0, "canSwapOnBtb": false, "mainChain": { "chain": "base", "address": "0x1" }, "chains": [{ "chain": "base" }], "access": { "usAllowed": us, "usPersons": "not offered to US persons", "kyc": "k", "howToBuy": "h" } })
    }

    #[test]
    fn a_row_says_who_may_buy_and_never_a_zero_price() {
        let one = json!({ "plainName": "NVIDIA", "usAllowed": "no", "priceUsd": null, "chains": ["base"], "versions": [version("Coinbase", "no", Value::Null)] });
        let h = asset_row(&one, false);
        assert!(h.contains("Not for US people") && h.contains("not offered to US persons") && h.contains("not known") && !h.contains("$0.00") && !h.contains(">Swap<"));
        let unknown = json!({ "plainName": "X", "usAllowed": "unknown", "versions": [{ "symbol": "X", "access": { "usAllowed": "unknown" }, "mainChain": null }] });
        let h = asset_row(&unknown, true);
        assert!(!h.contains("Who may buy: not known") && h.contains("<b>Who may buy:</b> not known") && h.contains("Check the issuer"));
    }

    /// Equal rules are said once, on the asset; different ones on each version.
    #[test]
    fn versions_say_who_may_buy_only_when_they_differ() {
        let same = json!({ "plainName": "NVIDIA", "usAllowed": "no", "priceUsd": 140, "versions": [version("Coinbase", "no", json!(140)), version("Ondo", "no", json!(141))] });
        let h = asset_row(&same, false);
        assert!(h.contains("2 versions") && h.matches("Not for US people").count() == 2, "{h}");
    }

    /// The row's Swap buys the main version, so the row must say that version's rule, whatever the others allow.
    #[test]
    fn the_rows_rule_and_its_swap_are_of_the_same_version() {
        let mut l = [version("Robinhood", "no", json!(140)), version("Dinari", "yes", json!(141))];
        for (v, addr) in l.iter_mut().zip(["0xaaa", "0xbbb"]) {
            v["canSwapOnBtb"] = json!(true);
            v["mainChain"]["address"] = json!(addr);
        }
        for (rule, other, addr) in [("Not for US people", "US people allowed", "to=0xaaa"), ("US people allowed", "Not for US people", "to=0xbbb")] {
            let mut a = crate::rwa::main_version(&l);
            assert_eq!((&a["usAllowed"], &a["mainChain"], &a["priceUsd"]), (&l[0]["access"]["usAllowed"], &l[0]["mainChain"], &l[0]["priceUsd"]));
            a["versions"] = json!(l);
            let h = asset_row(&a, false);
            let (row, inside) = h.split_once(r#"<tr class="det">"#).unwrap();
            assert!(row.contains(rule) && row.contains(addr) && !row.contains(other), "{row}");
            assert!(inside.contains(rule) && inside.contains(other));
            l.reverse();
        }
    }

    #[test]
    fn a_wrapped_version_says_so() {
        let mut v = version("xStocks (Backed)", "no", json!(140));
        assert_eq!(issuer_of(&v), "xStocks (Backed)");
        v["wrapped"] = json!(true);
        assert_eq!(issuer_of(&v), "xStocks, wrapped");
        assert!(version_row(&v, false).contains(", Base</span>"));
    }
}
