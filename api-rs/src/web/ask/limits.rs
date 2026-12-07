//! Who may ask how often: a limit per address, and finding the address.
use super::*;

/// Per address: 8 questions a minute and 80 a day. Every question runs a language model.
pub(super) fn allow(ip: &str) -> Result<(), &'static str> {
    static HITS: OnceLock<Mutex<HashMap<String, Vec<i64>>>> = OnceLock::new();
    let now = chrono::Utc::now().timestamp();
    let mut m = HITS.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    if m.len() > 20_000 {
        m.retain(|_, v| v.last().is_some_and(|t| now - t < 86_400));
    }
    let v = m.entry(ip.to_string()).or_default();
    v.retain(|t| now - t < 86_400);
    if v.iter().filter(|t| now - **t < 60).count() >= 8 {
        return Err("That is a lot of questions in a minute. Wait a moment and ask again.");
    }
    if v.len() >= 80 {
        return Err("You have reached today's limit of questions. Try again tomorrow.");
    }
    v.push(now);
    Ok(())
}

pub(super) fn client_ip(h: &HeaderMap) -> String {
    let g = |k: &str| h.get(k).and_then(|v| v.to_str().ok()).map(|s| s.split(',').next().unwrap_or("").trim().to_string()).filter(|s| !s.is_empty());
    g("cf-connecting-ip").or_else(|| g("x-forwarded-for")).unwrap_or_else(|| "unknown".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limit_is_per_address_per_minute() {
        let ip = "test-ip-ask-limit";
        for _ in 0..8 {
            assert!(allow(ip).is_ok());
        }
        assert!(allow(ip).is_err());
        assert!(allow("another-ip").is_ok());
    }
}
