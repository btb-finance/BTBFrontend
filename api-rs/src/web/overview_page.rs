//! The Overview page (`/overview`): the whole market on one screen. A strip of headline numbers, then one compact card per
//! area (top pools, Aave, Morpho, Pendle, Kamino, Aero allocation, DEX yields), each with its best few rows and a
//! link to the full page. Every number comes from an API tool (chain_summary, dex_summary, top_pools, compare_yield,
//! pendle_markets, aero_allocate); this file only arranges them.

use super::*;

const STYLE: &str = r#"<style>
.ovk{display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:10px;margin:4px 0 16px}
.ovk>div{background:var(--card);border:1px solid var(--line);border-radius:14px;padding:14px 16px;min-width:0}
.ovk .v{font-size:var(--t-title3);font-weight:600;line-height:1.2;letter-spacing:var(--tight);font-family:var(--font);font-variant-numeric:tabular-nums}.ovk .k{color:var(--mute);font-size:var(--t-cap);margin-top:2px;line-height:1.25}
.ovg{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:18px 14px}
.ovs{min-width:0;display:flex;flex-direction:column}
.ovh{display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap;margin:0 2px 7px}.ovh h2{margin:0;display:flex;align-items:center;gap:6px;font-size:var(--t-head);font-weight:600;letter-spacing:var(--tight)}.ovh h2 svg{color:var(--mute);flex:none}
.ovh .bt{display:flex;align-items:center;gap:5px;flex-wrap:wrap}.ovh .bt a{display:inline-flex;align-items:center;height:24px;padding:0 9px;border-radius:999px;border:1px solid var(--line2);font-size:var(--t-cap);font-weight:600;color:var(--text);white-space:nowrap}.ovh .bt a:hover{background:var(--card2)}.ovh .bt a.all{border-color:transparent;color:var(--mute);padding:0 4px}
.ovmore{margin-top:16px}.ovmore>summary{display:flex;width:max-content;margin:0 auto;list-style:none;border-radius:999px}.ovmore>summary::-webkit-details-marker{display:none}.ovmore[open]>summary{display:none}a.ovrow{color:var(--text)}@media (hover:hover){a.ovrow:hover{background:var(--card2);color:var(--text)}}
.ovl{display:grid;background:var(--card);border:1px solid var(--line);border-radius:14px;overflow:hidden;flex:1;align-content:start}
.ovrow{display:flex;align-items:center;gap:10px;padding:10px 14px;min-width:0}.ovrow+.ovrow{border-top:1px solid var(--line)}
.ovrow .lg{position:relative;flex:none;width:28px;height:28px;border-radius:50%;background:var(--card);overflow:hidden;display:grid;place-items:center;font-size:var(--t-cap);font-weight:600;color:var(--mute)}.ovrow .lg img{position:absolute;inset:0;width:100%;height:100%;object-fit:cover;background:#fff}
.ovrow .lg2{display:inline-flex;flex:none}.ovrow .lg2 .lg{width:24px;height:24px;border:1.5px solid var(--card2)}.ovrow .lg2 .lg+.lg{margin-left:-8px}
.ovrow .m{flex:1;min-width:0}.ovrow .m b{display:block;font-size:var(--t-sub);font-weight:600;line-height:1.25;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.ovrow .sb{display:flex;align-items:center;gap:5px;margin-top:2px;color:var(--mute);font-size:var(--t-cap);line-height:1.2;min-width:0}.ovrow .sb span{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.ovrow .pi{position:relative;flex:none;width:14px;height:14px;border-radius:50%;background:var(--card);overflow:hidden;display:inline-grid;place-items:center;font-size:var(--t-cap2);font-weight:600}.ovrow .pi img{position:absolute;inset:0;width:100%;height:100%;object-fit:cover}
.ovrow .r{flex:none;text-align:right}.ovrow .r b{display:block;font-size:var(--t-sub);font-weight:600;line-height:1.25;color:var(--text);font-family:var(--font);font-variant-numeric:tabular-nums}.ovrow .r span{display:block;margin-top:2px;color:var(--mute);font-size:var(--t-cap);line-height:1.2}
.ovl .none{padding:14px;color:var(--mute);font-size:var(--t-foot)}
@media (max-width:960px){.ovk{grid-template-columns:repeat(2,minmax(0,1fr))}}
@media (max-width:740px){.ovg{grid-template-columns:minmax(0,1fr)}}
@media (max-width:640px){.ovk{gap:8px;margin:4px 0 12px}.ovk>div{padding:11px 12px}.ovk .v{font-size:var(--t-head)}.ovrow{padding:9px 12px;gap:8px}.ovrow .m b,.ovrow .r b{font-size:var(--t-foot)}.ovrow .sb,.ovrow .r span{font-size:var(--t-cap)}}
</style>"#;

/// One headline number and what it is.
fn tile(value: &str, label: &str) -> String {
    format!(r#"<div><div class="v">{}</div><div class="k">{}</div></div>"#, esc(value), esc(label))
}

/// A round logo: the image when there is one, the first letter under it otherwise (or when the image fails to load).
fn logo(url: Option<&str>, letter: &str) -> String {
    let img = url.filter(|u| u.starts_with("https://") || u.starts_with('/')).map(|u| format!(r#"<img src="{}" alt="" width="28" height="28" loading="lazy" decoding="async" onerror="this.style.visibility='hidden'">"#, esc(u))).unwrap_or_default();
    format!(r#"<span class="lg">{}{img}</span>"#, esc(&letter.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default()))
}

/// The icon of a protocol, from DefiLlama's icon set (the first letter shows when there is none).
pub(super) fn proto_icon(name: &str) -> String {
    let n = name.to_lowercase();
    let slug = [("aave", "aave-v3"), ("morpho", "morpho"), ("kamino", "kamino-lend"), ("jupiter", "jupiter-lend"), ("pendle", "pendle"), ("euler", "euler"), ("fluid", "fluid"), ("spark", "sparklend"), ("yearn", "yearn-finance"), ("compound", "compound-v3"), ("moonwell", "moonwell"), ("venus", "venus"), ("lido", "lido"), ("rocket", "rocket-pool"), ("jito", "jito"), ("sanctum", "sanctum"), ("aero", "aerodrome-v2"), ("uniswap", "uniswap-v3"), ("pancake", "pancakeswap-amm-v3"), ("silo", "silo-v2")]
        .iter().find(|(k, _)| n.contains(k)).map(|(_, v)| *v);
    let letter = name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    match slug {
        Some(sl) => format!(r#"<span class="pi">{}<img src="https://icons.llamao.fi/icons/protocols/{sl}?w=32&amp;h=32" alt="" width="16" height="16" loading="lazy" decoding="async" onerror="this.style.visibility='hidden'"></span>"#, esc(&letter)),
        None => format!(r#"<span class="pi">{}</span>"#, esc(&letter)),
    }
}

/// The market's own page at Pendle, where the fixed rate is bought.
fn pendle_url(m: &Value) -> String {
    format!("https://app.pendle.finance/trade/markets/{}/swap?chain={}", s(m, "market"), crate::pools::chain_key(s(m, "chain")))
}

/// One row, opening what it shows: logo, title, the protocol line under it, and the number with its amount on the right.
fn orow(href: &str, logos: &str, title: &str, proto: &str, line: &str, main: &str, sub: &str) -> String {
    format!(
        r#"<a class="ovrow" href="{}"{}>{logos}<div class="m"><b>{}</b><div class="sb">{}<span>{}</span></div></div><div class="r"><b>{}</b><span>{}</span></div></a>"#,
        esc(href), if href.starts_with("https://") { r#" target="_blank" rel="noopener""# } else { "" }, esc(title), proto_icon(proto), esc(line), esc(main), esc(sub)
    )
}

/// One button in a section header: label, address, whether it is the main one, whether it opens another site.
type Act<'a> = (&'a str, String, bool, bool);

/// A section: a heading with its buttons, and a rounded list of rows.
fn section(title: &str, rows: Vec<String>, acts: Vec<Act>, all: &str) -> String {
    let buttons: String = acts.iter().map(|(label, to, primary, external)| format!(r#"<a class="{}" href="{}"{}>{}</a>"#, if *primary { "p" } else { "" }, esc(to), if *external { r#" target="_blank" rel="noopener noreferrer""# } else { "" }, esc(label))).collect();
    // Nothing in it: the section takes no room.
    if rows.is_empty() {
        return String::new();
    }
    let body = rows.concat();
    format!(
        r##"<section class="ovs"><div class="ovh"><h2>{}</h2><div class="bt">{buttons}<a class="all" href="{}">See all &rarr;</a></div></div><div class="ovl">{body}</div></section>"##,
        esc(title), esc(all)
    )
}

fn f(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str().and_then(|x| x.parse().ok())).unwrap_or(0.0)
}

pub(super) fn cap_first(t: &str) -> String {
    let mut c = t.chars();
    c.next().map(|x| x.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// The USDC logo through our own logo address (the rows are USDC lending).
const USDC_LOGO: &str = "/logo/token/base/0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";

/// A lending, vault or fixed rate market as a row: its name, "<protocol> · <chain>", "8.02% APY", "$6.9M supplied".
fn market_row(m: &Value) -> String {
    let fixed = m["fixedApyPct"].is_number();
    let name = if s(m, "name").is_empty() { s(m, "token") } else { s(m, "name") };
    let apy = if fixed { f(&m["fixedApyPct"]) } else { f(&m["totalApyPct"]) };
    let tvl = if m["liquidityUsd"].is_number() { f(&m["liquidityUsd"]) } else { f(&m["tvlUsd"]) };
    let protocol = if fixed { "Pendle" } else { s(m, "protocol") };
    let to = if s(m, "chain").eq_ignore_ascii_case("solana") { "/earn?token=USDC&chain=solana" } else { "/earn?token=USDC" };
    orow(to, &logo(Some(USDC_LOGO), "U"), name, protocol, &format!("{} · {}", protocol, cap_first(s(m, "chain"))), &format!("{apy:.2}% {}", if fixed { "fixed" } else { "APY" }), &format!("{} {}", usd(tvl), if fixed { "liquidity" } else { "supplied" }))
}

/// The best few markets of one protocol (one per chain when `per_chain`), from a `compare_yield` answer.
fn protocol_markets(v: &Result<Value, String>, protocol: &str, per_chain: bool, n: usize) -> Vec<Value> {
    let mut seen = std::collections::HashSet::new();
    v.as_ref().ok().and_then(|v| v["markets"].as_array()).into_iter().flatten()
        .filter(|m| protocol.is_empty() || s(m, "protocol") == protocol)
        .filter(|m| !per_chain || seen.insert(s(m, "chain").to_string()))
        .take(n).cloned().collect()
}


/// The page body from the tool answers. Pure, so it is tested.
#[allow(clippy::too_many_arguments)]
fn render(chains: &Result<Value, String>, dexes: &Result<Value, String>, pools: &Result<Value, String>, usdc_lend: &Result<Value, String>, usdc_vault: &Result<Value, String>, pendle: &Result<Value, String>, sol: &Result<Value, String>, aero: &Result<Value, String>, staking: &Result<Value, String>) -> String {
    let mut h = String::from(STYLE);
    // The headline numbers.
    let cs: Vec<Value> = chains.as_ref().ok().and_then(|v| v["chains"].as_array().cloned()).unwrap_or_default();
    let n_pools: f64 = cs.iter().map(|c| f(&c["all"]["pools"])).sum();
    let tvl: f64 = cs.iter().map(|c| f(&c["all"]["tvlUsd"])).sum();
    let fees_24h: f64 = dexes.as_ref().ok().and_then(|v| v["dexes"].as_array()).map(|d| d.iter().map(|x| f(&x["fees24hUsd"])).sum()).unwrap_or(0.0);
    let mut all_yield: Vec<Value> = Vec::new();
    for r in [usdc_lend, usdc_vault] {
        all_yield.extend(r.as_ref().ok().and_then(|v| v["markets"].as_array().cloned()).unwrap_or_default());
    }
    let apy_of = |m: &Value| if m["fixedApyPct"].is_number() { f(&m["fixedApyPct"]) } else { f(&m["totalApyPct"]) };
    all_yield.sort_by(|a, b| apy_of(b).total_cmp(&apy_of(a)));
    let best_yield = all_yield.first().map(apy_of);
    h.push_str(r#"<div class="ovk">"#);
    h.push_str(&tile(&thousands(n_pools as u64), "Pools tracked"));
    h.push_str(&tile(&usd(tvl), "Total value in pools"));
    h.push_str(&tile(&usd(fees_24h), "LP fees, 24h"));
    h.push_str(&tile(&best_yield.map(|x| format!("{x:.2}%")).unwrap_or_else(|| "n/a".into()), "Best USDC yield"));
    h.push_str("</div>");

    h.push_str(r#"<div class="ovg">"#);
    // Yield highlights: the best USDC rates across lending and vaults, mixed (Pendle has its own section: its markets are other tokens).
    h.push_str(&section("Yield highlights", all_yield.iter().filter(|m| f(&m["tvlUsd"]).max(f(&m["liquidityUsd"])) >= 1_000_000.0).take(5).map(market_row).collect(), vec![("Deposit USDC", "/earn?token=USDC".into(), true, false)], "/earn?token=USDC"));
    // Top pools by fees.
    let top_pools: Vec<String> = pools.as_ref().ok().and_then(|v| v["pools"].as_array()).into_iter().flatten().take(5).map(|p| {
        let toks = p["tokenLogos"].as_array();
        let names: Vec<&str> = s(p, "pair").split(['-', '/']).collect();
        let one = |i: usize| logo(toks.and_then(|l| l.get(i)).and_then(|u| u.as_str()), names.get(i).copied().unwrap_or("?"));
        let apr = f(&p["aprPct"]);
        orow(&if s(p, "key").is_empty() { "/pools".to_string() } else { pool_href(s(p, "key")) }, &format!(r#"<span class="lg2">{}{}</span>"#, one(0), one(1)), s(p, "pair"), s(p, "dex"), &format!("{} · {}", shown_dex(s(p, "dex")), s(p, "chain")), &format!("{} fees", usd(f(&p["fees24hUsd"]))), &format!("{apr:.0}% APR"))
    }).collect();
    h.push_str(&section("Top pools", top_pools, vec![("Add liquidity", "/pools".into(), true, false)], "/pools"));
    // Pendle.
    let pend: Vec<Value> = pendle.as_ref().ok().and_then(|v| v["markets"].as_array().cloned()).unwrap_or_default();
    let pendle_acts: Vec<Act> = match pend.first() {
        Some(m) => vec![("Buy the top fixed rate", pendle_url(m), true, true)],
        None => Vec::new(),
    };
    h.push_str(&section("Pendle fixed rates", pend.iter().take(5).map(|m| {
        let tvl = f(&m["liquidityUsd"]);
        orow(&pendle_url(m), &logo(None, s(m, "name")), &format!("{} until {}", s(m, "name"), s(m, "maturity")), "Pendle", &format!("Pendle · {}", cap_first(s(m, "chain"))), &format!("{:.2}% fixed", f(&m["fixedApyPct"])), &format!("{} liquidity", usd(tvl)))
    }).collect(), pendle_acts, "/earn?token=USDe"));
    // Liquid staking.
    let mut stake: Vec<Value> = staking.as_ref().ok().and_then(|v| v["staking"].as_array().cloned()).unwrap_or_default().into_iter().filter(|x| f(&x["tvlUsd"]) >= 20_000_000.0).collect();
    stake.sort_by(|a, b| f(&b["stakingApyPct"]).total_cmp(&f(&a["stakingApyPct"])));
    let mut stake_acts: Vec<Act> = Vec::new();
    if let Some(x) = stake.iter().find(|x| !s(x, "chain").eq_ignore_ascii_case("solana")) {
        let chain = s(x, "chain").split_whitespace().next().unwrap_or("ethereum").to_lowercase();
        stake_acts.push(("Get the best one", format!("/swap?chain={}&from=ETH&to={}", urlenc(&chain), urlenc(s(x, "token"))), true, false));
    }
    h.push_str(&section("Liquid staking", stake.iter().take(5).map(|x| orow("/earn?token=Staking", &logo(None, s(x, "token")), s(x, "token"), s(x, "protocol"), &format!("{} · {}", s(x, "protocol"), cap_first(s(x, "chain"))), &format!("{:.2}% APY", f(&x["stakingApyPct"])), &format!("{} staked", usd(f(&x["tvlUsd"]))))).collect(), stake_acts, "/earn?token=Staking"));
    // The four answers most people come for are above; the rest opens on a tap.
    let first = h.contains(r#"class="ovl""#);
    if first {
        h.push_str(r#"</div><details class="ovmore"><summary class="btn">Show more rates</summary><div class="ovg">"#);
    }
    // Aave V3, one row per chain.
    h.push_str(&section("Aave V3", protocol_markets(usdc_lend, "Aave V3", true, 5).iter().map(market_row).collect(), vec![("Deposit USDC", "/earn?token=USDC".into(), true, false)], "/earn?token=USDC"));
    // Morpho vaults.
    h.push_str(&section("Morpho vaults", protocol_markets(usdc_vault, "Morpho", false, 5).iter().map(market_row).collect(), vec![("Deposit in a vault", "/earn?token=USDC".into(), true, false)], "/earn?token=USDC"));
    // Kamino and Jupiter Lend on Solana.
    h.push_str(&section("Solana lending", protocol_markets(sol, "", false, 5).iter().map(market_row).collect(), vec![("Open Kamino", "https://kamino.com/earn/lend".into(), true, true), ("Open Jupiter Lend", "https://jup.ag/lend".into(), false, true)], "/earn?token=USDC&chain=solana"));
    // Aero allocation.
    let alloc: Vec<String> = aero.as_ref().ok().and_then(|v| v["ranked"].as_array()).into_iter().flatten().filter(|r| r["aprPct"].as_f64().is_some()).take(5).map(|r| orow("/allocate", &logo(None, s(r, "pair")), s(r, "pair"), "Aero", &format!("Aero · {}", cap_first(s(r, "chain"))), &format!("{:.0}% APR", f(&r["aprPct"])), "for 10,000 sAERO")).collect();
    h.push_str(&section("Aero allocation", alloc, vec![("Allocate my sAERO", "/allocate".into(), true, false)], "/allocate"));
    // DEX yields.
    let dx: Vec<String> = dexes.as_ref().ok().and_then(|v| v["dexes"].as_array()).into_iter().flatten().filter(|d| f(&d["feeAprPct"]) > 0.0 && f(&d["tvlUsd"]) >= 100_000_000.0).take(5).map(|d| orow("/dexes", &logo(d["dexLogo"].as_str().or_else(|| d["topPool"]["dexLogo"].as_str()), s(d, "dex")), &shown_dex(s(d, "dex")), s(d, "dex"), &format!("{} pools", thousands(f(&d["pools"]) as u64)), &format!("{:.1}% APR", f(&d["feeAprPct"])), &format!("{} fees, 24h", usd(f(&d["fees24hUsd"]))))).collect();
    h.push_str(&section("DEX yields", dx, vec![("Add liquidity", "/pools".into(), true, false)], "/dexes"));
    if !h.contains(r#"class="ovl""#) {
        h.push_str(r#"<div class="none">Nothing to show right now</div>"#);
    }
    h.push_str("</div>");
    if first {
        h.push_str("</details>");
    }
    h
}

/// `/overview`: the page answers at once; the cards fill in.
pub async fn overview() -> Response {
    let mut pg = Page::new("Overview", "overview", None);
    pg.tools.extend(["chain_summary", "dex_summary", "top_pools", "compare_yield", "pendle_markets", "aero_allocate", "staking_rates"]);
    pg.extra_js = Some(super::swap_page::FILL_JS);
    let body = format!(
        r#"<h1 class="sr">Overview</h1>{}"#,
        super::swap_page::pending("/overview/data").replace(r#"<div class="qcard"><div class="skel" style="height:150px;margin:8px 0"></div></div>"#, r#"<div class="skel" style="height:84px;margin:12px 0"></div><div class="skel" style="height:360px"></div>"#)
    );
    ok(pg.render(&body), "no-store")
}

/// `/overview/data`: the strip and the cards as a fragment (cached 60s across visitors).
pub async fn data(State(app): State<App>) -> Response {
    static CACHE: std::sync::LazyLock<std::sync::RwLock<Option<(std::time::Instant, String)>>> =
        std::sync::LazyLock::new(|| std::sync::RwLock::new(None));
    if let Some(html) = CACHE.read().ok().and_then(|g| g.as_ref().filter(|(t, _)| t.elapsed().as_secs() < 60).map(|(_, h)| h.clone())) {
        return super::swap_page::fragment(html);
    }
    let yq = |kind: &str, chain: &str, n: u32| {
        let mut a = args(&[("token", json!("USDC")), ("kinds", json!([kind])), ("limit", json!(n)), ("minTvlUsd", json!(1_000_000))]);
        if !chain.is_empty() {
            a.insert("chain".into(), json!(chain));
        }
        api(&app, "compare_yield", a)
    };
    let (chains, dexes, pools, lend, vault, pendle, sol, aero, staking) = futures::join!(
        api(&app, "chain_summary", Map::new()),
        api(&app, "dex_summary", args(&[("minTvlUsd", json!(1_000_000))])),
        api(&app, "top_pools", args(&[("sortBy", json!("fees")), ("maxRisk", json!("B")), ("minTvlUsd", json!(5_000_000)), ("limit", json!(5))])),
        yq("lend", "", 50),
        yq("vault", "", 50),
        api(&app, "pendle_markets", args(&[("limit", json!(5)), ("minLiquidityUsd", json!(1_000_000))])),
        yq("lend", "solana", 5),
        api(&app, "aero_allocate", args(&[("amountSaero", json!(10000)), ("limit", json!(5))])),
        api(&app, "staking_rates", Map::new()),
    );
    let html = render(&chains, &dexes, &pools, &lend, &vault, &pendle, &sol, &aero, &staking);
    if chains.is_ok() && pools.is_ok() {
        if let Ok(mut g) = CACHE.write() {
            *g = Some((std::time::Instant::now(), html.clone()));
        }
    }
    super::swap_page::fragment(html)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_the_strip_and_the_cards() {
        let chains = Ok(json!({ "chains": [{ "chain": "Base", "all": { "pools": 1000, "tvlUsd": 2.0e9 } }, { "chain": "Ethereum", "all": { "pools": 500, "tvlUsd": 3.0e9 } }] }));
        let dexes = Ok(json!({ "dexes": [{ "dex": "Uniswap V3", "feeAprPct": 17.4, "tvlUsd": 2.0e9, "fees24hUsd": 900000.0 }, { "dex": "Aerodrome Slipstream", "feeAprPct": 9.0, "tvlUsd": 5.0e8, "fees24hUsd": 300000.0 }] }));
        let pools = Ok(json!({ "pools": [{ "pair": "WETH-USDC", "chain": "Base", "fees24hUsd": 120000.0 }, { "pair": "WBTC-WETH", "chain": "Ethereum", "fees24hUsd": 60000.0 }] }));
        let lend = Ok(json!({ "markets": [{ "protocol": "Aave V3", "chain": "Base", "name": "Aave V3 USDC", "totalApyPct": 4.2 }, { "protocol": "Aave V3", "chain": "Base", "name": "x", "totalApyPct": 4.0 }, { "protocol": "Aave V3", "chain": "Ethereum", "name": "y", "totalApyPct": 3.1 }, { "protocol": "Fluid", "chain": "Base", "name": "Fluid USDC", "totalApyPct": 5.0 }] }));
        let vault = Ok(json!({ "markets": [{ "protocol": "Morpho", "name": "Gauntlet USDC Prime", "totalApyPct": 6.5, "tvlUsd": 5.0e7 }] }));
        let pendle = Ok(json!({ "markets": [{ "name": "sUSDe", "maturity": "2027-02-25", "fixedApyPct": 4.4 }] }));
        let sol = Ok(json!({ "markets": [{ "protocol": "Kamino", "name": "Main", "totalApyPct": 8.0 }] }));
        let aero = Ok(json!({ "ranked": [{ "pair": "WETH-USDC", "chain": "base", "aprPct": 55.0 }] }));
        let staking = Ok(json!({ "staking": [{ "protocol": "Rocket Pool", "token": "rETH", "chain": "Ethereum", "stakingApyPct": 2.6, "tvlUsd": 1.0e9 }, { "protocol": "Jito", "token": "JitoSOL", "chain": "Solana", "stakingApyPct": 6.1, "tvlUsd": 5.0e8 }, { "protocol": "Tiny", "token": "tSOL", "chain": "Solana", "stakingApyPct": 30.0, "tvlUsd": 1000.0 }] }));
        let h = render(&chains, &dexes, &pools, &lend, &vault, &pendle, &sol, &aero, &staking);
        for want in ["1,500", "$5.00B", "$1.20M", "Yield highlights", "Top pools", "WETH-USDC", "$120", "Aave V3", "Gauntlet USDC Prime", "sUSDe until 2027-02-25", "Solana lending", "Liquid staking", "JitoSOL", "Get the best one", "/swap?chain=ethereum&amp;from=ETH&amp;to=rETH", "Aerodrome Slipstream (old)", "Aero allocation", "Open Kamino", "Buy the top fixed rate", "See all", "APY", "supplied"] {
            assert!(h.contains(want), "missing {want}");
        }
        // Aave shows one row per chain (Base once, not twice), and other protocols stay out of its card.
        assert_eq!(h.matches("4.20%").count(), 1);
        assert!(!h.contains("4.00%") && !h.contains("Fluid USDC"));
        let none: Result<Value, String> = Err("down".into());
        assert!(!h.contains("tSOL"), "tiny staking pools stay out");
        assert!(render(&none, &none, &none, &none, &none, &none, &none, &none, &none).contains("Nothing to show right now"));
    }
}
