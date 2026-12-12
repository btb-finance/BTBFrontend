//! `/developers`, `/api/docs`, and `/openapi.json`: interactive Swagger UI OpenAPI reference matching `api.psxlens.com/docs`,
//! auto-generated from all 66 BTB Finance MCP/REST tools so it never drifts out of date.

use super::*;
use std::collections::HashMap;

fn tag_for(path: &str, tool: &str) -> &'static str {
    if path.starts_with("/api/v1/build/") || tool.starts_with("build_") {
        "Builders (unsigned tx)"
    } else if path.starts_with("/api/v1/pools") || path.starts_with("/api/v1/dexes") || path.starts_with("/api/v1/chains") || path.starts_with("/api/v1/plan") || path.starts_with("/api/v1/smart-lps") || path.starts_with("/api/v1/aero") {
        "Pools & Liquidity"
    } else if path.starts_with("/api/v1/tokens") || path.starts_with("/api/v1/prices") || path.starts_with("/api/v1/pool-price") || path.starts_with("/logo/") {
        "Tokens, Prices & Logos"
    } else if path.starts_with("/api/v1/quote") || path.starts_with("/api/v1/bridge") || path.starts_with("/api/v1/solana") || path.starts_with("/api/v1/launch") {
        "Swaps, Bridge & Launches"
    } else if path.starts_with("/api/v1/lending") || path.starts_with("/api/v1/yield") || path.starts_with("/api/v1/borrow") || path.starts_with("/api/v1/staking") || path.starts_with("/api/v1/pendle") || path.starts_with("/api/v1/merkl") || path.starts_with("/api/v1/rwa") {
        "Lending, Yield & RWA"
    } else if path.starts_with("/api/v1/wallets") || path.starts_with("/api/v1/auto-manage") || path.starts_with("/api/v1/btb") {
        "Wallets & P&L"
    } else if path.starts_with("/api/v1/alerts") {
        "Alerts"
    } else if path.starts_with("/api/v1/contracts") || path.starts_with("/api/v1/tx") || path.starts_with("/api/v1/protocols") || path.starts_with("/api/v1/sign") {
        "Contracts & Protocols"
    } else {
        "Tools"
    }
}

fn params_from_schema(path: &str, schema: &Value, renames: &[(&str, &str)]) -> Vec<Value> {
    let mut out = Vec::new();
    let required: Vec<&str> = schema["required"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).collect();
    let props = schema["properties"].as_object();
    let mut path_params: Vec<String> = Vec::new();
    for seg in path.split('/') {
        if let Some(p) = seg.strip_prefix('{').and_then(|x| x.strip_suffix('}')) {
            path_params.push(p.to_string());
            let tool_arg = renames.iter().find(|(a, _)| *a == p).map(|(_, b)| *b).unwrap_or(p);
            let desc = props.and_then(|m| m.get(tool_arg)).and_then(|v| v["description"].as_str()).unwrap_or("");
            out.push(json!({
                "name": p,
                "in": "path",
                "required": true,
                "description": desc,
                "schema": { "type": "string" }
            }));
        }
    }
    if let Some(m) = props {
        for (k, v) in m {
            let param_name = renames.iter().find(|(_, b)| b == k).map(|(a, _)| *a).unwrap_or(k.as_str());
            if path_params.iter().any(|p| p == param_name) {
                continue;
            }
            let ty = match v["type"].as_str() {
                Some("integer") => "integer",
                Some("number") => "number",
                Some("boolean") => "boolean",
                _ => "string",
            };
            let mut sch = json!({ "type": ty });
            if let Some(en) = v.get("enum") {
                sch["enum"] = en.clone();
            }
            out.push(json!({
                "name": param_name,
                "in": "query",
                "required": required.contains(&k.as_str()),
                "description": v["description"].as_str().unwrap_or(""),
                "schema": sch
            }));
        }
    }
    out
}

