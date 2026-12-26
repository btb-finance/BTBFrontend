//! What belongs to an owner besides money and positions: the messages auto management writes to them, and the labels they
//! put on their positions ("76.84 when invested").
//!
//! - A message is stored in the same step as the charge it belongs to, once per `ref`. XP lines are not stored here:
//!   they are read from the log rewards.rs keeps.
//! - A label follows its position: when the position is rebuilt under a new id, `carry` moves it.
//! - Both came from Convex once (convex/autoMove.ts leftovers). The copy runs by itself, only on the server where auto
//!   management lives, is tried again until Convex answers, and never replaces anything written here.

use crate::rewards::now_ms;
use axum::body::Bytes;
use axum::extract::Query;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};
use sqlx::{PgConnection, PgPool};
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;

static DB: OnceLock<PgPool> = OnceLock::new();

/// Messages are kept this long.
const KEEP_MS: i64 = 90 * 86_400_000;
const LABEL_MAX: usize = 24;
/// Held for the moment a label moves (shared) or the old ones are copied in (alone), so no move is missed.
const LOCK: i64 = 0x42_5442_4c42;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS inbox_msgs (ref text PRIMARY KEY, address text NOT NULL, kind text NOT NULL, title text, label text NOT NULL, message text NOT NULL, created_at bigint NOT NULL);
CREATE INDEX IF NOT EXISTS inbox_msgs_address ON inbox_msgs (address, created_at DESC);
CREATE TABLE IF NOT EXISTS inbox_seen (address text PRIMARY KEY, at bigint NOT NULL);
CREATE TABLE IF NOT EXISTS pos_labels (address text NOT NULL, chain bigint NOT NULL, pm text NOT NULL, token_id text NOT NULL, label text NOT NULL, updated_at bigint NOT NULL,
  PRIMARY KEY (address, chain, pm, token_id));
CREATE TABLE IF NOT EXISTS pos_moved (address text NOT NULL, chain bigint NOT NULL, pm text NOT NULL, from_id text NOT NULL, to_id text NOT NULL, PRIMARY KEY (address, chain, pm, from_id));
CREATE TABLE IF NOT EXISTS inbox_meta (key text PRIMARY KEY, value jsonb NOT NULL)
"#;

fn se(e: sqlx::Error) -> String {
    e.to_string()
}

pub async fn init(db: &Option<PgPool>) {
    let Some(pool) = db.clone() else { return };
    for stmt in SCHEMA.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        if let Err(e) = sqlx::query(stmt).execute(&pool).await {
            tracing::warn!(error = %e, "inbox schema");
            return;
        }
    }
    let _ = DB.set(pool);
}

// ---- messages ----

/// Stores a message for an owner inside the caller's step, once per `reference`.
pub async fn add(c: &mut PgConnection, reference: &str, address: &str, title: &str, label: &str, message: &str) -> Result<(), String> {
    sqlx::query("INSERT INTO inbox_msgs (ref, address, kind, title, label, message, created_at) VALUES ($1,$2,'auto',$3,$4,$5,$6) ON CONFLICT (ref) DO NOTHING")
        .bind(reference).bind(address.to_lowercase()).bind(title).bind(label).bind(message).bind(now_ms()).execute(c).await.map(|_| ()).map_err(se)
}

