//! What a build does, read back from its dry run: the tokens that leave and arrive with balances before and after, and two
//! fields an assistant can say out loud, `summary` (one sentence) and `warning` (the one thing that matters most, or null).
//! They come from the dry run's own token movements, never from what was asked for. The full list stays in `warnings`.

use crate::sim::Moved;
use crate::tools::Ctx;
use serde_json::{json, Value};

pub const COIN: &str = "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";

/// One token's change over a list of steps.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub token: String,
    pub symbol: String,
    /// Negative when it leaves the wallet.
    pub amount: f64,
    pub usd: Option<f64>,
    pub before: Option<f64>,
    pub decimals: u32,
}

/// The dry run's movements as lines with symbols, dollars and the balance held now. What leaves comes first.
pub async fn lines(http: &reqwest::Client, tokens: &crate::swap::Catalog, chain: i64, wallet: &str, m: &Moved) -> Vec<Line> {
    let wrapped = crate::tokens::wrapped_native(chain).unwrap_or("").to_lowercase();
    let keys: Vec<(i64, String)> = m.net.keys().map(|t| (chain, if t == COIN { wrapped.clone() } else { t.clone() })).collect();
    let (px, rows) = futures::join!(
        crate::portfolio::prices(http, &keys),
        futures::future::join_all(m.net.iter().map(|(t, v)| async move {
            if t == COIN {
                return (crate::swap::native_symbol(chain).to_string(), 18, Some(crate::builders::native_balance(http, chain, wallet).await), *v);
            }
            let (meta, held) = futures::join!(crate::swap::token_meta(http, tokens, chain, t), crate::builders::balance_of(http, chain, t, wallet));
            let (sym, dec) = meta.map(|x| (x.0, x.1)).unwrap_or(("?".into(), 18));
            (sym, dec, held.ok(), *v)
        }))
    );
    let mut out: Vec<Line> = m.net.keys().zip(&keys).zip(rows).map(|((t, k), (symbol, dec, held, v))| {
        let d = 10f64.powi(dec as i32);
        let amount = v as f64 / d;
        Line { token: t.clone(), symbol, amount, usd: px.get(k).map(|p| p * amount), before: held.map(|h| h as f64 / d), decimals: dec }
    }).collect();
    out.sort_by(|a, b| (a.amount > 0.0).cmp(&(b.amount > 0.0)));
    out
}

/// The lines as preview `changes`. `reward`: a token that arrives as earnings, named so.
pub fn changes(l: &[Line], chain: &str, reward: Option<&str>) -> Vec<Value> {
    l.iter().map(|x| {
        let out = x.amount < 0.0;
        let label = if out { "You send" } else if reward == Some(x.symbol.as_str()) { "Rewards claimed" } else { "You get" };
        let mut c = json!({ "label": label, "detail": format!("{} on {chain}", x.symbol), "amount": format!("{}{} {}", if out { "-" } else { "+" }, short(x.amount.abs()), x.symbol), "tone": if out { "out" } else { "in" } });
        if let Some(u) = x.usd { c["usd"] = json!(format!("{}{}", if out { "-" } else { "+" }, crate::preview::usd(u))); }
        if let Some(b) = x.before {
            c["before"] = json!(short(b));
            if b + x.amount >= 0.0 { c["after"] = json!(short(b + x.amount)); }
        }
        c
    }).collect()
}

pub fn short(x: f64) -> String {
    crate::preview::short(x)
}

/// A number as a person would say it: three significant digits, thousands with commas.
pub fn say(x: f64) -> String {
    let x = x.abs();
    if x == 0.0 { return "0".into(); }
    if x < 0.0001 { return "under 0.0001".into(); }
    let digits = 2 - x.log10().floor() as i32;
    let r = if digits >= 0 { format!("{x:.*}", digits as usize) } else { let k = 10f64.powi(-digits); format!("{:.0}", (x / k).round() * k) };
    let r = if r.contains('.') { r.trim_end_matches('0').trim_end_matches('.').to_string() } else { r };
    let (whole, rest) = r.split_once('.').map_or((r.as_str(), String::new()), |(w, f)| (w, format!(".{f}")));
    let mut s = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 { s.push(','); }
        s.push(c);
    }
    s + &rest
}

