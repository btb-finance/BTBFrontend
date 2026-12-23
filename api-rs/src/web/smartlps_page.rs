//! The Smart LPs page (`/smart-lps`): the LPs who stayed in range and beat just holding, from the `smart_lps` tool, which
//! also filters, sorts and pages. "Copy range" opens Add LP on that pool with the same low and high around today's price.

use super::*;

const SORTS: [(&str, &str); 5] = [("best", "Best"), ("vsHold", "vs hold"), ("feeApr", "Fee APR"), ("value", "Size"), ("days", "Days")];
const MINS: [(&str, &str); 4] = [("0", "Any size"), ("1000", "$1K+"), ("10000", "$10K+"), ("100000", "$100K+")];
const PER_PAGE: usize = 50;

const STYLE: &str = r#"<style>table.slp .warn{color:var(--amber)}table.slp td{white-space:nowrap}
@media (max-width:820px){table.slp td[data-label=Now]{grid-column:3;grid-row:1;justify-self:end;align-self:start}table.slp td[data-label=Now]::before,table.slp td.hide{display:none!important}table.slp td:first-child{white-space:normal}table.slp td[data-label=Range]{grid-column:span 2}}</style>"#;

fn signed(x: f64) -> String {
    format!("{}{}%", if x > 0.0 { "+" } else { "" }, pct_plain(x))
}

/// One LP in the same shape as a pool.
fn row(l: &Value) -> String {
    let f = |k: &str| l[k].as_f64().unwrap_or(0.0);
    let href = pool_href(s(l, "pool"));
    let copy = if l["canAddOnBtb"] == true { format!(r#"<a class="btn go" href="{href}/add?low={}&amp;high={}">Copy range</a>"#, f("lowPct"), f("highPct")) } else { String::new() };
    let short = |x: f64| format!("{}{}%", if x > 0.0 { "+" } else { "" }, pct_plain((x * 10.0).round() / 10.0));
    format!(
        r#"<tr><td><div class="pc">{}<div><a href="{href}"><b>{}</b></a><div class="muted sub2" style="font-size:var(--t-foot)">{} {} <span class="sep">·</span> {} {}</div></div></div></td><td class="n {}">{}</td><td class="n">{}</td><td class="n">{} to {}</td><td class="n hide">{}</td><td class="n">{}</td><td class="n hide">{}</td><td>{}</td><td class="acts">{copy}</td></tr>"#,
        pair_logos(l), esc(s(l, "pair")), mini(Some(&crate::logos::chain_logo_path(s(l, "chain")))), esc(s(l, "chain")), mini(l["dexLogo"].as_str()), esc(&shown_dex(s(l, "dex"))),
        if f("netPct") >= 0.0 { "up" } else { "down" }, signed(f("netPct")), pct(&l["feeAprPct"]), short(f("lowPct")), short(f("highPct")),
        l["inRangePct"].as_f64().map(|x| format!("{x:.0}%")).unwrap_or_else(|| "-".into()), usd_v(&l["valueUsd"]), f("days"),
        if l["nowInRange"] == false { r#"<span class="warn">Out of range</span>"# } else { "In range" }
    )
}

/// The panel with the rows and the page links. Pure, so it is tested.
fn render(v: &Value, page: usize, link: impl Fn(usize) -> String) -> String {
    let lps = v["lps"].as_array().cloned().unwrap_or_default();
    let (count, from) = (v["matches"].as_u64().unwrap_or(lps.len() as u64) as usize, (page - 1) * PER_PAGE);
    let rows = if lps.is_empty() { r#"<tr><td colspan="9" class="muted">No LPs match. Try fewer filters.</td></tr>"#.to_string() } else { lps.iter().map(row).collect() };
    let span = if lps.is_empty() { String::new() } else { format!("{} to {}{}", from + 1, from + lps.len(), v["updatedAt"].as_str().map(|t| format!(" · updated {}", nice_time(t))).unwrap_or_default()) };
    let mut h = format!(
        r#"<section class="panel"><div class="ph"><h2>{count} smart LPs</h2><span class="muted" style="font-size:var(--t-foot)">{}</span></div><div class="scroll"><table class="pools slp"><thead><tr><th>Pool</th><th class="n">Beat holding</th><th class="n">Fee APR</th><th class="n">Range</th><th class="n hide">Time in range</th><th class="n">Size</th><th class="n hide">Days</th><th>Now</th><th></th></tr></thead><tbody>{rows}</tbody></table></div></section>"#,
        esc(&span)
    );
    let pages = count.div_ceil(PER_PAGE);
    if pages > 1 {
        let b = |p: usize, l: &str| format!(r#"<a class="btn" href="{}">{l}</a>"#, esc(&link(p)));
        h.push_str(&format!(r#"<div class="pager">{}<span class="muted">Page {page} of {pages}</span>{}</div>"#, if page > 1 { b(page - 1, "Previous") } else { String::new() }, if page < pages { b(page + 1, "Next") } else { String::new() }));
    }
    h
}

/// The choices of a menu from the tool's own counts.
fn menu(v: &Value, all: &str, shown: impl Fn(&str) -> String) -> Vec<(String, String)> {
    std::iter::once((String::new(), all.to_string())).chain(v.as_array().into_iter().flatten().map(|x| (s(x, "name").to_string(), format!("{} ({})", shown(s(x, "name")), x["count"])))).collect()
}

/// `/smart-lps`
pub async fn smart_lps(State(app): State<App>, Query(qm): Q) -> Response {
    let mut pg = Page::new("Smart LPs", "smart-lps", None);
    pg.tools.push("smart_lps");
    let (chain, dex, now) = (q(&qm, "chain"), q(&qm, "dex"), q(&qm, "now") == "1");
    let sort = SORTS.iter().map(|x| x.0).find(|x| *x == q(&qm, "sort")).unwrap_or("best");
    let min = MINS.iter().map(|x| x.0).find(|x| *x == q(&qm, "min")).unwrap_or("0");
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
        filters: vec![pick("chain", "Chain", chain, "", &chains, &logos), pick("dex", "DEX", dex, "", &dexes, &[]), pick("min", "Size", min, "0", &mins, &[])],
        toggles: vec![("now", "In range now", now)],
        settings: vec![pick("sort", "Sort", sort, "best", &sorts, &[])],
        ..Default::default()
    }
    .html();
    let link = |p: usize| format!("/smart-lps?{}", qs(&[("chain", chain.into()), ("dex", dex.into()), ("min", min.into()), ("now", if now { "1".into() } else { String::new() }), ("sort", sort.into()), ("page", p.to_string())]));
    let list = match &r {
        Ok(v) => render(v, page, link),
        Err(e) => note(e, true),
    };
    let body = format!(
        r#"{STYLE}<section class="bar"><h1 class="sr">Smart LPs</h1>{bar}</section>{list}<p class="muted" style="font-size:var(--t-foot)">Liquidity providers who stayed in range and made more than just holding both tokens, measured daily. "Copy range" opens Add LP with the same low and high around today's price. Past results can change.</p>"#
    );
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
        for want in ["60 smart LPs", "WETH-USDC", "+3.2%", "-5% to +6%", "91%", "/add?low=-5.04&amp;high=6", "Pancake", "Out of range", "Page 1 of 2", "page=2"] {
            assert!(h.contains(want), "missing {want}: {h}");
        }
        assert_eq!(h.matches("Copy range").count(), 1);
        assert!(render(&json!({ "lps": [] }), 1, |_| String::new()).contains("No LPs match"));
        assert_eq!(menu(&json!([{ "name": "Base", "count": 3 }]), "All chains", |x| x.into())[1].1, "Base (3)");
    }
}
