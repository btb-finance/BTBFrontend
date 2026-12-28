//! Secret keys, from their own environment variables or all together in BTB_KEYS, one Flux setting instead of
//! several: `blockscout:...|alchemy:...|pinata:...|pinata_secret:...` (Flux splits its env list on "," and ";", so
//! use "|"). Settings named by the short names on their own (alchemy, pinata, ...) work too (a value may contain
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
        "DEXPAPRIKA_API_KEY" => "dexpaprika",
        "OPENROUTER_API_KEY" => "openrouter",
        "TELEGRAM_BOT_TOKEN" => "telegram",
        _ => return None,
    };
    // A setting named by the short name on its own (Flux turned "a=1;b=2" into separate entries named a and b).
    if let Some(v) = std::env::var(short).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        return Some(v);
    }
    // All in one: pairs split by "|" (or ";" or ","), name and value by the first "=" or ":".
    let all = std::env::var("BTB_KEYS").ok()?;
    all.split(|c| c == '|' || c == ';' || c == ',')
        .filter_map(|kv| {
            let i = kv.find(|c| c == '=' || c == ':')?;
            Some((&kv[..i], &kv[i + 1..]))
        })
        .find(|(k, _)| k.trim().eq_ignore_ascii_case(short))
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_combined() {
        // Edition 2024 marks set_var unsafe; only this test writes BTB_KEYS, before anything reads it.
        unsafe { std::env::set_var("BTB_KEYS", "blockscout:abc|alchemy:alch_x|solana:https://x.io/?api-key=k1|telegram:12345:AAx_y-z") };
        assert_eq!(super::get("BLOCKSCOUT_API_KEY").as_deref(), Some("abc"));
        assert_eq!(super::get("ALCHEMY_KEY").as_deref(), Some("alch_x"));
        assert_eq!(super::get("SOLANA_RPC_URL").as_deref(), Some("https://x.io/?api-key=k1"));
        assert_eq!(super::get("TELEGRAM_BOT_TOKEN").as_deref(), Some("12345:AAx_y-z"));
        assert_eq!(super::get("PINATA_JWT"), None);
    }
}
