//! SEO comparison & developer use-case pages targeting high-intent DeFi API and MCP queries:
//!   GET /alternatives                    BTB Finance vs DeBank, Moralis, Zerion, Alchemy & GoldRush
//!   GET /use-cases/wallet-portfolio-api  Free Multi-Chain Wallet Portfolio & LP Positions API
//!   GET /use-cases/liquidity-pool-api    Free DeFi Liquidity Pools, APR & Range Simulation API
//!   GET /use-cases/token-logo-api        Free Token Catalog, Popular Tokens & Compressed Logo API
//!   GET /use-cases/defi-mcp-server       DeFi MCP Server (66 Tools) for Claude, Cursor & AI Agents

use super::*;

const STYLE: &str = r#"<style>
.seo{max-width:960px;margin:0 auto;padding:16px 0 56px}
.seo h1{font-size:28px;font-weight:700;letter-spacing:-.02em;margin:0 0 10px;line-height:1.2}
.seo .lede{color:var(--soft);font-size:15.5px;line-height:1.6;margin:0 0 22px;max-width:740px}
.seo .acts{display:flex;gap:10px;flex-wrap:wrap;margin-bottom:28px}
.seo h2{font-size:18px;font-weight:700;margin:30px 0 10px;letter-spacing:-.01em}
.seo p{color:var(--soft);font-size:14.5px;line-height:1.6;margin:0 0 14px}
.seo .tbl{overflow:auto;background:var(--card);border:1px solid var(--line);border-radius:14px;margin:14px 0 24px}
.seo table{width:100%;border-collapse:collapse;font-size:13.5px}
.seo th,.seo td{padding:11px 14px;text-align:left;border-bottom:1px solid var(--line);vertical-align:top}
.seo th{font-size:12px;text-transform:uppercase;letter-spacing:.05em;color:var(--mute);background:var(--card2)}
.seo tr:last-child td{border-bottom:0}
.seo td.hi,.seo th.hi{background:rgba(124,155,255,.07);font-weight:600;color:var(--text)}
.seo pre{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:14px 16px;font-family:"JetBrains Mono",ui-monospace,monospace;font-size:12.5px;color:var(--text);overflow:auto;margin:10px 0 20px;line-height:1.55}
.seo .grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(220px,1fr));gap:12px;margin:14px 0 24px}
.seo .card{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:14px 16px}
.seo .card b{display:block;font-size:15px;margin-bottom:4px;color:var(--text)}
.seo .card span{font-size:13.5px;color:var(--soft);line-height:1.45}
.seo .links{display:flex;flex-wrap:wrap;gap:8px;margin-top:20px}
@media (max-width:640px){.seo h1{font-size:23px}}
</style>"#;

pub struct LpComp {
    pub slug: &'static str,
    pub name: &'static str,
    pub url: &'static str,
    pub what: &'static str,
    pub headline: &'static str,
    pub paid_summary: &'static str,
    pub checked_on: &'static str,
    pub rows: &'static [(&'static str, &'static str, &'static str)],
    pub auto_cut: Option<(&'static str, &'static str)>,
}

