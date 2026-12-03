//! Accounts for the data API, keyed by wallet: sign in by signing a message (no transaction, no gas), one API key,
//! a prepaid USD balance topped up with USDC, and usage. Paid calls with the key draw the balance down; with no
//! balance left the key still works at the free rate limit.
//!
//! Storage: Postgres when DATABASE_URL is set; otherwise a local file (BTB_DATA_DIR, default the system temp dir) for
//! development. Top-ups are refused on the file store unless BTB_ALLOW_FILE_TOPUPS=1, so real money is never kept
//! where a redeploy could lose it.
//!
//! Keys are stored only as a SHA-256 hash: the full key is shown once, when it is made.

use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::postgres::PgPool;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

pub const PAY_TO: &str = "0xfed2Ff614E0289D41937139730B49Ee158D02299";
/// (chain id, name, USDC address) accepted for top-ups.
pub const TOPUP_CHAINS: &[(i64, &str, &str)] = &[
    (8453, "Base", "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913"),
    (42161, "Arbitrum", "0xaf88d065e77c8cC2239327C5EDb3A432268e5831"),
    (137, "Polygon", "0x3c499c542cEF5E3811e1192ce70d8cC03d5c3359"),
    (1, "Ethereum", "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48"),
];

#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Account {
    pub wallet: String,
    pub key_hash: Option<String>,
    pub key_prefix: Option<String>,
    /// Prepaid balance in micro USD (1 USDC = 1,000,000).
    pub balance: i64,
    pub created: i64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Topup {
    pub tx: String,
    pub chain: i64,
    pub wallet: String,
    pub amount: i64,
    pub at: i64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Use {
    pub wallet: String,
    pub tool: String,
    pub cost: i64,
    pub at: i64,
}

#[derive(Default, Serialize, Deserialize)]
struct FileState {
    accounts: HashMap<String, Account>,
    topups: Vec<Topup>,
    usage: Vec<Use>,
}

static FILE: LazyLock<Mutex<Option<FileState>>> = LazyLock::new(Default::default);

fn file_path() -> std::path::PathBuf {
    std::env::var("BTB_DATA_DIR").map(std::path::PathBuf::from).unwrap_or_else(|_| std::env::temp_dir()).join("btb-accounts.json")
}
fn with_file<T>(f: impl FnOnce(&mut FileState) -> T) -> T {
    let mut g = FILE.lock().unwrap();
    if g.is_none() {
        *g = Some(std::fs::read_to_string(file_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default());
    }
    let st = g.as_mut().unwrap();
    let out = f(st);
    if st.usage.len() > 50_000 {
        let n = st.usage.len() - 50_000;
        st.usage.drain(..n);
    }
    let _ = std::fs::write(file_path(), serde_json::to_string(st).unwrap_or_default());
    out
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS api_accounts (wallet text PRIMARY KEY, key_hash text UNIQUE, key_prefix text, balance bigint NOT NULL DEFAULT 0, created bigint NOT NULL);
CREATE TABLE IF NOT EXISTS api_topups (tx text PRIMARY KEY, chain bigint NOT NULL, wallet text NOT NULL, amount bigint NOT NULL, at bigint NOT NULL);
CREATE TABLE IF NOT EXISTS api_usage (id bigserial PRIMARY KEY, wallet text NOT NULL, tool text NOT NULL, cost bigint NOT NULL, at bigint NOT NULL);
CREATE INDEX IF NOT EXISTS api_usage_wallet ON api_usage (wallet, at DESC)
"#;

pub async fn init(db: &Option<PgPool>) {
    if let Some(db) = db {
        for stmt in SCHEMA.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            if let Err(e) = sqlx::query(stmt).execute(db).await {
                tracing::warn!(error = %e, "accounts schema");
            }
        }
        // Metered calls are written in batches: one UPDATE per wallet and one INSERT for all calls, every 3 seconds.
        let db = db.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(3)).await;
                flush(&db).await;
            }
        });
    }
}

