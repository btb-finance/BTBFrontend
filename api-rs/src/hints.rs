//! What a caller gets next to an error: what is wrong with the call, a call that works, and where to ask for help.
//! REST puts them beside `error.message` as `hint`, `example` and `help`; MCP adds them to the error text. The message
//! and the code of an error never change here. A good answer to a call with a word nobody knows gets `argumentNotes`.

use crate::registry_tools::{self, ActionSpec};
use serde_json::{json, Map, Value};

pub const HELP: &str = "Stuck? Write to hello@btb.finance, we help for free. Docs: https://btb.finance/developers";

/// A public wallet for examples that only read.
const SAMPLE_WALLET: &str = "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045";

pub struct Fix {
    pub hint: String,
    pub example: Option<Value>,
}

/// Names people use for an argument that is called something else here.
const ALSO: &[(&str, &[&str])] = &[
    ("wallet", &["address", "owner", "account", "user", "from", "walletaddress"]),
    ("chain", &["network", "chainid", "chainname", "blockchain"]),
    ("token", &["address", "contract", "tokenaddress", "symbol", "coin"]),
    ("symbol", &["token", "ticker", "coin", "asset"]),
    ("query", &["q", "search", "token", "symbol", "name"]),
    ("pool", &["address", "poolid", "pooladdress", "id"]),
    ("amountUsd", &["amount", "usd", "value"]),
    ("amount", &["amountin", "value", "qty"]),
    ("borrow", &["debt", "loan", "want", "borrowtoken", "debttoken", "loantoken", "loanasset", "debtasset"]),
    ("debt", &["borrow", "loan", "borrowtoken", "debttoken", "loantoken"]),
    ("collateral", &["supply", "give", "deposit", "against", "coll", "collateraltoken", "token", "asset"]),
    ("collateralAmount", &["amount", "supplyamount", "depositamount"]),
    ("borrowAmount", &["debtamount", "loanamount"]),
    ("minAvailableUsd", &["minliquidity", "minliquidityusd", "minavailable", "available", "liquidity"]),
];

/// Arguments some tools read without listing them, and what pages add to an address: never called unknown.
const QUIET: &[&str] = &["safe", "sendTo", "pot", "secret", "pt", "function", "limits", "keepHealth", "manageKey", "api_key", "key", "schema", "action", "args", "format", "v", "t", "ts", "ref"];

fn plain(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect()
}

/// Letters to change to get from one word to the other. Words over 40 letters are never close.
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().max(b.len()) > 40 {
        return usize::MAX;
    }
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut left_up = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let up = row[j + 1];
            row[j + 1] = (left_up + usize::from(x != y)).min(up + 1).min(row[j] + 1);
            left_up = up;
        }
    }
    row[b.len()]
}

/// The argument somebody probably meant, among those the action takes and the call did not already give.
fn meant<'a>(wrong: &str, free: &[&'a str]) -> Option<&'a str> {
    let w = plain(wrong);
    free.iter().copied().find(|p| plain(p) == w)
        .or_else(|| ALSO.iter().filter(|(_, names)| names.contains(&w.as_str())).find_map(|(p, _)| free.iter().copied().find(|f| f == p)))
        .or_else(|| free.iter().copied().map(|p| (distance(&plain(p), &w), p)).filter(|(d, p)| *d <= 2 && p.len() > 3).min_by_key(|(d, _)| *d).map(|(_, p)| p))
}

fn is_call_mistake(msg: &str) -> bool {
    msg.starts_with("Input validation error") || msg.contains("is required")
}

/// Text from the caller, short and on one line.
fn quoted(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(40).collect()
}

fn example_args(spec: &ActionSpec) -> Map<String, Value> {
    let mut m = serde_json::from_str::<Value>(spec.example).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default();
    if !matches!(spec.group, "build" | "manage") && m.get("wallet").and_then(|w| w.as_str()) == Some("0x...") {
        m.insert("wallet".into(), json!(SAMPLE_WALLET));
    }
    m
}

fn rest_example(spec: &ActionSpec) -> Value {
    let args = example_args(spec);
    let url = format!("https://btb.finance/api/v1/{}/{}", spec.group, spec.action);
    if matches!(spec.group, "build" | "manage") || args.values().any(|v| v.is_array() || v.is_object()) {
        return json!({ "method": "POST", "url": url, "body": args });
    }
    let q: Vec<String> = args.iter().map(|(k, v)| format!("{k}={}", crate::swap::urlencode(&v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())))).collect();
    json!({ "method": "GET", "url": if q.is_empty() { url } else { format!("{url}?{}", q.join("&")) } })
}