pub const LP_COMPETITORS: &[LpComp] = &[
    LpComp {
        slug: "metrix-finance", name: "Metrix Finance", url: "https://metrix.finance",
        what: "LP simulator and position tracker for Uniswap V3 and V4 and other concentrated liquidity DEXes.",
        headline: "Why pay Metrix Finance $500 a year for LP tools? BTB is free and pays you.",
        paid_summary: "Pro at $50/month ($500/year), Elite at $800/year",
        checked_on: "2026-09-13",
        rows: &[
            ("Price", "Pro: $50/mo ($500/yr) · Elite: $800/yr", "$0, forever"),
            ("LP simulator", "Full depth gated on Pro ($500/yr)", "Free, unlimited (±2% to full range + IL)"),
            ("Pool discovery", "Pro plan", "Free (wash volume filtered)"),
            ("Manage positions", "Tracking only — transact elsewhere", "Add, zap, rebalance, stake & remove in one place"),
            ("Wallets", "1 on Free; more on Elite ($800/yr)", "Unlimited"),
            ("Revenue share", "None", "Every Friday in BTB"),
        ],
        auto_cut: None,
    },
    LpComp {
        slug: "drippy-finance", name: "Drippy Finance", url: "https://drippy.finance",
        what: "A membership bundling an LP terminal with a course, community and coaching.",
        headline: "Why pay Drippy Finance $799 a year for an LP terminal? BTB is free.",
        paid_summary: "Monthly at $79/month (listed $99), Annual at $799/year",
        checked_on: "2026-09-13",
        rows: &[
            ("LP terminal", "Paid membership ($799/yr)", "Free, unlimited"),
            ("Pool discovery", "Membership", "Free"),
            ("Manage positions", "Analytics only — transact elsewhere", "Add, zap, rebalance, stake & remove in one place"),
            ("Education", "Course and coaching bundled in", "Docs, live simulator, and AI /ask, free"),
            ("Revenue share", "None", "Every Friday in BTB"),
        ],
        auto_cut: None,
    },
    LpComp {
        slug: "revert-finance", name: "Revert Finance", url: "https://revert.finance",
        what: "LP analytics with paid automation (auto-range, auto-exit, auto-compound) that takes a cut of your position.",
        headline: "Free Revert Finance alternative: LP analytics & management without the fee cut.",
        paid_summary: "0.15% of position value or 2% of uncollected fees per automation execution",
        checked_on: "2026-09-13",
        rows: &[
            ("LP analytics", "Free", "Free"),
            ("Rebalance", "0.15% of position or 2% of fees, every time", "Flat $0.10 on Base / $0.50 on Robinhood, or $0 manual"),
            ("Simulator & discovery", "Backtests", "Range simulator + cross-DEX pool discovery"),
            ("Manage positions", "Yes", "Yes, plus gauge & MasterChef staking"),
            ("Revenue share", "None", "Every Friday in BTB"),
        ],
        auto_cut: Some(("0.15% of your position or 2% of fees per run", "On a $10,000 position earning $3,000/yr, Revert's percentage cuts grow with your position size, whereas BTB charges a flat $0.10 per rebalance on Base ($0.50 on Robinhood Chain).")),
    },
    LpComp {
        slug: "vfat", name: "vfat", url: "https://vfat.io",
        what: "A multi-chain yield app whose Sickle smart wallet automates concentrated liquidity: rebalance, harvest, compound and exit.",
        headline: "vfat alternative: LP auto-rebalance for a flat fee, never a % of your position.",
        paid_summary: "0.01%–0.05% of position per rebalance, 1.8% of rewards on auto-compound, 0.09% on zap",
        checked_on: "2026-09-25",
        rows: &[
            ("Auto-rebalance", "0.01%–0.05% of the whole position every time", "$0.10 on Base, $0.50 on Robinhood Chain, flat"),
            ("Auto-compound", "1.8% of rewards (0.9% manual)", "Same flat fee — 0% cut of rewards"),
            ("Swaps on rebalance", "Swaps half the position (pays pool fee + slippage)", "No swap: re-placed one-sided next to price"),
            ("Custody", "Sickle smart wallet", "Your own auto wallet — only you can withdraw"),
            ("Stays staked", "Yes", "Yes (Aerodrome, UP, Giga)"),
            ("Revenue share", "None", "Every Friday in BTB"),
        ],
        auto_cut: Some(("0.01%–0.05% of your position per rebalance + 1.8% of rewards", "On a $10,000 position earning $3,000/yr rebalanced 100 times: ~$404/yr on vfat (position cut + 1.8% rewards + swap fees) vs ~$10/yr flat on Base with BTB.")),
    },
    LpComp {
        slug: "krystal", name: "Krystal", url: "https://krystal.app",
        what: "An LP management app with automation tools and managed vaults across EVM chains and Solana.",
        headline: "Krystal alternative: LP auto-rebalance without 2% fee cuts or 10% vault fees.",
        paid_summary: "0.01%–0.05% per auto-rebalance, 2% of LP fees on auto-compound, 10% of rewards in vaults",
        checked_on: "2026-09-25",
        rows: &[
            ("Auto-rebalance", "0.01%–0.05% of position per rebalance", "$0.10 on Base, $0.50 on Robinhood Chain, flat"),
            ("Auto-compound", "2% of LP fees", "Same flat fee — 0% cut of fees"),
            ("Managed vaults", "10% of rewards", "No vault: your own wallet, 0% cut"),
            ("Robinhood Chain", "Not listed", "UP, Giga, Alandale & Uniswap V3 supported"),
            ("LP simulator & API", "Analytics", "Free simulator + 66-tool REST & MCP API"),
            ("Revenue share", "None", "Every Friday in BTB"),
        ],
        auto_cut: Some(("0.01%–0.05% per rebalance + 2% of LP fees (10% in vaults)", "On a $10,000 position earning $3,000/yr rebalanced 100 times: ~$410/yr on Krystal vs ~$10/yr flat on Base with BTB.")),
    },
    LpComp {
        slug: "snuggle", name: "Snuggle", url: "https://www.snuggle.fi",
        what: "An automated concentrated liquidity vault on Base and Arbitrum that rebalances without swapping.",
        headline: "Snuggle alternative: swapless LP auto-rebalance without the 15% performance fee.",
        paid_summary: "15% of all LP fees and staking rewards",
        checked_on: "2026-09-25",
        rows: &[
            ("What you pay", "15% of all fees and rewards earned", "Flat $0.10/rebalance on Base ($0.50 Robinhood), 0% of earnings"),
            ("Swaps on rebalance", "Swapless", "Swapless: re-placed one-sided next to price"),
            ("Custody", "Snuggle vault contract", "Your own auto wallet — only you can withdraw"),
            ("Custom range & interval", "Vault strategy + delay", "Your own range, checks every 5 min to daily"),
            ("LP simulator & discovery", "No", "Free simulator + wash-filtered discovery"),
            ("Revenue share", "None", "Every Friday in BTB"),
        ],
        auto_cut: Some(("15% of your LP earnings", "On a $10,000 position earning $3,000/yr: $450/yr goes to Snuggle's 15% performance fee vs ~$10/yr flat on Base with BTB.")),
    },
    LpComp {
        slug: "maxfi", name: "MaxFi", url: "https://www.maxfi.tech",
        what: "An automated LP vault built on Snuggle, running on Robinhood Chain, Base and Arbitrum.",
        headline: "MaxFi alternative: keep 100% of your Robinhood & Base LP earnings instead of paying 15%.",
        paid_summary: "15% performance fee on LP fees and rewards",
        checked_on: "2026-09-25",
        rows: &[
            ("What you pay", "15% of all LP fees and rewards", "Flat $0.50/rebalance on Robinhood ($0.10 Base), 0% of earnings"),
            ("Swaps on rebalance", "Swapless", "Swapless: re-placed one-sided next to price"),
            ("Custody", "MaxFi vault contract", "Your own auto wallet — only you can withdraw"),
            ("Robinhood Chain", "Uniswap stock pools vs USDG", "UP, Giga, Alandale & Uniswap V3, staked where rewarded"),
            ("LP simulator & discovery", "No", "Free simulator + wash-filtered discovery"),
            ("Revenue share", "None", "Every Friday in BTB"),
        ],
        auto_cut: Some(("15% of your LP earnings", "On a $10,000 position earning $3,000/yr: $450/yr goes to MaxFi's 15% fee vs flat per-rebalance pricing on BTB.")),
    },
    LpComp {
        slug: "hawkfi", name: "HawkFi", url: "https://hawkfi.gitbook.io/whitepaper",
        what: "LP automation built for Solana (Meteora), formerly Hawksight, now also on Robinhood Chain.",
        headline: "HawkFi alternative: LP automation without 4%–8% yield cuts.",
        paid_summary: "4% of fees on Robinhood Chain, 8% of yield on Solana",
        checked_on: "2026-09-25",
        rows: &[
            ("What you pay", "4% of fees on Robinhood, 8% of yield on Solana", "Flat per-rebalance fee, 0% share of earnings"),
            ("Swaps on rebalance", "Not stated", "Swapless: re-placed one-sided next to price"),
            ("Custody", "HawkFi program wallet", "Your own auto wallet — only you can withdraw"),
            ("EVM chains", "Robinhood Chain", "Base & Robinhood Chain (auto) + Ethereum, BNB, Arbitrum"),
            ("LP simulator & API", "Analytics", "Free simulator + 66-tool REST & MCP API"),
            ("Revenue share", "None", "Every Friday in BTB"),
        ],
        auto_cut: Some(("4% of fees on Robinhood Chain (8% of yield on Solana)", "On a $10,000 position earning $3,000/yr: $120/yr on Robinhood ($240/yr on Solana) with HawkFi vs flat per-rebalance pricing on BTB.")),
    },
    LpComp {
        slug: "olas", name: "Olas (olas-ocb-agent)", url: "https://olas.network/blog/ocb",
        what: "A desktop onchain AI agent inside Pearl Connect supporting Gnosis, Polygon and Robinhood Chain, billed per call through Olas Marketplace.",
        headline: "Olas (olas-ocb-agent) alternative: 50+ chains, 68 DeFi tools, zero desktop install, and free MCP + REST + x402.",
        paid_summary: "~$0.05/task via Olas Marketplace + Pearl desktop app required",
        checked_on: "2026-12-12",
        rows: &[
            ("Supported chains", "3 chains (Gnosis, Polygon, Robinhood Chain)", "50+ EVM chains + Solana (incl. Ethereum, Base, Arbitrum, Polygon, Gnosis, Robinhood Chain) + 59-chain bridge"),
            ("DeFi tool coverage", "Basic pay, swap, lend, Omen", "68 tools: wash-filtered pools (A–E risk), LP range sim, Aave/Morpho/Pendle yields, RWAs, Safe audit, approval scanner, swaps & zaps"),
            ("Install & custody", "Requires Pearl desktop app + separate agent wallet", "Zero install: works in Claude, ChatGPT, Cursor, VS Code, or web /ask with your own wallet via dry-run sign links"),
            ("Safety checks", "Prompt-injection & balance prompts", "Dry-run simulation, token safety scan, wash-trading filter, Safe module backdoor audit & ERC-20 approval revoker"),
            ("Pricing", "~$0.05 per completed task via Olas Marketplace", "Free (120 req/min API key) + optional x402 USDC overflow"),
            ("Developer API & MCP", "Agent-only (no public REST/MCP API)", "Every tool is live on MCP, REST (/api/v1/*), OpenAPI, A2A Agent Card & x402 simultaneously"),
        ],
        auto_cut: None,
    },
];

