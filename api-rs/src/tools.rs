//! The tools this server answers so far, with the same names, arguments and answers as the TypeScript connector
//! (src/lib/mcp/server.ts). Everything else stays on the TypeScript connector until it is moved here.

use crate::pools::{
    addable, brief, chain_id_of, chain_key, chain_slug, fee_pct, find_pool, headline_apr, js_round, median, mint_dex, num, opt_num as jnum,
    pool_key, pool_link, pool_risk, pool_risk_ref, pool_risk_with, round2, scan_link, search, Pool, Risk, TokenGrade, LETTERS,
};
use crate::snapshot::Snapshot;
use serde_json::{json, Map, Value};

pub struct ToolError(pub String);

pub fn bad(msg: impl Into<String>) -> ToolError {
    ToolError(format!("Input validation error: {}", msg.into()))
}

const CHAIN_DESC: &str = "Chain name or id, e.g. \"base\", \"ethereum\", \"bnb\", \"robinhood\", 8453. Omit for all chains.";
const RISK_DESC: &str = "Worst risk grade to include (A safest). Default: all.";

/// Unified MCP tools/list entries: grouped tools plus find_tool (memoized once).
pub fn definitions() -> Vec<Value> {
    static DEFS: std::sync::OnceLock<Vec<Value>> = std::sync::OnceLock::new();
    DEFS.get_or_init(crate::registry_tools::grouped_definitions).clone()
}

/// Legacy per-action tool definitions (kept for schema lookup by registry_tools and compatibility).
pub fn legacy_definitions() -> Vec<Value> {
    static LEGACY: std::sync::OnceLock<Vec<Value>> = std::sync::OnceLock::new();
    LEGACY.get_or_init(build_definitions).clone()
}

