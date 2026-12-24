//! Live price, pool APR, and LP range alerts — persisted to disk (`btb-alerts.json.gz`), evaluated every 5 minutes,
//! with optional webhook delivery (Discord, Slack, Telegram Bot API, or custom HTTP POST).

use crate::tools::{bad, opt_num, opt_str, Ctx, ToolError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const MAX_ALERTS: usize = 500;
/// New alerts one address can make in a day, so one caller cannot fill the list for everyone.
const PER_CALLER_DAY: u32 = 25;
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
    /// lp_out_of_range: only this position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_id: Option<String>,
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
    /// Secret returned once by create_alert; needed to delete the alert. Never shown by list_alerts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manage_key: Option<String>,
}

/// What callers see: no manage key, and only whether a webhook is set (webhook URLs are private).
fn public(a: &Alert) -> Value {
    let mut v = serde_json::to_value(a).unwrap_or(Value::Null);
    if let Some(o) = v.as_object_mut() {
        o.remove("manage_key");
        o.remove("webhook_url");
        o.insert("hasWebhook".into(), json!(a.webhook_url.is_some()));
    }
    v
}

fn store() -> &'static Mutex<Vec<Alert>> {
    static S: OnceLock<Mutex<Vec<Alert>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(crate::persist::load::<Vec<Alert>>("alerts").unwrap_or_default()))
}

fn save(list: &[Alert]) {
    crate::persist::save("alerts", &list.to_vec());
}

/// Counts one new alert for a caller (memory only, today's numbers); false when it had its share for the day.
fn take_one(caller: &str, day: i64) -> bool {
    static MADE: std::sync::LazyLock<Mutex<(i64, std::collections::HashMap<String, u32>)>> = std::sync::LazyLock::new(Default::default);
    let mut m = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if m.0 != day {
        *m = (day, Default::default());
    }
    let n = m.1.entry(caller.to_string()).or_insert(0);
    *n += 1;
    *n <= PER_CALLER_DAY
}

/// Every alert with its private parts, for the encrypted backup only.
pub fn export() -> Value {
    serde_json::to_value(&*store().lock().unwrap()).unwrap_or(Value::Null)
}

/// Loads alerts from a backup when there are none here.
pub fn import(v: &Value) {
    let Ok(saved) = serde_json::from_value::<Vec<Alert>>(v.clone()) else { return };
    let mut list = store().lock().unwrap();
    if list.is_empty() && !saved.is_empty() {
        *list = saved;
        save(&list);
    }
}

fn random_hex(prefix: &str, n: usize) -> String {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).expect("random bytes");
    format!("{prefix}{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>())
}

fn new_id() -> String {
    random_hex("al_", 8)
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
        token_id: opt_str(a, "tokenId")?.map(|t| t.trim_start_matches('#').to_string()),
        threshold,
        webhook_url,
        created_at: chrono::Utc::now().timestamp(),
        last_triggered_at: None,
        last_message: None,
        triggered_count: 0,
        manage_key: Some(random_hex("ak_", 24)),
    };

    let mut list = store().lock().unwrap();
    if list.len() >= MAX_ALERTS {
        return Err(bad("The alert list is full right now. Try again later."));
    }
    let caller = crate::CALLER_IP.try_with(Clone::clone).unwrap_or_else(|_| "unknown".into());
    if !take_one(&caller, alert.created_at / 86_400) {
        return Err(bad(&format!("Limit of {PER_CALLER_DAY} new alerts a day reached. Try again tomorrow.")));
    }
    list.push(alert.clone());
    save(&list);
    Ok(json!({
        "created": true,
        "alert": public(&alert),
        "manageKey": alert.manage_key,
        "manageKeyNote": "Keep this key: it is shown only once and is needed to delete the alert.",
        "note": "Checked every 5 minutes. If webhookUrl is set, a JSON POST { text, alert, triggeredAt } is sent when triggered (works with Discord, Slack, or custom endpoints)."
    }))
}