pub fn render_lp_competitor(slug: &str) -> Option<Response> {
    let c = LP_COMPETITORS.iter().find(|x| x.slug == slug)?;
    let title = format!("Free {} Alternative — BTB Finance", c.name);
    let desc = format!("Compare BTB Finance vs {} ({}). Free LP simulator, wash-filtered pool discovery, flat-fee auto-rebalance, 66-tool REST & MCP API, and Friday revenue share.", c.name, c.paid_summary);
    let canon = format!("/vs/{}", c.slug);
    let mut pg = Page::new(&title, "pools", None);
    pg.desc = Some(&desc);
    pg.canonical = Some(&canon);
    let mut trs = String::new();
    for (feat, them, us) in c.rows {
        trs.push_str(&format!("<tr><td><b>{}</b></td><td>{}</td><td class=\"hi\">{}</td></tr>", esc(feat), esc(them), esc(us)));
    }
    let math_block = match c.auto_cut {
        Some((cut, detail)) => format!("<h2>What {}'s fee cut costs you</h2><p>{} takes <b>{}</b>. {}</p>", esc(c.name), esc(c.name), esc(cut), esc(detail)),
        None => format!("<h2>What {} costs</h2><p>{} lists <b>{}</b> (checked {}). On BTB Finance, simulating, discovering pools, and managing positions cost $0 forever — and trading fees are shared back to users every Friday.</p>", esc(c.name), esc(c.name), esc(c.paid_summary), esc(c.checked_on)),
    };
    let faq = json!({
        "@context": "https://schema.org",
        "@type": "FAQPage",
        "mainEntity": [
            { "@type": "Question", "name": format!("Is BTB Finance a cheaper alternative to {}?", c.name),
              "acceptedAnswer": { "@type": "Answer", "text": format!("Yes. {} charges {}. BTB Finance offers free LP simulation, pool discovery, in-app position management, and flat-fee auto-rebalance ($0.10 on Base, $0.50 on Robinhood Chain) with 0% share of your LP earnings, plus Friday revenue share.", c.name, c.paid_summary) } },
            { "@type": "Question", "name": format!("How much does {} cost?", c.name),
              "acceptedAnswer": { "@type": "Answer", "text": format!("{} lists {} (checked {}).", c.name, c.paid_summary, c.checked_on) } },
            { "@type": "Question", "name": "Does BTB Finance also offer an API and MCP server?",
              "acceptedAnswer": { "@type": "Answer", "text": "Yes. All 66 BTB Finance tools (pools, range simulation, wallet portfolios, swaps, 59-chain bridging, alerts) are available over REST (/api/v1/*) and MCP (https://mcp.btb.finance/) with a permanent free tier." } }
        ]
    });
    let body = format!(
        r#"{STYLE}<script type="application/ld+json">{faq}</script><div class="seo">
<h1>{}</h1>
<p class="lede">{} BTB Finance gives you free LP simulation, wash-filtered pool discovery, direct position management, and a 66-tool REST + MCP API — with $0 subscriptions and Friday revenue sharing.</p>
<div class="acts"><a class="btn go" href="/pools">Browse Pools &amp; Simulate Free</a><a class="btn" href="/smart-lps">See Smart LPs</a><a class="btn" href="/developers">API &amp; MCP Docs</a></div>

<h2>{} vs BTB Finance</h2>
<div class="tbl"><table>
<thead><tr><th>Feature</th><th>{}</th><th class="hi">BTB Finance</th></tr></thead>
<tbody>{trs}</tbody>
</table></div>

{math_block}

<p class="muted" style="font-size:12.5px">Pricing checked at {} on {}. {} is a trademark of its owner and is not affiliated with BTB Finance.</p>
{}
</div>"#,
        esc(c.headline), esc(c.what), esc(c.name), esc(c.name), esc(c.url), esc(c.checked_on), esc(c.name), seo_links()
    );
    Some(ok(pg.render(&body), "public, max-age=3600"))
}

pub async fn vs_slug_page(Path(slug): Path<String>) -> Response {
    let clean = slug.strip_suffix("-alternative").unwrap_or(&slug);
    match render_lp_competitor(clean) {
        Some(r) => r,
        None => redirect("/vs"),
    }
}

fn seo_links() -> &'static str {
    r#"<h2>Compare BTB Finance &amp; API Guides</h2>
<div class="links">
<a class="btn" href="/vs">Compare All Tools</a>
<a class="btn" href="/vs/metrix-finance">Metrix Finance</a>
<a class="btn" href="/vs/drippy-finance">Drippy Finance</a>
<a class="btn" href="/vs/revert-finance">Revert Finance</a>
<a class="btn" href="/vs/vfat">vfat</a>
<a class="btn" href="/vs/krystal">Krystal</a>
<a class="btn" href="/vs/snuggle">Snuggle</a>
<a class="btn" href="/vs/maxfi">MaxFi</a>
<a class="btn" href="/vs/hawkfi">HawkFi</a>
<a class="btn" href="/vs/olas">Olas Agent</a>
<a class="btn" href="/vs/coingecko">CoinGecko API</a>
<a class="btn" href="/vs/yield-migration">Yield Migration &amp; veAERO</a>
<a class="btn" href="/alternatives">DeBank / Moralis / Zerion API</a>
<a class="btn go" href="/developers">OpenAPI Docs</a>
</div>"#
}