fn build_definitions() -> Vec<Value> {
    let read = json!({ "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": true });
    let mut more = crate::registry::definitions(&read);
    more.extend(crate::vaults::definitions(&read));
    more.extend(crate::lite::definitions(&read));
    more.extend(crate::security::definitions(&read));
    more.extend(crate::intel::definitions(&read));
    more.extend(crate::screen::definitions(&read));
    more.extend(crate::rates::definitions(&read));
    more.extend(crate::txstatus::definitions(&read));
    more.push(crate::safequeue::definition(&read));
    more.extend(crate::swap::definitions(&read));
    more.extend(crate::signlink::definitions(&read));
    more.extend(crate::builders::definitions());
    {
        let w = json!({ "readOnlyHint": true, "destructiveHint": false, "idempotentHint": false, "openWorldHint": true });
        more.extend(crate::autotools::definitions(&read, &w));
        more.push(crate::autostart::definition(&w));
        more.extend(crate::sellmany::definitions(&read, &w));
        more.extend(crate::send::definitions(&w));
        more.push(crate::revoke::definition(&w));
        more.extend(crate::bundle::definitions(&w));
        more.extend(crate::positions::manage::definitions(&read, &w));
        more.extend(crate::aero::manage::definitions(&read, &w));
    }
    more.extend(crate::portfolio::definitions(&read));
    more.extend(crate::overview::definitions(&read));
    more.extend(crate::rwa::definitions(&read));
    more.extend(crate::funding::definitions(&read));
    more.extend(crate::scanners::definitions(&read));
    more.extend(crate::stocktracker::definitions(&read));
    let write = json!({ "readOnlyHint": true, "destructiveHint": false, "idempotentHint": false, "openWorldHint": true });
    more.extend(crate::contracts::definitions(&read, &write));
    more.extend(crate::merkl::definitions(&read, &write));
    more.extend(crate::lend::definitions(&read, &write));
    more.push(crate::loop_preview::definition(&read));
    more.push(crate::pendle::definition(&read));
    more.push(crate::pendle_build::definition(&write));
    more.extend(crate::options::definitions(&read, &write));
    more.push(crate::pt_loop::definition(&write));
    more.push(crate::aero::definition(&read));
    more.push(crate::aero::build_definition());
    more.push(crate::aerostaked::definition(&read));
    more.push(crate::pairwhere::definition(&read));
    more.extend(crate::prices::definitions(&read));
    more.extend(crate::worldprice::definitions(&read));
    more.extend(crate::assets::definitions(&read));
    more.extend(crate::btbpairs::definitions());
    more.extend(crate::quickx::definitions(&read));
    more.push(crate::activity::definition(&read));
    more.extend(crate::alerts::definitions(&read, &write));
    more.extend(crate::webhooks::definitions(&read, &write));
    more.extend(crate::follow::definitions(&read));
    more.extend(crate::telegram::definitions(&write));
    more.push(crate::pnl::definition(&read));
    more.push(json!({ "name": "btb_rewards", "title": "BTB Friday rewards",
        "description": "BTB's weekly payout: this week's pot (BTB and USD), when it pays (Friday 00:00 UTC), how it works, and past weeks; with a wallet, its XP this week, live share, estimated BTB, and shares waiting to be claimed.",
        "inputSchema": { "type": "object", "properties": { "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$" } } }, "annotations": read.clone() }));
    more.push(crate::rewards::mining_definition());
    more.push(json!({ "name": "lp_range_sim", "title": "Compare LP range widths",
        "description": "For one pool, what different range widths would do over a period: fee APR, time in range, expected rebalances, impermanent loss at a typical move and at -50% to +50%, and the net against holding. Answers \"should I use ±2% or ±20%\" and \"how much impermanent loss would I take\". An estimate from the pool's measured data. For the biggest pools it also carries what really happened over the last 30 days: measured (each range with earnedUsd, priceMovesUsd and vsHoldUsd for your amount) and priceHistory (how the price moved).",
        "inputSchema": { "type": "object", "properties": {
            "pool": { "type": "string", "description": "Pool key from top_pools or search_pools (\"base:0x...\")." }, "chain": { "type": "string" },
            "amountUsd": { "type": "number", "description": "Default 1000." }, "days": { "type": "number", "description": "Default 30." },
            "rangesPct": { "type": "array", "items": { "type": "number" }, "description": "Half widths in %, e.g. [2, 5, 20]; 1000 for full range. Default [2, 5, 10, 20, 50, full]." }
        }, "required": ["pool"] }, "annotations": read.clone() }));
    more.push(crate::lphistory::definition(&read));
    more.push(json!({
        "name": "build_pump_claim",
        "title": "Claim Pump creator fees (ready to sign)",
        "description": "For a Pump coin creator's Solana wallet: one unsigned transaction that claims every creator fee waiting for it, from the bonding curve and from PumpSwap (as SOL; kept as wrapped SOL only when the wallet already has a wrapped SOL account), plus its share of coins with a fee split (four per transaction, the biggest first, with what is left reported), with the amount, a dry run on Solana, and the transaction to sign. Free: BTB takes no fee on claims. The transaction expires about a minute after it is built. wallet_portfolio shows the fees before claiming.",
        "inputSchema": { "type": "object", "properties": { "wallet": { "type": "string", "pattern": "^[1-9A-HJ-NP-Za-km-z]{32,44}$", "description": "The creator's Solana address." } }, "required": ["wallet"] },
        "annotations": read,
    }));
    more.push(json!({
        "name": "build_pump_launch",
        "title": "Launch a Pump coin (ready to sign)",
        "description": "Launch a new coin on Pump (Solana) from the creator's wallet: one transaction that creates the coin, sets the creator-fee split (BTB keeps a share of creator fees on coins launched through BTB; the creator gets the rest), and optionally makes the creator's first buy in the same transaction so nobody can buy before them. Returns the new mint address, the split, a dry run on Solana and the transaction, already signed by the new coin's mint key; the creator's wallet signs as fee payer and must send it within about a minute without changing the blockhash. Send the coin's picture (imageUrl or imageBase64), description and optional links, and BTB pins them to IPFS; or pass metadataUri if you host it yourself. No picture to send (for example one drawn in the chat, which a tool call cannot carry)? Leave it out and BTB makes a simple logo from the ticker. Cost: about 0.02 to 0.03 SOL plus the first buy. Most new coins lose almost all their value.",
        "inputSchema": { "type": "object", "properties": {
            "wallet": { "type": "string", "pattern": "^[1-9A-HJ-NP-Za-km-z]{32,44}$", "description": "The creator's Solana address: pays, signs and receives the creator's fee share." },
            "name": { "type": "string", "minLength": 1, "maxLength": 32, "description": "Coin name, up to 32 characters." },
            "symbol": { "type": "string", "minLength": 1, "maxLength": 10, "description": "Ticker, up to 10 characters, without the $." },
            "description": { "type": "string", "maxLength": 500, "description": "What the coin is about, shown on Pump." },
            "imageUrl": { "type": "string", "description": "https or ipfs link to the coin's picture." },
            "imageBase64": { "type": "string", "description": "Or the picture itself: PNG, JPEG, GIF or WebP, up to 1000 KB, base64 (a data: URL works)." },
            "twitter": { "type": "string", "description": "Optional https link." },
            "telegram": { "type": "string", "description": "Optional https link." },
            "website": { "type": "string", "description": "Optional https link." },
            "metadataUri": { "type": "string", "maxLength": 200, "description": "Only if you host the metadata JSON yourself (https or ipfs). Otherwise leave it out and BTB pins it from the fields above." },
            "devBuySol": { "type": "number", "minimum": 0, "maximum": 85, "description": "SOL to spend on the creator's first buy, in the same transaction. Default 0." },
            "mint": { "type": "string", "description": "Optional: the address of a fresh key you made for the coin's mint. The transaction then comes back unsigned by it: have the wallet sign first, then add the mint key's signature and send. Leave out and BTB makes and signs with a one-time mint key (some wallets, Phantom included, warn about a transaction another key signed first)." }
        }, "required": ["wallet", "name", "symbol"] },
        "annotations": read,
    }));
    more.push(json!({
        "name": "build_token_launch",
        "title": "Launch a coin on an EVM launchpad (ready to sign)",
        "description": "Launch a new coin from the creator's wallet on an EVM launchpad, with BTB's share of fees built in where the launchpad allows it. launchpad: clanker (Base, BNB Chain, Robinhood Chain or Monad; Uniswap v4 pool with a 1-10% buy/sell tax; BTB is the integrator and keeps a share of the creator's part of the tax; claim with build_launch_claim), zora (Base; 1% pool fee, creator 0.5% of each trade, BTB 0.2% as platform referrer, paid automatically), pons (Robinhood Chain bonding curve, 0.0005 ETH launch fee, optional extra creator tax up to 10%; Pons pays creator fees to one address so BTB takes no share; optional first buy in the same transaction), flap (BNB Chain bonding curve tax token, 1-10% tax paid to the creator; BTB is the commission receiver; optional first buy). Send the picture (imageUrl or imageBase64), description and links; BTB pins them. No picture to send (for example one drawn in the chat, which a tool call cannot carry)? Leave both out and BTB makes a simple logo from the ticker. Returns the coin address, the fee split, a dry run, the transaction and a sign link. Pump on Solana is build_pump_launch. Most new coins lose almost all their value.",
        "inputSchema": { "type": "object", "properties": {
            "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$", "description": "The creator's EVM address: pays, signs and receives the creator's fees." },
            "launchpad": { "type": "string", "enum": ["clanker", "zora", "pons", "flap"] },
            "chain": { "type": "string", "description": "Clanker only: base (default), bsc, robinhood or monad. The others have one chain each." },
            "name": { "type": "string", "minLength": 1, "maxLength": 32 },
            "symbol": { "type": "string", "minLength": 1, "maxLength": 10, "description": "Ticker without the $." },
            "description": { "type": "string", "maxLength": 500 },
            "imageUrl": { "type": "string", "description": "https or ipfs link to the coin's picture." },
            "imageBase64": { "type": "string", "description": "Or the picture itself: PNG, JPEG, GIF or WebP, up to 1000 KB, base64." },
            "twitter": { "type": "string" }, "telegram": { "type": "string" }, "website": { "type": "string" },
            "taxPct": { "type": "number", "minimum": 0, "maximum": 10, "description": "clanker and flap: buy/sell tax in percent, 1 to 10 (default 3). pons: extra creator tax, 0 to 10 (default 0). Ignored for zora." },
            "devBuy": { "type": "number", "minimum": 0, "maximum": 10, "description": "pons and flap: native coin (ETH or BNB) for the creator's first buy in the same transaction. Default 0." }
        }, "required": ["wallet", "launchpad", "name", "symbol"] },
        "annotations": read,
    }));
    more.push(json!({
        "name": "build_launch_claim",
        "title": "Claim launchpad creator fees (ready to sign)",
        "description": "List every coin a wallet launched on Pons (fees earned, claimed and claimable now, also when zero), Clanker and Zora, and build the claim transactions for what is unclaimed on Clanker (Base, BNB Chain, Robinhood Chain, Monad) and Pons (Robinhood Chain), one per chain, each with a dry run. Zora and Flap pay creators automatically. Claiming through BTB is free. Pump on Solana is build_pump_claim.",
        "inputSchema": { "type": "object", "properties": { "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$" } }, "required": ["wallet"] },
        "annotations": read,
    }));
    more.push(json!({
        "name": "build_btb",
        "title": "BTB Bears, BTBB, wrapping and FLIP (ready to sign)",
        "description": "BTB's own products on Ethereum, each as a sign link with a dry run. Bears: bear_status (Bears held and staked, BTBB waiting and held, mint price for count Bears, BTBB paid to stakers so far, and earnings: what a staked Bear really earned in the last 24 hours and 7 days in BTBB and USD, a Bear's cost in ETH and USD, and the APR), bear_mint (count; ETH price read live; 1,000 XP per Bear on btb.finance), bear_stake (all Bears in the wallet or count; approval included once), bear_unstake (count; returns the Bears staked last in the shared pool, maybe not the same ones), bear_claim (BTBB rewards: every BTBB transfer pays 1% to staked Bears). Tokens: btbb_wrap and btbb_unwrap (BTB to BTBB 1:1 and back), wrap and unwrap (BTB into the token used in BTB's pools, 1 to 1,000,000, and back; trades of it pay 1% into the Friday pot), flip_up (USDC into FLIP) and flip_down (FLIP into USDC). Mint and stake BTB Bears, then claim, to earn from BTBB activity.",
        "inputSchema": { "type": "object", "properties": {
            "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$" },
            "action": { "type": "string", "enum": ["bear_status", "bear_mint", "bear_stake", "bear_unstake", "bear_claim", "btbb_wrap", "btbb_unwrap", "wrap", "unwrap", "flip_up", "flip_down"] },
            "count": { "type": "integer", "minimum": 1, "maximum": 200, "description": "Bears to mint, stake or unstake, or to price with bear_status. Over 100 mints as two transactions (Ethereum's gas limit for one). Stake defaults to all in the wallet; unstake to all staked." },
            "amount": { "type": "string", "pattern": "^\\d+(\\.\\d+)?$", "description": "Whole units for wrap, unwrap and flip actions (BTB, BTBB, pool token, USDC or FLIP)." }
        }, "required": ["wallet", "action"] },
        "annotations": read,
    }));
    more.push(json!({
        "name": "wallet_tokens",
        "title": "Wallet token balances",
        "description": "The tokens a wallet holds, read from chain now, with USD values: an EVM wallet on every chain BTB reads (about 40) or one chain, or a Solana wallet. Chains where it only received tokens are read too. Pass search (symbol, name or address) for one token. For one token on one chain, token_balance is faster. Public data, read-only.",
        "inputSchema": { "type": "object", "properties": {
            "wallet": { "type": "string", "description": "0x address, ENS name (vitalik.eth) or Solana address." },
            "chain": { "type": "string", "description": "Only this chain (any chain BTB reads, e.g. base, arbitrum, linea)." },
            "search": { "type": "string", "description": "Only this token: symbol, name or address." },
            "minUsd": { "type": "number", "minimum": 0, "description": "Hide holdings worth less than this. Default 0." }
        }, "required": ["wallet"] },
        "annotations": read,
    }));
    more.push(json!({
        "name": "token_balance",
        "title": "One token balance",
        "description": "One wallet's balance of one token on one chain, in a single read (well under a second): token is \"native\" for the gas coin, a symbol (USDC, WETH, BTB) or a contract address. With the USD value when the price is known.",
        "inputSchema": { "type": "object", "properties": {
            "wallet": { "type": "string", "description": "0x address, or a Solana address with chain \"solana\"." },
            "chain": { "type": "string", "description": "Chain name or id, e.g. base, ethereum, 42161." },
            "token": { "type": "string", "description": "\"native\", a symbol or a contract address." }
        }, "required": ["wallet", "chain", "token"] },
        "annotations": read,
    }));
    more.push(json!({
        "name": "wallet_positions",
        "title": "Wallet LP positions",
        "description": "Every LP position a wallet holds on Ethereum, Base, BNB Chain, Arbitrum, Optimism, Polygon, Avalanche, Celo, Robinhood Chain, Arc and Unichain (Uniswap V3/V4, PancakeSwap, SushiSwap, Aerodrome, Aero, Giga, Ramses, UP, Alandale), including ones staked in gauges and farms and ones in its BTB smart wallets: pair, amounts, USD value, in range or not (totals count those out of range and what they are worth), price range, live uncollected fees, staking rewards, auto-management, and PnL when Krystal has it. Chains the wallet never used are skipped. A Solana address reads its Orca Whirlpools, Raydium concentrated and Meteora DLMM positions the same way (amounts, range, fees not yet collected). Public on-chain data, read-only.",
        "inputSchema": { "type": "object", "properties": {
            "address": { "type": "string", "pattern": "^(0x[0-9a-fA-F]{40}|[1-9A-HJ-NP-Za-km-z]{32,44})$", "description": "The wallet address: 0x, or a Solana address." },
            "chain": { "type": "string", "description": "Only this chain (faster): ethereum, base, bnb, robinhood, arc or unichain." }
        }, "required": ["address"] },
        "annotations": read,
    }));
    let mut list = vec![
        json!({
            "name": "top_pools",
            "title": "Top liquidity pools",
            "description": "Rank live liquidity pools by APR, TVL, 24h volume or 24h fees, filtered by chain, risk grade, TVL and stable pairs. Returns each pool with its risk grade and a btb.finance link.",
            "inputSchema": { "type": "object", "properties": {
                "chain": { "type": "string", "description": CHAIN_DESC },
                "maxRisk": { "type": "string", "enum": ["A", "B", "C", "D", "E"], "description": RISK_DESC },
                "minTvlUsd": { "type": "number", "minimum": 0, "description": "Minimum TVL in USD. Default 100000." },
                "maxTvlUsd": { "type": "number", "minimum": 0, "description": "Optional maximum TVL in USD." },
                "minVolume24hUsd": { "type": "number", "minimum": 0, "description": "Minimum 24h trading volume in USD, e.g. 1000000 for $1M+ daily volume." },
                "minFees24hUsd": { "type": "number", "minimum": 0, "description": "Minimum 24h LP fees in USD, e.g. 10000." },
                "minAprPct": { "type": "number", "minimum": 0, "description": "Minimum APR percentage, e.g. 20." },
                "maxAprPct": { "type": "number", "minimum": 0, "description": "Maximum APR percentage, e.g. 500." },
                "stableOnly": { "type": "boolean", "description": "Only pairs of two stablecoins." },
                "category": { "type": "string", "enum": crate::categories::NAMES, "description": CATEGORY_DESC },
                "knownCoinsOnly": { "type": "boolean", "description": "Only pools whose two coins BTB knows by contract address: large coins and their forms, other well known coins, tokens recorded in the protocol registry, and real world assets. This leaves out most meme coins, and also good coins that are not recorded yet. It is no safety check." },
                "canAddOnBtb": { "type": "boolean", "description": "Only pools where BTB can build LP deposits directly." },
                "sortBy": { "type": "string", "enum": ["apr", "realApr", "realApr7d", "tvl", "volume", "fees"], "description": "Default apr (a ±5% range opened anew every day, before the cost of moving it). realApr: what a ±5% range opened once and left alone really earned in fees over up to 30 days, or staked in the pool's gauge where that was more, as a yearly rate; pools without one come last. realApr7d: the same over the last 7 days only; not known where a single leap of the fee counters made over a third of that week." },
                "dex": { "type": "string", "description": "Only this DEX, e.g. \"aerodrome\", \"uniswap v3\", \"pancakeswap\"." },
                "query": { "type": "string", "description": "Only pools matching these token symbols or a token address, e.g. \"ETH USDC\". Three or more coins with commas (\"ETH, USDC, cbBTC\") give every pool whose coins are all from that list." },
                "token": { "type": "string", "description": "Alias for query: filter pools containing this token symbol or address, e.g. \"USDC\" or \"WETH\"." },
                "rwaOnly": { "type": "boolean", "description": "Only pools with a real world asset token on one side (tokenized stocks, pre-IPO shares, treasuries, gold). Each such pool says which asset, its type and issuer." },
                "limit": { "type": "integer", "minimum": 1, "maximum": 50, "description": "Default 10." },
                "offset": { "type": "integer", "minimum": 0, "description": "Skip this many, for paging. total gives how many match." }
            } },
            "annotations": read,
        }),
        json!({
            "name": "dex_summary",
            "title": "APR per DEX",
            "description": "Per DEX (all chains, or one): pool count, chains, total TVL, 24h volume and fees, median APR, TVL-weighted APR, and its top pool by fees. Answers \"which DEX pays LPs the most\".",
            "inputSchema": { "type": "object", "properties": {
                "chain": { "type": "string", "description": CHAIN_DESC },
                "minTvlUsd": { "type": "number", "minimum": 0, "description": "Only count pools with at least this TVL. Default 10000." }
            } },
            "annotations": read,
        }),
        json!({
            "name": "search_pools",
            "title": "Search pools",
            "description": "Find pools by token symbols (\"ETH USDC\"), a list of three or more coins (\"ETH, USDC, cbBTC\" gives every pool whose coins are all from the list), a token address, or a DEX name (\"aerodrome\"). Sorted by TVL.",
            "inputSchema": { "type": "object", "properties": {
                "query": { "type": "string", "minLength": 1 },
                "chain": { "type": "string", "description": CHAIN_DESC },
                "category": { "type": "string", "enum": crate::categories::NAMES, "description": CATEGORY_DESC },
                "limit": { "type": "integer", "minimum": 1, "maximum": 50, "description": "Default 10." }
            }, "required": ["query"] },
            "annotations": read,
        }),
        json!({
            "name": "pool_details",
            "title": "Pool details and risk",
            "description": "Everything about one pool: TVL, APRs (measured range APR, base, rewards), volume, fees, in-range share, result against holding, both tokens' safety scans, the risk grade with each deduction, and the btb.finance link.",
            "inputSchema": { "type": "object", "properties": pool_props(), "required": ["pool"] },
            "annotations": read,
        }),
        json!({
            "name": "compare_pools",
            "title": "Compare pools",
            "description": "Compare 2 to 6 pools side by side for your own amount and range: what it really earned in each over 30 days (in fees, and staked), the result against just holding, time in range, APR, TVL, fees, risk with reasons, and an honest winner.",
            "inputSchema": { "type": "object", "properties": {
                "pools": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 6, "description": "Pool keys, e.g. [\"base:0x…\", \"ethereum:0x…\"]." },
                "amountUsd": { "type": "number", "exclusiveMinimum": 0, "description": "What you would put in each. Default 1000." },
                "range": { "type": "string", "description": "Half width in %, like \"5\", \"10\" or \"30\", or \"full\". Default 5 (1 for two dollars). answer.rangeChoices lists the measured ones." }
            }, "required": ["pools"] },
            "annotations": read,
        }),
        json!({
            "name": "best_pools_for",
            "title": "Best pools for an amount",
            "description": "The highest-APR pools that can take a position of this size without it being more than 2 % of the pool (TVL at least 50× the amount).",
            "inputSchema": { "type": "object", "properties": {
                "amountUsd": { "type": "number", "exclusiveMinimum": 0 },
                "chain": { "type": "string", "description": CHAIN_DESC },
                "maxRisk": { "type": "string", "enum": ["A", "B", "C", "D", "E"], "description": RISK_DESC },
                "stableOnly": { "type": "boolean" },
                "tokens": { "type": "string", "description": "Two tokens, like ETH,USDC: answers like where_to_lp, every pool that pairs them." },
                "limit": { "type": "integer", "minimum": 1, "maximum": 20, "description": "Default 5." }
            }, "required": ["amountUsd"] },
            "annotations": read,
        }),
        json!({
            "name": "estimate_lp_earnings",
            "title": "Estimate LP earnings",
            "description": "What an amount in one pool might earn over a number of days, from its APR and from its last 24 hours of fees, with the caveats.",
            "inputSchema": { "type": "object", "properties": {
                "chain": pool_props()["chain"].clone(), "pool": pool_props()["pool"].clone(),
                "amountUsd": { "type": "number", "exclusiveMinimum": 0 },
                "days": { "type": "integer", "minimum": 1, "maximum": 3650, "description": "Default 30." }
            }, "required": ["pool", "amountUsd"] },
            "annotations": read,
        }),
        json!({
            "name": "token_safety",
            "title": "Token safety",
            "description": "The newest btb.finance safety scan of a token (score 0-100, honeypot, taxes, owner powers), if one ran in the last 24 hours, else a link to run one.",
            "inputSchema": { "type": "object", "properties": {
                "chain": { "type": "string", "description": "Chain name or id." },
                "token": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$", "description": "Token address." }
            }, "required": ["chain", "token"] },
            "annotations": read,
        }),
        json!({
            "name": "lp_plan",
            "title": "Plan an LP portfolio",
            "description": "Split an amount across several pools on different pairs (at most one pool per pair, no more than 2 % of any pool), within a risk limit, with expected yearly earnings and the cost of auto-management. A starting point for the user to review, not advice.",
            "inputSchema": { "type": "object", "properties": {
                "amountUsd": { "type": "number", "exclusiveMinimum": 0 },
                "chain": { "type": "string", "description": CHAIN_DESC },
                "maxRisk": { "type": "string", "enum": ["A", "B", "C", "D", "E"], "description": "Worst risk grade to include. Default B." },
                "stableOnly": { "type": "boolean" },
                "pools": { "type": "integer", "minimum": 1, "maximum": 8, "description": "How many pools to spread across. Default 3." }
            }, "required": ["amountUsd"] },
            "annotations": read,
        }),
        json!({
            "name": "add_liquidity_link",
            "title": "Add liquidity (link to sign)",
            "description": "A btb.finance link that opens the Add-liquidity flow for a pool, where the user picks the amount and range and signs in their own wallet. Says whether the app can add to this pool directly.",
            "inputSchema": { "type": "object", "properties": {
                "chain": pool_props()["chain"].clone(), "pool": pool_props()["pool"].clone(),
                "amountUsd": { "type": "number", "exclusiveMinimum": 0, "description": "For the estimate shown with the link." }
            }, "required": ["pool"] },
            "annotations": read,
        }),
        json!({
            "name": "compare_yield",
            "title": "Compare every way to earn on a token",
            "description": "Every place to earn on a token, side by side: lending (Aave V3 read from its contracts, Compound, Fluid, Euler, Spark, Moonwell, Venus), Morpho vaults (only vaults Morpho lists, with address and curator), Yearn vaults, Pendle fixed rates, Kamino and Jupiter Lend on Solana, savings, ETH staking, and BTB's liquidity pools. Ranked by base yield (paid in the token itself), with rewards shown apart, 1-day and 7-day rates, a stability flag, TVL, the contract to deposit into, and which tool builds the deposit. From BTB's own index, refreshed every 30 to 60 minutes.",
            "inputSchema": { "type": "object", "properties": {
                "token": { "type": "string", "description": "Symbol or address, e.g. \"USDC\", \"ETH\" (includes staking), \"WBTC\", or \"all\" for every token." },
                "chain": { "type": "string", "description": CHAIN_DESC },
                "kinds": { "type": "array", "items": { "type": "string", "enum": ["lend", "vault", "savings", "stake", "lp", "fixed"] }, "description": "Only these kinds (fixed is Pendle fixed rates; vault includes Morpho and Yearn). Default all." },
                "protocol": { "type": "string", "description": "Filter by protocol name (case-insensitive substring, e.g. \"Aave\", \"Morpho\", \"Compound\", \"Fluid\", \"Kamino\", \"Pendle\", \"Yearn\")." },
                "sortBy": { "type": "string", "enum": ["apy", "totalApy", "tvl"], "description": "Sort order: \"apy\" (default, base APY), \"totalApy\" (base + rewards), or \"tvl\" (largest TVL first)." },
                "minTvlUsd": { "type": "number", "minimum": 0, "description": "Skip smaller markets. Default 1000000." },
                "stableOnly": { "type": "boolean", "description": "Only markets whose rate has been steady (1 day vs 7 days, or now vs 30 days)." },
                "onBtb": { "type": "boolean", "description": "Only markets a build tool here makes the deposit for (each market says so in depositOnBtb)." },
                "minApyPct": { "type": "number", "description": "Leave out markets that pay less than this a year, rewards included." },
                "limit": { "type": "integer", "minimum": 1, "maximum": 50, "description": "Default 15." },
                "offset": { "type": "integer", "minimum": 0, "description": "Skip this many, to read the next page (matches is the total)." }
            }, "required": ["token"] },
            "annotations": read,
        }),
        json!({
            "name": "chain_summary",
            "title": "Chain summary",
            "description": "Per chain: pool count, total TVL, median APR and TVL-weighted APR (all pools, and stable pairs only).",
            "inputSchema": { "type": "object", "properties": { "chain": { "type": "string", "description": CHAIN_DESC } } },
            "annotations": read,
        }),
    ];
    list.extend(more);
    list.extend(crate::scan::definitions(&read));
    // The Claude directory asks for annotations.title (a human name for the listing): copy each tool's title there.
    for d in &mut list {
        let title = d["title"].as_str().map(String::from).or_else(|| d["name"].as_str().map(String::from));
        if let (Some(t), Some(a)) = (title, d.get_mut("annotations").and_then(|a| a.as_object_mut())) {
            a.entry("title").or_insert(json!(t));
        }
    }
    crate::sui::tools::widen(&mut list);
    list
}

