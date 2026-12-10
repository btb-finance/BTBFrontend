//! Live price, pool APR, and LP range alerts — persisted to disk (`btb-alerts.json.gz`), evaluated every 5 minutes,
//! with optional webhook delivery (Discord, Slack, Telegram Bot API, or custom HTTP POST).

use crate::tools::{bad, opt_num, opt_str, Ctx, ToolError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const MAX_ALERTS: usize = 500;
const COOLDOWN_SECS: i64 = 3600;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Alert {
    pub id: String,
    pub kind: String, // "price_above" | "price_below" | "pool_apr_below" | "pool_apr_above" | "lp_out_of_range"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wallet: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chain: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threshold: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub webhook_url: Option<String>,
    pub created_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_triggered_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_message: Option<String>,
    pub triggered_count: u32,
}

fn store() -> &'static Mutex<Vec<Alert>> {
    static S: OnceLock<Mutex<Vec<Alert>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(crate::persist::load::<Vec<Alert>>("alerts").unwrap_or_default()))
}

fn save(list: &[Alert]) {
    crate::persist::save("alerts", &list.to_vec());
}

fn new_id() -> String {
    let mut b = [0u8; 8];
    let _ = getrandom::fill(&mut b);
    format!("al_{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>())
}

pub fn create(a: &Map<String, Value>) -> Result<Value, ToolError> {
    let kind = opt_str(a, "kind")?.ok_or_else(|| bad("kind is required (price_above, price_below, pool_apr_below, pool_apr_above, lp_out_of_range)"))?;
    if !matches!(kind.as_str(), "price_above" | "price_below" | "pool_apr_below" | "pool_apr_above" | "lp_out_of_range") {
        return Err(bad("kind must be price_above, price_below, pool_apr_below, pool_apr_above, or lp_out_of_range"));
    }
    let wallet = opt_str(a, "wallet")?.map(|w| w.trim().to_lowercase());
    let chain = opt_str(a, "chain")?;
    let token = opt_str(a, "token")?;
    let pool = opt_str(a, "pool")?;
    let threshold = opt_num(a, "threshold")?;
    let webhook_url = opt_str(a, "webhookUrl")?.filter(|u| u.starts_with("https://"));

    match kind.as_str() {
        "price_above" | "price_below" => {
            if token.is_none() || threshold.is_none() {
                return Err(bad("price_above / price_below require token and threshold (USD price)."));
            }
        }
        "pool_apr_below" | "pool_apr_above" => {
            if pool.is_none() || threshold.is_none() {
                return Err(bad("pool_apr_below / pool_apr_above require pool (e.g. base:0x...) and threshold (APR %)."));
            }
        }
        "lp_out_of_range" => {
            if wallet.is_none() {
                return Err(bad("lp_out_of_range requires wallet (0x...)."));
            }
        }
        _ => {}
    }

    let alert = Alert {
        id: new_id(),
        kind,
        wallet,
        chain,
        token,
        pool,
        threshold,
        webhook_url,
        created_at: chrono::Utc::now().timestamp(),
        last_triggered_at: None,
        last_message: None,
        triggered_count: 0,
    };

    let mut list = store().lock().unwrap();
    if list.len() >= MAX_ALERTS {
        list.remove(0);
    }
    list.push(alert.clone());
    save(&list);
    Ok(json!({
        "created": true,
        "alert": alert,
        "note": "Checked every 5 minutes. If webhookUrl is set, a JSON POST { text, alert, triggeredAt } is sent when triggered (works with Discord, Slack, or custom endpoints)."
    }))
}

pub fn list(a: &Map<String, Value>) -> Result<Value, ToolError> {
    let wallet = opt_str(a, "wallet")?.map(|w| w.trim().to_lowercase());
    let rows: Vec<Alert> = store()
        .lock()
        .unwrap()
        .iter()
        .filter(|al| wallet.as_ref().is_none_or(|w| al.wallet.as_deref() == Some(w.as_str())))
        .cloned()
        .collect();
    Ok(json!({ "count": rows.len(), "alerts": rows }))
}

pub fn delete(id: &str) -> Result<Value, ToolError> {
    let mut list = store().lock().unwrap();
    let before = list.len();
    list.retain(|a| a.id != id);
    let removed = list.len() < before;
    if removed {
        save(&list);
    }
    Ok(json!({ "deleted": removed, "id": id }))
}

async fn check_one(app: &crate::App, snap: Option<&crate::snapshot::Snapshot>, al: &Alert) -> Option<String> {
    let http = &app.http;
    match al.kind.as_str() {
        "pool_apr_below" | "pool_apr_above" => {
            let snap = snap?;
            let key = al.pool.as_deref()?.to_lowercase();
            let thresh = al.threshold?;
            let p = snap.pools.iter().find(|p| crate::pools::pool_key(p).to_lowercase() == key || p.id.eq_ignore_ascii_case(&key))?;
            let apr = crate::pools::headline_apr(p);
            if al.kind == "pool_apr_below" && apr < thresh {
                Some(format!("{} ({}) APR dropped to {:.1}% (below {:.1}%)", p.pair, p.chain, apr, thresh))
            } else if al.kind == "pool_apr_above" && apr > thresh {
                Some(format!("{} ({}) APR rose to {:.1}% (above {:.1}%)", p.pair, p.chain, apr, thresh))
            } else {
                None
            }
        }
        "price_above" | "price_below" => {
            let tok = al.token.as_deref()?;
            let thresh = al.threshold?;
            let chain_id = al.chain.as_deref().and_then(crate::lite::token_chain_id).unwrap_or(8453);
            let list = crate::tokens::token_list(http, chain_id).await;
            let tl = tok.to_lowercase();
            let hit = list.iter().find(|t| t.address == tl || t.symbol.to_lowercase() == tl)?;
            let price = hit.price?;
            if al.kind == "price_above" && price >= thresh {
                Some(format!("{} hit ${:.4} (above ${:.4})", hit.symbol, price, thresh))
            } else if al.kind == "price_below" && price <= thresh {
                Some(format!("{} dropped to ${:.4} (below ${:.4})", hit.symbol, price, thresh))
            } else {
                None
            }
        }
        "lp_out_of_range" => {
            let w = al.wallet.as_deref()?;
            let snap = snap?;
            let mut pa = Map::new();
            pa.insert("address".into(), json!(w));
            let ctx = Ctx { snap, http, convex: &app.convex, index: &app.index, rates: &app.rates, catalog: &app.catalog, tokens: &app.tokens, signed: &app.signed };
            let pos = crate::positions::wallet_positions(&pa, &ctx).await.ok()?;
            let out: Vec<String> = pos["positions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|p| p["inRange"].as_bool() == Some(false))
                .map(|p| format!("{} ({})", p["pair"].as_str().unwrap_or("LP"), p["chain"].as_str().unwrap_or("")))
                .collect();
            if out.is_empty() {
                None
            } else {
                Some(format!("{} LP position(s) out of range: {}", out.len(), out.join(", ")))
            }
        }
        _ => None,
    }
}

/// Starts the background alert evaluator (checks every 5 minutes).
pub fn start(app: crate::App) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(300));
        tick.tick().await;
        loop {
            tick.tick().await;
            let snapshot_list: Vec<Alert> = store().lock().unwrap().clone();
            if snapshot_list.is_empty() {
                continue;
            }
            let now = chrono::Utc::now().timestamp();
            let snap = app.snap.read().await.clone();
            let mut updates: Vec<(String, String)> = Vec::new();
            for al in &snapshot_list {
                if al.last_triggered_at.is_some_and(|t| now - t < COOLDOWN_SECS) {
                    continue;
                }
                if let Some(msg) = check_one(&app, snap.as_deref(), al).await {
                    if let Some(ref url) = al.webhook_url {
                        let _ = app
                            .http
                            .post(url)
                            .json(&json!({ "text": msg, "content": msg, "alert": al, "triggeredAt": now }))
                            .timeout(Duration::from_secs(8))
                            .send()
                            .await;
                    }
                    updates.push((al.id.clone(), msg));
                }
            }
            if !updates.is_empty() {
                let mut list = store().lock().unwrap();
                for (id, msg) in updates {
                    if let Some(al) = list.iter_mut().find(|a| a.id == id) {
                        al.last_triggered_at = Some(now);
                        al.last_message = Some(msg);
                        al.triggered_count += 1;
                    }
                }
                save(&list);
            }
        }
    });
}

