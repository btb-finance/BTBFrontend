//! BTB Market Data (`/mcp/data`): a second MCP connector with market data only. Prices, yields, pools, gas, lending and
//! staking rates, protocols and token checks. Nothing here builds a transaction, signs, reads a wallet or keeps alerts,
//! so it suits places that take data-only connectors (Claude's Home Screen widgets do not take connectors that handle
//! money). Calls go through the same handler, limits and pricing as `/mcp`.

use super::*;

const INSTRUCTIONS: &str = "BTB Market Data: read-only crypto and DeFi market data across Ethereum, Base, BNB Chain, Arbitrum, Solana and more. Token prices, yields, lending and staking rates, liquidity pools with risk grades, gas, protocol TVL, tokenized stocks and token safety checks. This connector only reads public market data: it does not read wallets, build or sign transactions, or move money. Not financial advice.";

fn server_info() -> Value {
    json!({
        "name": "btb-market-data",
        "title": "BTB Market Data",
        "version": "1.0.0",
        "websiteUrl": pools::SITE,
        "icons": [{ "src": "https://mcp.btb.finance/logo.png", "mimeType": "image/png", "sizes": ["192x192"] }],
    })
}

/// Built from the unified registry (`registry_tools`): only read-only public market data actions.
pub fn allowed(name: &str) -> bool {
    crate::registry_tools::is_market_data_allowed(name, None)
}

async fn one(app: &App, m: Value, client: &str, caller: &Caller, meta: &ReqMeta) -> Option<Value> {
    let id = m.get("id").cloned().unwrap_or(Value::Null);
    let method = m["method"].as_str().unwrap_or("");
    match method {
        "initialize" => Some(rpc_result(&id, json!({
            "protocolVersion": crate::mcp_version(m["params"]["protocolVersion"].as_str()),
            "capabilities": { "tools": { "listChanged": false } },
            "serverInfo": server_info(),
            "instructions": INSTRUCTIONS,
        }))),
        "tools/list" => {
            Some(rpc_result(&id, json!({ "tools": crate::registry_tools::market_data_definitions() })))
        }
        "prompts/list" => Some(rpc_result(&id, json!({ "prompts": [] }))),
        "resources/list" => Some(rpc_result(&id, json!({ "resources": [] }))),
        "resources/templates/list" => Some(rpc_result(&id, json!({ "resourceTemplates": [] }))),
        "logging/setLevel" => Some(rpc_result(&id, json!({}))),
        "tools/call" => {
            let name = m["params"]["name"].as_str().unwrap_or("");
            let args_map = m["params"]["arguments"].as_object();
            if !crate::registry_tools::is_market_data_allowed(name, args_map) {
                return Some(rpc_error(&id, -32602, &format!("{name} is not part of BTB Market Data. It reads market data only; the full BTB Finance connector is at https://mcp.btb.finance/mcp")));
            }
            paid_rpc(app, m, client, caller, meta).await
        }
        "ping" | "notifications/initialized" => paid_rpc(app, m, client, caller, meta).await,
        _ => id.is_null().then_some(()).map_or_else(|| Some(rpc_error(&id, -32601, &format!("Method not found: {method}"))), |_| None),
    }
}

pub async fn mcp_data(State(app): State<App>, h: HeaderMap, body: Bytes) -> Response {
    let client = stats::client_of(h.get("user-agent").and_then(|v| v.to_str().ok()).unwrap_or(""));
    let Ok(parsed) = serde_json::from_slice::<Value>(&body) else {
        return json_response(StatusCode::BAD_REQUEST, &rpc_error(&Value::Null, -32700, "Parse error"));
    };
    let caller = Caller::Anonymous(client_ip(&h));
    let meta = req_meta(&h, "mcp", None);
    match parsed {
        Value::Array(batch) => {
            let mut out = Vec::new();
            for m in batch {
                if let Some(r) = one(&app, m, client, &caller, &meta).await {
                    out.push(r);
                }
            }
            if out.is_empty() { StatusCode::ACCEPTED.into_response() } else { json_response(StatusCode::OK, &Value::Array(out)) }
        }
        m => match one(&app, m, client, &caller, &meta).await {
            Some(r) => json_response(StatusCode::OK, &r),
            None => StatusCode::ACCEPTED.into_response(),
        },
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn data_tools_only_read() {
        for t in crate::registry_tools::market_data_definitions() {
            let n = t["name"].as_str().unwrap();
            assert_ne!(n, "build");
            assert_ne!(n, "wallet");
            assert_ne!(n, "manage");
            assert_eq!(t["annotations"]["readOnlyHint"], true, "{n} must be read-only");
        }
        assert!(!crate::registry_tools::is_market_data_allowed("build", None));
        assert!(!crate::registry_tools::is_market_data_allowed("wallet", None));
        assert!(!crate::registry_tools::is_market_data_allowed("manage", None));
        assert!(crate::registry_tools::is_market_data_allowed("token", None));
        assert!(crate::registry_tools::is_market_data_allowed("price", None));
    }
}
