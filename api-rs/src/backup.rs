//! Daily backup of the account data (accounts, top-ups, usage), so a node failure on the single-instance app does
//! not lose balances.
//!
//! - Sender (the API): once a day, and at start after a day without one, exports the account tables, compresses and
//!   encrypts them (ChaCha20-Poly1305, key from BACKUP_KEY), and PUTs the file to BACKUP_URL with BACKUP_TOKEN.
//! - Receiver: the same image with BTB_MODE=backup runs only this small server (a second Flux app): it keeps the last
//!   30 files in BACKUP_DIR and hands back the newest to the token holder. It never sees the plaintext.
//! - Restore: the API loads the newest backup at start when its database is empty (accounts::import).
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

/// Sends one backup now. Ok(bytes sent).
pub async fn send(http: &reqwest::Client, db: &Option<sqlx::PgPool>) -> Result<usize, String> {
    let (url, token) = target().ok_or("BACKUP_URL and BACKUP_TOKEN are not set")?;
    let data = crate::accounts::export(db).await;
    let sealed = seal(data.to_string().as_bytes()).ok_or("BACKUP_KEY is not set (16 characters or more)")?;
    let name = format!("accounts-{}.bin", chrono::Utc::now().format("%Y%m%dT%H%M%S"));
    let r = http.put(format!("{url}/backup/{name}")).bearer_auth(&token).body(sealed.clone()).timeout(Duration::from_secs(60)).send().await.map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("backup server answered {}", r.status()));
    }
    Ok(sealed.len())
}

/// The newest backup, decrypted.
pub async fn fetch_latest(http: &reqwest::Client) -> Result<serde_json::Value, String> {
    let (url, token) = target().ok_or("BACKUP_URL and BACKUP_TOKEN are not set")?;
    let r = http.get(format!("{url}/backup/latest")).bearer_auth(&token).timeout(Duration::from_secs(60)).send().await.map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("backup server answered {}", r.status()));
    }
    let bytes = r.bytes().await.map_err(|e| e.to_string())?;
    let plain = open(&bytes).ok_or("could not decrypt the backup (wrong BACKUP_KEY?)")?;
    serde_json::from_slice(&plain).map_err(|e| e.to_string())
}

/// In the API: restore when the account store is empty, then back up daily.
pub fn start(http: reqwest::Client, db: Option<sqlx::PgPool>) {
    if target().is_none() || cipher().is_none() {
        tracing::warn!("account backups are off: set BACKUP_URL, BACKUP_TOKEN and BACKUP_KEY");
        return;
    }
    tokio::spawn(async move {
        if crate::accounts::is_empty(&db).await {
            match fetch_latest(&http).await {
                Ok(v) => match crate::accounts::import(&db, &v).await {
                    Ok(n) => tracing::warn!(accounts = n, "account store was empty: restored from the latest backup"),
                    Err(e) => tracing::error!(error = %e, "restore failed"),
                },
                Err(e) => tracing::info!(error = %e, "no backup to restore"),
            }
        }
        loop {
            match send(&http, &db).await {
                Ok(n) => tracing::info!(bytes = n, "account backup sent"),
                Err(e) => tracing::error!(error = %e, "account backup failed"),
            }
            tokio::time::sleep(Duration::from_hours(24)).await;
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
