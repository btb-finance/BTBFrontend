//! Usage: how often each tool is called, from which assistant, how often it fails and how long it takes.
//! In memory since the server started (a restart resets it; durable once there is a database). GET /api/v1/stats.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

#[derive(Default, Clone)]
struct Count {
    calls: u64,
    errors: u64,
    ms: u64,
}

struct Stats {
    since: chrono::DateTime<chrono::Utc>,
    /// (client, tool) -> counts.
    calls: HashMap<(String, String), Count>,
    /// MCP connections (initialize) by the name the app gives for itself.
    connects: HashMap<String, u64>,
}

static S: LazyLock<Mutex<Stats>> = LazyLock::new(|| Mutex::new(Stats { since: chrono::Utc::now(), calls: HashMap::new(), connects: HashMap::new() }));

/// Which assistant or kind of client a request comes from, by its User-Agent.
pub fn client_of(user_agent: &str) -> &'static str {
    let ua = user_agent.to_lowercase();
    if ua.contains("claude") || ua.contains("anthropic") {
        "Claude"
    } else if ua.contains("openai") || ua.contains("chatgpt") {
        "ChatGPT"
    } else if ua.contains("cursor") || ua.contains("grok build") || ua.contains("grokbuild") {
        "Grok Build (Cursor)"
    } else if ua.contains("vscode") || ua.contains("visual studio code") || ua.contains("copilot") {
        "VS Code"
    } else if ua.contains("gemini") || ua.contains("google") {
        "Gemini"
    } else if ua.contains("curl") || ua.contains("python") || ua.contains("node") || ua.contains("axios") || ua.contains("go-http") {
        "Scripts"
    } else if ua.is_empty() {
        "Unknown"
    } else {
        "Other"
    }
}

/// One tool call that took `started.elapsed()`.
pub fn record(client: &str, tool: &str, ok: bool, started: Instant) {
    let ms = started.elapsed().as_millis() as u64;
    let mut s = S.lock().unwrap();
    // Guard against unbounded keys from made-up tool names.
    if s.calls.len() > 5_000 && !s.calls.contains_key(&(client.to_string(), tool.to_string())) {
        return;
    }
    let c = s.calls.entry((client.to_string(), tool.chars().take(64).collect())).or_default();
    c.calls += 1;
    c.ms += ms;
    if !ok {
        c.errors += 1;
    }
}

/// An MCP client connected (initialize), with the name it reports, e.g. "claude-ai" or "cursor-vscode".
pub fn connected(name: &str) {
    let name: String = name.chars().filter(|c| !c.is_control()).take(64).collect();
    let mut s = S.lock().unwrap();
    if s.connects.len() < 1_000 || s.connects.contains_key(&name) {
        *s.connects.entry(if name.is_empty() { "unnamed".into() } else { name }).or_default() += 1;
    }
}

pub fn report() -> Value {
    let s = S.lock().unwrap();
    let mut by_client: HashMap<&str, Count> = HashMap::new();
    let mut by_tool: HashMap<&str, Count> = HashMap::new();
    let mut total = Count::default();
    for ((client, tool), c) in &s.calls {
        for e in [by_client.entry(client.as_str()).or_default(), by_tool.entry(tool.as_str()).or_default()] {
            e.calls += c.calls;
            e.errors += c.errors;
            e.ms += c.ms;
        }
        total.calls += c.calls;
        total.errors += c.errors;
        total.ms += c.ms;
    }
    let row = |name: &str, c: &Count| json!({ "name": name, "calls": c.calls, "errors": c.errors, "avgMs": if c.calls > 0 { c.ms / c.calls } else { 0 } });
    let sorted = |m: &HashMap<&str, Count>| {
        let mut v: Vec<(&&str, &Count)> = m.iter().collect();
        v.sort_by(|a, b| b.1.calls.cmp(&a.1.calls));
        v.into_iter().map(|(n, c)| row(n, c)).collect::<Vec<_>>()
    };
    let mut detail: Vec<(&(String, String), &Count)> = s.calls.iter().collect();
    detail.sort_by(|a, b| b.1.calls.cmp(&a.1.calls));
    let mut connects: Vec<(&String, &u64)> = s.connects.iter().collect();
    connects.sort_by(|a, b| b.1.cmp(a.1));
    json!({
        "since": s.since.to_rfc3339(),
        "note": "Counts since this server started (a restart resets them). Clients are told apart by User-Agent; connections by the name each MCP app reports.",
        "total": row("all", &total),
        "byClient": sorted(&by_client),
        "byTool": sorted(&by_tool),
        "connectionsByApp": connects.iter().map(|(n, c)| json!({ "app": n, "connections": c })).collect::<Vec<_>>(),
        "byClientAndTool": detail.iter().take(100).map(|((cl, t), c)| { let mut r = row(t, c); r["client"] = json!(cl); r }).collect::<Vec<_>>(),
    })
}

/// The answer to a tools/call, read for success (MCP puts tool failures in result.isError).
pub fn ok_of(response: &Option<Value>) -> bool {
    match response {
        Some(r) => r.get("error").is_none() && r["result"]["isError"] != true,
        None => true,
    }
}
