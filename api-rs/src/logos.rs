//! Token, chain and DEX logos as an API. A token's logo is looked up once (the pool sync's GeckoTerminal cache, the LI.FI list,
//! then DEX Screener, which has an image for almost every token that trades) and saved to disk, so the next ask is instant.
//!
//!   GET /api/v1/logos/token?chain=base&address=0xa,0xb   JSON: { chain, logos: { "0xa": "https://..." | null } }
//!   GET /logo/token/{chain}/{address}                    redirect to the image (for an <img src>), 404 if none
//!   GET /logo/chain/{chain}                              redirect to the chain's icon

use super::*;
use axum::extract::{Path, Query, State};
use axum::response::Redirect;
use std::collections::HashMap;
use std::time::Duration;

/// DEX Screener's chain slug for a chain id.
fn ds_slug(chain: i64) -> Option<&'static str> {
    Some(match chain {
        1 => "ethereum", 8453 => "base", 56 => "bsc", 137 => "polygon", 42161 => "arbitrum", 10 => "optimism", 43114 => "avalanche",
        4663 => "robinhood", 5042 => "arc", 59144 => "linea", 130 => "unichain", 57073 => "ink", 146 => "sonic", 999 => "hyperevm",
        80094 => "berachain", 143 => "monad", 9745 => "plasma", 2020 => "ronin", 4326 => "megaeth",
        _ => return None,
    })
}

fn is_addr(a: &str) -> bool {
    a.len() == 42 && a.starts_with("0x") && a[2..].chars().all(|c| c.is_ascii_hexdigit())
}

/// The logo of each address on a chain, `None` where nobody has one. Unknown ones are asked from DEX Screener (30 per call)
/// and remembered, found or not (a miss is asked again after a week).
pub async fn token_logos(http: &reqwest::Client, chain: i64, addrs: &[String]) -> HashMap<String, Option<String>> {
    let now = chrono::Utc::now().timestamp();
    let mut out: HashMap<String, Option<String>> = HashMap::new();
    let mut ask: Vec<String> = Vec::new();
    for a in addrs.iter().map(|a| a.to_lowercase()).filter(|a| is_addr(a)) {
        if let Some(l) = crate::tokens::logo(chain, &a) {
            out.insert(a, Some(l));
        } else {
            match crate::poolsync::logo_lookup(chain, &a) {
                Some((Some(l), _)) => { out.insert(a, Some(l)); }
                Some((None, at)) if now - at < 7 * 86_400 => { out.insert(a, None); }
                _ => ask.push(a),
            }
        }
    }
    let Some(slug) = ds_slug(chain) else {
        for a in ask { out.insert(a, None); }
        return out;
    };
    ask.dedup();
    let pages = futures::future::join_all(ask.chunks(30).map(|c| {
        let url = format!("https://api.dexscreener.com/tokens/v1/{slug}/{}", c.join(","));
        async move { http.get(url).header("user-agent", "curl/8.4.0").timeout(Duration::from_secs(8)).send().await.ok()?.json::<Value>().await.ok() }
    }))
    .await;
    let mut found: HashMap<String, String> = HashMap::new();
    let mut answered = false;
    for p in pages.into_iter().flatten() {
        answered = true;
        for pair in p.as_array().into_iter().flatten() {
            // The pair's image belongs to its base token.
            if let (Some(a), Some(u)) = (pair["baseToken"]["address"].as_str(), pair["info"]["imageUrl"].as_str()) {
                if u.starts_with("https://") { found.entry(a.to_lowercase()).or_insert_with(|| u.to_string()); }
            }
        }
    }
    if answered {
        for a in ask {
            let l = found.get(&a).cloned();
            crate::poolsync::logo_store(chain, &a, l.clone(), now);
            out.insert(a, l);
        }
        crate::poolsync::logo_save();
    }
    out
}

fn reply(v: Value) -> Response {
    (StatusCode::OK, [("content-type", "application/json"), ("cache-control", "public, max-age=3600"), ("access-control-allow-origin", "*")], v.to_string()).into_response()
}

fn chain_id(name: &str) -> Option<i64> {
    crate::lite::token_chain_id(name)
}

/// `GET /api/v1/logos/token?chain=base&address=0xa,0xb`: up to 100 addresses.
pub async fn api_token_logos(State(app): State<App>, Query(q): Query<HashMap<String, String>>) -> Response {
    let chain = q.get("chain").map(|s| s.as_str()).unwrap_or("");
    let Some(id) = chain_id(chain) else { return (StatusCode::BAD_REQUEST, "Unknown chain.").into_response() };
    let addrs: Vec<String> = q.get("address").or_else(|| q.get("addresses")).map(|s| s.split(',').map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).take(100).collect()).unwrap_or_default();
    let got = token_logos(&app.http, id, &addrs).await;
    let logos: Map<String, Value> = got.into_iter().map(|(a, l)| (a, l.map(Value::from).unwrap_or(Value::Null))).collect();
    reply(json!({ "chain": chain, "chainId": id, "logos": logos }))
}

/// `GET /logo/token/{chain}/{address}`: the image itself, as a redirect.
pub async fn token_logo_redirect(State(app): State<App>, Path((chain, address)): Path<(String, String)>) -> Response {
    let Some(id) = chain_id(&chain) else { return StatusCode::NOT_FOUND.into_response() };
    match token_logos(&app.http, id, &[address.clone()]).await.remove(&address.to_lowercase()).flatten() {
        Some(u) => ([("cache-control", "public, max-age=86400")], Redirect::temporary(&u)).into_response(),
        None => (StatusCode::NOT_FOUND, [("cache-control", "public, max-age=3600")], "No logo.").into_response(),
    }
}

/// `GET /logo/chain/{chain}`: the chain's icon, as a redirect.
pub async fn chain_logo_redirect(Path(chain): Path<String>) -> Response {
    let k: String = chain.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let k = match k.as_str() { "bsc" | "bnb" | "bnbchain" => "binance".to_string(), "robinhoodchain" => "robinhood".to_string(), _ => k };
    ([("cache-control", "public, max-age=86400")], Redirect::temporary(&format!("https://icons.llamao.fi/icons/chains/rsz_{k}?w=64&h=64"))).into_response()
}