// ---- metering in memory (Postgres mode) ----
//
// A paid call must not wait on the database: keys are looked up once a minute, charges are taken from an in-memory
// ledger against the balance last read, and the ledger is written to Postgres every 3 seconds. This server is the only
// writer of balances (one instance), so a balance never goes below zero. A crash loses at most 3 seconds of usage
// rows and charges, never a top-up (those are written at once).

#[derive(Default)]
struct Pending {
    spent: i64,
    uses: Vec<(String, i64, i64)>,
}

static PENDING: LazyLock<Mutex<HashMap<String, Pending>>> = LazyLock::new(Default::default);
/// Key hash to (when read, the account or None for an unknown key). The balance is the database's at that time.
static KEYS: LazyLock<Mutex<HashMap<String, (Instant, Option<Account>)>>> = LazyLock::new(Default::default);
const KEY_TTL: Duration = Duration::from_secs(60);

fn pending_spent(wallet: &str) -> i64 {
    PENDING.lock().map(|p| p.get(wallet).map(|x| x.spent).unwrap_or(0)).unwrap_or(0)
}

/// Drops cached key lookups for a wallet (after a top-up or a new key), so the next call reads the database.
fn forget_wallet(wallet: &str) {
    if let Ok(mut k) = KEYS.lock() {
        k.retain(|_, (_, a)| a.as_ref().is_none_or(|a| a.wallet != wallet));
    }
}

/// The balance last read from the database for a wallet, from the key cache, else read now.
async fn base_balance(db: &PgPool, wallet: &str) -> i64 {
    let cached = KEYS.lock().ok().and_then(|k| k.values().find_map(|(at, a)| a.as_ref().filter(|a| a.wallet == wallet && at.elapsed() < KEY_TTL).map(|a| a.balance)));
    match cached {
        Some(b) => b,
        None => sqlx::query_scalar::<_, i64>("SELECT balance FROM api_accounts WHERE wallet = $1").bind(wallet).fetch_optional(db).await.ok().flatten().unwrap_or(0),
    }
}