pub fn has(name: &str) -> bool {
    crate::registry_tools::is_valid_tool_or_group(name)
}

/// What a tool call can reach: the warm snapshot, the database, and Convex for the daily Smart LPs list.
pub struct Ctx<'a> {
    pub snap: &'a Snapshot,
    pub http: &'a reqwest::Client,
    pub convex: &'a str,
    pub index: &'a crate::store::Index,
    pub rates: &'a crate::rates::Feed,
    pub catalog: &'a crate::txstatus::Catalog,
    pub tokens: &'a crate::swap::Catalog,
    pub signed: &'a crate::signlink::Signed,
}

// ---- arguments ----

pub fn opt_str(a: &Map<String, Value>, k: &str) -> Result<Option<String>, ToolError> {
    match a.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(Value::Number(n)) if k == "chain" => Ok(Some(n.to_string())),
        _ => Err(bad(format!("{k} must be a string"))),
    }
}
pub fn opt_num(a: &Map<String, Value>, k: &str) -> Result<Option<f64>, ToolError> {
    match a.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_f64().map(Some).ok_or_else(|| bad(format!("{k} must be a number"))),
    }
}
pub fn opt_bool(a: &Map<String, Value>, k: &str) -> Result<Option<bool>, ToolError> {
    match a.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        _ => Err(bad(format!("{k} must be true or false"))),
    }
}
pub fn limit(a: &Map<String, Value>, max: f64, default: usize) -> Result<usize, ToolError> {
    match opt_num(a, "limit")? {
        None => Ok(default),
        Some(n) if n.fract() == 0.0 && (1.0..=max).contains(&n) => Ok(n as usize),
        Some(_) => Err(bad(format!("limit must be a whole number from 1 to {max}"))),
    }
}
fn max_risk(a: &Map<String, Value>) -> Result<usize, ToolError> {
    match opt_str(a, "maxRisk")? {
        None => Ok(4),
        Some(s) => LETTERS.iter().position(|l| s.len() == 1 && s.starts_with(*l)).ok_or_else(|| bad("maxRisk must be A, B, C, D or E")),
    }
}

pub(crate) fn iso(ms: f64) -> Value {
    chrono::DateTime::from_timestamp_millis(ms as i64)
        .map(|d| json!(d.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()))
        .unwrap_or(Value::Null)
}
fn updated(s: &Snapshot) -> Value {
    match s.updated_at {
        Some(ms) if ms != 0.0 => iso(ms),
        Some(_) => json!(0),
        None => Value::Null,
    }
}

type AnswerCache = std::collections::HashMap<String, Result<Value, String>>;
/// Answers of the snapshot tools, per (tool, arguments), for the current snapshot only.
static ANSWERS: std::sync::LazyLock<std::sync::RwLock<(usize, AnswerCache)>> = std::sync::LazyLock::new(Default::default);

fn cached(name: &str, args: &Map<String, Value>, snap: &Snapshot, f: impl Fn(&Map<String, Value>, &Snapshot) -> Result<Value, ToolError>) -> Result<Value, ToolError> {
    // The same arguments in any order are the same question.
    let sorted: std::collections::BTreeMap<&String, &Value> = args.iter().collect();
    let key = format!("{name}{}", serde_json::to_string(&sorted).unwrap_or_default());
    // A snapshot is identified by its address and refresh time: a new one starts an empty cache.
    let id = (snap as *const Snapshot as usize) ^ snap.updated_at.unwrap_or(0.0).to_bits() as usize ^ snap.pools.len();
    if let Ok(g) = ANSWERS.read() && g.0 == id && let Some(v) = g.1.get(&key) {
        return v.clone().map_err(ToolError);
    }
    let out = f(args, snap);
    if let Ok(mut g) = ANSWERS.write() {
        if g.0 != id || g.1.len() > 20_000 {
            *g = (id, AnswerCache::new());
        }
        g.1.insert(key, out.as_ref().map(|v| v.clone()).map_err(|e| e.0.clone()));
    }
    out
}

fn by_desc(a: f64, b: f64) -> std::cmp::Ordering {
    b.partial_cmp(&a).unwrap_or(std::cmp::Ordering::Equal)
}

// ---- tools ----

/// Agents name arguments their own way (`chainId`, `address`, `amountIn`, `fromToken`) and send numbers where a tool
/// reads text. Within the tool's own schema: an alias becomes the name the tool uses when that name is missing, a number
/// for a text field becomes text, and an amount like "0.5 ETH" loses its symbol.
pub fn normalize(name: &str, args: &Map<String, Value>) -> Map<String, Value> {
    static PROPS: std::sync::OnceLock<std::collections::HashMap<String, Map<String, Value>>> = std::sync::OnceLock::new();
    let props = PROPS.get_or_init(|| {
        // The single tools, not the grouped list: `name` here is always a single tool's name.
        legacy_definitions().iter().filter_map(|d| Some((d["name"].as_str()?.to_string(), d["inputSchema"]["properties"].as_object()?.clone()))).collect()
    });
    let Some(p) = props.get(name) else { return args.clone() };
    let mut a = args.clone();
    const ALIASES: &[(&str, &[&str])] = &[
        ("chain", &["chainId", "chain_id", "network", "blockchain"]),
        ("wallet", &["address", "walletAddress", "wallet_address", "owner", "user", "account"]),
        ("amount", &["amountIn", "amount_in", "sellAmount", "inputAmount", "fromAmount", "qty", "quantity"]),
        ("tokenIn", &["fromToken", "from_token", "sellToken", "inputToken", "tokenFrom", "inputMint", "from"]),
        ("tokenOut", &["toToken", "to_token", "buyToken", "outputToken", "tokenTo", "outputMint", "to"]),
        ("token", &["tokenAddress", "token_address", "symbol", "mint"]),
        ("hash", &["txHash", "tx_hash", "transactionHash", "signature"]),
        ("query", &["q", "search", "name"]),
        ("pool", &["poolId", "pool_id", "poolKey", "id"]),
        ("pools", &["ids", "poolIds", "keys"]),
        ("amountUsd", &["depositUsd", "amount_usd"]),
        ("protocol", &["name"]),
    ];
    for (canon, aliases) in ALIASES {
        if !p.contains_key(*canon) || a.get(*canon).is_some_and(|v| !v.is_null()) {
            continue;
        }
        if let Some(alias) = aliases.iter().find(|x| !p.contains_key(**x) && a.get(**x).is_some_and(|v| !v.is_null())) {
            let v = a.remove(*alias).unwrap();
            a.insert(canon.to_string(), v);
        }
    }
    for (k, v) in a.iter_mut() {
        let wants_text = p.get(k).and_then(|s| s["type"].as_str()) == Some("string");
        if wants_text && let Value::Number(n) = v {
            *v = Value::String(n.to_string());
        }
        // "0.5 ETH", "1,000 USDC" -> "0.5", "1000"
        if (k == "amount" || k == "amountUsd") && let Value::String(s) = v {
            let first = s.split_whitespace().next().unwrap_or("").replace(',', "");
            if first.parse::<f64>().is_ok() && first != *s {
                *v = Value::String(first);
            }
        }
    }
    a
}

/// An ENS name such as vitalik.eth or pay.base.eth: dotted labels, ending in .eth.
fn is_ens_name(s: &str) -> bool {
    let s = s.to_ascii_lowercase();
    s.len() > 4 && s.ends_with(".eth") && !s.contains(char::is_whitespace) && s.split('.').all(|l| !l.is_empty())
}