fn mcp_example(spec: &ActionSpec) -> Value {
    json!({ "name": spec.group, "arguments": { "action": spec.action, "args": example_args(spec) } })
}

/// The hint for a call an action refused: what is missing, which names are wrong, and everything it takes. None when the
/// call itself was fine (no such price, a node that did not answer): the message says what happened then.
fn hint(spec: &ActionSpec, args: &Map<String, Value>, msg: &str) -> Option<String> {
    if !is_call_mistake(msg) {
        return None;
    }
    let schema = registry_tools::legacy_schema(spec.legacy);
    let props: Vec<&str> = schema["properties"].as_object().into_iter().flatten().map(|(k, _)| k.as_str()).collect();
    let missing: Vec<&str> = schema["required"].as_array().into_iter().flatten().filter_map(|r| r.as_str()).filter(|r| !args.contains_key(*r)).collect();
    let free: Vec<&str> = missing.iter().copied().chain(props.iter().copied().filter(|p| !args.contains_key(*p) && !missing.contains(p))).collect();
    let mut out = Vec::new();
    if !missing.is_empty() {
        out.push(format!("Missing: {}.", missing.join(", ")));
    }
    for k in args.keys().filter(|k| !props.contains(&k.as_str())).take(3) {
        out.push(match meant(k, &free) {
            Some(p) => format!("\"{}\" is not an argument here, did you mean \"{p}\"?", quoted(k)),
            None => format!("\"{}\" is not an argument here.", quoted(k)),
        });
    }
    out.push(format!("Arguments (* is needed) of {}.", registry_tools::args_line(spec)));
    Some(out.join(" "))
}

pub fn rest(tool: &str, args: &Map<String, Value>, msg: &str) -> Option<Fix> {
    let spec = registry_tools::find_by_legacy(tool)?;
    Some(Fix { hint: hint(spec, args, msg)?, example: Some(rest_example(spec)) })
}

/// Words in the call that the action does not take, each with the one probably meant.
fn ignored(spec: &ActionSpec, args: &Map<String, Value>) -> Vec<String> {
    // The names agents use for the same thing (chainId, address) are understood, so they are not unknown.
    let args = crate::tools::normalize(spec.legacy, args);
    let schema = registry_tools::legacy_schema(spec.legacy);
    let Some(props) = schema["properties"].as_object() else { return vec![] };
    let free: Vec<&str> = props.keys().map(|k| k.as_str()).filter(|p| !args.contains_key(*p)).collect();
    // A wallet on any call names the BTB Mining player it counts for.
    args.iter().filter(|(k, v)| !v.is_null() && k.as_str() != "wallet" && !props.contains_key(*k) && !QUIET.contains(&k.as_str()) && !k.starts_with('_') && !k.starts_with("utm_")).take(5).map(|(k, _)| {
        let also = meant(k, &free).map(|p| format!(" Did you mean \"{p}\"?")).unwrap_or_default();
        format!("\"{}\" is not an argument of {}, so it was ignored.{also}", quoted(k), spec.legacy)
    }).collect()
}

/// Says so in a good answer when a word of the call was not understood (`argumentNotes`). Never an error, and an answer
/// to a call without such a word stays exactly as it is. `name` is a tool, or a group with its action in `raw`.
pub fn note(name: &str, raw: &Map<String, Value>, answer: &mut Value) {
    let group = registry_tools::is_group(name);
    let spec = if group { raw.get("action").and_then(|v| v.as_str()).and_then(|a| registry_tools::find_action(name, a.trim())) } else { registry_tools::find_by_legacy(name) };
    let (Some(spec), Some(o)) = (spec, answer.as_object_mut()) else { return };
    let l = if group { ignored(spec, &registry_tools::flatten_group_args(raw)) } else { ignored(spec, raw) };
    if !l.is_empty() && !o.contains_key("argumentNotes") {
        o.insert("argumentNotes".into(), json!(l));
    }
}

/// A name without the marks and plural endings people get wrong: "wallets/token-prices" is "wallet_token_price".
fn stem(s: &str) -> String {
    s.to_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|p| !p.is_empty()).map(|p| if p.len() > 3 { p.trim_end_matches('s') } else { p }).collect::<Vec<_>>().join("_")
}