/// `GET /vs`: Hub comparing BTB Finance against paid LP tools, yield optimizers, veAERO tools, and DeFi APIs.
pub async fn vs_hub_page() -> Response {
    let mut pg = Page::new("Compare BTB Finance vs Paid DeFi Tools & APIs", "developers", None);
    pg.desc = Some("See how BTB Finance replaces Metrix Finance ($500/yr), Drippy ($799/yr), Revert, vfat, Krystal, Snuggle (15%), MaxFi, HawkFi, DeBank Cloud API, Moralis ($149/mo), and Zerion ($149/mo) for free.");
    pg.canonical = Some("/vs");
    let mut cards = String::new();
    for c in LP_COMPETITORS {
        cards.push_str(&format!(
            r#"<div class="card"><b><a href="/vs/{}">BTB vs {} &rarr;</a></b><span>{}</span></div>"#,
            esc(c.slug), esc(c.name), esc(c.paid_summary)
        ));
    }
    let body = format!(
        r#"{STYLE}<div class="seo">
<h1>Compare BTB Finance vs Paid DeFi Tools &amp; APIs</h1>
<p class="lede">BTB Finance replaces paid LP simulators, percentage-cut auto-rebalancers, yield migration tools, veAERO optimizers, and $149+/mo DeFi APIs — with $0 subscriptions and Friday revenue sharing.</p>
<h2>LP Simulators &amp; Auto-Rebalancers</h2>
<div class="grid">{cards}</div>
<h2>DeFi APIs, Yield Migration &amp; MCP</h2>
<div class="grid">
<div class="card"><b><a href="/alternatives">BTB vs DeBank, Moralis, Zerion &amp; Alchemy &rarr;</a></b><span>Permanent free 120 req/min REST + MCP API vs $149+/mo plans.</span></div>
<div class="card"><b><a href="/vs/coingecko">BTB vs CoinGecko API ($103–$799/mo) &rarr;</a></b><span>No 10k/mo credit cap: free onchain pools, tokens, 2 KB logos, RWAs, wallets, webhooks &amp; 66 MCP tools.</span></div>
<div class="card"><b><a href="/vs/yield-migration">BTB vs Summer.fi &amp; veAERO Optimizers &rarr;</a></b><span>Compare Aave V3 vs Morpho vs Compound vs Pendle live and optimize veAERO votes for free.</span></div>
<div class="card"><b><a href="/use-cases/defi-mcp-server">DeFi MCP Server (66 Tools) &rarr;</a></b><span>Stateless MCP 2026-07-28 server with structuredContent, prompts, resources, and QR sign links.</span></div>
</div>
{}
</div>"#,
        seo_links()
    );
    ok(pg.render(&body), "public, max-age=3600")
}

/// `GET /vs/coingecko` & `/coingecko-alternative`: BTB Finance vs CoinGecko API ($0 Demo 10k cap, $29–$799/mo paid).
pub async fn vs_coingecko_page() -> Response {
    let mut pg = Page::new("Free CoinGecko API Alternative (No 10k/mo Limit) — BTB Finance", "developers", None);
    pg.desc = Some("Free onchain alternative to CoinGecko API ($29–$799/mo): no 10k/month call cap, 120 req/min free API key, onchain pools, tokens, 1–5 KB logos, RWAs, wallet P&L, webhooks, swaps, 59-chain bridge & 66 MCP tools.");
    pg.canonical = Some("/vs/coingecko");
    let body = format!(
        r#"{STYLE}<script type="application/ld+json">{{"@context":"https://schema.org","@type":"FAQPage","mainEntity":[{{"@type":"Question","name":"Is BTB Finance a free alternative to the CoinGecko API?","acceptedAnswer":{{"@type":"Answer","text":"Yes for onchain DeFi data. CoinGecko's free Demo plan caps usage at 10,000 calls/month and requires attribution, with paid plans from $29 to $799/month. BTB Finance offers 120 requests/minute with a free API key (no monthly call cap, no credit card) covering onchain pools, tokens, 1–5 KB compressed logos, RWAs, wallet portfolios & P&L, webhook alerts, swaps, 59-chain bridging, and 66 MCP tools."}}}},{{"@type":"Question","name":"What does CoinGecko offer that BTB Finance does not?","acceptedAnswer":{{"@type":"Answer","text":"CoinGecko provides multi-year historical OHLCV candles back to 2013, CEX exchange and derivatives orderbook data, public company treasuries, and WebSocket streams. BTB Finance focuses on live onchain DeFi data, wash-filtered LP pools, wallet portfolios & P&L, swaps, bridging, and AI MCP tools."}}}}]}}</script><div class="seo">
<h1>Free CoinGecko API Alternative for Onchain DeFi (No 10k/mo Cap)</h1>
<p class="lede">CoinGecko's free Demo plan stops at 10,000 calls/month with required attribution, and webhook alerts start at $103.20/month. BTB Finance gives developers 120 requests/minute with a free API key (no monthly credit cap, no credit card) covering onchain pools, tokens, compressed 2 KB logos, RWAs, wallet P&amp;L, webhooks, swaps, 59-chain bridging, and 66 MCP tools.</p>
<div class="acts"><a class="btn go" href="/developers">Open Swagger API Docs</a><a class="btn" href="/account">Get Free 120 req/min Key</a><a class="btn" href="/alternatives">Compare All DeFi APIs</a></div>

<h2>CoinGecko API vs BTB Finance</h2>
<div class="tbl"><table>
<thead><tr><th>Feature</th><th>CoinGecko API</th><th class="hi">BTB Finance</th></tr></thead>
<tbody>
<tr><td><b>Free monthly call limit</b></td><td>10,000 calls / month (Demo, attribution required)</td><td class="hi">No monthly cap (120 req/min free key, 20 req/min anon)</td></tr>
<tr><td><b>Paid tiers</b></td><td>Basic $29/mo · Analyst $103/mo · Lite $399/mo · Pro $799/mo</td><td class="hi">$0 subscription (pay-as-you-go overflow only)</td></tr>
<tr><td><b>Onchain DEX pools &amp; search</b></td><td>Limited on Demo</td><td class="hi">Free (wash-filtered TVL, fee APR, ±5% range sim)</td></tr>
<tr><td><b>Onchain tokens, prices &amp; safety</b></td><td>Demo limits</td><td class="hi">Free (liquidity-ranked + honeypot/tax safety + 1–5 KB WebP/JPEG logos)</td></tr>
<tr><td><b>RWA tokens &amp; issuers</b></td><td>Paid for full depth</td><td class="hi">Free (<code>/api/v1/rwa</code> + live DEX liquidity)</td></tr>
<tr><td><b>Wallet balances, LP positions &amp; P&amp;L</b></td><td>Paid plans</td><td class="hi">Free (40+ EVM chains + Solana, smart on-chain caching)</td></tr>
<tr><td><b>Webhook alerts</b></td><td>$103/mo (1 webhook) · $399/mo (5 webhooks)</td><td class="hi">Free (<code>POST /api/v1/alerts</code>)</td></tr>
<tr><td><b>Swaps, lending &amp; 59-chain bridge</b></td><td>Not offered</td><td class="hi">Free unsigned tx builders + dry-run simulation</td></tr>
<tr><td><b>AI MCP Server</b></td><td>Not offered</td><td class="hi">Free 66-tool stateless MCP (2026-07-28 spec)</td></tr>
<tr><td><b>Where CoinGecko wins</b></td><td>Multi-year OHLCV (since 2013), CEX/derivatives, NFTs, WebSockets</td><td class="hi">Focused on live onchain DeFi, pools, wallets &amp; execution</td></tr>
</tbody>
</table></div>

<h2>Try it right now (no key required)</h2>
<pre># Liquidity-ranked popular tokens + compressed 2 KB logos
curl -s "https://mcp.btb.finance/api/v1/tokens/popular?chain=base&amp;limit=10" | jq

# Top onchain pools (wash volume filtered)
curl -s "https://mcp.btb.finance/api/v1/pools?chain=base&amp;limit=10" | jq

# Tokenized RWA directory
curl -s "https://mcp.btb.finance/api/v1/rwa?chain=base" | jq</pre>

<p class="muted" style="font-size:12.5px">CoinGecko pricing checked against coingecko.com/en/api/pricing. CoinGecko is a trademark of its owner and is not affiliated with BTB Finance.</p>
{}
</div>"#,
        seo_links()
    );
    ok(pg.render(&body), "public, max-age=3600")
}