/// A token or pair name that is safe to read out: spam tokens put links and orders in their symbol.
fn name(s: &str) -> String {
    let ok = !s.is_empty() && s != "?" && s.chars().count() <= 24 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '$' | '/' | ' ')) && !s.to_lowercase().contains("http") && s.split(' ').count() <= 2;
    if ok { s.to_string() } else { "a token".into() }
}

fn join(l: &[&Line]) -> String {
    let v: Vec<String> = l.iter().take(2).map(|x| format!("{} {}", say(x.amount), name(&x.symbol))).collect();
    let more = l.len().saturating_sub(2);
    match more { 0 => v.join(" and "), 1 => format!("{}, {} and one more", v[0], v[1]), n => format!("{}, {} and {n} more", v[0], v[1]) }
}

fn words(s: &str) -> usize {
    s.split_whitespace().count()
}

/// At most 20 words: without the chain when that is enough, else the short form.
fn fit(s: String, chain: &str, plain: &str) -> String {
    if words(&s) <= 20 { return s; }
    let t = s.replace(&format!(" on {chain}"), "");
    if words(&t) <= 20 { t } else { plain.to_string() }
}

/// One sentence for one build.
pub fn sentence(tool: &str, r: &Value, l: &[Line], chain: &str) -> String {
    let (out, get): (Vec<&Line>, Vec<&Line>) = l.iter().partition(|x| x.amount < 0.0);
    let (pay, got) = (join(&out), join(&get));
    let pair = name(r["pair"].as_str().unwrap_or("this position"));
    let on = format!(" on {chain}");
    let and_get = if get.is_empty() { String::new() } else { format!(" and get about {got}") };
    let n = r["transactions"].as_array().map_or(0, Vec::len);
    let s = match tool {
        "build_swap" if !out.is_empty() && !get.is_empty() => format!("Swap {pay} for about {got}{on}."),
        "build_send" if !out.is_empty() => format!("Send {pay} to the address ending {}{on}.", last4(r["recipient"].as_str().unwrap_or(""))),
        "build_add_liquidity" | "build_zap_liquidity" if !out.is_empty() => format!("Put {pay} into a {pair} position{on}."),
        "build_manage_position" => match r["action"].as_str().unwrap_or("") {
            "collect" if !get.is_empty() => format!("Collect about {got} in fees from {pair}{on}."),
            "remove" => format!("Take liquidity out of {pair}{and_get}{on}."),
            "close" => format!("Close {pair}{and_get}{on}."),
            "stake" => format!("Stake {pair}{on} to earn rewards."),
            "unstake" => format!("Unstake {pair}{and_get}{on}."),
            "claim" => format!("Claim rewards from {pair}{and_get}{on}."),
            _ => format!("Move {pair} back to your own wallet{on}."),
        },
        "build_lend" if !out.is_empty() => format!("Lend {pay}{on}."),
        "build_borrow" if !get.is_empty() => format!("Borrow {got}{on}."),
        "build_repay" if !out.is_empty() => format!("Repay {pay}{on}."),
        "build_withdraw" if !get.is_empty() => format!("Withdraw {got}{on}."),
        "build_vault_deposit" if !out.is_empty() => format!("Deposit {pay} into a vault{on}."),
        "build_vault_withdraw" if !get.is_empty() => format!("Take about {got} out of a vault{on}."),
        "build_bridge" if !out.is_empty() => format!("Move {pay} from {chain} to {}.", name(r["quote"]["onChain"].as_str().unwrap_or("another chain"))),
        "build_merkl_claim" | "build_launch_claim" | "build_aero_claim" if !get.is_empty() => format!("Claim about {got}{on}."),
        _ => match (out.is_empty(), get.is_empty()) {
            (false, false) => format!("Pay {pay} and get about {got}{on}."),
            (false, true) => format!("Pay {pay}{on}."),
            (true, false) => format!("Get about {got}{on}."),
            _ => format!("Sign {} on {chain}. No tokens leave your wallet.", if n == 1 { "one step".to_string() } else { format!("{n} steps") }),
        },
    };
    fit(s, chain, &format!("Sign {n} steps on {chain}. Read the details before you sign."))
}

pub fn last4(a: &str) -> String {
    a.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect()
}

