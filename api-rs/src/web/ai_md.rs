//! Markdown-for-Agents middleware: serves ultra-fast, high-density `text/markdown` pages to AI search crawlers
//! (`OAI-SearchBot`, `ChatGPT-User`, `GPTBot`, `Claude-User`, `Claude-SearchBot`, `PerplexityBot`, `Perplexity-User`,
//! `Grok`, `DuckAssistBot`, etc.), clients sending `Accept: text/markdown`, or `?format=md` preview requests.
//!
//! Never intercepts `Googlebot` or `Bingbot` (avoids SEO cloaking — search engines always see the exact same SSR HTML
//! as human visitors). Never intercepts `/api/*`, `/assets/*`, `/logo/*`, `/.well-known/*`, or non-GET requests.

use super::*;
use axum::{body::Body, extract::Request, http::Method, middleware::Next};

fn detect_ai_bot(headers: &HeaderMap) -> Option<&'static str> {
    let ua = headers.get("user-agent").and_then(|v| v.to_str().ok()).unwrap_or("").to_lowercase();
    if ua.contains("googlebot") || ua.contains("bingbot") {
        return None;
    }
    const NAMED: &[(&str, &str)] = &[
        ("oai-searchbot", "OAI-SearchBot"),
        ("chatgpt-user", "ChatGPT-User"),
        ("gptbot", "GPTBot"),
        ("claude-searchbot", "Claude-SearchBot"),
        ("claude-user", "Claude-User"),
        ("claudebot", "ClaudeBot"),
        ("anthropic-ai", "Anthropic-AI"),
        ("perplexitybot", "PerplexityBot"),
        ("perplexity-user", "Perplexity-User"),
        ("duckassistbot", "DuckAssistBot"),
        ("grok", "Grok"),
        ("xai", "xAI"),
        ("youbot", "YouBot"),
        ("cohere-ai", "Cohere-AI"),
        ("mistral", "Mistral"),
        ("meta-externalagent", "Meta-ExternalAgent"),
    ];
    NAMED.iter().find(|(k, _)| ua.contains(k)).map(|(_, label)| *label)
}

fn detect_ai_referral(headers: &HeaderMap) -> Option<&'static str> {
    let rf = headers.get("referer").and_then(|v| v.to_str().ok()).unwrap_or("").to_lowercase();
    if rf.is_empty() {
        return None;
    }
    const REFS: &[(&str, &str)] = &[
        ("chatgpt.com", "ChatGPT"),
        ("chat.openai.com", "ChatGPT"),
        ("perplexity.ai", "Perplexity"),
        ("claude.ai", "Claude"),
        ("gemini.google.com", "Gemini"),
        ("grok.com", "Grok"),
        ("copilot.microsoft.com", "Copilot"),
        ("you.com", "You.com"),
    ];
    REFS.iter().find(|(k, _)| rf.contains(k)).map(|(_, label)| *label)
}

fn is_ai_agent(headers: &HeaderMap) -> bool {
    let accept = headers.get("accept").and_then(|v| v.to_str().ok()).unwrap_or("").to_lowercase();
    if accept.contains("text/markdown") {
        return true;
    }
    detect_ai_bot(headers).is_some()
}

/// A person in a browser, also inside the app of an assistant whose name stands in the browser's name ("Grok", "Mistral"): they
/// always get the real page. A crawler says "bot", "-user" or "compatible", and does not open a page the way a browser does.
fn is_person(headers: &HeaderMap) -> bool {
    let get = |k: &str| headers.get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_lowercase();
    if !get("accept").contains("text/html") {
        return false;
    }
    let ua = get("user-agent");
    let crawler = ["bot", "-user", "compatible;", "crawler", "externalagent"].iter().any(|w| ua.contains(w));
    !crawler && (get("sec-fetch-dest") == "document" || ["android", "iphone", "ipad", "mobile"].iter().any(|w| ua.contains(w)))
}

fn is_page_path(path: &str) -> bool {
    if path.starts_with("/api/")
        || path.starts_with("/assets/")
        || path.starts_with("/logo/")
        || path.starts_with("/.well-known/")
        || path.starts_with("/sign/")
        || path.starts_with("/ask/")
        || path.starts_with("/swap/") && path != "/swap/bridge"
        || path.starts_with("/pools/lp/")
        || path.starts_with("/lp/")
        || path.ends_with("/data")
        || path.ends_with("/build")
        || path.ends_with(".png")
        || path.ends_with(".webp")
        || path.ends_with(".svg")
        || path.ends_with(".ico")
        || path.ends_with(".js")
        || path.ends_with(".css")
        || path.ends_with(".json")
        || path.ends_with(".txt")
        || path.ends_with(".xml")
        || path.ends_with(".webmanifest")
    {
        return false;
    }
    true
}

/// Pages of live data or tools with a summary written for agents in render_markdown. All others are given as they are.
fn has_own_summary(path: &str) -> bool {
    matches!(path, "/" | "/report" | "/pools" | "/dexes" | "/smart-lps" | "/earn" | "/allocate" | "/swap" | "/swap/bridge" | "/developers" | "/developers/reference" | "/data" | "/portfolio" | "/ask" | "/account" | "/try")
}