/// `GET /vs/yield-migration`: Free alternative to Summer.fi / DeFi Saver / veAERO vote optimizers.
pub async fn vs_yield_migration_page() -> Response {
    let mut pg = Page::new("Free Yield Migration (Aave to Morpho) & veAERO Vote Optimizer", "earn", None);
    pg.desc = Some("Compare live stablecoin yields across Aave V3, Morpho vaults, Compound, Fluid, and Pendle, migrate low-APR deposits to higher yields with 0% BTB fee, and find the highest-APR veAERO gauge votes.");
    pg.canonical = Some("/vs/yield-migration");
    let body = format!(
        r#"{STYLE}<script type="application/ld+json">{{"@context":"https://schema.org","@type":"FAQPage","mainEntity":[{{"@type":"Question","name":"How can I move USDC from low-APY Aave V3 to higher-APY Morpho vaults?","acceptedAnswer":{{"@type":"Answer","text":"BTB Finance compares live Aave V3, Morpho, Compound, Fluid, and Pendle rates on /earn and via the compare_yield API/MCP tool, then builds the unsigned withdraw + deposit transactions with dry-run simulation and 0% BTB fee."}}}},{{"@type":"Question","name":"Where can I find the highest APR Aerodrome veAERO gauge votes for free?","acceptedAnswer":{{"@type":"Answer","text":"BTB Finance's /allocate page and aero_allocate API/MCP tool rank Aerodrome gauges by live bribe + fee voting APR so veAERO holders can maximize weekly rewards without paying for a subscription."}}}}]}}</script><div class="seo">
<h1>Free Stablecoin Yield Migration &amp; veAERO Vote Optimizer</h1>
<p class="lede">Why leave USDC sitting at 3% on Aave V3 when Morpho vaults or Pendle fixed rates are paying 7–10% — or pay Summer.fi / DeFi Saver automation fees? BTB Finance compares every live lending &amp; vault rate, builds the unsigned withdraw + deposit steps with 0% BTB fee, and ranks the highest-APR Aerodrome veAERO votes for free.</p>
<div class="acts"><a class="btn go" href="/earn">Compare Live Yields</a><a class="btn" href="/allocate">veAERO Vote Allocator</a><a class="btn" href="/developers">Yield &amp; Borrow API</a></div>

<div class="grid">
<div class="card"><b>1. Live Stablecoin Yield Radar</b><span>Compares Aave V3, Morpho V1/V2 vaults, Compound V3, Fluid, Spark, Kamino, and Pendle fixed rates in one screen and API call (<code>/api/v1/yield</code>).</span></div>
<div class="card"><b>2. Zero-Fee Yield Migration</b><span>Build <code>build_withdraw</code> (Aave V3) + <code>build_vault_deposit</code> (Morpho) with on-chain dry-run simulation and 0% BTB fee.</span></div>
<div class="card"><b>3. veAERO Bribe &amp; Vote Optimizer</b><span><code>/allocate</code> and <code>/api/v1/aero/allocate</code> compute exact voting APRs across Aerodrome gauges so veAERO lockers capture the highest weekly payouts.</span></div>
<div class="card"><b>4. Automated Rate Alerts</b><span>Set a <code>pool_apr_below</code> alert via <code>POST /api/v1/alerts</code> to get notified the moment a yield drops so you can rotate immediately.</span></div>
</div>

<h2>Example API Calls</h2>
<pre># Compare best live USDC yields across Aave, Morpho, Compound, Fluid &amp; Pendle
curl -s "https://mcp.btb.finance/api/v1/yield?token=USDC" | jq

# Optimal veAERO gauge vote split for maximum weekly APR
curl -s "https://mcp.btb.finance/api/v1/aero/allocate?votingPower=10000" | jq</pre>

{}
</div>"#,
        seo_links()
    );
    ok(pg.render(&body), "public, max-age=3600")
}

