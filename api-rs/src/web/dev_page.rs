//! `/developers/reference`, `/developers/examples` and `/openapi.json`: the Swagger UI reference,
//! auto-generated from all BTB Finance MCP/REST tools so it never drifts out of date.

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
    } else if path.starts_with("/api/v1/alerts") || path.starts_with("/api/v1/webhooks") {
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

/// `GET /openapi.json`: OpenAPI 3.0.3 spec generated live from all BTB Finance REST + MCP tools.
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
    let defs: HashMap<String, Value> = tools::legacy_definitions()
        .into_iter()
        .filter_map(|d| Some((d["name"].as_str()?.to_string(), d)))
        .collect();
    let mut paths = Map::new();

    // Primary unified grouped REST endpoints: /api/v1/{group}/{action}
    for spec in crate::registry_tools::ACTIONS {
        let gpath = format!("/api/v1/{}/{}", spec.group, spec.action);
        let schema = crate::registry_tools::legacy_schema(spec.legacy);
        let params = params_from_schema(&gpath, &schema, &[]);
        let ok_resp = json!({ "200": { "description": "JSON response" } });
        paths.insert(
            gpath,
            json!({
                "get": {
                    "operationId": format!("get_{}_{}", spec.group, spec.action),
                    "summary": spec.summary,
                    "tags": [spec.group],
                    "parameters": params,
                    "responses": ok_resp
                },
                "post": {
                    "operationId": format!("post_{}_{}", spec.group, spec.action),
                    "summary": format!("{} (JSON body)", spec.summary),
                    "tags": [spec.group],
                    "requestBody": { "content": { "application/json": { "schema": schema } } },
                    "responses": ok_resp
                }
            }),
        );
        // Older tool name remains callable at /api/v1/tools/{name}.
        let lpath = format!("/api/v1/tools/{}", spec.legacy);
        paths.insert(
            lpath,
            json!({
                "get": {
                    "operationId": format!("compat_get_{}", spec.legacy),
                    "summary": format!("{} (same as /api/v1/{}/{})", spec.summary, spec.group, spec.action),
                    "tags": ["Compatible Names"],
                    "responses": ok_resp
                }
            }),
        );
    }

    for (path, tool, renames) in crate::rest_route_list() {
        if paths.contains_key(path) {
            continue;
        }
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
    let hook = |t: &str| crate::registry_tools::legacy_schema(t);
    paths.insert("/api/v1/webhooks".into(), json!({
        "get": {
            "operationId": "list_webhooks",
            "summary": "Your data webhooks and every call that can be watched (needs your key)",
            "tags": ["Alerts"],
            "responses": { "200": { "description": "JSON response" } }
        },
        "post": {
            "operationId": "create_webhook",
            "summary": "Get a data call's new answer sent to your server each time it changes (needs your key)",
            "tags": ["Alerts"],
            "requestBody": { "required": true, "content": { "application/json": { "schema": hook("create_webhook") } } },
            "responses": { "200": { "description": "The webhook and its secret" } }
        }
    }));
    paths.insert("/api/v1/webhooks/{id}".into(), json!({
        "delete": {
            "operationId": "delete_webhook",
            "summary": "Delete one of your data webhooks (needs your key)",
            "tags": ["Alerts"],
            "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "string" } }],
            "responses": { "200": { "description": "Deletion result" } }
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
                        "kind": { "type": "string", "enum": ["price_above", "price_below", "pool_apr_below", "pool_apr_above", "lp_out_of_range", "lp_back_in_range", "lp_range_change", "apr_spike"] },
                        "tokenId": { "type": "string" },
                        "positionManager": { "type": "string" },
                        "warnWithinPct": { "type": "number" },
                        "wallet": { "type": "string" },
                        "chain": { "type": "string" },
                        "token": { "type": "string" },
                        "pool": { "type": "string" },
                        "threshold": { "type": "number" },
                        "minTvlUsd": { "type": "number" },
                        "maxRisk": { "type": "string", "enum": ["A", "B", "C", "D", "E"] },
                        "maxMessagesPerDay": { "type": "number" },
                        "repeat": { "type": "string", "enum": ["hourly", "on_change"] },
                        "telegramKey": { "type": "string" },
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
    paths.insert("/api/v1/alerts/telegram".into(), json!({
        "post": {
            "operationId": "connect_telegram",
            "summary": "A one time link that sends alerts to a Telegram chat, or whether Start was pressed",
            "tags": ["Alerts"],
            "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "properties": { "telegramKey": { "type": "string" }, "id": { "type": "string" }, "manageKey": { "type": "string" } } } } } },
            "responses": { "200": { "description": "Link and state" } }
        },
        "delete": {
            "operationId": "disconnect_telegram",
            "summary": "Stop alerts in Telegram and delete the chat",
            "tags": ["Alerts"],
            "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "required": ["telegramKey"], "properties": { "telegramKey": { "type": "string" } } } } } },
            "responses": { "200": { "description": "Result" } }
        }
    }));
    paths.insert("/api/v1/tools".into(), json!({
        "get": {
            "operationId": "list_all_tools",
            "summary": "Machine-readable catalog of all MCP + REST tools",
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

    paths.insert("/api/v1/rewards/status".into(), json!({
        "get": {
            "operationId": "get_rewards_status",
            "summary": "BTB Mining status: level (1-8), multiplier, shields, 5 daily quests, chest & Market Call",
            "tags": ["BTB Mining"],
            "parameters": [{ "name": "wallet", "in": "query", "schema": { "type": "string" } }],
            "responses": { "200": { "description": "JSON mining state" } }
        }
    }));
    paths.insert("/api/v1/rewards/checkin".into(), json!({
        "post": {
            "operationId": "post_rewards_checkin",
            "summary": "Tap to Mine daily check-in (cookie or EIP-191 session)",
            "tags": ["BTB Mining"],
            "responses": { "200": { "description": "Check-in result" } }
        }
    }));
    paths.insert("/api/v1/rewards/chest".into(), json!({
        "post": {
            "operationId": "post_rewards_chest",
            "summary": "Open Daily Chest after completing 3 of 5 quests (+30 XP * multiplier & Shield charge)",
            "tags": ["BTB Mining"],
            "responses": { "200": { "description": "Chest reward" } }
        }
    }));
    paths.insert("/api/v1/rewards/predict".into(), json!({
        "post": {
            "operationId": "post_rewards_predict",
            "summary": "Submit Daily Market Call prediction (up/down on BTC, ETH, or BTB)",
            "tags": ["BTB Mining"],
            "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "required": ["direction"], "properties": { "asset": { "type": "string", "default": "BTC" }, "direction": { "type": "string", "enum": ["up", "down"] } } } } } },
            "responses": { "200": { "description": "Recorded prediction" } }
        }
    }));
    paths.insert("/api/v1/rewards/upgrade".into(), json!({
        "post": {
            "operationId": "post_rewards_upgrade",
            "summary": "Level Up BTB Mining rank when next-level requirements are met",
            "tags": ["BTB Mining"],
            "responses": { "200": { "description": "New level and multiplier" } }
        }
    }));
    paths.insert("/api/v1/rewards/partner-domain".into(), json!({
        "post": {
            "operationId": "post_rewards_partner_domain",
            "summary": "Link your website to your signed-in wallet to earn 10% to 20% BTB Mining partner XP. Needs a DNS TXT record _btb.yourapp.com with your wallet address",
            "tags": ["BTB Mining"],
            "requestBody": { "required": true, "content": { "application/json": { "schema": { "type": "object", "required": ["domain"], "properties": { "domain": { "type": "string" } } } } } },
            "responses": { "200": { "description": "Linked website and wallet" } }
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

    // The plain paid price path: GET /api/x402/price/BTC.
    paths.insert("/api/x402/price/{symbol}".into(), json!({
        "get": {
            "operationId": "x402_price_get",
            "summary": "Price of anything (paid per call, x402)",
            "description": "One price for any symbol: crypto read live from on-chain pools (BTC, ETH, SOL, any token), tokenized US stocks and ETFs with every tokenized version (AAPL, TSLA, SPY), and Pakistan Stock Exchange shares (psx:OGDC, in PKR). Free list of symbols at GET /api/v1/price/list. A paid answer can be read again free for 5 minutes by sending back its X-BTB-Receipt header.",
            "tags": ["Paid per call (x402)"],
            "x-payment-info": {
                "price": { "mode": "fixed", "currency": "USD", "amount": format!("{:.6}", crate::x402::price("price")) },
                "protocols": [{ "x402": {} }]
            },
            "parameters": [
                { "name": "symbol", "in": "path", "required": true, "schema": { "type": "string", "example": "BTC" }, "description": "BTC, ETH, SOL, AAPL, TSLA, AAPLX or psx:OGDC" },
                { "name": "market", "in": "query", "schema": { "type": "string", "enum": ["crypto", "stock", "psx"] } },
                { "name": "chain", "in": "query", "schema": { "type": "string" } }
            ],
            "responses": {
                "200": { "description": "The price", "content": { "application/json": { "schema": { "type": "object" } } } },
                "402": { "description": "Payment Required" }
            }
        }
    }));

    let spec = json!({
        "openapi": "3.0.3",
        "info": {
            "title": "BTB Finance API",
            "version": "1.1.0",
            "description": "Live DeFi data and unsigned transaction builders across 50+ EVM chains and Solana: liquidity pools with A to E risk grades, LP range simulation, wallet tokens, LP positions, loans and P&L, lending, staking and Pendle fixed rates, tokenized stocks and other real world assets, token safety checks, swaps, LI.FI bridging and alerts. Every tool is available both over MCP (POST /) and REST (/api/v1/*). Anonymous calls are free up to 20/min; free API keys from /account allow 120/min. Agents without a key can pay per call with x402 in USDC at /api/x402/{tool}.",
            "x-guidance": "Paid routes: POST /api/x402/{tool} with the tool's arguments as a JSON body, paying each call with x402 (USDC on Base, Polygon, Arbitrum or Solana; no account, no rate limit). Start with top_pools or search_pools for liquidity pools with A to E risk grades, wallet_overview or wallet_portfolio for a wallet, compare_yield and lending_rates for yields, token_safety for a token. The same tools are free at /api/v1 within rate limits, and transaction builders (build_*) are free there.",
            "contact": { "name": "BTB Finance", "email": "hello@btb.finance", "url": "https://btb.finance" },
            "x-logo": { "url": "https://btb.finance/logo-512.png", "altText": "BTB Finance" }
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

/// `GET /developers/reference`: Swagger UI over `/openapi.json`, on a page of its own because it brings its own looks.
pub async fn reference_page() -> Response {
    let html = r##"<!doctype html><html lang="en"><head><meta charset="utf-8"/>
<meta name="viewport" content="width=device-width, initial-scale=1"/>
<title>BTB Finance API reference</title>
<meta name="description" content="Interactive OpenAPI reference for the BTB Finance multi-chain DeFi API and MCP server."/>
<link rel="canonical" href="https://btb.finance/developers/reference"/>
<link rel="stylesheet" href="https://unpkg.com/swagger-ui-dist@5/swagger-ui.css"/>
<style>
body{margin:0;font:16px/1.6 ui-sans-serif,system-ui,-apple-system,Segoe UI,Roboto,sans-serif;background:#fff}
.top{background:#0b0f16;color:#e6ecf5;padding:22px 24px}
.top a{color:#7cc4ff;text-decoration:none}.top a:hover{text-decoration:underline}
.top h1{margin:0 0 .3em;font-size:1.3rem;letter-spacing:-.01em}
.top p{margin:.2em 0;color:#a9bcd4;font-size:.92rem}
.top code{overflow-wrap:anywhere;background:#182233;padding:.12em .45em;border-radius:5px;font-size:.85em;font-family:ui-monospace,Menlo,monospace}
.nav{margin-top:.7em;font-size:.9rem}
</style></head>
<body>
<div class="top"><h1>BTB Finance API reference</h1><p class="nav"><a href="/developers">Back to API</a> &middot; <a href="/developers/examples#btb-mining">BTB Mining Partner API &amp; Embed</a></p></div>
<div id="swagger-ui"></div>
<script src="https://unpkg.com/swagger-ui-dist@5/swagger-ui-bundle.js" defer></script>
<script>window.onload=function(){SwaggerUIBundle({url:"/openapi.json",dom_id:"#swagger-ui",deepLinking:true,defaultModelsExpandDepth:-1,docExpansion:"list"})};</script>
</body></html>"##;
    (
        StatusCode::OK,
        [
            ("content-type", "text/html; charset=utf-8"),
            ("cache-control", "public, max-age=300"),
            ("strict-transport-security", "max-age=31536000; includeSubDomains"),
            ("x-content-type-options", "nosniff"),
            ("referrer-policy", "strict-origin-when-cross-origin"),
            ("cross-origin-opener-policy", "same-origin-allow-popups"),
            ("content-security-policy", crate::web::FRAMES),
        ],
        html,
    )
        .into_response()
}

/// `GET /developers/examples`: copy-paste snippets for the common jobs, each one checked against the live API.
pub async fn examples_page(h: HeaderMap) -> Response {
    let mut pg = Page::new("API examples", "developers", None);
    pg.desc = Some("Copy-paste examples for the BTB Finance API: live pool APRs and risk grades, lending rates, LP range simulation, out-of-range webhooks and wallet LP positions.");
    pg.canonical = Some("/developers/examples");
    let base = esc(&crate::base_url(&h));
    ok(pg.render(&format!(r#"<h1 class="sr">API examples</h1>{}"#, EXAMPLES.replace("{BASE}", &base))), "public, max-age=300")
}

const EXAMPLES: &str = r##"<h2 class="qh">Price of anything</h2>
<p class="qp">Crypto read live from on-chain pools, tokenized US stocks with every tokenized version, and Pakistan Stock Exchange shares. One GET, no body. The list of symbols is free.</p>
<div class="copybox"><pre class="code" id="ex1">curl -s {BASE}/api/v1/price/BTC
curl -s {BASE}/api/v1/price/AAPL
curl -s {BASE}/api/v1/price/psx:OGDC
curl -s "{BASE}/api/v1/price/list?market=stock&amp;q=nvidia"

# Pay per call with x402, $0.002, no key and no limit:
curl -s {BASE}/api/x402/price/SOL</pre><button data-copy="ex1">Copy</button></div>

<h2 class="qh">Live pool APRs and risk grades for a dashboard</h2>
<p class="qp">The biggest Solana pools graded B or better. Works the same for <code>ethereum</code>, <code>base</code>, <code>bsc</code> and the other chains.</p>
<div class="copybox"><pre class="code" id="ex2">const r = await fetch("{BASE}/api/v1/tools/top_pools", {
  method: "POST",
  headers: { "content-type": "application/json" },
  body: JSON.stringify({ chain: "solana", sortBy: "tvl", maxRisk: "B", limit: 10 }),
});
const { pools } = await r.json();
for (const p of pools) {
  console.log(p.pair, p.dex, p.aprPct + "% APR", "risk " + p.risk, "TVL $" + p.tvlUsd);
}</pre><button data-copy="ex2">Copy</button></div>

<h2 class="qh">Best lending rates for a token</h2>
<p class="qp">Supply APY across lending markets on every chain, with the 30 day average.</p>
<div class="copybox"><pre class="code" id="ex3">import requests

r = requests.post("{BASE}/api/v1/tools/lending_rates", json={"token": "EURC", "limit": 5})
for m in r.json()["markets"]:
    print(m["protocol"], m["chain"], m["supplyApyPct"], "% now,", m["avg30dApyPct"], "% 30d avg")</pre><button data-copy="ex3">Copy</button></div>

<h2 class="qh">Find a pool and simulate LP ranges</h2>
<p class="qp">Search by pair, then compare range widths: fee APR, time in range and result against holding.</p>
<div class="copybox"><pre class="code" id="ex4">curl -s {BASE}/api/v1/tools/search_pools \
  -H 'content-type: application/json' -d '{"query": "WETH-USDC", "limit": 3}'

curl -s {BASE}/api/v1/tools/lp_range_sim \
  -H 'content-type: application/json' \
  -d '{"pool": "base:0xd0b53d9277642d899df5c87a3966a349a798f224", "rangePct": 10}'</pre><button data-copy="ex4">Copy</button></div>

<h2 class="qh">Webhook when an LP position goes out of range</h2>
<p class="qp">Checked every 5 minutes, one message per change. Use <code>lp_range_change</code> to also hear when it comes back, and <code>warnWithinPct</code> for an early warning. Discord, Slack and Telegram bot addresses work as they are. A message that fails is tried again for about a day with the same <code>deliveryId</code>. Keep the <code>manageKey</code> from the answer: it is needed to delete the alert.</p>
<div class="copybox"><pre class="code" id="ex5">curl -s {BASE}/api/v1/alerts \
  -H 'content-type: application/json' \
  -d '{"kind": "lp_out_of_range", "wallet": "0xYourWallet", "webhookUrl": "https://discord.com/api/webhooks/..."}'</pre><button data-copy="ex5">Copy</button></div>

<h2 class="qh" id="webhooks">New prices and rates sent to your server</h2>
<p class="qp">Name a data call and your address. Your server gets the full new answer each time the data changes: prices, lending rates, yields, pools, funding, tokenized assets, gas. It needs your free key, and the first message comes at once as a test. <code>everySeconds</code> is the shortest time between two messages (10 for <code>token/onchain_price</code> and <code>pool/price</code>, 60 for the rest), <code>minChangePct</code> leaves out small moves. What it costs is on <a href="/pricing#webhooks">Pricing</a>.</p>
<div class="copybox"><pre class="code" id="ex5b">curl -s {BASE}/api/v1/webhooks \
  -H 'content-type: application/json' -H 'x-api-key: btb_...' \
  -d '{"tool": "token/onchain_price", "args": {"chain": "base", "token": "WETH"}, "url": "https://your-server.com/btb", "everySeconds": 60, "minChangePct": 0.2}'</pre><button data-copy="ex5b">Copy</button></div>
<p class="qp">Check that a message is ours: <code>x-btb-signature</code> is the hex HMAC SHA-256 of the timestamp in <code>x-btb-timestamp</code>, a dot and the body, with the secret from the answer.</p>
<div class="copybox"><pre class="code" id="ex5c">import { createHmac, timingSafeEqual } from "node:crypto";

function fromBtb(headers, rawBody, secret) {
  const at = headers["x-btb-timestamp"];
  const want = createHmac("sha256", secret).update(at + "." + rawBody).digest("hex");
  const got = String(headers["x-btb-signature"]);
  const recent = Math.abs(Date.now() / 1000 - Number(at)) < 300;
  return recent && got.length === want.length && timingSafeEqual(Buffer.from(got), Buffer.from(want));
}</pre><button data-copy="ex5c">Copy</button></div>

<h2 class="qh">LP positions and P&amp;L of a wallet</h2>
<p class="qp">Concentrated liquidity positions across chains, with value, fees and range status.</p>
<div class="copybox"><pre class="code" id="ex6">const r = await fetch("{BASE}/api/v1/tools/wallet_positions", {
  method: "POST",
  headers: { "content-type": "application/json" },
  body: JSON.stringify({ address: "0xYourWallet" }),
});
console.log(await r.json());</pre><button data-copy="ex6">Copy</button></div>

<h2 class="qh">Use it from an AI client (MCP)</h2>
<p class="qp">Claude, Cursor, Cline and other MCP clients connect to the same tools directly.</p>
<div class="copybox"><pre class="code" id="ex7">{
  "mcpServers": {
    "btb-finance": { "type": "http", "url": "{BASE}/" }
  }
}</pre><button data-copy="ex7">Copy</button></div>

<h2 class="qh" id="btb-mining">BTB Mining Partner API &amp; Embed</h2>
<p class="qp">Every <code>/api/v1/*</code> call works as before. Pass optional <code>X-BTB-Partner</code> (your EVM wallet or 8-char code) and <code>X-BTB-User</code> (end-user wallet) headers on any request so both your users and your team earn BTB Mining XP—or register your domain once for zero-code attribution via <code>Origin</code>/<code>Referer</code>.</p>
<div class="copybox"><pre class="code" id="ex8"># Optional headers on any /api/v1/* endpoint (100% backward compatible):
curl -s {BASE}/api/v1/price/BTC \
  -H 'X-BTB-Partner: 0xYourPartnerWallet' \
  -H 'X-BTB-User: 0xUserWallet'

# Or link your website once, without code changes:
# 1. Add a DNS TXT record: _btb.yourapp.com = 0xYourPartnerWallet
# 2. Signed in on btb.finance with that wallet, send:
curl -s -X POST {BASE}/api/v1/rewards/partner-domain \
  -H 'content-type: application/json' -H 'cookie: YOUR_SESSION_COOKIE' \
  -d '{"domain": "yourapp.com"}'</pre><button data-copy="ex8">Copy</button></div>
<p class="qp">Five CORS-enabled JSON endpoints run the whole game: check in, quests, chest, Market Call and level up. AI apps use one tool for all of it: <code>manage</code> with the action <code>mining</code> at <code>btb.finance/api/mcp</code>.</p>
<div class="copybox"><pre class="code" id="ex9"># 1. Read level, multiplier, shields, quests, chest &amp; prediction state
curl -s "{BASE}/api/v1/rewards/status?wallet=0xUserWallet"

# 2. Check in for today
curl -s -X POST {BASE}/api/v1/rewards/checkin -H 'content-type: application/json' -d '{}'

# 3. Open the chest (after 3 of 5 quests)
curl -s -X POST {BASE}/api/v1/rewards/chest -H 'content-type: application/json' -d '{}'

# 4. Market Call: up or down in 24 hours
curl -s -X POST {BASE}/api/v1/rewards/predict -H 'content-type: application/json' \
  -d '{"asset": "BTC", "direction": "up"}'

# 5. Level Up when next-level requirements are met
curl -s -X POST {BASE}/api/v1/rewards/upgrade -H 'content-type: application/json' -d '{}'</pre><button data-copy="ex9">Copy</button></div>
<p class="qp">Drop a compact BTB Mining card into any website with one script tag:</p>
<div class="copybox"><pre class="code" id="ex10">&lt;div id="btb-mine" data-partner="0xYourPartnerWallet"&gt;&lt;/div&gt;
&lt;script src="https://btb.finance/embed/mine.js" defer&gt;&lt;/script&gt;</pre><button data-copy="ex10">Copy</button></div>"##;
