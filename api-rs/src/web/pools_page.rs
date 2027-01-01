//! `/pools`, the one list of pools, and `/dexes`. Every filter, sort, page and number comes from an API tool: `top_pools`,
//! with "Aero staking" the `staked_yield` list, for DEXes `dex_summary`.

use super::*;

/// Rows on a page of pools, asked from the tool in two halves (it answers 50 at most).
const PER_PAGE: usize = 100;

const AERO_SORTS: [(&str, &str); 5] = [("size", "TVL"), ("gain", "Staking won by most"), ("loss", "Fees won by most"), ("apr", "Best staked APR"), ("aero", "Most AERO paid")];
/// One view of the list. A new one is a line here; what it asks the tool for is `ask`.
struct Kind {
    /// In the address: `/pools?kind=...`. Empty: every pool.
    key: &'static str,
    label: &'static str,
    /// The page's heading, and the words for search engines: "Top ... Liquidity Pools", "live ... liquidity pools".
    h1: &'static str,
    title: &'static str,
    what: &'static str,
    ask: Option<(&'static str, &'static str)>,
}

const KINDS: [Kind; 7] = [
    Kind { key: "", label: "All types", h1: "Pools", title: "DeFi", what: "DeFi", ask: None },
    Kind { key: "stable", label: "Stablecoins", h1: "Stablecoin pools", title: "Stablecoin", what: "stablecoin", ask: Some(("category", "stablecoins")) },
    Kind { key: "blue_chip", label: "Large coins", h1: "Pools of large coins", title: "Large Coin", what: "large coin", ask: Some(("category", "blue_chip")) },
    Kind { key: "correlated", label: "Same price", h1: "Pools of coins that follow the same price", title: "Correlated", what: "correlated", ask: Some(("category", "correlated")) },
    Kind { key: "new", label: "New", h1: "New pools", title: "New", what: "new", ask: Some(("category", "new")) },
    Kind { key: "rwa", label: "Real assets", h1: "Real world asset pools", title: "", what: "real world asset", ask: Some(("rwaOnly", "")) },
    Kind { key: "aero", label: "Aero staking", h1: "Aero pools: stake or not", title: "", what: "", ask: None },
];

/// The view an address asks for. `stable=1` and `rwa=1` are from before there was one choice, `category` is the API's word.
fn kind_of(q: &HashMap<String, String>) -> &'static Kind {
    let g = |k: &str| q.get(k).map(|v| v.trim().to_lowercase()).unwrap_or_default();
    let at = |key: &str| KINDS.iter().find(|k| !key.is_empty() && k.key == key);
    let by_category = || { let c = g("category").replace('-', "_"); KINDS.iter().find(|k| k.ask == Some(("category", c.as_str()))) };
    at(&g("kind")).or_else(by_category).or_else(|| at(if g("rwa") == "1" { "rwa" } else if g("stable") == "1" { "stable" } else { "" })).unwrap_or(&KINDS[0])
}

/// A row as the 7 day list shows it: that week in place of the 30 days.
fn as_week(p: &Value) -> Value {
    let mut p = p.clone();
    p["realApr"] = p["realApr7d"].clone();
    p["realStakedApr"] = p["realStakedApr7d"].clone();
    p
}

/// "3d", its age, for the list of new pools.
fn age(p: &Value, now: i64) -> Option<String> {
    let t = chrono::DateTime::parse_from_rfc3339(p["createdAt"].as_str()?).ok()?.timestamp();
    Some(match (now - t).max(0) / 86_400 { 0 => "today".into(), d => format!("{d}d") })
}

const AERO_CHAINS: [&str; 6] = ["Base", "Ethereum", "OP Mainnet", "Arbitrum", "Ink", "Arc"];

/// The tool's answer in two words, with its color.
pub(super) fn answer(v: &Value) -> (&'static str, &'static str) {
    match v["better"].as_str() {
        Some("stake") => ("Stake", "ok"),
        Some("dont_stake") => ("Don't stake", ""),
        Some("same") => ("Same", "muted"),
        _ => ("Not certain", "muted"),
    }
}

/// The columns after the pair: its title, and which class places it.
type Col = (&'static str, &'static str);
const PLAIN: [Col; 5] = [("Staked", "stk"), ("APR", "apr"), ("TVL", "tvl"), ("Fees 24h", "extra"), ("Risk", "rsk")];
const AERO: [Col; 5] = [("Staked", "stk"), ("Not staked", "apr"), ("TVL", "tvl"), ("Better", "extra"), ("Risk", "rsk")];

