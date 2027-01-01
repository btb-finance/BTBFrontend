//! Daily backup of what cannot be rebuilt (accounts, top-ups, usage, rewards, messages, position labels, saved chats, alerts, PSX Lens accounts), so a
//! node failure on the single-instance app does not lose it. Market data, wallet lookups and caller records are left out.
//!
//! - Sender (the API): once a day (a restart does not send another), exports those tables, compresses and
//!   encrypts them (ChaCha20-Poly1305, key from BACKUP_KEY), and PUTs the file to BACKUP_URL with BACKUP_TOKEN.
//! - Receiver: the same image with BTB_MODE=backup runs only this small server (a second Flux app): it keeps the last
//!   30 files in BACKUP_DIR and hands back the newest to the token holder. It never sees the plaintext.
//! - Restore: the API loads the newest backup at start when its database is empty. Rewards then wait for a
//!   person (rewards::restored): shares paid since the backup still look unpaid in it.
//!
//! Last resort if every copy were lost: top-ups are USDC transfers on chain and can be rebuilt from the chain.

use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, put},
    Router,
};
use chacha20poly1305::{aead::Aead, ChaCha20Poly1305, KeyInit, Nonce};
use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::time::Duration;

fn cipher() -> Option<ChaCha20Poly1305> {
    let k = std::env::var("BACKUP_KEY").ok().filter(|k| k.len() >= 16)?;
    let key = Sha256::digest(format!("btb-backup:{k}").as_bytes());
    ChaCha20Poly1305::new_from_slice(&key).ok()
}

pub fn seal(plain: &[u8]) -> Option<Vec<u8>> {
    let c = cipher()?;
    let mut gz = GzEncoder::new(Vec::new(), Compression::best());
    gz.write_all(plain).ok()?;
    let packed = gz.finish().ok()?;
    let mut nonce = [0u8; 12];
    getrandom::fill(&mut nonce).ok()?;
    let mut out = nonce.to_vec();
    out.extend(c.encrypt(Nonce::from_slice(&nonce), packed.as_slice()).ok()?);
    Some(out)
}

pub fn open(sealed: &[u8]) -> Option<Vec<u8>> {
    if sealed.len() < 13 {
        return None;
    }
    let packed = cipher()?.decrypt(Nonce::from_slice(&sealed[..12]), &sealed[12..]).ok()?;
    let mut s = Vec::new();
    GzDecoder::new(packed.as_slice()).read_to_end(&mut s).ok()?;
    Some(s)
}

fn target() -> Option<(String, String)> {
    let url = std::env::var("BACKUP_URL").ok().filter(|u| u.starts_with("http"))?;
    let token = std::env::var("BACKUP_TOKEN").ok().filter(|t| t.len() >= 16)?;
    Some((url.trim_end_matches('/').to_string(), token))
}

/// The tables kept besides the accounts, by the part of the product they belong to. The first of each says whether that
/// part is empty. Left out on purpose: sessions and sign-in codes (people sign in again), usage logs, and caches.
const GROUPS: &[&[&str]] = &[
    &["rw_users", "rw_points", "rw_awards", "rw_log", "rw_signals", "rw_epochs", "rw_results", "rw_batches", "rw_payouts", "rw_meta"],
    &["psx_users", "psx_linked_accounts", "psx_oauth_clients", "psx_api_keys", "psx_portfolios", "psx_portfolio_transactions", "psx_watchlist"],
    &["ask_chats", "ask_msgs", "ask_shares"],
    &["al_jobs", "al_txs", "al_outbox", "al_meta"],
    &["bal_accounts", "bal_log", "bal_meta"],
    &["followed_pools"],
    &["inbox_msgs", "inbox_seen", "pos_labels", "pos_moved", "inbox_meta"],
];
/// Tables whose id counts up by itself: it has to go on after the restored rows.
const COUNTED: &[&str] = &["rw_log", "rw_batches", "rw_payouts", "ask_msgs", "al_txs", "al_outbox"];
/// A table over this size is left out (and logged): the copy is built in memory.
const MAX_TABLE_BYTES: i64 = 100_000_000;

fn tables() -> Vec<&'static str> {
    GROUPS.concat()
}

async fn exists(db: &mut sqlx::PgConnection, table: &str) -> Result<bool, String> {
    sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL").bind(table).fetch_one(db).await.map_err(|e| e.to_string())
}