/// `GET /openapi.json`: OpenAPI 3.0.3 spec generated live from all 66 BTB Finance REST + MCP tools.
pub async fn openapi_json(h: HeaderMap) -> Response {
    static CACHE: std::sync::LazyLock<std::sync::RwLock<HashMap<String, String>>> =
        std::sync::LazyLock::new(|| std::sync::RwLock::new(HashMap::new()));
    let base = crate::base_url(&h);
    if let Some(hit) = CACHE.read().ok().and_then(|g| g.get(&base).cloned()) {
        return (
            StatusCode::OK,
            [("content-type", "application/json"), ("cache-control", "public, max-age=300"), ("access-control-allow-origin", "*")],
            hit,
        )
            .into_response();
    }
    let defs: HashMap<String, Value> = tools::definitions()
        .into_iter()
        .filter_map(|d| Some((d["name"].as_str()?.to_string(), d)))
        .collect();
    let mut paths = Map::new();

    for (path, tool, renames) in crate::rest_route_list() {
        let def = defs.get(tool);
        let summary = def.and_then(|d| d["title"].as_str()).unwrap_or(tool);
        let desc = def.and_then(|d| d["description"].as_str()).unwrap_or("");
        let schema = def.map(|d| &d["inputSchema"]).cloned().unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
        let params = params_from_schema(path, &schema, &renames);
        let tag = tag_for(path, tool);
        let ok_resp = json!({ "200": { "description": "JSON response" } });
        paths.insert(
            path.to_string(),
            json!({
                "get": {
                    "operationId": format!("get_{tool}"),
                    "summary": summary,
                    "description": desc,
                    "tags": [tag],
                    "parameters": params,
                    "responses": ok_resp
                },
                "post": {
                    "operationId": format!("post_{tool}"),
                    "summary": format!("{summary} (JSON body)"),
                    "description": desc,
                    "tags": [tag],
                    "requestBody": { "content": { "application/json": { "schema": schema } } },
                    "responses": ok_resp
                }
            }),
        );
    }

    // Additional custom REST endpoints
    paths.insert("/api/v1/tokens/popular".into(), json!({
        "get": {
            "operationId": "get_tokens_popular",
            "summary": "Liquidity-ranked popular tokens on a chain",
            "description": "Returns top tokens ranked by live pool liquidity with unified compressed logo URLs.",
            "tags": ["Tokens, Prices & Logos"],
            "parameters": [
                { "name": "chain", "in": "query", "schema": { "type": "string", "default": "base" } },
                { "name": "limit", "in": "query", "schema": { "type": "integer", "default": 20 } }
            ],
            "responses": { "200": { "description": "JSON response" } }
        }
    }));
    paths.insert("/api/v1/tokens/catalog".into(), json!({
        "get": {
            "operationId": "get_tokens_catalog",
            "summary": "Full liquidity-ranked token catalog for a chain",
            "tags": ["Tokens, Prices & Logos"],
            "parameters": [
                { "name": "chain", "in": "query", "schema": { "type": "string", "default": "base" } }
            ],
            "responses": { "200": { "description": "JSON response" } }
        }
    }));
    paths.insert("/api/v1/bridge/chains".into(), json!({
        "get": {
            "operationId": "get_bridge_chains",
            "summary": "All 59 mainnet EVM chains supported by LI.FI bridging",
            "tags": ["Swaps, Bridge & Launches"],
            "responses": { "200": { "description": "JSON response" } }
        }
    }));
    paths.insert("/logo/token/{chain}/{address}".into(), json!({
        "get": {
            "operationId": "get_token_logo",
            "summary": "Compressed token logo image (<=64px, ~1-5 KB)",
            "tags": ["Tokens, Prices & Logos"],
            "parameters": [
                { "name": "chain", "in": "path", "required": true, "schema": { "type": "string" } },
                { "name": "address", "in": "path", "required": true, "schema": { "type": "string" } }
            ],
            "responses": { "200": { "description": "Compressed image bytes (WebP, JPEG, or SVG)" } }
        }
    }));
    paths.insert("/logo/chain/{chain}".into(), json!({
        "get": {
            "operationId": "get_chain_logo",
            "summary": "Compressed chain icon image (<=64px, ~1-3 KB)",
            "tags": ["Tokens, Prices & Logos"],
            "parameters": [
                { "name": "chain", "in": "path", "required": true, "schema": { "type": "string" } }
            ],
            "responses": { "200": { "description": "Compressed image bytes" } }
        }
    }));
    paths.insert("/api/v1/alerts".into(), json!({
        "get": {
            "operationId": "list_alerts",
            "summary": "List active price, APR, and LP out-of-range alerts",
            "tags": ["Alerts"],
            "parameters": [{ "name": "wallet", "in": "query", "schema": { "type": "string" } }],
            "responses": { "200": { "description": "JSON response" } }
        },
        "post": {
            "operationId": "create_alert",
            "summary": "Create a price, APR, or LP out-of-range alert",
            "tags": ["Alerts"],
            "requestBody": {
                "required": true,
                "content": { "application/json": { "schema": {
                    "type": "object",
                    "required": ["kind"],
                    "properties": {
                        "kind": { "type": "string", "enum": ["price_above", "price_below", "pool_apr_below", "pool_apr_above", "lp_out_of_range"] },
                        "wallet": { "type": "string" },
                        "chain": { "type": "string" },
                        "token": { "type": "string" },
                        "pool": { "type": "string" },
                        "threshold": { "type": "number" },
                        "webhookUrl": { "type": "string" }
                    }
                }}}
            },
            "responses": { "200": { "description": "Created alert" } }
        }
    }));
    paths.insert("/api/v1/alerts/{id}".into(), json!({
        "delete": {
            "operationId": "delete_alert",
            "summary": "Delete an alert by ID",
            "tags": ["Alerts"],
            "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "string" } }],
            "responses": { "200": { "description": "Deletion result" } }
        }
    }));
    paths.insert("/api/v1/tools".into(), json!({
        "get": {
            "operationId": "list_all_tools",
            "summary": "Machine-readable catalog of all 66 MCP + REST tools",
            "tags": ["Tools"],
            "responses": { "200": { "description": "JSON tool catalog" } }
        }
    }));
    paths.insert("/api/v1/tools/{name}".into(), json!({
        "get": {
            "operationId": "call_tool_get",
            "summary": "Call any MCP tool over REST GET",
            "tags": ["Tools"],
            "parameters": [{ "name": "name", "in": "path", "required": true, "schema": { "type": "string" } }],
            "responses": { "200": { "description": "Tool JSON response" } }
        },
        "post": {
            "operationId": "call_tool_post",
            "summary": "Call any MCP tool over REST POST",
            "tags": ["Tools"],
            "parameters": [{ "name": "name", "in": "path", "required": true, "schema": { "type": "string" } }],
            "requestBody": { "content": { "application/json": { "schema": { "type": "object" } } } },
            "responses": { "200": { "description": "Tool JSON response" } }
        }
    }));

    // Always-paid x402 routes (x402scan and other marketplaces list these). The /api/v1 routes above stay free.
    let mut paid: Vec<(&String, &Value)> = defs.iter().filter(|(n, _)| crate::x402::paid_listed(n)).collect();
    paid.sort_by(|a, b| a.0.cmp(b.0));
    for (tool, def) in paid {
        let summary = def["title"].as_str().unwrap_or(tool);
        let schema = def["inputSchema"].clone();
        let schema = if schema.is_object() { schema } else { json!({ "type": "object", "properties": {} }) };
        paths.insert(format!("/api/x402/{tool}"), json!({
            "post": {
                "operationId": format!("x402_{tool}"),
                "summary": format!("{summary} (paid per call, x402)"),
                "description": def["description"].as_str().unwrap_or(""),
                "tags": ["Paid per call (x402)"],
                "x-payment-info": {
                    "price": { "mode": "fixed", "currency": "USD", "amount": format!("{:.6}", crate::x402::price(tool)) },
                    "protocols": [{ "x402": {} }]
                },
                "requestBody": { "required": true, "content": { "application/json": { "schema": schema } } },
                "responses": {
                    "200": { "description": "The tool's JSON answer", "content": { "application/json": { "schema": { "type": "object" } } } },
                    "402": { "description": "Payment Required" }
                }
            }
        }));
    }

    let spec = json!({
        "openapi": "3.0.3",
        "info": {
            "title": "BTB Finance API",
            "version": "1.0.0",
            "description": "Live multi-chain DeFi data, compressed logos, swaps, 59-chain LI.FI bridging, lending, alerts, wallet P&L, and unsigned transaction builders. Every tool is available both over MCP (POST /) and REST (/api/v1/*). Anonymous calls are free up to 20/min; free API keys from /account allow 120/min.",
            "x-guidance": "Paid routes: POST /api/x402/{tool} with the tool's arguments as a JSON body, paying each call with x402 (USDC on Base, Polygon, Arbitrum or Solana; no account, no rate limit). Start with top_pools or search_pools for liquidity pools with A to E risk grades, wallet_overview or wallet_portfolio for a wallet, compare_yield and lending_rates for yields, token_safety for a token. The same tools are free at /api/v1 within rate limits, and transaction builders (build_*) are free there.",
            "contact": { "name": "BTB Finance", "email": "hello@btb.finance", "url": "https://btb.finance" }
        },
        "servers": [{ "url": base, "description": "this host" }],
        "components": {
            "securitySchemes": {
                "ApiKeyHeader": { "type": "apiKey", "in": "header", "name": "x-api-key" }
            }
        },
        "security": [{}, { "ApiKeyHeader": [] }],
        "paths": paths
    });
    let body = spec.to_string();
    if let Ok(mut g) = CACHE.write() {
        if g.len() < 16 {
            g.insert(base, body.clone());
        }
    }
    (
        StatusCode::OK,
        [("content-type", "application/json"), ("cache-control", "public, max-age=300"), ("access-control-allow-origin", "*")],
        body,
    )
        .into_response()
}