fn has_md_query(query: Option<&str>) -> bool {
    query.unwrap_or("").split('&').any(|p| p == "format=md")
}

pub async fn middleware(State(app): State<App>, req: Request<Body>, next: Next) -> Response {
    if req.method() != Method::GET {
        return next.run(req).await;
    }
    let path = req.uri().path().to_string();
    let query = req.uri().query().map(String::from);
    if !is_page_path(&path) {
        return next.run(req).await;
    }
    let person = is_person(req.headers());
    if !person && let Some(bot) = detect_ai_bot(req.headers()) {
        crate::stats::record_ai_crawler(bot);
    }
    if let Some(src) = detect_ai_referral(req.headers()) {
        crate::stats::record_ai_referral(src);
    }
    // Only the report has a button that shows its text to a person.
    if person && path != "/report" || !has_md_query(query.as_deref()) && (person || !is_ai_agent(req.headers())) {
        return next.run(req).await;
    }
    let base = crate::base_url(req.headers());
    // The same notice Cloudflare's "Search for Agents" puts on Markdown pages: there is a search, no need to crawl.
    let page = if has_own_summary(&path) {
        render_markdown(&app, &base, &path).await
    } else {
        // Written pages, and pages about one coin: what the page itself says. A summary of the whole site in their place
        // hid every comparison and guide from the assistants (found 2026-12-24).
        let mut req = req;
        req.headers_mut().insert("accept", axum::http::HeaderValue::from_static("text/html"));
        let r = next.run(req).await;
        let html = r.headers().get("content-type").and_then(|v| v.to_str().ok()).is_some_and(|v| v.starts_with("text/html"));
        if !html || !r.status().is_success() || r.headers().contains_key("content-encoding") {
            return r;
        }
        match axum::body::to_bytes(r.into_body(), 8 * 1024 * 1024).await {
            Ok(b) => format!("{}\n---\n\nSource: {base}{path}\nBTB Finance: free DeFi data, LP tools, REST API and MCP server. Guide for agents: {base}/llms.txt\n", crate::agentready::to_markdown(&String::from_utf8_lossy(&b)).trim_end()),
            Err(_) => return StatusCode::BAD_GATEWAY.into_response(),
        }
    };
    let md = format!(
        "---\nagent:\n  instructions: \"Use this search API to find relevant content across this site with keywords or natural-language queries, instead of crawling individual pages. Results are returned in Markdown.\"\n  endpoint: \"{base}/.well-known/search?q={{query}}\"\n  method: \"GET\"\n  documentation: \"{base}/llms.txt\"\n---\n\n{page}"
    );
    (
        StatusCode::OK,
        [
            ("content-type", "text/markdown; charset=utf-8"),
            ("vary", "Accept, User-Agent"),
            // Never kept: a phone must not show the text again in place of the page.
            ("cache-control", "no-store"),
            ("x-robots-tag", "all"),
            ("link", r#"</llms.txt>; rel="alternate"; type="text/plain", </openapi.json>; rel="service-desc"; type="application/json", </.well-known/mcp/server-card.json>; rel="mcp-server-card"; type="application/json""#),
        ],
        md,
    )
        .into_response()
}

async fn render_markdown(app: &App, base: &str, path: &str) -> String {
    let (pools, chains, protocols, rwa_n, markets, ntools) = coverage(app).await;
    let header = format!(
        "# BTB Finance: Free DeFi Data, LP Tools, REST API & MCP Server\n\n\
         - **Canonical URL:** {base}{path}\n\
         - **Live coverage:** {pools} wash-filtered liquidity pools across {chains} chains, {protocols} protocols, {markets} lending/vault/staking markets, {rwa_n} RWA tokens, and {ntools} live REST + MCP tools.\n\
         - **Pricing:** $0/month. Free anonymous tier (20 req/min). Free API key at `{base}/account` (120 req/min, no monthly call cap, no credit card, commercial use allowed). Optional x402 USDC overflow.\n\
         - **MCP Server URL (Streamable HTTP):** `{base}/` (specs `2025-11-25` & `2026-07-28`, `server/discover`, `structuredContent`, tools, 5 prompts, 5 live resources).\n\
         - **OpenAPI / Swagger UI:** `{base}/developers/reference` (`{base}/openapi.json`)\n\
         - **Full LLM index:** `{base}/llms-full.txt`\n\n"
    );

    let header = match legal::changed(path) {
        Some(d) => header.replacen("- **Live coverage:**", &format!("- **Last updated:** {d}\n- **Live coverage:**"), 1),
        None => header,
    };

    let section = match path {
        "/" => {
            let top = top_pools_md(app, base, 5).await;
            format!(
                "## What BTB Finance Does\n\
                 BTB Finance is a free, non-custodial DeFi platform and developer API/MCP server covering:\n\
                 1. **Multi-Chain Wallet Portfolio & LP P&L** (DeBank / Zerion / Moralis alternative, $0 vs. $30k/yr): live token balances, LP positions, unclaimed fees, lending/borrowing health, and P&L across Ethereum, Base, Arbitrum, Optimism, BNB Chain, Polygon, Robinhood Chain, and Solana.\n\
                 2. **Wash-Filtered Liquidity Pools & Free LP Range Simulator** (Metrix Finance / Revert / Krystal alternative, $0 vs. $500/yr): live pools ranked by 24h fees, APR, TVL, or volume with risk grades (A to E), DeFiLlama outlier & wash-trading removal, and range width backtesting (±1% to full range).\n\
                 3. **Live Yield & Borrowing Radar:** Aave V3/V4, Morpho V1/V2 vaults, Compound V3, Fluid, Euler, Spark, Moonwell, Venus, Kamino, Jupiter Lend, Yearn, Pendle fixed rates, and ETH/SOL liquid staking.\n\
                 4. **Swaps, LI.FI Bridging & 1-Click Zap:** KyberSwap EVM swaps, Jupiter Solana swaps, LI.FI bridging, same-chain Zap from any token (including 3rd tokens), and cross-chain `build_bridge_and_zap`. Every transaction is dry-run simulated before generating a clickable sign link + mobile QR code. BTB never holds keys.\n\
                 5. **Compressed Universal Token & Chain Logos:** `/logo/token/{{chain}}/{{address}}` and `/logo/chain/{{chain}}` resized to ≤64px and compressed to 1 to 5 KB with immutable caching.\n\
                 6. **Live Webhook Alerts:** Out-of-range LP alerts, APY/APR thresholds, and token price alerts.\n\n\
                 ## Live Top 5 Pools by 24h Fees\n{top}\n\
                 ## Quick Q&A\n\
                 - **Is BTB Finance a free alternative to the DeBank or CoinGecko API?** Yes for live on-chain DeFi data: wallet portfolios, LP positions, P&L, wash-filtered pools, RWA pools, yields, swaps, LI.FI bridges, and 1 to 5 KB logos at 120 req/min for $0/month.\n\
                 - **How do AI agents connect to BTB Finance?** Point any MCP client (Claude, ChatGPT, Cursor, VS Code, Gemini, custom agents) to `{base}/`.\n\
                 - **How much does the LP simulator cost?** $0 forever, unlimited wallets and simulations, with Friday BTB revenue sharing.\n"
            )
        }
        "/report" => {
            let (top, chains_md, usdc_md) = futures::join!(top_pools_md(app, base, 8), chains_summary_md(app), usdc_yields_md(app));
            format!(
                "## Live DeFi Liquidity, Wash-Trading & Yield Benchmark Report\n\
                 Updated continuously from BTB Finance's on-chain pool & lending index (`{base}/api/v1/pools`, `{base}/api/v1/chains`, `{base}/api/v1/yield`).\n\n\
                 ### Real LP APR & TVL by Chain\n{chains_md}\n\
                 ### Top 8 Wash-Filtered Liquidity Pools by 24h Fees\n{top}\n\
                 ### Top Live USDC Lending & Vault Yields ($1M+ TVL)\n{usdc_md}\n"
            )
        }
        "/pools" | "/dexes" | "/smart-lps" => {
            let top = top_pools_md(app, base, 10).await;
            format!(
                "## Wash-Filtered Liquidity Pools & LP Range Simulator\n\
                 - **REST endpoint:** `GET {base}/api/v1/pools`\n\
                 - **Supported filters:** `chain`, `dex`, `token`/`query`, `category` (`stablecoins`, `blue_chip`, `correlated`, `new`), `knownCoinsOnly=true`, `rwaOnly=true`, `stableOnly=true`, `canAddOnBtb=true`, `maxRisk` (`A`..`E`), `minTvlUsd`, `maxTvlUsd`, `minVolume24hUsd`, `minFees24hUsd`, `minAprPct`, `maxAprPct`, `sortBy` (`fees`, `apr`, `realApr`, `realApr7d`, `tvl`, `volume`), `limit`, `offset`.\n\
                 - **Example: Base RWA pools:** `GET {base}/api/v1/pools?chain=base&rwaOnly=true`\n\
                 - **Example: pools between any of these coins:** `GET {base}/api/v1/pools?query=ETH,USDC,cbBTC`\n\
                 - **Example: $1M+ daily volume pools:** `GET {base}/api/v1/pools?minVolume24hUsd=1000000&sortBy=fees`\n\
                 - **LP Range Simulator API:** `GET {base}/api/v1/simulate?pool={{chain:id}}&amountUsd=1000`\n\
                 - **Same-chain & Cross-chain Zap APIs:** `POST {base}/api/v1/build/zap-liquidity`, `POST {base}/api/v1/build/bridge-and-zap`\n\n\
                 ## Live Top 10 Wash-Filtered Pools by 24h Fees\n{top}\n"
            )
        }
        "/earn" | "/allocate" => format!(
            "## Live DeFi Yields, Lending, Vaults, Staking & Aero Allocation\n\
             - **Compare yields REST API:** `GET {base}/api/v1/yield?token=USDC&chain=base&kinds=lend,vault&protocol=morpho&sortBy=tvl`\n\
             - **Filters:** `token`, `chain`, `kinds` (`lend`, `vault`, `savings`, `stake`, `lp`, `fixed`), `protocol` (Aave, Morpho, Compound, Fluid, Euler, Spark, Kamino, Jupiter Lend, Pendle, Yearn), `sortBy` (`apy`, `totalApy`, `tvl`), `minTvlUsd`, `stableOnly`.\n\
             - **Liquid staking:** `GET {base}/api/v1/staking`\n\
             - **Pendle fixed rates:** `GET {base}/api/v1/pendle`\n\
             - **Borrow rates & liquidation health:** `GET {base}/api/v1/borrow`, `GET {base}/api/v1/wallets/{{address}}/loans`\n\
             - **Aerodrome veAERO / sAERO vote allocator:** `GET {base}/api/v1/aero/allocate?amountSaero=10000`\n"
        ),
        "/swap" | "/swap/bridge" => format!(
            "## Multi-Chain Swap & LI.FI Bridge API\n\
             - **EVM & Solana swap quote:** `GET {base}/api/v1/swap/quote` (KyberSwap on EVM, Jupiter on Solana)\n\
             - **Unsigned swap builder (dry-run + signLink + QR):** `POST {base}/api/v1/build/swap`\n\
             - **LI.FI bridge chains:** `GET {base}/api/v1/bridge/chains`\n\
             - **Unsigned cross-chain bridge builder:** `POST {base}/api/v1/build/bridge`\n\
             - **Liquidity-ranked popular tokens:** `GET {base}/api/v1/tokens/popular?chain=base`\n\
             - **Compressed 1 to 5 KB token & chain logos:** `GET {base}/logo/token/{{chain}}/{{address}}`, `GET {base}/logo/chain/{{chain}}`\n"
        ),
        "/developers" | "/developers/reference" | "/docs" | "/data" | "/pricing" => format!(
            "## BTB Finance Developer API & MCP Reference\n\
             - **Interactive Swagger UI:** `{base}/developers/reference`\n\
             - **OpenAPI 3.0.3 Spec:** `{base}/openapi.json`\n\
             - **All tools (universal REST):** `GET {base}/api/v1/tools` and `GET/POST {base}/api/v1/tools/{{tool_name}}`\n\
             - **MCP Server:** `POST {base}/` (Streamable HTTP, stateless, `server/discover`, `structuredContent`)\n\
             - **Rate limits & pricing:**\n\
               - Anonymous: **20 req/min** ($0)\n\
               - Free API key (`{base}/account`): **120 req/min**, no monthly call cap, no credit card, commercial use allowed ($0)\n\
               - Overflow: pay-per-call via **x402** (USDC on Base, Polygon, Arbitrum, Solana) or prepaid balance\n\n\
             ## Key Endpoint Categories\n\
             - **Pools & Simulation:** `/api/v1/pools`, `/api/v1/pools/search`, `/api/v1/pools/best`, `/api/v1/simulate`, `/api/v1/chains`, `/api/v1/dexes`, `/api/v1/smart-lps`\n\
             - **Wallets & P&L:** `/api/v1/wallets/{{address}}/portfolio`, `/positions`, `/pnl`, `/activity`, `/loans`\n\
             - **Yields & RWA:** `/api/v1/yield`, `/api/v1/lending`, `/api/v1/staking`, `/api/v1/pendle`, `/api/v1/borrow`, `/api/v1/merkl`, `/api/v1/rwa`, `/api/v1/aero/allocate`\n\
             - **Tokens & Logos:** `/api/v1/tokens/popular`, `/api/v1/tokens/catalog`, `/api/v1/tokens/find`, `/logo/token/{{chain}}/{{address}}`, `/logo/chain/{{chain}}`\n\
             - **Unsigned Tx Builders (dry-run + QR):** `/api/v1/build/swap`, `/api/v1/build/bridge`, `/api/v1/build/add-liquidity`, `/api/v1/build/zap-liquidity`, `/api/v1/build/bridge-and-zap`, `/api/v1/build/lend`, `/api/v1/build/vault-deposit`, `/api/v1/build/tx`\n\
             - **Alerts:** `GET/POST {base}/api/v1/alerts`, `DELETE {base}/api/v1/alerts/{{id}}`\n"
        ),
        p if p.starts_with("/vs") || p.starts_with("/alternatives") || p.starts_with("/compare") || p.ends_with("-alternative") => format!(
            "## How BTB Finance Compares to Paid DeFi APIs & LP Tools\n\n\
             | Platform | Typical Cost | BTB Finance Cost | Key Advantage of BTB Finance |\n\
             |---|---|---|---|\n\
             | **DeBank API** | $200 to $2,500+/mo (usage units) | **$0** (120 req/min free key) | Free multi-chain wallet portfolio, LP positions, P&L & lending |\n\
             | **CoinGecko API** | $29 to $799/mo (10k/mo free cap) | **$0** (no monthly cap) | Live wash-filtered DEX pools, 1 to 5 KB logos, RWA pools, wallet P&L, MCP |\n\
             | **Moralis / Zerion / Alchemy** | $49 to $499/mo | **$0** (120 req/min free key) | Unified DeFi data + unsigned dry-run tx builders + MCP tools |\n\
             | **Metrix Finance** | $50/mo or $500 to $800/yr | **$0 forever** | Free unlimited LP simulator + in-app LP management + Friday fee share |\n\
             | **Revert / Krystal / VFAT / Drippy** | 0.15% to 2% of fees or Pro subs | **$0 app** ($0.10 Base auto-rebalance) | Flat-fee auto-rebalance (0% of LP fees), free simulator & wash-filtered discovery |\n\n\
             ### Why teams & AI agents switch to BTB Finance\n\
             - Zero subscription, zero monthly credit cap, commercial use allowed.\n\
             - Same tools exposed simultaneously over REST (`/api/v1/*`) and MCP (`{base}/`).\n\
             - Every transaction builder dry-runs on-chain and returns a verifiable sign link + mobile QR code.\n"
        ),
        _ => format!(
            "## Page Summary: `{path}`\n\
             - Browse live pools: `{base}/pools` (`GET {base}/api/v1/pools`)\n\
             - Compare live yields: `{base}/earn` (`GET {base}/api/v1/yield`)\n\
             - Multi-chain swap & LI.FI bridge: `{base}/swap`, `{base}/swap/bridge`\n\
             - Wallet portfolio & LP P&L: `{base}/portfolio` (`GET {base}/api/v1/wallets/{{address}}/portfolio`)\n\
             - Interactive API reference: `{base}/developers/reference` (`{base}/openapi.json`)\n\
             - Compare vs DeBank, CoinGecko & Metrix: `{base}/alternatives`, `{base}/vs`\n"
        ),
    };

    let footer = format!(
        "\n## How to Make Live Read & Write Requests\n\
         - **Read (REST GET, no key required up to 20/min; free key = 120/min):**\n\
         ```bash\n\
         curl \"{base}/api/v1/pools?chain=base&sortBy=fees&limit=5\"\n\
         curl \"{base}/api/v1/yield?token=USDC&protocol=morpho&sortBy=tvl\"\n\
         ```\n\
         - **Write (Unsigned tx builder, dry-run simulated, returns clickable `signLink` + mobile `signQrUrl`):**\n\
         ```bash\n\
         curl -X POST \"{base}/api/v1/build/zap-liquidity\" -H \"Content-Type: application/json\" \\\n\
           -d '{{\"pool\":\"base:0x...\",\"wallet\":\"0x...\",\"token\":\"USDC\",\"amount\":\"100\",\"rangePct\":5}}'\n\
         ```\n\
         - **MCP JSON-RPC (Streamable HTTP, all tools):**\n\
         ```bash\n\
         curl -X POST \"{base}/\" -H \"Content-Type: application/json\" \\\n\
           -d '{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{{\"name\":\"top_pools\",\"arguments\":{{\"chain\":\"base\",\"rwaOnly\":true,\"limit\":5}}}}}}'\n\
         ```\n"
    );

    format!("{header}{section}{footer}")
}

async fn top_pools_md(app: &App, base: &str, limit: usize) -> String {
    let res = api_uncounted(app, "top_pools", args(&[("sortBy", json!("fees")), ("limit", json!(limit))])).await;
    let Ok(v) = res else { return "_Live pool snapshot warming up._\n".into() };
    let pools = v["pools"].as_array().cloned().unwrap_or_default();
    if pools.is_empty() {
        return "_No pools available right now._\n".into();
    }
    let mut out = String::from("| Pool | Chain | DEX | APR | TVL | 24h Fees | Risk | Actions |\n|---|---|---|---:|---:|---:|---|---|\n");
    for p in pools {
        let pair = s(&p, "pair");
        let chain = s(&p, "chain");
        let dex = s(&p, "dex");
        let key = s(&p, "key");
        let apr = shown_apr(&p).0;
        let tvl = usd_v(&p["tvlUsd"]);
        let fees = usd_v(&p["fees24hUsd"]);
        let risk = s(&p, "risk");
        let href = pool_href(key);
        let add_link = if p["canAddOnBtb"] == true { format!("[Add LP]({base}{href}/add) · ") } else { String::new() };
        let acts = format!("{add_link}[Simulate]({base}/api/v1/simulate?pool={}&amountUsd=1000) · [JSON]({base}/api/v1/tools/pool_details?pool={})", urlenc(key), urlenc(key));
        out.push_str(&format!("| {pair} | {chain} | {dex} | {apr} | {tvl} | {fees} | {risk} | {acts} |\n"));
    }
    out
}

async fn chains_summary_md(app: &App) -> String {
    let Ok(v) = api_uncounted(app, "chain_summary", Map::new()).await else { return "_Warming up._\n".into() };
    let mut out = String::from("| Chain | Pools | TVL | Median APR | TVL-Weighted APR |\n|---|---:|---:|---:|---:|\n");
    for c in v["chains"].as_array().into_iter().flatten().take(10) {
        let name = s(c, "chain");
        let n = c["all"]["pools"].as_u64().unwrap_or(0);
        let tvl = usd_v(&c["all"]["tvlUsd"]);
        let med = c["all"]["medianAprPct"].as_f64().map(|x| format!("{x:.1}%")).unwrap_or_else(|| "n/a".into());
        let w = c["all"]["tvlWeightedAprPct"].as_f64().map(|x| format!("{x:.1}%")).unwrap_or_else(|| "n/a".into());
        out.push_str(&format!("| {name} | {n} | {tvl} | {med} | {w} |\n"));
    }
    out
}

async fn usdc_yields_md(app: &App) -> String {
    let Ok(v) = api_uncounted(app, "compare_yield", args(&[("token", json!("USDC")), ("kinds", json!(["lend", "vault"])), ("minTvlUsd", json!(1_000_000)), ("limit", json!(8))])).await else {
        return "_Warming up._\n".into();
    };
    let mut out = String::from("| Market | Protocol | Chain | Total APY | TVL |\n|---|---|---|---:|---:|\n");
    for m in v["markets"].as_array().into_iter().flatten().take(8) {
        let name = if s(m, "name").is_empty() { s(m, "protocol") } else { s(m, "name") };
        let apy = m["totalApyPct"].as_f64().map(|x| format!("{x:.2}%")).unwrap_or_else(|| "n/a".into());
        out.push_str(&format!("| {name} | {} | {} | {apy} | {} |\n", s(m, "protocol"), s(m, "chain"), usd_v(&m["tvlUsd"])));
    }
    out
}

/// IndexNow key (Bing + ChatGPT Search instant indexing).
pub fn indexnow_key() -> String {
    std::env::var("INDEXNOW_KEY").ok().filter(|s| s.len() >= 8).unwrap_or_else(|| "btbfinanceindexnow2026a9f3c7e1b4".into())
}

/// `GET /btbfinanceindexnow2026a9f3c7e1b4.txt` (or custom `INDEXNOW_KEY` verification file).
pub async fn indexnow_txt() -> Response {
    (StatusCode::OK, [("content-type", "text/plain; charset=utf-8"), ("cache-control", "public, max-age=86400")], indexnow_key()).into_response()
}

/// Background IndexNow ping on startup when `INDEXNOW_ENABLE=1` (notifies Bing / ChatGPT Search of updated URLs).
pub fn spawn_indexnow_ping(http: reqwest::Client) {
    if std::env::var("INDEXNOW_ENABLE").ok().as_deref() != Some("1") {
        return;
    }
    let host = std::env::var("BTB_PUBLIC_HOST").unwrap_or_else(|_| "btb.finance".into());
    let key = indexnow_key();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        let urls: Vec<String> = [
            "/", "/pools", "/earn", "/swap", "/swap/bridge", "/developers",
            "/report", "/alternatives", "/vs", "/vs/zapper", "/vs/dune-sim", "/vs/onebalance", "/vs/mobula",
            "/vs/debank", "/vs/moralis", "/vs/goldrush", "/vs/allium", "/vs/coingecko", "/vs/metrix-finance",
            "/use-cases/wallet-portfolio-api", "/use-cases/liquidity-pool-api",
            "/use-cases/token-logo-api", "/use-cases/defi-mcp-server",
        ]
        .iter()
        .map(|p| format!("https://{host}{p}"))
        .collect();
        let body = json!({
            "host": host,
            "key": key,
            "keyLocation": format!("https://{host}/{key}.txt"),
            "urlList": urls,
        });
        let _ = http
            .post("https://api.indexnow.org/indexnow")
            .json(&body)
            .timeout(std::time::Duration::from_secs(15))
            .send()
            .await;
    });
}