/// What to say about a warning, and how much it matters: 1 money can be lost, 2 it cannot be undone, 3 price or time, 4 it
/// may not earn. First match wins, so the worst reading of a text comes first.
const SPOKEN: &[(&[&str], u8, &str)] = &[
    (&["sanction", "known scam", "likely scam", "drainer", "honeypot"], 1, "This looks dangerous: you could lose the money. Do not sign unless you are certain."),
    (&["unlimited approval"], 1, "This lets another contract move all of that token from your wallet, now and later."),
    (&["not verified source", "runs calls or code"], 1, "The contract's code could not be fully checked, so you could lose what you send it."),
    (&["recipient is a contract"], 1, "The money goes to a contract, not a wallet, and may not come back."),
    (&["health factor", "liquidat"], 1, "Your loan would be close to liquidation, which can cost you part of your collateral."),
    (&["price impact"], 1, "This trade is large for the market, so you get clearly less than the market price."),
    (&["cuts up to"], 3, "Leaving early costs you some or all of the rewards. Check the time limit first."),
    (&["the money goes to", "output goes to"], 2, "The money goes to another wallet and cannot be called back. Check the address first."),
    (&["could not be checked"], 2, "The recipient could not be checked against the scam lists right now."),
    (&["not in the btb registry", "admin"], 2, "This contract is not one BTB knows. Make sure it is the one you mean."),
    (&["approval", "spender"], 2, "This gives another contract permission to move your tokens."),
    (&["gas (about"], 3, "The network fee is high for an amount this small."),
    (&["no gas", "holds no"], 3, "The receiving wallet has no coin for network fees, so it cannot move the tokens yet."),
    (&["cannot be unwrapped", "arrives as"], 3, "One token arrives in its wrapped form, not as the plain coin."),
    (&["out of range", "not at the current price", "earns no", "earns nothing"], 4, "The position is out of range, so it earns nothing until the price moves back."),
    (&["auto management ends"], 4, "Automatic management ends for this position."),
    (&["pays nothing"], 4, "This one pays no rewards any more."),
];

/// The warning that matters most, short enough to say. None when there is nothing to warn about.
pub fn warning(all: &[String]) -> Option<String> {
    all.iter().filter(|w| !w.contains(" is in the BTB registry") && !(w.contains("in the BTB registry.") && !w.contains("not in"))).map(|w| {
        let low = w.to_lowercase();
        SPOKEN.iter().find(|(k, _, _)| k.iter().any(|k| low.contains(k))).map(|(_, rank, s)| (*rank, s.to_string())).unwrap_or_else(|| (3, plain(w)))
    }).min_by_key(|x| x.0).map(|x| x.1)
}

/// The first sentence of a text when it can be read out as it is; a pointer to the list when it cannot.
fn plain(w: &str) -> String {
    let s = w.split(". ").next().unwrap_or(w).trim_end_matches('.').trim();
    if s.is_empty() || words(s) > 20 || s.contains("0x") || s.contains("://") || s.contains(['`', '*', '[', '_', '#']) { "There is a warning to read before you sign.".into() } else { format!("{s}.") }
}

/// Every warning text in a result: its own list and, for a raw call, each step's.
pub fn texts(r: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let steps = r["steps"].as_array().into_iter().flatten().map(|s| &s["warnings"]);
    for l in std::iter::once(&r["warnings"]).chain(steps) {
        for w in l.as_array().into_iter().flatten().filter_map(|w| w.as_str()) {
            if !out.iter().any(|x| x == w) { out.push(w.to_string()); }
        }
    }
    out
}

