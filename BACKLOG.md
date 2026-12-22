# BTB backlog for agents

Queued work for BTB Finance, written so another agent can pick up any item and start.
Updated 2026-12-17.

## How to work on this

1. **Repos.** Main code is this repo (btb-finance/BTBFrontend). The live API and the new site are Rust, in `api-rs/` (served at mcp.btb.finance, which becomes btb.finance). The old Next.js app in `src/` gets no new pages. Smart account contracts live in github.com/btb-finance/BTBSmartAccountV2.
2. **API first.** Every number, filter and sort on a page comes from an API tool (MCP and REST). Pages only draw what the tools return. The Ask chat (`api-rs/src/web/ask/`) stays a thin client.
3. **Local first.** Build and test on localhost. No commit, push, PR or merge until the owner has checked it on localhost and asks.
4. **Writing rules.** Public copy says BTB. No emojis or decorative symbols. No dashes as punctuation. Never write a fixed tool count. No AI or tool attribution in commits, PRs or code.
5. **Data honesty.** When only some markets report, say "N of M reporting" instead of guessing.
6. **No installs on the owner's Mac.** Images build on GitHub Actions (`.github/workflows/api-rs-image.yml`).

### Where things live in api-rs

| Concern | File |
| --- | --- |
| Tool list and dispatch (add every new tool here) | `api-rs/src/tools.rs` |
| Tokenized assets (RWA) | `api-rs/src/rwa.rs` |
| Perps, gas, market intel | `api-rs/src/intel.rs` (`perp_markets`, `gas_prices`) |
| Approvals and wallet security | `api-rs/src/security.rs` (`wallet_approvals`) |
| Wallet net worth | `api-rs/src/overview.rs` (`wallet_overview`) |
| On-chain pool prices, every 10 seconds | `api-rs/src/prices.rs` |
| Pool index | `api-rs/src/pools.rs`, `api-rs/src/poolsync.rs` |
| Postgres (sqlx) | `api-rs/src/store.rs`, `api-rs/src/persist.rs` |
| Paid alerts | `api-rs/src/alerts.rs` |
| x402 paid calls | `api-rs/src/x402.rs` |
| Sign links and tx building | `api-rs/src/signlink.rs` |
| Rust site pages | `api-rs/src/web/*_page.rs` |

### Definition of done for any item

* New or changed tools are registered in `tools.rs`, reachable over MCP and REST, and documented in the tool description.
* Pages call the tools and do no math of their own beyond formatting.
* Partial coverage is shown as "N of M reporting".
* `cargo build` and `cargo test` pass inside `api-rs/`; the page renders on localhost.
* The owner has reviewed on localhost before anything is committed.

### How to check an item

Call the tool on a local api-rs (`POST http://localhost:PORT/api/v1/tools/{name}`) and compare with the live answer from `https://mcp.btb.finance/api/v1/tools/{name}`. An item is ready for owner review when every tool and page it names answers.

### Already answering live, 2026-12-22

`tokenized_stocks`, `stock_venues`, `stock_tokens`, `stock_markets` (1b), `price_gap_scan`, `depeg_watch`, `new_listings`, `liquidations_upcoming` (2), `funding_rates` and `funding_arb` (2b). Each was called once and answered; whether the items are complete is for the owner to review.

### Baseline run, 2026-12-17

`cargo check` in `api-rs/` passes. Against mcp.btb.finance:

| Item | Result |
| --- | --- |
| 1 | Coinbase API works without a key: 529 tokens, 246 with supply, NAV feeds present. `rwa_tokens` on Base holds 56 of the 246. All target checks pending. |
| 1b | None of the four tools or pages exist yet. |
| 2 | Building blocks present (pool prices, `perp_markets`, launchpads, lending). No scanner tools yet. |
| 2b | `perp_markets` calls Hyperliquid only. Public funding APIs answer for Hyperliquid, Binance, Bybit, Bitget, Gate, KuCoin, dYdX, Lighter, Aster, GMX, Paradex, Deribit. OKX and Kraken Futures did not resolve from the owner's network (check from the server). Drift hosts no longer resolve at all: find Drift's current API before building that venue. |
| 2c | `gas_prices` covers 8 EVM chains, no Solana, no base fee history. `wallet_approvals` rejects `chain=all` and uses fixed token and spender lists. `wallet_overview` has no per token 24h change or blended APY. `/portfolio` renders. |
| 3 | BTBSmartAccountV2 returns 404 on the public GitHub API: it is private or renamed, so the agent needs repo access. Stage 1 is checked by hand there. |

### Order and dependencies

