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

/// Every secret in this server's settings, longest first: the values, and the long parts of the ones that hold several
/// (a node address with its key, BTB_KEYS).
fn secrets(vars: impl Iterator<Item = (String, String)>) -> Vec<String> {
    const NAMES: [&str; 14] = ["KEY", "SECRET", "TOKEN", "PRIVATE", "PASSWORD", "SALT", "JWT", "DATABASE_URL", "RPC_URL", "WEBHOOK", "BACKUP_URL", "PROXY_URL", "BTB_ENV_", "PSX_ENV_"];
    const SHORT: [&str; 9] = ["blockscout", "alchemy", "pinata", "pinata_secret", "pinata_jwt", "solana", "dexpaprika", "openrouter", "telegram"];
    let mut out: Vec<String> = vec![];
    for (k, v) in vars {
        let up = k.to_uppercase();
        if up.starts_with("NEXT_PUBLIC_") || !(NAMES.iter().any(|n| up.contains(n)) || SHORT.contains(&k.as_str())) {
            continue;
        }
        out.extend(v.split(['|', ';', ',']).map(str::trim).filter(|x| x.len() >= 12).map(String::from));
        out.extend(v.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')).filter(|x| x.len() >= 20).map(|x| x.trim_start_matches("0x").to_string()));
    }
    out.sort_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
    out.dedup();
    out
}

fn blank(text: String, secrets: &[String]) -> String {
    secrets.iter().fold(text, |t, s| if t.contains(s.as_str()) { t.replace(s.as_str(), "[hidden]") } else { t })
}

/// A text for people outside (an error, a health report) with any of this server's secrets blanked. A safety net: the
/// places that make error texts leave addresses with keys out themselves.
pub fn clean(text: impl Into<String>) -> String {
    static ALL: std::sync::LazyLock<Vec<String>> = std::sync::LazyLock::new(|| secrets(std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))));
    blank(text.into(), &ALL)
}

#[cfg(test)]
mod tests {
    #[test]
    fn secrets_are_blanked() {
        let v = |k: &str, v: &str| (k.to_string(), v.to_string());
        let all = super::secrets([
            v("SOLANA_RPC_URL", "https://node.example/?api-key=0a1b2c3d-1111-2222-3333-444455556666"), v("ALCHEMY_KEY", "alch_ABCDEFGHIJKLMNOPQRST"),
            v("REWARDS_PRIVATE_KEY", "0x00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"), v("PORT", "8080"), v("PUBLIC_URL", "https://mcp.btb.finance"),
        ].into_iter());
        let c = |t: &str| super::blank(t.to_string(), &all);
        assert_eq!(c("error sending request for url (https://node.example/?api-key=0a1b2c3d-1111-2222-3333-444455556666)"), "error sending request for url ([hidden])");
        assert_eq!(c("key 0a1b2c3d-1111-2222-3333-444455556666, https://x.g.alchemy.com/v2/alch_ABCDEFGHIJKLMNOPQRST"), "key [hidden], https://x.g.alchemy.com/v2/[hidden]");
        assert_eq!(c("00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"), "[hidden]");
        assert_eq!(c("port 8080 on https://mcp.btb.finance"), "port 8080 on https://mcp.btb.finance");
    }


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