/// Completes a build result. Leaves every existing field as it is; only fills an empty preview and adds the two fields.
pub async fn finish(tool: &str, mut r: Value, ctx: &Ctx<'_>) -> Value {
    if crate::bundle::is_part() || !r["transactions"].is_array() && !r["transaction"].is_object() || r["summary"].is_string() {
        return r;
    }
    let chain_id = r["chainId"].as_i64().unwrap_or(0);
    let wallet = r["wallet"].as_str().unwrap_or("").to_string();
    let chain = if chain_id == 0 { "Solana".to_string() } else { crate::portfolio::chain_label(chain_id) };
    let own: Vec<(String, String, u128)> = r["transactions"].as_array().into_iter().flatten().filter(|t| t["chainId"].is_null() || t["chainId"].as_i64() == Some(chain_id)).map(|t| (t["to"].as_str().unwrap_or("").into(), t["data"].as_str().unwrap_or("0x").into(), u(&t["value"]))).collect();
    let mut l = Vec::new();
    let failed = matches!(r["simulation"]["status"].as_str(), Some("reverted" | "failed")) || r["signLinkWithheld"].is_string();
    if !failed && chain_id > 0 && !own.is_empty() && crate::builders::is_addr(&wallet) {
        let steps: Vec<crate::sim::Step> = own.iter().map(|(t, d, v)| crate::sim::Step { to: t, data: d, value: *v }).collect();
        if let Some((sims, moved)) = crate::sim::run(ctx.http, chain_id, &wallet, &steps).await && sims.iter().all(|s| s["status"] == "passed") {
            l = lines(ctx.http, ctx.tokens, chain_id, &wallet, &moved).await;
            let reward = r["reward"].as_str().map(String::from);
            let made = changes(&l, &chain, reward.as_deref());
            if r["preview"].is_object() && r["preview"]["changes"].as_array().is_none_or(Vec::is_empty) {
                let mut c = made;
                c.extend(moved.nft_out.iter().map(|(_, id)| json!({ "label": if r["action"] == "stake" { "You stake" } else { "You hand over" }, "detail": format!("{} on {chain}", r["pair"].as_str().unwrap_or("NFT")), "amount": format!("position #{id}"), "tone": "out" })));
                c.extend(moved.nft_in.iter().map(|(_, id, _)| json!({ "label": "You get", "detail": format!("{} on {chain}", r["pair"].as_str().unwrap_or("NFT")), "amount": format!("position #{id}"), "tone": "in" })));
                r["preview"]["changes"] = json!(c);
            } else if let Some(have) = r["preview"]["changes"].as_array_mut() {
                // A builder that listed the tokens itself: only the balances it left out.
                for c in have {
                    let sym = c["detail"].as_str().and_then(|d| d.split(" on ").next()).unwrap_or("").to_string();
                    if c["after"].is_null() && let Some(m) = made.iter().find(|m| m["tone"] == c["tone"] && m["detail"].as_str().is_some_and(|d| d.starts_with(&format!("{sym} on ")))) {
                        c["before"] = m["before"].clone();
                        c["after"] = m["after"].clone();
                    }
                }
            }
        }
    }
    let mut all = texts(&r);
    if r["range"]["inRangeNow"] == false {
        let w = "The chosen range is not at the current price: it earns nothing until the price moves into it.".to_string();
        if !all.contains(&w) { all.push(w); }
    }
    // Nothing traced (Solana, or no node to trace with): the quote the builder read, with its own amounts.
    if l.is_empty() && !failed {
        for c in r["preview"]["changes"].as_array().into_iter().flatten() {
            let a = c["amount"].as_str().unwrap_or("");
            if let Some((n, sym)) = a.split_once(' ') && let Ok(x) = n.replace(',', "").parse::<f64>() {
                l.push(Line { token: String::new(), symbol: sym.into(), amount: x, usd: None, before: None, decimals: 18 });
            }
        }
    }
    let (summary, warn) = if failed {
        let why = r["signLinkWithheld"].as_str().filter(|_| r["simulation"]["reason"].is_null()).or(r["simulation"]["reason"].as_str()).unwrap_or("");
        let why = plain(why);
        ("This is not ready to sign: the check before signing did not pass.".to_string(), Some(if why.starts_with("There is a warning") { "It would fail on chain, so there is nothing to sign yet.".into() } else { why }))
    } else {
        (sentence(tool, &r, &l, &chain), warning(&all))
    };
    r["warnings"] = json!(all);
    if r["preview"].is_object() {
        r["preview"]["warnings"] = json!(all.iter().take(3).collect::<Vec<_>>());
    }
    r["summary"] = json!(summary);
    r["warning"] = json!(warn);
    if let Some(link) = r["signLink"].as_str().map(String::from) {
        crate::signlink::change(&link, |p| {
            p["summary"] = json!(summary);
            p["warning"] = json!(warn);
            p["warnings"] = json!(all);
            if tool == "build_send" { p["sendTo"] = r["recipient"].clone(); }
        });
    }
    r
}