pub async fn call(name: &str, args: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    if crate::registry_tools::is_meta(name) || crate::registry_tools::is_group(name) {
        return crate::registry_tools::dispatch_grouped(name, args, ctx).await;
    }
    on_heap(|| call_legacy(name, args, ctx)).await
}

pub async fn call_legacy(name: &str, args: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let r = on_heap(|| run_legacy(name, args, ctx)).await?;
    Ok(if name.starts_with("build_") { crate::outcome::finish(name, r, ctx).await } else { r })
}

/// Makes a tool's future on the heap. Kept inline, the match in `run_legacy` had room on the thread's stack for every
/// tool at once, and grew with each new one until a worker overflowed its stack and took the server down.
#[inline(never)]
fn on_heap<F: Future>(make: impl FnOnce() -> F) -> std::pin::Pin<Box<F>> {
    Box::pin(make())
}

async fn run_legacy(name: &str, args: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let mut fixed = normalize(name, args);
    // A name like vitalik.eth in place of a wallet or address: resolved through ENS first, for every tool but
    // resolve_name itself (which reads names both ways).
    for field in ["wallet", "address"] {
        if name == "resolve_name" {
            break;
        }
        if let Some(w) = fixed.get(field).and_then(|v| v.as_str()).map(str::trim).filter(|w| is_ens_name(w)).map(str::to_string) {
            let r = crate::intel::resolve_name(&Map::from_iter([("name".to_string(), json!(w))]), ctx.http).await?;
            let addr = r["address"].as_str().ok_or_else(|| bad(format!("{w} does not resolve to an address on ENS")))?;
            fixed.insert(field.into(), json!(addr));
        }
    }
    let args = &fixed;
    let snap = ctx.snap;
    // Calls about Sui (its chain, a Sui wallet, pool or coin): src/sui/tools.rs.
    if let Some(r) = on_heap(|| crate::sui::tools::tool(name, args, ctx)).await {
        return r;
    }
    // Solana in the core trading tools, through Jupiter.
    if opt_str(args, "chain")?.is_some_and(|c| crate::jup::is_solana(&c)) {
        let s = |k: &str| opt_str(args, k).ok().flatten().unwrap_or_default();
        match name {
            "find_token" => return Box::pin(crate::jup::find_token(&s("query"), ctx.http)).await,
            "quote_swap" => return Box::pin(crate::jup::quote(args, ctx.http)).await,
            "build_swap" => return Box::pin(crate::jup::build_swap(args, ctx.http)).await,
            "quick_token_check" => return Box::pin(crate::jup::token_check(&s("token"), ctx.http)).await,
            "token_balance" => return Box::pin(crate::jup::balance(ctx.http, s("wallet").trim(), &s("token"))).await,
            "tx_status" => return Box::pin(crate::jup::tx_status(ctx.http, s("hash").trim())).await,
            _ => {}
        }
    }
    // Pure functions of the snapshot and the arguments: answered from memory until the snapshot changes.
    if matches!(name, "top_pools" | "search_pools" | "chain_summary" | "dex_summary" | "best_pools_for" | "where_to_lp") {
        return cached(name, args, snap, |a, s| match name {
            "top_pools" => top_pools(a, s),
            "search_pools" => search_pools(a, s),
            "chain_summary" => chain_summary(a, s),
            "dex_summary" => dex_summary(a, s),
            "where_to_lp" => crate::pairwhere::where_to_lp(a, s),
            // Two tokens named: the pools that pair them, not the best pools of all.
            _ if a.contains_key("tokens") => crate::pairwhere::where_to_lp(a, s),
            _ => best_pools_for(a, s),
        });
    }
    match name {
        "pool_details" => {
            let p = pool_arg(args, snap)?;
            Ok(details(p, ctx).await)
        }
        "compare_pools" => on_heap(|| compare_pools(args, ctx)).await,
        "best_pools_for" => best_pools_for(args, snap),
        "estimate_lp_earnings" => {
            let p = pool_arg(args, snap)?;
            let amount = positive(args, "amountUsd")?.ok_or_else(|| bad("amountUsd is required"))?;
            let days = match opt_num(args, "days")? {
                None => 30.0,
                Some(d) if d.fract() == 0.0 && (1.0..=3650.0).contains(&d) => d,
                Some(_) => return Err(bad("days must be a whole number from 1 to 3650")),
            };
            Ok(estimate(p, amount, days))
        }
        "lp_range_sim" => {
            let p = pool_arg(args, snap)?;
            let amount = positive(args, "amountUsd")?.unwrap_or(1000.0);
            let days = opt_num(args, "days")?.unwrap_or(30.0).clamp(1.0, 365.0);
            let ranges: Vec<f64> = match args.get("rangesPct").and_then(|v| v.as_array()) {
                Some(a) => a.iter().filter_map(|x| x.as_f64()).filter(|x| *x > 0.0).take(8).map(|x| if x >= 999.0 { 10.0 } else { x / 100.0 }).collect(),
                None => vec![0.02, 0.05, 0.1, 0.2, 0.5, 10.0],
            };
            Ok(crate::rangesim::simulate(p, amount, days, &ranges))
        }
        "lp_history" => on_heap(|| crate::lphistory::lp_history(args, ctx.http)).await,
        "token_safety" => on_heap(|| token_safety(args, ctx)).await,
        "token_scan" => on_heap(|| crate::scan::token_scan(args, ctx)).await,
        "lp_plan" => lp_plan(args, snap),
        "add_liquidity_link" => add_liquidity_link(args, snap),
        "compare_yield" => on_heap(|| crate::yields::compare(args, ctx)).await,
        "find_vaults" => on_heap(|| crate::vaults::find_vaults(args)).await,
        "list_protocols" => crate::registry::list(args),
        "get_protocol" => crate::registry::detail(args),
        "quick_token_check" => on_heap(|| crate::lite::quick_token_check(args, ctx.http)).await,
        "safe_audit" => on_heap(|| crate::security::safe_audit(args, ctx.http)).await,
        // No chain given: check the main chains at once instead of refusing.
        "wallet_approvals" if opt_str(args, "chain")?.is_none() => {
            let chains = ["ethereum", "base", "arbitrum", "bnb", "optimism", "polygon"];
            let runs = futures::future::join_all(chains.iter().map(|c| {
                let mut a = args.clone();
                a.insert("chain".into(), json!(c));
                async move { (c, crate::security::wallet_approvals(&a, ctx.http).await) }
            }))
            .await;
            if let Some((_, Err(e))) = runs.iter().find(|(_, r)| r.as_ref().err().is_some_and(|e| e.0.contains("wallet"))) {
                return Err(ToolError(e.0.clone()));
            }
            Ok(json!({ "chains": runs.into_iter().map(|(c, r)| match r { Ok(v) => json!({ "chain": c, "result": v }), Err(e) => json!({ "chain": c, "error": e.0 }) }).collect::<Vec<_>>(),
                "note": "No chain was given, so the main EVM chains were checked. Pass chain for one chain only." }))
        }
        "wallet_approvals" => on_heap(|| crate::security::wallet_approvals(args, ctx.http)).await,
        "perp_markets" => on_heap(|| crate::intel::perp_markets(args, ctx.http)).await,
        "perp_positions" => on_heap(|| crate::intel::perp_positions(args, ctx.http)).await,
        "perp_history" => on_heap(|| crate::intel::perp_history(args, ctx.http)).await,
        "address_screen" => on_heap(|| crate::screen::address_screen(args, ctx.http)).await,
        "token_holders" => on_heap(|| crate::screen::token_holders(args, ctx)).await,
        "prediction_markets" => on_heap(|| crate::intel::prediction_markets(args, ctx.http)).await,
        "protocol_tvl" => on_heap(|| crate::intel::protocol_tvl(args, ctx.http)).await,
        "stablecoin_flows" => on_heap(|| crate::intel::stablecoin_flows(args, ctx.http)).await,
        "defi_hacks" => on_heap(|| crate::intel::defi_hacks(args, ctx.http)).await,
        "gas_prices" => on_heap(|| crate::intel::gas_prices(args, ctx.http)).await,
        "resolve_name" => on_heap(|| crate::intel::resolve_name(args, ctx.http)).await,
        "market_sentiment" => on_heap(|| crate::intel::market_sentiment(ctx.http)).await,
        "bridge_status" => on_heap(|| crate::lite::bridge_status(args, ctx.http)).await,
        "lending_rates" => on_heap(|| crate::rates::lending(args, ctx.rates, ctx.http)).await,
        "rwa_tokens" => crate::rwa::rwa_tokens(args, &crate::rwa::pool_money(ctx.snap)),
        "funding_rates" => on_heap(|| crate::funding::funding_rates_tool(args)).await,
        "funding_arb" => on_heap(|| crate::funding::funding_arb_tool(args)).await,
        "funding_calc" => on_heap(|| crate::funding::funding_calc(args)).await,
        "funding_past" => on_heap(|| crate::funding::funding_past(args)).await,
        "funding_basis_scan" => on_heap(|| crate::scanners::funding_basis_scan(args, ctx)).await,
        "market_now" => on_heap(|| crate::scanners::market_now(ctx)).await,
        "price_gap_scan" => on_heap(|| crate::scanners::price_gap_scan(args, ctx)).await,
        "depeg_watch" => on_heap(|| crate::scanners::depeg_watch(args, ctx)).await,
        "liquidations_upcoming" => on_heap(|| crate::scanners::liquidations_upcoming(args, ctx)).await,
        "new_listings" => on_heap(|| crate::scanners::new_listings(args, ctx)).await,
        "tokenized_stocks" => on_heap(|| crate::stocktracker::tokenized_stocks(args, ctx)).await,
        "stock_tokens" => on_heap(|| crate::stocktracker::stock_tokens(args, ctx)).await,
        "order_book_markets" => crate::quickx::order_book_markets(args, ctx).await,
        "stock_markets" => on_heap(|| crate::stocktracker::stock_markets(args, ctx)).await,
        "stock_venues" => on_heap(|| crate::stocktracker::stock_venues(args, ctx)).await,
        "get_abi" => on_heap(|| crate::contracts::get_abi(args, ctx.http)).await,
        "read_contract" => on_heap(|| crate::contracts::read_contract(args, ctx.http)).await,
        "build_tx" => on_heap(|| crate::contracts::build_tx(args, ctx.http)).await,
        "explain_tx" => on_heap(|| crate::contracts::explain_tx(args, ctx.http)).await,
        "merkl_incentives" => on_heap(|| crate::merkl::incentives(args, ctx.http)).await,
        "borrow_options" => on_heap(|| crate::lend::borrow_options(args, ctx)).await,
        "pendle_markets" => on_heap(|| crate::pendle::pendle_markets(args, ctx.http)).await,
        "aero_allocate" => crate::aero::aero_allocate(args, ctx.http).await.map(|mut v| { crate::aero::with_pools(&mut v, &ctx.snap.pools); v }),
        "token_price" => crate::prices::token_price(args),
        "price" => on_heap(|| crate::worldprice::price(args, ctx.http)).await,
        "price_list" => crate::worldprice::price_list(args),
        "token" => crate::assets::token(args),
        "pool_price" => match crate::soldex_key(args) {
            Some(id) => match crate::meteora::pool_price(ctx.http, &id).await {
                Ok(v) => Ok(v),
                Err(_) => match crate::soldex::pool_price(ctx.http, &id).await {
                    Ok(v) => Ok(v),
                    Err(e) => crate::damm::pool_price(ctx.http, &id).await.map_err(|_| ToolError(e)),
                },
            },
            None => match crate::metric::pool_price(args, ctx).await { Some(r) => r, None => crate::prices::pool_price(args) },
        },
        "wallet_activity" => on_heap(|| crate::activity::wallet_activity(args, ctx.http)).await,
        "btb_pairs" => crate::btbpairs::btb_pairs(ctx.http).await.map_err(ToolError),
        "build_btb_pair_seed" => on_heap(|| crate::btbpairs::build_seed(args, ctx.http)).await,
        "staked_yield" => on_heap(|| crate::aerostaked::staked_yield(args, ctx.http, &ctx.snap.pools)).await,
        "aero_positions" => on_heap(|| crate::aero::manage::positions(args, ctx.http)).await.map(|mut v| { crate::aero::with_pools(&mut v, &ctx.snap.pools); v }),
        "build_aero_claim" => on_heap(|| crate::aero::manage::build_claim(args, ctx.http)).await,
        "build_aero_allocate" => on_heap(|| crate::aero::build_allocate(args, ctx.http)).await,
        "btb_mining" => Err(bad("BTB Mining is played over the API or MCP of btb.finance.")),
        "btb_rewards" => Ok(crate::btb::rewards(ctx.http, opt_str(args, "wallet")?.as_deref()).await),
        "loan_health" => on_heap(|| crate::lend::loan_health(args, ctx)).await,
        "crash_test" => on_heap(|| crate::crashtest::crash_test(args, ctx)).await,
        "loop_preview" => on_heap(|| crate::loop_preview::loop_preview(args, ctx)).await,
        "build_borrow" => on_heap(|| crate::lend::build_borrow(args, ctx)).await,
        "build_repay" => on_heap(|| crate::lend::build_repay(args, ctx)).await,
        "build_merkl_claim" => on_heap(|| crate::merkl::build_claim(args, ctx.http)).await,
        "staking_rates" => on_heap(|| crate::rates::staking_rates(args, ctx.rates, ctx.http)).await,
        "safe_queue" => on_heap(|| crate::safequeue::safe_queue(args, ctx.http)).await,
        "tx_status" => on_heap(|| crate::txstatus::tx_status(args, ctx.http, ctx.catalog)).await,
        "find_token" => on_heap(|| crate::swap::find_token(args, ctx.http, ctx.tokens, ctx.snap)).await,
        "quote_swap" => on_heap(|| crate::swap::quote_swap(args, ctx.http, ctx.tokens)).await,
        "sign_status" => on_heap(|| crate::signlink::sign_status(args, ctx.http, ctx.catalog, ctx.signed)).await,
        "wallet_portfolio" => on_heap(|| crate::portfolio::wallet_portfolio(args, ctx)).await,
        "wallet_overview" => on_heap(|| crate::overview::wallet_overview(args, ctx)).await,
        "build_pump_claim" => {
            let w = opt_str(args, "wallet")?.ok_or_else(|| bad("wallet is required"))?;
            if !crate::solana::is_address(w.trim()) {
                return Err(bad("wallet must be a Solana address (the coin's creator)"));
            }
            crate::solana::build_pump_claim(ctx.http, w.trim()).await.map_err(ToolError)
        }
        "build_pump_launch" => {
            let w = opt_str(args, "wallet")?.ok_or_else(|| bad("wallet is required"))?;
            if !crate::solana::is_address(w.trim()) {
                return Err(bad("wallet must be a Solana address (the coin's creator)"));
            }
            let name = opt_str(args, "name")?.unwrap_or_default().trim().to_string();
            let symbol = opt_str(args, "symbol")?.unwrap_or_default().trim().trim_start_matches('$').to_string();
            let mut uri = opt_str(args, "metadataUri")?.unwrap_or_default().trim().to_string();
            if name.is_empty() || name.len() > 32 {
                return Err(bad("name is required, up to 32 bytes"));
            }
            if symbol.is_empty() || symbol.len() > 10 {
                return Err(bad("symbol is required, up to 10 bytes"));
            }
            if uri.is_empty() {
                let (link, _) = crate::pumpmeta::save(
                    ctx.http,
                    ctx.index.db.as_ref(),
                    crate::pumpmeta::Meta {
                        name: name.clone(),
                        symbol: symbol.clone(),
                        description: opt_str(args, "description")?.unwrap_or_default().chars().take(500).collect(),
                        image_url: opt_str(args, "imageUrl")?,
                        image_base64: opt_str(args, "imageBase64")?,
                        twitter: opt_str(args, "twitter")?,
                        telegram: opt_str(args, "telegram")?,
                        website: opt_str(args, "website")?,
                    },
                )
                .await
                .map_err(ToolError)?;
                uri = link;
            }
            if uri.len() > 200 || !(uri.starts_with("https://") || uri.starts_with("ipfs://")) {
                return Err(bad("metadataUri must be an https:// or ipfs:// link to the metadata JSON, up to 200 characters"));
            }
            let dev = opt_num(args, "devBuySol")?.unwrap_or(0.0);
            if !(0.0..=85.0).contains(&dev) {
                return Err(bad("devBuySol must be between 0 and 85"));
            }
            let mint = opt_str(args, "mint")?.map(|m| m.trim().to_string());
            if mint.as_deref().is_some_and(|m| !crate::solana::is_address(m)) {
                return Err(bad("mint must be a Solana address (a fresh key the caller signs with after the wallet), or left out"));
            }
            crate::solana::build_pump_launch(ctx.http, crate::solana::Launch { wallet: w.trim().to_string(), name, symbol, uri, dev_buy_sol: dev, mint })
                .await
                .map_err(ToolError)
        }
        "build_token_launch" => {
            let w = opt_str(args, "wallet")?.unwrap_or_default().trim().to_string();
            if !crate::launchpads::is_addr(&w) {
                return Err(bad("wallet must be a 0x address (the coin's creator)"));
            }
            let pad = opt_str(args, "launchpad")?.unwrap_or_default().trim().to_lowercase();
            let name = opt_str(args, "name")?.unwrap_or_default().trim().to_string();
            let symbol = opt_str(args, "symbol")?.unwrap_or_default().trim().trim_start_matches('$').to_string();
            if name.is_empty() || name.len() > 32 {
                return Err(bad("name is required, up to 32 bytes"));
            }
            if symbol.is_empty() || symbol.len() > 10 {
                return Err(bad("symbol is required, up to 10 bytes"));
            }
            let meta = crate::pumpmeta::Meta {
                name: name.clone(),
                symbol: symbol.clone(),
                description: opt_str(args, "description")?.unwrap_or_default().chars().take(500).collect(),
                image_url: opt_str(args, "imageUrl")?,
                image_base64: opt_str(args, "imageBase64")?,
                twitter: opt_str(args, "twitter")?,
                telegram: opt_str(args, "telegram")?,
                website: opt_str(args, "website")?,
            };
            let tax = opt_num(args, "taxPct")?;
            let dev = opt_num(args, "devBuy")?.unwrap_or(0.0);
            if !(0.0..=10.0).contains(&dev) {
                return Err(bad("devBuy must be between 0 and 10"));
            }
            let desc = meta.description.clone();
            let own_picture = [&meta.image_url, &meta.image_base64].iter().any(|x| x.as_deref().is_some_and(|x| !x.trim().is_empty()));
            let chain = opt_str(args, "chain")?.unwrap_or_else(|| "base".into());
            let base = |uri: String, image: String, tax_pct: f64| crate::launchpads::Launch {
                wallet: w.clone(),
                chain: chain.clone(),
                name: name.clone(),
                symbol: symbol.clone(),
                uri,
                image,
                description: desc.clone(),
                tax_pct,
            };
            let made = match pad.as_str() {
                "flap" => crate::launchpads::build_flap_launch(ctx.http, base(String::new(), String::new(), tax.unwrap_or(3.0)), meta, dev).await.map_err(ToolError),
                "clanker" | "zora" | "pons" => {
                    let socials = crate::launchpads::Socials { twitter: meta.twitter.clone().unwrap_or_default(), telegram: meta.telegram.clone().unwrap_or_default(), website: meta.website.clone().unwrap_or_default() };
                    let (uri, image) = crate::pumpmeta::save(ctx.http, ctx.index.db.as_ref(), meta).await.map_err(ToolError)?;
                    match pad.as_str() {
                        "clanker" => on_heap(|| crate::launchpads::build_clanker_launch(ctx.http, base(uri, image, tax.unwrap_or(3.0)))).await,
                        "zora" => on_heap(|| crate::launchpads::build_zora_launch(ctx.http, base(uri, image, 0.0))).await,
                        _ => on_heap(|| crate::launchpads::build_pons_launch(ctx.http, base(uri, image, tax.unwrap_or(0.0)), socials, dev)).await,
                    }
                    .map_err(ToolError)
                }
                _ => Err(bad("launchpad must be clanker, zora, pons or flap (Pump on Solana is build_pump_launch)")),
            };
            made.map(|r| crate::launchpads::show_coin(r, &desc, own_picture))
        }
        "wallet_positions" => match args.get("address").or(args.get("wallet")).and_then(|v| v.as_str()).map(str::trim).filter(|w| crate::solana::is_address(w)) {
            Some(w) => crate::soldex::positions_tool(ctx.http, w).await.map_err(ToolError),
            None => on_heap(|| crate::positions::wallet_positions(args, ctx)).await,
        },
        "wallet_tokens" | "token_balance" => {
            let w = opt_str(args, "wallet")?.unwrap_or_default().trim().to_string();
            // A Solana wallet: its tokens from the Solana portfolio read, in the same shape as the EVM answer.
            if name == "wallet_tokens" && crate::solana::is_address(&w) {
                let p = crate::solana::portfolio(ctx.http, &w).await.map_err(ToolError)?;
                let min_usd = opt_num(args, "minUsd")?.unwrap_or(0.0);
                let search = opt_str(args, "search")?.map(|s| s.to_lowercase());
                let tokens: Vec<Value> = p["walletTokens"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|t| t["usd"].as_f64().unwrap_or(0.0) >= min_usd)
                    .filter(|t| search.as_ref().is_none_or(|q| ["symbol", "name", "address"].iter().any(|k| t[*k].as_str().is_some_and(|v| v.to_lowercase().contains(q.as_str())))))
                    .cloned()
                    .collect();
                let total: f64 = tokens.iter().filter_map(|t| t["usd"].as_f64()).sum();
                return Ok(json!({ "wallet": w, "chain": "Solana", "totalUsd": (total * 100.0).round() / 100.0, "tokens": tokens, "notes": p["notes"] }));
            }
            if !crate::launchpads::is_addr(&w) {
                return Err(bad("wallet must be a 0x address, a Solana address or an ENS name"));
            }
            let chain = match opt_str(args, "chain")? {
                Some(c) => Some(crate::lite::token_chain_id(&c).filter(|id| crate::swap::rpc_url(*id).is_some()).ok_or_else(|| bad(&format!("Unknown chain \"{c}\"")))?),
                None => None,
            };
            if name == "token_balance" {
                let chain = chain.ok_or_else(|| bad("chain is required"))?;
                let token = opt_str(args, "token")?.ok_or_else(|| bad("token is required"))?;
                return crate::tokens::token_balance(ctx.http, &w, chain, &token).await.map_err(ToolError);
            }
            let search = opt_str(args, "search")?;
            // Internal: the quick first read of a new wallet (main chains only), from the wallet cache.
            if args.get("_mainChains").and_then(|v| v.as_bool()) == Some(true) {
                let mut v = crate::tokens::wallet_tokens_on(ctx.http, &w, crate::tokens::MAIN_CHAINS.to_vec(), None, 0.01).await;
                v["note"] = json!("Balances on the main chains (Ethereum, Base, Arbitrum, Optimism, BNB Chain, Polygon, Robinhood Chain, Unichain), read first so the answer is quick.");
                return Ok(v);
            }
            Ok(crate::tokens::wallet_tokens(ctx.http, &w, chain, search.as_deref(), opt_num(args, "minUsd")?.unwrap_or(0.0)).await)
        }
        "build_btb" => {
            let w = opt_str(args, "wallet")?.unwrap_or_default().trim().to_string();
            if !crate::launchpads::is_addr(&w) {
                return Err(bad("wallet must be a 0x address"));
            }
            let action = opt_str(args, "action")?.unwrap_or_default();
            let count = opt_num(args, "count")?.map(|c| c.max(1.0) as u64);
            crate::btb::build(ctx.http, &w, &action, count, opt_str(args, "amount")?).await.map_err(ToolError)
        }
        "build_launch_claim" => {
            let w = opt_str(args, "wallet")?.unwrap_or_default().trim().to_string();
            if !crate::launchpads::is_addr(&w) {
                return Err(bad("wallet must be a 0x address"));
            }
            Ok(crate::launchpads::build_launch_claim(ctx.http, &w).await)
        }
        "build_swap" => on_heap(|| crate::builders::build_swap(args, ctx)).await,
        "build_pendle" => on_heap(|| crate::pendle_build::build(args, ctx)).await,
        "options_markets" => on_heap(|| crate::options::markets(args, ctx.http)).await,
        "option_positions" => on_heap(|| crate::options::positions(args, ctx.http)).await,
        "build_option" => on_heap(|| crate::options::build(args, ctx)).await,
        "build_morpho_loan" => on_heap(|| crate::pt_loop::build(args, ctx)).await,
        "build_revoke" => on_heap(|| crate::revoke::build(args, ctx)).await,
        "build_send" => on_heap(|| crate::send::build(args, ctx)).await,
        "build_bundle" => on_heap(|| crate::bundle::build(args, ctx)).await,
        "build_sell_many" => on_heap(|| crate::sellmany::build(args, ctx)).await,
        "sell_many_status" => on_heap(|| crate::sellmany::status(args, ctx)).await,
        "build_add_liquidity" => on_heap(|| crate::builders::build_add_liquidity(args, ctx)).await,
        "build_zap_liquidity" => on_heap(|| crate::autotools::zap(args, ctx)).await,
        "position_details" => on_heap(|| crate::positions::manage::details(args, ctx)).await,
        "build_manage_position" => on_heap(|| crate::positions::manage::build(args, ctx)).await,
        "build_auto_manage" => on_heap(|| crate::autostart::build(args, ctx)).await,
        "build_bridge_and_zap" => on_heap(|| crate::autotools::bridge_and_zap(args, ctx)).await,
        "pools_by_key" | "follow_pools" | "unfollow_pools" | "followed_pools" => on_heap(|| crate::follow::dispatch(name, args, ctx)).await,
        "create_alert" | "list_alerts" | "delete_alert" | "connect_telegram" | "disconnect_telegram" => on_heap(|| crate::alerts::dispatch(name, args, ctx)).await,
        "create_webhook" | "list_webhooks" | "delete_webhook" => on_heap(|| crate::webhooks::dispatch(name, args, ctx)).await,
        "wallet_pnl" => on_heap(|| crate::pnl::wallet_pnl(args, ctx)).await,
        "auto_manage_status" => on_heap(|| crate::autotools::status(args, ctx)).await,
        "auto_manage_setup" => crate::autotools::setup(args),
        "smart_lps" => on_heap(|| crate::autotools::smart_lps(args, ctx)).await,
        "build_lend" => on_heap(|| crate::builders::build_lend(args, ctx)).await,
        "build_withdraw" => on_heap(|| crate::builders::build_withdraw(args, ctx)).await,
        "build_vault_deposit" => on_heap(|| crate::builders::build_vault_deposit(args, ctx)).await,
        "build_vault_withdraw" => on_heap(|| crate::builders::build_vault_withdraw(args, ctx)).await,
        "build_bridge" => on_heap(|| crate::builders::build_bridge(args, ctx)).await,
        _ => Err(ToolError(format!("Tool {name} not found"))),
    }
}