/// `GET /alternatives`: Factual comparison vs DeBank Cloud API, Moralis, Zerion API, and Alchemy.
pub async fn alternatives_page() -> Response {
    let mut pg = Page::new("Free DeBank, Moralis & Zerion API Alternative", "developers", None);
    pg.desc = Some("Compare BTB Finance API vs DeBank Cloud API, Moralis, Zerion, and Alchemy. Free 120 req/min API key with wallet portfolios, LP positions, liquidity pools, 2 KB token logos, 59-chain bridge, and 66 MCP tools.");
    pg.canonical = Some("/alternatives");
    let body = format!(
        r#"{STYLE}<script type="application/ld+json">{{"@context":"https://schema.org","@type":"FAQPage","mainEntity":[{{"@type":"Question","name":"What is a free alternative to DeBank Cloud API?","acceptedAnswer":{{"@type":"Answer","text":"BTB Finance API offers multi-chain EVM and Solana wallet portfolios, decoded LP positions, unclaimed fees, and P&L with a permanent free tier of 120 requests/minute (with a free API key, no credit card) or 20 requests/minute anonymously."}}}},{{"@type":"Question","name":"What is a free alternative to Moralis and Zerion API?","acceptedAnswer":{{"@type":"Answer","text":"BTB Finance replaces Moralis and Zerion's $149/month entry tiers with a free 120 req/min API covering wallet balances, LP positions, wash-filtered liquidity pools, compressed 1-5 KB token logos, live swaps, and 59-chain LI.FI bridging."}}}},{{"@type":"Question","name":"Which DeFi API includes both REST endpoints and an MCP server?","acceptedAnswer":{{"@type":"Answer","text":"BTB Finance exposes all 66 DeFi tools simultaneously over REST (/api/v1/*) and stateless Model Context Protocol (MCP 2026-07-28 & 2025-11-25) at https://mcp.btb.finance/ for Claude, Cursor, Gemini, and autonomous agents."}}}}]}}</script><div class="seo">
<h1>Free DeBank, Moralis &amp; Zerion API Alternative</h1>
<p class="lede">Most DeFi data providers charge $149–$499/month or gate production behind Compute Unit trials — and still require you to stitch together separate APIs for pools, logos, swaps, and bridging. BTB Finance gives you all 66 endpoints over REST and MCP with a permanent free tier (120 req/min with a free key, no credit card).</p>
<div class="acts"><a class="btn go" href="/developers">Open Swagger API Docs</a><a class="btn" href="/account">Get Free API Key (120 req/min)</a><a class="btn" href="/try">Live Playground</a></div>

<h2>Feature &amp; Pricing Comparison</h2>
<div class="tbl"><table>
<thead><tr><th>Feature</th><th class="hi">BTB Finance</th><th>DeBank Cloud</th><th>Moralis</th><th>Zerion API</th><th>Alchemy</th></tr></thead>
<tbody>
<tr><td><b>Permanent free tier</b></td><td class="hi">Yes (120 req/min key, 20 req/min anon)</td><td>14-day trial only</td><td>Legacy free tier deprecated</td><td>~2,000 calls / month</td><td>Generous RPC free tier</td></tr>
<tr><td><b>Entry paid plan</b></td><td class="hi">$0 subscription (pay-as-you-go $0.01/call overflow)</td><td>Compute Units (dashboard)</td><td>~$149 / month</td><td>~$149 / month</td><td>~$49 / month</td></tr>
<tr><td><b>Multi-chain wallet portfolio</b></td><td class="hi">Yes (EVM + Solana)</td><td>Yes (EVM)</td><td>Yes</td><td>Yes</td><td>Basic balances only</td></tr>
<tr><td><b>Decoded LP positions &amp; P&amp;L</b></td><td class="hi">Yes (V3/V4, unclaimed fees, range status)</td><td>Yes</td><td>Limited</td><td>Yes</td><td>No</td></tr>
<tr><td><b>Liquidity pools &amp; fee APR</b></td><td class="hi">Yes (wash-filtered, ±5% range sim)</td><td>No</td><td>No</td><td>No</td><td>No</td></tr>
<tr><td><b>Token list &amp; compressed logos</b></td><td class="hi">Yes (liquidity-ranked + 1–5 KB WebP/JPEG proxy)</td><td>Raw URLs</td><td>Raw URLs</td><td>Raw URLs</td><td>No</td></tr>
<tr><td><b>Swaps &amp; 59-chain bridge builders</b></td><td class="hi">Yes (KyberSwap, Jupiter, 59-chain LI.FI)</td><td>No</td><td>No</td><td>No</td><td>No</td></tr>
<tr><td><b>MCP Server (AI agents)</b></td><td class="hi">Yes (66 tools, prompts, resources, 2026-07-28 spec)</td><td>No</td><td>No</td><td>No</td><td>No</td></tr>
</tbody>
</table></div>

<h2>Start in 10 seconds (no signup needed)</h2>
<pre># Multi-chain wallet portfolio + LP positions + P&amp;L
curl -s "https://mcp.btb.finance/api/v1/wallets/0xA6a116A4d936cC8894cD9f346C47b78620034d22/portfolio" | jq

# Top liquidity pools on Base (wash volume filtered)
curl -s "https://mcp.btb.finance/api/v1/pools?chain=base&amp;limit=10" | jq

# Liquidity-ranked popular tokens + compressed 2 KB logos
curl -s "https://mcp.btb.finance/api/v1/tokens/popular?chain=base&amp;limit=10" | jq</pre>

{}
</div>"#,
        seo_links()
    );
    ok(pg.render(&body), "public, max-age=3600")
}

