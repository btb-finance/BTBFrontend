//! MCP 2026-07-28 ("modern") next to the older handshake versions ("legacy") on the same addresses. A modern client sends
//! no `initialize`: every request says its version in `_meta`, and every answer needs `resultType` (lists also `ttlMs` and
//! `cacheScope`). A client that gets a 200 without them neither works nor falls back to `initialize`: on 2026-12-24
//! ChatGPT refused to connect that way ("The server couldn't complete MCP setup").

use super::*;

const VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const SERVER: &str = "io.modelcontextprotocol/serverInfo";
/// Modern versions this server speaks, newest first. Legacy ones are in MCP_VERSIONS after them.
const MODERN: [&str; 1] = ["2026-07-28"];

pub struct Era {
    method: String,
    id: Value,
    pub modern: bool,
    refused: Option<Value>,
}

fn header<'a>(h: &'a HeaderMap, k: &str) -> Option<&'a str> {
    h.get(k).and_then(|v| v.to_str().ok()).map(str::trim)
}

/// `Mcp-Name` as sent, or decoded from its `=?base64?...?=` form for names outside ASCII.
fn plain(v: &str) -> String {
    v.strip_prefix("=?base64?").and_then(|x| x.strip_suffix("?="))
        .and_then(|x| base64::Engine::decode(&base64::engine::general_purpose::STANDARD, x).ok())
        .and_then(|b| String::from_utf8(b).ok())
        .unwrap_or_else(|| v.to_string())
}

impl Era {
    /// How this request opens, and the error to answer with when its version or headers cannot be served.
    pub fn of(h: &HeaderMap, m: &Value) -> Era {
        let method = m["method"].as_str().unwrap_or("").to_string();
        let id = m.get("id").cloned().unwrap_or(Value::Null);
        let asked = m["params"]["_meta"][VERSION].as_str();
        let sent = header(h, "mcp-protocol-version");
        let modern = method != "initialize" && (asked.is_some() || method == "server/discover" || sent.is_some_and(|v| MODERN.contains(&v)));
        let mut era = Era { method, id, modern, refused: None };
        if !modern {
            return era;
        }
        let error = |code: i64, message: String, data: Value| {
            let mut e = rpc_error(&era.id, code, &message);
            if !data.is_null() {
                e["error"]["data"] = data;
            }
            Some(e)
        };
        let differs = |k: &str, body: Option<&str>| match (header(h, k), body) {
            (Some(a), Some(b)) if plain(a) != b => error(-32020, format!("Header mismatch: the {k} header does not match the request body"), Value::Null),
            _ => None,
        };
        let name = match era.method.as_str() {
            "tools/call" | "prompts/get" => m["params"]["name"].as_str(),
            "resources/read" => m["params"]["uri"].as_str(),
            _ => None,
        };
        era.refused = differs("mcp-protocol-version", asked)
            .or_else(|| differs("mcp-method", Some(&era.method)))
            .or_else(|| differs("mcp-name", name))
            .or_else(|| match asked.or(sent) {
                Some(v) if !MODERN.contains(&v) => error(-32022, "Unsupported protocol version".into(), json!({ "supported": MCP_VERSIONS, "requested": v })),
                _ => None,
            });
        era
    }

    /// Methods the modern version removed: they belong to the handshake.
    fn gone(&self) -> bool {
        self.modern && matches!(self.method.as_str(), "ping" | "logging/setLevel")
    }

    /// The answer to send instead of running the request, if there is one.
    pub fn refuse(&mut self) -> Option<Value> {
        self.refused.take().or_else(|| self.gone().then(|| rpc_error(&self.id, -32601, &format!("Method not found: {}", self.method))))
    }

    /// Adds what a modern client needs to a reply. Legacy replies stay exactly as they were.
    pub fn complete(&self, mut reply: Value, info: &Value) -> Value {
        if self.modern && let Some(r) = reply.get_mut("result").and_then(Value::as_object_mut) {
            r.insert("resultType".into(), json!("complete"));
            let ttl = match self.method.as_str() {
                "server/discover" | "tools/list" | "prompts/list" | "resources/list" | "resources/templates/list" => Some(300_000),
                "resources/read" => Some(60_000),
                _ => None,
            };
            if let Some(ms) = ttl {
                r.insert("ttlMs".into(), json!(ms));
                r.insert("cacheScope".into(), json!("public"));
            }
            r.entry("_meta").or_insert_with(|| json!({}))[SERVER] = info.clone();
        }
        reply
    }

