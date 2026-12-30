//! The Smart LPs page (`/smart-lps`): the LPs who stayed in range and beat just holding, from the `smart_lps` tool, which
//! also filters, sorts and pages. "Copy range" opens Add LP on that pool with the same low and high around today's price.

use super::*;

const SORTS: [(&str, &str); 5] = [("best", "Best"), ("vsHold", "vs hold"), ("feeApr", "Fee APR"), ("value", "Size"), ("days", "Days")];
/// Tiny positions made up the top: of 100 on 2026-12-25 the yearly rates above 5,000% were all on less than $2,000, while the
/// middle rate was the same at every size.
const MINS: [(&str, &str); 5] = [("0", "Any"), ("2000", "$2K+"), ("10000", "$10K+"), ("25000", "$25K+"), ("100000", "$100K+")];
const PER_PAGE: usize = 50;

fn signed(x: f64) -> String {
    format!("{}{}%", if x > 0.0 { "+" } else { "" }, pct_plain(x))
}

/// One LP: where, and what it made against holding. The columns are placed by the list's own style.
fn row(l: &Value) -> String {
    let f = |k: &str| l[k].as_f64().unwrap_or(0.0);
    let href = pool_href(s(l, "pool"));
    let copy = if l["canAddOnBtb"] == true { format!(r#"<a class="btn" href="{href}/add?low={}&amp;high={}">Copy range</a>"#, f("lowPct"), f("highPct")) } else { String::new() };
    let short = |x: f64| format!("{}{}%", if x > 0.0 { "+" } else { "" }, pct_plain((x * 10.0).round() / 10.0));
    let days = l["days"].as_f64().map(|d| format!(r#" <span class="sep">·</span> <span class="{}">{d:.0} days</span>"#, if l["nowInRange"] == false { "nte" } else { "" })).unwrap_or_default();
    format!(
        r#"<li>{}<div class="l1"><a class="pn" href="{href}"><b>{}</b></a><span class="stk">{}</span><span class="apr">{}</span></div><div class="l2"><span class="at">{}<span class="net">{}</span> <span class="sep">·</span> <span class="dx">{}</span>{days}{}</span><span class="extra">{} to {}</span><span class="tvl">{}</span></div><div class="acts">{copy}</div></li>"#,
        pair_logos(l), esc(s(l, "pair")), usd_v(&l["valueUsd"]), signed(f("netPct")), mini(Some(&crate::logos::chain_logo_path(s(l, "chain")))), esc(s(l, "chain")), esc(&shown_dex(s(l, "dex"))),
        if l["nowInRange"] == false { r#" <span class="sep">·</span> <span class="warn">Out of range</span>"# } else { "" }, short(f("lowPct")), short(f("highPct")), pct(&l["feeAprPct"])
    )
}

/// The rows and the page links. Pure, so it is tested.
fn render(v: &Value, page: usize, link: impl Fn(usize) -> String) -> String {
    let lps = v["lps"].as_array().cloned().unwrap_or_default();
    let count = v["matches"].as_u64().unwrap_or(lps.len() as u64) as usize;
    let rows = if lps.is_empty() { r#"<p class="pad muted">No LPs match. Try fewer filters.</p>"#.to_string() } else { format!("<ul data-fold>{}</ul>", lps.iter().map(row).collect::<String>()) };
    let mut h = format!(
        r#"<div class="pl-top"><span>{count} smart LPs</span><a href="/pools">All pools</a><a href="/dexes">DEXes</a></div><section class="panel plist nt"><div class="plh"><span></span><span class="stk k">Size</span><span class="apr k">vs hold</span><span class="extra k">Range</span><span class="tvl k">Fee APR</span></div>{rows}</section>"#
    );
    let pages = count.div_ceil(PER_PAGE);
    if page < pages {
        h.push_str(&ui::more(&link(page + 1)));
    }
    h
}

/// Networks whose figures are more than two days older than the newest ones, with their date.
fn older(v: &Value) -> String {
    let time = |v: &Value| v.as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok());
    let Some(newest) = time(&v["updatedAt"]) else { return String::new() };
    let old: Vec<String> = v["chains"].as_array().into_iter().flatten().filter_map(|c| time(&c["updatedAt"]).filter(|t| (newest - *t).num_hours() > 48).map(|t| format!("{}: {}", esc(s(c, "name")), t.format("%-d %b")))).collect();
    if old.is_empty() { String::new() } else { format!(" Older: {}.", old.join(", ")) }
}

/// The choices of a menu from the tool's own counts.
fn menu(v: &Value, all: &str, shown: impl Fn(&str) -> String) -> Vec<(String, String)> {
    std::iter::once((String::new(), all.to_string())).chain(v.as_array().into_iter().flatten().map(|x| (s(x, "name").to_string(), format!("{} ({})", shown(s(x, "name")), x["count"])))).collect()
}

/// `/smart-lps`
pub async fn smart_lps(State(app): State<App>, Query(qm): Q) -> Response {
    let mut pg = Page::new("Smart LPs", "pools", None);
    pg.canonical = Some("/smart-lps");
    pg.desc = Some("Liquidity providers who stayed in range and made more than just holding both tokens. Copy their range.");
    pg.tools.push("smart_lps");
    let (chain, dex, now) = (q(&qm, "chain"), q(&qm, "dex"), q(&qm, "now") == "1");
    let sort = SORTS.iter().map(|x| x.0).find(|x| *x == q(&qm, "sort")).unwrap_or("best");
    let min = MINS.iter().map(|x| x.0).find(|x| *x == q(&qm, "min")).unwrap_or(MINS[1].0);
    let page: usize = q(&qm, "page").parse().unwrap_or(1).clamp(1, 1000);
    let mut a = args(&[("limit", json!(PER_PAGE)), ("offset", json!((page - 1) * PER_PAGE)), ("sortBy", json!(sort)), ("minValueUsd", json!(min.parse::<f64>().unwrap_or(0.0))), ("inRangeNow", json!(now))]);
    for (k, v) in [("chain", chain), ("dex", dex)] {
        if !v.is_empty() {
            a.insert(k.into(), json!(v));
        }
    }
    let r = api(&app, "smart_lps", a).await;
    let none = Value::Null;
    let v = r.as_ref().unwrap_or(&none);
    let (chains, dexes) = (menu(&v["chains"], "All chains", |x| x.to_string()), menu(&v["dexes"], "All DEXes", shown_dex));
    let logos: Vec<String> = chains.iter().map(|c| if c.0.is_empty() { String::new() } else { crate::logos::chain_logo_path(&c.0) }).collect();
    let own = |l: &[(&str, &str)]| -> Vec<(String, String)> { l.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect() };
    let (sorts, mins) = (own(&SORTS), own(&MINS));
    let pick = |name, title, cur, none, opts, logos| ui::Pick { name, title, cur, none, opts, logos };
    let bar = ui::Bar {
        action: "/smart-lps",
        filters: vec![pick("chain", "Network", chain, "", &chains, &logos), pick("dex", "DEX", dex, "", &dexes, &[])],
        toggles: vec![("now", "In range now", now)],
        settings: vec![pick("min", "Size", min, MINS[1].0, &mins, &[]), pick("sort", "Sort", sort, "best", &sorts, &[])],
        ..Default::default()
    }
    .html();
    let link = |p: usize| format!("/smart-lps?{}", qs(&[("chain", chain.into()), ("dex", dex.into()), ("min", min.into()), ("now", if now { "1".into() } else { String::new() }), ("sort", sort.into()), ("page", p.to_string())]));
    let list = match &r {
        Ok(v) => render(v, page, link),
        Err(e) => note(e, true),
    };
    let body = format!(
        r#"<section class="bar"><h1 class="sr">Smart LPs</h1><div class="lean-top">{bar}</div></section>{list}<p class="muted plf">They stayed in range and beat just holding. The past is no promise. Not financial advice.{}{}</p>"#,
        v["updatedAt"].as_str().map(|t| format!(" Updated {}.", esc(&nice_time(t)))).unwrap_or_default(),
        older(v)
    ) + &ui::answers("About smart LPs", &if page > 1 { vec![] } else { answers::smart(v) });
    ok(pg.render(&body), if r.is_ok() { "public, max-age=60" } else { "no-store" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_the_list_like_pools() {
        let r = json!({ "matches": 60, "updatedAt": "2026-12-23T04:00:00Z", "lps": [
            { "pool": "base:0xabc", "pair": "WETH-USDC", "dex": "PancakeSwap", "chain": "Base", "netPct": 3.2, "feeAprPct": 40.0, "lowPct": -5.04, "highPct": 6.0, "days": 12, "inRangePct": 91.0, "nowInRange": true, "valueUsd": 5200.0, "halfWidthPct": 5.5, "canAddOnBtb": true },
            { "pool": "ethereum:0xdef", "pair": "WBTC-WETH", "dex": "Uniswap V3", "chain": "Ethereum", "netPct": -1.0, "feeAprPct": 8.0, "lowPct": -2.0, "highPct": 2.0, "days": 30, "nowInRange": false, "canAddOnBtb": false },
        ] });
        let h = render(&r, 1, |p| format!("/smart-lps?page={p}"));
        for want in ["60 smart LPs", "WETH-USDC", "+3.2%", "-5% to +6%", "12 days", "/add?low=-5.04&amp;high=6", "Pancake", "Out of range", "data-more", "Show more", "page=2"] {
            assert!(h.contains(want), "missing {want}: {h}");
        }
        assert_eq!(h.matches("Copy range").count(), 1);
        assert!(render(&json!({ "lps": [] }), 1, |_| String::new()).contains("No LPs match"));
        let dated = json!({ "updatedAt": "2026-12-26T03:52:00.000Z", "chains": [{ "name": "Base", "updatedAt": "2026-11-13T05:53:00.000Z" }, { "name": "Ethereum", "updatedAt": "2026-12-25T05:00:00.000Z" }] });
        assert_eq!(older(&dated), " Older: Base: 13 Nov.");
        assert_eq!(menu(&json!([{ "name": "Base", "count": 3 }]), "All chains", |x| x.into())[1].1, "Base (3)");
    }
}