/// Actions whose own name (group and action, or the older tool name) is a letter or two away from what was asked for.
fn same_name(words: &str) -> Vec<&'static ActionSpec> {
    let whole = stem(words);
    let last = stem(words.rsplit(['/', ' ']).next().unwrap_or(""));
    // The path of the older routes: /wallets/{address}/positions.
    let ends = format!("{}_{last}", stem(words.split(['/', ' ']).next().unwrap_or("")));
    let mut l: Vec<(usize, &ActionSpec)> = registry_tools::ACTIONS.iter().filter_map(|s| {
        let names = [stem(s.legacy), stem(&format!("{} {}", s.group, s.action))];
        let d = names.iter().flat_map(|n| [distance(n, &whole), distance(n, &last), distance(n, &ends)]).min()?;
        (d <= (last.len() / 5).min(2)).then_some((d, s))
    }).collect();
    l.sort_by_key(|(d, _)| *d);
    l.into_iter().map(|(_, s)| s).collect()
}

/// Actions close to what was asked for, best first: by name, then by what they do.
fn near(words: &str) -> Vec<&'static ActionSpec> {
    let mut l = same_name(words);
    for s in by_meaning(words) {
        if !l.iter().any(|x| x.group == s.group && x.action == s.action) {
            l.push(s);
        }
    }
    l.truncate(3);
    l
}

fn by_meaning(words: &str) -> Vec<&'static ActionSpec> {
    let q: String = words.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' }).take(80).collect();
    let mut a = Map::new();
    a.insert("query".into(), json!(q.trim()));
    let Ok(r) = registry_tools::run_find_tool(&a) else { return vec![] };
    r["matches"].as_array().into_iter().flatten().filter_map(|m| registry_tools::find_action(m["group"].as_str()?, m["action"].as_str()?)).take(3).collect()
}

/// For a path, action or tool that does not exist: the closest ones that do, else where the list is.
pub fn unknown(words: &str) -> Option<Fix> {
    let l = near(words);
    let Some(first) = l.first() else {
        return Some(Fix { hint: "Every action, with its arguments, is in the list at /api/v1/tools.".into(), example: Some(json!({ "method": "GET", "url": "https://btb.finance/api/v1/tools" })) });
    };
    let names: Vec<String> = l.iter().map(|s| format!("/api/v1/{}/{}", s.group, s.action)).collect();
    Some(Fix { hint: format!("Closest: {}.", names.join(", ")), example: Some(rest_example(first)) })
}