/// Writes the ledger to Postgres. On a failure the ledger is kept for the next round.
async fn flush(db: &PgPool) {
    let batch: HashMap<String, Pending> = match PENDING.lock() {
        Ok(mut p) if !p.is_empty() => std::mem::take(&mut *p),
        _ => return,
    };
    let (mut ws, mut ts, mut cs, mut ats) = (vec![], vec![], vec![], vec![]);
    for (w, p) in &batch {
        for (t, c, at) in &p.uses {
            ws.push(w.clone());
            ts.push(t.clone());
            cs.push(*c);
            ats.push(*at);
        }
    }
    let write = async {
        let mut tx = db.begin().await?;
        for (w, p) in batch.iter().filter(|(_, p)| p.spent > 0) {
            sqlx::query("UPDATE api_accounts SET balance = balance - $2 WHERE wallet = $1").bind(w).bind(p.spent).execute(&mut *tx).await?;
        }
        sqlx::query("INSERT INTO api_usage (wallet, tool, cost, at) SELECT * FROM UNNEST($1::text[], $2::text[], $3::bigint[], $4::bigint[])").bind(&ws).bind(&ts).bind(&cs).bind(&ats).execute(&mut *tx).await?;
        tx.commit().await
    };
    match write.await {
        Ok(()) => {
            // The cached balances now include what was just written.
            if let Ok(mut k) = KEYS.lock() {
                for (_, a) in k.values_mut() {
                    if let Some(a) = a.as_mut() && let Some(p) = batch.get(&a.wallet) {
                        a.balance -= p.spent;
                    }
                }
            }
        }
        Err(e) => {
            tracing::warn!(error = %e, calls = ws.len(), "usage flush failed; kept for the next round");
            if let Ok(mut p) = PENDING.lock() {
                for (w, b) in batch {
                    let e = p.entry(w).or_default();
                    e.spent += b.spent;
                    e.uses.extend(b.uses);
                }
            }
        }
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}
fn hash(key: &str) -> String {
    Sha256::digest(key.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn durable(db: &Option<PgPool>) -> bool {
    db.is_some() || std::env::var("BTB_ALLOW_FILE_TOPUPS").is_ok_and(|v| v == "1")
}

pub async fn get(db: &Option<PgPool>, wallet: &str) -> Account {
    let w = wallet.to_lowercase();
    match db {
        Some(db) => {
            let _ = sqlx::query("INSERT INTO api_accounts (wallet, created) VALUES ($1, $2) ON CONFLICT DO NOTHING").bind(&w).bind(now()).execute(db).await;
            let row: Option<(String, Option<String>, Option<String>, i64, i64)> = sqlx::query_as("SELECT wallet, key_hash, key_prefix, balance, created FROM api_accounts WHERE wallet = $1").bind(&w).fetch_optional(db).await.ok().flatten();
            let spent = pending_spent(&w);
            row.map(|(wallet, key_hash, key_prefix, balance, created)| Account { wallet, key_hash, key_prefix, balance: balance - spent, created }).unwrap_or(Account { wallet: w, ..Default::default() })
        }
        None => with_file(|st| st.accounts.entry(w.clone()).or_insert_with(|| Account { wallet: w.clone(), created: now(), ..Default::default() }).clone()),
    }
}

/// A new key for the wallet (the old one stops working). The full key is returned only here.
pub async fn new_key(db: &Option<PgPool>, wallet: &str) -> String {
    let mut raw = [0u8; 24];
    getrandom::fill(&mut raw).expect("random");
    let key = format!("btb_{}", raw.iter().map(|b| format!("{b:02x}")).collect::<String>());
    let (h, prefix, w) = (hash(&key), key[..12].to_string(), wallet.to_lowercase());
    get(db, &w).await;
    match db {
        Some(db) => {
            let _ = sqlx::query("UPDATE api_accounts SET key_hash = $2, key_prefix = $3 WHERE wallet = $1").bind(&w).bind(&h).bind(&prefix).execute(db).await;
            forget_wallet(&w);
            if let Ok(mut k) = KEYS.lock() {
                k.remove(&h);
            }
        }
        None => with_file(|st| {
            if let Some(a) = st.accounts.get_mut(&w) {
                a.key_hash = Some(h);
                a.key_prefix = Some(prefix);
            }
        }),
    }
    key
}

pub async fn by_key(db: &Option<PgPool>, key: &str) -> Option<Account> {
    let h = hash(key.trim());
    match db {
        Some(db) => {
            let hit = KEYS.lock().ok().and_then(|k| k.get(&h).filter(|(at, _)| at.elapsed() < KEY_TTL).map(|(_, a)| a.clone()));
            let acct = match hit {
                Some(a) => a,
                None => {
                    let row: Option<(String, Option<String>, Option<String>, i64, i64)> = sqlx::query_as("SELECT wallet, key_hash, key_prefix, balance, created FROM api_accounts WHERE key_hash = $1").bind(&h).fetch_optional(db).await.ok().flatten();
                    let a = row.map(|(wallet, key_hash, key_prefix, balance, created)| Account { wallet, key_hash, key_prefix, balance, created });
                    if let Ok(mut k) = KEYS.lock() {
                        if k.len() > 100_000 {
                            k.clear();
                        }
                        k.insert(h.clone(), (Instant::now(), a.clone()));
                    }
                    a
                }
            };
            // What the ledger has not written yet is already spent.
            acct.map(|mut a| {
                a.balance -= pending_spent(&a.wallet);
                a
            })
        }
        None => with_file(|st| st.accounts.values().find(|a| a.key_hash.as_deref() == Some(h.as_str())).cloned()),
    }
}

/// Takes `cost` from the balance when it covers it; records the call either way (cost 0 when free).
pub async fn charge(db: &Option<PgPool>, wallet: &str, tool: &str, cost: i64) -> bool {
    let w = wallet.to_lowercase();
    match db {
        Some(db) => {
            let base = if cost > 0 { base_balance(db, &w).await } else { 0 };
            let Ok(mut p) = PENDING.lock() else { return false };
            let e = p.entry(w).or_default();
            let paid = cost > 0 && base - e.spent >= cost;
            if paid {
                e.spent += cost;
            }
            e.uses.push((tool.to_string(), if paid { cost } else { 0 }, now()));
            paid
        }
        None => with_file(|st| {
            let paid = cost > 0 && st.accounts.get_mut(&w).is_some_and(|a| {
                if a.balance >= cost {
                    a.balance -= cost;
                    true
                } else {
                    false
                }
            });
            st.usage.push(Use { wallet: w.clone(), tool: tool.into(), cost: if paid { cost } else { 0 }, at: now() });
            paid
        }),
    }
}

pub async fn usage(db: &Option<PgPool>, wallet: &str, limit: i64) -> Vec<Use> {
    let w = wallet.to_lowercase();
    match db {
        Some(db) => sqlx::query_as::<_, (String, String, i64, i64)>("SELECT wallet, tool, cost, at FROM api_usage WHERE wallet = $1 ORDER BY at DESC LIMIT $2").bind(&w).bind(limit).fetch_all(db).await.unwrap_or_default().into_iter().map(|(wallet, tool, cost, at)| Use { wallet, tool, cost, at }).collect(),
        None => with_file(|st| st.usage.iter().rev().filter(|u| u.wallet == w).take(limit as usize).cloned().collect()),
    }
}

pub async fn topups(db: &Option<PgPool>, wallet: &str) -> Vec<Topup> {
    let w = wallet.to_lowercase();
    match db {
        Some(db) => sqlx::query_as::<_, (String, i64, String, i64, i64)>("SELECT tx, chain, wallet, amount, at FROM api_topups WHERE wallet = $1 ORDER BY at DESC LIMIT 50").bind(&w).fetch_all(db).await.unwrap_or_default().into_iter().map(|(tx, chain, wallet, amount, at)| Topup { tx, chain, wallet, amount, at }).collect(),
        None => with_file(|st| st.topups.iter().rev().filter(|t| t.wallet == w).cloned().collect()),
    }
}

/// Credits a USDC transfer from the wallet to BTB once: checked on chain (confirmed, the USDC contract, from this
/// wallet, to BTB's address), and never twice for the same transaction.
pub async fn topup(http: &reqwest::Client, db: &Option<PgPool>, wallet: &str, chain: i64, tx: &str) -> Result<i64, String> {
    if !durable(db) {
        return Err("Top-ups are not open yet on this server (they need the database). Pay per call with x402 meanwhile.".into());
    }
    let (_, _, usdc) = TOPUP_CHAINS.iter().find(|c| c.0 == chain).ok_or("Top-ups take USDC on Base, Arbitrum, Polygon or Ethereum.")?;
    let tx = tx.trim().to_lowercase();
    if !(tx.len() == 66 && tx.starts_with("0x")) {
        return Err("That is not a transaction hash.".into());
    }
    let seen = match db {
        Some(db) => sqlx::query_scalar::<_, i64>("SELECT count(*) FROM api_topups WHERE tx = $1").bind(&tx).fetch_one(db).await.unwrap_or(1) > 0,
        None => with_file(|st| st.topups.iter().any(|t| t.tx == tx)),
    };
    if seen {
        return Err("This transaction was already credited.".into());
    }
    let r = crate::rpcpool::post(http, chain, &json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getTransactionReceipt", "params": [tx] }), Duration::from_secs(15)).await?;
    let rc = &r["result"];
    if rc.is_null() {
        return Err("Not confirmed yet: try again in a few seconds.".into());
    }
    if rc["status"].as_str() != Some("0x1") {
        return Err("That transaction failed on chain.".into());
    }
    const TRANSFER: &str = "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";
    let topic_addr = |a: &str| format!("0x{:0>64}", a.trim_start_matches("0x").to_lowercase());
    let mut amount: i64 = 0;
    for log in rc["logs"].as_array().into_iter().flatten() {
        let t = log["topics"].as_array().cloned().unwrap_or_default();
        if log["address"].as_str().map(str::to_lowercase) == Some(usdc.to_lowercase()) && t.len() == 3 && t[0] == TRANSFER && t[1].as_str() == Some(topic_addr(wallet).as_str()) && t[2].as_str() == Some(topic_addr(PAY_TO).as_str()) {
            amount += i64::from_str_radix(log["data"].as_str().unwrap_or("0x0").trim_start_matches("0x").trim_start_matches('0').chars().take(15).collect::<String>().as_str(), 16).unwrap_or(0);
        }
    }
    if amount <= 0 {
        return Err(format!("No USDC transfer from {wallet} to BTB ({PAY_TO}) in that transaction."));
    }
    let w = wallet.to_lowercase();
    get(db, &w).await;
    match db {
        Some(db) => {
            let mut t = db.begin().await.map_err(|e| e.to_string())?;
            sqlx::query("INSERT INTO api_topups (tx, chain, wallet, amount, at) VALUES ($1, $2, $3, $4, $5)").bind(&tx).bind(chain).bind(&w).bind(amount).bind(now()).execute(&mut *t).await.map_err(|_| "This transaction was already credited.".to_string())?;
            sqlx::query("UPDATE api_accounts SET balance = balance + $2 WHERE wallet = $1").bind(&w).bind(amount).execute(&mut *t).await.map_err(|e| e.to_string())?;
            t.commit().await.map_err(|e| e.to_string())?;
            forget_wallet(&w);
        }
        None => with_file(|st| {
            st.topups.push(Topup { tx: tx.clone(), chain, wallet: w.clone(), amount, at: now() });
            if let Some(a) = st.accounts.get_mut(&w) {
                a.balance += amount;
            }
        }),
    }
    Ok(amount)
}

// ---- sign in with a wallet ----

static NONCES: LazyLock<Mutex<HashMap<String, (String, Instant)>>> = LazyLock::new(Default::default);

/// The message to sign, with a one-time nonce valid ten minutes.
pub fn message(wallet: &str, host: &str) -> String {
    let mut raw = [0u8; 12];
    getrandom::fill(&mut raw).expect("random");
    let nonce: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let msg = format!("{host} wants you to sign in to BTB Data with your wallet:\n{wallet}\n\nThis only proves you own this wallet. It is not a transaction and costs nothing.\n\nNonce: {nonce}\nIssued At: {}", chrono::Utc::now().to_rfc3339());
    let mut m = NONCES.lock().unwrap();
    m.retain(|_, (_, at)| at.elapsed() < Duration::from_mins(10));
    m.insert(wallet.to_lowercase(), (msg.clone(), Instant::now()));
    msg
}

/// Checks the signature over the message given out for this wallet; on success, a session token for a cookie.
pub fn verify(wallet: &str, signature: &str) -> Result<String, String> {
    let w = wallet.to_lowercase();
    let (msg, _) = NONCES.lock().unwrap().remove(&w).filter(|(_, at)| at.elapsed() < Duration::from_mins(10)).ok_or("The sign-in message expired: try again.")?;
    let sig: alloy_primitives::Signature = signature.trim().parse().map_err(|_| "Not a valid signature.")?;
    let addr = sig.recover_address_from_msg(msg.as_bytes()).map_err(|_| "Could not read the signature.")?;
    if addr.to_string().to_lowercase() != w {
        return Err("The signature is from another wallet.".into());
    }
    Ok(session_token(&w))
}

fn secret() -> Vec<u8> {
    let s = std::env::var("SESSION_SECRET").or_else(|_| std::env::var("SIGN_LINK_SECRET")).or_else(|_| std::env::var("BTB_API_SECRET")).unwrap_or_default();
    Sha256::digest(format!("btb-session:{s}").as_bytes()).to_vec()
}

fn session_token(wallet: &str) -> String {
    let exp = now() + 30 * 86_400;
    let body = format!("{wallet}.{exp}");
    let mut m = <Hmac<Sha256>>::new_from_slice(&secret()).expect("hmac");
    m.update(body.as_bytes());
    let sig: String = m.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect();
    format!("{body}.{sig}")
}

/// The wallet a session cookie belongs to, when it is genuine and not expired.
pub fn session_wallet(h: &axum::http::HeaderMap) -> Option<String> {
    let cookie = h.get("cookie")?.to_str().ok()?;
    let tok = cookie.split(';').map(str::trim).find_map(|c| c.strip_prefix("btb_session="))?;
    let mut parts = tok.rsplitn(2, '.');
    let (sig, body) = (parts.next()?, parts.next()?);
    let (wallet, exp) = body.split_once('.')?;
    if exp.parse::<i64>().ok()? < now() || secret().is_empty() {
        return None;
    }
    let mut m = <Hmac<Sha256>>::new_from_slice(&secret()).ok()?;
    m.update(body.as_bytes());
    let want: String = m.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect();
    (want == sig).then(|| wallet.to_string())
}

pub fn account_json(a: &Account) -> Value {
    json!({ "wallet": a.wallet, "balanceUsd": a.balance as f64 / 1e6, "keyPrefix": a.key_prefix, "hasKey": a.key_hash.is_some() })
}

pub async fn get_by_key(app: &crate::App, key: &str) -> Option<Account> {
    by_key(&app.index.db, key).await
}

// ---- HTTP: sign in, account, key, top-up ----

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};

fn reply(code: StatusCode, v: Value) -> Response {
    (code, [("content-type", "application/json"), ("cache-control", "no-store")], v.to_string()).into_response()
}
fn err(code: StatusCode, msg: &str) -> Response {
    reply(code, json!({ "error": msg }))
}
fn is_evm(w: &str) -> bool {
    w.len() == 42 && w.starts_with("0x") && w[2..].chars().all(|c| c.is_ascii_hexdigit())
}

/// GET /api/v1/auth/message?wallet=0x...: the message to sign.
pub async fn http_message(h: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    let w = q.get("wallet").map(|s| s.trim().to_string()).unwrap_or_default();
    if !is_evm(&w) {
        return err(StatusCode::BAD_REQUEST, "wallet must be a 0x address");
    }
    let host = h.get("host").and_then(|v| v.to_str().ok()).unwrap_or("btb.finance").to_string();
    reply(StatusCode::OK, json!({ "message": message(&w, &host) }))
}

/// POST /api/v1/auth/verify {wallet, signature}: sets the session cookie.
pub async fn http_verify(h: HeaderMap, body: axum::body::Bytes) -> Response {
    let v: Value = serde_json::from_slice(&body).unwrap_or_default();
    let (w, sig) = (v["wallet"].as_str().unwrap_or(""), v["signature"].as_str().unwrap_or(""));
    match verify(w, sig) {
        Ok(tok) => {
            let secure = crate::base_url(&h).starts_with("https://");
            let cookie = format!("btb_session={tok}; Path=/; Max-Age=2592000; HttpOnly; SameSite=Lax{}", if secure { "; Secure" } else { "" });
            let mut r = reply(StatusCode::OK, json!({ "ok": true, "wallet": w.to_lowercase() }));
            if let Ok(c) = cookie.parse() {
                r.headers_mut().insert("set-cookie", c);
            }
            r
        }
        Err(e) => err(StatusCode::UNAUTHORIZED, &e),
    }
}

pub async fn http_logout() -> Response {
    let mut r = reply(StatusCode::OK, json!({ "ok": true }));
    if let Ok(c) = "btb_session=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax".parse() {
        r.headers_mut().insert("set-cookie", c);
    }
    r
}

/// GET /api/v1/account: the signed-in wallet's account, recent usage and top-ups.
pub async fn http_account(State(app): State<crate::App>, h: HeaderMap) -> Response {
    let Some(w) = session_wallet(&h) else { return err(StatusCode::UNAUTHORIZED, "Sign in first.") };
    let db = &app.index.db;
    let (a, u, t) = (get(db, &w).await, usage(db, &w, 50).await, topups(db, &w).await);
    let day = now() - 86_400;
    let spent: i64 = u.iter().filter(|x| x.at >= day).map(|x| x.cost).sum();
    reply(StatusCode::OK, json!({
        "account": account_json(&a),
        "last24h": { "calls": u.iter().filter(|x| x.at >= day).count(), "spentUsd": spent as f64 / 1e6 },
        "usage": u.iter().map(|x| json!({ "tool": x.tool, "costUsd": x.cost as f64 / 1e6, "at": x.at })).collect::<Vec<_>>(),
        "topups": t.iter().map(|x| json!({ "tx": x.tx, "chainId": x.chain, "usd": x.amount as f64 / 1e6, "at": x.at })).collect::<Vec<_>>(),
        "topup": { "open": durable(db), "payTo": PAY_TO, "chains": TOPUP_CHAINS.iter().map(|(id, n, a)| json!({ "chainId": id, "chain": n, "usdc": a })).collect::<Vec<_>>() },
    }))
}

/// POST /api/v1/account/key: a new key, shown once.
pub async fn http_new_key(State(app): State<crate::App>, h: HeaderMap) -> Response {
    let Some(w) = session_wallet(&h) else { return err(StatusCode::UNAUTHORIZED, "Sign in first.") };
    let key = new_key(&app.index.db, &w).await;
    reply(StatusCode::OK, json!({ "key": key, "note": "Copy it now: it is not shown again. Making a new key stops the old one." }))
}

/// POST /api/v1/account/topup {chainId, tx}: credits a confirmed USDC transfer to BTB.
pub async fn http_topup(State(app): State<crate::App>, h: HeaderMap, body: axum::body::Bytes) -> Response {
    let Some(w) = session_wallet(&h) else { return err(StatusCode::UNAUTHORIZED, "Sign in first.") };
    let v: Value = serde_json::from_slice(&body).unwrap_or_default();
    let chain = v["chainId"].as_i64().unwrap_or(0);
    match topup(&app.http, &app.index.db, &w, chain, v["tx"].as_str().unwrap_or("")).await {
        Ok(amount) => reply(StatusCode::OK, json!({ "ok": true, "creditedUsd": amount as f64 / 1e6 })),
        Err(e) => err(StatusCode::BAD_REQUEST, &e),
    }
}

#[cfg(test)]
mod tests {
    use alloy_primitives::{eip191_hash_message, keccak256, Address};
    use k256::ecdsa::SigningKey;

    #[test]
    fn wallet_sign_in() {
        let key = SigningKey::from_slice(&[7u8; 32]).unwrap();
        let point = key.verifying_key().to_encoded_point(false);
        let wallet = Address::from_slice(&keccak256(&point.as_bytes()[1..])[12..]).to_string();
        let msg = super::message(&wallet, "localhost");
        let (sig, rec) = key.sign_prehash_recoverable(eip191_hash_message(msg.as_bytes()).as_slice()).unwrap();
        let mut bytes = sig.to_bytes().to_vec();
        bytes.push(27 + rec.to_byte());
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        assert!(super::verify(&wallet, &format!("0x{hex}")).is_ok());
        // The nonce is used up: the same signature cannot sign in twice.
        assert!(super::verify(&wallet, &format!("0x{hex}")).is_err());
    }
}

// ---- backup and restore (src/backup.rs) ----

pub async fn export(db: &Option<PgPool>) -> Value {
    match db {
        Some(db) => {
            let accounts: Vec<(String, Option<String>, Option<String>, i64, i64)> = sqlx::query_as("SELECT wallet, key_hash, key_prefix, balance, created FROM api_accounts").fetch_all(db).await.unwrap_or_default();
            let topups: Vec<(String, i64, String, i64, i64)> = sqlx::query_as("SELECT tx, chain, wallet, amount, at FROM api_topups").fetch_all(db).await.unwrap_or_default();
            let since = now() - 90 * 86_400;
            let usage: Vec<(String, String, i64, i64)> = sqlx::query_as("SELECT wallet, tool, cost, at FROM api_usage WHERE at >= $1").bind(since).fetch_all(db).await.unwrap_or_default();
            json!({
                "version": 1, "at": now(),
                "accounts": accounts.into_iter().map(|(wallet, key_hash, key_prefix, balance, created)| Account { wallet, key_hash, key_prefix, balance, created }).collect::<Vec<_>>(),
                "topups": topups.into_iter().map(|(tx, chain, wallet, amount, at)| Topup { tx, chain, wallet, amount, at }).collect::<Vec<_>>(),
                "usage": usage.into_iter().map(|(wallet, tool, cost, at)| Use { wallet, tool, cost, at }).collect::<Vec<_>>(),
            })
        }
        None => with_file(|st| json!({ "version": 1, "at": now(), "accounts": st.accounts.values().cloned().collect::<Vec<_>>(), "topups": st.topups, "usage": st.usage })),
    }
}

pub async fn is_empty(db: &Option<PgPool>) -> bool {
    match db {
        Some(db) => sqlx::query_scalar::<_, i64>("SELECT count(*) FROM api_accounts").fetch_one(db).await.map(|n| n == 0).unwrap_or(false),
        None => with_file(|st| st.accounts.is_empty()),
    }
}

/// Loads a backup into an empty store. Ok(accounts restored).
pub async fn import(db: &Option<PgPool>, v: &Value) -> Result<usize, String> {
    let accounts: Vec<Account> = serde_json::from_value(v["accounts"].clone()).map_err(|e| e.to_string())?;
    let topups: Vec<Topup> = serde_json::from_value(v["topups"].clone()).unwrap_or_default();
    let usage: Vec<Use> = serde_json::from_value(v["usage"].clone()).unwrap_or_default();
    if !is_empty(db).await {
        return Err("the account store is not empty; refusing to overwrite it".into());
    }
    let n = accounts.len();
    match db {
        Some(db) => {
            let mut t = db.begin().await.map_err(|e| e.to_string())?;
            for a in &accounts {
                sqlx::query("INSERT INTO api_accounts (wallet, key_hash, key_prefix, balance, created) VALUES ($1, $2, $3, $4, $5)").bind(&a.wallet).bind(&a.key_hash).bind(&a.key_prefix).bind(a.balance).bind(a.created).execute(&mut *t).await.map_err(|e| e.to_string())?;
            }
            for x in &topups {
                sqlx::query("INSERT INTO api_topups (tx, chain, wallet, amount, at) VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING").bind(&x.tx).bind(x.chain).bind(&x.wallet).bind(x.amount).bind(x.at).execute(&mut *t).await.map_err(|e| e.to_string())?;
            }
            for u in &usage {
                sqlx::query("INSERT INTO api_usage (wallet, tool, cost, at) VALUES ($1, $2, $3, $4)").bind(&u.wallet).bind(&u.tool).bind(u.cost).bind(u.at).execute(&mut *t).await.map_err(|e| e.to_string())?;
            }
            t.commit().await.map_err(|e| e.to_string())?;
        }
        None => with_file(|st| {
            st.accounts = accounts.into_iter().map(|a| (a.wallet.clone(), a)).collect();
            st.topups = topups;
            st.usage = usage;
        }),
    }
    Ok(n)
}