/// Pools with likely wash trading, impossible 24h fees (>25% of TVL in one day), or scam fee tiers (>=5%).
pub(crate) fn is_poisoned_pool(p: &Pool, r: &Risk) -> bool {
    let washed = r.reasons.iter().any(|x| x.contains("wash"));
    let fake_fees = p.tvl() > 0.0 && p.fees_24h_usd.unwrap_or(0.0) > p.tvl() * 0.25;
    let scam_fee_tier = crate::pools::fee_pct(p).is_some_and(|f| f >= 5.0);
    washed || fake_fees || scam_fee_tier
}

fn top_pools(a: &Map<String, Value>, snap: &Snapshot) -> Result<Value, ToolError> {
    let chain = opt_str(a, "chain")?.map(|c| chain_key(&c));
    let worst = max_risk(a)?;
    let min_tvl = opt_num(a, "minTvlUsd")?.unwrap_or(100_000.0);
    if min_tvl < 0.0 {
        return Err(bad("minTvlUsd must be 0 or more"));
    }
    let max_tvl = opt_num(a, "maxTvlUsd")?;
    let min_vol = opt_num(a, "minVolume24hUsd")?;
    let min_fees = opt_num(a, "minFees24hUsd")?;
    let min_apr = opt_num(a, "minAprPct")?;
    let max_apr = opt_num(a, "maxAprPct")?;
    let stable_only = opt_bool(a, "stableOnly")?.unwrap_or(false);
    let addable_only = opt_bool(a, "canAddOnBtb")?.unwrap_or(false);
    let sort = opt_str(a, "sortBy")?.unwrap_or_else(|| "apr".into());
    let key: fn(&Pool) -> f64 = match sort.as_str() {
        "apr" => headline_apr,
        "realApr" => crate::pools::real_apr_pct,
        "realApr7d" => crate::pools::real_apr_7d_pct,
        "tvl" => |p| p.tvl(),
        "volume" => |p| p.volume_24h_usd.unwrap_or(0.0),
        "fees" => |p| p.fees_24h_usd.unwrap_or(0.0),
        _ => return Err(bad("sortBy must be apr, realApr, realApr7d, tvl, volume or fees")),
    };
    let n = limit(a, 50.0, 10)?;
    let offset = opt_num(a, "offset")?.unwrap_or(0.0).max(0.0) as usize;
    let dex = opt_str(a, "dex")?.map(|d| d.to_lowercase().replace(['-', '_'], " ")).filter(|d| !d.trim().is_empty());
    let query = opt_str(a, "query")?.or(opt_str(a, "token")?).filter(|q| !q.trim().is_empty());
    let rwa_only = opt_bool(a, "rwaOnly")?.unwrap_or(false);
    let (category, now) = (category(a)?, chrono::Utc::now().timestamp());
    let known_only = opt_bool(a, "knownCoinsOnly")?.unwrap_or(false);
    let base: Vec<&Pool> = match &query {
        Some(q) => search(&snap.pools, q),
        None => snap.pools.iter().collect(),
    };
    let mut rows: Vec<(&Pool, &Risk)> = base
        .into_iter()
        .filter(|p| chain.as_ref().is_none_or(|c| &chain_key(&p.chain) == c) && p.tvl() >= min_tvl && (!stable_only || p.stable()))
        .filter(|p| max_tvl.is_none_or(|mx| p.tvl() <= mx))
        .filter(|p| min_vol.is_none_or(|mv| p.volume_24h_usd.unwrap_or(0.0) >= mv))
        .filter(|p| min_fees.is_none_or(|mf| p.fees_24h_usd.unwrap_or(0.0) >= mf))
        .filter(|p| min_apr.is_none_or(|ma| headline_apr(p) >= ma) && max_apr.is_none_or(|mx| headline_apr(p) <= mx))
        .filter(|p| !addable_only || crate::pools::addable(p))
        .filter(|p| dex.as_ref().is_none_or(|d| dex_label(p).to_lowercase().replace('-', " ").contains(d.trim())))
        .filter(|p| !rwa_only || pool_rwa(p).is_some())
        .filter(|p| category.is_none_or(|c| c.holds(p, now)) && (!known_only || crate::categories::known_coins(p)))
        .map(|p| (p, pool_risk_ref(p)))
        .filter(|(_, r)| LETTERS.iter().position(|l| *l == r.grade).unwrap_or(4) <= worst)
        .collect();
    // Ranking by volume, fees, or APR leaves out likely wash trading and spoofed-fee scam pools
    // (unless the user explicitly searched for a specific token via `query`).
    let before = rows.len();
    if query.is_none() && matches!(sort.as_str(), "volume" | "fees" | "apr" | "realApr" | "realApr7d") {
        rows.retain(|(p, r)| !is_poisoned_pool(p, r));
    }
    let washed = before - rows.len();
    rows.sort_by(|x, y| by_desc(key(x.0), key(y.0)));
    let total = rows.len();
    let rows: Vec<&(&Pool, &Risk)> = rows.iter().skip(offset).take(n).collect();
    let list: Vec<Value> = rows.iter().map(|(p, r)| {
        let mut b = brief(p, r);
        if let Some(x) = pool_rwa(p) { b["rwa"] = x; }
        b
    }).collect();
    let mut out = json!({ "updatedAt": updated(snap), "count": rows.len(), "total": total, "offset": offset, "pools": list });
    if let Some(c) = category {
        out["category"] = c.told();
    }
    if washed > 0 {
        out["note"] = json!(format!("{washed} pool(s) with likely wash trading or abnormal 24h fees/fee tiers are left out of this {sort} ranking."));
    }
    Ok(out)
}

