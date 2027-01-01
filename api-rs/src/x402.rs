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
    ("wallet_overview", 0.05), ("wallet_portfolio", 0.05), ("wallet_positions", 0.03), ("position_details", 0.01), ("wallet_activity", 0.03), ("wallet_tokens", 0.02),
    ("borrow_options", 0.05), ("lp_range_sim", 0.03), ("lp_plan", 0.03), ("compare_yield", 0.03), ("best_pools_for", 0.03),
    ("explain_tx", 0.03), ("token_safety", 0.03), ("rwa_tokens", 0.02), ("pendle_markets", 0.02), ("merkl_incentives", 0.02),
    ("loan_health", 0.02), ("pool_details", 0.02), ("compare_pools", 0.02),
    // One price: the cheapest call, for agents that check prices in a loop.
    ("price", 0.002),
];
const DEFAULT_PRICE: f64 = 0.01;

pub fn price(tool: &str) -> f64 {
    if tool.starts_with("build_") || matches!(tool, "sign_status" | "price_list") || crate::follow::TOOLS.contains(&tool) || crate::webhooks::TOOLS.contains(&tool) {
        return 0.0;
    }
    PRICES.iter().find(|(t, _)| *t == tool).map(|(_, p)| *p).unwrap_or(DEFAULT_PRICE)
}

/// Tools offered at the always-paid route `/api/x402/{tool}` (for x402 marketplaces such as x402scan). Builders and
/// sign_status are free everywhere; alert tools need the signed session. The free `/api/v1` routes are unchanged.
pub fn paid_listed(tool: &str) -> bool {
    price(tool) > 0.0 && !matches!(tool, "create_alert" | "delete_alert" | "list_alerts" | "connect_telegram" | "disconnect_telegram") && crate::tools::has(tool)
}

/// Coinbase's facilitator (CDP), for payments on Base when CDP_API_KEY_ID and CDP_API_KEY_SECRET are set: what it
/// settles is listed in the x402 Bazaar, which Coinbase's agent wallets (awal, Agent Wallet, Agentic.Market) search.
const CDP_HOST: &str = "api.cdp.coinbase.com";
const CDP_PATH: &str = "/platform/v2/x402";

/// The CDP key: its id and its Ed25519 secret (base64 of 64 bytes, the seed first).
fn cdp_key() -> Option<(String, ed25519_dalek::SigningKey)> {
    let id = crate::keys::get("CDP_API_KEY_ID")?;
    let raw = base64::engine::general_purpose::STANDARD.decode(crate::keys::get("CDP_API_KEY_SECRET")?.trim()).ok()?;
    let seed: [u8; 32] = raw.get(..32)?.try_into().ok()?;
    Some((id, ed25519_dalek::SigningKey::from_bytes(&seed)))
}

/// A two-minute CDP bearer token for one request (EdDSA JWT naming the method, host and path).
fn cdp_jwt(id: &str, key: &ed25519_dalek::SigningKey, method: &str, path: &str) -> String {
    use ed25519_dalek::Signer;
    let b64 = |v: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v);
    let mut nonce = [0u8; 16];
    let _ = getrandom::fill(&mut nonce);
    let now = chrono::Utc::now().timestamp();
    let header = json!({ "alg": "EdDSA", "kid": id, "typ": "JWT", "nonce": nonce.iter().map(|x| format!("{x:02x}")).collect::<String>() });
    let claims = json!({ "sub": id, "iss": "cdp", "aud": ["cdp_service"], "nbf": now, "exp": now + 120, "uris": [format!("{method} {CDP_HOST}{path}")] });
    let msg = format!("{}.{}", b64(header.to_string().as_bytes()), b64(claims.to_string().as_bytes()));
    let sig = key.sign(msg.as_bytes()).to_bytes();
    format!("{msg}.{}", b64(&sig))
}

