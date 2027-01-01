//! The API section: how to connect (`/developers`), what data there is (`/data`) and what it costs (`/pricing`). Docs
//! (`docs_page.rs`) and the playground (`web.rs`) are its other views. Each fact lives on one of them only: addresses
//! and set up steps here, limits and prices on Pricing, calls and their arguments in Docs.

use super::*;

/// What changed in the API, newest first. The terms point here (`/developers#changes`).
const CHANGES: &[(&str, &str)] = &[
    ("23 December 2026: added", r#"Wallet portfolios now count loans on SparkLend, HyperLend and Venus, with <code>borrowedUsd</code> and <code>healthFactor</code> like Aave, so <code>netWorthUsd</code> goes down for a wallet that owes money there. Venus deposits (vTokens) are now <code>aToken</code> rows with the value in <code>valueUsd</code>, next to one <code>lent</code> account row. The <code>aave_health</code> warning covers these markets too and names the market in <code>protocol</code>."#),
    ("23 December 2026: fixed", r#"Coins that are only held (DAI, USDS, GHO, USDe, WBTC, BTCB and others) had the <code>kind</code> <code>deposit</code> in wallet portfolios. They are now <code>stablecoin</code> or <code>token</code>, and <code>byKind</code> follows. Totals and fields are the same."#),
    ("22 December 2026: added", r#"<code>coverage.chainsFailed</code> now lists every chain with any read that got no answer, and what was missing in <code>notRead</code>; chains we have no node for moved to <code>chainsNotCovered</code>; <code>wallet/tokens</code> counts tokens beyond the first 100 in <code>tokensOmitted</code>. Wallet portfolios now read Aave V3 on 12 more chains, among them Ink, Plasma, Monad, X Layer and Mantle, so debt there is counted, and Aave rows carry <code>pool</code>, the market they belong to."#),
];

const LISTED: &[(&str, &str)] = &[
    ("Glama", "https://glama.ai/mcp/connectors/io.github.btb-finance/defi"),
    ("MCP Registry", "https://registry.modelcontextprotocol.io/v0/servers?search=io.github.btb-finance/defi"),
    ("LobeHub", "https://lobehub.com/mcp/btb-finance-btbfrontend"),
    ("x402 List", "https://x402-list.com/services/btb-finance"),
    ("GitHub", "https://github.com/btb-finance/BTBFrontend"),
];

/// `GET /developers`: the one address, and each app with the one thing to do for it.
pub async fn connect(h: HeaderMap) -> Response {
    let mut pg = Page::new("API and MCP server", "developers", None);
    pg.desc = Some("Connect Claude, ChatGPT, Cursor or your own code to live DeFi data from 50+ chains: one MCP address and a REST API. Free to start, no signup.");
    pg.extra_js = Some("(function(){var h=location.hash;if(h.indexOf('#/')===0)location.replace('/developers/reference'+h)})();");
    let base = crate::base_url(&h);
    let (claude, cursor, vscode) = install_links(&base);
    let add = |id: &str, name: &str, how: &str, href: &str| format!(r#"<div id="{id}"><span><b>{name}</b><small>{how}</small></span><span class="r"><a class="btn" href="{}">Add</a></span></div>"#, esc(href));
    let copy = |id: &str, name: &str, how: &str, text: String| format!(r#"<div id="{id}"><span><b>{name}</b><small>{how}</small><small class="mono" id="c-{id}">{}</small></span><span class="r"><button type="button" class="btn" data-copy="c-{id}">Copy</button></span></div>"#, esc(&text));
    let apps = [
        add("claude", "Claude", "Web, desktop and phone", &claude),
        copy("chatgpt", "ChatGPT", "Settings, Apps and Connectors, add a custom connector", base.clone()),
        copy("claude-code", "Claude Code", "In a terminal", format!("claude mcp add --transport http btb {base}")),
        add("grok", "Cursor (now Grok Build)", "Or add the address in ~/.cursor/mcp.json", &cursor),
        add("vscode", "VS Code", "Or add the address in .vscode/mcp.json", &vscode),
        copy("gemini", "Gemini CLI", "In ~/.gemini/settings.json", format!(r#"{{ "mcpServers": {{ "btb": {{ "httpUrl": "{base}" }} }} }}"#)),
        copy("any", "Any other agent", "JSON-RPC over HTTP", format!(r#"curl -s {base} -H 'content-type: application/json' -d '{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"top_pools","arguments":{{"chain":"base","limit":5}}}}}}'"#)),
        copy("rest", "Your own code", "Plain JSON over GET or POST", format!("curl -s '{base}/api/v1/pools?chain=base&sortBy=apr&limit=5'")),
    ].concat();
    let link = |href: &str, name: &str, what: &str| format!(r#"<a href="{href}"><span><b>{name}</b><small>{what}</small></span></a>"#);
    let more = [
        link("/developers/examples", "Examples", "Code to copy"),
        link("/docs#webhooks", "Webhooks", "New prices and rates sent to your server"),
        link("/developers/reference", "Full reference", "Every call, with a form to run it"),
        link("/openapi.json", "OpenAPI file", "For code generators"),
        link("/llms.txt", "llms.txt", "For AI agents"),
    ].concat();
    let one = |(when, what): &(&str, &str)| format!("<div><span><b>{when}</b><small>{what}</small></span></div>");
    let listed: String = LISTED.iter().map(|(n, u)| format!(r#"<a href="{u}">{n}</a>"#)).collect::<Vec<_>>().join(", ");
    let body = format!(
        r##"<h1 class="sr">API and MCP server</h1>
<section class="ld" id="connect"><div><div class="k">One address for your AI</div><div class="n ad mono" id="mcp">{}</div></div><div class="do"><button type="button" class="btn go" data-copy="mcp">Copy address</button><a class="btn" href="/account">Get a free key</a></div></section>
<div class="ql ap">{apps}</div>
<h2 class="qh">For your code</h2><div class="ql">{more}</div>
<h2 class="qh" id="changes">Changes</h2><p class="qp">We tell you here 60 days before we remove a call, raise a price or lower a free limit. Nothing is planned. <a href="/terms">Terms</a></p>
<details class="more"><summary>Show past changes</summary><div class="ql">{}</div></details>
<p class="qp">Also listed on {listed}.</p>"##,
        esc(&base),
        CHANGES.iter().map(one).collect::<String>(),
    );
    ok(pg.render(&body), "public, max-age=300")
}

/// One kind of data: its address on the page, its name, what is in it, its group of calls in Docs, and a call that shows it.
struct Dataset(&'static str, &'static str, &'static str, &'static str, &'static str, &'static str);

const DATASETS: &[Dataset] = &[
    Dataset("pools", "Liquidity pools", "Fees, volume, measured APR, a risk grade with reasons, range tests", "pool", "top_pools", r#"{"chain":"base","sortBy":"fees","maxRisk":"B","limit":5}"#),
    Dataset("wallets", "Wallets", "Tokens, pool positions, loans, staking, rewards to collect, net worth", "wallet", "wallet_tokens", r#"{"wallet":"0x4225fc4876c4fcda39c12e237df5437b81dd1869","chain":"base","minUsd":10}"#),
    Dataset("yields", "Rates", "Lending, vaults, staking, savings and fixed rates, with 30 days of history", "yield", "compare_yield", r#"{"token":"USDC","chain":"base","limit":5}"#),
    Dataset("borrowing", "Loans", "Where to borrow, how much and at what rate, and when a loan is at risk", "lend", "borrow_options", r#"{"collateral":"cbBTC","chain":"base","limit":5}"#),
    Dataset("tokens", "Tokens", "Prices, safety checks, holders, and tokenized stocks, funds and gold", "token", "rwa_tokens", r#"{"type":"treasury","limit":5}"#),
    Dataset("protocols", "Protocols", "Official contracts on each chain, what to call, known risks, any ABI", "contract", "get_protocol", r#"{"protocol":"aave-v3","chain":"base"}"#),
    Dataset("transactions", "Transactions", "Swaps, bridges, deposits and loans, tested first and ready to sign", "build", "tx_status", r#"{"chain":"ethereum","hash":"0x5c504ed432cb51138bcf09aa5e8a410dd4a1e204ef84bfed1be16dfba1b22060"}"#),
];

/// `GET /data`: what data there is, with how much of it right now.
pub async fn data(State(app): State<App>) -> Response {
    let mut pg = Page::new("DeFi data: pools, wallets, rates, tokens", "data", None);
    pg.desc = Some("Live DeFi data over REST and MCP: liquidity pools with risk grades, wallets, lending rates, loans, tokenized stocks, protocols and transactions.");
    pg.tools.push("GET /api/v1");
    let (pools, _, protocols, rwa, markets, _) = coverage(&app).await;
    // A count that is not there yet (right after a start) is left out, never shown as zero.
    let live = |id: &str| match id {
        "pools" => Some((pools, "pools now")),
        "yields" => Some((markets, "markets now")),
        "tokens" => Some((rwa, "real world tokens")),
        "protocols" => Some((protocols, "protocols")),
        _ => None,
    }.filter(|x| x.0 > 0);
    let rows: String = DATASETS.iter().map(|d| format!(
        r#"<div id="{}"><span><b><a href="/docs#tool-{}">{}</a></b><small>{}</small></span>{}<span class="r"><a class="btn" href="/try?tool={}&amp;args={}" aria-label="Try {}">Try it</a></span></div>"#,
        d.0, d.3, d.1, d.2,
        live(d.0).map(|(n, what)| format!(r#"<span class="r"><b class="v">{}</b><small>{what}</small></span>"#, thousands(n as u64))).unwrap_or_default(),
        d.4, esc(&urlenc(d.5)), d.1,
    )).collect();
    ok(pg.render(&format!(r#"<h1 class="sr">DeFi data</h1><div class="ql da">{rows}</div>"#)), "public, max-age=300")
}

/// Dollars of one call: 0.002 -> "$0.002", 0.05 -> "$0.05".
pub(super) fn call_price(micro: u64) -> String {
    if micro == 0 { return "Free".into() }
    let t = format!("{:.4}", micro as f64 / 1e6);
    let t = t.trim_end_matches('0');
    format!("${}{}", t, if t.rsplit('.').next().map_or(0, str::len) < 2 { "0" } else { "" })
}

/// "build_add_liquidity" to "Add liquidity": what a call does, for people.
fn plain_name(t: &str) -> String {
    let words: Vec<String> = t.strip_prefix("build_").filter(|x| *x != "tx").unwrap_or(if t == "build_tx" { "any_transaction" } else { t }).split('_').map(|w| match w {
        "btb" | "lp" | "abi" | "eth" | "sol" | "rwa" | "apr" | "nft" | "usd" => w.to_uppercase(),
        "tx" => "transaction".into(),
        "sim" => "test".into(),
        "aero" | "pendle" | "merkl" | "morpho" | "aave" | "solana" | "hyperliquid" => { let mut c = w.chars(); c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default() }
        _ => w.to_string(),
    }).collect();
    let line = words.join(" ");
    let mut c = line.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// Every call grouped by what it costs, from the prices the server charges, so the page is never out of step with them.
fn bands() -> std::collections::BTreeMap<u64, Vec<String>> {
    let mut out: std::collections::BTreeMap<u64, Vec<String>> = Default::default();
    for d in tools::legacy_definitions() {
        let name = s(&d, "name");
        out.entry((crate::x402::price(name) * 1e6).round() as u64).or_default().push(name.to_string());
    }
    out.values_mut().for_each(|l| l.sort());
    out
}

/// `GET /pricing`: three plans, what one call costs, and how to pay without an account.
pub async fn pricing(h: HeaderMap) -> Response {
    let mut pg = Page::new("DeFi API Pricing: Free, Then Pay per Call", "pricing", None);
    pg.desc = Some("The BTB API is free up to a limit per minute. After that a call costs from $0.002 to $0.05, paid in USDC. No monthly fee.");
    let base = crate::base_url(&h);
    let limits = crate::rest_catalog(&base)["limits"].clone();
    let bands = bands();
    let paid: Vec<u64> = bands.keys().copied().filter(|p| *p > 0).collect();
    let (low, high) = (paid.first().copied().unwrap_or(0), paid.last().copied().unwrap_or(0));
    let plan = |name: &str, price: &str, unit: &str, list: &[String], act: String| format!(
        r#"<div class="pr-card"><h2>{name}</h2><div class="pr-price"><b>{price}</b><span>{unit}</span></div><ul class="pr-list">{}</ul><div class="pr-act">{act}</div></div>"#,
        list.iter().map(|l| format!("<li>{l}</li>")).collect::<String>()
    );
    let what = |p: u64| match p {
        0 => "Building a transaction",
        2_000 => "One price",
        10_000 => "Pools, tokens and market data",
        20_000 => "One pool in depth, real assets, loans",
        30_000 => "Range tests, safety checks, wallet positions",
        50_000 => "A whole wallet, where to borrow",
        _ => "Other calls",
    };
    // One row for each price; it opens to the calls that cost it, in plain words.
    let rows: String = bands.iter().map(|(p, l)| {
        let calls: String = l.iter().map(|t| format!(r#"<a href="/docs#tool-{t}"><span><b>{}</b><small>{}</small></span></a>"#, esc(&plain_name(t)), esc(crate::registry_tools::find_by_legacy(t).map_or("", |a| a.summary)))).collect();
        format!(r#"<details><summary><span>{}<small>{}</small></span><b>{}</b></summary><div class="ql">{calls}</div></details>"#, what(*p), ui::count(l.len(), "call"), call_price(*p))
    }).collect();
    let body = format!(
        r#"<h1 class="sr">API pricing</h1><section class="pr-grid">{}{}{}</section>
<h2 class="qh" id="rates">One call, above the free limit</h2><div class="folds">{rows}</div><p class="qp">The same list as JSON: <a href="/api/v1/pricing">/api/v1/pricing</a></p>
<h2 class="qh" id="webhooks">Webhooks</h2><p class="qp">New prices and rates are sent to your server when they change. {} messages a day are free with a key. After that one message costs {} from your balance. A message that does not arrive costs nothing. <a href="/developers/examples#webhooks">How to start</a></p>
<h2 class="qh" id="start">Pay without an account</h2><p class="qp">Send the call. Above the free limit the answer is code 402 with the price. Sign that amount in USDC on Base, Polygon, Arbitrum or Solana, and send the call again. You need no gas. This is the x402 standard.</p>{}"#,
        plan("Free", "$0", "", &[format!("{} calls a minute, no signup", limits["anonymousPerMinute"]), format!("{} a minute with a free key", limits["withFreeKeyPerMinute"]), "Every call, every chain".into()], r#"<a class="btn go" href="/account">Get a free key</a>"#.into()),
        plan("Pay as you go", &call_price(low), &format!("to {} a call", call_price(high)), &["No limit per minute".into(), "Pay in USDC, no monthly fee".into(), "A failed call costs nothing".into()], r#"<a class="btn" href="/account">Top up</a>"#.into()),
        plan("Enterprise", "Custom", "", &["Wallets refreshed every 5 minutes".into(), "Messages to your server when a balance, loan or range changes".into(), "Your own server and limits".into()], contact_link("Contact us").replace("btn go", "btn")),
        crate::web::thousands(crate::webhooks::FREE_A_DAY as u64), call_price(crate::webhooks::PRICE as u64),
        code("c-p2", &format!("curl -s '{base}/api/v1/pricing'\n\ncurl -s '{base}/api/v1/pools?chain=base' \\\n  -H 'PAYMENT-SIGNATURE: <your signed payment>'")),
    );
    ok(pg.render(&body), "public, max-age=300")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_come_from_the_server() {
        assert_eq!([0, 2_000, 10_000, 50_000, 100_000].map(call_price), ["Free", "$0.002", "$0.01", "$0.05", "$0.10"]);
        assert_eq!(["build_add_liquidity", "build_tx", "lp_range_sim", "build_btb"].map(plain_name), ["Add liquidity", "Any transaction", "LP range test", "BTB"]);
        let b = bands();
        assert!(b[&0].iter().any(|t| t == "build_swap") && b[&2_000].contains(&"price".to_string()) && b[&50_000].contains(&"wallet_overview".to_string()));
    }

    /// Every example runs a call that exists, and every group it links to is in Docs.
    #[test]
    fn datasets_lead_to_real_calls() {
        for d in DATASETS {
            assert!(crate::registry_tools::find_by_legacy(d.4).is_some_and(|a| a.read_only), "{}", d.4);
            assert!(crate::registry_tools::is_group(d.3), "{}", d.3);
            assert!(serde_json::from_str::<Value>(d.5).is_ok());
        }
    }
}