const CATEGORY_DESC: &str = "Only this kind of pool; the answer repeats what it means. stablecoins: two US dollar stablecoins (the same as stableOnly). blue_chip: both coins are BTC, ETH, SOL, BNB, USDC or USDT, or a well known wrapped or staked form, by contract address. correlated: both coins follow the same price (ETH with staked ETH, two BTC wraps, two stablecoins of one currency), by contract address. new: created in the last 30 days, where the date is known.";

fn category(a: &Map<String, Value>) -> Result<Option<crate::categories::Category>, ToolError> {
    opt_str(a, "category")?.filter(|c| !c.trim().is_empty()).map(|c| crate::categories::Category::parse(&c)).transpose()
}

fn search_pools(a: &Map<String, Value>, snap: &Snapshot) -> Result<Value, ToolError> {
    let query = opt_str(a, "query")?.filter(|q| !q.is_empty()).ok_or_else(|| bad("query is required"))?;
    let chain = opt_str(a, "chain")?.map(|c| chain_key(&c));
    let n = limit(a, 50.0, 10)?;
    let (category, now) = (category(a)?, chrono::Utc::now().timestamp());
    let mut hits: Vec<&Pool> = search(&snap.pools, &query).into_iter().filter(|p| chain.as_ref().is_none_or(|c| &chain_key(&p.chain) == c) && category.is_none_or(|c| c.holds(p, now))).collect();
    hits.sort_by(|x, y| by_desc(x.tvl(), y.tvl()));
    let matches = hits.len();
    let mut out = json!({ "matches": matches, "pools": hits.iter().take(n).map(|p| brief(p, pool_risk_ref(p))).collect::<Vec<_>>() });
    if let Some(c) = category {
        out["category"] = c.told();
    }
    Ok(out)
}

/// The real world asset on one side of a pool, if any: { symbol, type, issuer }.
pub fn pool_rwa(p: &Pool) -> Option<Value> {
    let syms: Vec<&str> = p.pair.split('-').collect();
    (0..syms.len().max(p.tokens().len())).find_map(|i| {
        crate::rwa::match_token(p.tokens().get(i).map(|s| s.as_str()), syms.get(i).copied().unwrap_or(""))
    }).map(|(symbol, kind, issuer)| json!({ "symbol": symbol, "type": kind, "issuer": issuer }))
}

/// "Uniswap V3", "Aero Slipstream": the DEX name and version as pools show it (renamed brands shown by their new name).
pub fn dex_label(p: &Pool) -> String {
    let base = crate::web::shown_dex(&p.dex.clone().unwrap_or_else(|| p.project.clone()));
    let ver = p.version.clone().unwrap_or_default();
    if ver.is_empty() || base.to_lowercase().contains(&ver.to_lowercase()) {
        base
    } else {
        format!("{base} {ver}")
    }
}