/// One pool. `cells` are staked, APR, TVL, the extra column, risk.
fn row(p: &Value, key: &str, note: &str, cells: [String; 5]) -> String {
    let (pair, dex, chain) = (s(p, "pair"), shown_dex(s(p, "dex")), s(p, "chain"));
    let href = pool_href(key);
    let [stk, apr, tvl, extra, risk] = cells;
    let acts = if p["canAddOnBtb"] == true { format!(r#"<a class="btn go" href="{href}/add">Add LP</a><a class="btn sim" href="{href}#sim">Simulate</a>"#) } else { String::new() };
    let place = [if dex.is_empty() { String::new() } else { format!(r#"{}<span class="dx">{}</span>"#, mini(p["dexLogo"].as_str()), esc(&dex)) }, p["feePct"].as_f64().map(|f| format!("<span>{}%</span>", pct_plain(f))).unwrap_or_default(), if note.is_empty() { String::new() } else { format!(r#"<span class="nte">{}</span>"#, esc(note)) }];
    format!(
        r#"<li>{}<div class="l1"><a class="pn" href="{href}"><b>{}</b></a><span class="stk">{stk}</span><span class="apr">{apr}</span></div><div class="l2"><span class="at">{}<span class="net">{}</span> {}</span><span class="extra">{extra}</span><span class="tvl">{tvl}</span><span class="rsk">{risk}</span></div><div class="acts">{acts}</div></li>"#,
        pair_logos(p), esc(pair), mini(p["chainLogo"].as_str()), esc(chain),
        place.iter().filter(|x| !x.is_empty()).map(|x| format!(r#"<span class="sep">·</span> {x}"#)).collect::<Vec<_>>().join(" ")
    )
}

/// The rows of `top_pools`. The extra column is what the list is sorted by: fees, or volume. Sorted by the last 7 days,
/// both rates are of those days, and a pool without them says so.
fn rows(pools: &[Value], sort: &str, new: bool) -> String {
    let (volume, week, now) = (sort == "volume", sort == "apr7d", chrono::Utc::now().timestamp());
    pools.iter().map(|p| {
        let seven = if week { as_week(p) } else { Value::Null };
        let apr = if week && seven["realApr"].is_null() { UNSURE.to_string() } else { apr_cell(if week { &seven } else { p }) };
        let staked = staked_cell(if week { &seven } else { p });
        let asset = [p["rwa"]["type"].as_str(), p["rwa"]["issuer"].as_str()].into_iter().flatten().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", ").replace('-', " ");
        let asset = if new { age(p, now).unwrap_or(asset) } else { asset };
        row(p, s(p, "key"), &asset, [staked, apr, usd_v(&p["tvlUsd"]), usd_v(&p[if volume { "volume24hUsd" } else { "fees24hUsd" }]), risk_badge(s(p, "risk"))])
    }).collect()
}

/// The rows of `staked_yield`: what each way really paid, and which was better.
fn aero_rows(pools: &[Value]) -> String {
    pools.iter().map(|p| {
        let a = &p["answer"];
        let key = p["poolKey"].as_str().map(str::to_string).unwrap_or_else(|| format!("{}:{}", s(p, "chain").to_lowercase(), s(p, "pool")));
        let (word, color) = answer(a);
        let word = if a["better"].is_null() { UNSURE.to_string() } else { format!(r#"<b class="{color}">{word}</b>"#) };
        let apr = |v: &Value| if v.is_null() { UNSURE.to_string() } else { pct(v) };
        row(p, &key, s(a, "range"), [apr(&a["stakedAprPct"]), apr(&a["feeAprPct"]), usd_v(&p["tvlUsd"]), word, p["risk"].as_str().map(risk_badge).unwrap_or_default()])
    }).collect()
}

fn list(cols: &[Col], rows: String, none: &str) -> String {
    let [stk, apr, tvl, extra, risk] = cols else { return String::new() };
    let h = |c: &Col| format!(r#"<span class="{} k">{}</span>"#, c.1, c.0);
    format!(r#"<section class="panel plist{}"><div class="plh"><span></span>{}{}{}{}{}<span></span></div>{}</section>"#, if extra.0 == "Better" { " av" } else { "" }, h(stk), h(apr), h(extra), h(tvl), h(risk), if rows.is_empty() { format!(r#"<p class="pad muted">{none}</p>"#) } else { format!("<ul data-fold>{rows}</ul>") })
}

fn own(l: &[(&str, &str)]) -> Vec<(String, String)> {
    l.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

pub async fn pools(State(app): State<App>, Query(qm): Q) -> Response {
    static CACHE: std::sync::LazyLock<std::sync::RwLock<(usize, HashMap<String, String>)>> =
        std::sync::LazyLock::new(|| std::sync::RwLock::new((0, HashMap::new())));
    let g = |k: &str| qm.get(k).map(|v| v.trim().to_string()).unwrap_or_default();
    let (chain, dex, query, sort, risk, min) = (g("chain"), g("dex"), g("q"), g("sort"), g("risk"), g("min"));
    let view = kind_of(&qm);
    let kind = view.key.to_string();
    let aero = kind == "aero";
    let known = !aero && g("known") == "1";
    let sort = match sort.as_str() {
        x if aero => AERO_SORTS.iter().map(|x| x.0).find(|y| *y == x).unwrap_or("size").to_string(),
        "" | "size" | "gain" | "loss" | "aero" => "fees".into(),
        _ => sort,
    };
    let page: usize = g("page").parse().unwrap_or(1).clamp(1, 100_000);
    let snap_id = crate::snapshot_now(&app).await.map(|s| std::sync::Arc::as_ptr(&s) as usize ^ s.pools.len()).unwrap_or(0);
    let cache_key = format!("{chain}|{dex}|{query}|{sort}|{risk}|{kind}|{min}|{known}|{page}");
    if snap_id != 0 && !aero {
        if let Some(hit) = CACHE.read().ok().filter(|g| g.0 == snap_id).and_then(|g| g.1.get(&cache_key).cloned()) {
            return ok(hit, "public, max-age=60");
        }
    }
    let mut pg = Page::new("Pools", "pools", None);
    let list_of = |half: usize| {
        let skip = (page - 1) * PER_PAGE + half * PER_PAGE / 2;
        // "APR" on this page is the one it shows.
        let mut a = if aero { args(&[("sortBy", json!(sort)), ("limit", json!(PER_PAGE / 2)), ("offset", json!(skip))]) } else { args(&[("sortBy", json!(match sort.as_str() { "apr" => "realApr", "apr7d" => "realApr7d", x => x })), ("limit", json!(PER_PAGE / 2)), ("offset", json!(skip)), ("minTvlUsd", json!(min.parse::<f64>().unwrap_or(100_000.0)))]) };
        let more: &[(&str, &String)] = if aero { &[("chain", &chain), ("query", &query)] } else { &[("chain", &chain), ("dex", &dex), ("query", &query), ("maxRisk", &risk)] };
        for (k, v) in more {
            if !v.is_empty() { a.insert(k.to_string(), json!(v)); }
        }
        if let Some((k, v)) = view.ask { a.insert(k.into(), if v.is_empty() { json!(true) } else { json!(v) }); }
        if known { a.insert("knownCoinsOnly".into(), json!(true)); }
        a
    };
    let tool = if aero { "staked_yield" } else { "top_pools" };
    let (list_a, list_b, chains, dexes) = futures::join!(
        api(&app, tool, list_of(0)),
        api_uncounted(&app, tool, list_of(1)),
        api_uncounted(&app, "chain_summary", Map::new()),
        api_uncounted(&app, "dex_summary", args(&[("minTvlUsd", json!(100_000))])),
    );
    pg.tools.extend([tool, "chain_summary", "dex_summary"]);

    let chain_rows = chains.as_ref().ok().and_then(|c| c["chains"].as_array().cloned()).unwrap_or_default();
    let words = if aero || page > 1 { vec![] } else { answers::pools(list_a.as_ref().ok().and_then(|v| v["pools"].as_array()).map_or(&[][..], |v| v.as_slice()), &chain_rows, list_a.as_ref().ok().and_then(|v| v["total"].as_u64()).unwrap_or(0)) };
    let mut chain_opts = vec![(String::new(), "All chains".to_string())];
    let mut chain_logos = vec![String::new()];
    if aero {
        chain_opts.extend(AERO_CHAINS.iter().map(|c| (c.to_string(), c.to_string())));
        chain_logos.extend(AERO_CHAINS.iter().map(|c| crate::logos::chain_logo_path(c)));
    } else {
        chain_opts.extend(chain_rows.iter().map(|c| (s(c, "chain").to_string(), format!("{} ({})", s(c, "chain"), c["all"]["pools"]))));
        chain_logos.extend(chain_rows.iter().map(|c| s(c, "logo").to_string()));
    }
    let dex_rows: Vec<Value> = dexes.as_ref().ok().and_then(|d| d["dexes"].as_array().cloned()).unwrap_or_default().into_iter().take(60).collect();
    let mut dex_opts = vec![(String::new(), "All DEXes".to_string())];
    dex_opts.extend(dex_rows.iter().map(|d| (s(d, "dex").to_string(), format!("{} ({})", shown_dex(s(d, "dex")), d["pools"]))));
    let dex_logos: Vec<String> = std::iter::once(String::new()).chain(dex_rows.iter().map(|d| s(d, "logo").to_string())).collect();
    let risks = own(&[("", "Any risk"), ("A", "A only"), ("B", "B or better"), ("C", "C or better"), ("D", "D or better")]);
    let mins = own(&[("0", "Any"), ("10000", "$10K+"), ("100000", "$100K+"), ("1000000", "$1M+"), ("10000000", "$10M+")]);
    let sorts = if aero { own(&AERO_SORTS) } else { own(&[("fees", "Fees 24h"), ("apr", "APR 30d"), ("apr7d", "APR 7d"), ("tvl", "TVL"), ("volume", "Volume")]) };
    let min_cur = if min.is_empty() { "100000".to_string() } else { min.clone() };
    let pick = |name, title, cur, none, opts, logos| ui::Pick { name, title, cur, none, opts, logos };
    let kinds: Vec<(String, String)> = KINDS.iter().map(|k| (k.key.to_string(), k.label.to_string())).collect();
    let mut filters = vec![pick("kind", "Type", &kind, "", &kinds, &[]), pick("chain", "Network", &chain, "", &chain_opts, &chain_logos)];
    if !aero {
        filters.extend([pick("dex", "DEX", &dex, "", &dex_opts, &dex_logos), pick("risk", "Risk", &risk, "", &risks, &[]), pick("min", "TVL", &min_cur, "100000", &mins, &[])]);
    }
    let bar = ui::Bar {
        action: "/pools",
        search: Some((&query, "Token, pair or address")),
        filters,
        toggles: if aero { vec![] } else { vec![("known", "Known coins only", known)] },
        sheet: true,
        settings: vec![pick("sort", "Sort", &sort, if aero { "size" } else { "fees" }, &sorts, &[])],
        ..Default::default()
    }
    .html();
    let on_known = if known { "1" } else { "" }.to_string();
    let mut body = format!(r#"<section class="bar"><h1 class="sr">{}</h1><div class="lean-top">{bar}</div></section>"#, view.h1);
    match list_a {
        Err(e) => body.push_str(&note(&e, true)),
        Ok(v) => {
            let total = v[if aero { "poolsMeasured" } else { "total" }].as_u64().unwrap_or(0) as usize;
            let mut pools = v["pools"].as_array().cloned().unwrap_or_default();
            if let Ok(r) = &list_b {
                pools.extend(r["pools"].as_array().cloned().unwrap_or_default());
            }
            let reset = if [&query, &kind, &chain, &dex, &risk, &min, &on_known].iter().any(|x| !x.is_empty()) { r#"<a class="rs" href="/pools">Reset</a>"# } else { "" };
            let won = if aero { format!(". Staking won in {}, fees in {}", v["answers"]["stake"], v["answers"]["dontStake"]) } else { String::new() };
            body.push_str(&format!(r#"<div class="pl-top"><span>{} pools{won}</span>{reset}{}<a href="/lp-check">LP check</a><a href="/smart-lps">Smart LPs</a><a href="/dexes">DEXes</a></div>"#, thousands(total as u64), if aero { "" } else { r#"<a href="/followed">Followed</a>"# }));
            let mut cols = if aero { AERO } else { PLAIN };
            if !aero && sort == "volume" { cols[3].0 = "Volume 24h"; }
            if sort == "apr7d" { cols[1].0 = "APR 7d"; }
            body.push_str(&list(&cols, if aero { aero_rows(&pools) } else { rows(&pools, &sort, kind == "new") }, if kind == "new" { "No pool here is known to be newer than 30 days. Creation dates come in with each new pool list." } else { "No pools match. Try fewer filters." }));
            let base = [("q", query.clone()), ("kind", kind.clone()), ("chain", chain.clone()), ("dex", dex.clone()), ("sort", sort.clone()), ("risk", risk.clone()), ("min", min.clone()), ("known", on_known.clone())];
            let link = |p: usize| { let mut m = base.to_vec(); if !known { m.pop(); } m.push(("page", p.to_string())); format!("/pools?{}", qs(&m)) };
            let pages = total.div_ceil(PER_PAGE);
            if page < pages {
                body.push_str(&ui::more(&link(page + 1)));
            }
            let waiting = v["notReadYet"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ");
            body.push_str(&format!(
                r#"<p class="muted plf">{}{} Not financial advice.{}{}</p>"#,
                v["category"]["definition"].as_str().map(|d| format!("{} ", esc(d))).unwrap_or_default(),
                if sort == "apr7d" { "What a ±5% range left alone earned in the last 7 days, as a yearly rate (±1% for two dollars). A week says less than a month. ? is not known." } else if aero { "What a range left alone paid in 30 days, as a yearly rate. ? is not certain." } else { "What a ±5% range left alone earned in 30 days, as a yearly rate (±1% for two dollars). ~ is an estimate, ? is not certain." },
                if waiting.is_empty() { String::new() } else { format!(" Not read yet: {}.", esc(&waiting)) },
                v["updatedAt"].as_str().map(|t| format!(" Updated {}.", esc(&nice_time(t)))).unwrap_or_default()
            ));
        }
    }
    let on = if chain.is_empty() { String::new() } else { format!(" on {chain}") };
    let title: String = match (kind.as_str(), dex.is_empty(), chain.is_empty()) {
        ("aero", ..) => format!("Aero Staking{on}: Stake Your LP or Keep the Fees?"),
        ("rwa", ..) => format!("Tokenized Real World Asset (RWA) Liquidity Pools{on}"),
        (_, false, _) => format!("Top {} Liquidity Pools{on} (Live APR & TVL)", shown_dex(&dex)),
        (k, true, no_chain) if !(k.is_empty() && no_chain) => format!("Top {} Liquidity Pools{on} (Live APR & TVL)", view.title),
        _ => "Top DeFi Liquidity Pools (Live APR, TVL & Risk Grades)".into(),
    };
    let desc: String = if aero {
        "What Aero LP positions really earned over the last 30 days: staked for AERO, or not staked for trading fees, side by side for every measured pool.".into()
    } else {
        let what = if dex.is_empty() { format!("{} liquidity pools", view.what) } else { format!("{} liquidity pools", shown_dex(&dex)) };
        format!("Compare live {what}{} ranked by 24h fees, real 30 day APR, TVL, and risk grade. Simulate LP ranges and add liquidity in one click on BTB.", if chain.is_empty() { " across all chains" } else { &on })
    };
    // Each kind is a page of its own for search engines; other filters are views of the same list.
    let canon = if kind.is_empty() { "/pools".to_string() } else { format!("/pools?kind={kind}") };
    pg.canonical = Some(&canon);
    pg.title = &title;
    pg.desc = Some(&desc);
    let body = body + &ui::answers("About these pools", &words);
    let rendered = pg.render(&body);
    if aero {
        return ok(rendered, "public, max-age=120");
    }
    if snap_id != 0 {
        if let Ok(mut g) = CACHE.write() {
            if g.0 != snap_id || g.1.len() > 256 {
                *g = (snap_id, HashMap::new());
            }
            g.1.insert(cache_key, rendered.clone());
        }
    }
    ok(rendered, "public, max-age=60")
}

/// `/dexes`: what each DEX pays its liquidity providers. A name opens its pools in the list.
pub async fn dexes(State(app): State<App>, Query(qm): Q) -> Response {
    let chain = qm.get("chain").cloned().unwrap_or_default();
    let on = if chain.is_empty() { String::new() } else { format!(" on {chain}") };
    let title = format!("Top DeFi DEXes{on} by Fee APR & TVL");
    let desc = format!("Compare decentralized exchanges{} by TVL and what their liquidity providers earn in fees.", if chain.is_empty() { " across all chains" } else { &on });
    let mut pg = Page::new(&title, "pools", None);
    pg.desc = Some(&desc);
    pg.canonical = Some("/dexes");
    let mut a = args(&[("minTvlUsd", json!(100_000))]);
    if !chain.is_empty() { a.insert("chain".into(), json!(chain)); }
    let (v, chains) = futures::join!(api(&app, "dex_summary", a), api_uncounted(&app, "chain_summary", Map::new()));
    pg.tools.extend(["dex_summary", "chain_summary"]);
    let chain_rows = chains.as_ref().ok().and_then(|c| c["chains"].as_array().cloned()).unwrap_or_default();
    let opts: Vec<(String, String)> = std::iter::once((String::new(), "All chains".to_string())).chain(chain_rows.iter().map(|c| (s(c, "chain").to_string(), s(c, "chain").to_string()))).collect();
    let logos: Vec<String> = std::iter::once(String::new()).chain(chain_rows.iter().map(|c| s(c, "logo").to_string())).collect();
    let bar = ui::Bar { action: "/dexes", filters: vec![ui::Pick { name: "chain", title: "Network", cur: &chain, none: "", opts: &opts, logos: &logos }], ..Default::default() }.html();
    let words = v.as_ref().map(|v| ui::answers("About these DEXes", &answers::dexes(v, &chain))).unwrap_or_default();
    let list = match v {
        Err(e) => note(&e, true),
        Ok(v) => format!(r#"<div class="pl-top"><span>{} DEXes</span><a href="/pools">All pools</a><a href="/smart-lps">Smart LPs</a></div>{}<p class="muted plf">One day of fees against all the money in its pools, as a yearly rate. Tiny pools and fake volume are left out.</p>"#, v["count"], dex_table(&v, &chain)),
    };
    ok(pg.render(&format!(r#"<section class="bar"><h1 class="sr">What each DEX pays</h1><div class="lean-top">{bar}</div></section>{list}{words}"#)), "public, max-age=120")
}

fn dex_table(v: &Value, chain: &str) -> String {
    let rows: String = v["dexes"].as_array().into_iter().flatten().map(|d| {
        let on: Vec<&str> = d["chains"].as_array().into_iter().flatten().filter_map(|c| c.as_str()).collect();
        let place = if on.len() > 3 { format!("{} and {} more", on[..2].join(", "), on.len() - 2) } else { on.join(", ") };
        format!(
            r#"<tr><td><a class="pc" href="/pools?{}">{}<span><b>{}</b><span class="muted dxc">{}</span></span></a></td><td class="n"><b>{}</b></td><td class="n">{}</td><td class="n">{}</td></tr>"#,
            esc(&qs(&[("dex", s(d, "dex").to_string()), ("chain", chain.to_string())])), mini(d["logo"].as_str()), esc(&shown_dex(s(d, "dex"))), esc(&place), pct(&d["feeAprPct"]), usd_v(&d["tvlUsd"]), d["pools"]
        )
    }).collect();
    format!(r#"<section class="panel plist dxl"><div class="scroll"><table class="dxt" data-sort><thead><tr><th>DEX</th><th class="n">Fee APR</th><th class="n">TVL</th><th class="n">Pools</th></tr></thead><tbody>{rows}</tbody></table></div></section>"#)
}

/// The list's own rules, read by `web.rs` with the rest of the style: a line of columns on a computer, two lines on a phone.
pub const CSS: &str = "
main section.bar>.lean-top{margin-bottom:0}
/* The row sits level with the first entry of the menu. */
@media (min-width:1001px){main section.bar>.lean-top>.tb.tb{margin-top:0;margin-bottom:0}}
.pl-top{display:flex;align-items:center;gap:16px;min-height:36px;margin-top:8px;font-size:var(--t-sub);color:var(--mute)}.pl-top span{flex:1;min-width:0}.pl-top a{display:inline-flex;align-items:center;min-height:36px;color:var(--soft)}.pl-top a:hover{color:var(--blue)}
/* On a computer this line sits in the empty ends of the list's heading, not on a row of its own. */
@media (min-width:761px){.pl-top .rs{display:none}.pl-top:has(+.plist:not(.nt) .plh){position:relative;z-index:1;margin:6px 0 -36px;pointer-events:none}.pl-top a{pointer-events:auto}}@media (min-width:1001px){.pl-top:has(+.plist:is(.nt,.dxl)){position:relative;z-index:1;margin:6px 0 -36px;justify-content:flex-start;pointer-events:none}.pl-top:has(+.plist:is(.nt,.dxl)) span{flex:none}main .dxt th{height:36px;padding-top:0;padding-bottom:0}main .dxt th:first-child{color:transparent}}
.plf{margin:12px 0;font-size:var(--t-foot)}
main section.plist{margin:0;overflow:visible;background:none;border:0;border-radius:0}.plist ul{list-style:none;margin:0;padding:0}
.plh,.plist li{display:grid;grid-template-columns:0 42px minmax(278px,1.9fr) 56px repeat(3,minmax(68px,1fr)) 64px 196px;column-gap:8px;align-items:center;padding:0}
.plh{min-height:36px;border-bottom:1px solid var(--line)}.plh>span:first-child{grid-column:1/4}.plh .k{font-size:var(--t-foot)}.plh .k,.plist li :is(.stk,.apr,.tvl,.extra,.rsk){text-align:right;font-variant-numeric:tabular-nums}
.plist li{position:relative;min-height:60px;border-bottom:1px solid var(--line)}.plist li:last-child{border:0}.plist li:hover{background:color-mix(in srgb,var(--card2) 50%,transparent)}
.plist li>*{grid-row:1/3}.plist :is(.l1,.l2){display:contents}.plist .pn{grid-column:3;grid-row:1;align-self:end;min-width:0;color:var(--text);overflow-wrap:anywhere}.plist .pn:hover{color:var(--blue)}
.plist .at{grid-column:3;grid-row:2;align-self:start;display:flex;flex-wrap:wrap;align-items:center;gap:0 4px;min-width:0;font-size:var(--t-foot);color:var(--mute)}
.plist li .stk{grid-column:4;grid-row:1/3}.plist li .apr{grid-column:5;grid-row:1/3;font-weight:600}.plist li .extra{grid-column:6;grid-row:1/3}.plist li .tvl{grid-column:7;grid-row:1/3}.plist li .rsk{grid-column:8;grid-row:1/3}
.plist .acts{grid-column:9;display:flex;justify-content:flex-end;gap:6px}
@media (min-width:821px){main .dxt :is(th,td){background:none}main .dxt td{height:60px}main .dxt :is(th,td):first-child{padding-left:0}main .dxt :is(th,td):last-child{padding-right:0}}.dxt .pc .mi{width:28px;height:28px;flex:none}.dxt .pc{color:var(--text)}.dxc{display:block;font-size:var(--t-foot)}
.plist .pl{grid-column:2}.plist .at .warn{color:var(--amber)}.plist .dx{min-width:0;overflow:hidden;text-overflow:ellipsis}@media (min-width:1001px){.plist .at{flex-wrap:nowrap;white-space:nowrap;overflow:hidden}.plist .at>*{flex:none}.plist .at>:is(.nte,.dx){flex:0 1 auto;min-width:0;overflow:hidden;text-overflow:ellipsis}}@media (min-width:761px) and (max-width:1000px){.plist:not(.nt):not(.av) :is(.plh,li){grid-template-columns:0 42px minmax(0,1fr) 64px 70px 84px 40px 172px}main .plist .acts .btn{padding:0 10px}}
@media (max-width:1200px){.plh,.plist li{grid-template-columns:0 42px minmax(0,1fr) 72px 76px 92px 48px 190px}.plh .extra,.plist li .extra{display:none}.plist li .tvl{grid-column:6}.plist li .rsk{grid-column:7}.plist .acts{grid-column:8}
}
@media (min-width:761px) and (max-width:1200px){.plist .nte,.plist .at .sep:has(+.nte),.plist .at .net+.sep,.plist.nt .tvl{display:none}.net{position:absolute;width:1px;height:1px;overflow:hidden;clip-path:inset(50%)}.plist.av :is(.plh,li){grid-template-columns:4px 42px minmax(0,1fr) 64px 80px 92px 44px 160px}.plist.av .extra,.plist.av li .extra{display:block;grid-column:6}.plist.av .tvl{display:none}.plist.av li .rsk{grid-column:7}.plist.av .acts{grid-column:8}}
@media (min-width:761px){.plist.nt :is(.plh,li){grid-template-columns:12px 42px minmax(0,2.6fr) minmax(76px,.8fr) minmax(84px,.9fr) minmax(128px,1.1fr) minmax(60px,.8fr) 108px}.plist.nt .extra,.plist.nt li .extra{display:block;grid-column:6;white-space:nowrap}.plist.nt li .tvl{grid-column:7}.plist.nt .acts{grid-column:8}}
@media (max-width:360px){.plist li .l1 .stk{display:none}}
/* Two lines a DEX, stronger than the stacked table of the other pages. */
@media (max-width:820px){.dxt.dxt.dxt.dxt thead,.dxt.dxt.dxt.dxt td:nth-child(4){display:none}.dxt,.dxt tbody{display:block}.dxt.dxt.dxt.dxt tr{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:0 12px;padding:9px 12px!important;border-bottom:1px solid var(--line)}.dxt.dxt.dxt.dxt td{display:block;padding:0;border:0;width:auto}.dxt.dxt.dxt.dxt td:first-child>a{white-space:normal}.dxt.dxt.dxt.dxt td:nth-child(n)::before{content:none}.dxt.dxt.dxt.dxt td:first-child{grid-column:1;grid-row:1/3}.dxt.dxt.dxt.dxt td:nth-child(n+2){grid-column:2;text-align:right!important}.dxt.dxt.dxt.dxt td:nth-child(2){font-weight:600;font-size:var(--t-body)}.dxt.dxt.dxt.dxt td:nth-child(3){font-size:var(--t-foot);color:var(--mute)}}
@media (max-width:760px){.plh{display:none}main section.plist{margin:0 calc(var(--pad)*-1)}.pl-top{margin-top:4px;flex-wrap:wrap;gap:0 16px}.pl-top span{flex:1 0 auto}
.plist li{grid-template-columns:6px 44px minmax(0,1fr);grid-template-rows:auto auto;column-gap:6px;row-gap:1px;min-height:0;padding:10px 12px 10px 4px}.plist .pn::after{content:\"\";position:absolute;inset:0}
.plist .l1,.plist .l2{grid-column:3;display:flex;align-items:baseline;gap:8px;min-width:0}.plist .l1{grid-row:1}.plist .l2{grid-row:2;align-items:center;font-size:var(--t-foot)}.plist .pn{flex:1}.plist .at{flex:1;flex-wrap:nowrap;white-space:nowrap;overflow:hidden}.plist.nt .acts,.plist .acts:empty,.plist .at .mi~.mi,.plist li .stk:has([data-word]){display:none}.plist .at{gap:0 4px;text-overflow:ellipsis}.net{position:absolute;width:1px;height:1px;overflow:hidden;clip-path:inset(50%)}.pl-top .rs{display:inline-flex}body:has(.pl-top .rs) .tb-reset{display:none!important}
.plist .acts{grid-column:2/-1;grid-row:3;position:relative;z-index:1;gap:8px;margin-top:8px}.plist .acts .btn{flex:1;height:44px;font-size:var(--t-sub);justify-content:center}.plist .l2>.at>*{flex:none}.plist .l2>.at>.dx{flex:0 1 auto}.plist .at .net+.sep{display:none}.plist .at .sep:has(+.nte),.plist .nte,.plist.av .tvl,.plist.nt :is(.stk,.tvl){display:none}.plist.nt li{grid-template-columns:6px 44px minmax(0,1fr)}.plist.av li .extra,.plist.nt li .extra{display:block;flex:none}.plist li .stk:not(:empty)::before{content:\"Staked \"}.plist li .stk{font-size:var(--t-foot);color:var(--mute);white-space:nowrap}.plist .grade{height:18px;min-width:20px;padding:0 5px;font-size:var(--t-cap)}
}
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_calm_row() {
        let p = json!({ "key": "base:0xab", "pair": "WETH-<b>", "chain": "Base", "dex": "Aero", "feePct": 0.05, "canAddOnBtb": true, "tvlUsd": 5e6, "fees24hUsd": 1234.0, "volume24hUsd": 9e6, "risk": "A", "realApr": { "aprPct": 47.0, "days": 30.0 }, "realStakedApr": { "aprPct": 55.3 }, "rwa": { "symbol": "X", "type": "stock", "issuer": "Backed" } });
        let h = rows(std::slice::from_ref(&p), "fees", false);
        for want in ["55.3%", "47.0%", "$5.00M", "$1,234", "stock, Backed", "/pools/base/0xab/add", "Add LP", "/pools/base/0xab#sim", "Simulate", "WETH-&lt;b&gt;"] {
            assert!(h.contains(want), "missing {want}: {h}");
        }
        assert!(!h.contains("$9.00M") && rows(std::slice::from_ref(&p), "volume", false).contains("$9.00M"), "volume only when the list is sorted by it");
        // The last 7 days in place of the 30, and never the 30 under that title.
        let h = rows(std::slice::from_ref(&p), "apr7d", false);
        assert!(h.contains("unk") && !h.contains("47.0%") && !h.contains("55.3%"), "{h}");
        let mut w = p.clone();
        w["realApr7d"] = json!({ "aprPct": 12.5, "days": 7 });
        w["createdAt"] = json!((chrono::Utc::now() - chrono::Duration::days(3)).to_rfc3339());
        assert!(rows(std::slice::from_ref(&w), "apr7d", false).contains("12.5%"));
        assert!(rows(std::slice::from_ref(&w), "fees", true).contains("3d") && !rows(&[w], "fees", false).contains("3d"));
    }

    #[test]
    fn a_view_has_an_address() {
        let k = |q: &[(&str, &str)]| kind_of(&q.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()).key;
        assert_eq!((k(&[]), k(&[("kind", "aero")]), k(&[("kind", "nonsense")])), ("", "aero", ""));
        // Old addresses and the API's own words.
        assert_eq!((k(&[("stable", "1")]), k(&[("rwa", "1")]), k(&[("stable", "0")])), ("stable", "rwa", ""));
        assert_eq!((k(&[("category", "blue-chip")]), k(&[("category", "stablecoins")]), k(&[("category", "x"), ("stable", "1")])), ("blue_chip", "stable", "stable"));
        for v in KINDS.iter().filter_map(|x| x.ask).filter(|a| a.0 == "category") {
            assert!(crate::categories::Category::parse(v.1).is_ok());
        }
        assert!(crate::categories::NAMES.iter().all(|n| KINDS.iter().any(|k| k.ask == Some(("category", *n)))));
        // Every view is a choice of the Type filter, and the choice comes back in the address.
        assert!(KINDS.iter().all(|x| kind_of(&HashMap::from([("kind".to_string(), x.key.to_string())])).key == x.key));
    }

    #[test]
    fn says_which_was_better() {
        let row = |b: Value, st: Value| json!({ "pair": "A-B", "chain": "Base", "pool": "0xab", "poolKey": "base:0xab", "tvlUsd": 5e6, "answer": { "range": "±5%", "better": b, "stakedAprPct": st, "feeAprPct": 12.0 } });
        let h = aero_rows(&[row(json!("stake"), json!(40.0)), row(json!("dont_stake"), json!(5.0)), row(Value::Null, Value::Null)]);
        for want in [">Stake<", ">Don't stake<", "Not certain", "40.0%", "12.0%", "/pools/base/0xab"] {
            assert!(h.contains(want), "missing {want}: {h}");
        }
    }

    #[test]
    fn a_dex_leads_to_its_pools() {
        let h = dex_table(&json!({ "dexes": [{ "dex": "Uniswap V3", "chains": ["Base", "Ink", "Arc", "BNB"], "feeAprPct": 12.0, "tvlUsd": 1e9, "pools": 9 }] }), "");
        assert!(h.contains("/pools?dex=Uniswap%20V3") && h.contains("Base, Ink and 2 more"), "{h}");
    }
}
