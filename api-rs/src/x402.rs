//! Pay per call with x402 (v2): an agent with USDC pays for one REST call on the spot, with no account and no key.
//!
//! - Free calls stay: anonymous REST calls are rate limited per IP. Past the limit the answer is 402 Payment
//!   Required (instead of 429) with the ways to pay; a call that carries a payment skips the limit.
//! - Ways to pay: USDC on Base, Polygon, Arbitrum or Solana, to BTB's wallets. The payer needs no gas: they sign, and
//!   the facilitator (PayAI by default, X402_FACILITATOR to change it) verifies the payment and settles it on chain.
//! - Order: verify the payment, run the tool, settle, answer with PAYMENT-RESPONSE. A failed tool is not charged.
//!
//! Prices per tool are in PRICES (USD); GET /api/v1/pricing lists them.

use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use serde_json::{json, Value};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const EVM_PAY_TO: &str = "0xfed2Ff614E0289D41937139730B49Ee158D02299";
const SOLANA_PAY_TO: &str = "6rwjqXtsz8m8b6ufMEAGfqEAaSdsGEQ9bDjP1fjDJ5fv";
const SOLANA: &str = "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp";

/// (CAIP-2 network, USDC address, EIP-712 domain name) for the EVM chains; USDC is "USD Coin" version "2" on each.
const EVM: &[(&str, &str, &str)] = &[
    ("eip155:8453", "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913", "Base"),
    ("eip155:137", "0x3c499c542cEF5E3811e1192ce70d8cC03d5c3359", "Polygon"),
    ("eip155:42161", "0xaf88d065e77c8cC2239327C5EDb3A432268e5831", "Arbitrum"),
];
const SOLANA_USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";

/// USD per call. Deep answers (whole portfolios, borrow markets, simulations) cost more than simple lookups; tools
/// that build transactions are free because the action itself carries BTB's fee.
const PRICES: &[(&str, f64)] = &[
    ("wallet_overview", 0.05), ("wallet_portfolio", 0.05), ("wallet_positions", 0.03), ("wallet_activity", 0.03), ("wallet_tokens", 0.02),
    ("borrow_options", 0.05), ("lp_range_sim", 0.03), ("lp_plan", 0.03), ("compare_yield", 0.03), ("best_pools_for", 0.03),
    ("explain_tx", 0.03), ("token_safety", 0.03), ("rwa_tokens", 0.02), ("pendle_markets", 0.02), ("merkl_incentives", 0.02),
    ("loan_health", 0.02), ("pool_details", 0.02), ("compare_pools", 0.02),
];
const DEFAULT_PRICE: f64 = 0.01;

pub fn price(tool: &str) -> f64 {
    if tool.starts_with("build_") || tool == "sign_status" {
        return 0.0;
    }
    PRICES.iter().find(|(t, _)| *t == tool).map(|(_, p)| *p).unwrap_or(DEFAULT_PRICE)
}

/// Tools offered at the always-paid route `/api/x402/{tool}` (for x402 marketplaces such as x402scan). Builders and
/// sign_status are free everywhere; alert tools need the signed session. The free `/api/v1` routes are unchanged.
pub fn paid_listed(tool: &str) -> bool {
    price(tool) > 0.0 && !matches!(tool, "create_alert" | "delete_alert" | "list_alerts") && crate::tools::has(tool)
}

fn facilitator() -> String {
    std::env::var("X402_FACILITATOR").ok().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "https://facilitator.payai.network".into()).trim_end_matches('/').to_string()
}

/// The facilitator's Solana fee payer (it pays the network fee for the payer), from its /supported list, kept 10 min.
async fn solana_fee_payer(http: &reqwest::Client) -> Option<String> {
    static C: LazyLock<Mutex<Option<(Instant, String)>>> = LazyLock::new(Default::default);
    if let Some((at, f)) = C.lock().unwrap().as_ref() && at.elapsed() < Duration::from_mins(10) {
        return Some(f.clone());
    }
    let v: Value = http.get(format!("{}/supported", facilitator())).timeout(Duration::from_secs(8)).send().await.ok()?.json().await.ok()?;
    let f = v["kinds"].as_array()?.iter().find(|k| k["x402Version"] == 2 && k["scheme"] == "exact" && k["network"] == SOLANA)?["extra"]["feePayer"].as_str()?.to_string();
    *C.lock().unwrap() = Some((Instant::now(), f.clone()));
    Some(f)
}

