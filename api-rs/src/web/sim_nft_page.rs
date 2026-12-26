//! `/simulate` moved: every pool page has "Try your amount". The reward for a simulation is still given here.

use super::*;

/// With a pool in the address its page, else the list to pick one.
pub async fn moved(Query(qm): Q) -> Response {
    let pool = q(&qm, "pool");
    if pool.is_empty() {
        return redirect_perm("/pools");
    }
    let amount = qm.get("amount").or(qm.get("amountUsd")).cloned().unwrap_or_default();
    redirect_perm(&format!("{}?{}#sim", pool_href(pool), qs(&[("amount", amount), ("days", q(&qm, "days").to_string())])))
}

/// `POST /simulate/xp`: Simulate XP for the connected wallet (src/rewards.rs decides; the page cannot name an amount).
pub async fn simulate_xp(State(app): State<App>, h: HeaderMap, body: axum::body::Bytes) -> Response {
    let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let Some(w) = cookie_wallet(&h).filter(|w| is_evm(w)) else {
        return (StatusCode::BAD_REQUEST, axum::Json(json!({ "error": "Connect an EVM wallet first." }))).into_response();
    };
    let chain = v["chain"].as_str().and_then(crate::lite::rpc_chain_id).unwrap_or(0);
    match crate::rewards::simulate_xp(&app, &w, chain).await {
        Ok(r) => axum::Json(r).into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, axum::Json(json!({ "error": e }))).into_response(),
    }
}
