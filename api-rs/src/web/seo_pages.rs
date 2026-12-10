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

fn seo_links() -> &'static str {
    r#"<h2>Compare BTB Finance &amp; API Guides</h2>
<div class="links">
<a class="btn" href="/vs">Compare All Tools</a>
<a class="btn" href="/vs/metrix-finance">BTB vs Metrix Finance ($500/yr)</a>
<a class="btn" href="/vs/yield-migration">BTB vs Summer.fi / Yield Migration &amp; veAERO</a>
<a class="btn" href="/alternatives">BTB vs DeBank / Moralis / Zerion API</a>
<a class="btn" href="/use-cases/wallet-portfolio-api">Wallet Portfolio API</a>
<a class="btn" href="/use-cases/liquidity-pool-api">Liquidity Pools &amp; APR API</a>
<a class="btn" href="/use-cases/token-logo-api">Token &amp; Compressed Logo API</a>
<a class="btn" href="/use-cases/defi-mcp-server">DeFi MCP Server</a>
<a class="btn go" href="/developers">Interactive OpenAPI Docs</a>
</div>"#
}

/// `GET /vs`: Hub comparing BTB Finance against paid LP tools, yield optimizers, veAERO tools, and DeFi APIs.
pub async fn vs_hub_page() -> Response {
    let mut pg = Page::new("Compare BTB Finance vs Paid DeFi Tools & APIs", "developers", None);
    pg.desc = Some("See how BTB Finance replaces Metrix Finance ($500/yr), Revert Finance, Summer.fi, DeBank Cloud API, Moralis ($149/mo), and Zerion ($149/mo) for free — over web, REST API, and MCP.");
    pg.canonical = Some("/vs");
    let body = format!(
        r#"{STYLE}<div class="seo">
<h1>Compare BTB Finance vs Paid DeFi Tools &amp; APIs</h1>
<p class="lede">BTB Finance combines free LP simulation &amp; management, live yield comparison &amp; migration, veAERO vote allocation, and a 66-tool REST + MCP DeFi API — with $0 subscriptions and Friday revenue sharing.</p>
<div class="grid">
<div class="card"><b><a href="/vs/metrix-finance">BTB vs Metrix Finance &amp; Revert &rarr;</a></b><span>Free unlimited Uniswap V3/V4 LP simulator, pool discovery, and 1-tap management vs Metrix's $500–$800/yr plans.</span></div>
<div class="card"><b><a href="/vs/yield-migration">BTB vs Summer.fi, DeFi Saver &amp; veAERO Tools &rarr;</a></b><span>Compare Aave V3 vs Morpho vs Compound vs Pendle live, migrate low-yield stables to higher APR, and find top veAERO votes for free.</span></div>
<div class="card"><b><a href="/alternatives">BTB vs DeBank, Moralis, Zerion &amp; Alchemy &rarr;</a></b><span>Permanent free 120 req/min REST + MCP API for wallets, LP P&amp;L, pools, 2 KB logos, and 59-chain bridging vs $149+/mo plans.</span></div>
<div class="card"><b><a href="/use-cases/defi-mcp-server">DeFi MCP Server (66 Tools) &rarr;</a></b><span>Stateless MCP 2026-07-28 server with structuredContent, prompts, resources, and QR sign links for Claude, Cursor, and Gemini.</span></div>
</div>
{}
</div>"#,
        seo_links()
    );
    ok(pg.render(&body), "public, max-age=3600")
}