fn dex_summary(a: &Map<String, Value>, snap: &Snapshot) -> Result<Value, ToolError> {
    let chain = opt_str(a, "chain")?.map(|c| chain_key(&c));
    let min_tvl = opt_num(a, "minTvlUsd")?.unwrap_or(10_000.0).max(0.0);
    let mut groups: indexmap::IndexMap<String, Vec<&Pool>> = indexmap::IndexMap::new();
    for p in &snap.pools {
        if chain.as_ref().is_none_or(|c| &chain_key(&p.chain) == c) && p.tvl() >= min_tvl {
            groups.entry(dex_label(p)).or_default().push(p);
        }
    }
    let mut rows: Vec<Value> = groups
        .into_iter()
        .map(|(dex, ps)| {
            // A pool reporting more than $1T is a broken feed row, not money: left out of the total.
            let tvl: f64 = ps.iter().map(|p| p.tvl()).filter(|t| *t < 1e12).sum();
            // The DEX's logo: the one most of its pools carry.
            let logo = {
                let mut c: indexmap::IndexMap<&str, usize> = indexmap::IndexMap::new();
                for l in ps.iter().filter_map(|p| p.dex_logo.as_deref()) { *c.entry(l).or_default() += 1; }
                c.into_iter().max_by_key(|x| x.1).map(|x| x.0.to_string())
            };
            // Likely wash or bot volume is left out of the fee and volume totals (its fees are not real LP income).
            // So are pools claiming more than 5% of their TVL in fees in one day (1,825% a year): not real LP income.
            let real: Vec<&&Pool> = ps.iter().filter(|p| !pool_risk_ref(p).reasons.iter().any(|r| r.contains("wash")) && p.fees_24h_usd.unwrap_or(0.0) <= p.tvl() * 0.05).collect();
            let real_tvl: f64 = real.iter().map(|p| p.tvl()).sum();
            let fees: f64 = real.iter().filter_map(|p| p.fees_24h_usd).sum();
            let vol: f64 = real.iter().filter_map(|p| p.volume_24h_usd).sum();
            let washed = ps.len() - real.len();
            let mut aprs: Vec<f64> = ps.iter().map(|p| headline_apr(p)).filter(|x| x.is_finite()).collect();
            let mut chains: Vec<&str> = ps.iter().map(|p| p.chain.as_str()).collect();
            chains.sort();
            chains.dedup();
            let top = real.iter().max_by(|x, y| x.fees_24h_usd.unwrap_or(0.0).total_cmp(&y.fees_24h_usd.unwrap_or(0.0)));
            json!({
                "dex": dex, "logo": logo, "pools": ps.len(), "chains": chains,
                "tvlUsd": num(js_round(tvl)), "volume24hUsd": num(js_round(vol)), "fees24hUsd": num(js_round(fees)),
                "feeAprPct": if real_tvl > 0.0 { num(round2(fees * 365.0 / real_tvl * 100.0)) } else { Value::Null },
                "washPoolsLeftOut": washed,
                "medianAprPct": num(round2(median(&mut aprs).unwrap_or(0.0))),
                "tvlWeightedAprPct": if tvl > 0.0 { num(round2(ps.iter().map(|p| { let x = headline_apr(p); if x.is_finite() { x * p.tvl() } else { 0.0 } }).sum::<f64>() / tvl)) } else { Value::Null },
                "topPool": top.map(|p| brief(p, pool_risk_ref(p))),
            })
        })
        .collect();
    rows.sort_by(|x, y| by_desc(x["tvlUsd"].as_f64().unwrap_or(0.0), y["tvlUsd"].as_f64().unwrap_or(0.0)));
    Ok(json!({ "updatedAt": updated(snap), "count": rows.len(), "dexes": rows,
        "notes": ["feeAprPct is the whole DEX's last-day fees over its TVL, a year at that pace: what an average LP across all its pools earned, before rewards. Pools with likely wash volume, or claiming over 5% of their TVL in fees in a day, are left out (washPoolsLeftOut).", "Pools under minTvlUsd are left out."] }))
}

fn chain_summary(a: &Map<String, Value>, snap: &Snapshot) -> Result<Value, ToolError> {
    let want = opt_str(a, "chain")?;
    let c = want.as_ref().map(|c| chain_key(c));
    let mut groups: indexmap::IndexMap<&str, Vec<&Pool>> = indexmap::IndexMap::new();
    for p in &snap.pools {
        if c.as_ref().is_none_or(|c| &chain_key(&p.chain) == c) {
            groups.entry(p.chain.as_str()).or_default().push(p);
        }
    }
    let sum = |ps: &[&Pool]| {
        let tvl: f64 = ps.iter().map(|p| p.tvl()).sum();
        let mut aprs: Vec<f64> = ps.iter().map(|p| headline_apr(p)).filter(|x| x.is_finite()).collect();
        // Cap extreme single-pool APR outliers (e.g. thin/wash pools) at 500% in the TVL-weighted average.
        let weighted = if tvl != 0.0 {
            num(round2(ps.iter().map(|p| headline_apr(p).clamp(0.0, 500.0) * p.tvl()).sum::<f64>() / tvl))
        } else {
            Value::Null
        };
        json!({
            "pools": ps.len(),
            "tvlUsd": num(js_round(tvl)),
            "medianAprPct": num(round2(median(&mut aprs).unwrap_or(0.0))),
            "tvlWeightedAprPct": weighted,
        })
    };
    let mut list: Vec<(&str, Vec<&Pool>)> = groups.into_iter().collect();
    list.sort_by(|x, y| y.1.len().cmp(&x.1.len()));
    if list.is_empty() {
        return Err(ToolError(format!("No pools on \"{}\". Chains: {}.", want.unwrap_or_default(), snap.chains.join(", "))));
    }
    let chains: Vec<Value> = list
        .iter()
        .map(|(chain, ps)| {
            let stable: Vec<&Pool> = ps.iter().copied().filter(|p| p.stable()).collect();
            json!({ "chain": chain, "logo": crate::logos::chain_logo_path(chain), "all": sum(ps), "stablePairs": sum(&stable) })
        })
        .collect();
    Ok(json!({ "updatedAt": updated(snap), "chains": chains }))
}


// ---- one pool ----

fn pool_props() -> Value {
    json!({
        "chain": { "type": "string", "description": "Chain of the pool (not needed when pool is a key like \"base:0x…\")." },
        "pool": { "type": "string", "description": "The pool: its key from another tool (\"base:0x…\") or its address / Uniswap V4 pool id." }
    })
}

const NOT_FOUND: &str = "Pool not found. Use search_pools or top_pools to get its key.";

fn pool_arg<'a>(a: &Map<String, Value>, snap: &'a Snapshot) -> Result<&'a Pool, ToolError> {
    let id = opt_str(a, "pool")?.ok_or_else(|| bad("pool is required"))?;
    let chain = opt_str(a, "chain")?;
    find_pool(&snap.pools, chain.as_deref(), &id).ok_or_else(|| ToolError(NOT_FOUND.into()))
}

fn positive(a: &Map<String, Value>, k: &str) -> Result<Option<f64>, ToolError> {
    match opt_num(a, k)? {
        Some(n) if n <= 0.0 => Err(bad(format!("{k} must be above 0"))),
        other => Ok(other),
    }
}

/// The token's safety grade from our own scans (scan.rs) of the last 24 hours, or None. A scan this server ran is known at
/// once; the look into Postgres is kept 10 minutes per token (also when there is no scan, the common case).
pub async fn token_grade(ctx: &Ctx<'_>, chain_id: Option<i64>, token: &str) -> Option<TokenGrade> {
    if let Some(g) = crate::scan::grade_now(chain_id?, token) {
        return Some(g);
    }
    // One shared read per token: callers arriving while it runs wait for the same answer.
    type Cell = std::sync::Arc<tokio::sync::OnceCell<Option<TokenGrade>>>;
    static CACHE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<(i64, String), (std::time::Instant, Cell)>>> = std::sync::LazyLock::new(Default::default);
    let key = (chain_id?, token.to_lowercase());
    let cell: Cell = {
        let mut c = CACHE.lock().unwrap();
        match c.get(&key) {
            Some((at, cell)) if at.elapsed() < std::time::Duration::from_mins(10) => cell.clone(),
            _ => {
                if c.len() > 20_000 {
                    c.retain(|_, (at, _)| at.elapsed() < std::time::Duration::from_mins(10));
                }
                let cell = Cell::default();
                c.insert(key.clone(), (std::time::Instant::now(), cell.clone()));
                cell
            }
        }
    };
    cell.get_or_init(|| crate::scan::grade_stored(ctx.index.db.as_ref(), key.0, &key.1)).await.clone()
}

async fn details(p: &Pool, ctx: &Ctx<'_>) -> Value {
    let chain_id = chain_id_of(p);
    let tokens: Vec<String> = p.tokens().iter().take(2).cloned().collect();
    let grades: Vec<Option<TokenGrade>> = futures::future::join_all(tokens.iter().map(|t| token_grade(ctx, chain_id, t))).await;
    let risk = pool_risk_with(p, &grades);
    let symbols: Vec<&str> = p.pair.split('-').collect();
    let mut out = brief(p, &risk);
    let m = out.as_object_mut().expect("object");
    m.insert("riskReasons".into(), json!(if risk.reasons.is_empty() { vec!["no deductions".to_string()] } else { risk.reasons.clone() }));
    m.insert(
        "tokens".into(),
        Value::Array(
            tokens
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let safety = match &grades[i] {
                        Some(g) => json!({ "score": jnum(g.score), "honeypot": g.honeypot, "flags": g.flags, "scannedAt": iso(g.scanned_at) }),
                        None => json!({
                            "score": null,
                            "note": "Not scanned in the last 24 hours. A scan on btb.finance checks contract powers, taxes, holders and liquidity.",
                            "scanLink": scan_link(&chain_slug(&p.chain), t),
                        }),
                    };
                    json!({ "address": t, "symbol": symbols.get(i).map(|s| json!(s)).unwrap_or(Value::Null), "safety": safety })
                })
                .collect(),
        ),
    );
    m.insert(
        "merklRewards".into(),
        match &p.merkl {
            Some(k) => json!({ "aprPct": num(round2(k.apr.unwrap_or(f64::NAN))), "rewards": k.reward_symbols, "dailyRewardsUsd": num(js_round(k.daily_rewards_usd.unwrap_or(f64::NAN))) }),
            None => Value::Null,
        },
    );
    m.insert("apyChange1dPct".into(), jnum(p.apy_change_1d));
    m.insert("statsUpdatedAt".into(), crate::pools::stats_time(p));
    m.insert("poolAddressOrId".into(), json!(p.id));
    m.insert("liquidityModel".into(), json!(p.liquidity_model));
    m.insert("chainId".into(), chain_id.map(|c| json!(c)).unwrap_or(Value::Null));
    out
}

async fn compare_pools(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let keys: Vec<String> = match a.get("pools") {
        Some(Value::Array(v)) if v.iter().all(Value::is_string) => v.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect(),
        _ => return Err(bad("pools must be a list of pool keys")),
    };
    if !(1..=6).contains(&keys.len()) {
        return Err(bad("pools must list 1 to 6 pool keys"));
    }
    let found: Vec<Option<&Pool>> = keys.iter().map(|k| find_pool(&ctx.snap.pools, None, k)).collect();
    let missing: Vec<&str> = keys.iter().zip(&found).filter(|(_, f)| f.is_none()).map(|(k, _)| k.as_str()).collect();
    if !missing.is_empty() {
        return Err(ToolError(format!("Not found: {}. Use keys from search_pools or top_pools.", missing.join(", "))));
    }
    let mut rows: Vec<Value> = futures::future::join_all(found.iter().map(|p| details(p.expect("found"), ctx))).await;
    let picked: Vec<&Pool> = found.iter().flatten().copied().collect();
    let yours = crate::pairwhere::compare_for(a, &picked, &mut rows)?;
    let f = |r: &Value, k: &str| r[k].as_f64().unwrap_or(0.0);
    let best = |score: &dyn Fn(&Value) -> f64| {
        let mut b = &rows[0];
        for r in &rows[1..] {
            if score(r) > score(b) {
                b = r;
            }
        }
        b["key"].clone()
    };
    let leaders = json!({
        "highestApr": best(&|r| f(r, "aprPct")),
        "lowestRisk": best(&|r| f(r, "riskScore")),
        "deepestTvl": best(&|r| f(r, "tvlUsd")),
        "mostFees24h": best(&|r| f(r, "fees24hUsd")),
        "bestAprPerRisk": best(&|r| f(r, "aprPct") * (f(r, "riskScore") / 100.0)),
    });
    Ok(json!({ "answer": yours, "pools": rows, "leaders": leaders }))
}

/// What `amount_usd` in this pool might earn over `days`, from its APR and, separately, from its last day of fees.
fn estimate(p: &Pool, amount_usd: f64, days: f64) -> Value {
    let apr = headline_apr(p);
    let by_apr = amount_usd * (apr / 100.0) * (days / 365.0);
    let share = amount_usd / (p.tvl() + amount_usd);
    let by_fees = p.fees_24h_usd.map(|f| f * share * days);
    json!({
        "pool": pool_key(p), "pair": p.pair, "amountUsd": num(amount_usd), "days": num(days), "aprPct": num(round2(apr)),
        "earnUsdAtApr": num(round2(by_apr)),
        "earnUsdFromLast24hFeesFullRange": by_fees.map(|x| num(round2(x))).unwrap_or(Value::Null),
        "yourShareOfPoolPct": num(round2(share * 100.0)),
        "vsHoldPctOverMeasuredWindow": p.range_yield.as_ref().map(|r| num(round2(r.net_pct.unwrap_or(f64::NAN)))).unwrap_or(Value::Null),
        "notes": [
            "The APR figure assumes the APR holds and, for a range APR, that a ±5 % range is reset when price leaves it (auto-management does this).",
            "The fee figure is a full-range position sharing the last 24 h of fees pro rata; a concentrated range earns more while in range.",
            if p.stable() { "Stable pair: little impermanent loss." } else { "Not a stable pair: price moves can lose more than the fees earn (impermanent loss)." },
            "Estimates, not promises, and not financial advice.",
        ],
    })
}