```mermaid
flowchart LR
  A["1 Coinbase tokens in rwa_tokens"] --> B["1b Tokenized stocks tracker"]
  C["2b Funding collector"] --> B
  C --> D["2 Arbitrage scanners"]
  D --> E["3 Smart account arb adapters"]
  F["2c Portfolio redesign"]
```a

Item 2c is independent and can run in parallel with anything.

---

## 1. Coinbase tokenized stocks in rwa_tokens

**Status:** ready. **Size:** small. **Blocks:** 1b.

**Problem.** Coinbase lists about 529 tokenized stocks on Base (246 with supply, as of 2026-12-17). We show only 56 of them because `api-rs/src/rwa.rs` reads CoinGecko categories alone.

**Source.** `GET https://api.coinbase.com/v1/tokenized-stocks`, no key. Params: `page_size` (up to 500), `page_token`, `include_zero_supply`. NAV feeds: `GET /v1/tokenized-stocks/nav-feeds`.

**Tasks**
* Add a Coinbase fetcher in `rwa.rs` with pagination through `page_token`, cached like the existing CoinGecko reads.
* Merge with CoinGecko rows by chain plus contract address (lowercased). CoinGecko fields win for market data, Coinbase fields fill gaps and add issuer.
* Hide zero supply tokens by default; add an `include_zero_supply` argument to the tool.
* Price order: pool price from `prices.rs`, then CoinGecko, then `nav_price` from the NAV feed. Return which source was used in a `priceSource` field.

**Done when** `rwa_tokens` returns the Coinbase tokens with supply (about 246), no duplicates by address, and each row names its price source.

---

## 1b. Tokenized stocks tracker

**Status:** ready after item 1. **Size:** large. **Depends on:** 1, and 2b for the perps page.

Our own tracker of every tokenized stock on every chain. Our own design, not a copy of any other site's brand or look. Reference scale seen elsewhere: about 4,659 securities, 21 issuers, 65 venues, 16,156 markets, spot and perps.

### Phase A: data and tools (do first)

* **Issuer ingest.** Every token from every issuer: Coinbase, Robinhood (and Robinhood EU), Backpack, xStocks, bStocks, Ondo, EQX, Reality, ST0x, Dinari, Fairmint, Securitize, Anchored, Backed, WisdomTree, STOKR, NexBridge, Superstate, Anemoy, Remora. One fetcher per issuer, each with its own coverage flag.
* **Grouping.** Group tokens by the real security ("one stock, many tokens", for example ANT, NVDA, SPCX), with tokens per issuer and chain.
* **Issuer registry.** Legal entity per issuer (for example Coinbase Onchain SPV Ltd, Robinhood Assets (Jersey) Limited, Backed Assets (JE) Limited, BTech Holdings Limited, Ondo Global Markets (BVI) Limited, ST0x (S01 Issuer GmbH)). Flags: "legal issuer not verified", and "not an issuer" for bridges and wrappers.
* **Markets.** Per token from our pool index: 24h volume, liquidity, trades, pool fees, venue, chain. Stablecoin and stock pairs only.
* **Top yield pools** for stock pairs: fee and reward APR, liquidity over $100K, before IL, each with our Add LP link.
* **History.** Daily volume per market in Postgres. Compute share traded outside US market hours and on weekends (use exchange calendar with holidays, America/New_York).
* **Tools:** `tokenized_stocks`, `stock_tokens`, `stock_markets`, `stock_venues`. Every aggregate returns `reporting` and `tracked` counts so pages can print "N of M markets reporting".

### Phase B: pages on the Rust site

All pages share one layout: headline numbers with "N of M reporting" and a 30 day sparkline, top 5 rankings, an over time chart, a full table with filters.

**Venues page**
* Headline 24h volume, liquidity, 24h trades and 24h pool fees, each with "N of M markets reporting" and a 30 day sparkline.
* Top 5 by volume, liquidity, trades, pool fees (with pools measured), volume to TVL (liquidity at least $100K) and tokens listed.
* Venues over time (daily or weekly, dollars or percent), and volume share next to liquidity share.
* Full venue table: volume, liquidity, share, markets, chains, issuers, percent reporting, with DEX, CEX and chain filters.
* Stopped venues, and venues tracked with nothing measured yet.
* Share outside US market hours by venue and by perps venue.
* Venues we already support (Aero, Uniswap, Pancake, Metric, Ramses, UP, Alandale, GIGA, Orca, Raydium, Meteora) link their stock pools straight to our Add LP.

