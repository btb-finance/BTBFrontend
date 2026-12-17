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
        return Err("Not available here: give the person a pool or swap button instead.".into());
    }
    if is_build_call(name) && wallet.is_none() {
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
            text: new_links(&v.to_string()).chars().take(7000).collect(),
        },
        Ok(Err(e)) => Outcome::failed(format!("Error: {e}").chars().take(500).collect::<String>()),
        Err(_) => Outcome::failed("Error: this lookup took too long; answer without it or suggest the matching page."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offered_with_build() -> std::collections::HashSet<String> {
        ["build".to_string(), "token".to_string()].into_iter().collect()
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