/// The newest messages of an owner. `xp`: with the XP lines among them.
async fn list(db: &PgPool, address: &str, limit: i64, xp: bool) -> Result<Value, String> {
    let (a, since) = (address.to_lowercase(), now_ms() - KEEP_MS);
    let seen: i64 = sqlx::query_scalar("SELECT at FROM inbox_seen WHERE address = $1").bind(&a).fetch_optional(db).await.map_err(se)?.unwrap_or(0);
    let mut unread: i64 = sqlx::query_scalar("SELECT count(*) FROM inbox_msgs WHERE address = $1 AND created_at > $2 AND ($3 OR kind <> 'xp')").bind(&a).bind(seen.max(since)).bind(xp).fetch_one(db).await.map_err(se)?;
    type Row = (String, Option<String>, String, String, i64);
    let mut rows: Vec<Row> = sqlx::query_as("SELECT kind, title, label, message, created_at FROM inbox_msgs WHERE address = $1 AND created_at > $2 AND ($3 OR kind <> 'xp') ORDER BY created_at DESC LIMIT $4")
        .bind(&a).bind(since).bind(xp).bind(limit).fetch_all(db).await.map_err(se)?;
    if xp {
        unread += sqlx::query_scalar::<_, i64>("SELECT count(*) FROM rw_log WHERE wallet = $1 AND at > $2").bind(&a).bind(seen.max(since)).fetch_one(db).await.map_err(se)?;
        let log: Vec<(f64, String, i64)> = sqlx::query_as("SELECT xp, reason, at FROM rw_log WHERE wallet = $1 AND at > $2 ORDER BY at DESC LIMIT $3").bind(&a).bind(since).bind(limit).fetch_all(db).await.map_err(se)?;
        rows.extend(log.into_iter().map(|(n, why, at)| ("xp".into(), None, format!("+{} XP", if n.fract() == 0.0 { crate::btbbal::grouped(n) } else { format!("{n:.1}") }), why, at)));
        rows.sort_by_key(|r| std::cmp::Reverse(r.4));
        rows.truncate(limit as usize);
    }
    Ok(json!({
        "address": a, "unread": unread,
        "messages": rows.iter().map(|(kind, title, label, message, at)| json!({ "kind": kind, "title": title, "label": label, "message": message, "at": iso(*at), "atMs": at, "read": *at <= seen })).collect::<Vec<_>>(),
    }))
}

fn iso(ms: i64) -> Option<String> {
    chrono::DateTime::from_timestamp_millis(ms).map(|d| d.to_rfc3339())
}

/// An owner's messages for the page, newest first, without XP. None without a database.
pub async fn messages_of(address: &str) -> Option<Value> {
    list(DB.get()?, address, 30, false).await.ok()
}

/// Whether auto management ever wrote to this wallet: then the page offers to sign in.
pub async fn has_messages(address: &str) -> bool {
    let Some(db) = DB.get() else { return false };
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM inbox_msgs WHERE address = $1 AND kind <> 'xp' AND created_at > $2)").bind(address.to_lowercase()).bind(now_ms() - KEEP_MS).fetch_one(db).await.unwrap_or(false)
}

/// Everything up to `at` counts as read; never back to an earlier time.
async fn mark_read(db: &PgPool, address: &str, at: i64) -> Result<(), String> {
    sqlx::query("INSERT INTO inbox_seen (address, at) VALUES ($1, $2) ON CONFLICT (address) DO UPDATE SET at = GREATEST(inbox_seen.at, EXCLUDED.at)")
        .bind(address.to_lowercase()).bind(at.min(now_ms())).execute(db).await.map(|_| ()).map_err(se)
}

/// Deletes messages past their time (retention.rs, daily).
pub async fn purge() {
    if let Some(db) = DB.get()
        && let Err(e) = sqlx::query("DELETE FROM inbox_msgs WHERE created_at < $1").bind(now_ms() - KEEP_MS).execute(db).await
    {
        tracing::warn!(error = %e, "old messages not deleted; tried again tomorrow");
    }
}

// ---- labels ----

/// The labels of an owner: positionManager is null for an old label whose exact manager is not known (chain and id count).
async fn labels(db: &PgPool, address: &str) -> Result<Value, String> {
    let rows: Vec<(i64, String, String, String, i64)> = sqlx::query_as("SELECT chain, pm, token_id, label, updated_at FROM pos_labels WHERE address = $1 AND label <> '' ORDER BY updated_at DESC").bind(address.to_lowercase()).fetch_all(db).await.map_err(se)?;
    Ok(json!({ "address": address.to_lowercase(), "labels": rows.iter().map(|(chain, pm, id, label, at)| json!({ "chainId": chain, "positionManager": Some(pm).filter(|p| !p.is_empty()), "tokenId": id, "label": label, "updatedAt": iso(*at) })).collect::<Vec<_>>() }))
}