**Networks page**
* Same headline numbers, plus chains with measured trading out of all tracked.
* Chains over time, and volume share next to liquidity share.
* Table per chain: volume, liquidity, share, tokens, issuers, top venues, percent reporting.
* Chains with tokens but no trading yet (Morph, Monad, Optimism, X Layer, Arc, Plume, TRON, Stellar and others).
* "Who issues where": issuer by chain grid showing 24h volume, tokens with no market, or no tokens.
* Share and dollars traded outside US market hours, per chain.

**Issuers page**
* Same headline numbers, plus issuers with measured trading out of all tracked.
* Issuers over time, with "pools of two issuers" and "bridged copies" as their own series.
* Table per issuer with legal entity and verification flags, tokens issued against tokens that trade, chains, top venues, percent reporting.
* Each issuer's volume split by chain, and its share outside US market hours.
* Pools pairing two issuers count in both rows, so rows do not add up. Say so on the page.

**Perpetuals page** (needs the 2b collector)
* Stock, ETF and index perps, kept apart from tokenized totals (derivatives: no issuer, no supply, no pool).
* Venues: Hyperliquid HIP-3 builders (trade.xyz, EntropyIO, Paragon), Lighter, Phoenix, Pacifica. About 147 underlyings and 294 markets.
* Headline open interest and 24h volume in USDC (not converted), with venue split and 30 day charts. Daily volume, open interest and median funding per venue.
* Top underlyings by open interest and by volume; venue share of volume next to open interest.
* Underlyings table: venues, open interest, volume, funding APR range across venues, basis against the token.
* Markets table: mark and 24h change, basis against the token price (token price taken within 20 minutes), funding APR and per payment rate, 7 day funding, open interest and its 24h change, volume and volume to open interest, depth, trade link.
* Classify stocks, ETFs and indexes. Label unlinked ones honestly: "no price to confirm the ticker", or "ticker matches but price is more than 15% off".
* Funding is simple APR with no compounding.
* The perp to token price gap is a ready trade: short the perp, hold the token in the BTB smart account. Link it to the funding arb view from 2b.

**Still to come:** Pools and Securities pages in the same layout.

**Done when** the four tools return grouped data with reporting counts, and the Venues, Networks, Issuers and Perpetuals pages render on localhost from those tools only.

---

## 2. Arbitrage scanners

**Status:** ready. **Size:** medium per scanner. **Depends on:** 2b for funding and basis.

Read-only API tools first, one tool per scanner.

| Scanner | Builds on |
| --- | --- |
| Funding rate and basis | `perp_markets`, then the 2b collector |
| Price gap: DEX to DEX, chain to chain, bridged against native | `prices.rs` pool prices every 10 seconds; bridged and wrapped token prices |
| Depeg watch: stablecoins, LSTs, LRTs | stablecoin prices, staking rates and LST yields |
| Liquidations coming up | loan health and lending data (`lend.rs`) |
| New launches and listings | launchpad and Pump data (`launchpads.rs`, `pumpmeta.rs`) |

**Every answer shows** gas, price impact, bridge time and token risk. Reuse `gas_prices`, the swap quote path for impact, and `security.rs` for token risk.

**Done when** each scanner is a registered tool returning ranked opportunities with those four cost and risk fields filled or marked unavailable.

---

## 2b. Funding rate arbitrage

**Status:** ready. **Size:** large. **Blocks:** 1b perps page, 2 funding scanner.

Today `perp_markets` reads Hyperliquid only (`intel.rs`).

1. **Collector.** A Rust background task reads public funding APIs every few minutes: Hyperliquid, Binance, Bybit, OKX, Bitget, Gate, KuCoin, dYdX, Lighter, Aster, GMX, Drift, Paradex, Kraken Futures, Deribit, then more. One module per venue behind a common trait so venues can be added one at a time.
2. **Normalize** to % per 8 hours and APR (simple, no compounding), with payment interval, next payment time, open interest, volume and mark price.
3. **History** in Postgres, for a "steady" filter and earned 24h and 7 day columns.
4. **Tools:** `funding_rates` (matrix and list) and `funding_arb` (perp against perp, and spot against perp, with price gap and fees).
5. **Page** on the Rust site, and alerts through the existing paid alerts (`alerts.rs`).
6. **Execution later:** a Hyperliquid agent wallet (can trade, cannot withdraw) for the perp leg, the spot leg in the BTB smart account. CEX legs stay as links the user trades on.

**Show users the risks:** funding flips, the short leg can be liquidated, money is split across venues, very high APRs usually last hours on thin markets.

**Owner decisions open**
* Our own exchange referral links as revenue.
* Scanner free, or paid per call through x402.

**Done when** the collector writes history for at least the first venues, both tools return normalized data with a "N of M venues reporting" count, and the page renders on localhost.

---

## 2c. Portfolio page redesign