/// POST to the facilitator for this payment's network: CDP for Base when its key is set, else the default one.
async fn facilitate(http: &reqwest::Client, network: &Value, op: &str, body: &Value, secs: u64) -> Result<Value, String> {
    let req = match cdp_key().filter(|_| network == "eip155:8453") {
        Some((id, key)) => {
            let path = format!("{CDP_PATH}/{op}");
            http.post(format!("https://{CDP_HOST}{path}")).bearer_auth(cdp_jwt(&id, &key, "POST", &path))
        }
        None => http.post(format!("{}/{op}", facilitator())),
    };
    req.json(body).timeout(Duration::from_secs(secs)).send().await.map_err(|e| e.without_url().to_string())?.json().await.map_err(|e| e.without_url().to_string())
}

/// Whether Base payments settle through Coinbase's facilitator (listed in the Bazaar).
pub fn cdp_on() -> bool {
    cdp_key().is_some()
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
            "tags": ["defi", "crypto", "liquidity", "wallets", "yields"], "iconUrl": "https://btb.finance/logo-512.png"
        },
        "accepts": accepts,
        "extensions": { "bazaar": bazaar(tool) },
    })
}

/// The x402 `bazaar` discovery extension for one tool (POST with a JSON body), so facilitators that catalog paid
/// resources (CDP, PayAI and others) list it after a settled payment. The body example comes from the tool's schema.
fn bazaar(tool: &str) -> Value {
    static EXAMPLES: LazyLock<std::collections::HashMap<String, Value>> = LazyLock::new(|| {
        crate::tools::legacy_definitions().iter().chain(crate::tools::definitions().iter()).filter_map(|d| Some((d["name"].as_str()?.to_string(), example_body(&d["inputSchema"])))).collect()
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
    let r = facilitate(http, &want["network"], "verify", &body, 15).await.map_err(|e| format!("payment check failed: {e}"))?;
    if r["isValid"] != true {
        return Err(format!("Payment not valid: {}", r["invalidReason"].as_str().unwrap_or("rejected by the facilitator")));
    }
    Ok(Verified { payload: payload.clone(), requirement: want })
}

/// Settles a verified payment on chain; the settlement goes back in PAYMENT-RESPONSE.
pub async fn settle(http: &reqwest::Client, v: &Verified) -> Result<Value, String> {
    let body = json!({ "x402Version": 2, "paymentPayload": v.payload, "paymentRequirements": v.requirement });
    let r = facilitate(http, &v.requirement["network"], "settle", &body, 30).await.map_err(|e| format!("settlement failed: {e}"))?;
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
    // Every single tool with its own price, then the grouped MCP tools under the names they were listed by before.
    let (each, grouped) = (crate::tools::legacy_definitions(), crate::tools::definitions());
    let mut seen = std::collections::HashSet::new();
    let tools: Vec<Value> = each.iter().chain(grouped.iter()).filter_map(|t| t["name"].as_str()).filter(|n| seen.insert(n.to_string())).map(|n| json!({ "tool": n, "usd": price(n) })).collect();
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

    // The plain paid price path, for agents that GET a URL: /api/x402/price/BTC.
    let usd = price("price");
    resources.push(json!({
        "resource": format!("{base}/api/x402/price/{{symbol}}"),
        "path": "/api/x402/price/{symbol}",
        "methods": ["GET"],
        "tool": "price",
        "description": "Price of anything for $0.002: crypto read live from on-chain pools (BTC, ETH, SOL, any token), tokenized US stocks and ETFs with every tokenized version (AAPL, TSLA, SPY), and Pakistan Stock Exchange shares (psx:OGDC). Free list of symbols at /api/v1/price/list. A paid answer can be read again free for 5 minutes with its X-BTB-Receipt header.",
        "mimeType": "application/json",
        "discoverable": true,
        "priceUsd": usd,
        "maxAmountRequired": ((usd * 1_000_000.0).round() as u64).to_string(),
        "freeTierIncluded": false,
    }));
    json!({
        "x402Version": 2,
        "name": "BTB Finance",
        "description": "Multi-chain DeFi intelligence, wash-filtered liquidity pools, wallet portfolios, LP range simulation, yields, RWAs, swaps, and LI.FI bridge builders across 50+ EVM chains and Solana.",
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

// ---- free re-reads ----
//
// A paid answer comes with an X-BTB-Receipt header. Sending it back as X-BTB-Receipt on the same call (same tool,
// same arguments) within five minutes answers again without another payment: an agent that lost the answer, or
// polls the same price, does not pay twice.

const REREAD_SECS: u64 = 300;
static RECEIPTS: LazyLock<Mutex<std::collections::HashMap<String, (Instant, u64)>>> = LazyLock::new(Default::default);

/// One call's identity: the tool and every argument it was given, in a fixed order.
pub fn call_key(tool: &str, path: &std::collections::HashMap<String, String>, q: &std::collections::HashMap<String, String>, body: Option<&[u8]>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    tool.hash(&mut h);
    let mut p: Vec<_> = path.iter().collect();
    p.sort();
    p.hash(&mut h);
    let mut q: Vec<_> = q.iter().filter(|(k, _)| k.as_str() != "receipt").collect();
    q.sort();
    q.hash(&mut h);
    body.unwrap_or(&[]).hash(&mut h);
    h.finish()
}

/// A receipt for a paid call, good for five minutes of free re-reads of the same call.
pub fn issue_receipt(key: u64) -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    let id = format!("rc_{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>());
    let mut m = RECEIPTS.lock().unwrap();
    if m.len() > 50_000 {
        m.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(REREAD_SECS));
    }
    m.insert(id.clone(), (Instant::now(), key));
    id
}

/// Whether this request carries a live receipt for exactly this call.
pub fn reread_ok(h: &HeaderMap, key: u64) -> bool {
    let Some(id) = h.get("x-btb-receipt").and_then(|v| v.to_str().ok()) else { return false };
    RECEIPTS.lock().unwrap().get(id.trim()).is_some_and(|(at, k)| *k == key && at.elapsed() < Duration::from_secs(REREAD_SECS))
}

/// Adds the receipt header to a paid answer.
pub fn attach_receipt(r: &mut Response, key: u64) {
    if let Ok(v) = HeaderValue::from_str(&issue_receipt(key)) {
        r.headers_mut().insert("x-btb-receipt", v);
    }
}

#[cfg(test)]
mod cdp_test {
    use super::*;
    /// The price list names every tool that can be called, with what it really costs.
    #[tokio::test]
    async fn the_price_list_has_every_tool() {
        let v = super::pricing_json(&reqwest::Client::new()).await;
        let usd = |n: &str| v["tools"].as_array().unwrap().iter().find(|t| t["tool"] == n).map(|t| t["usd"].as_f64().unwrap());
        assert_eq!(usd("build_swap"), Some(0.0));
        assert_eq!(usd("wallet_portfolio"), Some(super::price("wallet_portfolio")));
        assert!(usd("wallet").is_some(), "the grouped names stay listed");
    }

    #[test]
    fn jwt_verifies() {
        use ed25519_dalek::Verifier;
        let key = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
        let t = cdp_jwt("key-id", &key, "POST", "/platform/v2/x402/settle");
        let parts: Vec<&str> = t.split('.').collect();
        assert_eq!(parts.len(), 3);
        let d = |s: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(s).unwrap();
        let h: Value = serde_json::from_slice(&d(parts[0])).unwrap();
        let c: Value = serde_json::from_slice(&d(parts[1])).unwrap();
        assert_eq!(h["alg"], "EdDSA");
        assert_eq!(h["kid"], "key-id");
        assert_eq!(c["uris"][0], "POST api.cdp.coinbase.com/platform/v2/x402/settle");
        let sig = ed25519_dalek::Signature::from_bytes(&d(parts[2]).try_into().unwrap());
        key.verifying_key().verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &sig).unwrap();
    }
}