/// Puts a label on a position, or takes it off when it is empty. An empty one stays as a row until the old labels were
/// copied in, so a label removed here does not come back with them.
async fn set_label(db: &PgPool, address: &str, chain: i64, pm: &str, token_id: &str, label: &str) -> Result<String, String> {
    let (a, pm) = (address.to_lowercase(), pm.trim().to_lowercase());
    if chain <= 0 || !crate::launchpads::is_addr(&pm) || token_id.is_empty() || token_id.len() > 78 || !token_id.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Send chainId, positionManager (0x address), tokenId and label (up to 24 characters, empty to remove it).".into());
    }
    let label: String = label.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(LABEL_MAX).collect::<String>().trim_end().to_string();
    let mut tx = db.begin().await.map_err(se)?;
    sqlx::query("SELECT pg_advisory_xact_lock_shared($1)").bind(LOCK).execute(&mut *tx).await.map_err(se)?;
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM pos_labels WHERE address = $1").bind(&a).fetch_one(&mut *tx).await.map_err(se)?;
    if n >= 1_000 && !label.is_empty() {
        return Err("That is a lot of labels. Remove some first.".into());
    }
    // An old label without a manager is replaced by the exact one.
    sqlx::query("DELETE FROM pos_labels WHERE address = $1 AND chain = $2 AND pm = '' AND token_id = $3").bind(&a).bind(chain).bind(token_id).execute(&mut *tx).await.map_err(se)?;
    if label.is_empty() && copied(&mut tx).await? {
        sqlx::query("DELETE FROM pos_labels WHERE address = $1 AND chain = $2 AND pm = $3 AND token_id = $4").bind(&a).bind(chain).bind(&pm).bind(token_id).execute(&mut *tx).await.map_err(se)?;
    } else {
        sqlx::query("INSERT INTO pos_labels (address, chain, pm, token_id, label, updated_at) VALUES ($1,$2,$3,$4,$5,$6) ON CONFLICT (address, chain, pm, token_id) DO UPDATE SET label = EXCLUDED.label, updated_at = EXCLUDED.updated_at")
            .bind(&a).bind(chain).bind(&pm).bind(token_id).bind(&label).bind(now_ms()).execute(&mut *tx).await.map_err(se)?;
    }
    tx.commit().await.map_err(se)?;
    Ok(label)
}

/// The position was rebuilt under a new id: its label goes along, inside the caller's step. Twice changes nothing.
pub async fn carry(c: &mut PgConnection, address: &str, chain: i64, pm: &str, from: &str, to: &str) -> Result<(), String> {
    if from == to {
        return Ok(());
    }
    let (a, pm) = (address.to_lowercase(), pm.to_lowercase());
    sqlx::query("SELECT pg_advisory_xact_lock_shared($1)").bind(LOCK).execute(&mut *c).await.map_err(se)?;
    if !copied(c).await? {
        // An old label still to come in may sit on the old id.
        sqlx::query("INSERT INTO pos_moved (address, chain, pm, from_id, to_id) VALUES ($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING").bind(&a).bind(chain).bind(&pm).bind(from).bind(to).execute(&mut *c).await.map_err(se)?;
    }
    // The exact label before one without a manager; a label already on the new id stays.
    sqlx::query("INSERT INTO pos_labels (address, chain, pm, token_id, label, updated_at) SELECT address, chain, $3, $5, label, updated_at FROM pos_labels WHERE address = $1 AND chain = $2 AND pm IN ($3, '') AND token_id = $4 ORDER BY pm DESC LIMIT 1 ON CONFLICT DO NOTHING")
        .bind(&a).bind(chain).bind(&pm).bind(from).bind(to).execute(&mut *c).await.map_err(se)?;
    sqlx::query("DELETE FROM pos_labels WHERE address = $1 AND chain = $2 AND pm IN ($3, '') AND token_id = $4").bind(&a).bind(chain).bind(&pm).bind(from).execute(c).await.map(|_| ()).map_err(se)
}

// ---- moving from Convex ----