/// Every way to pay for one call of `tool` at `url`.
pub async fn requirements(http: &reqwest::Client, tool: &str, url: &str) -> Value {
    let atomic = ((price(tool) * 1_000_000.0).round() as u64).to_string();
    let mut accepts: Vec<Value> = EVM
        .iter()
        .map(|(net, usdc, _)| json!({ "scheme": "exact", "network": net, "amount": atomic, "asset": usdc, "payTo": EVM_PAY_TO, "maxTimeoutSeconds": 120, "extra": { "name": "USD Coin", "version": "2" } }))
        .collect();
    if let Some(fp) = solana_fee_payer(http).await {
        accepts.push(json!({ "scheme": "exact", "network": SOLANA, "amount": atomic, "asset": SOLANA_USDC, "payTo": SOLANA_PAY_TO, "maxTimeoutSeconds": 120, "extra": { "feePayer": fp } }));
    }
    json!({
        "x402Version": 2,
        "resource": {
            "url": url, "description": format!("BTB Data: {tool}, one call"), "mimeType": "application/json", "serviceName": "BTB Finance",
            "tags": ["defi", "crypto", "liquidity", "wallets", "yields"], "iconUrl": "https://mcp.btb.finance/logo-512.png"
        },
        "accepts": accepts,
        "extensions": { "bazaar": bazaar(tool) },
    })
}

/// The x402 `bazaar` discovery extension for one tool (POST with a JSON body), so facilitators that catalog paid
/// resources (CDP, PayAI and others) list it after a settled payment. The body example comes from the tool's schema.
fn bazaar(tool: &str) -> Value {
    static EXAMPLES: LazyLock<std::collections::HashMap<String, Value>> = LazyLock::new(|| {
        crate::tools::definitions().iter().filter_map(|d| Some((d["name"].as_str()?.to_string(), example_body(&d["inputSchema"])))).collect()
    });
    let body = EXAMPLES.get(tool).cloned().unwrap_or_else(|| json!({}));
    json!({
        "info": {
            "input": { "type": "http", "method": "POST", "bodyType": "json", "body": body },
            "output": { "type": "json", "example": { "note": "The tool's JSON answer, the same as the MCP tool returns." } }
        },
        "schema": {
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "type": "object",
            "properties": {
                "input": {
                    "type": "object",
                    "properties": {
                        "type": { "type": "string", "const": "http" },
                        "method": { "type": "string", "enum": ["POST", "PUT", "PATCH"] },
                        "bodyType": { "type": "string", "enum": ["json", "form-data", "text"] },
                        "body": { "type": "object" },
                        "queryParams": { "type": "object", "additionalProperties": { "type": "string" } },
                        "headers": { "type": "object", "additionalProperties": { "type": "string" } }
                    },
                    "required": ["type", "method", "bodyType", "body"],
                    "additionalProperties": false
                },
                "output": {
                    "type": "object",
                    "properties": { "type": { "type": "string" }, "example": { "type": "object" } },
                    "required": ["type"]
                }
            },
            "required": ["input"]
        }
    })
}

/// An example JSON body from a tool's input schema: the required arguments, each from its default, first enum value,
/// or a plain sample for its type (chain arguments get "base").
fn example_body(schema: &Value) -> Value {
    let mut out = serde_json::Map::new();
    let props = schema["properties"].as_object();
    for name in schema["required"].as_array().into_iter().flatten().filter_map(|n| n.as_str()) {
        let p = props.and_then(|m| m.get(name)).cloned().unwrap_or(Value::Null);
        let v = if let Some(d) = p.get("default") {
            d.clone()
        } else if let Some(e) = p["enum"].as_array().and_then(|e| e.first()) {
            e.clone()
        } else if name == "chain" {
            json!("base")
        } else {
            match p["type"].as_str() {
                Some("number") | Some("integer") => json!(1),
                Some("boolean") => json!(true),
                Some("array") => json!([]),
                Some("object") => json!({}),
                _ => json!("example"),
            }
        };
        out.insert(name.to_string(), v);
    }
    Value::Object(out)
}

fn b64(v: &Value) -> String {
    base64::engine::general_purpose::STANDARD.encode(v.to_string())
}