pub fn u(v: &Value) -> u128 {
    let s = v.as_str().unwrap_or("0");
    match s.strip_prefix("0x") { Some(h) => u128::from_str_radix(if h.is_empty() { "0" } else { h }, 16).unwrap_or(0), None => s.parse().unwrap_or(0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(symbol: &str, amount: f64) -> Line {
        Line { token: "0x1".into(), symbol: symbol.into(), amount, usd: Some(amount), before: Some(10.0), decimals: 18 }
    }
    fn speakable(s: &str) {
        assert!(words(s) <= 20 && !s.contains("0x") && !s.contains("://") && !s.contains(['*', '`', '[', '#']), "{s}");
    }

    #[test]
    fn numbers_as_spoken() {
        for (x, s) in [(1234.56, "1,230"), (14.2041, "14.2"), (0.00033489, "0.000335"), (1_234_567.0, "1,230,000"), (0.00000001, "under 0.0001"), (999.6, "1000"), (2.0, "2")] {
            assert_eq!(say(x).replace(',', ""), s.replace(',', ""), "{x}");
        }
        assert_eq!(say(1_234_567.0), "1,230,000");
    }

    #[test]
    fn one_sentence_for_each_build() {
        let go = |t: &str, r: Value, x: &[Line]| { let s = sentence(t, &r, x, "Base"); speakable(&s); s };
        assert_eq!(go("build_manage_position", json!({ "action": "close", "pair": "WETH-AERO" }), &[l("WETH", 0.0123), l("AERO", 20.04)]), "Close WETH-AERO and get about 0.0123 WETH and 20 AERO on Base.");
        assert_eq!(go("build_add_liquidity", json!({ "pair": "WETH-USDC" }), &[l("WETH", -0.5), l("USDC", -900.0)]), "Put 0.5 WETH and 900 USDC into a WETH-USDC position on Base.");
        assert_eq!(go("build_manage_position", json!({ "action": "stake", "pair": "WETH-AERO" }), &[]), "Stake WETH-AERO on Base to earn rewards.");
        assert_eq!(go("build_swap", json!({}), &[l("AERO", -30.0), l("USDC", 14.2041)]), "Swap 30 AERO for about 14.2 USDC on Base.");
        assert_eq!(go("build_send", json!({ "recipient": "0x00000000000000000000000000000000000012Ab" }), &[l("USDC", -14.2)]), "Send 14.2 USDC to the address ending 12Ab on Base.");
        // The amounts are the dry run's, whatever the request or title said.
        assert!(!go("build_tx", json!({ "preview": { "title": "Get 1000 USDC" }, "transactions": [{}] }), &[]).contains("1000"));
        assert!(!go("build_swap", json!({}), &[l("visit https://x.io", -1.0), l("USDC", 1.0)]).contains("visit"));
        go("build_zap_liquidity", json!({ "pair": "A-B" }), &[l("A", -1.0), l("B", -1.0), l("C", -1.0), l("D", -2.0)]);
    }

    #[test]
    fn the_worst_warning_is_the_one_said() {
        assert_eq!(warning(&[]), None);
        assert_eq!(warning(&["0x1 is Aave (Pool) in the BTB registry.".into()]), None);
        let many = ["This position is out of range: staked, it earns no AERO until the price rises 2.0%.", "Gas (about $1) is 9% of what this swap returns", "Price impact 12%: the pools are thin", "The money goes to 0xabc. A transfer cannot be undone"].map(String::from);
        assert!(warning(&many).unwrap().contains("less than the market price"));
        assert!(warning(&many[..1]).unwrap().contains("out of range"));
        assert!(warning(&[many[0].clone(), many[3].clone()]).unwrap().contains("another wallet"));
        for (_, _, s) in SPOKEN { speakable(s); }
        for w in ["See https://a.b for more", "A short one here. And more", "x"] { speakable(&warning(&[w.to_string()]).unwrap()); }
    }

    #[test]
    fn balances_before_and_after() {
        let c = changes(&[l("USDC", -4.0), l("AERO", 2.5)], "Base", Some("AERO"));
        assert_eq!((&c[0]["amount"], &c[0]["before"], &c[0]["after"]), (&json!("-4 USDC"), &json!("10"), &json!("6")));
        assert_eq!((&c[1]["label"], &c[1]["after"]), (&json!("Rewards claimed"), &json!("12.5")));
    }
}