/// Whether the old messages and labels were copied in.
async fn copied(c: &mut PgConnection) -> Result<bool, String> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM inbox_meta WHERE key = 'copied')").fetch_one(c).await.map_err(se)
}

/// The position manager behind an old key's protocol name, when that chain has exactly one.
fn manager(chain: i64, protocol: &str) -> String {
    if protocol == "uniswap-v4" {
        return crate::positions::v4_of(chain).map(|v| v.0.to_lowercase()).unwrap_or_default();
    }
    let mut all = crate::positions::DEXES.iter().filter(|d| d.chain == chain && d.protocol == protocol);
    match (all.next(), all.next()) {
        (Some(d), None) => d.npm.to_lowercase(),
        _ => String::new(),
    }
}

/// Stores the answer of autoMove:leftovers, all or nothing. Twice, or over anything written here, changes nothing.
async fn load(db: &PgPool, v: &Value) -> Result<Value, String> {
    let (tags, events) = (v["tags"].as_array().ok_or("no labels in the answer")?, v["events"].as_array().ok_or("no messages in the answer")?);
    let mut tx = db.begin().await.map_err(se)?;
    if copied(&mut tx).await? {
        return Ok(json!({ "already": true }));
    }
    // Since the first message stored here, what Convex holds of auto management is our own copy of the same messages.
    let ours: Option<i64> = sqlx::query_scalar("SELECT min(created_at) FROM inbox_msgs WHERE ref NOT LIKE 'cx:%'").fetch_one(&mut *tx).await.map_err(se)?;
    let mut messages = 0;
    for e in events {
        let (Some(id), Some(a), Some(message), Some(at)) = (e["id"].as_str(), e["address"].as_str(), e["message"].as_str(), e["createdAt"].as_f64()) else { continue };
        let (kind, at, a) = (e["kind"].as_str().unwrap_or("auto"), at as i64, a.to_lowercase());
        if at < now_ms() - KEEP_MS || (kind == "auto" && ours.is_some_and(|o| at >= o)) {
            continue;
        }
        messages += sqlx::query("INSERT INTO inbox_msgs (ref, address, kind, label, message, created_at) VALUES ($1,$2,$3,$4,$5,$6) ON CONFLICT (ref) DO NOTHING")
            .bind(format!("cx:{id}")).bind(&a).bind(kind).bind(e["label"].as_str().unwrap_or("")).bind(message).bind(at).execute(&mut *tx).await.map_err(se)?.rows_affected();
        if e["readAt"].is_number() {
            sqlx::query("INSERT INTO inbox_seen (address, at) VALUES ($1, $2) ON CONFLICT (address) DO UPDATE SET at = GREATEST(inbox_seen.at, EXCLUDED.at)").bind(&a).bind(at).execute(&mut *tx).await.map_err(se)?;
        }
    }
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(LOCK).execute(&mut *tx).await.map_err(se)?;
    let mut labels = 0;
    for t in tags {
        let (Some(a), Some(key), Some(label)) = (t["address"].as_str(), t["key"].as_str(), t["tag"].as_str()) else { continue };
        let mut parts = key.split(':');
        let (Some(chain), Some(protocol), Some(id), None) = (parts.next().and_then(|c| c.parse::<i64>().ok()), parts.next(), parts.next(), parts.next()) else { continue };
        let (a, pm, mut id) = (a.to_lowercase(), manager(chain, protocol), id.to_string());
        // Rebuilt here since: the label goes to the position's newest id.
        for _ in 0..10_000 {
            let to: Option<String> = sqlx::query_scalar("SELECT to_id FROM pos_moved WHERE address = $1 AND chain = $2 AND ($3 = '' OR pm = $3) AND from_id = $4 LIMIT 1").bind(&a).bind(chain).bind(&pm).bind(&id).fetch_optional(&mut *tx).await.map_err(se)?;
            let Some(to) = to else { break };
            id = to;
        }
        // Any row here for this position is newer, also one that says the label was taken off.
        labels += sqlx::query("INSERT INTO pos_labels (address, chain, pm, token_id, label, updated_at) SELECT $1,$2,$3,$4,$5,$6 WHERE NOT EXISTS (SELECT 1 FROM pos_labels WHERE address = $1 AND chain = $2 AND token_id = $4 AND ($3 = '' OR pm IN ($3, ''))) ON CONFLICT DO NOTHING")
            .bind(&a).bind(chain).bind(&pm).bind(&id).bind(label.trim()).bind(t["updatedAt"].as_f64().unwrap_or(0.0) as i64).execute(&mut *tx).await.map_err(se)?.rows_affected();
    }
    sqlx::query("DELETE FROM pos_labels WHERE label = ''").execute(&mut *tx).await.map_err(se)?;
    sqlx::query("DELETE FROM pos_moved").execute(&mut *tx).await.map_err(se)?;
    let done = json!({ "at": now_ms(), "messages": messages, "labels": labels });
    sqlx::query("INSERT INTO inbox_meta (key, value) VALUES ('copied', $1) ON CONFLICT (key) DO NOTHING").bind(&done).execute(&mut *tx).await.map_err(se)?;
    tx.commit().await.map_err(se)?;
    Ok(done)
}

