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

pub(super) async fn call(app: &App, name: &str, mut args: Map<String, Value>, wallet: &Option<String>, offered: &std::collections::HashSet<String>, seen: &str, budget: u64) -> Outcome {
    if HIDDEN.contains(&name) {
        return Outcome::failed("Not available here: give the person a pool or swap button instead.");
    }
    if name.starts_with("build_") && wallet.is_none() {
        return Outcome::failed("Error: no wallet connected. Ask the person to connect one first.");
    }
    if !offered.contains(name) {
        return Outcome::failed(format!("Error: no tool named {name}."));
    }
    // On this page only the connected wallet can sign: build for it, whatever address was typed.
    if let Some(w) = wallet {
        if name.starts_with("build_") {
            args.insert("wallet".into(), json!(w));
        }
    }
    if name.starts_with("build_") {
        if let Err(e) = guard_build(name, &args, seen) {
            return Outcome::failed(e);
        }
    }
    let t0 = std::time::Instant::now();
    match tokio::time::timeout(std::time::Duration::from_secs(budget), api_uncounted(app, name, args.clone())).await {
        Ok(Ok(v)) => Outcome {
            ok: true,
            charts: charts::for_tool(name, &args, &v),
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
