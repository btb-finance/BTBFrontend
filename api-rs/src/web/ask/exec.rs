//! Running one tool call the model asked for, after the checks it cannot talk its way past, and turning the result into what
//! the page shows: charts, a sign card, the text the model reads next.

use super::*;

pub(super) struct Outcome {
    pub text: String,
    pub ok: bool,
    pub charts: Vec<Value>,
    pub card: Option<Value>,
    pub sign_link: Option<String>,
    pub rows: usize,
    pub ms: u64,
}

impl Outcome {
    fn failed(text: impl Into<String>) -> Outcome {
        Outcome { text: text.into(), ok: false, charts: vec![], card: None, sign_link: None, rows: 0, ms: 0 }
    }
}

pub(super) fn is_build_call(name: &str) -> bool {
    name == "build" || name.starts_with("build_")
}

pub(super) fn is_hidden_call(name: &str, args: &Map<String, Value>) -> bool {
    HIDDEN.contains(&name)
        || (name == "build" && args.get("action").and_then(|v| v.as_str()).map(str::trim) == Some("add_liquidity"))
}

/// Force the connected wallet into build arguments at top level and inside nested `args`,
/// so the connected wallet always wins over any wallet the model typed.
pub(super) fn force_wallet(name: &str, args: &mut Map<String, Value>, wallet: &str) {
    if !is_build_call(name) {
        return;
    }
    args.insert("wallet".into(), json!(wallet));
    if let Some(sub) = args.get_mut("args").and_then(|v| v.as_object_mut()) {
        sub.insert("wallet".into(), json!(wallet));
    }
}

/// Pure pre-flight validation for a tool call in Ask chat (used by `call` and unit tests).
pub(super) fn prepare_call(
    name: &str,
    mut args: Map<String, Value>,
    wallet: &Option<String>,
    offered: &std::collections::HashSet<String>,
    seen: &str,
) -> Result<Map<String, Value>, String> {
    if is_hidden_call(name, &args) {
        return Err("Not available here. Use build zap (one token in, both sides made for you), or give the person the pool's Add liquidity button.".into());
    }
    let open_build = name == "build" && args.get("action").and_then(|v| v.as_str()).is_some_and(|a| BUILD_WITHOUT_WALLET.contains(&a.trim()));
    if is_build_call(name) && wallet.is_none() && !open_build {
        return Err("Error: no wallet connected. Ask the person to connect one first.".into());
    }
    if !offered.contains(name) {
        return Err(format!("Error: no tool named {name}."));
    }
    if let Some(w) = wallet {
        force_wallet(name, &mut args, w);
    }
    if is_build_call(name) {
        guard_build(name, &args, seen)?;
    }
    Ok(args)
}

pub(super) async fn call(app: &App, name: &str, args: Map<String, Value>, wallet: &Option<String>, offered: &std::collections::HashSet<String>, seen: &str, budget: u64) -> Outcome {
    let args = match prepare_call(name, args, wallet, offered, seen) {
        Ok(a) => a,
        Err(msg) => return Outcome::failed(msg),
    };
    let t0 = std::time::Instant::now();
    match tokio::time::timeout(std::time::Duration::from_secs(budget), api_uncounted(app, name, args.clone())).await {
        Ok(Ok(v)) => Outcome {
            ok: true,
            charts: vec![],
            card: sign::card(name, &v),
            sign_link: v["signLink"].as_str().map(String::from),
            rows: charts::rows_of(&v),
            ms: t0.elapsed().as_millis() as u64,
            text: new_links(&fit(&v, 9000)),
        },
        Ok(Err(e)) => {
            // A wrong argument is corrected from this line, not by guessing.
            let takes = args.get("action").and_then(|v| v.as_str()).and_then(|a| crate::registry_tools::find_action(name, a.trim())).map(|s| format!(" What it takes (* is needed): {}", crate::registry_tools::args_line(s))).unwrap_or_default();
            Outcome::failed(format!("Error: {}{takes}", e.chars().take(500).collect::<String>()))
        }
        Err(_) => Outcome::failed("Error: this lookup took too long; answer without it or suggest the matching page."),
    }
}

