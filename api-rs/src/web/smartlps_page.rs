//! The Smart LPs page (`/smart-lps`): the LPs who stayed in range and beat just holding, best first, from the `smart_lps`
//! tool. "Copy range" opens Add LP on that pool with the range's half width.

use super::*;

const STYLE: &str = r#"<style>
.slc{display:flex;gap:8px;flex-wrap:wrap;margin:12px 0}.slc a{height:34px;display:inline-flex;align-items:center;padding:0 14px;border-radius:999px;border:1px solid var(--line2);color:var(--soft);font-weight:600;font-size:var(--t-sub)}.slc a.on{background:var(--card2);color:var(--text)}
.slr{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:12px 16px;border-bottom:1px solid var(--line);flex-wrap:wrap}.slr:last-child{border-bottom:0}
.slr .l{flex:1 1 240px;min-width:0}.slr .l b{font-size:var(--t-head)}.slr .l .m{color:var(--mute);font-size:var(--t-sub);margin-top:2px}.slr .r{text-align:right}.slr .r .v{font-size:var(--t-head);font-weight:600}.slr .r .k{color:var(--mute);font-size:var(--t-foot)}
@media (max-width:640px){.slr{display:grid;grid-template-columns:minmax(0,1fr) auto}.slr .btn{grid-column:1/-1;height:44px}}
</style>"#;

fn signed(x: f64) -> String {
    format!("{}{}%", if x > 0.0 { "+" } else { "" }, pct_plain(x))
}

/// The rows from the tool answer. Pure, so it is tested.
fn render(r: &Value, chain: &str) -> String {
    let lps = r["lps"].as_array().cloned().unwrap_or_default();
    let mut chains: Vec<String> = Vec::new();
    for l in &lps {
        let c = s(l, "chain").to_string();
        if !c.is_empty() && !chains.contains(&c) {
            chains.push(c);
        }
    }
    let mut h = String::from(STYLE);
    if chains.len() > 1 {
        h.push_str(r#"<div class="slc">"#);
        h.push_str(&format!(r#"<a class="{}" href="/smart-lps">All chains</a>"#, if chain.is_empty() { "on" } else { "" }));
        for c in &chains {
            h.push_str(&format!(r#"<a class="{}" href="/smart-lps?chain={}">{}</a>"#, if c.eq_ignore_ascii_case(chain) { "on" } else { "" }, urlenc(c), esc(c)));
        }
        h.push_str("</div>");
    }
    let shown: Vec<&Value> = lps.iter().filter(|l| chain.is_empty() || s(l, "chain").eq_ignore_ascii_case(chain)).take(60).collect();
    if shown.is_empty() {
        return h + &note("No smart LPs yet. The list fills in as the daily scan measures each pool.", false);
    }
    h.push_str(r#"<div class="rows" data-fold>"#);
    for l in shown {
        let net = l["netPct"].as_f64().unwrap_or(0.0);
        let mut meta = format!("{} to {} · {}d", signed(l["lowPct"].as_f64().unwrap_or(0.0)), signed(l["highPct"].as_f64().unwrap_or(0.0)), l["days"].as_f64().unwrap_or(0.0));
        if let Some(i) = l["inRangePct"].as_f64() {
            meta.push_str(&format!(" · {}% in range", pct_plain(i)));
        }
        if l["nowInRange"] == false {
            meta.push_str(" · out of range now");
        }
        let mut sub = format!("fees {}% APR", pct_plain(l["feeAprPct"].as_f64().unwrap_or(0.0)));
        if let Some(v) = l["valueUsd"].as_f64() {
            sub.push_str(&format!(" · {}", usd_v(&json!(v))));
        }
        sub.push_str(&format!(" · {}", s(l, "owner")));
        let href = pool_href(s(l, "pool"));
        let copy = if l["canAddOnBtb"] == true { format!(r#"<a class="btn go" href="{href}/add?range={}">Copy range</a>"#, l["halfWidthPct"].as_f64().unwrap_or(5.0).max(0.1)) } else { String::new() };
        h.push_str(&format!(
            r#"<div class="slr"><div class="l"><a href="{href}"><b>{}</b></a><div class="m">{} · {}</div><div class="m">{}</div><div class="m">{}</div></div><div class="r"><div class="v {}">{}</div><div class="k">vs hold</div></div>{copy}</div>"#,
            esc(s(l, "pair")), esc(&shown_dex(s(l, "dex"))), esc(s(l, "chain")), esc(&meta), esc(&sub), if net >= 0.0 { "up" } else { "down" }, signed(net)
        ));
    }
    h.push_str("</div>");
    h
}

/// `/smart-lps`: the shell answers at once; the list fills in.
pub async fn smart_lps(Query(qm): Q) -> Response {
    let mut pg = Page::new("Smart LPs", "smart-lps", None);
    pg.tools.push("smart_lps");
    pg.extra_js = Some(super::swap_page::FILL_JS);
    let body = format!(r#"<h1 class="sr">Smart LPs</h1>{}"#, super::swap_page::pending(&format!("/smart-lps/data?chain={}", urlenc(q(&qm, "chain")))));
    ok(pg.render(&body), "no-store")
}

/// `/smart-lps/data`: the list as a fragment (cached 5 min in RAM).
pub async fn data(State(app): State<App>, Query(qm): Q) -> Response {
    static CACHE: std::sync::LazyLock<std::sync::RwLock<Option<(std::time::Instant, Value)>>> =
        std::sync::LazyLock::new(|| std::sync::RwLock::new(None));
    let chain = q(&qm, "chain").to_string();
    if let Some(v) = CACHE.read().ok().and_then(|g| g.as_ref().filter(|(t, _)| t.elapsed().as_secs() < 300).map(|(_, v)| v.clone())) {
        return super::swap_page::fragment(render(&v, &chain));
    }
    let r = api(&app, "smart_lps", args(&[("limit", json!(100))])).await;
    super::swap_page::fragment(match r {
        Ok(v) => {
            if let Ok(mut g) = CACHE.write() {
                *g = Some((std::time::Instant::now(), v.clone()));
            }
            render(&v, &chain)
        }
        Err(e) => note(&e, true),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_the_list_and_filters_by_chain() {
        let r = json!({ "lps": [
            { "pool": "base:0xabc", "pair": "WETH-USDC", "dex": "Uniswap V3", "chain": "Base", "netPct": 3.2, "feeAprPct": 40.0, "lowPct": -5.0, "highPct": 6.0, "days": 12.0, "inRangePct": 91.0, "nowInRange": true, "valueUsd": 5200.0, "owner": "0x1234...abcd", "halfWidthPct": 5.5, "canAddOnBtb": true },
            { "pool": "ethereum:0xdef", "pair": "WBTC-WETH", "dex": "Uniswap V3", "chain": "Ethereum", "netPct": -1.0, "feeAprPct": 8.0, "lowPct": -2.0, "highPct": 2.0, "days": 30.0, "nowInRange": false, "owner": "0x9999...0000", "canAddOnBtb": false },
        ] });
        let all = render(&r, "");
        for want in ["WETH-USDC", "-5% to +6%", "91% in range", "Copy range", "range=5.5", "WBTC-WETH", "out of range now", "All chains"] {
            assert!(all.contains(want), "missing {want}");
        }
        let eth = render(&r, "Ethereum");
        assert!(eth.contains("WBTC-WETH") && !eth.contains("WETH-USDC"));
        assert!(render(&json!({ "lps": [] }), "").contains("No smart LPs yet"));
    }
}