/// `GET /vs/metrix-finance`: BTB Finance vs Metrix Finance ($500-$800/yr), Revert Finance, Poolfish, DefiLlama.
pub async fn vs_metrix_page() -> Response {
    let mut pg = Page::new("Free Metrix Finance Alternative ($0 vs $500/yr) — LP Simulator & Tracker", "pools", None);
    pg.desc = Some("Why pay Metrix Finance $500–$800/year for Uniswap V3/V4 LP simulation and tracking? BTB Finance is free forever, manages positions in one place, and shares trading fees every Friday.");
    pg.canonical = Some("/vs/metrix-finance");
    let body = format!(
        r#"{STYLE}<script type="application/ld+json">{{"@context":"https://schema.org","@type":"FAQPage","mainEntity":[{{"@type":"Question","name":"Is BTB Finance a free alternative to Metrix Finance?","acceptedAnswer":{{"@type":"Answer","text":"Yes. BTB Finance provides unlimited LP simulation, pool discovery across Uniswap V3/V4, PancakeSwap V3, SushiSwap V3, and Aerodrome, plus in-app position management (add, rebalance, stake, remove) for $0 forever, and shares trading fees every Friday."}}}},{{"@type":"Question","name":"How much does Metrix Finance cost compared to BTB Finance?","acceptedAnswer":{{"@type":"Answer","text":"Metrix Finance charges $50/month ($500/year) for Pro and $800/year for Elite. BTB Finance is $0 forever with unlimited wallets and positions."}}}},{{"@type":"Question","name":"What is the best free alternative to Poolfish and Revert Finance?","acceptedAnswer":{{"@type":"Answer","text":"Poolfish was acquired by Metrix Finance and moved to paid plans, and Revert Finance charges 0.15% of position or 2% of fees for automation. BTB Finance offers free range simulation, wash-filtered pool discovery, and direct LP management."}}}}]}}</script><div class="seo">
<h1>Why pay Metrix Finance $500 a year for LP tools? BTB is free and pays you.</h1>
<p class="lede">Metrix Finance is an LP simulator and position tracker for Uniswap V3/V4 and other concentrated liquidity DEXes. BTB Finance does the same job, adds one-tap position management on every supported DEX, charges $0 forever, and sends trading fee revenue back to users every Friday.</p>
<div class="acts"><a class="btn go" href="/pools">Browse Pools &amp; Simulate Free</a><a class="btn" href="/smart-lps">See Smart LPs</a><a class="btn" href="/developers">LP Simulator API</a></div>

<h2>Metrix Finance vs BTB Finance</h2>
<div class="tbl"><table>
<thead><tr><th>Feature</th><th>Metrix Finance</th><th class="hi">BTB Finance</th></tr></thead>
<tbody>
<tr><td><b>Price</b></td><td>Pro: $50/mo ($500/yr) · Elite: $800/yr</td><td class="hi">$0, forever</td></tr>
<tr><td><b>LP simulator</b></td><td>Full depth gated on Pro ($500/yr)</td><td class="hi">Free, unlimited (±2% to full range + IL)</td></tr>
<tr><td><b>Pool discovery</b></td><td>Pro plan</td><td class="hi">Free (wash volume filtered)</td></tr>
<tr><td><b>Manage positions</b></td><td>Tracking only — transact elsewhere</td><td class="hi">Add, zap, rebalance, stake &amp; remove in one place</td></tr>
<tr><td><b>Wallets</b></td><td>1 on Free; more on Elite ($800/yr)</td><td class="hi">Unlimited</td></tr>
<tr><td><b>API &amp; AI MCP access</b></td><td>No</td><td class="hi">Free REST API + 66-tool MCP server</td></tr>
<tr><td><b>Revenue share</b></td><td>None</td><td class="hi">Every Friday in BTB</td></tr>
</tbody>
</table></div>

<h2>Other free alternatives to Metrix Finance</h2>
<div class="tbl"><table>
<thead><tr><th>Tool</th><th>Good for</th><th>Where it stops</th></tr></thead>
<tbody>
<tr><td><b>Revert Finance</b></td><td>Uniswap V3 position analytics and backtests</td><td>Automation charges 0.15% of position or 2% of fees per run; no cross-DEX pool discovery</td></tr>
<tr><td><b>DefiLlama Yields</b></td><td>Wide free yield table across DeFi</td><td>Whole-pool APR only; no concentrated range simulation or position management</td></tr>
<tr><td><b>Poolfish</b></td><td>Classic free Uniswap V3 calculator</td><td>Acquired by Metrix Finance; users moved to paid Metrix plans</td></tr>
<tr><td class="hi"><b>BTB Finance</b></td><td class="hi">Simulate any range, discover real-fee pools, and add/manage positions in place</td><td class="hi">In-app LP management on Ethereum, Base, BNB, Arbitrum, Optimism, Polygon &amp; Robinhood Chain; other chains simulate-only</td></tr>
</tbody>
</table></div>

<p class="muted" style="font-size:12.5px">Pricing checked against Metrix Finance's public pricing page. Metrix Finance, Revert Finance, Poolfish, and DefiLlama are trademarks of their respective owners and are not affiliated with BTB Finance.</p>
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
