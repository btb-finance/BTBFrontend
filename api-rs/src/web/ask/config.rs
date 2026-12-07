//! Settings every part of Ask shares: where the models are reached, the tools the model never sees.
pub(super) const OPENROUTER: &str = "https://openrouter.ai/api/v1";

/// The OpenRouter address; OPENROUTER_BASE points tests at a local stand-in.
pub(super) fn base() -> String {
    std::env::var("OPENROUTER_BASE").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| OPENROUTER.to_string())
}
/// OpenRouter's own router over its free models: used first when it is listed.
pub(super) const AUTO_FREE: &str = "openrouter/free";
/// Tools the model never sees (deposits have their own page with a range picker).
pub(super) const HIDDEN: &[&str] = &["build_add_liquidity"];
pub(super) const BTB_ETH: &str = "0x88888888c90cd71b35830dabfd24743dbc135b51";
