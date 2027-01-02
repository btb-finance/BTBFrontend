//! Unified BTB API & MCP tool registry (single source of truth).
//!
//! Every action is declared once here with its group, action name, legacy tool name, one-line summary,
//! read-only flag, market-data flag, and example. Full argument schemas are resolved from the underlying
//! tool definitions so nothing is duplicated.
//!
//! - MCP `tools/list` serves the grouped tools plus `find_tool` (under 12 KB / ~3,000 tokens).
//! - Older tool names remain callable over MCP and `/api/v1/tools/<old_name>` with identical output.
//! - New features are added as actions only, never as new old-style tools.
//! - REST `/api/v1/<group>/<action>`, `/mcp/data`, `/mcp/<group>`, Ask chat, OpenAPI, and Docs all build from here.

use crate::tools::{self, Ctx, ToolError};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
#[cfg(test)]
use std::collections::HashSet;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug)]
pub struct GroupSpec {
    pub name: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub read_only: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct ActionSpec {
    pub group: &'static str,
    pub action: &'static str,
    pub legacy: &'static str,
    pub summary: &'static str,
    pub read_only: bool,
    pub market_data: bool,
    pub example: &'static str,
}

pub const GROUPS: &[GroupSpec] = &[
    GroupSpec { name: "token", title: "Token prices, info, safety and balances", summary: "Token prices, discovery, safety checks, holders and balances across EVM and Solana.", read_only: true },
    GroupSpec { name: "pool", title: "Liquidity pools, search, compare and LP planning", summary: "Search, rank, compare and simulate concentrated liquidity pools across chains.", read_only: true },
    GroupSpec { name: "yield", title: "Yield comparison, staking, Pendle and Merkl", summary: "Compare yields across lending, vaults, staking, Pendle and Merkl incentives.", read_only: true },
    GroupSpec { name: "lend", title: "Lending rates, borrow options and loan health", summary: "Lending rates, borrow markets, Aave loan health and upcoming liquidations.", read_only: true },
    GroupSpec { name: "wallet", title: "Wallet overview, positions, tokens, activity and approvals", summary: "Read-only portfolio overview, DeFi positions, wallet balances, PnL, activity and ERC-20 approvals.", read_only: true },
    GroupSpec { name: "perps", title: "Perpetual markets, funding rates and funding arbitrage", summary: "Perpetual markets, trader positions, normalized funding rates and funding arbitrage across venues.", read_only: true },
    GroupSpec { name: "stocks", title: "Tokenized stocks, RWA catalog, venues and markets", summary: "Tokenized stocks and RWA catalog, grouped securities, spot pools, venues and equity perpetuals.", read_only: true },
    GroupSpec { name: "scan", title: "Arbitrage and opportunity scanners", summary: "Live scanners for DEX and cross-chain price gaps, stablecoin/LST/LRT depegs and new listings.", read_only: true },
    GroupSpec { name: "market", title: "Market intel, gas, protocols and macro flows", summary: "Gas prices, protocol TVL, chain summaries, stablecoin flows, sentiment, hacks and prediction markets.", read_only: true },
    GroupSpec { name: "contract", title: "Smart contract ABI, reads, tx decoding and security", summary: "Fetch contract ABIs, call read functions, explain transactions, audit Safes, screen addresses and resolve ENS.", read_only: true },
    GroupSpec { name: "build", title: "Build unsigned transactions and sign links", summary: "Build unsigned swap, LP, lend, borrow, bridge, vault, launchpad and raw contract transactions with sign links. Never signs or sends.", read_only: true },
    GroupSpec { name: "tx", title: "Transaction, sign link and bridge status", summary: "Check on-chain transaction status, BTB sign link state and cross-chain bridge progress.", read_only: true },
    GroupSpec { name: "btb", title: "BTB rewards and BTB pairs", summary: "BTB weekly Friday rewards and BTB token liquidity pairs.", read_only: true },
    GroupSpec { name: "manage", title: "Manage alerts and auto-management (writes state)", summary: "Price and yield alerts, LP auto-management, and playing BTB Mining (the daily game). Modifies saved state.", read_only: false },
];

pub const ACTIONS: &[ActionSpec] = &[
    // ---- token ----
    ActionSpec { group: "token", action: "price", legacy: "price", summary: "World USD price for a crypto, stock or ETF symbol", read_only: true, market_data: true, example: r#"{"symbol":"ETH"}"# },
    ActionSpec { group: "token", action: "onchain_price", legacy: "token_price", summary: "Live on-chain DEX pool price for a token address or symbol", read_only: true, market_data: true, example: r#"{"chain":"base","token":"USDC"}"# },
    ActionSpec { group: "token", action: "price_list", legacy: "price_list", summary: "List symbols covered by the live price feed", read_only: true, market_data: true, example: r#"{}"# },
    ActionSpec { group: "token", action: "info", legacy: "token", summary: "Token details, contracts across chains and live market view", read_only: true, market_data: true, example: r#"{"query":"AERO"}"# },
    ActionSpec { group: "token", action: "find", legacy: "find_token", summary: "Resolve a token symbol or name to contract addresses", read_only: true, market_data: true, example: r#"{"query":"USDC","chain":"base"}"# },
    ActionSpec { group: "token", action: "quick_check", legacy: "quick_token_check", summary: "Fast token price, liquidity and basic risk check", read_only: true, market_data: true, example: r#"{"chain":"base","token":"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913"}"# },
    ActionSpec { group: "token", action: "safety", legacy: "token_safety", summary: "Honeypot, tax, proxy and contract safety check", read_only: true, market_data: true, example: r#"{"chain":"base","token":"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913"}"# },
    ActionSpec { group: "token", action: "scan", legacy: "token_scan", summary: "Full live token analytics scan: grade, pillars, ranks, 60d chart, hourly netflow, concentration, cohorts, top wallets, security and LP plan", read_only: true, market_data: true, example: r#"{"chain":"base","token":"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913"}"# },
    ActionSpec { group: "token", action: "holders", legacy: "token_holders", summary: "Top token holders and concentration metrics", read_only: true, market_data: true, example: r#"{"chain":"ethereum","token":"0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48"}"# },
    ActionSpec { group: "token", action: "balance", legacy: "token_balance", summary: "Check one wallet's balance of a specific token", read_only: true, market_data: false, example: r#"{"chain":"base","wallet":"0x...","token":"USDC"}"# },

    // ---- pool ----
    ActionSpec { group: "pool", action: "search", legacy: "search_pools", summary: "Search pools by token, chain, DEX, TVL or risk grade", read_only: true, market_data: true, example: r#"{"query":"USDC","chain":"base"}"# },
    ActionSpec { group: "pool", action: "top", legacy: "top_pools", summary: "Top liquidity pools ranked by APR or TVL", read_only: true, market_data: true, example: r#"{"chain":"base","limit":10}"# },
    ActionSpec { group: "pool", action: "details", legacy: "pool_details", summary: "Full details, APR breakdown and risk grade for one pool", read_only: true, market_data: true, example: r#"{"pool":"base:0x6c561b446416e1a00e8e93e221854d6ea4171372"}"# },
    ActionSpec { group: "pool", action: "price", legacy: "pool_price", summary: "Live on-chain spot price of a specific pool", read_only: true, market_data: true, example: r#"{"chain":"base","pool":"0x6c561b446416e1a00e8e93e221854d6ea4171372"}"# },
    ActionSpec { group: "pool", action: "compare", legacy: "compare_pools", summary: "Side-by-side comparison of multiple pools", read_only: true, market_data: true, example: r#"{"pools":["base:0x6c561b446416e1a00e8e93e221854d6ea4171372","base:0x4a7af46bc8abc00048c6c7920a1488daf568366c"]}"# },
    ActionSpec { group: "pool", action: "by_key", legacy: "pools_by_key", summary: "The figures of many pools you name in one call, and what changed since", read_only: true, market_data: true, example: r#"{"pools":["base:0x6c561b446416e1a00e8e93e221854d6ea4171372"]}"# },
    ActionSpec { group: "pool", action: "best_for", legacy: "best_pools_for", summary: "Highest APR pools that can take an amount", read_only: true, market_data: true, example: r#"{"amountUsd":1000,"chain":"base"}"# },
    ActionSpec { group: "pool", action: "where", legacy: "where_to_lp", summary: "Two tokens in, every pool that pairs them on every chain out, with an honest pick", read_only: true, market_data: true, example: r#"{"tokens":"ETH,USDC","amountUsd":1000}"# },
    ActionSpec { group: "pool", action: "range_sim", legacy: "lp_range_sim", summary: "Simulate concentrated LP range widths, IL and fee APR", read_only: true, market_data: true, example: r#"{"pool":"base:0x6c561b446416e1a00e8e93e221854d6ea4171372","amountUsd":1000}"# },
    ActionSpec { group: "pool", action: "lp_history", legacy: "lp_history", summary: "What an amount in a price range really earned over the last days, against holding", read_only: true, market_data: true, example: r#"{"pool":"base:0xd0b53d9277642d899df5c87a3966a349a798f224","amountUsd":1000,"days":7}"# },
    ActionSpec { group: "pool", action: "plan", legacy: "lp_plan", summary: "Plan a deposit into a liquidity pool with token amounts", read_only: true, market_data: true, example: r#"{"amountUsd":1000,"chain":"base"}"# },
    ActionSpec { group: "pool", action: "estimate_earnings", legacy: "estimate_lp_earnings", summary: "Estimate daily, monthly and yearly LP earnings", read_only: true, market_data: true, example: r#"{"pool":"base:0x6c561b446416e1a00e8e93e221854d6ea4171372","amountUsd":1000}"# },
    ActionSpec { group: "pool", action: "dex_summary", legacy: "dex_summary", summary: "Aggregate TVL, volume and pool counts by DEX", read_only: true, market_data: true, example: r#"{}"# },
    ActionSpec { group: "pool", action: "smart_lps", legacy: "smart_lps", summary: "Pools eligible for automated BTB LP range management", read_only: true, market_data: true, example: r#"{"chain":"base"}"# },

    // ---- yield ----
    ActionSpec { group: "yield", action: "compare", legacy: "compare_yield", summary: "Compare lending, vault, staking and RWA yields for a token", read_only: true, market_data: true, example: r#"{"token":"USDC","chain":"base"}"# },
    ActionSpec { group: "yield", action: "vaults", legacy: "find_vaults", summary: "Find standard ERC-4626 vaults of any project by coin, size, real APY and instant withdrawal", read_only: true, market_data: true, example: r#"{"chain":"base","token":"USDC","instantOnly":true}"# },
    ActionSpec { group: "yield", action: "staking", legacy: "staking_rates", summary: "Liquid staking yields across ETH, SOL and HYPE", read_only: true, market_data: true, example: r#"{}"# },
    ActionSpec { group: "yield", action: "aero_staked", legacy: "staked_yield", summary: "What LP positions staked in Aero gauges really earned over the last 30 days, per price range", read_only: true, market_data: true, example: r#"{"pool":"base:0x4a7af46bc8abc00048c6c7920a1488daf568366c","amountUsd":1000}"# },
    ActionSpec { group: "yield", action: "pendle", legacy: "pendle_markets", summary: "Pendle PT/YT fixed yield markets and implied APYs", read_only: true, market_data: true, example: r#"{"chain":"ethereum"}"# },
    ActionSpec { group: "yield", action: "options", legacy: "options_markets", summary: "Options to sell for a premium: covered calls and cash secured puts with strike, end date and indicative yearly rate", read_only: true, market_data: true, example: r#"{"underlying":"ETH","type":"call","maxDays":30}"# },
    ActionSpec { group: "yield", action: "merkl", legacy: "merkl_incentives", summary: "Active Merkl reward campaigns and extra APR", read_only: true, market_data: true, example: r#"{"chain":"base"}"# },

    // ---- lend ----
    ActionSpec { group: "lend", action: "rates", legacy: "lending_rates", summary: "Supply and borrow rates across Aave, Morpho, Compound and more", read_only: true, market_data: true, example: r#"{"token":"USDC"}"# },
    ActionSpec { group: "lend", action: "borrow_options", legacy: "borrow_options", summary: "Compare borrow rates and LTVs for a collateral/debt pair", read_only: true, market_data: true, example: r#"{"chain":"base","collateral":"WETH","borrow":"USDC"}"# },
    ActionSpec { group: "lend", action: "loan_health", legacy: "loan_health", summary: "Check a wallet's loans: Aave V3 health factor and liquidation buffer, plus its Spark, Morpho and Compound loans", read_only: true, market_data: false, example: r#"{"wallet":"0x..."}"# },
    ActionSpec { group: "lend", action: "crash_test", legacy: "crash_test", summary: "What happens to a wallet's loans when a coin falls: health after each drop and the drop that liquidates", read_only: true, market_data: false, example: r#"{"wallet":"0x...","coin":"ETH","drops":[10,20,30,50]}"# },
    ActionSpec { group: "lend", action: "loop_preview", legacy: "loop_preview", summary: "What a loop on Aave or Compound would earn or lose, where it is liquidated, all fees", read_only: true, market_data: false, example: r#"{"chain":"base","collateral":"USDC","debt":"WETH","amount":"1000","rounds":2,"ltvPct":50}"# },
    ActionSpec { group: "lend", action: "liquidations_upcoming", legacy: "liquidations_upcoming", summary: "Stressed lending markets and optional wallet liquidation risk", read_only: true, market_data: true, example: r#"{}"# },

    // ---- wallet ----
    ActionSpec { group: "wallet", action: "overview", legacy: "wallet_overview", summary: "Full wallet net worth, 24h change, blended APY, warnings and tips", read_only: true, market_data: false, example: r#"{"wallet":"0x..."}"# },
    ActionSpec { group: "wallet", action: "portfolio", legacy: "wallet_portfolio", summary: "DeFi protocol positions across chains for a wallet", read_only: true, market_data: false, example: r#"{"wallet":"0x..."}"# },
    ActionSpec { group: "wallet", action: "positions", legacy: "wallet_positions", summary: "Concentrated liquidity positions with range and unclaimed fees", read_only: true, market_data: false, example: r#"{"address":"0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045"}"# },
    ActionSpec { group: "wallet", action: "position", legacy: "position_details", summary: "One LP position live: value, range, fees, staking and what can be done with it", read_only: true, market_data: false, example: r#"{"chain":"base","wallet":"0x...","tokenId":"123"}"# },
    ActionSpec { group: "wallet", action: "aero_votes", legacy: "aero_positions", summary: "A wallet's sAERO: votes, earnings, when they can move, rewards to claim", read_only: true, market_data: false, example: r#"{"wallet":"0x..."}"# },
    ActionSpec { group: "wallet", action: "tokens", legacy: "wallet_tokens", summary: "ERC-20 and native token balances across chains", read_only: true, market_data: false, example: r#"{"wallet":"0x..."}"# },
    ActionSpec { group: "wallet", action: "activity", legacy: "wallet_activity", summary: "Recent on-chain swaps, transfers and DeFi transactions", read_only: true, market_data: false, example: r#"{"wallet":"0x...","chain":"base"}"# },
    ActionSpec { group: "wallet", action: "pnl", legacy: "wallet_pnl", summary: "Realized and unrealized wallet PnL summary", read_only: true, market_data: false, example: r#"{"wallet":"0x..."}"# },
    ActionSpec { group: "wallet", action: "options", legacy: "option_positions", summary: "Options a wallet sold or holds, with strike, end date, value and what can be redeemed", read_only: true, market_data: false, example: r#"{"wallet":"0x..."}"# },
    ActionSpec { group: "wallet", action: "approvals", legacy: "wallet_approvals", summary: "ERC-20 token approvals, dollars exposed, risk grade and revoke calldata", read_only: true, market_data: false, example: r#"{"wallet":"0x...","chain":"all"}"# },

    // ---- perps ----
    ActionSpec { group: "perps", action: "markets", legacy: "perp_markets", summary: "Live Hyperliquid perpetual markets, funding and open interest", read_only: true, market_data: true, example: r#"{}"# },
    ActionSpec { group: "perps", action: "positions", legacy: "perp_positions", summary: "Open perpetual positions and margin for a wallet", read_only: true, market_data: false, example: r#"{"wallet":"0x..."}"# },
    ActionSpec { group: "perps", action: "history", legacy: "perp_history", summary: "Perpetual trade and funding history for a wallet", read_only: true, market_data: false, example: r#"{"wallet":"0x..."}"# },
    ActionSpec { group: "perps", action: "funding_rates", legacy: "funding_rates", summary: "Normalized 8h and simple APR funding rates across venues (list or matrix)", read_only: true, market_data: true, example: r#"{"view":"list","limit":20}"# },
    ActionSpec { group: "perps", action: "funding_arb", legacy: "funding_arb", summary: "Ranked perp-vs-perp and spot-vs-perp funding arbitrage opportunities", read_only: true, market_data: true, example: r#"{"mode":"perp_vs_perp","minAprPct":10,"minOpenInterestUsd":1000000,"maxPriceGapPct":1}"# },
    ActionSpec { group: "perps", action: "funding_calc", legacy: "funding_calc", summary: "One funding pair in dollars: sizes, fees, result at rates really paid and now, liquidation prices", read_only: true, market_data: true, example: r#"{"symbol":"BTC","longVenue":"Gate","shortVenue":"Hyperliquid","amountUsd":2000,"leverage":2,"days":30}"# },
    ActionSpec { group: "perps", action: "funding_past", legacy: "funding_past", summary: "What a funding pair really paid over up to 30 days, as chart bars", read_only: true, market_data: true, example: r#"{"symbol":"BTC","longVenue":"Gate","shortVenue":"Hyperliquid","days":30}"# },
    ActionSpec { group: "perps", action: "funding_basis", legacy: "funding_basis_scan", summary: "Funding and basis arbitrage scanner with gas, impact and risk fields", read_only: true, market_data: true, example: r#"{"tradeSizeUsd":10000}"# },

    // ---- stocks ----
    ActionSpec { group: "stocks", action: "rwa_tokens", legacy: "rwa_tokens", summary: "RWA and tokenized stock catalog (CoinGecko + Coinbase) with priceSource", read_only: true, market_data: true, example: r#"{"chain":"base","limit":50}"# },
    ActionSpec { group: "stocks", action: "tokenized_stocks", legacy: "tokenized_stocks", summary: "Tokenized stocks grouped by security with issuer and network totals", read_only: true, market_data: true, example: r#"{"limit":50}"# },
    ActionSpec { group: "stocks", action: "tokens", legacy: "stock_tokens", summary: "Individual tokenized stock tokens with issuer legal entity and flags", read_only: true, market_data: true, example: r#"{"ticker":"NVDA"}"# },
    ActionSpec { group: "stocks", action: "markets", legacy: "stock_markets", summary: "Spot tokenized stock pools, top yield pools and equity perpetuals", read_only: true, market_data: true, example: r#"{"limit":50}"# },
    ActionSpec { group: "stocks", action: "venues", legacy: "stock_venues", summary: "Tokenized stock venue rankings, share and reporting coverage", read_only: true, market_data: true, example: r#"{}"# },

    // ---- scan ----
    ActionSpec { group: "market", action: "order_books", legacy: "order_book_markets", summary: "Spot order book markets of QuickX (QuickSwap) on Base: bid, ask, spread, depth and fees", read_only: true, market_data: true, example: r#"{}"# },
    ActionSpec { group: "scan", action: "price_gap", legacy: "price_gap_scan", summary: "DEX-to-DEX and cross-chain live token price gaps", read_only: true, market_data: true, example: r#"{"minGapPct":0.25,"maxTokenRisk":"medium"}"# },
    ActionSpec { group: "scan", action: "depeg", legacy: "depeg_watch", summary: "Stablecoin, LST and LRT peg deviations against target ratio", read_only: true, market_data: true, example: r#"{"minDeviationPct":0.15}"# },
    ActionSpec { group: "scan", action: "new_listings", legacy: "new_listings", summary: "Newly discovered launchpad and high-turnover DEX pools", read_only: true, market_data: true, example: r#"{"chain":"base"}"# },

    // ---- market ----
    ActionSpec { group: "market", action: "now", legacy: "market_now", summary: "What needs attention right now: lost pegs, hacks, high gas, big price gaps", read_only: true, market_data: true, example: r#"{}"# },
    ActionSpec { group: "market", action: "sentiment", legacy: "market_sentiment", summary: "Crypto Fear and Greed index and market mood", read_only: true, market_data: true, example: r#"{}"# },
    ActionSpec { group: "market", action: "prediction_markets", legacy: "prediction_markets", summary: "Active prediction markets and odds", read_only: true, market_data: true, example: r#"{}"# },
    ActionSpec { group: "market", action: "stablecoin_flows", legacy: "stablecoin_flows", summary: "Stablecoin supply and cross-chain inflows/outflows", read_only: true, market_data: true, example: r#"{}"# },
    ActionSpec { group: "market", action: "hacks", legacy: "defi_hacks", summary: "Recent DeFi exploits and security incidents", read_only: true, market_data: true, example: r#"{}"# },
    ActionSpec { group: "market", action: "chain_summary", legacy: "chain_summary", summary: "TVL, pools and protocol summary by chain", read_only: true, market_data: true, example: r#"{}"# },
    ActionSpec { group: "market", action: "protocol_tvl", legacy: "protocol_tvl", summary: "Protocol TVL rankings and chain splits", read_only: true, market_data: true, example: r#"{"query":"aave"}"# },
    ActionSpec { group: "market", action: "gas", legacy: "gas_prices", summary: "Live gas prices across EVM chains and Solana plus 24 ETH base fees", read_only: true, market_data: true, example: r#"{}"# },
    ActionSpec { group: "market", action: "list_protocols", legacy: "list_protocols", summary: "List DeFi protocols indexed by BTB", read_only: true, market_data: true, example: r#"{}"# },
    ActionSpec { group: "market", action: "get_protocol", legacy: "get_protocol", summary: "Protocol contracts, chains and metadata", read_only: true, market_data: true, example: r#"{"protocol":"aave-v3"}"# },

    // ---- contract ----
    ActionSpec { group: "contract", action: "abi", legacy: "get_abi", summary: "Fetch verified contract ABI from block explorers", read_only: true, market_data: true, example: r#"{"chain":"base","address":"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913"}"# },
    ActionSpec { group: "contract", action: "read", legacy: "read_contract", summary: "Call any read-only contract view function on-chain", read_only: true, market_data: true, example: r#"{"chain":"base","address":"0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913","function":"symbol()"}"# },
    ActionSpec { group: "contract", action: "explain_tx", legacy: "explain_tx", summary: "Decode raw transaction calldata into plain words", read_only: true, market_data: true, example: r#"{"chain":"base","to":"0x...","data":"0x..."}"# },
    ActionSpec { group: "contract", action: "safe_audit", legacy: "safe_audit", summary: "Audit a Safe multisig for owners, threshold, modules and guard", read_only: true, market_data: true, example: r#"{"chain":"ethereum","address":"0x..."}"# },
    ActionSpec { group: "contract", action: "address_screen", legacy: "address_screen", summary: "Screen an address against sanctions and risk lists", read_only: true, market_data: true, example: r#"{"address":"0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045"}"# },
    ActionSpec { group: "contract", action: "resolve_name", legacy: "resolve_name", summary: "Forward and reverse ENS name resolution", read_only: true, market_data: true, example: r#"{"name":"vitalik.eth"}"# },

    // ---- build ----
    ActionSpec { group: "build", action: "swap", legacy: "build_swap", summary: "Build an unsigned token swap transaction and sign link", read_only: true, market_data: false, example: r#"{"chain":"base","wallet":"0x...","tokenIn":"USDC","tokenOut":"WETH","amount":"100"}"# },
    ActionSpec { group: "build", action: "sell_many", legacy: "build_sell_many", summary: "Sell several tokens of one wallet or Safe at once", read_only: true, market_data: false, example: r#"{"chain":"base","wallet":"0x...","tokens":"0x...,0x...","tokenOut":"USDC"}"# },
    ActionSpec { group: "build", action: "sell_many_status", legacy: "sell_many_status", summary: "Where the orders of sell_many stand", read_only: true, market_data: false, example: r#"{"chain":"base","orders":"0x..."}"# },
    ActionSpec { group: "build", action: "quote", legacy: "quote_swap", summary: "Get a swap quote across DEX aggregators without building a tx", read_only: true, market_data: false, example: r#"{"chain":"base","tokenIn":"USDC","tokenOut":"WETH","amount":"100"}"# },
    ActionSpec { group: "build", action: "add_liquidity", legacy: "build_add_liquidity", summary: "Build an unsigned concentrated LP deposit transaction on EVM or Solana", read_only: true, market_data: false, example: r#"{"chain":"base","pool":"base:0x...","wallet":"0x...","token":"USDC","amount":"100","rangePct":10}"# },
    ActionSpec { group: "build", action: "add_liquidity_link", legacy: "add_liquidity_link", summary: "Generate a pre-filled BTB Add Liquidity web link", read_only: true, market_data: false, example: r#"{"chain":"base","pool":"0x..."}"# },
    ActionSpec { group: "build", action: "zap", legacy: "build_zap_liquidity", summary: "Build a single-token zap into an LP position", read_only: true, market_data: false, example: r#"{"chain":"base","pool":"base:0x...","wallet":"0x...","token":"USDC","amount":"100"}"# },
    ActionSpec { group: "build", action: "manage_position", legacy: "build_manage_position", summary: "Collect, remove, close, stake, unstake or claim an LP position", read_only: true, market_data: false, example: r#"{"chain":"base","wallet":"0x...","tokenId":"123","action":"remove","percent":50}"# },
    ActionSpec { group: "build", action: "auto_manage", legacy: "build_auto_manage", summary: "Start or stop auto rebalance for an LP position, or top up its BTB balance", read_only: true, market_data: false, example: r#"{"action":"start","chain":"base","wallet":"0x...","tokenId":"123","positionManager":"0x..."}"# },
    ActionSpec { group: "build", action: "lend", legacy: "build_lend", summary: "Build an unsigned supply on Aave V3 or V4, or on Kamino (solana)", read_only: true, market_data: false, example: r#"{"chain":"base","token":"USDC","wallet":"0x...","amount":"100"}"# },
    ActionSpec { group: "build", action: "borrow", legacy: "build_borrow", summary: "Build an unsigned borrow on Aave V3 or V4, or on Kamino (solana)", read_only: true, market_data: false, example: r#"{"chain":"base","token":"USDC","wallet":"0x...","amount":"100"}"# },
    ActionSpec { group: "build", action: "repay", legacy: "build_repay", summary: "Build an unsigned repay on Aave V3 or V4, or on Kamino (solana)", read_only: true, market_data: false, example: r#"{"chain":"base","token":"USDC","wallet":"0x...","amount":"100"}"# },
    ActionSpec { group: "build", action: "withdraw", legacy: "build_withdraw", summary: "Build an unsigned withdraw from Aave V3 or V4, or from Kamino (solana)", read_only: true, market_data: false, example: r#"{"chain":"base","token":"USDC","wallet":"0x...","amount":"100"}"# },
    ActionSpec { group: "build", action: "vault_deposit", legacy: "build_vault_deposit", summary: "Build an unsigned ERC-4626 / Morpho vault deposit", read_only: true, market_data: false, example: r#"{"chain":"base","vault":"0x...","wallet":"0x...","amount":"100"}"# },
    ActionSpec { group: "build", action: "vault_withdraw", legacy: "build_vault_withdraw", summary: "Build an unsigned ERC-4626 / Morpho vault withdrawal", read_only: true, market_data: false, example: r#"{"chain":"base","vault":"0x...","wallet":"0x...","amount":"max"}"# },
    ActionSpec { group: "build", action: "bridge", legacy: "build_bridge", summary: "Build an unsigned cross-chain bridge transaction", read_only: true, market_data: false, example: r#"{"fromChain":"ethereum","toChain":"base","tokenIn":"USDC","tokenOut":"USDC","amount":"100","wallet":"0x..."}"# },
    ActionSpec { group: "build", action: "bridge_and_zap", legacy: "build_bridge_and_zap", summary: "Build a cross-chain bridge followed by LP zap", read_only: true, market_data: false, example: r#"{"fromChain":"ethereum","tokenIn":"USDC","amount":"100","pool":"base:0x...","wallet":"0x..."}"# },
    ActionSpec { group: "build", action: "merkl_claim", legacy: "build_merkl_claim", summary: "Build an unsigned Merkl rewards claim transaction", read_only: true, market_data: false, example: r#"{"chain":"base","wallet":"0x..."}"# },
    ActionSpec { group: "build", action: "pump_launch", legacy: "build_pump_launch", summary: "Build a Solana Pump token launch transaction", read_only: true, market_data: false, example: r#"{"wallet":"...","name":"...","symbol":"..."}"# },
    ActionSpec { group: "build", action: "pump_claim", legacy: "build_pump_claim", summary: "Build a Solana Pump creator fee claim transaction", read_only: true, market_data: false, example: r#"{"wallet":"..."}"# },
    ActionSpec { group: "build", action: "token_launch", legacy: "build_token_launch", summary: "Build an EVM launchpad token deployment (Clanker, Zora, Flap, Pons)", read_only: true, market_data: false, example: r#"{"launchpad":"clanker","chain":"base","wallet":"0x...","name":"...","symbol":"..."}"# },
    ActionSpec { group: "build", action: "launch_claim", legacy: "build_launch_claim", summary: "Build a launchpad fee claim transaction", read_only: true, market_data: false, example: r#"{"wallet":"0x..."}"# },
    ActionSpec { group: "build", action: "aero_allocate", legacy: "build_aero_allocate", summary: "Change where an sAERO position's votes are (best split, your own split, or back to idle)", read_only: true, market_data: false, example: r#"{"wallet":"0x...","tokenId":"40"}"# },
    ActionSpec { group: "build", action: "aero_claim", legacy: "build_aero_claim", summary: "Claim sAERO voting rewards on every chain, kept or sold into one token", read_only: true, market_data: false, example: r#"{"wallet":"0x...","sellTo":"USDC"}"# },
    ActionSpec { group: "build", action: "aero_plan", legacy: "aero_allocate", summary: "Rank Aero pools by what sAERO votes would earn there, with the best split", read_only: true, market_data: false, example: r#"{"amountSaero":10000}"# },
    ActionSpec { group: "build", action: "btb", legacy: "build_btb", summary: "Build a BTB token buy or stake transaction", read_only: true, market_data: false, example: r#"{"wallet":"0x...","action":"bear_status"}"# },
    ActionSpec { group: "build", action: "btb_pair_seed", legacy: "build_btb_pair_seed", summary: "Build a BTB pair seeding transaction", read_only: true, market_data: false, example: r#"{"wallet":"0x...","token":"0x..."}"# },
    ActionSpec { group: "build", action: "send", legacy: "build_send", summary: "Send a token or the chain's coin to another address, with the recipient screened", read_only: true, market_data: false, example: r#"{"chain":"base","wallet":"0x...","token":"USDC","amount":"max","to":"0x..."}"# },
    ActionSpec { group: "build", action: "pendle", legacy: "build_pendle", summary: "Pendle fixed rate: buy a PT with any token, sell it before maturity, or redeem it after", read_only: true, market_data: false, example: r#"{"chain":"ethereum","market":"0x643c3a3ba7af0151ad7e1ab5873a32aa197fd0a2","token":"USDe","amount":"1000","wallet":"0x..."}"# },
    ActionSpec { group: "build", action: "option", legacy: "build_option", summary: "Redeem a covered call or cash secured put on Base after it ended", read_only: true, market_data: false, example: r#"{"wallet":"0x...","option":"0x...","action":"redeem"}"# },
    ActionSpec { group: "build", action: "morpho_loan", legacy: "build_morpho_loan", summary: "One move of a Morpho Blue loan: supply collateral, borrow, repay or withdraw", read_only: true, market_data: false, example: r#"{"chain":"base","wallet":"0x...","marketId":"0x...","action":"supply","amount":"100"}"# },
    ActionSpec { group: "build", action: "bundle", legacy: "build_bundle", summary: "Several build actions as one dry run and one sign link; recipes: rebalance, exit, compound, increase (add to a position), zap_and_stake, claim_and_send, split (one amount over several pools), loop_open and loop_close (borrow, swap and lend again on Aave or Compound), pt_loop_open and pt_loop_close (the same with a Pendle PT on Morpho); or a plan of several (steps)", read_only: true, market_data: false, example: r#"{"chain":"base","wallet":"0x...","recipe":"rebalance","tokenId":"123","rangePct":5}"# },
    ActionSpec { group: "build", action: "revoke", legacy: "build_revoke", summary: "Revoke many token approvals on one chain with one signature, Safe too", read_only: true, market_data: false, example: r#"{"chain":"base","wallet":"0x...","all":true}"# },
    ActionSpec { group: "build", action: "tx", legacy: "build_tx", summary: "Build any unsigned contract call or revoke transaction with sign link", read_only: true, market_data: false, example: r#"{"chain":"base","wallet":"0x...","address":"0x...","function":"approve(address,uint256)","args":["0x...","0"]}"# },

    // ---- tx ----
    ActionSpec { group: "tx", action: "status", legacy: "tx_status", summary: "Check confirmation status of an EVM or Solana transaction hash", read_only: true, market_data: false, example: r#"{"chain":"base","hash":"0x..."}"# },
    ActionSpec { group: "tx", action: "safe_queue", legacy: "safe_queue", summary: "Transactions waiting for signatures in a Safe, or in the Safes of an owner", read_only: true, market_data: false, example: r#"{"wallet":"0x..."}"# },
    ActionSpec { group: "tx", action: "sign_status", legacy: "sign_status", summary: "Check status of a BTB sign link token", read_only: true, market_data: false, example: r#"{"signLink":"https://..."}"# },
    ActionSpec { group: "tx", action: "bridge_status", legacy: "bridge_status", summary: "Track cross-chain bridge transaction status", read_only: true, market_data: false, example: r#"{"hash":"0x..."}"# },

    // ---- btb ----
    ActionSpec { group: "btb", action: "rewards", legacy: "btb_rewards", summary: "BTB weekly Friday rewards pot, schedule and wallet share", read_only: true, market_data: true, example: r#"{}"# },
    ActionSpec { group: "btb", action: "pairs", legacy: "btb_pairs", summary: "BTB token liquidity pairs across chains", read_only: true, market_data: true, example: r#"{}"# },

    // ---- manage (writes state, readOnlyHint: false) ----
    ActionSpec { group: "manage", action: "create_alert", legacy: "create_alert", summary: "Create an alert for a price, a pool APR, APR spikes across pools or an LP range, told in Telegram or by webhook", read_only: false, market_data: false, example: r#"{"kind":"price_above","chain":"base","token":"0x...","threshold":2,"webhookUrl":"https://..."}"# },
    ActionSpec { group: "manage", action: "list_alerts", legacy: "list_alerts", summary: "List active alerts for a wallet", read_only: false, market_data: false, example: r#"{"wallet":"0x..."}"# },
    ActionSpec { group: "manage", action: "delete_alert", legacy: "delete_alert", summary: "Delete an existing alert by ID", read_only: false, market_data: false, example: r#"{"id":"...","manageKey":"..."}"# },
    ActionSpec { group: "manage", action: "create_webhook", legacy: "create_webhook", summary: "Get prices, rates, yields, pools or funding sent to your server each time they change (needs your key)", read_only: false, market_data: false, example: r#"{"tool":"token/onchain_price","args":{"chain":"base","token":"WETH"},"url":"https://..."}"# },
    ActionSpec { group: "manage", action: "list_webhooks", legacy: "list_webhooks", summary: "Your data webhooks, whether they arrive, and every call that can be watched (needs your key)", read_only: false, market_data: false, example: r#"{}"# },
    ActionSpec { group: "manage", action: "delete_webhook", legacy: "delete_webhook", summary: "Delete one of your data webhooks (needs your key)", read_only: false, market_data: false, example: r#"{"id":"wh_..."}"# },
    ActionSpec { group: "manage", action: "connect_telegram", legacy: "connect_telegram", summary: "Get alerts in Telegram: a one time link to BTB's bot, and whether Start was pressed", read_only: false, market_data: false, example: r#"{}"# },
    ActionSpec { group: "manage", action: "disconnect_telegram", legacy: "disconnect_telegram", summary: "Stop alerts in Telegram and delete the chat from BTB's records", read_only: false, market_data: false, example: r#"{"telegramKey":"tk_..."}"# },
    ActionSpec { group: "manage", action: "auto_manage_setup", legacy: "auto_manage_setup", summary: "Configure automated LP range management for a wallet", read_only: false, market_data: false, example: r#"{"chain":"base"}"# },
    ActionSpec { group: "manage", action: "auto_manage_status", legacy: "auto_manage_status", summary: "Check automated LP management status for a wallet", read_only: false, market_data: false, example: r#"{"address":"0x..."}"# },
    ActionSpec { group: "manage", action: "follow_pools", legacy: "follow_pools", summary: "Follow pools with your account (needs your key)", read_only: false, market_data: false, example: r#"{"pools":["base:0x6c561b446416e1a00e8e93e221854d6ea4171372"]}"# },
    ActionSpec { group: "manage", action: "unfollow_pools", legacy: "unfollow_pools", summary: "Stop following pools (needs your key)", read_only: false, market_data: false, example: r#"{"pools":["base:0x6c561b446416e1a00e8e93e221854d6ea4171372"]}"# },
    ActionSpec { group: "manage", action: "followed_pools", legacy: "followed_pools", summary: "Pools your account follows, their figures now and what changed (needs your key)", read_only: false, market_data: false, example: r#"{}"# },
    ActionSpec { group: "manage", action: "mining", legacy: "btb_mining", summary: "Play BTB Mining, the free daily game that earns a share of Friday's BTB: see the day, check in, call the market, open the chest, level up", read_only: false, market_data: false, example: r#"{"wallet":"0x...","do":"status"}"# },
];

static LEGACY_DEF_MAP: LazyLock<HashMap<String, Value>> = LazyLock::new(|| {
    tools::legacy_definitions()
        .into_iter()
        .filter_map(|d| {
            let n = d["name"].as_str()?.to_string();
            Some((n, d))
        })
        .collect()
});

pub fn is_group(name: &str) -> bool {
    GROUPS.iter().any(|g| g.name == name)
}

pub fn is_meta(name: &str) -> bool {
    name == "find_tool"
}

pub fn find_action(group: &str, action: &str) -> Option<&'static ActionSpec> {
    ACTIONS.iter().find(|a| a.group == group && a.action == action)
}

pub fn find_by_legacy(legacy: &str) -> Option<&'static ActionSpec> {
    ACTIONS.iter().find(|a| a.legacy == legacy)
}

pub fn group_actions(group: &str) -> Vec<&'static ActionSpec> {
    ACTIONS.iter().filter(|a| a.group == group).collect()
}

pub fn legacy_schema(legacy: &str) -> Value {
    LEGACY_DEF_MAP
        .get(legacy)
        .map(|d| d["inputSchema"].clone())
        .unwrap_or_else(|| json!({ "type": "object", "properties": {} }))
}

fn legacy_description(legacy: &str) -> String {
    LEGACY_DEF_MAP
        .get(legacy)
        .and_then(|d| d["description"].as_str())
        .unwrap_or("")
        .to_string()
}

/// Build the compact grouped tool definition for one group (action names on one short line to keep tools/list compact).
pub fn group_tool_def(g: &GroupSpec) -> Value {
    let acts = group_actions(g.name);
    let enum_vals: Vec<&str> = acts.iter().map(|a| a.action).collect();
    let desc = format!(
        "{} Actions: {}. Call with action only or schema:true for full schema.",
        g.summary,
        enum_vals.join(", ")
    );
    let annotations = if g.read_only {
        json!({ "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": true })
    } else {
        json!({ "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": true })
    };
    json!({
        "name": g.name,
        "title": g.title,
        "description": desc,
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": { "type": "string", "enum": enum_vals },
                "args": { "type": "object" },
                "schema": { "type": "boolean" }
            },
            "required": ["action"],
            "additionalProperties": true
        },
        "annotations": annotations,
    })
}

pub fn find_tool_def() -> Value {
    json!({
        "name": "find_tool",
        "title": "Search BTB actions and inspect full schemas",
        "description": "Search BTB actions by plain words (for example \"revoke an approval\", \"funding arb\", \"swap on base\"). Returns matching group, action, summary, REST path and full JSON argument schema.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "Plain words describing what you want to do." },
                "group": { "type": "string", "description": "Optional group name filter (token, pool, yield, lend, wallet, perps, stocks, scan, market, contract, build, tx, btb, manage)." },
                "limit": { "type": "integer", "minimum": 1, "maximum": 25, "description": "Max matches to return. Default 6." }
            },
            "required": ["query"]
        },
        "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false }
    })
}

/// The unified MCP `tools/list` catalog: grouped tools + `find_tool`.
pub fn grouped_definitions() -> Vec<Value> {
    let mut out: Vec<Value> = GROUPS.iter().map(group_tool_def).collect();
    out.push(find_tool_def());
    out
}

/// Filtered grouped definitions for `/mcp/data` (read-only public market data groups only, actions filtered to `market_data: true`).
pub fn market_data_definitions() -> Vec<Value> {
    let mut out = Vec::new();
    for g in GROUPS {
        if !g.read_only {
            continue;
        }
        let acts: Vec<&ActionSpec> = ACTIONS.iter().filter(|a| a.group == g.name && a.market_data).collect();
        if acts.is_empty() {
            continue;
        }
        let enum_vals: Vec<&str> = acts.iter().map(|a| a.action).collect();
        let desc = format!("{} Market data only. Actions: {}.", g.summary, enum_vals.join(", "));
        out.push(json!({
            "name": g.name,
            "title": g.title,
            "description": desc,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": enum_vals },
                    "args": { "type": "object" },
                    "schema": { "type": "boolean" }
                },
                "required": ["action"],
                "additionalProperties": true
            },
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": true }
        }));
    }
    out.push(find_tool_def());
    out
}

/// Check whether a tool call (grouped or legacy) is allowed on `/mcp/data`.
pub fn is_market_data_allowed(name: &str, args: Option<&Map<String, Value>>) -> bool {
    if name == "find_tool" {
        return true;
    }
    if is_group(name) {
        if let Some(act) = args.and_then(|m| m.get("action")).and_then(|v| v.as_str()) {
            return find_action(name, act).is_some_and(|a| a.market_data);
        }
        return ACTIONS.iter().any(|a| a.group == name && a.market_data);
    }
    find_by_legacy(name).is_some_and(|a| a.market_data)
}

/// Execute `find_tool`.
pub fn run_find_tool(a: &Map<String, Value>) -> Result<Value, ToolError> {
    let q = a.get("query").and_then(|v| v.as_str()).unwrap_or("").trim().to_lowercase();
    let group_filter = a.get("group").and_then(|v| v.as_str()).map(|s| s.trim().to_lowercase());
    let limit = a.get("limit").and_then(|v| v.as_u64()).unwrap_or(6).clamp(1, 25) as usize;

    let terms: Vec<&str> = q
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|t| t.len() >= 2)
        .collect();

    let mut scored: Vec<(i32, &ActionSpec)> = Vec::new();
    for spec in ACTIONS {
        if group_filter.as_ref().is_some_and(|g| !g.is_empty() && spec.group != g.as_str()) {
            continue;
        }
        if terms.is_empty() {
            scored.push((1, spec));
            continue;
        }
        let schema = legacy_schema(spec.legacy);
        let desc = legacy_description(spec.legacy).to_lowercase();
        let schema_str = schema.to_string().to_lowercase();
        let mut score = 0i32;
        let query_joined = terms.join("_");
        if spec.action == query_joined {
            score += 12;
        }
        for t in &terms {
            if spec.action.split('_').any(|part| part == *t) {
                score += 8;
            } else if spec.action.contains(t) || spec.legacy.contains(t) {
                score += 5;
            }
            if spec.group.contains(t) {
                score += 4;
            }
            if spec.summary.to_lowercase().contains(t) {
                score += 5;
            }
            if desc.contains(t) {
                score += 2;
            }
            if schema_str.contains(t) {
                score += 1;
            }
        }
        if spec.action.ends_with("_link") && !terms.iter().any(|t| *t == "link" || *t == "url") {
            score -= 4;
        }
        if score > 0 {
            scored.push((score, spec));
        }
    }
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.action.len().cmp(&b.1.action.len()))
            .then_with(|| a.1.group.cmp(b.1.group))
            .then_with(|| a.1.action.cmp(b.1.action))
    });

    let matches: Vec<Value> = scored
        .into_iter()
        .take(limit)
        .map(|(_, spec)| {
            let ex: Value = serde_json::from_str(spec.example).unwrap_or_else(|_| json!({}));
            json!({
                "group": spec.group,
                "action": spec.action,
                "summary": spec.summary,
                "readOnly": spec.read_only,
                "restEndpoint": format!("/api/v1/{}/{}", spec.group, spec.action),
                "mcpCall": { "name": spec.group, "arguments": { "action": spec.action, "args": ex } },
                "inputSchema": legacy_schema(spec.legacy),
                "legacyTool": spec.legacy,
            })
        })
        .collect();

    Ok(json!({
        "query": q,
        "matched": matches.len(),
        "matches": matches,
    }))
}

/// Merge `args` sub-object and any flattened top-level keys (excluding `action` and `schema`).
/// If top-level `args` is a JSON array (e.g. Solidity function args for `build/tx`), keep it as `"args"`.
pub fn flatten_group_args(raw: &Map<String, Value>) -> Map<String, Value> {
    let mut merged = Map::new();
    let args_was_object = if let Some(sub) = raw.get("args").and_then(|v| v.as_object()) {
        for (k, v) in sub {
            merged.insert(k.clone(), v.clone());
        }
        true
    } else {
        false
    };
    for (k, v) in raw {
        if k != "action" && k != "schema" && !(k == "args" && args_was_object) {
            merged.insert(k.clone(), v.clone());
        }
    }
    merged
}

/// Whether arguments name only what the action takes and leave out nothing it requires (a wallet may be missing: Ask fills
/// it in). The error lists what is wrong. Used by the tests that keep examples and Ask's skills true.
#[cfg(test)]
pub fn check_args(spec: &ActionSpec, args: &Map<String, Value>) -> Result<(), String> {
    let schema = legacy_schema(spec.legacy);
    let props = schema["properties"].as_object().cloned().unwrap_or_default();
    let unknown: Vec<&String> = args.keys().filter(|k| !props.contains_key(*k)).collect();
    let missing: Vec<&str> = schema["required"].as_array().into_iter().flatten().filter_map(|r| r.as_str()).filter(|r| *r != "wallet" && !args.contains_key(*r)).collect();
    if unknown.is_empty() && missing.is_empty() { Ok(()) } else { Err(format!("{} {}: unknown {unknown:?}, missing {missing:?}", spec.group, spec.action)) }
}

/// One line with everything an action takes: `*` marks what it needs, choices are listed.
pub fn args_line(spec: &ActionSpec) -> String {
    let schema = legacy_schema(spec.legacy);
    let required: Vec<&str> = schema["required"].as_array().into_iter().flatten().filter_map(|r| r.as_str()).collect();
    let list: Vec<String> = schema["properties"].as_object().into_iter().flatten().map(|(k, v)| {
        let star = if required.contains(&k.as_str()) { "*" } else { "" };
        let of = v["enum"].as_array().map(|e| format!("={}", e.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("|"))).unwrap_or_default();
        format!("{k}{star}{of}")
    }).collect();
    format!("{} {}: {}", spec.group, spec.action, if list.is_empty() { "no arguments".into() } else { list.join(", ") })
}

/// Return an action's full schema and example without executing it.
pub fn action_schema_response(spec: &ActionSpec) -> Value {
    let ex: Value = serde_json::from_str(spec.example).unwrap_or_else(|_| json!({}));
    json!({
        "group": spec.group,
        "action": spec.action,
        "summary": spec.summary,
        "readOnly": spec.read_only,
        "restEndpoint": format!("/api/v1/{}/{}", spec.group, spec.action),
        "inputSchema": legacy_schema(spec.legacy),
        "example": { "action": spec.action, "args": ex },
        "legacyTool": spec.legacy,
    })
}

/// Map a tool registry group + read_only flag to its BTB Mining quest track (`"defi"`, `"markets"`, `"yield"` or `"portfolio"`).
pub fn track_of(group: &str, read_only: bool) -> &'static str {
    if !read_only {
        return "defi";
    }
    match group {
        "build" | "manage" | "tx" => "defi",
        // Not a quest: the rewards page itself reads these.
        "btb" | "contract" => "none",
        "psx" | "stocks" | "token" | "price" | "funding" | "options" | "market" | "ask" => "markets",
        "wallet" | "portfolio" | "scan" | "pool" | "pools" => "portfolio",
        "yield" | "lend" | "sim" | "plan" | "smart_lps" => "yield",
        _ => "markets",
    }
}

/// Dispatch a grouped tool call (`token`, `pool`, ..., `manage`) or `find_tool`.
pub async fn dispatch_grouped(name: &str, raw_args: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    if name == "find_tool" {
        return run_find_tool(raw_args);
    }
    let action = raw_args
        .get("action")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            let valid: Vec<&str> = group_actions(name).into_iter().map(|a| a.action).collect();
            ToolError(format!("action is required for {name}. Valid actions: {}", valid.join(", ")))
        })?;
    let Some(spec) = find_action(name, action) else {
        let valid: Vec<&str> = group_actions(name).into_iter().map(|a| a.action).collect();
        return Err(ToolError(format!("Unknown action \"{action}\" for group \"{name}\". Valid actions: {}", valid.join(", "))));
    };
    let merged = flatten_group_args(raw_args);
    let want_schema = raw_args.get("schema").and_then(|v| v.as_bool()) == Some(true);
    let schema = legacy_schema(spec.legacy);
    let has_required = schema["required"].as_array().is_some_and(|r| !r.is_empty());
    if want_schema || (merged.is_empty() && has_required) {
        return Ok(action_schema_response(spec));
    }
    let r = tools::call_legacy(spec.legacy, &merged, ctx).await;
    if let Ok(v) = &r {
        crate::rewards::track_tool_call(spec.legacy, track_of(spec.group, spec.read_only), &merged, v);
    }
    r
}

/// Resolve an MCP or REST tool call that may be either a grouped tool, `find_tool`, or a legacy tool name.
/// Returns `(resolved_legacy_name_if_legacy, result)`.
pub fn is_valid_tool_or_group(name: &str) -> bool {
    is_meta(name) || is_group(name) || find_by_legacy(name).is_some()
}

/// Verify registry integrity (used by unit tests).
#[cfg(test)]
pub fn audit_unmapped() -> (Vec<String>, Vec<String>) {
    let mapped: HashSet<&str> = ACTIONS.iter().map(|a| a.legacy).collect();
    let legacy_defs = tools::legacy_definitions();
    let defined: HashSet<String> = legacy_defs.iter().filter_map(|d| d["name"].as_str().map(String::from)).collect();
    let unmapped: Vec<String> = defined.iter().filter(|n| !mapped.contains(n.as_str())).cloned().collect();
    let missing_def: Vec<String> = mapped.iter().filter(|n| !defined.contains(**n)).map(|s| s.to_string()).collect();
    (unmapped, missing_def)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_example_fits_its_schema() {
        let mut bad = Vec::new();
        for a in ACTIONS {
            let ex: Map<String, Value> = serde_json::from_str(a.example).expect(a.action);
            if let Err(e) = check_args(a, &ex) {
                bad.push(e);
            }
        }
        assert!(bad.is_empty(), "examples that would fail:\n{}", bad.join("\n"));
    }

    #[test]
    fn other_argument_names_reach_the_tool() {
        let m = |v: Value| v.as_object().unwrap().clone();
        let q = crate::tools::normalize("quote_swap", &m(json!({ "chainId": 8453, "fromToken": "ETH", "toToken": "USDC", "amountIn": "0.1 ETH" })));
        assert_eq!((q["chain"].as_str(), q["tokenIn"].as_str(), q["tokenOut"].as_str(), q["amount"].as_str()), (Some("8453"), Some("ETH"), Some("USDC"), Some("0.1")));
        assert_eq!(crate::tools::normalize("pool_details", &m(json!({ "id": "base:0x1" })))["pool"], "base:0x1");
    }

    #[test]
    fn every_action_has_schema_summary_and_unique_legacy_name() {
        let mut seen_legacy = HashSet::new();
        let mut seen_pair = HashSet::new();
        for a in ACTIONS {
            assert!(!a.summary.is_empty(), "{}.{} missing summary", a.group, a.action);
            assert!(is_group(a.group), "unknown group {}", a.group);
            assert!(seen_legacy.insert(a.legacy), "duplicate legacy tool {}", a.legacy);
            assert!(seen_pair.insert((a.group, a.action)), "duplicate group/action {}.{}", a.group, a.action);
            let sch = legacy_schema(a.legacy);
            assert_eq!(sch["type"], "object", "missing object schema for {}", a.legacy);
            let _: Value = serde_json::from_str(a.example).unwrap_or_else(|e| panic!("bad example JSON for {}.{}: {e}", a.group, a.action));
        }
        let (unmapped, missing) = audit_unmapped();
        assert!(unmapped.is_empty(), "unmapped legacy tools: {unmapped:?}");
        assert!(missing.is_empty(), "registry entries missing from tools.rs: {missing:?}");
    }

    #[test]
    fn read_and_write_groups_stay_separate() {
        for g in GROUPS {
            let def = group_tool_def(g);
            assert_eq!(def["annotations"]["readOnlyHint"], g.read_only, "group {} readOnlyHint mismatch", g.name);
            for a in group_actions(g.name) {
                assert_eq!(a.read_only, g.read_only, "action {}.{} read_only disagrees with group {}", a.group, a.action, g.name);
            }
        }
    }

    #[test]
    fn tools_list_stays_under_12kb() {
        let payload = json!({ "tools": grouped_definitions() }).to_string();
        let bytes = payload.len();
        let est_tokens = bytes / 4;
        assert!(bytes <= 12_288, "tools/list grew to {bytes} bytes (~{est_tokens} tokens), must stay <= 12,288 bytes (~3,000 tokens)");
    }

    #[test]
    fn find_tool_matches_plain_words() {
        let mut a = Map::new();
        a.insert("query".into(), json!("revoke an approval"));
        let res = run_find_tool(&a).ok().unwrap();
        let first = &res["matches"][0];
        assert_eq!(first["group"], "build");
        assert_eq!(first["action"], "revoke");
        assert!(res["matches"].as_array().unwrap().iter().any(|m| m["group"] == "wallet" && m["action"] == "approvals"), "the list to choose from");
        assert!(first["inputSchema"]["properties"].is_object());
        assert!(first.get("legacyNotice").is_none());

        let mut b = Map::new();
        b.insert("query".into(), json!("add liquidity solana"));
        let res2 = run_find_tool(&b).ok().unwrap();
        let ms = res2["matches"].as_array().unwrap();
        let pos_add = ms.iter().position(|m| m["group"] == "build" && m["action"] == "add_liquidity").expect("build.add_liquidity present");
        let pos_link = ms.iter().position(|m| m["group"] == "build" && m["action"] == "add_liquidity_link");
        assert!(pos_link.is_none_or(|l| pos_add < l), "build.add_liquidity must rank above build.add_liquidity_link");
    }
}
