//! Skills: what the agent knows about each subject. One text file per subject (which actions, in which order, how to read
//! the numbers, what a good answer says). The server adds the one or two that fit the question, so a small model reads a
//! short recipe instead of everything at once, and it can open any other with `read_skill`.
//!
//! The argument list under each skill is made from the tool catalog, and a test runs every CALL line against that
//! catalog, so a skill cannot name an action or an argument that does not exist.

use super::*;

pub(super) const NAME: &str = "read_skill";

pub(super) struct Skill {
    pub name: &'static str,
    pub about: &'static str,
    when: Vec<String>,
    uses: Vec<(&'static str, &'static str)>,
    body: &'static str,
}

const FILES: &[(&str, &str)] = &[
    ("pools", include_str!("pools.md")), ("lp_range", include_str!("lp_range.md")), ("yields", include_str!("yields.md")),
    ("borrow", include_str!("borrow.md")), ("options", include_str!("options.md")), ("funding", include_str!("funding.md")), ("arbitrage", include_str!("arbitrage.md")),
    ("token", include_str!("token.md")), ("wallet", include_str!("wallet.md")), ("swap", include_str!("swap.md")),
    ("deposit", include_str!("deposit.md")), ("lp_build", include_str!("lp_build.md")), ("stocks", include_str!("stocks.md")),
    ("market", include_str!("market.md")), ("contract", include_str!("contract.md")), ("aero", include_str!("aero.md")),
    ("btb", include_str!("btb.md")), ("mining", include_str!("mining.md")), ("launch", include_str!("launch.md")), ("alerts", include_str!("alerts.md")), ("followed", include_str!("followed.md")),
    ("psx", include_str!("psx.md")), ("page", include_str!("page.md")),
];

pub(super) fn all() -> &'static [Skill] {
    static S: OnceLock<Vec<Skill>> = OnceLock::new();
    S.get_or_init(|| FILES.iter().map(|(name, text)| parse(name, text)).collect())
}

fn parse(name: &'static str, text: &'static str) -> Skill {
    let (head, body) = text.split_once("\n---\n").unwrap_or((text, ""));
    let field = |k: &str| head.lines().find_map(|l| l.strip_prefix(k)).unwrap_or("").trim();
    Skill {
        name,
        about: field("about:"),
        when: field("when:").split(',').map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty()).collect(),
        uses: field("use:").split_whitespace().filter_map(|u| u.split_once('.')).collect(),
        body: body.trim(),
    }
}

/// How well a skill fits: each of its phrases found as whole words counts its number of words.
fn score(s: &Skill, text: &str) -> usize {
    s.when.iter().filter(|w| if w.as_str() == "0x" { text.contains(" 0x") } else { text.contains(&format!(" {w} ")) }).map(|w| w.split(' ').count()).sum()
}

/// Lower case, with everything but letters, digits and a few joining marks as single spaces, and a space at both ends.
fn words(t: &str) -> String {
    let flat: String = t.to_lowercase().chars().map(|c| if c.is_alphanumeric() || matches!(c, '.' | '-') { c } else { ' ' }).collect();
    let list: Vec<&str> = flat.split_whitespace().map(|w| w.trim_matches(['.', '-'])).filter(|w| !w.is_empty()).collect();
    format!(" {} ", list.join(" "))
}

/// The one or two skills for a question. A follow-up that names no subject ("yes, do it") keeps the subject of the last
/// question that had one.
pub(super) fn pick(message: &str, earlier: &[Value]) -> Vec<&'static Skill> {
    let before = earlier.iter().rev().filter(|m| m["role"] == "user").filter_map(|m| m["content"].as_str());
    for text in std::iter::once(message).chain(before) {
        let text = words(text);
        let mut hits: Vec<(usize, &Skill)> = all().iter().map(|s| (score(s, &text), s)).filter(|(n, _)| *n > 0).collect();
        // The sort keeps the order of the list for equal scores.
        hits.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
        if !hits.is_empty() {
            return hits.into_iter().take(2).map(|(_, s)| s).collect();
        }
    }
    Vec::new()
}

/// A skill as the model reads it: the recipe, then every argument its actions take.
pub(super) fn render(s: &Skill, wallet: Option<&str>) -> String {
    if s.name == "psx" {
        return format!("SKILL psx: {}\n{}", s.about, prompt::PSX_TOOLS);
    }
    let mut t = format!("SKILL {}: {}\n{}", s.name, s.about, s.body);
    let lines: Vec<String> = s.uses.iter().filter_map(|(g, a)| crate::registry_tools::find_action(g, a)).map(crate::registry_tools::args_line).collect();
    if !lines.is_empty() {
        t.push_str(&format!("\nARGUMENTS (* is needed; for build the wallet is filled in):\n{}", lines.join("\n")));
    }
    if let Some(w) = wallet {
        t = t.replace("0xWALLET", w);
    }
    t
}

