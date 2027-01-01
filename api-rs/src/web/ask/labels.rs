//! What the person sees while each tool runs: one short phrase per tool or grouped action.
use serde_json::{Map, Value};

fn resolve_name<'a>(tool: &'a str, args: &'a Map<String, Value>) -> &'a str {
    if let Some(act) = args.get("action").and_then(|v| v.as_str()) {
        if let Some(spec) = crate::registry_tools::find_action(tool, act) {
            return spec.legacy;
        }
    }
    tool
}

/// What the person sees while each tool runs, and after, above the answer.
pub(super) fn step_label_for(tool: &str, args: &Map<String, Value>) -> String {
    step_label(resolve_name(tool, args))
}

pub(super) fn step_label(tool: &str) -> String {
    match tool {
        "top_pools" => "Ranked top pools", "search_pools" => "Searched pools", "pool_details" => "Read pool details",
        "compare_pools" => "Compared pools", "pools_by_key" => "Read the pools", "best_pools_for" => "Matched pools to your amount", "where_to_lp" => "Compared the pair on every chain", "chain_summary" => "Summarised chains",
        "estimate_lp_earnings" => "Estimated earnings", "token_safety" => "Checked token safety", "lp_plan" => "Built an LP plan",
        "add_liquidity_link" => "Prepared the deposit", "wallet_positions" => "Read your positions", "auto_manage_status" => "Checked auto-management",
        "get_abi" => "Read the contract", "read_contract" => "Called the contract", "list_protocols" => "Searched protocols",
        "get_protocol" => "Read the protocol", "find_token" => "Looked up the token", "quote_swap" => "Got a live quote",
        "build_tx" => "Built a transaction", "build_swap" => "Built the swap", "build_sell_many" => "Priced the sales", "sell_many_status" => "Checked the sell orders", "build_bridge" => "Built the bridge",
        "build_bridge_and_zap" => "Built the bridge and zap", "build_zap_liquidity" => "Built the LP zap", "build_manage_position" => "Built the position change", "build_auto_manage" => "Built the auto rebalance steps", "position_details" => "Read the position",
        "build_add_liquidity" => "Built the LP deposit", "build_borrow" => "Built the borrow", "build_repay" => "Built the repayment", "build_pendle" => "Built the fixed rate", "options_markets" => "Read the options", "option_positions" => "Read the wallet's options", "build_option" => "Built the option", "build_morpho_loan" => "Built the Morpho loan",
        "build_merkl_claim" => "Built the Merkl claim", "build_pump_launch" => "Built the Pump launch", "build_pump_claim" => "Built the fee claim",
        "build_token_launch" => "Built the token launch", "build_launch_claim" => "Built the launch claim",
        "aero_positions" => "Read the Aero votes", "build_aero_claim" => "Built the Aero claim", "build_aero_allocate" => "Built the Aero allocation", "build_btb" => "Built the BTB transaction", "build_btb_pair_seed" => "Built the pair seed",
        "bridge_status" => "Checked the bridge", "build_lend" => "Built the deposit", "build_withdraw" => "Built the withdrawal",
        "build_vault_deposit" => "Built the vault deposit", "build_vault_withdraw" => "Built the withdrawal", "sign_status" => "Checked what you signed",
        "compare_yield" => "Compared yields", "lending_rates" => "Checked lending rates", "staking_rates" => "Checked staking rates",
        "quick_token_check" => "Checked the token", "wallet_tokens" => "Checked your tokens", "wallet_overview" => "Read your wallet",
        "wallet_portfolio" => "Read your protocols", "tx_status" => "Checked the transaction", "token_price" => "Read the price",
        "pool_price" => "Read the pool price", "aero_allocate" => "Ranked Aero gauges", "staked_yield" => "Measured staked yields", "find_tool" => "Found the right action",
        other => return other.replace('_', " "),
    }.to_string()
}

/// What the agent is doing while a tool runs: shown with the timer in the thinking block.
pub(super) fn step_doing_for(tool: &str, args: &Map<String, Value>) -> String {
    step_doing(resolve_name(tool, args))
}

pub(super) fn step_doing(tool: &str) -> String {
    match tool {
        "top_pools" | "search_pools" | "best_pools_for" => "Ranking pools",
        "pool_details" | "compare_pools" => "Reading pools",
        "lp_range_sim" | "lp_history" | "estimate_lp_earnings" | "lp_plan" => "Working out earnings",
        "token_safety" | "quick_token_check" => "Checking the token",
        "find_token" => "Finding the token",
        "quote_swap" | "build_swap" => "Pricing the swap",
        "build_bridge" | "build_bridge_and_zap" | "bridge_status" => "Checking the bridge",
        "wallet_overview" | "wallet_portfolio" | "wallet_positions" | "wallet_tokens" | "token_balance" => "Reading your wallet",
        "compare_yield" | "lending_rates" | "staking_rates" | "borrow_options" => "Comparing yields",
        "token_price" | "pool_price" | "price" => "Reading prices",
        "dex_summary" | "chain_summary" => "Summarising the market",
        "build" => "Building the steps",
        t if t.starts_with("build_") => "Building the steps",
        _ => "Looking things up",
    }
    .to_string()
}