pub fn dispatch(name: &str, a: &Map<String, Value>, _ctx: &Ctx<'_>) -> Result<Value, ToolError> {
    match name {
        "create_alert" => create(a),
        "list_alerts" => list(a),
        "delete_alert" => {
            let id = opt_str(a, "id")?.ok_or_else(|| bad("id is required"))?;
            delete(&id)
        }
        _ => Err(bad("unknown alert tool")),
    }
}

pub fn definitions(read: &Value, write: &Value) -> Vec<Value> {
    vec![
        json!({
            "name": "create_alert",
            "title": "Create a price, APR, or LP range alert",
            "description": "Subscribe to live alerts checked every 5 minutes: token price above/below a USD target, pool APR above/below a %, or any concentrated LP position going out of range. Optional webhookUrl receives a JSON POST (works with Discord, Slack, or custom webhooks).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["price_above", "price_below", "pool_apr_below", "pool_apr_above", "lp_out_of_range"] },
                    "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$", "description": "Wallet address (required for lp_out_of_range; optional owner filter for other alerts)." },
                    "chain": { "type": "string", "description": "Chain name or ID for price alerts (default base)." },
                    "token": { "type": "string", "description": "Token symbol or 0x address for price_above / price_below." },
                    "pool": { "type": "string", "description": "Pool key (e.g. base:0x...) for pool_apr_below / pool_apr_above." },
                    "threshold": { "type": "number", "description": "Target USD price or APR %." },
                    "webhookUrl": { "type": "string", "description": "Optional https:// webhook URL to notify when triggered." }
                },
                "required": ["kind"]
            },
            "annotations": write
        }),
        json!({
            "name": "list_alerts",
            "title": "List active price and LP alerts",
            "description": "List active alerts, optionally filtered by wallet address, including when each last triggered.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$" }
                }
            },
            "annotations": read
        }),
        json!({
            "name": "delete_alert",
            "title": "Delete an alert",
            "description": "Remove an alert by its id (from create_alert or list_alerts).",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"]
            },
            "annotations": write
        }),
    ]
}