/// Copies the old messages and labels in once. Only where auto management lives: a new, empty server first waits for its
/// backup, and rows from here would make it look used.
pub fn start(http: reqwest::Client, base: String) {
    tokio::spawn(async move {
        let mut wait = Duration::from_secs(90);
        let mut tries = 0u32;
        loop {
            tokio::time::sleep(wait).await;
            wait = Duration::from_mins(5);
            let Some(db) = DB.get() else { return };
            if !crate::autolp::is_live() || crate::keys::get("CONVEX_EXPORT_SECRET").is_none() {
                continue;
            }
            match async { copied(&mut *db.acquire().await.map_err(se)?).await }.await {
                Ok(true) => return,
                Ok(false) => {}
                Err(_) => continue,
            }
            let got = match crate::autolp::convex(&http, &base, "query", "autoMove:leftovers", json!({})).await {
                Ok(v) => load(db, &v).await,
                Err(e) => Err(e),
            };
            match got {
                Ok(done) => {
                    tracing::info!(%done, "old messages and position labels copied in");
                    return;
                }
                // Not deployed there yet, or no answer: asked again, less and less often.
                Err(e) => {
                    tracing::info!(reason = %e, "old messages and position labels not copied yet");
                    wait = Duration::from_mins(5 << tries.min(6));
                    tries += 1;
                }
            }
        }
    });
}

/// For /health.
pub async fn health() -> Value {
    let Some(db) = DB.get() else { return json!({ "database": false }) };
    let (messages, labels): (i64, i64) = sqlx::query_as("SELECT (SELECT count(*) FROM inbox_msgs), (SELECT count(*) FROM pos_labels WHERE label <> '')").fetch_one(db).await.unwrap_or_default();
    let copied: Option<Value> = sqlx::query_scalar("SELECT value FROM inbox_meta WHERE key = 'copied'").fetch_optional(db).await.ok().flatten();
    json!({ "messages": messages, "labels": labels, "oldOnesCopied": copied })
}

// ---- HTTP: the signed in owner only ----

fn who(h: &HeaderMap) -> Result<(&'static PgPool, String), Response> {
    let db = DB.get().ok_or_else(|| crate::rest_error(StatusCode::SERVICE_UNAVAILABLE, "unavailable", "Messages and labels need a database, which this server does not have right now."))?;
    let w = crate::accounts::session_wallet(h).ok_or_else(|| crate::rest_error(StatusCode::UNAUTHORIZED, "unauthorized", "Sign in with your wallet first."))?;
    Ok((db, w))
}

fn answer(r: Result<Value, String>) -> Response {
    match r {
        Ok(v) => crate::json_response(StatusCode::OK, &v),
        Err(e) => {
            tracing::warn!(error = %e, "inbox");
            crate::rest_error(StatusCode::INTERNAL_SERVER_ERROR, "failed", "Could not do that right now. Try again.")
        }
    }
}