/// `GET /use-cases/wallet-portfolio-api`
pub async fn wallet_portfolio_api_page() -> Response {
    let mut pg = Page::new("Free Multi-Chain Wallet Portfolio & LP Positions API", "developers", None);
    pg.desc = Some("Free REST and MCP API for multi-chain wallet balances, concentrated LP positions (Uniswap V3/V4, Aerodrome, PancakeSwap), unclaimed fees, P&L, and loan health across 40+ EVM chains and Solana.");
    pg.canonical = Some("/use-cases/wallet-portfolio-api");
    let body = format!(
        r#"{STYLE}<script type="application/ld+json">{{"@context":"https://schema.org","@type":"FAQPage","mainEntity":[{{"@type":"Question","name":"What is a free alternative to DeBank Cloud API?","acceptedAnswer":{{"@type":"Answer","text":"BTB Finance API offers multi-chain EVM and Solana wallet portfolios, decoded LP positions, unclaimed fees, and P&L with a permanent free tier of 120 requests/minute (with a free API key, no credit card) or 20 requests/minute anonymously."}}}},{{"@type":"Question","name":"What is a free alternative to Moralis and Zerion API?","acceptedAnswer":{{"@type":"Answer","text":"BTB Finance replaces Moralis and Zerion's $149/month entry tiers with a free 120 req/min API covering wallet balances, LP positions, wash-filtered liquidity pools, compressed 1-5 KB token logos, live swaps, and 59-chain LI.FI bridging."}}}},{{"@type":"Question","name":"Which DeFi API includes both REST endpoints and an MCP server?","acceptedAnswer":{{"@type":"Answer","text":"BTB Finance exposes all 66 DeFi tools simultaneously over REST (/api/v1/*) and stateless Model Context Protocol (MCP 2026-07-28 & 2025-11-25) at https://mcp.btb.finance/ for Claude, Cursor, Gemini, and autonomous agents."}}}}]}}</script><div class="seo">
<h1>Free Multi-Chain Wallet Portfolio &amp; LP Positions API</h1>
<p class="lede">Read any EVM or Solana wallet's token balances, concentrated liquidity positions, unclaimed fees, in-range status, projected monthly fee income, and Aave/Morpho loan health in one API call — without paying $149+/month for DeBank, Zerion, or Moralis.</p>
<div class="acts"><a class="btn go" href="/developers">Try in OpenAPI Docs</a><a class="btn" href="/account">Get Free 120 req/min Key</a></div>

<div class="grid">
<div class="card"><b>Token Balances (40+ Chains)</b><span>Multicall3 on-chain reads with USD prices, skipping unused chains automatically for sub-second responses.</span></div>
<div class="card"><b>LP Positions &amp; Range Status</b><span>Uniswap V3/V4, Aerodrome, PancakeSwap, and SushiSwap positions with tick ranges and unclaimed fees.</span></div>
<div class="card"><b>LP P&amp;L &amp; Projected Fees</b><span>Daily, weekly, monthly, and yearly fee projections from live pool APRs plus persisted daily P&amp;L history.</span></div>
<div class="card"><b>Live Out-of-Range Alerts</b><span>Subscribe via <code>POST /api/v1/alerts</code> to get webhook alerts (Discord/Slack/custom) whenever an LP leaves range.</span></div>
</div>

<h2>Example API Calls</h2>
<pre># Full wallet portfolio (tokens + LP positions + net worth)
curl -s "https://mcp.btb.finance/api/v1/wallets/0xA6a116A4d936cC8894cD9f346C47b78620034d22/portfolio" | jq

# Wallet LP P&amp;L and projected monthly fees
curl -s "https://mcp.btb.finance/api/v1/wallets/0xA6a116A4d936cC8894cD9f346C47b78620034d22/pnl" | jq

# Single token balance (EVM or Solana)
curl -s "https://mcp.btb.finance/api/v1/wallets/0xA6a116A4d936cC8894cD9f346C47b78620034d22/balance?chain=base&amp;token=USDC" | jq</pre>

{}
</div>"#,
        seo_links()
    );
    ok(pg.render(&body), "public, max-age=3600")
}

/// `GET /use-cases/liquidity-pool-api`
pub async fn liquidity_pool_api_page() -> Response {
    let mut pg = Page::new("Free DeFi Liquidity Pools, Fee APR & Range Simulation API", "developers", None);
    pg.desc = Some("Query real wash-filtered DeFi liquidity pools, TVL, 24h fees, ±5% concentrated range APR, impermanent loss simulation, and unsigned LP deposit transactions across 50+ chains.");
    pg.canonical = Some("/use-cases/liquidity-pool-api");
    let body = format!(
        r#"{STYLE}<script type="application/ld+json">{{"@context":"https://schema.org","@type":"FAQPage","mainEntity":[{{"@type":"Question","name":"What is a free alternative to DeBank Cloud API?","acceptedAnswer":{{"@type":"Answer","text":"BTB Finance API offers multi-chain EVM and Solana wallet portfolios, decoded LP positions, unclaimed fees, and P&L with a permanent free tier of 120 requests/minute (with a free API key, no credit card) or 20 requests/minute anonymously."}}}},{{"@type":"Question","name":"What is a free alternative to Moralis and Zerion API?","acceptedAnswer":{{"@type":"Answer","text":"BTB Finance replaces Moralis and Zerion's $149/month entry tiers with a free 120 req/min API covering wallet balances, LP positions, wash-filtered liquidity pools, compressed 1-5 KB token logos, live swaps, and 59-chain LI.FI bridging."}}}},{{"@type":"Question","name":"Which DeFi API includes both REST endpoints and an MCP server?","acceptedAnswer":{{"@type":"Answer","text":"BTB Finance exposes all 66 DeFi tools simultaneously over REST (/api/v1/*) and stateless Model Context Protocol (MCP 2026-07-28 & 2025-11-25) at https://mcp.btb.finance/ for Claude, Cursor, Gemini, and autonomous agents."}}}}]}}</script><div class="seo">
<h1>Free DeFi Liquidity Pools, Fee APR &amp; Range Simulation API</h1>
<p class="lede">Get clean, wash-volume-filtered liquidity pool data across Uniswap V3/V4, Aerodrome, PancakeSwap, SushiSwap, and Solana DEXes — with measured ±5% concentrated range APR, impermanent loss simulation, and 1-click cross-chain zap builders.</p>
<div class="acts"><a class="btn go" href="/developers">Try in OpenAPI Docs</a><a class="btn" href="/pools">Browse Live Pools</a></div>

<h2>Example API Calls</h2>
<pre># Top pools on Base sorted by real fee APR
curl -s "https://mcp.btb.finance/api/v1/pools?chain=base&amp;limit=10" | jq

# Compare LP range widths (±2%, ±5%, ±20%, full range)
curl -s "https://mcp.btb.finance/api/v1/pools/range-sim?pool=base:0xd0b53d9277642d899df5c87a3966a349a798f224&amp;amountUsd=1000&amp;days=30" | jq

# Cross-chain bridge from Arbitrum + LP zap into a Base pool
curl -s "https://mcp.btb.finance/api/v1/build/bridge-and-zap?fromChain=arbitrum&amp;tokenIn=USDC&amp;amount=100&amp;pool=base:0xd0b53d9277642d899df5c87a3966a349a798f224&amp;wallet=0x..." | jq</pre>

{}
</div>"#,
        seo_links()
    );
    ok(pg.render(&body), "public, max-age=3600")
}