/// Shared filter for `best_pools_for` and `lp_plan` (excludes wash/poisoned pools at the API & MCP level).
fn filtered<'a>(snap: &'a Snapshot, chain: Option<&str>, worst: usize, min_tvl: f64, stable_only: bool) -> Vec<(&'a Pool, &'a Risk)> {
    let c = chain.map(chain_key);
    snap.pools
        .iter()
        .filter(|p| c.as_ref().is_none_or(|c| &chain_key(&p.chain) == c) && p.tvl() >= min_tvl && (!stable_only || p.stable()))
        .map(|p| (p, pool_risk_ref(p)))
        .filter(|(p, r)| LETTERS.iter().position(|l| *l == r.grade).unwrap_or(4) <= worst && !is_poisoned_pool(p, r))
        .collect()
}

fn best_pools_for(a: &Map<String, Value>, snap: &Snapshot) -> Result<Value, ToolError> {
    let amount = positive(a, "amountUsd")?.ok_or_else(|| bad("amountUsd is required"))?;
    let chain = opt_str(a, "chain")?;
    let worst = max_risk(a)?;
    let stable_only = opt_bool(a, "stableOnly")?.unwrap_or(false);
    let n = limit(a, 20.0, 5)?;
    let mut rows = filtered(snap, chain.as_deref(), worst, f64::max(100_000.0, amount * 50.0), stable_only);
    rows.sort_by(|x, y| by_desc(headline_apr(x.0), headline_apr(y.0)));
    rows.truncate(n);
    let pools: Vec<Value> = rows
        .iter()
        .map(|(p, r)| {
            let mut b = brief(p, r);
            b["yearlyEarnUsdAtApr"] = num(round2(amount * headline_apr(p) / 100.0));
            b
        })
        .collect();
    Ok(json!({ "amountUsd": num(amount), "pools": pools }))
}

async fn token_safety(a: &Map<String, Value>, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    let chain = opt_str(a, "chain")?.ok_or_else(|| bad("chain is required"))?;
    let token = opt_str(a, "token")?.ok_or_else(|| bad("token is required"))?;
    if token.len() != 42 || !token.starts_with("0x") || !token[2..].chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(bad("token must be a 0x address"));
    }
    let chain_id: Option<i64> = if !chain.is_empty() && chain.chars().all(|c| c.is_ascii_digit()) {
        chain.parse().ok()
    } else {
        match chain_key(&chain).as_str() {
            "ethereum" => Some(1), "base" => Some(8453), "bnbchain" => Some(56), "robinhoodchain" => Some(4663),
            "arbitrum" => Some(42161), "optimism" => Some(10), "polygon" => Some(137), "unichain" => Some(130), _ => None,
        }
    };
    let slug = match chain_id {
        Some(1) => "ethereum".to_string(), Some(8453) => "base".into(), Some(56) => "bsc".into(), Some(4663) => "robinhood".into(),
        _ => chain_slug(&chain),
    };
    let link = scan_link(&slug, &token);
    Ok(match token_grade(ctx, chain_id, &token).await {
        Some(g) => json!({
            "token": g.token, "symbol": g.symbol, "score": jnum(g.score), "flags": g.flags, "honeypot": g.honeypot,
            "scannedAt": iso(g.scanned_at), "proxy": g.proxy, "lpLockedPct": jnum(g.lp_locked_pct), "link": link,
        }),
        None => json!({ "scanned": false, "note": "No scan in the last 24 hours. token_scan runs a full one.", "link": link }),
    })
}

/// convex/autoRebalanceConfig.ts: rebalance price per chain (USD) and checks per day at the hourly default.
fn rebalance_usd(chain_id: Option<i64>) -> Option<f64> {
    match chain_id {
        Some(8453) => Some(0.1),
        Some(4663) => Some(0.5),
        _ => None,
    }
}

fn lp_plan(a: &Map<String, Value>, snap: &Snapshot) -> Result<Value, ToolError> {
    let amount = positive(a, "amountUsd")?.ok_or_else(|| bad("amountUsd is required"))?;
    let chain = opt_str(a, "chain")?;
    let worst = match opt_str(a, "maxRisk")? {
        None => 1,
        Some(_) => max_risk(a)?,
    };
    let stable_only = opt_bool(a, "stableOnly")?.unwrap_or(false);
    let n = match opt_num(a, "pools")? {
        None => 3.0,
        Some(x) if x.fract() == 0.0 && (1.0..=8.0).contains(&x) => x,
        Some(_) => return Err(bad("pools must be a whole number from 1 to 8")),
    };
    let per = amount / n;
    let mut rows = filtered(snap, chain.as_deref(), worst, f64::max(250_000.0, per * 50.0), stable_only);
    // A plan is for money meant to stay: APRs that cannot last, pools that lost to holding, and pools whose fees could
    // not pay the APR are left out; the rest rank by APR (counted at most at what the fees can pay) times safety.
    rows.retain(|(p, _)| {
        let apr = headline_apr(p);
        let fee_apr = p.fees_24h_usd.map(|f| f * 365.0 / p.tvl().max(1.0) * 100.0);
        apr > 0.0 && apr <= 150.0 && p.range_yield.as_ref().and_then(|r| r.net_pct).is_none_or(|n| n >= 0.0) && fee_apr.is_none_or(|f| f >= 1.0)
    });
    // Ranked on the full-range fee APR: what the money earns without anyone resetting a range.
    let key = |p: &Pool, r: &Risk| crate::rangesim::passive_apr(p) * r.score as f64;
    rows.sort_by(|x, y| by_desc(key(x.0, x.1), key(y.0, y.1)));
    let mut seen = std::collections::HashSet::new();
    let picks: Vec<(&Pool, &Risk)> = rows
        .into_iter()
        .filter(|(p, _)| {
            let mut syms: Vec<String> = p.pair.split('-').map(|s| s.to_uppercase()).collect();
            syms.sort();
            seen.insert(syms.join("-"))
        })
        .take(n as usize)
        .collect();
    if picks.is_empty() {
        return Err(ToolError("No pools pass these limits. Allow a worse risk grade, another chain, or a smaller amount.".into()));
    }
    let each = amount / picks.len() as f64;
    let rows: Vec<Value> = picks
        .iter()
        .map(|(p, r)| {
            let mut b = brief(p, r);
            b["allocateUsd"] = num(round2(each));
            // Never more than about half of all the fees the pool earns: a deposit cannot take the whole pool's income.
            let passive = crate::rangesim::passive_apr(p);
            b["passiveAprPct"] = num(round2(passive));
            b["activeAprNote"] = json!(format!("aprPct ({}%) is what a ±5% range earned while kept in range: it needs resetting whenever the price leaves it. passiveAprPct is a ±20% range left alone for a year (lp_range_sim compares widths).", crate::pools::num_text(round2(headline_apr(p)))));
            let at_apr = each * passive / 100.0;
            let cap = p.fees_24h_usd.map(|f| f * 365.0 * 0.5);
            let yearly = cap.map_or(at_apr, |c| at_apr.min(c));
            b["yearlyEarnUsdAtApr"] = num(round2(yearly));
            if yearly < at_apr {
                b["earnNote"] = json!(format!("Capped: the APR would mean ${} a year, more than half of all the fees this pool earns (${} a year).", crate::pools::num_text(round2(at_apr)), crate::pools::num_text(round2(p.fees_24h_usd.unwrap_or(0.0) * 365.0))));
            }
            b["autoManage"] = match rebalance_usd(chain_id_of(p)) {
                Some(usd) => json!({ "available": true, "checkBtbPerDayHourly": 24, "rebalanceUsd": num(usd) }),
                None => json!({ "available": false }),
            };
            b
        })
        .collect();
    let yearly: f64 = rows.iter().map(|r| r["yearlyEarnUsdAtApr"].as_f64().unwrap_or(0.0)).sum();
    let managed = rows.iter().filter(|r| r["autoManage"]["available"] == true).count();
    let ethereum = rows.iter().any(|r| r["chain"].as_str() == Some("Ethereum"));
    Ok(json!({
        "amountUsd": num(amount), "pools": rows,
        "blendedAprPct": num(round2((yearly / amount) * 100.0)), "yearlyEarnUsdAtApr": num(round2(yearly)),
        "nextSteps": [
            "Build each deposit with build_zap_liquidity (from one token) or build_add_liquidity, and sign the link.",
            if managed == rows.len() { "Then turn on auto-management for each position (auto_manage_setup gives the cost) so the range is reset when the price leaves it.".to_string() } else if managed > 0 { format!("Auto-management is available for {managed} of these pools (see autoManage); the others need resetting by hand when the price leaves the range.") } else { "Auto-management is not available for these pools: the range has to be reset by hand when the price leaves it, or use a wide range (lp_range_sim compares widths).".to_string() },
        ],
        "costs": if ethereum { "Ethereum gas: each deposit, rebalance and withdrawal costs a few dollars or more, which matters below a few thousand dollars per pool." } else { "Gas on these chains is usually cents." },
        "disclaimer": "Estimates from current APRs, which change. Not financial advice.",
    }))
}

fn add_liquidity_link(a: &Map<String, Value>, snap: &Snapshot) -> Result<Value, ToolError> {
    let p = pool_arg(a, snap)?;
    let amount = positive(a, "amountUsd")?;
    let dex = mint_dex(p);
    let ok = addable(p);
    let mut out = json!({
        "pool": pool_key(p), "pair": p.pair, "chain": p.chain, "link": pool_link(p), "canAddOnBtb": ok, "dex": dex,
        "feePct": jnum(fee_pct(p)), "risk": pool_risk(p).grade.to_string(),
        "steps": if ok {
            json!(["Open the link and connect your wallet.", "Enter the amount; btb.finance suggests a range and shows the APR for it.", "Review and sign the approval and mint transactions in your wallet.", "Optional: turn on auto-management for the new position."])
        } else {
            json!(["btb.finance cannot add to this pool directly yet; the link opens its page with the simulator and the DEX's own page."])
        },
    });
    if let Some(amount) = amount {
        out["estimate"] = estimate(p, amount, 30.0);
    }
    out["safety"] = json!("Nothing is signed or sent by this tool. Check the pool, the tokens and the amounts in your wallet before signing.");
    Ok(out)
}

#[cfg(test)]
mod category_test {
    use super::*;

    #[test]
    fn lists_by_category() {
        let p = |id: &str, pair: &str, a: &str, b: &str, created: Option<f64>| Pool { id: id.into(), chain: "Ethereum".into(), pair: pair.into(), tvl_usd: Some(5e6), volume_24h_usd: Some(1e6), underlying_tokens: Some(vec![a.into(), b.into()]), created_at: created, ..Pool::default() };
        let (eth, usdc, usdt, fake) = ("0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2", "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48", "0xdac17f958d2ee523a2206206994597c13d831ec7", "0x1111111111111111111111111111111111111111");
        let snap = Snapshot { pools: vec![p("0x1", "WETH-USDC", eth, usdc, None), p("0x2", "USDC-USDT", usdc, usdt, None), p("0x3", "PEPE-WETH", fake, eth, Some(chrono::Utc::now().timestamp() as f64 - 86_400.0)), p("0x4", "WETH-USDC", fake, usdc, None)], updated_at: None, chains: vec![] };
        let ask = |v: Value| top_pools(v.as_object().unwrap(), &snap);
        let ids = |v: Value| { let r = ask(v).ok().unwrap(); let mut l: Vec<String> = r["pools"].as_array().unwrap().iter().map(|p| p["key"].as_str().unwrap().replace("ethereum:0x", "")).collect(); l.sort(); assert_eq!(r["total"], l.len()); l.join("") };
        assert_eq!((ids(json!({})), ids(json!({ "category": "" }))), ("1234".into(), "1234".into()));
        assert_eq!((ids(json!({ "category": "stablecoins" })), ids(json!({ "stableOnly": true }))), ("2".into(), "2".into()));
        assert_eq!((ids(json!({ "category": "blue_chip" })), ids(json!({ "category": "correlated" })), ids(json!({ "category": "new" }))), ("12".into(), "2".into(), "3".into()));
        assert_eq!((ids(json!({ "knownCoinsOnly": true })), ids(json!({ "category": "blue_chip", "query": "ETH" }))), ("12".into(), "1".into()));
        assert_eq!(ask(json!({ "category": "new" })).ok().unwrap()["category"]["name"], "new");
        assert!(ask(json!({})).ok().unwrap()["category"].is_null());
        for wrong in [json!({ "category": "gems" }), json!({ "category": 5 }), json!({ "sortBy": "apr7d" })] {
            assert!(ask(wrong).is_err());
        }
        let found = search_pools(json!({ "query": "USDC", "category": "correlated" }).as_object().unwrap(), &snap).ok().unwrap();
        assert_eq!((found["matches"].as_i64(), &found["category"]["name"]), (Some(1), &json!("correlated")));
    }
}