/// One text for a call, the same however its arguments are ordered or nested, to notice a repeat.
pub(super) fn same_call(name: &str, args: &Map<String, Value>) -> String {
    let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("").trim();
    let flat: std::collections::BTreeMap<String, String> = crate::registry_tools::flatten_group_args(args).into_iter().map(|(k, v)| (k, v.to_string().to_lowercase())).collect();
    format!("{name} {action} {flat:?}")
}

/// A result as text the model can use, at most about `max` characters. What only a page or a wallet needs (logos, calldata,
/// empty fields) goes first; then the longest list loses rows from its end, whole rows only, and the text says how many.
/// Cutting the text itself gave the model half a row and no sign that more existed.
pub(super) fn fit(v: &Value, max: usize) -> String {
    fn slim(v: &mut Value) {
        match v {
            Value::Object(m) => {
                m.retain(|k, x| !x.is_null() && !matches!(k.as_str(), "tokenLogos" | "dexLogo" | "chainLogo" | "logo" | "logos" | "data" | "calldata" | "signQrUrl"));
                m.values_mut().for_each(slim);
            }
            Value::Array(a) => a.iter_mut().for_each(slim),
            _ => {}
        }
    }
    /// The path to the list with the most text that still has more than one row.
    fn longest(v: &Value, at: String, best: &mut (usize, String)) {
        match v {
            Value::Array(a) => {
                let n = v.to_string().len();
                if a.len() > 1 && n > best.0 {
                    *best = (n, at.clone());
                }
                a.iter().enumerate().for_each(|(i, x)| longest(x, format!("{at}/{i}"), best));
            }
            Value::Object(m) => m.iter().for_each(|(k, x)| longest(x, format!("{at}/{}", k.replace('~', "~0").replace('/', "~1")), best)),
            _ => {}
        }
    }
    let mut v = v.clone();
    slim(&mut v);
    let mut cut: std::collections::BTreeMap<String, (usize, usize)> = Default::default();
    let mut text = v.to_string();
    while text.len() > max {
        let mut best = (0, String::new());
        longest(&v, String::new(), &mut best);
        let Some(Value::Array(a)) = (best.0 > 0).then(|| v.pointer_mut(&best.1)).flatten() else { break };
        let had = a.len();
        // Straight to about the right size, always at least one row less.
        let keep = (had * max / text.len()).clamp(1, had - 1);
        a.truncate(keep);
        cut.entry(best.1).and_modify(|e| e.0 = keep).or_insert((keep, had));
        text = v.to_string();
    }
    let mut text: String = if text.len() > max { text.chars().take(max).collect() } else { text };
    if !cut.is_empty() {
        let said: Vec<String> = cut.iter().map(|(k, (n, of))| format!("{} shows {n} of {of}", if k.is_empty() { "the list" } else { k.trim_start_matches('/') })).collect();
        text.push_str(&format!("\n(Shortened: {}. Ask with a filter or a smaller limit for others.)", said.join("; ")));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offered_with_build() -> std::collections::HashSet<String> {
        ["build".to_string(), "token".to_string()].into_iter().collect()
    }

    #[test]
    fn long_results_lose_whole_rows() {
        let rows: Vec<Value> = (0..60).map(|i| json!({ "name": format!("row {i}"), "apr": i, "dexLogo": "x".repeat(200), "note": "n".repeat(300), "none": null })).collect();
        let t = fit(&json!({ "markets": rows, "notes": ["keep me"], "count": 60 }), 5000);
        let (body, said) = t.split_once('\n').expect("says it was shortened");
        let v: Value = serde_json::from_str(body).expect("still whole");
        let n = v["markets"].as_array().unwrap().len();
        assert!(body.len() <= 5000 && (8..60).contains(&n), "{n} rows");
        assert_eq!((v["markets"][0]["name"].as_str(), v["notes"][0].as_str()), (Some("row 0"), Some("keep me")));
        assert!(!body.contains("dexLogo") && !body.contains("null"));
        assert!(said.contains(&format!("markets shows {n} of 60")), "{said}");
        assert_eq!(fit(&json!({ "a": [1, 2] }), 5000), r#"{"a":[1,2]}"#);
        assert!(fit(&json!([["x".repeat(9000)]]), 500).len() < 700, "one huge row still ends");
    }

    #[test]
    fn the_same_call_is_noticed() {
        let m = |v: Value| v.as_object().unwrap().clone();
        let a = same_call("pool", &m(json!({ "action": "top", "args": { "chain": "base", "limit": 5 } })));
        assert_eq!(a, same_call("pool", &m(json!({ "limit": 5, "chain": "Base", "action": "top" }))));
        assert_ne!(a, same_call("pool", &m(json!({ "action": "top", "args": { "chain": "base", "limit": 6 } }))));
        assert_ne!(a, same_call("pool", &m(json!({ "action": "search", "args": { "chain": "base", "limit": 5 } }))));
    }

    #[test]
    fn a_quote_needs_no_wallet() {
        let args = |a: &str| json!({ "action": a, "args": {} }).as_object().unwrap().clone();
        assert!(prepare_call("build", args("quote"), &None, &offered_with_build(), "").is_ok());
        assert!(prepare_call("build", args("swap"), &None, &offered_with_build(), "").is_err());
    }

    #[test]
    fn build_call_gets_connected_wallet() {
        let connected = Some("0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045".to_string());
        let mut args = Map::new();
        args.insert("action".into(), json!("swap"));
        args.insert("wallet".into(), json!("0x1111111111111111111111111111111111111111"));
        args.insert("args".into(), json!({
            "chain": "base",
            "wallet": "0x2222222222222222222222222222222222222222",
            "tokenIn": "USDC",
            "tokenOut": "WETH",
            "amount": "10"
        }));
        let out = prepare_call("build", args, &connected, &offered_with_build(), "").expect("allowed");
        assert_eq!(out["wallet"], "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045");
        assert_eq!(out["args"]["wallet"], "0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045");
        // No wallet connected must fail.
        assert!(prepare_call("build", out, &None, &offered_with_build(), "").is_err());
    }

    #[test]
    fn build_call_refuses_invented_address() {
        let connected = Some("0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045".to_string());
        let mut args = Map::new();
        args.insert("action".into(), json!("swap"));
        args.insert("args".into(), json!({
            "chain": "base",
            "tokenOut": "0x3333333333333333333333333333333333333333"
        }));
        assert!(prepare_call("build", args.clone(), &connected, &offered_with_build(), "nothing seen").is_err());
        assert!(prepare_call("build", args, &connected, &offered_with_build(), "found 0x3333333333333333333333333333333333333333").is_ok());
    }

    #[test]
    fn build_tx_refuses_unlimited_approve() {
        let connected = Some("0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045".to_string());
        let mut args = Map::new();
        args.insert("action".into(), json!("tx"));
        args.insert("args".into(), json!({
            "chain": "base",
            "to": "0x4444444444444444444444444444444444444444",
            "function": "approve(address,uint256)",
            "args": ["0x5555555555555555555555555555555555555555", "115792089237316195423570985008687907853269984665640564039457584007913129639935"]
        }));
        assert!(prepare_call("build", args, &connected, &offered_with_build(), "0x4444444444444444444444444444444444444444").is_err());
    }

    #[test]
    fn build_add_liquidity_refused_in_ask() {
        let connected = Some("0xd8dA6BF26964aF9D7eEd9e03E53415D37aA96045".to_string());
        let mut args = Map::new();
        args.insert("action".into(), json!("add_liquidity"));
        args.insert("args".into(), json!({ "chain": "base" }));
        assert!(prepare_call("build", args.clone(), &connected, &offered_with_build(), "").is_err());
        args.insert("action".into(), json!(" add_liquidity "));
        assert!(prepare_call("build", args, &connected, &offered_with_build(), "").is_err());
    }
}
