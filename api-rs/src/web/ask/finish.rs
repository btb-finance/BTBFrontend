//! The last pass over an answer before it is shown: no dashes as punctuation, current links, a sign button.

use super::*;

pub(super) fn clean(reply: &str, has_wallet: bool, sign_link: Option<&str>) -> String {
    let mut reply = reply.trim().to_string();
    if reply.is_empty() {
        reply = if has_wallet { "That took longer than I could wait. Try again, or open your positions directly.\n\n[Open Portfolio](https://btb.finance/portfolio)".into() } else { "I ran out of time on that one. Try asking again, a little more specifically.".into() };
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
        assert_eq!(clean("Fees are high \u{2014} check it", false, None), "Fees are high, check it");
        assert_eq!(clean("I am a model made by a lab", false, None), "I am a model made by a lab");
        assert!(clean("", true, None).contains("Open Portfolio"));
        assert!(clean("done", false, Some("https://btb.finance/sign/x")).ends_with("[Sign now](https://btb.finance/sign/x)"));
        assert_eq!(clean("see https://btb.finance/discover/base/p?id=0xa", false, None), "see https://btb.finance/pools/base/0xa");
    }
}
