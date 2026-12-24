//! The last pass over an answer before it is shown: no dashes as punctuation, current links, a sign button.

use super::*;

pub(super) fn clean(reply: &str, has_wallet: bool, sign_link: Option<&str>, charts: &[Value]) -> String {
    let mut reply = reply.trim().to_string();
    if reply.is_empty() {
        // The model ran out of time, but the tools answered: say what the first chart shows and link its page.
        reply = match charts.first() {
            Some(c) => {
                // Name the best few rows, from the chart the server built: a real answer without the model.
                let top: Vec<String> = c["points"].as_array().map(|a| a.iter().take(3).map(|p| format!("{} {}", p["l"].as_str().unwrap_or(""), p["t"].as_str().unwrap_or(""))).collect()).unwrap_or_default();
                let mut t = format!("{}: {} ({}).", c["title"].as_str().unwrap_or("Result"), c["headline"].as_str().unwrap_or(""), c["sub"].as_str().unwrap_or(""));
                if !top.is_empty() {
                    t.push_str(&format!(" Top of the list: {}.", top.join(", ")));
                }
                if let Some(o) = c["open"].as_object() {
                    t.push_str(&format!("\n\n[{}](https://btb.finance{})", o["label"].as_str().unwrap_or("Open"), o["href"].as_str().unwrap_or("/")));
                }
                t
            }
            None if has_wallet => "That took longer than I could wait. Try again in a moment.".to_string(),
            None => "That took longer than I could wait. Try asking again, a little more specifically.".to_string(),
        };
    }
    reply = plain_dashes(&reply);
    reply = new_links(&reply);
    // A build ran but the answer carries no sign link: add the button.
    if let Some(l) = sign_link {
        if !reply.contains(l) {
            reply.push_str(&format!("\n\n[Sign now]({l})"));
        }
    }
    reply
}

/// The card under the answer has the sign button. A model that copies the long link as well can get a letter of it wrong.
pub(super) fn without_sign_links(t: &str) -> String {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"\[[^\]]*\]\(https?://[^)\s]*/sign/[^)\s]*\)|https?://\S*/sign/\S*").unwrap()).replace_all(t, "").trim().to_string()
}

/// Long dashes as people write them in plain text. Models use one for three things: a minus sign, a range and a pause.
/// Turning all of them into commas once showed a rate of minus 4380% as ", 4380%".
fn plain_dashes(t: &str) -> String {
    static RE: OnceLock<[regex::Regex; 4]> = OnceLock::new();
    let [hyphen, range, minus, pair] = RE.get_or_init(|| [
        regex::Regex::new("[\u{2010}\u{2011}\u{2212}]").unwrap(),
        regex::Regex::new(r"(\d(?: ?%)?)[\u{2013}\u{2014}]([$~]?\d)").unwrap(),
        regex::Regex::new(r"(^|[\s(*:])[\u{2013}\u{2014}]([$]?\d)").unwrap(),
        regex::Regex::new(r"([[:alnum:]])\u{2013}([[:alpha:]])").unwrap(),
    ]);
    let t = hyphen.replace_all(t, "-");
    let t = range.replace_all(&t, "$1 to $2");
    let t = minus.replace_all(&t, "$1-$2");
    let t = pair.replace_all(&t, "$1-$2");
    t.replace(" \u{2014} ", ", ").replace(" \u{2013} ", ", ").replace(['\u{2014}', '\u{2013}'], ", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copied_sign_link_goes() {
        let t = "You get 15 USDC.\n\n[Sign swap](https://mcp.btb.finance/sign/H4sI_x-1)\n[Pools](https://mcp.btb.finance/pools)";
        assert_eq!(without_sign_links(t), "You get 15 USDC.\n\n\n[Pools](https://mcp.btb.finance/pools)");
    }

    #[test]
    fn a_minus_stays_a_minus() {
        assert_eq!(plain_dashes("Long: \u{2013}4380 %, gap \u{2212}14.2%"), "Long: -4380 %, gap -14.2%");
        assert_eq!(plain_dashes("pays 3.52\u{2013}4.28%, on Hyperliquid L1 \u{2013} 13.37%"), "pays 3.52 to 4.28%, on Hyperliquid L1, 13.37%");
        assert_eq!(plain_dashes("low\u{2011}risk pools \u{2014} three of them, USDT\u{2013}TSLAB"), "low-risk pools, three of them, USDT-TSLAB");
    }

    #[test]
    fn dashes_and_links_are_cleaned() {
        assert_eq!(clean("Fees are high \u{2014} check it", false, None, &[]), "Fees are high, check it");
        assert_eq!(clean("I am a model made by a lab", false, None, &[]), "I am a model made by a lab");
        assert!(clean("", true, None, &[]).contains("took longer"));
        let chart = json!({ "title": "Fees, 24h by pool", "headline": "$2,343", "sub": "across the top 5 pools", "open": { "label": "Open pools", "href": "/pools" } });
        assert!(clean("", false, None, &[chart]).contains("[Open pools](https://mcp.btb.finance/pools)"));
        assert!(clean("done", false, Some("https://btb.finance/sign/x"), &[]).ends_with("[Sign now](https://btb.finance/sign/x)"));
        assert_eq!(clean("see https://btb.finance/discover/base/p?id=0xa", false, None, &[]), "see https://mcp.btb.finance/pools/base/0xa");
    }
}