/// Every row of those tables as they were at one moment.
async fn export_tables(db: &sqlx::PgPool) -> Result<Value, String> {
    let e = |e: sqlx::Error| e.to_string();
    let mut tx = db.begin().await.map_err(e)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *tx).await.map_err(e)?;
    let mut out = serde_json::Map::new();
    for t in tables() {
        if !exists(&mut tx, t).await? {
            continue;
        }
        let bytes: i64 = sqlx::query_scalar("SELECT pg_total_relation_size(to_regclass($1))").bind(t).fetch_one(&mut *tx).await.map_err(e)?;
        if bytes > MAX_TABLE_BYTES {
            tracing::error!(table = t, bytes, "table too big for the backup: left out");
            continue;
        }
        let rows: Value = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT coalesce(jsonb_agg(to_jsonb(t)), '[]'::jsonb) FROM {t} t"))).fetch_one(&mut *tx).await.map_err(e)?;
        out.insert(t.to_string(), rows);
    }
    Ok(Value::Object(out))
}

/// Whether none of those parts holds anything yet.
async fn tables_empty(db: &sqlx::PgPool) -> Result<bool, String> {
    let e = |e: sqlx::Error| e.to_string();
    let mut c = db.acquire().await.map_err(e)?;
    for g in GROUPS {
        if exists(&mut c, g[0]).await? && sqlx::query_scalar::<_, bool>(sqlx::AssertSqlSafe(format!("SELECT EXISTS (SELECT 1 FROM {})", g[0]))).fetch_one(&mut *c).await.map_err(e)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Puts the rows back, all or nothing. Ok(rows).
async fn import_tables(db: &sqlx::PgPool, v: &Value) -> Result<u64, String> {
    let e = |e: sqlx::Error| e.to_string();
    let mut n = 0;
    let mut tx = db.begin().await.map_err(e)?;
    for t in tables() {
        let Some(rows) = v[t].as_array().filter(|r| !r.is_empty()) else { continue };
        if !exists(&mut tx, t).await? {
            return Err(format!("table {t} is missing"));
        }
        n += sqlx::query(sqlx::AssertSqlSafe(format!("INSERT INTO {t} SELECT * FROM jsonb_populate_recordset(NULL::{t}, $1) ON CONFLICT DO NOTHING"))).bind(Value::from(rows.clone())).execute(&mut *tx).await.map_err(e)?.rows_affected();
        if COUNTED.contains(&t) {
            sqlx::query(sqlx::AssertSqlSafe(format!("SELECT setval(pg_get_serial_sequence('{t}', 'id'), (SELECT max(id) FROM {t}))"))).execute(&mut *tx).await.map_err(e)?;
        }
    }
    tx.commit().await.map_err(e)?;
    Ok(n)
}

/// Loads the newest backup into a new, empty server. Ok(false) when there is none yet.
async fn restore(http: &reqwest::Client, db: &Option<sqlx::PgPool>) -> Result<bool, String> {
    let Some(v) = fetch_latest(http).await? else { return Ok(false) };
    let accounts = crate::accounts::import(db, &v).await?;
    let mut rows = 0;
    if let Some(db) = db {
        rows = import_tables(db, &v["tables"]).await?;
        if v["tables"]["rw_users"].as_array().is_some_and(|a| !a.is_empty()) {
            crate::rewards::restored(db).await?;
        }
        crate::autolp::reload_live(db).await;
        crate::btbbal::reload_live(db).await;
    }
    crate::alerts::import(&v["alerts"]);
    crate::webhooks::import(&v["webhooks"]);
    tracing::warn!(accounts, rows, "the database was empty: restored from the latest backup");
    Ok(true)
}

/// Sends one backup now. Ok(bytes sent).
pub async fn send(http: &reqwest::Client, db: &Option<sqlx::PgPool>) -> Result<usize, String> {
    let (url, token) = target().ok_or("BACKUP_URL and BACKUP_TOKEN are not set")?;
    let mut data = crate::accounts::export(db).await?;
    if let Some(db) = db {
        data["tables"] = export_tables(db).await?;
    }
    data["alerts"] = crate::alerts::export();
    data["webhooks"] = crate::webhooks::export();
    // An empty backup would become the newest one, the one a restore reads.
    let some = |v: &Value| v.as_array().is_some_and(|a| !a.is_empty());
    if !some(&data["accounts"]) && !some(&data["alerts"]) && !GROUPS.iter().any(|g| some(&data["tables"][g[0]])) {
        return Err("there is nothing to back up".into());
    }
    let sealed = seal(data.to_string().as_bytes()).ok_or("BACKUP_KEY is not set (16 characters or more)")?;
    let name = format!("accounts-{}.bin", chrono::Utc::now().format("%Y%m%dT%H%M%S"));
    let r = http.put(format!("{url}/backup/{name}")).bearer_auth(&token).body(sealed.clone()).timeout(Duration::from_secs(60)).send().await.map_err(|e| e.without_url().to_string())?;
    if !r.status().is_success() {
        return Err(format!("backup server answered {}", r.status()));
    }
    Ok(sealed.len())
}

/// The newest backup, decrypted; None when the backup server has none.
async fn fetch_latest(http: &reqwest::Client) -> Result<Option<Value>, String> {
    let (url, token) = target().ok_or("BACKUP_URL and BACKUP_TOKEN are not set")?;
    let r = http.get(format!("{url}/backup/latest")).bearer_auth(&token).timeout(Duration::from_secs(60)).send().await.map_err(|e| e.without_url().to_string())?;
    if r.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !r.status().is_success() {
        return Err(format!("backup server answered {}", r.status()));
    }
    let bytes = r.bytes().await.map_err(|e| e.to_string())?;
    let plain = open(&bytes).ok_or("could not decrypt the backup (wrong BACKUP_KEY?)")?;
    serde_json::from_slice(&plain).map(Some).map_err(|e| e.to_string())
}

const LAST_SENT: &str = "backup-sent";
const DAY: i64 = 86_400;

/// How long until the next backup is due, from the time (unix seconds) of the last one.
fn until_next(last: Option<i64>, now: i64) -> Duration {
    let left = last.map_or(0, |t| (t + DAY - now).clamp(0, DAY));
    Duration::from_secs(left as u64)
}

/// In the API: restore when the account store is empty, then back up daily.
pub fn start(http: reqwest::Client, db: Option<sqlx::PgPool>) {
    if target().is_none() || cipher().is_none() {
        tracing::warn!("account backups are off: set BACKUP_URL, BACKUP_TOKEN and BACKUP_KEY");
        return;
    }
    tokio::spawn(async move {
        // Nothing is sent before a needed restore worked: a copy of the empty server would become the newest one.
        loop {
            let empty = crate::accounts::is_empty(&db).await
                && match &db {
                    Some(db) => match tables_empty(db).await {
                        Ok(x) => x,
                        Err(e) => {
                            tracing::error!(error = %e, "could not see whether a restore is needed; trying again in a minute");
                            tokio::time::sleep(Duration::from_secs(60)).await;
                            continue;
                        }
                    },
                    None => true,
                };
            if !empty {
                break;
            }
            match restore(&http, &db).await {
                Ok(_) => break,
                Err(e) => tracing::error!(error = %e, "restore failed; trying again in a minute"),
            }
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
        // The receiver keeps 30 files: without the saved time, a day of restarts would push out a month of backups.
        let mut wait = until_next(crate::persist::load(LAST_SENT), chrono::Utc::now().timestamp());
        loop {
            tokio::time::sleep(wait).await;
            wait = match send(&http, &db).await {
                Ok(n) => {
                    tracing::info!(bytes = n, "account backup sent");
                    crate::persist::save(LAST_SENT, &chrono::Utc::now().timestamp());
                    Duration::from_secs(DAY as u64)
                }
                Err(e) => {
                    tracing::error!(error = %e, "account backup failed; trying again in an hour");
                    Duration::from_secs(3600)
                }
            };
        }
    });
}

// ---- the receiver (BTB_MODE=backup) ----

#[derive(Clone)]
struct Recv {
    dir: std::path::PathBuf,
    token: String,
}

fn authorized(h: &HeaderMap, token: &str) -> bool {
    let got = h.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
    !token.is_empty() && got.len() == token.len() && got.bytes().zip(token.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

fn files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut v: Vec<std::path::PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "bin")).collect();
    v.sort();
    v
}

async fn put_backup(State(s): State<Recv>, h: HeaderMap, Path(name): Path<String>, body: Bytes) -> Response {
    if !authorized(&h, &s.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !name.starts_with("accounts-") || !name.ends_with(".bin") || name.contains('/') || name.contains("..") || body.len() > 200_000_000 {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if std::fs::write(s.dir.join(&name), &body).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let all = files(&s.dir);
    for old in all.iter().take(all.len().saturating_sub(30)) {
        let _ = std::fs::remove_file(old);
    }
    (StatusCode::OK, format!("kept {name}")).into_response()
}

async fn latest(State(s): State<Recv>, h: HeaderMap) -> Response {
    if !authorized(&h, &s.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match files(&s.dir).last().and_then(|p| std::fs::read(p).ok()) {
        Some(b) => (StatusCode::OK, [("content-type", "application/octet-stream")], b).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn health(State(s): State<Recv>) -> Response {
    let all = files(&s.dir);
    (StatusCode::OK, [("content-type", "application/json")], serde_json::json!({ "mode": "backup", "files": all.len(), "newest": all.last().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()) }).to_string()).into_response()
}

/// Runs only the backup receiver.
pub async fn serve_receiver(port: u16) {
    let dir = std::path::PathBuf::from(std::env::var("BACKUP_DIR").unwrap_or_else(|_| "/data/backups".into()));
    let _ = std::fs::create_dir_all(&dir);
    let token = std::env::var("BACKUP_TOKEN").unwrap_or_default();
    if token.len() < 16 {
        eprintln!("BACKUP_TOKEN must be set (16 characters or more)");
    }
    let app = Router::new().route("/backup/latest", get(latest)).route("/backup/{name}", put(put_backup)).route("/health", get(health)).route("/", get(health)).with_state(Recv { dir, token });
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await.expect("bind");
    tracing::info!(port, "backup receiver listening");
    axum::serve(listener, app).await.expect("serve");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_restart_does_not_send_another_backup() {
        assert_eq!(until_next(None, 1_000_000), Duration::ZERO);
        assert_eq!(until_next(Some(1_000_000 - 3600), 1_000_000), Duration::from_secs(23 * 3600));
        assert_eq!(until_next(Some(1_000_000 - 2 * DAY), 1_000_000), Duration::ZERO);
        assert_eq!(until_next(Some(9_000_000), 1_000_000), Duration::from_secs(DAY as u64));
    }

    /// Real Postgres, an empty database: REWARDS_TEST_DB=postgres://... cargo test backup_tables -- --ignored
    #[tokio::test]
    #[ignore]
    async fn backup_tables_come_back() {
        let db = sqlx::PgPool::connect(&std::env::var("REWARDS_TEST_DB").unwrap()).await.unwrap();
        crate::rewards::init(&Some(db.clone())).await;
        crate::psx::accounts::init(&db).await;
        crate::web::ask::store::init(&Some(db.clone())).await;
        crate::autolp::init(&Some(db.clone())).await;
        crate::btbbal::init(&Some(db.clone())).await;
        crate::inbox::init(&Some(db.clone())).await;
        assert!(tables_empty(&db).await.unwrap());
        for q in [
            "INSERT INTO rw_users (wallet, joined_at, points) VALUES ('0xa', 1, 12.5)",
            "INSERT INTO rw_meta VALUES ('live', 'true')",
            "INSERT INTO rw_payouts (epoch, wallet, amount_raw, state, created_at) VALUES (1, '0xa', '5000000000000000000000', 'queued', 1)",
            "INSERT INTO psx_oauth_clients (client_id, client_name, redirect_uris, created_at) VALUES ('c', 'App', '{https://a,https://b}', 'now')",
            "INSERT INTO ask_chats VALUES ('c1', 'w:0xa', 'It''s a chat', 1, 1)",
            "INSERT INTO al_jobs (id, address, wallet, chain, pm, token_id, label, interval_min, active, status, next_check_at, created_at, updated_at) VALUES ('j', '0xa', '0xb', 8453, '0xc', '7', 'A / B', 60, true, 'watching', 1, 1, 1)",
            "INSERT INTO al_txs (job_id, chain, kind, nonce, tx_hash, raw_tx, meta, state, created_at, last_sent_at) VALUES ('j', 8453, 'rebalance', 1, '0xh', '0x', '{}', 'sent', 1, 1)",
            "INSERT INTO bal_accounts (address, btb, free_used, updated_at) VALUES ('0xa', 12.25, 3, 1)",
            "INSERT INTO bal_log (ref, address, kind, btb, created_at) VALUES ('pay:1:0x', '0xa', 'payment', 12.25, 1)",
            "INSERT INTO inbox_msgs VALUES ('tx:0xh', '0xa', 'auto', 'Rebalanced', 'A / B', 'Moved. 3,333 BTB used.', 5)",
            "INSERT INTO inbox_seen VALUES ('0xa', 5)",
            "INSERT INTO pos_labels VALUES ('0xa', 8453, '0xc', '7', '76.84 when invested', 5)",
            "INSERT INTO inbox_meta VALUES ('copied', '{\"at\": 1}')",
            "INSERT INTO ask_msgs (chat_id, role, content, steps, created) VALUES ('c1', 'user', 'hi', '[1]', 1)",
        ] {
            sqlx::query(q).execute(&db).await.unwrap();
        }
        let saved: Value = serde_json::from_str(&export_tables(&db).await.unwrap().to_string()).unwrap();
        for t in tables() {
            sqlx::query(sqlx::AssertSqlSafe(format!("TRUNCATE {t} RESTART IDENTITY"))).execute(&db).await.unwrap();
        }
        assert_eq!(import_tables(&db, &saved).await.unwrap(), 14);
        assert_eq!(export_tables(&db).await.unwrap(), saved);
        assert!(!tables_empty(&db).await.unwrap());
        let id: i64 = sqlx::query_scalar("INSERT INTO rw_payouts (epoch, wallet, amount_raw, state, created_at) VALUES (2, '0xa', '1', 'queued', 1) RETURNING id").fetch_one(&db).await.unwrap();
        assert_eq!(id, 2);
        // Payouts wait for a person after a restore.
        crate::rewards::restored(&db).await.unwrap();
        assert!(crate::rewards::health().await["hold"]["why"].is_string());
    }
}