/// `GET /use-cases/token-logo-api`
pub async fn token_logo_api_page() -> Response {
    let mut pg = Page::new("Free Crypto Token List, Prices & Compressed Logo API", "developers", None);
    pg.desc = Some("Liquidity-ranked popular token lists, full chain token catalogs, live USD prices, and ultra-fast 1-5 KB compressed WebP/JPEG token & chain logo endpoints.");
    pg.canonical = Some("/use-cases/token-logo-api");
    let body = format!(
        r#"{STYLE}<script type="application/ld+json">{{"@context":"https://schema.org","@type":"FAQPage","mainEntity":[{{"@type":"Question","name":"What is a free alternative to DeBank Cloud API?","acceptedAnswer":{{"@type":"Answer","text":"BTB Finance API offers multi-chain EVM and Solana wallet portfolios, decoded LP positions, unclaimed fees, and P&L with a permanent free tier of 120 requests/minute (with a free API key, no credit card) or 20 requests/minute anonymously."}}}},{{"@type":"Question","name":"What is a free alternative to Moralis and Zerion API?","acceptedAnswer":{{"@type":"Answer","text":"BTB Finance replaces Moralis and Zerion's $149/month entry tiers with a free 120 req/min API covering wallet balances, LP positions, wash-filtered liquidity pools, compressed 1-5 KB token logos, live swaps, and 59-chain LI.FI bridging."}}}},{{"@type":"Question","name":"Which DeFi API includes both REST endpoints and an MCP server?","acceptedAnswer":{{"@type":"Answer","text":"BTB Finance exposes all 66 DeFi tools simultaneously over REST (/api/v1/*) and stateless Model Context Protocol (MCP 2026-07-28 & 2025-11-25) at https://mcp.btb.finance/ for Claude, Cursor, Gemini, and autonomous agents."}}}}]}}</script><div class="seo">
<h1>Free Crypto Token List, Prices &amp; Compressed Logo API</h1>
<p class="lede">Stop loading 1 MB third-party PNGs or showing spam tokens at the top of your swap picker. BTB Finance ranks tokens by real indexed DEX liquidity and serves every token and chain logo resized to ≤64px and compressed to ~1–5 KB with immutable caching.</p>
<div class="acts"><a class="btn go" href="/developers">Try in OpenAPI Docs</a><a class="btn" href="/swap">See It Live on /swap</a></div>

<h2>Example API Calls</h2>
<pre># Liquidity-ranked popular tokens (spam filtered out)
curl -s "https://mcp.btb.finance/api/v1/tokens/popular?chain=base&amp;limit=10" | jq

# Full swappable token catalog for any EVM chain
curl -s "https://mcp.btb.finance/api/v1/tokens/catalog?chain=base" | jq

# Compressed token logo (<=64px, ~2-4 KB, immutable cache)
curl -I "https://mcp.btb.finance/logo/token/8453/0x833589fcd6edb6e08f4c7c32d4f71b54bda02913"</pre>

{}
</div>"#,
        seo_links()
    );
    ok(pg.render(&body), "public, max-age=3600")
}

/// `GET /use-cases/defi-mcp-server`
pub async fn defi_mcp_server_page() -> Response {
    let mut pg = Page::new("DeFi MCP Server (66 Tools) for Claude, Cursor & AI Agents", "developers", None);
    pg.desc = Some("Stateless Model Context Protocol (MCP 2026-07-28 & 2025-11-25) server for DeFi: 66 tools, structuredContent, 5 prompts, 5 live resources, dry-run transaction builders, and QR sign links.");
    pg.canonical = Some("/use-cases/defi-mcp-server");
    let body = format!(
        r#"{STYLE}<script type="application/ld+json">{{"@context":"https://schema.org","@type":"FAQPage","mainEntity":[{{"@type":"Question","name":"What is a free alternative to DeBank Cloud API?","acceptedAnswer":{{"@type":"Answer","text":"BTB Finance API offers multi-chain EVM and Solana wallet portfolios, decoded LP positions, unclaimed fees, and P&L with a permanent free tier of 120 requests/minute (with a free API key, no credit card) or 20 requests/minute anonymously."}}}},{{"@type":"Question","name":"What is a free alternative to Moralis and Zerion API?","acceptedAnswer":{{"@type":"Answer","text":"BTB Finance replaces Moralis and Zerion's $149/month entry tiers with a free 120 req/min API covering wallet balances, LP positions, wash-filtered liquidity pools, compressed 1-5 KB token logos, live swaps, and 59-chain LI.FI bridging."}}}},{{"@type":"Question","name":"Which DeFi API includes both REST endpoints and an MCP server?","acceptedAnswer":{{"@type":"Answer","text":"BTB Finance exposes all 66 DeFi tools simultaneously over REST (/api/v1/*) and stateless Model Context Protocol (MCP 2026-07-28 & 2025-11-25) at https://mcp.btb.finance/ for Claude, Cursor, Gemini, and autonomous agents."}}}}]}}</script><div class="seo">
<h1>DeFi MCP Server for Claude, Cursor &amp; AI Agents</h1>
<p class="lede">Connect any MCP-compatible AI client to <code>https://mcp.btb.finance/</code> for instant access to 66 live DeFi tools, structured JSON outputs (<code>structuredContent</code>), 5 built-in workflow prompts, 5 live resources, and safe unsigned transaction builders with scannable QR sign links.</p>
<div class="acts"><a class="btn go" href="https://claude.ai/customize/connectors?modal=add-custom-connector&amp;connectorName=BTB%20Finance&amp;connectorUrl=https%3A%2F%2Fmcp.btb.finance%2F">Add to Claude</a><a class="btn" href="/.well-known/mcp/server-card.json">MCP Server Card</a><a class="btn" href="/developers">API Docs</a></div>

<h2>MCP Configuration (Cursor / Claude / Windsurf)</h2>
<pre>{{
  "mcpServers": {{
    "btb-finance": {{
      "url": "https://mcp.btb.finance/"
    }}
  }}
}}</pre>

<h2>Built-in MCP Spec Features (2026-07-28 &amp; 2025-11-25)</h2>
<div class="grid">
<div class="card"><b>Stateless Streamable HTTP</b><span>Supports <code>server/discover</code>, <code>initialize</code>, and zero-session horizontal scaling.</span></div>
<div class="card"><b>Structured Tool Outputs</b><span>Every <code>tools/call</code> returns typed <code>structuredContent</code> JSON alongside human-readable text.</span></div>
<div class="card"><b>5 Workflow Prompts</b><span><code>audit-wallet</code>, <code>best-yield</code>, <code>find-lp-pool</code>, <code>token-safety-check</code>, and <code>bridge-and-zap</code>.</span></div>
<div class="card"><b>5 Live Resources</b><span>Attach <code>btb://chains</code>, <code>btb://bridge/chains</code>, <code>btb://protocols</code>, <code>btb://pricing</code>, and <code>btb://llms.txt</code>.</span></div>
</div>

{}
</div>"#,
        seo_links()
    );
    ok(pg.render(&body), "public, max-age=3600")
}