**Status:** ready. **Size:** medium. **Independent.**

The Rust `/portfolio` page (`api-rs/src/web/portfolio_page.rs`), from four mockups: net worth, DeFi positions, approvals, gas. No net worth history chart (owner said skip).

**Approvals** (`wallet_approvals` in `security.rs`). Today it checks one chain per call, about 5 tokens against a fixed spender list, so approvals to unknown contracts are never found, and any unlimited approval is graded high.
* Add chain "all".
* Find every approval from the wallet's Approval events through Blockscout. BNB, Polygon, Gnosis and Base are missing from Blockscout in our code; keep the known token check there.
* Dollars exposed per approval: the smaller of allowance and balance, times price. Totals by high, medium and low.
* Grades: high for unverified or unknown spenders, medium for unlimited and idle for months, low for limited approvals to known routers.
* Revoke button opens a sign link (`revokeTo` and `revokeCalldata` through `build_tx`).

**Gas** (`gas_prices` in `intel.rs`). Already gives swap cost on 8 EVM chains. Add Solana, and the last 24 Ethereum base fees for the bar chart.

**Net worth and positions** (`wallet_overview` in `overview.rs`)
* Wallet, DeFi and borrowed with shares; 24h change; moved most today (needs a 24h change per token).
* Per position: Aave health bar and liquidation price, LP range bar with price and unclaimed fees, staking (Lido rebase), Pendle maturity and redeem value, APY each and a blended APY.

**Page.** Four cards in the mockup layout.

**Done when** all three tools return the new fields, and the page shows four cards on localhost for a test wallet with approvals, an LP and an Aave position.

---

## 3. Arbitrage trades through BTB Smart Account V6

**Repo:** github.com/btb-finance/BTBSmartAccountV2. **Status:** stage 1 ready. **Depends on:** scanners in 2 for opportunity input.

The user's wallet runs approved adapters; the BTB agent can act but can never take funds out.

1. **Stage 1: cyclic swap adapter** (DEX to DEX, triangular, cyclic, one chain). Its `check()` reverts unless the wallet ends with more of the start token plus a minimum profit, so a losing trade can never go through. Fork test on Base.
2. **Stage 2:** depeg, LST, LRT and wrapped token redeem routes.
3. **Stage 3:** liquidation adapter (Aave or Morpho on Base).
4. **Stage 4:** cross-chain, back to the same wallet address on another chain.

**Not offered:** sandwiching, CEX trades, perps funding execution, JIT and backrun races.

**Needs before launch**
* Pricing decision: BTB per action, or a share of profit.
* A Safe 2 of 3 transaction to list each adapter.
* The adapters are not audited.

**Done when (stage 1)** fork tests on Base show a profitable cycle succeeds, a losing or below minimum cycle reverts, and the agent key cannot move funds out of the wallet.

---

## Switch: auto management of positions, from Convex to Rust

Built and tested 2026-12-22 (`api-rs/src/autolp.rs`, `convex/autoMove.ts`), off until these steps are done. The owner enters every secret.

1. Push, let GitHub build the image, soft reinstall on Flux. Then deploy the Convex side: `npx convex dev --once`.
2. On Flux set `REBALANCE_AGENT_KEY` (same value as in Convex) and `CONVEX_EXPORT_SECRET` (new, 16 characters or more). In Convex set the same `CONVEX_EXPORT_SECRET`. `/health` must say `autoManage.agentKey: true`.
3. In Convex set `AUTO_LP_MOVED=1`. Convex stops acting at once.
4. `curl -X POST -H "x-btb-forward: <the secret>" https://mcp.btb.finance/api/v1/admin/auto-manage/import`. It refuses while Convex still runs, a Convex transaction is on its way, or the key is missing.
5. `/health` must say `live` and `running` true. The panel on btb.finance keeps working and shows the same positions.

**Back to Convex:** remove `REBALANCE_AGENT_KEY` from Flux first and wait until `inFlight` is empty, then remove `AUTO_LP_MOVED` in Convex. Its copy of every job is current.

**Still in Convex after this:** the BTB balance (alerts, scans, the agent chat and top ups share it), the start of a new job from btb.finance, inbox messages.

**Known limit:** staking rewards of new Aero pools cannot be compounded: the BTB registry lists no price pool for the new AERO token. Needs a transaction of the BTB Safe.

---

## Owner decisions summary

| Decision | Item |
| --- | --- |
| Exchange referral links as revenue | 2b |
| Funding scanner free or paid per call (x402) | 2, 2b |
| Arb pricing: BTB per action or share of profit | 3 |
| Audit and Safe listing of adapters | 3 |
