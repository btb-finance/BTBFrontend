//! What the person sees while each tool runs: one short phrase per tool.
/// What the person sees while each tool runs, and after, above the answer.
pub(super) fn step_label(tool: &str) -> String {
    match tool {
        "top_pools" => "Ranked top pools", "search_pools" => "Searched pools", "pool_details" => "Read pool details",
        "compare_pools" => "Compared pools", "best_pools_for" => "Matched pools to your amount", "chain_summary" => "Summarised chains",
        "estimate_lp_earnings" => "Estimated earnings", "token_safety" => "Checked token safety", "lp_plan" => "Built an LP plan",
        "add_liquidity_link" => "Prepared the deposit", "wallet_positions" => "Read your positions", "auto_manage_status" => "Checked auto-management",
        "get_abi" => "Read the contract", "read_contract" => "Called the contract", "list_protocols" => "Searched protocols",
        "get_protocol" => "Read the protocol", "find_token" => "Looked up the token", "quote_swap" => "Got a live quote",
        "build_tx" => "Built a transaction", "build_swap" => "Built the swap", "build_bridge" => "Built the bridge",
        "bridge_status" => "Checked the bridge", "build_lend" => "Built the deposit", "build_withdraw" => "Built the withdrawal",
        "build_vault_deposit" => "Built the vault deposit", "build_vault_withdraw" => "Built the withdrawal", "sign_status" => "Checked what you signed",
        "compare_yield" => "Compared yields", "lending_rates" => "Checked lending rates", "staking_rates" => "Checked staking rates",
        "quick_token_check" => "Checked the token", "wallet_tokens" => "Checked your tokens", "wallet_overview" => "Read your wallet",
        "wallet_portfolio" => "Read your protocols", "tx_status" => "Checked the transaction", "token_price" => "Read the price",
        "pool_price" => "Read the pool price", "aero_allocate" => "Ranked Aerodrome gauges",
        other => return other.replace('_', " "),
    }.to_string()
}

/// What the agent is doing while a tool runs: shown with the timer in the thinking block.
pub(super) fn step_doing(tool: &str) -> String {
    match tool {
        "top_pools" | "search_pools" | "best_pools_for" => "Ranking pools",
        "pool_details" | "compare_pools" => "Reading pools",
        "lp_range_sim" | "estimate_lp_earnings" | "lp_plan" => "Working out earnings",
        "token_safety" | "quick_token_check" => "Checking the token",
        "find_token" => "Finding the token",
        "quote_swap" | "build_swap" => "Pricing the swap",
        "build_bridge" | "bridge_status" => "Checking the bridge",
        "wallet_overview" | "wallet_portfolio" | "wallet_positions" | "wallet_tokens" | "token_balance" => "Reading your wallet",
        "compare_yield" | "lending_rates" | "staking_rates" | "borrow_options" => "Comparing yields",
        "token_price" | "pool_price" => "Reading prices",
        "dex_summary" | "chain_summary" => "Summarising the market",
        t if t.starts_with("build_") => "Building the steps",
        _ => "Looking things up",
    }
    .to_string()
}