/// The error text of an MCP tool call, with how to call it right when the call was the mistake.
pub fn mcp(name: &str, raw: &Map<String, Value>, msg: &str) -> String {
    let action = raw.get("action").and_then(|v| v.as_str()).unwrap_or("").trim();
    let group = registry_tools::is_group(name);
    let spec = if group { registry_tools::find_action(name, action) } else { registry_tools::find_by_legacy(name) };
    let (hint, spec) = match spec {
        Some(s) => {
            let args = if group { registry_tools::flatten_group_args(raw) } else { raw.clone() };
            match hint(s, &args, msg) {
                Some(h) => (h, s),
                None => return msg.to_string(),
            }
        }
        None if group && !action.is_empty() => {
            let l: Vec<_> = near(&format!("{name} {action}")).into_iter().filter(|s| s.group == name).collect();
            let Some(first) = l.first().copied() else { return msg.to_string() };
            (format!("Closest: {}.", l.iter().map(|s| s.action).collect::<Vec<_>>().join(", ")), first)
        }
        None => return msg.to_string(),
    };
    format!("{msg}\n\nHint: {hint}\nExample: {}\n{HELP}", mcp_example(spec))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn says_what_is_missing_and_which_name_is_wrong() {
        let f = rest("token_price", &args(json!({ "network": "base" })), "Input validation error: chain is required").unwrap();
        assert!(f.hint.contains("\"network\" is not an argument here, did you mean \"chain\"?"), "{}", f.hint);
        assert!(f.hint.contains("Arguments"), "{}", f.hint);
        assert_eq!(f.example.unwrap()["url"], "https://btb.finance/api/v1/token/onchain_price?chain=base&token=USDC");
        let f = rest("wallet_activity", &args(json!({ "address": "0x1" })), "Input validation error: wallet is required").unwrap();
        assert!(f.hint.contains("did you mean \"wallet\"?"), "{}", f.hint);
    }

    #[test]
    fn an_unknown_word_is_said_in_the_answer() {
        let noted = |name: &str, raw: Value| { let mut v = json!({ "matches": 1 }); note(name, &args(raw), &mut v); v };
        let v = noted("borrow_options", json!({ "collateral": "BTC", "debt": "USDC" }));
        assert_eq!(v["argumentNotes"], json!(["\"debt\" is not an argument of borrow_options, so it was ignored. Did you mean \"borrow\"?"]));
        assert_eq!(v["matches"], 1);
        // The same through a group, with the arguments inside or beside.
        for raw in [json!({ "action": "borrow_options", "args": { "collateral": "BTC", "debt": "USDC" } }), json!({ "action": "borrow_options", "collateral": "BTC", "debt": "USDC" })] {
            assert!(noted("lend", raw)["argumentNotes"][0].as_str().unwrap().contains("\"borrow\""));
        }
        assert!(noted("price", json!({ "symbol": "BTC", "zzzqq": 1 }))["argumentNotes"][0].as_str().unwrap().ends_with("ignored."));
        // Only what is still free is offered.
        assert!(!noted("borrow_options", json!({ "collateral": "BTC", "borrow": "USDC", "debt": "USDC" })).to_string().contains("\"borrow\\\""));
    }

    #[test]
    fn a_right_call_is_answered_as_ever() {
        let quiet = |name: &str, raw: Value| { let mut v = json!({ "matches": 1 }); note(name, &args(raw), &mut v); assert_eq!(v, json!({ "matches": 1 }), "{name}"); };
        quiet("borrow_options", json!({ "collateral": "BTC", "borrow": "USDC", "chainId": 8453 }));
        quiet("wallet_activity", json!({ "address": "0x1", "network": "base" }));
        quiet("price", json!({ "symbol": "BTC", "utm_source": "x", "_": 1, "api_key": "k" }));
        quiet("find_tool", json!({ "query": "x", "y": 1 }));
        quiet("lend", json!({ "action": "nothing", "x": 1 }));
        for s in registry_tools::ACTIONS {
            quiet(s.legacy, Value::Object(example_args(s)));
        }
        // An answer that is a list has no room for a note and is left alone.
        let mut l = json!([1]);
        note("price", &args(json!({ "zzz": 1 })), &mut l);
        assert_eq!(l, json!([1]));
    }

    #[test]
    fn stays_quiet_when_the_call_was_right() {
        assert!(rest("price", &args(json!({ "symbol": "NOPE" })), "No price for \"NOPE\".").is_none());
        assert_eq!(mcp("price", &args(json!({ "symbol": "NOPE" })), "No price for \"NOPE\"."), "No price for \"NOPE\".");
    }

    #[test]
    fn finds_the_closest_action() {
        let raw = args(json!({ "action": "wallet_activity" }));
        let t = mcp("wallet", &raw, "Unknown action \"wallet_activity\" for group \"wallet\".");
        assert!(t.starts_with("Unknown action") && t.contains("Closest: activity"), "{t}");
        assert!(t.contains(HELP));
        assert!(unknown("wallets/portfolio").unwrap().hint.contains("/api/v1/wallet/portfolio"));
        for (asked, want) in [("wallet wallet_activity", "wallet/activity"), ("token_prices", "token/price"), ("tokens price", "token/price"), ("wallets/x/positons", "wallet/positions"), ("build_swaps", "build/swap")] {
            let h = unknown(asked).unwrap().hint;
            assert!(h.starts_with(&format!("Closest: /api/v1/{want}")), "{asked}: {h}");
        }
        assert!(unknown("qqzzxx").unwrap().hint.contains("/api/v1/tools"));
    }

    #[test]
    fn every_action_has_a_whole_example() {
        for s in registry_tools::ACTIONS {
            let e = rest_example(s);
            assert!(e["url"].as_str().unwrap().contains(s.action));
            if s.group == "build" {
                assert_eq!(e["method"], "POST", "{}", s.action);
                assert!(!e.to_string().contains(SAMPLE_WALLET), "a build example must not name somebody's wallet: {}", s.action);
            }
        }
    }

    #[test]
    fn counts_changed_letters() {
        assert_eq!((distance("walet", "wallet"), distance("", "abc"), distance("same", "same")), (1, 3, 0));
        assert_eq!(meant("walet", &["chain", "wallet"]), Some("wallet"));
        assert_eq!(meant("zzz", &["chain", "wallet"]), None);
    }
}