/// GET /api/v1/inbox?limit=30&xp=false: the signed in owner's messages, newest first, and how many are unread.
pub async fn http_list(h: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    let (db, w) = match who(&h) { Ok(x) => x, Err(r) => return r };
    let limit = q.get("limit").and_then(|l| l.parse().ok()).unwrap_or(30i64).clamp(1, 200);
    answer(list(db, &w, limit, q.get("xp").is_none_or(|x| x != "false")).await)
}

/// POST /api/v1/inbox/read {upTo?}: marks messages as read, up to the `atMs` of the newest one shown (default: now).
pub async fn http_read(h: HeaderMap, body: Bytes) -> Response {
    let (db, w) = match who(&h) { Ok(x) => x, Err(r) => return r };
    let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    answer(mark_read(db, &w, v["upTo"].as_f64().map_or_else(now_ms, |x| x as i64)).await.map(|_| json!({ "ok": true })))
}

/// GET /api/v1/positions/labels: the signed in owner's position labels.
pub async fn http_labels(h: HeaderMap) -> Response {
    let (db, w) = match who(&h) { Ok(x) => x, Err(r) => return r };
    answer(labels(db, &w).await)
}

/// POST /api/v1/positions/labels {chainId, positionManager, tokenId, label}: sets one label; an empty one removes it.
pub async fn http_set_label(h: HeaderMap, body: Bytes) -> Response {
    let (db, w) = match who(&h) { Ok(x) => x, Err(r) => return r };
    let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let id = v["tokenId"].as_str().map(String::from).or_else(|| v["tokenId"].as_u64().map(|n| n.to_string())).unwrap_or_default();
    match set_label(db, &w, v["chainId"].as_i64().unwrap_or(0), v["positionManager"].as_str().unwrap_or(""), &id, v["label"].as_str().unwrap_or("")).await {
        Ok(label) => crate::json_response(StatusCode::OK, &json!({ "ok": true, "label": label })),
        Err(e) => crate::rest_error(StatusCode::BAD_REQUEST, "invalid_arguments", &e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const UNI: &str = "0x03a520b32c04bf3beef7beb72e919cf822ed34f1";

    async fn tag(db: &PgPool, id: &str) -> Vec<(String, String)> {
        sqlx::query_as("SELECT pm, label FROM pos_labels WHERE address = $1 AND token_id = $2 ORDER BY pm").bind(A).bind(id).fetch_all(db).await.unwrap()
    }

    #[test]
    fn old_names_find_their_manager() {
        assert_eq!(manager(8453, "uniswap-v3"), UNI);
        assert_eq!((manager(8453, "aerodrome-cl").as_str(), manager(8453, "nothing").as_str()), ("", ""));
        assert!(manager(8453, "uniswap-v4").starts_with("0x"));
    }

    /// Real Postgres, an empty database: INBOX_TEST_DB=postgres://... cargo test old_messages -- --ignored
    #[tokio::test]
    #[ignore = "needs an empty Postgres"]
    async fn old_messages_and_labels_come_in_once() {
        let db = PgPool::connect(&std::env::var("INBOX_TEST_DB").unwrap()).await.unwrap();
        crate::rewards::init(&Some(db.clone())).await;
        init(&Some(db.clone())).await;
        let now = now_ms();
        // Before the copy: a position was rebuilt twice, one label was set, one was taken off, one message was written.
        let mut c = db.acquire().await.unwrap();
        for (from, to) in [("10", "11"), ("11", "12"), ("10", "11")] {
            carry(&mut c, A, 8453, UNI, from, to).await.unwrap();
        }
        set_label(&db, A, 8453, UNI, "20", "  mine, newer  ").await.unwrap();
        set_label(&db, A, 8453, UNI, "30", "").await.unwrap();
        add(&mut c, "tx:1", A, "Rebalanced", "A / B", "Moved.").await.unwrap();
        add(&mut c, "tx:1", A, "Rebalanced", "A / B", "Moved again.").await.unwrap();
        drop(c);
        assert_eq!(list(&db, A, 30, true).await.unwrap()["unread"], 1);
        let ev = |id: &str, kind: &str, at: i64, read: bool| { let mut e = json!({ "id": id, "address": A, "kind": kind, "label": "L", "message": id, "createdAt": at as f64 }); if read { e["readAt"] = json!(at as f64); } e };
        let t = |key: &str, label: &str| json!({ "address": A, "key": key, "tag": label, "updatedAt": 5.0 });
        let old = json!({
            "events": [ev("read", "auto", now - 9_000_000, true), ev("unread", "auto", now - 8_000_000, false), ev("xp", "xp", now - 7_000_000, false), ev("our own copy", "auto", now + 5_000, false), ev("too old", "auto", now - KEEP_MS - 1, false)],
            "tags": [t("8453:uniswap-v3:10", "76.84 when invested"), t("8453:uniswap-v3:20", "older"), t("8453:uniswap-v3:30", "taken off"), t("8453:aerodrome-cl:40", "three managers"), t("broken", "x")],
        });
        assert!(load(&db, &json!({ "events": [] })).await.is_err());
        let done = load(&db, &old).await.unwrap();
        assert_eq!((&done["messages"], &done["labels"]), (&json!(3), &json!(2)));
        assert_eq!(load(&db, &old).await.unwrap()["already"], true);
        // Even without the note that it ran, no message is doubled.
        sqlx::query("DELETE FROM inbox_meta").execute(&db).await.unwrap();
        assert_eq!(load(&db, &json!({ "events": old["events"], "tags": [] })).await.unwrap()["messages"], 0);

        let uni = |l: &str| vec![(UNI.to_string(), l.to_string())];
        assert_eq!((tag(&db, "12").await, tag(&db, "20").await), (uni("76.84 when invested"), uni("mine, newer")));
        assert_eq!(tag(&db, "40").await, [(String::new(), "three managers".to_string())]);
        let l = list(&db, A, 30, false).await.unwrap();
        let said: Vec<&str> = l["messages"].as_array().unwrap().iter().map(|m| m["message"].as_str().unwrap()).collect();
        assert_eq!((said, &l["unread"]), (vec!["Moved.", "unread", "read"], &json!(2)));

        // XP lines come from the rewards log, among the messages.
        sqlx::query("INSERT INTO rw_log (wallet, at, xp, reason) VALUES ($1, $2, 1100, 'Agent rebalanced A / B')").bind(A).bind(now + 1).execute(&db).await.unwrap();
        let l = list(&db, A, 2, true).await.unwrap();
        assert_eq!((&l["messages"].as_array().unwrap().iter().filter(|m| m["label"] == "+1,100 XP").count(), &l["unread"]), (&1, &json!(4)));
        mark_read(&db, A, i64::MAX).await.unwrap();
        mark_read(&db, A, 5).await.unwrap();
        assert_eq!(list(&db, A, 30, true).await.unwrap()["unread"], 0);

        // Afterwards: a label follows its position, one on the new id stays, removing leaves no row.
        let mut c = db.acquire().await.unwrap();
        carry(&mut c, A, 8453, "0x827922686190790B37229fd06084350E74485b72", "40", "41").await.unwrap();
        carry(&mut c, A, 8453, UNI, "12", "20").await.unwrap();
        assert_eq!(tag(&db, "41").await[0].1, "three managers");
        assert_eq!((tag(&db, "20").await, tag(&db, "12").await.len(), tag(&db, "40").await.len()), (uni("mine, newer"), 0, 0));
        assert_eq!(labels(&db, A).await.unwrap()["labels"].as_array().unwrap().len(), 2);
        assert_eq!(set_label(&db, A, 8453, UNI, "20", &"x".repeat(40)).await.unwrap().chars().count(), LABEL_MAX);
        set_label(&db, A, 8453, UNI, "20", " ").await.unwrap();
        assert!(tag(&db, "20").await.is_empty());
        for (chain, pm, id) in [(0, UNI, "1"), (1, "0x1", "1"), (1, UNI, "1x"), (1, UNI, "")] {
            assert!(set_label(&db, A, chain, pm, id, "x").await.is_err());
        }
        assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM pos_moved").fetch_one(&db).await.unwrap(), 0);
    }
}