/// `GET /developers` and `GET /api/docs`: interactive Swagger UI over `/openapi.json`, matching `api.psxlens.com/docs`.
pub async fn developers_page(h: HeaderMap) -> Response {
    let base = crate::base_url(&h);
    let ntools = crate::tools::definitions().len();
    let html = format!(
        r##"<!doctype html><html lang="en"><head><meta charset="utf-8"/>
<meta name="viewport" content="width=device-width, initial-scale=1"/>
<title>BTB Finance API reference</title>
<link rel="stylesheet" href="https://unpkg.com/swagger-ui-dist@5/swagger-ui.css"/>
<style>
body{{margin:0;font:16px/1.6 ui-sans-serif,system-ui,-apple-system,Segoe UI,Roboto,sans-serif;background:#fff}}
.top{{background:#0b0f16;color:#e6ecf5;padding:22px 24px}}
.top a{{color:#7cc4ff;text-decoration:none}}.top a:hover{{text-decoration:underline}}
.top h1{{margin:0 0 .3em;font-size:1.3rem;letter-spacing:-.01em}}
.top p{{margin:.2em 0;color:#a9bcd4;font-size:.92rem}}
.top code{{background:#182233;padding:.12em .45em;border-radius:5px;font-size:.85em;font-family:ui-monospace,Menlo,monospace}}
.nav{{margin-top:.7em;font-size:.9rem}}
</style></head>
<body>
<div class="top">
<h1>BTB Finance API reference</h1>
<p>Using an AI client? Point it at the MCP endpoint <code>{base}/</code> and get all {ntools} typed tools — or call any of them over REST below.</p>
<p class="nav"><a href="/">Home</a> · <a href="/account">API Keys &amp; Usage</a> · <a href="/try">Playground</a> · <a href="/pricing">Pricing</a> · <a href="/llms.txt">llms.txt</a> · <a href="/openapi.json">Raw spec</a></p>
<p class="nav">Listed on: <a href="https://glama.ai/mcp/connectors/io.github.btb-finance/defi">Glama</a> · <a href="https://registry.modelcontextprotocol.io/v0/servers?search=io.github.btb-finance/defi">Official MCP Registry</a> · <a href="https://github.com/btb-finance/BTBFrontend">GitHub</a></p>
</div>
<div id="swagger-ui"></div>
<script src="https://unpkg.com/swagger-ui-dist@5/swagger-ui-bundle.js"></script>
<script>window.onload=function(){{SwaggerUIBundle({{url:"/openapi.json",dom_id:"#swagger-ui",deepLinking:true,defaultModelsExpandDepth:-1,docExpansion:"list"}})}};</script>
</body></html>"##,
        base = esc(&base),
    );
    (StatusCode::OK, [("content-type", "text/html; charset=utf-8"), ("cache-control", "public, max-age=300")], html).into_response()
}