    fn status(&self, reply: &Value) -> StatusCode {
        match reply["error"]["code"].as_i64() {
            Some(-32601) if self.modern => StatusCode::NOT_FOUND,
            Some(-32022..=-32020) => StatusCode::BAD_REQUEST,
            _ => StatusCode::OK,
        }
    }

    /// The HTTP answer: 202 for a notification, and the status codes the modern version asks for on errors.
    pub fn respond(&self, reply: Option<Value>, info: &Value) -> Response {
        match reply {
            Some(r) => { let r = self.complete(r, info); json_response(self.status(&r), &r) }
            None => StatusCode::ACCEPTED.into_response(),
        }
    }
}

/// The result of `server/discover`; `complete` adds the server's name and the caching fields.
pub fn discover(capabilities: Value, instructions: &str) -> Value {
    json!({ "supportedVersions": MCP_VERSIONS, "capabilities": capabilities, "instructions": instructions })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heads(l: &[(&'static str, &str)]) -> HeaderMap {
        l.iter().map(|(k, v)| (axum::http::HeaderName::from_static(k), axum::http::HeaderValue::from_str(v).unwrap())).collect()
    }
    fn ask(method: &str, version: &str) -> Value {
        json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": { "name": "token", "_meta": { VERSION: version } } })
    }

    #[test]
    fn discover_has_every_field_the_2026_07_28_spec_requires() {
        let e = Era::of(&heads(&[("mcp-protocol-version", "2026-07-28"), ("mcp-method", "server/discover")]), &ask("server/discover", "2026-07-28"));
        let r = e.complete(rpc_result(&json!(7), discover(json!({ "tools": {} }), "hi")), &json!({ "name": "btb-finance", "version": "1" }));
        let r = &r["result"];
        assert_eq!((&r["resultType"], &r["supportedVersions"][0], &r["cacheScope"]), (&json!("complete"), &json!("2026-07-28"), &json!("public")));
        assert!(r["ttlMs"].is_i64() && r["capabilities"]["tools"].is_object());
        assert_eq!(r["_meta"][SERVER]["name"], "btb-finance");
        assert!(r["supportedProtocolVersions"].is_null());
    }

    #[test]
    fn modern_calls_are_completed_and_legacy_ones_left_alone() {
        let plain = || rpc_result(&json!(7), json!({ "content": [] }));
        let e = Era::of(&heads(&[("mcp-name", "=?base64?dG9rZW4=?=")]), &ask("tools/call", "2026-07-28"));
        let r = e.complete(plain(), &json!({}));
        assert_eq!(r["result"]["resultType"], "complete");
        assert!(r["result"]["ttlMs"].is_null());
        let old = Era::of(&heads(&[("mcp-protocol-version", "2025-11-25")]), &json!({ "id": 7, "method": "tools/call", "params": {} }));
        assert!(!old.modern);
        assert_eq!(old.complete(plain(), &json!({})), plain());
        // initialize always means the old handshake, whatever version it names, and is answered with an old one.
        assert!(!Era::of(&heads(&[("mcp-protocol-version", "2026-07-28")]), &json!({ "id": 1, "method": "initialize" })).modern);
        assert_eq!(mcp_version(Some("2026-07-28")), "2025-11-25");
        assert_eq!(mcp_version(Some("2025-06-18")), "2025-06-18");
    }

    #[test]
    fn what_cannot_be_served_gets_the_errors_clients_act_on() {
        let run = |h: &[(&'static str, &str)], m: Value| { let mut e = Era::of(&heads(h), &m); e.refuse().map(|r| (r["error"]["code"].as_i64().unwrap(), e.status(&r).as_u16(), r)) };
        let (code, status, r) = run(&[], ask("tools/list", "2099-01-01")).unwrap();
        assert_eq!((code, status), (-32022, 400));
        assert_eq!((&r["error"]["data"]["supported"][0], &r["error"]["data"]["requested"]), (&json!("2026-07-28"), &json!("2099-01-01")));
        assert_eq!(run(&[("mcp-method", "tools/call")], ask("tools/list", "2026-07-28")).unwrap().0, -32020);
        assert_eq!(run(&[("mcp-protocol-version", "2025-11-25")], ask("tools/list", "2026-07-28")).unwrap().0, -32020);
        assert_eq!(run(&[("mcp-name", "pool")], ask("tools/call", "2026-07-28")).unwrap().0, -32020);
        let (code, status, _) = run(&[], ask("ping", "2026-07-28")).unwrap();
        assert_eq!((code, status), (-32601, 404));
        assert!(run(&[("mcp-name", "token"), ("mcp-method", "tools/call")], ask("tools/call", "2026-07-28")).is_none());
        assert!(run(&[], json!({ "id": 1, "method": "ping" })).is_none());
    }
}