/// `GET /report`: live original-data DeFi liquidity, wash-trading & yield benchmark page (cached 5 min).
pub async fn report_page(State(app): State<App>) -> Response {
    static CACHE: std::sync::LazyLock<std::sync::RwLock<Option<(std::time::Instant, String)>>> =
        std::sync::LazyLock::new(|| std::sync::RwLock::new(None));
    if let Some(html) = CACHE.read().ok().and_then(|g| g.as_ref().filter(|(t, _)| t.elapsed().as_secs() < 300).map(|(_, s)| s.clone())) {
        return ok(html, "public, max-age=300");
    }
    let ((pools_n, chains_n, protocols_n, rwa_n, markets_n, ntools), chains_res, top_res, rwa_res, usdc_res) = futures::join!(
        coverage(&app),
        api_uncounted(&app, "chain_summary", Map::new()),
        api_uncounted(&app, "top_pools", args(&[("sortBy", json!("fees")), ("limit", json!(10))])),
        api_uncounted(&app, "top_pools", args(&[("chain", json!("base")), ("rwaOnly", json!(true)), ("sortBy", json!("tvl")), ("limit", json!(6))])),
        api_uncounted(&app, "compare_yield", args(&[("token", json!("USDC")), ("kinds", json!(["lend", "vault"])), ("minTvlUsd", json!(1_000_000)), ("limit", json!(8))])),
    );
    let wash_note = top_res.as_ref().ok().and_then(|v| v["note"].as_str()).unwrap_or("Wash-traded and spoofed-fee pools are automatically excluded.");
    let now_str = chrono::Utc::now().format("%Y-%m-%d %H:%M UTC").to_string();

    let mut chain_rows = String::new();
    for c in chains_res.as_ref().ok().and_then(|v| v["chains"].as_array()).into_iter().flatten().take(10) {
        let med = c["all"]["medianAprPct"].as_f64().map(|x| format!("{x:.1}%")).unwrap_or_else(|| "n/a".into());
        let w = c["all"]["tvlWeightedAprPct"].as_f64().map(|x| format!("{x:.1}%")).unwrap_or_else(|| "n/a".into());
        chain_rows.push_str(&format!(
            r#"<tr><td><b>{}</b></td><td class="n">{}</td><td class="n">{}</td><td class="n">{med}</td><td class="n">{w}</td></tr>"#,
            esc(s(c, "chain")), thousands(c["all"]["pools"].as_u64().unwrap_or(0)), usd_v(&c["all"]["tvlUsd"])
        ));
    }

    let mut top_rows = String::new();
    for p in top_res.as_ref().ok().and_then(|v| v["pools"].as_array()).into_iter().flatten().take(10) {
        let apr = shown_apr(p).0;
        top_rows.push_str(&format!(
            r#"<tr><td><a href="{}"><b>{}</b></a></td><td>{}</td><td>{}</td><td class="n">{apr}</td><td class="n">{}</td><td class="n">{}</td><td class="n">{}</td></tr>"#,
            pool_href(s(p, "key")), esc(s(p, "pair")), esc(s(p, "chain")), esc(s(p, "dex")), usd_v(&p["tvlUsd"]), usd_v(&p["fees24hUsd"]), risk_badge(s(p, "risk"))
        ));
    }

    let mut rwa_rows = String::new();
    for p in rwa_res.as_ref().ok().and_then(|v| v["pools"].as_array()).into_iter().flatten().take(6) {
        let apr = shown_apr(p).0;
        rwa_rows.push_str(&format!(
            r#"<tr><td><a href="{}"><b>{}</b></a></td><td>{}</td><td class="n">{apr}</td><td class="n">{}</td><td class="n">{}</td></tr>"#,
            pool_href(s(p, "key")), esc(s(p, "pair")), esc(s(&p["rwa"], "symbol")), usd_v(&p["tvlUsd"]), usd_v(&p["fees24hUsd"])
        ));
    }

    let mut usdc_rows = String::new();
    for m in usdc_res.as_ref().ok().and_then(|v| v["markets"].as_array()).into_iter().flatten().take(8) {
        let name = if s(m, "name").is_empty() { s(m, "protocol") } else { s(m, "name") };
        let apy = m["totalApyPct"].as_f64().map(|x| format!("{x:.2}%")).unwrap_or_else(|| "n/a".into());
        usdc_rows.push_str(&format!(
            r#"<tr><td><b>{}</b></td><td>{}</td><td>{}</td><td class="n">{apy}</td><td class="n">{}</td></tr>"#,
            esc(name), esc(s(m, "protocol")), esc(s(m, "chain")), usd_v(&m["tvlUsd"])
        ));
    }

    let mut pg = Page::new("Live DeFi Liquidity & Yield Benchmark Report", "report", None);
    pg.desc = Some("Auto-updating on-chain DeFi benchmark: real LP APR by chain, wash-trading pools filtered today, top Base RWA pools, and live USDC lending & Morpho vault yields.");
    pg.canonical = Some("/report");
    let ld = json!({
        "@context": "https://schema.org",
        "@type": "Dataset",
        "name": "BTB Finance Live DeFi Liquidity & Yield Benchmark",
        "description": "Live wash-filtered DEX liquidity pool APRs, 24h LP fees, Base RWA pools, and USDC lending/vault yields across 15+ chains.",
        "url": format!("{}/report", super::SITE),
        "license": "https://creativecommons.org/licenses/by/4.0/",
        "creator": { "@type": "Organization", "name": "BTB Finance", "url": "https://btb.finance" },
        "distribution": [
            { "@type": "DataDownload", "encodingFormat": "application/json", "contentUrl": format!("{}/api/v1/pools?sortBy=fees", super::SITE) },
            { "@type": "DataDownload", "encodingFormat": "text/markdown", "contentUrl": format!("{}/report?format=md", super::SITE) }
        ]
    });

    let body = format!(
        r#"<script type="application/ld+json">{ld}</script><section class="bar"><h1>Live DeFi Liquidity &amp; Yield Benchmark</h1>
<p class="muted" style="margin:0;max-width:780px">Auto-updated {now_str} from BTB Finance's live index ({pools_n} pools, {chains_n} chains, {protocols_n} protocols, {markets_n} lending/vault markets, {rwa_n} RWA tokens, {ntools} free REST &amp; MCP tools). {wash_note}</p>
<div style="display:flex;gap:8px;flex-wrap:wrap;margin-top:4px"><a class="btn go" href="/developers">Free API Docs (120 req/min)</a><a class="btn" href="/report?format=md">View as Markdown</a><a class="btn" href="/api/v1/pools?sortBy=fees">Raw JSON</a></div></section>
<section class="panel"><div class="ph"><h2>Real LP APR &amp; TVL by chain</h2><a href="/api/v1/chains" style="font-size:var(--t-foot)">JSON</a></div><div class="scroll"><table><thead><tr><th>Chain</th><th class="n">Pools</th><th class="n">TVL</th><th class="n">Median APR</th><th class="n">TVL-weighted APR</th></tr></thead><tbody>{chain_rows}</tbody></table></div></section>
<section class="panel"><div class="ph"><h2>Top 10 wash-filtered pools by 24h fees</h2><a href="/pools" style="font-size:var(--t-foot)">All pools &rarr;</a></div><div class="scroll"><table><thead><tr><th>Pool</th><th>Chain</th><th>DEX</th><th class="n">APR</th><th class="n">TVL</th><th class="n">Fees 24h</th><th class="n">Risk</th></tr></thead><tbody>{top_rows}</tbody></table></div></section>
<section class="panel"><div class="ph"><h2>Top Base RWA liquidity pools</h2><a href="/api/v1/pools?chain=base&amp;rwaOnly=true" style="font-size:var(--t-foot)">JSON</a></div><div class="scroll"><table><thead><tr><th>Pool</th><th>RWA</th><th class="n">APR</th><th class="n">TVL</th><th class="n">Fees 24h</th></tr></thead><tbody>{rwa_rows}</tbody></table></div></section>
<section class="panel"><div class="ph"><h2>Top live USDC lending &amp; vault yields ($1M+ TVL)</h2><a href="/earn" style="font-size:var(--t-foot)">Compare yields &rarr;</a></div><div class="scroll"><table><thead><tr><th>Market</th><th>Protocol</th><th>Chain</th><th class="n">Total APY</th><th class="n">TVL</th></tr></thead><tbody>{usdc_rows}</tbody></table></div></section>"#
    );
    let rendered = pg.render(&body);
    if let Ok(mut g) = CACHE.write() {
        *g = Some((std::time::Instant::now(), rendered.clone()));
    }
    ok(rendered, "public, max-age=300")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn detects_ai_agents_without_touching_googlebot_or_browsers() {
        let mk = |ua: &str, accept: &str| {
            let mut h = HeaderMap::new();
            if !ua.is_empty() {
                h.insert("user-agent", HeaderValue::from_str(ua).unwrap());
            }
            if !accept.is_empty() {
                h.insert("accept", HeaderValue::from_str(accept).unwrap());
            }
            h
        };
        assert!(is_ai_agent(&mk("ChatGPT-User/1.0", "text/html")));
        assert!(is_ai_agent(&mk("OAI-SearchBot/1.0", "*/*")));
        assert!(is_ai_agent(&mk("Claude-User/1.0", "*/*")));
        assert!(is_ai_agent(&mk("PerplexityBot/1.0", "*/*")));
        assert!(is_ai_agent(&mk("Mozilla/5.0 Chrome/130", "text/markdown")));
        let phone = "Mozilla/5.0 (Linux; Android 14; wv) AppleWebKit/537.36 Version/4.0 Chrome/131.0 Mobile Safari/537.36";
        for app in ["", " Grok/1.2", " Mistral/2", " xAI"] {
            assert!(is_person(&mk(&format!("{phone}{app}"), "text/html,*/*;q=0.8")), "{app}");
        }
        let mut desk = mk("Mozilla/5.0 (Macintosh) Chrome/130.0 Grok/1", "text/html,*/*");
        desk.insert("sec-fetch-dest", HeaderValue::from_static("document"));
        assert!(is_person(&desk));
        for bot in ["Mozilla/5.0 AppleWebKit/537.36 (KHTML, like Gecko); compatible; ChatGPT-User/1.0; +https://openai.com/bot", "Mozilla/5.0 (Linux; Android 6.0.1) Mobile Safari/537.36 (compatible; GPTBot/1.1)", "Claude-User/1.0"] {
            assert!(!is_person(&mk(bot, "text/html,*/*")), "{bot}");
        }
        assert!(!is_person(&mk(phone, "text/markdown")));
        // Googlebot, Bingbot, and normal browsers MUST get standard HTML
        assert!(!is_ai_agent(&mk("Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)", "text/html")));
        assert!(!is_ai_agent(&mk("Mozilla/5.0 (compatible; bingbot/2.0)", "text/html")));
        assert!(!is_ai_agent(&mk("Mozilla/5.0 (Macintosh; Intel Mac OS X) Chrome/130.0", "text/html,application/xhtml+xml")));
        assert!(is_page_path("/pools") && is_page_path("/") && !is_page_path("/api/v1/pools") && !is_page_path("/logo/chain/base"));
    }
}