/// The list of every skill, one line each, for the instructions.
pub(super) fn index() -> String {
    all().iter().map(|s| format!("- {}: {}", s.name, s.about)).collect::<Vec<_>>().join("\n")
}

pub(super) fn tool_def() -> Value {
    let names: Vec<&str> = all().iter().map(|s| s.name).collect();
    json!({ "type": "function", "function": {
        "name": NAME,
        "description": "Open the recipe for a subject: which tools to call, with which arguments, and how to read the numbers. Use it when the question needs a subject whose recipe you were not given.",
        "parameters": { "type": "object", "properties": { "name": { "type": "string", "enum": names } }, "required": ["name"] }
    } })
}

pub(super) fn open(name: &str, wallet: Option<&str>) -> String {
    match all().iter().find(|s| s.name == name.trim()) {
        Some(s) => render(s, wallet),
        None => format!("No skill has that name. The skills:\n{}", index()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picked(q: &str) -> Vec<&'static str> {
        pick(q, &[]).iter().map(|s| s.name).collect()
    }

    #[test]
    fn every_call_in_a_skill_would_be_accepted() {
        let mut bad = Vec::new();
        for s in all() {
            assert!(!s.about.is_empty() && !s.when.is_empty(), "{}", s.name);
            for (g, a) in &s.uses {
                assert!(crate::registry_tools::find_action(g, a).is_some(), "{} names {g}.{a}", s.name);
            }
            for l in s.body.lines().filter_map(|l| l.strip_prefix("CALL ")) {
                let (g, j) = l.split_once(' ').expect(l);
                let v: Value = serde_json::from_str(j).expect(l);
                let action = v["action"].as_str().expect(l);
                let Some(spec) = crate::registry_tools::find_action(g, action) else {
                    bad.push(format!("{}: no {g} {action}", s.name));
                    continue;
                };
                if !s.uses.contains(&(spec.group, spec.action)) {
                    bad.push(format!("{}: {g} {action} is not in its use line", s.name));
                }
                if let Err(e) = crate::registry_tools::check_args(spec, v["args"].as_object().expect(l)) {
                    bad.push(format!("{}: {e}", s.name));
                }
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    #[test]
    fn every_action_is_in_a_skill() {
        // The deposit page with its range picker does this one.
        let left = ["add_liquidity"];
        let missing: Vec<String> = crate::registry_tools::ACTIONS.iter()
            .filter(|a| !left.contains(&a.action) && !all().iter().any(|s| s.uses.contains(&(a.group, a.action))))
            .map(|a| format!("{} {}", a.group, a.action)).collect();
        assert!(missing.is_empty(), "no skill explains: {}", missing.join(", "));
    }

    #[test]
    fn questions_find_their_skill() {
        for (q, want) in [
            ("Compare the top 3 ETH USDC pools for me", "pools"), ("What are the funding rates for BTC?", "funding"),
            ("Find the best arbitrage", "arbitrage"), ("where can I go long or short?", "funding"),
            ("I have $5000 in USDC, where do I get the best yield?", "yields"), ("Borrow USDC against my ETH", "borrow"),
            ("Swap 0.01 ETH to USDC on Base", "swap"), ("is AERO a scam token?", "token"),
            ("What is in 0xd0d08887e8a5b16049534a7f3fc1de92848f5bea?", "wallet"), ("Which PSX companies pay the most?", "psx"),
            ("which range should I use, how much would I earn in a pool", "lp_range"), ("where can I buy tokenized Tesla", "stocks"),
            ("what does gas cost now", "market"), ("remove liquidity from my position", "lp_build"), ("build me a calculator", "page"),
            ("Put 0.01 ETH into the WETH USDC pool on Base with a 10% range", "lp_build"),
        ] {
            assert!(picked(q).contains(&want), "{q} gave {:?}", picked(q));
        }
        assert!(picked("what is the capital of France").is_empty());
        assert!(picked("a perplexing thing").is_empty(), "parts of words do not count");
    }

    #[test]
    fn a_follow_up_keeps_its_subject() {
        let earlier = [json!({ "role": "user", "content": "funding rates for BTC" }), json!({ "role": "assistant", "content": "swap swap swap" })];
        assert_eq!(pick("and the other one", &earlier)[0].name, "funding");
    }

    #[test]
    fn recipes_stay_short() {
        for s in all().iter().filter(|s| s.name != "psx") {
            let n = render(s, None).len();
            assert!(n < 6500, "{} is {n} characters", s.name);
        }
    }
}
