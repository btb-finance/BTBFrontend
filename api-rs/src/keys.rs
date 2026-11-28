//! Secret keys, from their own environment variables or all together in BTB_KEYS, one Flux setting instead of
//! several: `blockscout=...;alchemy=...;pinata=...;pinata_secret=...` (semicolons: Flux splits its env list on commas, so never use commas there) (a value may contain
//! "=", only the first one splits). A variable of its own wins over BTB_KEYS. Values are never logged.

/// The key for an environment variable name, e.g. "BLOCKSCOUT_API_KEY".
pub fn get(name: &str) -> Option<String> {
    if let Some(v) = std::env::var(name).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        return Some(v);
    }
    let short = match name {
        "BLOCKSCOUT_API_KEY" => "blockscout",
        "ALCHEMY_KEY" => "alchemy",
        "PINATA_API_KEY" => "pinata",
        "PINATA_API_SECRET" => "pinata_secret",
        "PINATA_JWT" => "pinata_jwt",
        "SOLANA_RPC_URL" => "solana",
        _ => return None,
    };
    let all = std::env::var("BTB_KEYS").ok()?;
    all.split(|c| c == ',' || c == ';')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case(short))
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_combined() {
        std::env::set_var("BTB_KEYS", "blockscout=abc;alchemy=alch_x;solana=https://x.io/?api-key=k1");
        assert_eq!(super::get("BLOCKSCOUT_API_KEY").as_deref(), Some("abc"));
        assert_eq!(super::get("ALCHEMY_KEY").as_deref(), Some("alch_x"));
        assert_eq!(super::get("SOLANA_RPC_URL").as_deref(), Some("https://x.io/?api-key=k1"));
        assert_eq!(super::get("PINATA_JWT"), None);
    }
}