/// 402 with the ways to pay, in the PAYMENT-REQUIRED header (v2) and in the body (v1 clients read the body).
pub async fn payment_required(http: &reqwest::Client, tool: &str, url: &str, why: &str) -> Response {
    let mut req = requirements(http, tool, url).await;
    req["error"] = json!(why);
    let mut r = (StatusCode::PAYMENT_REQUIRED, [("content-type", "application/json")], req.to_string()).into_response();
    if let Ok(h) = HeaderValue::from_str(&b64(&req)) {
        r.headers_mut().insert("payment-required", h);
    }
    r
}

/// The payment a request carries (PAYMENT-SIGNATURE, or X-PAYMENT from older clients), decoded.
pub fn payment_of(h: &HeaderMap) -> Option<Value> {
    let raw = h.get("payment-signature").or_else(|| h.get("x-payment"))?.to_str().ok()?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(raw.trim()).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub struct Verified {
    payload: Value,
    requirement: Value,
}

/// Checks the payment is for this call (network, asset, amount, payee among ours) and asks the facilitator to verify it.
pub async fn verify(http: &reqwest::Client, tool: &str, url: &str, payload: &Value) -> Result<Verified, String> {
    let reqs = requirements(http, tool, url).await;
    let accepted = &payload["accepted"];
    let want = reqs["accepts"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|r| r["network"] == accepted["network"] && r["asset"].as_str().map(str::to_lowercase) == accepted["asset"].as_str().map(str::to_lowercase))
        .cloned()
        .ok_or("This network or token is not accepted: pay with USDC on Base, Polygon, Arbitrum or Solana.")?;
    if accepted["payTo"].as_str().map(str::to_lowercase) != want["payTo"].as_str().map(str::to_lowercase) {
        return Err("The payment is addressed to someone else.".into());
    }
    let paid: u128 = accepted["amount"].as_str().and_then(|a| a.parse().ok()).unwrap_or(0);
    let due: u128 = want["amount"].as_str().and_then(|a| a.parse().ok()).unwrap_or(u128::MAX);
    if paid < due {
        return Err(format!("This call costs {} USDC.", price(tool)));
    }
    let body = json!({ "x402Version": 2, "paymentPayload": payload, "paymentRequirements": want });
    let r: Value = http.post(format!("{}/verify", facilitator())).json(&body).timeout(Duration::from_secs(15)).send().await.map_err(|e| format!("payment check failed: {e}"))?.json().await.map_err(|e| format!("payment check failed: {e}"))?;
    if r["isValid"] != true {
        return Err(format!("Payment not valid: {}", r["invalidReason"].as_str().unwrap_or("rejected by the facilitator")));
    }
    Ok(Verified { payload: payload.clone(), requirement: want })
}

/// Settles a verified payment on chain; the settlement goes back in PAYMENT-RESPONSE.
pub async fn settle(http: &reqwest::Client, v: &Verified) -> Result<Value, String> {
    let body = json!({ "x402Version": 2, "paymentPayload": v.payload, "paymentRequirements": v.requirement });
    let r: Value = http.post(format!("{}/settle", facilitator())).json(&body).timeout(Duration::from_secs(30)).send().await.map_err(|e| format!("settlement failed: {e}"))?.json().await.map_err(|e| format!("settlement failed: {e}"))?;
    if r["success"] != true {
        return Err(format!("Settlement failed: {}", r["errorReason"].as_str().unwrap_or("unknown")));
    }
    Ok(r)
}

pub fn attach_settlement(r: &mut Response, settlement: &Value) {
    if let Ok(h) = HeaderValue::from_str(&b64(settlement)) {
        r.headers_mut().insert("payment-response", h);
    }
}

/// GET /api/v1/pricing: prices per tool and the ways to pay.
pub async fn pricing_json(http: &reqwest::Client) -> Value {
    let tools: Vec<Value> = crate::tools::definitions().iter().filter_map(|t| t["name"].as_str()).map(|n| json!({ "tool": n, "usd": price(n) })).collect();
    let solana = solana_fee_payer(http).await.is_some();
    json!({
        "protocol": "x402 v2 (HTTP 402 Payment Required)",
        "free": "Anonymous REST calls are free up to the per minute limit; past it, or whenever a payment is sent, calls are paid per call.",
        "howToPay": "Call any REST route. On 402, read PAYMENT-REQUIRED (base64 JSON), sign one of the accepted payments with an x402 client, and repeat the request with PAYMENT-SIGNATURE. No gas needed: you only sign.",
        "accepts": EVM.iter().map(|(n, a, name)| json!({ "network": n, "chain": name, "asset": "USDC", "address": a, "payTo": EVM_PAY_TO })).chain(solana.then(|| json!({ "network": SOLANA, "chain": "Solana", "asset": "USDC", "address": SOLANA_USDC, "payTo": SOLANA_PAY_TO }))).collect::<Vec<_>>(),
        "facilitator": facilitator(),
        "defaultUsd": DEFAULT_PRICE,
        "tools": tools,
        "noUsdc": "No USDC on these chains? build_swap and build_bridge turn ETH, SOL or other tokens into USDC first.",
    })
}

/// `GET /.well-known/x402.json` (and `/x402.json`): machine-readable x402 v2 discovery manifest for agent marketplaces
/// (Virtuals ACP, BlockRun, Kite AI, OpenServ, Questflow, Daydreams, x402 Bazaar).
pub fn discovery_manifest(base: &str, routes: &[(&str, &str)], tool_descs: &std::collections::HashMap<String, String>) -> Value {
    let mut accepts: Vec<Value> = EVM
        .iter()
        .map(|(net, asset, chain)| json!({ "scheme": "exact", "network": net, "chain": chain, "asset": asset, "symbol": "USDC", "decimals": 6, "payTo": EVM_PAY_TO }))
        .collect();
    accepts.push(json!({ "scheme": "exact", "network": SOLANA, "chain": "Solana", "asset": SOLANA_USDC, "symbol": "USDC", "decimals": 6, "payTo": SOLANA_PAY_TO }));

    let resources: Vec<Value> = routes
        .iter()
        .map(|(path, tool)| {
            let usd = price(tool);
            let micro = (usd * 1_000_000.0).round() as u64;
            let desc = tool_descs.get(*tool).map(String::as_str).unwrap_or("BTB Finance DeFi API tool");
            json!({
                "resource": format!("{base}{path}"),
                "path": path,
                "methods": ["GET", "POST"],
                "tool": tool,
                "description": desc,
                "mimeType": "application/json",
                "discoverable": true,
                "priceUsd": usd,
                "maxAmountRequired": micro.to_string(),
                "freeTierIncluded": true,
            })
        })
        .collect();

    // Paid-per-call routes: these answer 402 on the first request (no free tier).
    let mut paid: Vec<&String> = tool_descs.keys().filter(|t| paid_listed(t)).collect();
    paid.sort();
    let mut resources = resources;
    resources.extend(paid.into_iter().map(|tool| {
        let usd = price(tool);
        json!({
            "resource": format!("{base}/api/x402/{tool}"),
            "path": format!("/api/x402/{tool}"),
            "methods": ["POST"],
            "tool": tool,
            "description": tool_descs.get(tool).map(String::as_str).unwrap_or("BTB Finance DeFi API tool"),
            "mimeType": "application/json",
            "discoverable": true,
            "priceUsd": usd,
            "maxAmountRequired": ((usd * 1_000_000.0).round() as u64).to_string(),
            "freeTierIncluded": false,
        })
    }));

    json!({
        "x402Version": 2,
        "name": "BTB Finance",
        "description": "Multi-chain DeFi intelligence, wash-filtered liquidity pools, wallet portfolios, LP range simulation, yields, RWAs, swaps, and 59-chain LI.FI bridge builders across 50+ EVM chains and Solana.",
        "provider": { "name": "BTB Finance", "url": "https://btb.finance", "contact": "hello@btb.finance" },
        "facilitator": facilitator(),
        "headers": {
            "paymentRequired": "PAYMENT-REQUIRED",
            "paymentSignature": ["PAYMENT-SIGNATURE", "X-PAYMENT"],
            "paymentResponse": "PAYMENT-RESPONSE"
        },
        "freeTier": {
            "anonymousPerMinute": 20,
            "apiKeyPerMinute": 120,
            "getFreeKey": format!("{base}/account")
        },
        "protocols": {
            "mcp": format!("{base}/"),
            "mcpCard": format!("{base}/.well-known/mcp.json"),
            "agentCard": format!("{base}/.well-known/agent-card.json"),
            "openapi": format!("{base}/openapi.json"),
            "pricing": format!("{base}/api/v1/pricing")
        },
        "accepts": accepts,
        "resourceCount": resources.len(),
        "resources": resources,
    })
}