pub fn list(a: &Map<String, Value>) -> Result<Value, ToolError> {
    let wallet = opt_str(a, "wallet")?.map(|w| w.trim().to_lowercase());
    let id = opt_str(a, "id")?;
    if wallet.is_none() && id.is_none() {
        return Err(bad("Pass wallet (0x...) or id to list alerts."));
    }
    let rows: Vec<Value> = store()
        .lock()
        .unwrap()
        .iter()
        .filter(|al| wallet.as_ref().is_none_or(|w| al.wallet.as_deref() == Some(w.as_str())))
        .filter(|al| id.as_ref().is_none_or(|i| &al.id == i))
        .map(public)
        .collect();
    Ok(json!({ "count": rows.len(), "alerts": rows }))
}

pub fn delete(id: &str, key: &str) -> Result<Value, ToolError> {
    let mut list = store().lock().unwrap();
    match list.iter().find(|a| a.id == id) {
        None => return Ok(json!({ "deleted": false, "id": id })),
        Some(a) if a.manage_key.as_deref() != Some(key) => {
            return Err(bad("manageKey does not match this alert. Use the key create_alert returned."));
        }
        Some(_) => {}
    }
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
            out_of_range(&pos, al.token_id.as_deref())
        }
        _ => None,
    }
}

/// The message for positions that earn no fees now, staked ones and those in the BTB smart wallet included.
fn out_of_range(pos: &Value, only: Option<&str>) -> Option<String> {
    let out: Vec<String> = pos["positions"].as_array().into_iter().flatten()
        .filter(|p| p["inRange"] == false && only.is_none_or(|id| p["tokenId"].as_str() == Some(id)))
        .map(|p| {
            let far = p["price"]["toEnterPct"].as_f64().map(|x| format!(", the price must {} {}% to get back in", if x < 0.0 { "fall" } else { "rise" }, crate::pools::num_text((x.abs() * 100.0).round() / 100.0))).unwrap_or_default();
            format!("{} #{} on {}{}{far}", p["pair"].as_str().unwrap_or("LP"), p["tokenId"].as_str().unwrap_or("?"), p["chain"].as_str().unwrap_or("?"), if p["staked"].is_object() || p["staked"] == true { " (staked, earns no rewards)" } else { "" })
        })
        .collect();
    (!out.is_empty()).then(|| format!("{} LP position{} out of range: {}", out.len(), if out.len() == 1 { "" } else { "s" }, out.join("; ")))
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
                            .json(&json!({ "text": msg, "content": msg, "alert": public(al), "triggeredAt": now }))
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
            let key = opt_str(a, "manageKey")?.ok_or_else(|| bad("manageKey is required (create_alert returned it)"))?;
            delete(&id, &key)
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
                    "tokenId": { "type": "string", "description": "lp_out_of_range: only this position. Without it, any position of the wallet." },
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
            "description": "List alerts for a wallet address or one alert id, including when each last triggered and its last message. Webhook URLs and manage keys are never shown.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$" },
                    "id": { "type": "string", "description": "One alert id from create_alert." }
                }
            },
            "annotations": read
        }),
        json!({
            "name": "delete_alert",
            "title": "Delete an alert",
            "description": "Remove an alert. Needs its id and the manageKey that create_alert returned.",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string" }, "manageKey": { "type": "string", "description": "The secret key create_alert returned." } },
                "required": ["id", "manageKey"]
            },
            "annotations": write
        }),
    ]
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_staked_position_out_of_range_is_told() {
        let pos = serde_json::json!({ "positions": [
            { "pair": "WETH-AERO", "tokenId": "7", "chain": "Base", "inRange": false, "staked": { "in": "Aero" }, "price": { "toEnterPct": -3.412 } },
            { "pair": "WETH-USDC", "tokenId": "8", "chain": "Base", "inRange": true },
            { "pair": "A-B", "tokenId": "9", "chain": "Base", "inRange": null }] });
        let m = super::out_of_range(&pos, None).unwrap();
        assert!(m.starts_with("1 LP position out") && m.contains("#7") && m.contains("staked") && m.contains("fall 3.41%"), "{m}");
        assert!(super::out_of_range(&pos, Some("8")).is_none() && super::out_of_range(&pos, Some("7")).is_some());
    }

    #[test]
    fn one_caller_cannot_fill_the_list() {
        let made = (0..100).filter(|_| super::take_one("test-caller", i64::MAX)).count();
        assert_eq!(made, super::PER_CALLER_DAY as usize);
        assert!(super::take_one("another", i64::MAX));
    }
}
