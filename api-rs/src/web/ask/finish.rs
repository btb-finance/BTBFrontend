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
    reply = reply.replace(" \u{2014} ", ", ").replace(" \u{2013} ", ", ").replace('\u{2014}', ", ").replace('\u{2013}', ", ");
    reply = new_links(&reply);
    // A build ran but the answer carries no sign link: add the button.
    if let Some(l) = sign_link {
        if !reply.contains(l) {
            reply.push_str(&format!("\n\n[Sign now]({l})"));
        }
    }
    reply
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashes_and_links_are_cleaned() {
        assert_eq!(clean("Fees are high \u{2014} check it", false, None, &[]), "Fees are high, check it");
        assert_eq!(clean("I am a model made by a lab", false, None, &[]), "I am a model made by a lab");
        assert!(clean("", true, None, &[]).contains("took longer"));
        let chart = json!({ "title": "Fees, 24h by pool", "headline": "$2,343", "sub": "across the top 5 pools", "open": { "label": "Open pools", "href": "/pools" } });
        assert!(clean("", false, None, &[chart]).contains("[Open pools](https://btb.finance/pools)"));
        assert!(clean("done", false, Some("https://btb.finance/sign/x"), &[]).ends_with("[Sign now](https://btb.finance/sign/x)"));
        assert_eq!(clean("see https://btb.finance/discover/base/p?id=0xa", false, None, &[]), "see https://btb.finance/pools/base/0xa");
    }
}
