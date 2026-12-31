//! PSX Lens accounts in Postgres (tables psx_users, psx_sessions, psx_api_keys, ...): anonymous users and sessions,
//! Google sign-in, API keys, OAuth for AI clients (PKCE), app users, portfolios, watchlist, usage. Ported from the
//! Convex files auth.ts, account.ts, oauth.ts, platform.ts, me.ts and watchlist.ts; token formats are unchanged
//! (usr_, key_, pfl_, txn_, pls_ sessions, pl_live_ keys kept as sha256 hex) so imported users and keys keep working.
//!
//! Every business function takes the pool and returns `Result<Value, (status, message)>`; `routes()` mounts them on the
//! original PSX Lens paths. Google ID tokens are checked through Google's tokeninfo endpoint (no RSA crate is
//! available, so the signature is verified by Google, and aud, iss and exp are checked here). Email goes out through
//! the HTTP relay in PSX_EMAIL_WEBHOOK. Not ported: Convex Auth browser sessions (the website uses pls_ sessions).

#[path = "portfolio.rs"]
pub mod portfolio;

use crate::psx::store;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::Router;

use portfolio::{PortfolioRow, TxnEdit};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;
use std::time::Duration;


pub type Fail = (u16, String);
pub type Res = Result<Value, Fail>;

pub const PERM_MARKET_READ: &str = "market:read";
pub const PERM_COMPANY_READ: &str = "company:read";
pub const PERM_PORTFOLIO_READ: &str = "portfolio:read";
pub const PERM_PORTFOLIO_WRITE: &str = "portfolio:write";
pub const PERM_PROFILE_READ: &str = "profile:read";
pub const PERM_WATCHLIST_READ: &str = "watchlist:read";
pub const PERM_WATCHLIST_WRITE: &str = "watchlist:write";
pub const DEFAULT_KEY_PERMS: &[&str] = &[PERM_MARKET_READ, PERM_COMPANY_READ];
pub const SESSION_PERMS: &[&str] = &[PERM_MARKET_READ, PERM_COMPANY_READ, PERM_PORTFOLIO_READ, PERM_PORTFOLIO_WRITE, PERM_PROFILE_READ, PERM_WATCHLIST_READ, PERM_WATCHLIST_WRITE];
const ALLOWED_PERMS: &[&str] = SESSION_PERMS;
const APP_USER_PERMS: &[&str] = SESSION_PERMS;
pub const SESSION_TTL_DAYS: i64 = 90;
const MAX_WATCH: i64 = 50;
const MAX_APPS: usize = 10;
const DEFAULT_USER_LIMIT: i64 = 1000;
const MAX_TOKENS_PER_APP_USER: usize = 10;
const KEY_TOUCH_MS: i64 = 5 * 60 * 1000;
const AGENT_KEY_NOTICE: &str = "Tell the user, once and plainly: this PSX Lens key is built for AI agents. Any agent holding it can create, edit and delete this account's portfolios and trades at any time, and a deletion cannot be undone. The key cannot withdraw money, place orders on the exchange or do anything outside these portfolio records, but records can be deleted or added wrongly. So the user should only give it to an agent they trust, make sure that agent does not share it, check what it records, and revoke the key (DELETE /v1/me/keys/{id}, or on psxlens.com) if in doubt.";

macro_rules! user_select {
    ($tail:literal) => {
        concat!("SELECT id, user_type, email, status, created_at, last_seen, app_client_id, external_id FROM psx_users ", $tail)
    };
}

macro_rules! key_select {
    ($tail:literal) => {
        concat!("SELECT id, user_id, name, key_hash, key_prefix, permissions, created_at, last_used_at, revoked_at, client_id FROM psx_api_keys ", $tail)
    };
}

macro_rules! client_select {
    ($tail:literal) => {
        concat!("SELECT client_id, client_name, redirect_uris, created_at, owner_user_id, website, deleted_at, publishable_key, secret_key_hash, secret_key_prefix, google_client_ids, user_limit FROM psx_oauth_clients ", $tail)
    };
}

// ------------------------------------------------------------------ errors --

pub fn status_for(code: &str) -> u16 {
    match code {
        "DATA_NOT_FOUND" => 404,
        "DATA_STALE" | "DATA_UNVERIFIED" | "MARKET_CLOSED" => 409,
        "SOURCE_UNAVAILABLE" => 502,
        "INVALID_SYMBOL" | "INVALID_REQUEST" | "LIMIT" => 400,
        "RATE_LIMITED" => 429,
        "UNAUTHORIZED" => 401,
        "FORBIDDEN" => 403,
        _ => 500,
    }
}

pub fn code_for(status: u16) -> &'static str {
    match status {
        404 => "DATA_NOT_FOUND",
        409 => "DATA_STALE",
        400 => "INVALID_REQUEST",
        429 => "RATE_LIMITED",
        401 => "UNAUTHORIZED",
        403 => "FORBIDDEN",
        502 | 503 => "SOURCE_UNAVAILABLE",
        _ => "INTERNAL",
    }
}

/// An error from an API error code (DATA_NOT_FOUND, INVALID_REQUEST, UNAUTHORIZED, FORBIDDEN, RATE_LIMITED...).
pub fn fail(code: &str, msg: impl Into<String>) -> Fail {
    (status_for(code), msg.into())
}

pub(crate) fn d(e: sqlx::Error) -> Fail {
    tracing::error!(error = %e, "psx accounts database");
    (500, "database error".into())
}

// ------------------------------------------------------- ids and secrets --

pub fn now_iso() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// An ISO timestamp `ms` milliseconds from now (negative for the past).
fn iso_in(ms: i64) -> String {
    (chrono::Utc::now() + chrono::TimeDelta::milliseconds(ms)).format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A random v4 uuid without dashes (32 hex chars).
pub fn compact_uuid() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("random");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    hex(&b)
}

pub fn new_user_id() -> String {
    format!("usr_{}", compact_uuid())
}
pub fn new_key_id() -> String {
    format!("key_{}", compact_uuid())
}
pub fn new_portfolio_id() -> String {
    format!("pfl_{}", compact_uuid())
}
pub fn new_txn_id() -> String {
    format!("txn_{}", compact_uuid())
}

/// Lowercase hex sha256 of a raw secret (how keys, sessions and codes are stored).
pub fn hash_secret(raw: &str) -> String {
    hex(&Sha256::digest(raw.as_bytes()))
}

/// `prefix` plus 24 random bytes in hex, and the sha256 hash that gets stored.
pub fn random_token(prefix: &str) -> (String, String) {
    let mut b = [0u8; 24];
    getrandom::fill(&mut b).expect("random");
    let raw = format!("{prefix}{}", hex(&b));
    let h = hash_secret(&raw);
    (raw, h)
}

/// Keeps the allowed permissions, falls back to the default key permissions when none, sorted and unique.
pub fn parse_permissions(raw: &[String]) -> Vec<String> {
    let mut out: Vec<String> = raw.iter().map(|s| s.trim().to_string()).filter(|s| ALLOWED_PERMS.contains(&s.as_str())).collect();
    if out.is_empty() {
        out = DEFAULT_KEY_PERMS.iter().map(|s| s.to_string()).collect();
    }
    out.sort();
    out.dedup();
    out
}

/// PKCE S256: base64url (no padding) of sha256(verifier).
pub fn s256(verifier: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// Compares two secrets without leaking, through timing, how much of a guess was right.
pub fn secret_equals(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn perms_vec(p: &[&str]) -> Vec<String> {
    p.iter().map(|s| s.to_string()).collect()
}

// ---------------------------------------------------------------- schema --

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS psx_users (id text PRIMARY KEY, user_type text NOT NULL, email text, status text NOT NULL, created_at text NOT NULL, last_seen text NOT NULL, app_client_id text, external_id text);
CREATE INDEX IF NOT EXISTS psx_users_email ON psx_users (email);
CREATE INDEX IF NOT EXISTS psx_users_app ON psx_users (app_client_id, external_id);
CREATE TABLE IF NOT EXISTS psx_sessions (token_hash text PRIMARY KEY, user_id text NOT NULL, created_at text NOT NULL, last_seen text NOT NULL, revoked_at text);
CREATE INDEX IF NOT EXISTS psx_sessions_user ON psx_sessions (user_id);
CREATE TABLE IF NOT EXISTS psx_api_keys (id text PRIMARY KEY, user_id text NOT NULL, name text NOT NULL, key_hash text NOT NULL UNIQUE, key_prefix text NOT NULL, permissions text[] NOT NULL DEFAULT '{}', created_at text NOT NULL, last_used_at text, revoked_at text, client_id text);
CREATE INDEX IF NOT EXISTS psx_api_keys_user ON psx_api_keys (user_id);
CREATE TABLE IF NOT EXISTS psx_linked_accounts (id text PRIMARY KEY, user_id text NOT NULL, provider text NOT NULL, provider_account_id text NOT NULL, email text, address text, linked_at text NOT NULL, UNIQUE (provider, provider_account_id));
CREATE INDEX IF NOT EXISTS psx_linked_user ON psx_linked_accounts (user_id);
CREATE TABLE IF NOT EXISTS psx_oauth_clients (client_id text PRIMARY KEY, client_name text NOT NULL, redirect_uris text[] NOT NULL DEFAULT '{}', created_at text NOT NULL, owner_user_id text, website text, deleted_at text, publishable_key text UNIQUE, secret_key_hash text, secret_key_prefix text, google_client_ids text[] NOT NULL DEFAULT '{}', user_limit integer);
CREATE INDEX IF NOT EXISTS psx_oauth_clients_secret ON psx_oauth_clients (secret_key_hash);
CREATE TABLE IF NOT EXISTS psx_oauth_codes (code_hash text PRIMARY KEY, user_id text NOT NULL, client_id text NOT NULL, redirect_uri text NOT NULL, code_challenge text NOT NULL, scope text NOT NULL, expires_at text NOT NULL, used_at text, key_id text);
CREATE TABLE IF NOT EXISTS psx_email_codes (id bigserial PRIMARY KEY, app_client_id text NOT NULL, email text NOT NULL, code_hash text NOT NULL, created_at text NOT NULL, expires_at text NOT NULL, attempts integer NOT NULL DEFAULT 0, used_at text);
CREATE INDEX IF NOT EXISTS psx_email_codes_app_email ON psx_email_codes (app_client_id, email);
CREATE INDEX IF NOT EXISTS psx_email_codes_app_created ON psx_email_codes (app_client_id, created_at);
CREATE TABLE IF NOT EXISTS psx_portfolios (id text PRIMARY KEY, user_id text NOT NULL, name text NOT NULL, created_at text NOT NULL, updated_at text NOT NULL);
CREATE INDEX IF NOT EXISTS psx_portfolios_user ON psx_portfolios (user_id);
CREATE TABLE IF NOT EXISTS psx_watchlist (user_id text NOT NULL, symbol text NOT NULL, created_at text NOT NULL, PRIMARY KEY (user_id, symbol));
CREATE TABLE IF NOT EXISTS psx_portfolio_transactions (id text PRIMARY KEY, portfolio_id text NOT NULL, symbol text NOT NULL, txn_type text NOT NULL, quantity double precision NOT NULL, price double precision NOT NULL, fees double precision NOT NULL, ts text NOT NULL, client_ref text);
CREATE INDEX IF NOT EXISTS psx_txns_portfolio ON psx_portfolio_transactions (portfolio_id, ts);
CREATE TABLE IF NOT EXISTS psx_api_usage (id bigserial PRIMARY KEY, user_id text, api_key_id text, tool_name text, endpoint text NOT NULL, status integer, latency_ms integer, created_at text NOT NULL);
CREATE INDEX IF NOT EXISTS psx_api_usage_created ON psx_api_usage (created_at);
CREATE INDEX IF NOT EXISTS psx_api_usage_user ON psx_api_usage (user_id)
"#;

/// Creates the psx_ account tables (idempotent).
pub async fn init(db: &PgPool) {
    for stmt in SCHEMA.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        if let Err(e) = sqlx::query(stmt).execute(db).await {
            tracing::warn!(error = %e, "psx accounts schema");
        }
    }
}

// ------------------------------------------------------------ users, auth --

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct User {
    pub id: String,
    pub user_type: String,
    pub email: Option<String>,
    pub status: String,
    pub created_at: String,
    pub last_seen: String,
    pub app_client_id: Option<String>,
    pub external_id: Option<String>,
}


fn new_user(user_type: &str, email: Option<&str>) -> User {
    let now = now_iso();
    User { id: new_user_id(), user_type: user_type.into(), email: email.map(str::to_string), status: "active".into(), created_at: now.clone(), last_seen: now, app_client_id: None, external_id: None }
}

pub async fn insert_user(db: &PgPool, u: &User) -> Result<(), Fail> {
    sqlx::query("INSERT INTO psx_users (id, user_type, email, status, created_at, last_seen, app_client_id, external_id) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)")
        .bind(&u.id).bind(&u.user_type).bind(&u.email).bind(&u.status).bind(&u.created_at).bind(&u.last_seen).bind(&u.app_client_id).bind(&u.external_id)
        .execute(db).await.map_err(d)?;
    Ok(())
}

pub async fn get_user(db: &PgPool, id: &str) -> Result<Option<User>, Fail> {
    sqlx::query_as::<_, User>(user_select!("WHERE id = $1")).bind(id).fetch_optional(db).await.map_err(d)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Via {
    Session,
    ApiKey,
}

impl Via {
    pub fn as_str(self) -> &'static str {
        match self {
            Via::Session => "session",
            Via::ApiKey => "api_key",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Auth {
    pub user: User,
    pub permissions: Vec<String>,
    pub api_key_id: Option<String>,
    pub via: Via,
}

impl Auth {
    pub fn has(&self, perm: &str) -> bool {
        self.permissions.iter().any(|p| p == perm)
    }
    pub fn require(&self, perm: &str) -> Result<(), Fail> {
        if self.has(perm) { Ok(()) } else { Err(fail("FORBIDDEN", format!("missing permission {perm}"))) }
    }
}

/// True when a session created at `created_at` has outlived the 90 day lifetime (unparsable dates stay valid).
pub fn session_expired(created_at: &str, now: chrono::DateTime<chrono::Utc>) -> bool {
    match chrono::DateTime::parse_from_rfc3339(created_at) {
        Ok(t) => now.signed_duration_since(t) > chrono::TimeDelta::days(SESSION_TTL_DAYS),
        Err(_) => false,
    }
}

/// Resolves a `pl_live_` key or a session token to its user. `Ok(None)` for an empty token.
pub async fn resolve_auth(db: &PgPool, token: &str) -> Result<Option<Auth>, Fail> {
    let raw = token.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    let hash = hash_secret(raw);
    if raw.starts_with("pl_live_") {
        let key = sqlx::query_as::<_, KeyRow>(key_select!("WHERE key_hash = $1")).bind(&hash).fetch_optional(db).await.map_err(d)?;
        let Some(key) = key else { return Err(fail("UNAUTHORIZED", "invalid api key")) };
        if key.revoked_at.is_some() {
            return Err(fail("UNAUTHORIZED", "api key revoked"));
        }
        let Some(user) = get_user(db, &key.user_id).await? else { return Err(fail("UNAUTHORIZED", "user not found")) };
        Ok(Some(Auth { user, permissions: key.permissions, api_key_id: Some(key.id), via: Via::ApiKey }))
    } else {
        let sn: Option<(String, String, Option<String>)> = sqlx::query_as("SELECT user_id, created_at, revoked_at FROM psx_sessions WHERE token_hash = $1").bind(&hash).fetch_optional(db).await.map_err(d)?;
        let Some((user_id, created_at, revoked)) = sn else { return Err(fail("UNAUTHORIZED", "invalid or expired session")) };
        if revoked.is_some() {
            return Err(fail("UNAUTHORIZED", "session revoked"));
        }
        if session_expired(&created_at, chrono::Utc::now()) {
            return Err(fail("UNAUTHORIZED", "session expired; sign in again"));
        }
        let Some(user) = get_user(db, &user_id).await? else { return Err(fail("UNAUTHORIZED", "user not found")) };
        if user.status != "active" {
            return Err(fail("UNAUTHORIZED", "user disabled"));
        }
        Ok(Some(Auth { user, permissions: perms_vec(SESSION_PERMS), api_key_id: None, via: Via::Session }))
    }
}

/// A missing token is 401 "authentication required".
pub async fn require_auth(db: &PgPool, token: &str) -> Result<Auth, Fail> {
    resolve_auth(db, token).await?.ok_or_else(|| fail("UNAUTHORIZED", "authentication required"))
}

async fn require_perm(db: &PgPool, token: &str, perm: &str) -> Result<Auth, Fail> {
    let a = require_auth(db, token).await?;
    a.require(perm)?;
    Ok(a)
}

/// The user a session token or API key belongs to, when the token is valid.
pub async fn user_for_token(db: &PgPool, token: &str) -> Result<Option<User>, Fail> {
    match resolve_auth(db, token).await {
        Ok(a) => Ok(a.map(|a| a.user)),
        Err((s, _)) if s < 500 => Ok(None),
        Err(e) => Err(e),
    }
}

async fn active_user(db: &PgPool, token: &str) -> Result<Option<User>, Fail> {
    if token.trim().is_empty() {
        return Ok(None);
    }
    Ok(user_for_token(db, token).await?.filter(|u| u.status == "active"))
}

/// Like `active_user` for the website's own calls, refreshing last_seen.
async fn identity_user(db: &PgPool, token: &str) -> Result<User, Fail> {
    let u = active_user(db, token).await?.ok_or_else(|| fail("UNAUTHORIZED", "authentication required"))?;
    sqlx::query("UPDATE psx_users SET last_seen = $2 WHERE id = $1").bind(&u.id).bind(now_iso()).execute(db).await.map_err(d)?;
    Ok(u)
}

// ----------------------------------------------------------------- keys ----

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct KeyRow {
    pub id: String,
    pub user_id: String,
    pub name: String,
    #[allow(dead_code)]
    pub key_hash: String,
    pub key_prefix: String,
    pub permissions: Vec<String>,
    pub created_at: String,
    pub last_used_at: Option<String>,
    pub revoked_at: Option<String>,
    pub client_id: Option<String>,
}


async fn insert_key(db: &PgPool, id: &str, user_id: &str, name: &str, hash: &str, raw: &str, perms: &[String], client_id: Option<&str>) -> Result<String, Fail> {
    let now = now_iso();
    sqlx::query("INSERT INTO psx_api_keys (id, user_id, name, key_hash, key_prefix, permissions, created_at, client_id) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)")
        .bind(id).bind(user_id).bind(name).bind(hash).bind(raw.chars().take(16).collect::<String>()).bind(perms).bind(&now).bind(client_id)
        .execute(db).await.map_err(d)?;
    Ok(now)
}

fn key_json(k: &KeyRow) -> Value {
    json!({ "id": k.id, "name": k.name, "prefix": k.key_prefix, "permissions": k.permissions, "revoked": k.revoked_at.is_some(), "created_at": k.created_at, "last_used_at": k.last_used_at })
}

async fn keys_of(db: &PgPool, user_id: &str) -> Result<Vec<KeyRow>, Fail> {
    sqlx::query_as::<_, KeyRow>(key_select!("WHERE user_id = $1 ORDER BY created_at, id")).bind(user_id).fetch_all(db).await.map_err(d)
}

async fn revoke_key_row(db: &PgPool, id: &str) -> Result<(), Fail> {
    sqlx::query("UPDATE psx_api_keys SET revoked_at = $2 WHERE id = $1 AND revoked_at IS NULL").bind(id).bind(now_iso()).execute(db).await.map_err(d)?;
    Ok(())
}

/// POST /v1/me/signup: an anonymous user and one agent key, shown once.
pub async fn signup(db: &PgPool, name: Option<&str>, permissions: Option<Vec<String>>) -> Res {
    let user = new_user("anonymous", None);
    insert_user(db, &user).await?;
    let (raw, hash) = random_token("pl_live_");
    let requested = permissions.unwrap_or_else(|| perms_vec(&[PERM_MARKET_READ, PERM_COMPANY_READ, PERM_PORTFOLIO_READ, PERM_PORTFOLIO_WRITE]));
    let permissions = parse_permissions(&requested);
    let key_id = new_key_id();
    insert_key(db, &key_id, &user.id, name.unwrap_or("agent"), &hash, &raw, &permissions, None).await?;
    Ok(json!({
        "data": { "user_id": user.id, "key_id": key_id, "api_key": raw, "permissions": permissions, "auth": "send as: Authorization: Bearer <api_key>" },
        "metadata": { "note": "this key is shown once and cannot be recovered. give it to the user and store nothing else - it is the only way back into this portfolio.", "scope": "this key can read and write only this user's portfolio" },
    }))
}

async fn new_session_for(db: &PgPool, user_id: &str) -> Result<String, Fail> {
    let now = now_iso();
    let (raw, hash) = random_token("pls_");
    sqlx::query("INSERT INTO psx_sessions (token_hash, user_id, created_at, last_seen) VALUES ($1, $2, $3, $3)").bind(&hash).bind(user_id).bind(&now).execute(db).await.map_err(d)?;
    Ok(raw)
}

/// POST /v1/me/session: an anonymous user with a Default portfolio and a pls_ session token.
pub async fn create_session(db: &PgPool) -> Res {
    let user = new_user("anonymous", None);
    insert_user(db, &user).await?;
    let token = new_session_for(db, &user.id).await?;
    portfolio::owned_portfolio(db, &user.id).await?;
    Ok(json!({
        "data": { "user_id": user.id, "type": "anonymous", "token": token, "token_type": "session", "permissions": SESSION_PERMS },
        "metadata": { "request_note": "store the token; it is not shown again if you lose the cookie" },
    }))
}

async fn usage_summary(db: &PgPool, period: &str) -> Result<Value, Fail> {
    let (total, portfolio_calls): (i64, i64) = sqlx::query_as("SELECT count(*), count(*) FILTER (WHERE endpoint LIKE '%portfolio%' OR endpoint LIKE '%/me/%') FROM psx_api_usage WHERE created_at LIKE $1 || '%'").bind(period).fetch_one(db).await.map_err(d)?;
    Ok(json!({ "period": period, "tool_calls": total, "portfolio_calls": portfolio_calls, "market_calls": total - portfolio_calls }))
}

fn current_period() -> String {
    now_iso()[..7].to_string()
}

/// Records one API call for /v1/me usage (nothing in this module calls it; the HTTP layer may).
pub async fn record_usage(db: &PgPool, user_id: Option<&str>, api_key_id: Option<&str>, tool: Option<&str>, endpoint: &str, status: i32, latency_ms: i32) {
    let _ = sqlx::query("INSERT INTO psx_api_usage (user_id, api_key_id, tool_name, endpoint, status, latency_ms, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7)")
        .bind(user_id).bind(api_key_id).bind(tool).bind(endpoint).bind(status).bind(latency_ms).bind(now_iso()).execute(db).await;
}

/// GET /v1/me.
pub async fn get_me(db: &PgPool, token: &str) -> Res {
    let a = require_auth(db, token).await?;
    let usage = usage_summary(db, &current_period()).await?;
    Ok(json!({ "data": { "id": a.user.id, "type": a.user.user_type, "email": a.user.email, "permissions": a.permissions, "via": a.via.as_str(), "usage": usage } }))
}

/// GET /v1/me/usage.
pub async fn usage(db: &PgPool, token: &str) -> Res {
    require_auth(db, token).await?;
    Ok(json!({ "data": usage_summary(db, &current_period()).await? }))
}

/// Records when an API key was last used, at most once every 5 minutes.
pub async fn touch_key(db: &PgPool, token: &str) {
    let raw = token.trim();
    if !raw.starts_with("pl_live_") {
        return;
    }
    let _ = sqlx::query("UPDATE psx_api_keys SET last_used_at = $2 WHERE key_hash = $1 AND revoked_at IS NULL AND (last_used_at IS NULL OR last_used_at < $3)").bind(hash_secret(raw)).bind(now_iso()).bind(iso_in(-KEY_TOUCH_MS)).execute(db).await;
}

pub async fn create_key(db: &PgPool, token: &str, name: Option<&str>, permissions: Option<Vec<String>>) -> Res {
    let a = require_auth(db, token).await?;
    let (raw, hash) = random_token("pl_live_");
    let mut perms = parse_permissions(&permissions.unwrap_or_default());
    // A key may hand out no more than it holds itself.
    if a.via == Via::ApiKey {
        let beyond: Vec<&String> = perms.iter().filter(|p| !a.has(p)).collect();
        if !beyond.is_empty() {
            return Err(fail("FORBIDDEN", format!("this key cannot grant {}", beyond.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "))));
        }
        perms.retain(|p| a.has(p));
    }
    let id = new_key_id();
    let name = name.unwrap_or("default");
    insert_key(db, &id, &a.user.id, name, &hash, &raw, &perms, None).await?;
    Ok(json!({ "data": { "id": id, "name": name, "token": raw, "permissions": perms, "prefix": raw.chars().take(16).collect::<String>() }, "metadata": { "note": "this is the only time the full key is returned" } }))
}

pub async fn list_keys(db: &PgPool, token: &str) -> Res {
    let a = require_auth(db, token).await?;
    let all = keys_of(db, &a.user.id).await?;
    let keys: Vec<Value> = all.iter().filter(|k| a.via != Via::ApiKey || Some(&k.id) == a.api_key_id.as_ref()).map(key_json).collect();
    Ok(json!({ "data": keys }))
}

pub async fn revoke_key(db: &PgPool, token: &str, id: &str) -> Res {
    let a = require_auth(db, token).await?;
    let key = sqlx::query_as::<_, KeyRow>(key_select!("WHERE id = $1")).bind(id).fetch_optional(db).await.map_err(d)?;
    let ok = key.as_ref().map(|k| k.user_id == a.user.id && k.revoked_at.is_none() && (a.via != Via::ApiKey || Some(&k.id) == a.api_key_id.as_ref())).unwrap_or(false);
    if !ok {
        return Err(fail("DATA_NOT_FOUND", "api key not found"));
    }
    revoke_key_row(db, id).await?;
    Ok(json!({ "data": { "revoked": true, "id": id } }))
}

/// DELETE session: sign out on this device.
pub async fn end_session(db: &PgPool, token: &str) -> Res {
    sqlx::query("UPDATE psx_sessions SET revoked_at = $2 WHERE token_hash = $1 AND revoked_at IS NULL").bind(hash_secret(token.trim())).bind(now_iso()).execute(db).await.map_err(d)?;
    Ok(json!({ "data": { "signed_out": true } }))
}

// --------------------------------------------------------- Google sign-in --

/// Moves an anonymous user's transactions into another user's portfolio and retires it.
async fn absorb_anonymous(db: &PgPool, from: &str, into: &str) -> Result<(), Fail> {
    let target = portfolio::owned_portfolio(db, into).await?;
    sqlx::query("UPDATE psx_portfolio_transactions SET portfolio_id = $1 WHERE portfolio_id IN (SELECT id FROM psx_portfolios WHERE user_id = $2)").bind(&target.id).bind(from).execute(db).await.map_err(d)?;
    let now = now_iso();
    sqlx::query("UPDATE psx_users SET status = 'disabled', last_seen = $2 WHERE id = $1").bind(from).bind(&now).execute(db).await.map_err(d)?;
    sqlx::query("UPDATE psx_sessions SET revoked_at = $2 WHERE user_id = $1 AND revoked_at IS NULL").bind(from).bind(&now).execute(db).await.map_err(d)?;
    Ok(())
}

/// Server to server: the website verified Google itself and passes the stable `sub` and a verified email.
pub async fn sign_in_with_google(db: &PgPool, token: Option<&str>, sub: &str, email: &str) -> Res {
    let sub = sub.trim();
    let email = email.trim().to_lowercase();
    if sub.is_empty() || !email.contains('@') {
        return Err(fail("INVALID_REQUEST", "google sub and a verified email are required"));
    }
    let now = now_iso();
    let current = match token.filter(|t| !t.is_empty()) {
        Some(t) => user_for_token(db, t).await?,
        None => None,
    };
    let anon = current.filter(|u| u.user_type == "anonymous" && u.status == "active");
    let link: Option<(String,)> = sqlx::query_as("SELECT user_id FROM psx_linked_accounts WHERE provider = 'google' AND provider_account_id = $1").bind(sub).fetch_optional(db).await.map_err(d)?;
    let user_id = if let Some((uid,)) = link {
        if let Some(a) = anon.as_ref().filter(|a| a.id != uid) {
            absorb_anonymous(db, &a.id, &uid).await?;
        }
        uid
    } else {
        let uid = match anon {
            Some(a) => a.id,
            None => {
                let u = new_user("registered", Some(&email));
                insert_user(db, &u).await?;
                portfolio::owned_portfolio(db, &u.id).await?;
                u.id
            }
        };
        sqlx::query("INSERT INTO psx_linked_accounts (id, user_id, provider, provider_account_id, email, address, linked_at) VALUES ($1, $2, 'google', $3, $4, NULL, $5) ON CONFLICT (provider, provider_account_id) DO NOTHING")
            .bind(format!("lnk_{}", compact_uuid())).bind(&uid).bind(sub).bind(&email).bind(&now).execute(db).await.map_err(d)?;
        uid
    };
    if get_user(db, &user_id).await?.is_none() {
        return Err(fail("INTERNAL", "user missing after sign-in"));
    }
    sqlx::query("UPDATE psx_users SET user_type = 'registered', email = $2, status = 'active', last_seen = $3 WHERE id = $1").bind(&user_id).bind(&email).bind(&now).execute(db).await.map_err(d)?;
    let token = new_session_for(db, &user_id).await?;
    Ok(json!({ "data": { "token": token, "user_id": user_id, "email": email, "type": "registered" } }))
}

/// Links an account an AI created (key only) into the signed-in person's: portfolios and keys move across.
pub async fn claim_account(db: &PgPool, token: &str, api_key: &str) -> Res {
    let me = resolve_auth(db, token).await?.ok_or_else(|| fail("UNAUTHORIZED", "sign in first"))?;
    if me.via != Via::Session {
        return Err(fail("FORBIDDEN", "link accounts from a signed-in browser"));
    }
    let key = api_key.trim();
    if !key.starts_with("pl_live_") {
        return Err(fail("INVALID_REQUEST", "paste the pl_live_ key your AI was given"));
    }
    let other = match resolve_auth(db, key).await {
        Ok(Some(o)) => o,
        Ok(None) => return Err(fail("INVALID_REQUEST", "that key is not valid (revoked or mistyped)")),
        Err((s, _)) if s < 500 => return Err(fail("INVALID_REQUEST", "that key is not valid (revoked or mistyped)")),
        Err(e) => return Err(e),
    };
    let (into, from) = (me.user, other.user);
    if from.id == into.id {
        return Ok(json!({ "data": { "linked": true, "already": true, "moved_portfolios": 0, "moved_keys": 0 } }));
    }
    let google: Option<(String,)> = sqlx::query_as("SELECT id FROM psx_linked_accounts WHERE user_id = $1 LIMIT 1").bind(&from.id).fetch_optional(db).await.map_err(d)?;
    if google.is_some() || from.email.is_some() {
        return Err(fail("FORBIDDEN", "that key belongs to another person's account and cannot be merged"));
    }
    let now = now_iso();
    let mine = portfolio::mine(db, &into.id).await?;
    let mut names: std::collections::HashSet<String> = mine.iter().map(|p| p.name.to_lowercase()).collect();
    let theirs = portfolio::mine(db, &from.id).await?;
    for p in &theirs {
        let cut = |s: String| s.chars().take(40).collect::<String>();
        let mut name = p.name.clone();
        if names.contains(&name.to_lowercase()) {
            name = cut(format!("{} (from AI)", p.name));
        }
        let mut n = 2;
        while names.contains(&name.to_lowercase()) {
            name = cut(format!("{} (from AI {n})", p.name));
            n += 1;
        }
        names.insert(name.to_lowercase());
        sqlx::query("UPDATE psx_portfolios SET user_id = $2, name = $3, updated_at = $4 WHERE id = $1").bind(&p.id).bind(&into.id).bind(&name).bind(&now).execute(db).await.map_err(d)?;
    }
    let moved = sqlx::query("UPDATE psx_api_keys SET user_id = $2 WHERE user_id = $1").bind(&from.id).bind(&into.id).execute(db).await.map_err(d)?.rows_affected();
    sqlx::query("UPDATE psx_users SET status = 'disabled', last_seen = $2 WHERE id = $1").bind(&from.id).bind(&now).execute(db).await.map_err(d)?;
    Ok(json!({ "data": { "linked": true, "moved_portfolios": theirs.len(), "moved_keys": moved } }))
}

static HTTP: LazyLock<reqwest::Client> = LazyLock::new(|| reqwest::Client::builder().timeout(Duration::from_secs(10)).build().expect("http client"));

#[derive(Debug, PartialEq)]
pub struct GoogleId {
    pub sub: String,
    pub email: Option<String>,
    pub aud: String,
}

/// Checks the claims Google returned for an ID token: issuer, expiry (60s grace), audience and subject.
pub fn check_google_claims(c: &Value, audiences: &[String], now_secs: i64) -> Result<GoogleId, String> {
    let iss = c["iss"].as_str().unwrap_or("");
    if iss != "accounts.google.com" && iss != "https://accounts.google.com" {
        return Err("token is not from Google".into());
    }
    let exp = c["exp"].as_i64().or_else(|| c["exp"].as_str().and_then(|s| s.parse().ok()));
    match exp {
        Some(e) if e >= now_secs - 60 => {}
        _ => return Err("token has expired".into()),
    }
    let aud = c["aud"].as_str().unwrap_or("");
    if aud.is_empty() || !audiences.iter().any(|a| a == aud) {
        return Err("token was issued for a different app: add its Google client id in the developer dashboard".into());
    }
    let sub = c["sub"].as_str().unwrap_or("");
    if sub.is_empty() {
        return Err("token has no subject".into());
    }
    let verified = c["email_verified"].as_bool() == Some(true) || c["email_verified"].as_str() == Some("true");
    let email = c["email"].as_str().filter(|e| verified && !e.is_empty()).map(str::to_string);
    Ok(GoogleId { sub: sub.into(), email, aud: aud.into() })
}

/// Verifies a Google ID token for one of `audiences`. Google's tokeninfo endpoint checks the RS256 signature.
pub async fn verify_google_id_token(token: &str, audiences: &[String]) -> Result<GoogleId, Fail> {
    if token.split('.').count() != 3 {
        return Err(fail("UNAUTHORIZED", "not a Google ID token"));
    }
    let res = HTTP.get("https://oauth2.googleapis.com/tokeninfo").query(&[("id_token", token)]).send().await.map_err(|e| {
        tracing::warn!(error = %e, "google tokeninfo");
        fail("SOURCE_UNAVAILABLE", "could not reach Google to verify the token; try again")
    })?;
    if !res.status().is_success() {
        return Err(fail("UNAUTHORIZED", "token signature does not verify or the token has expired"));
    }
    let claims: Value = res.json().await.map_err(|_| fail("UNAUTHORIZED", "not a Google ID token"))?;
    check_google_claims(&claims, audiences, chrono::Utc::now().timestamp()).map_err(|m| fail("UNAUTHORIZED", m))
}

// ----------------------------------------------------------------- email ---

pub fn email_configured() -> bool {
    std::env::var("PSX_EMAIL_WEBHOOK").map(|s| !s.trim().is_empty()).unwrap_or(false)
}

/// Sends a plain text email through the HTTP relay in PSX_EMAIL_WEBHOOK (JSON POST: to, from, reply_to, subject, text;
/// optional bearer token in PSX_EMAIL_WEBHOOK_TOKEN). Without the variable it logs and returns an error.
pub async fn send_email(to: &str, subject: &str, text: &str) -> Result<(), String> {
    let Ok(url) = std::env::var("PSX_EMAIL_WEBHOOK").map(|s| s.trim().to_string()).and_then(|s| if s.is_empty() { Err(std::env::VarError::NotPresent) } else { Ok(s) }) else {
        tracing::warn!(subject, "psx email not sent: PSX_EMAIL_WEBHOOK is not set");
        return Err("email sending not configured".into());
    };
    let mut req = HTTP.post(&url).json(&json!({ "to": to, "from": { "email": "noreply@psxlens.com", "name": "PSX Lens" }, "reply_to": "support@psxlens.com", "subject": subject, "text": text }));
    if let Ok(t) = std::env::var("PSX_EMAIL_WEBHOOK_TOKEN") {
        if !t.is_empty() {
            req = req.bearer_auth(t);
        }
    }
    let res = req.send().await.map_err(|e| format!("email relay unreachable: {}", e.without_url()))?;
    if res.status().is_success() { Ok(()) } else { Err(format!("email relay answered {}", res.status())) }
}

// ----------------------------------------------------------------- OAuth ---

pub const ALL_SCOPES: &[&str] = &["profile:read", "watchlist:read", "watchlist:write", "portfolio:read", "portfolio:write"];
const CODE_TTL_MS: i64 = 10 * 60_000;
const MAX_REDIRECTS: usize = 10;

fn scope_perms(scope: &str) -> &'static [&'static str] {
    match scope {
        "profile:read" => &[PERM_PROFILE_READ],
        "watchlist:read" => &[PERM_WATCHLIST_READ],
        "watchlist:write" => &[PERM_WATCHLIST_READ, PERM_WATCHLIST_WRITE],
        "portfolio:read" => &[PERM_PORTFOLIO_READ],
        "portfolio:write" => &[PERM_PORTFOLIO_READ, PERM_PORTFOLIO_WRITE],
        _ => &[],
    }
}

/// Permissions a granted scope string carries (market and company read always).
pub fn perms_for_scope(scope: &str) -> Vec<String> {
    let mut out = perms_vec(&[PERM_MARKET_READ, PERM_COMPANY_READ]);
    for sc in scope.split_whitespace() {
        for p in scope_perms(sc) {
            if !out.iter().any(|o| o == p) {
                out.push(p.to_string());
            }
        }
    }
    out
}

/// The known scopes asked for in fixed order; nothing recognisable means portfolio:read.
pub fn normalise_scope(raw: &str) -> String {
    let asked: Vec<&str> = raw.split_whitespace().collect();
    let granted: Vec<&str> = ALL_SCOPES.iter().copied().filter(|s| asked.contains(s)).collect();
    if granted.is_empty() { "portfolio:read".into() } else { granted.join(" ") }
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

/// https anywhere, http only on loopback, or a custom app scheme (not javascript, data, file, vbscript).
pub fn ok_redirect(uri: &str) -> bool {
    if uri.len() > 500 {
        return false;
    }
    let Ok(u) = reqwest::Url::parse(uri) else { return false };
    if u.fragment().is_some() {
        return false;
    }
    match u.scheme() {
        "https" => true,
        "http" => u.host_str().map(is_loopback).unwrap_or(false),
        s => s.starts_with(|c: char| c.is_ascii_lowercase()) && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "+.-".contains(c)) && !matches!(s, "javascript" | "data" | "file" | "vbscript"),
    }
}

fn host_is(host: &str, domains: &[&str]) -> bool {
    domains.iter().any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

/// A name that claims a well-known AI app is kept as-is only when every return address belongs to that app.
pub fn verified_name(name: &str, uris: &[String]) -> String {
    let n = name.to_lowercase();
    type Check = fn(&reqwest::Url) -> bool;
    let brand: Option<Check> = if n.contains("claude") || n.contains("anthropic") {
        Some(|u| u.host_str().map(|h| host_is(h, &["claude.ai", "claude.com", "anthropic.com"]) || is_loopback(h)).unwrap_or(false) || u.scheme() == "claude")
    } else if n.contains("chatgpt") || n.contains("chat gpt") || n.contains("openai") {
        Some(|u| u.host_str().map(|h| host_is(h, &["chatgpt.com", "openai.com"])).unwrap_or(false))
    } else if n.contains("cursor") {
        Some(|u| u.scheme() == "cursor" || u.host_str().map(|h| host_is(h, &["cursor.com", "cursor.sh"])).unwrap_or(false))
    } else if n.contains("gemini") || n.contains("google") {
        Some(|u| u.host_str().map(|h| host_is(h, &["google.com"])).unwrap_or(false))
    } else if n.contains("copilot") || n.contains("github") || n.contains("vscode") || n.contains("vs code") {
        Some(|u| u.host_str().map(|h| host_is(h, &["github.com", "vscode.dev"]) || is_loopback(h)).unwrap_or(false) || u.scheme() == "vscode")
    } else {
        None
    };
    let Some(check) = brand else { return name.to_string() };
    let all = uris.iter().all(|x| reqwest::Url::parse(x).map(|u| check(&u)).unwrap_or(false));
    if all { name.to_string() } else { format!("{name} (unverified)").chars().take(72).collect() }
}

fn oerr(code: &str, desc: &str) -> Fail {
    (400, format!("{code}|{desc}"))
}

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct ClientRow {
    pub client_id: String,
    pub client_name: String,
    pub redirect_uris: Vec<String>,
    pub created_at: String,
    pub owner_user_id: Option<String>,
    pub website: Option<String>,
    #[allow(dead_code)]
    pub deleted_at: Option<String>,
    pub publishable_key: Option<String>,
    #[allow(dead_code)]
    pub secret_key_hash: Option<String>,
    pub secret_key_prefix: Option<String>,
    pub google_client_ids: Vec<String>,
    pub user_limit: Option<i32>,
}


impl ClientRow {
    fn limit(&self) -> i64 {
        self.user_limit.map(|l| l as i64).unwrap_or(DEFAULT_USER_LIMIT)
    }
}

async fn client_by_id(db: &PgPool, id: &str) -> Result<Option<ClientRow>, Fail> {
    sqlx::query_as::<_, ClientRow>(client_select!("WHERE client_id = $1 AND deleted_at IS NULL")).bind(id).fetch_optional(db).await.map_err(d)
}

async fn insert_client(db: &PgPool, c: &ClientRow) -> Result<(), Fail> {
    sqlx::query("INSERT INTO psx_oauth_clients (client_id, client_name, redirect_uris, created_at, owner_user_id, website, publishable_key, google_client_ids, user_limit) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)")
        .bind(&c.client_id).bind(&c.client_name).bind(&c.redirect_uris).bind(&c.created_at).bind(&c.owner_user_id).bind(&c.website).bind(&c.publishable_key).bind(&c.google_client_ids).bind(c.user_limit)
        .execute(db).await.map_err(d)?;
    Ok(())
}

/// POST /v1/oauth/register (RFC 7591). Errors are `(400, "code|description")` in OAuth's own shape.
pub async fn register_client(db: &PgPool, body: &Value) -> Res {
    let uris: Vec<String> = body["redirect_uris"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect::<Vec<_>>()).filter(|v| v.len() == body["redirect_uris"].as_array().map(|a| a.len()).unwrap_or(0)).unwrap_or_default();
    if uris.is_empty() || uris.len() > MAX_REDIRECTS || !uris.iter().all(|u| ok_redirect(u)) {
        return Err(oerr("invalid_redirect_uri", "redirect_uris must be 1 to 10 https (or loopback http) URLs"));
    }
    let raw = body["client_name"].as_str().unwrap_or("AI assistant").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect::<String>();
    let raw = if raw.is_empty() { "AI assistant".to_string() } else { raw };
    let name = verified_name(&raw, &uris);
    let now = now_iso();
    let client = ClientRow { client_id: format!("pcl_{}", compact_uuid()), client_name: name, redirect_uris: uris, created_at: now, owner_user_id: None, website: None, deleted_at: None, publishable_key: None, secret_key_hash: None, secret_key_prefix: None, google_client_ids: vec![], user_limit: None };
    insert_client(db, &client).await?;
    Ok(json!({
        "client_id": client.client_id, "client_name": client.client_name, "redirect_uris": client.redirect_uris, "created_at": client.created_at,
        "client_id_issued_at": chrono::Utc::now().timestamp(),
        "token_endpoint_auth_method": "none", "grant_types": ["authorization_code"], "response_types": ["code"], "scope": ALL_SCOPES.join(" "),
    }))
}

/// GET /v1/oauth/client: a registered client's public name for the consent page.
pub async fn get_client(db: &PgPool, client_id: &str) -> Result<Option<Value>, Fail> {
    Ok(client_by_id(db, client_id).await?.map(|c| json!({ "client_id": c.client_id, "client_name": c.client_name, "redirect_uris": c.redirect_uris })))
}

fn pkce_challenge_ok(c: &str) -> bool {
    (43..=128).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// POST /v1/me/oauth/approve: the signed-in person (browser session, not a key) approves a client.
#[allow(clippy::too_many_arguments)]
pub async fn approve(db: &PgPool, token: &str, client_id: &str, redirect_uri: &str, code_challenge: &str, code_challenge_method: Option<&str>, scope: Option<&str>, state: Option<&str>) -> Res {
    let a = resolve_auth(db, token).await.map_err(|(s, _)| if s < 500 { fail("UNAUTHORIZED", "sign in to approve") } else { (s, String::new()) })?.ok_or_else(|| fail("UNAUTHORIZED", "sign in to approve"))?;
    if a.via != Via::Session {
        return Err(fail("FORBIDDEN", "approve from a signed-in browser session"));
    }
    let client = client_by_id(db, client_id).await?.ok_or_else(|| fail("INVALID_REQUEST", "unknown client_id"))?;
    if !client.redirect_uris.iter().any(|u| u == redirect_uri) {
        return Err(fail("INVALID_REQUEST", "redirect_uri is not registered for this client"));
    }
    if code_challenge_method.unwrap_or("S256") != "S256" || !pkce_challenge_ok(code_challenge) {
        return Err(fail("INVALID_REQUEST", "PKCE with code_challenge_method=S256 is required"));
    }
    let (raw, hash) = random_token("pc_");
    sqlx::query("INSERT INTO psx_oauth_codes (code_hash, user_id, client_id, redirect_uri, code_challenge, scope, expires_at) VALUES ($1, $2, $3, $4, $5, $6, $7)")
        .bind(&hash).bind(&a.user.id).bind(&client.client_id).bind(redirect_uri).bind(code_challenge).bind(normalise_scope(scope.unwrap_or(""))).bind(iso_in(CODE_TTL_MS))
        .execute(db).await.map_err(d)?;
    let mut back = reqwest::Url::parse(redirect_uri).map_err(|_| fail("INVALID_REQUEST", "redirect_uri is not registered for this client"))?;
    let kept: Vec<(String, String)> = back.query_pairs().filter(|(k, _)| k != "code" && k != "state").map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
    {
        let mut q = back.query_pairs_mut();
        q.clear();
        for (k, v) in &kept {
            q.append_pair(k, v);
        }
        q.append_pair("code", &raw);
        if let Some(s) = state.filter(|s| !s.is_empty()) {
            q.append_pair("state", s);
        }
    }
    Ok(json!({ "data": { "redirect": back.to_string(), "client_name": client.client_name } }))
}

/// POST /v1/oauth/token: code + PKCE verifier become an access token (a scoped pl_live_ key). Errors `(400, "code|description")`.
pub async fn exchange(db: &PgPool, f: &Value) -> Res {
    let s = |k: &str| f[k].as_str().unwrap_or("").to_string();
    if s("grant_type") != "authorization_code" {
        return Err(oerr("unsupported_grant_type", "only authorization_code is supported"));
    }
    let (code, verifier, client_id, redirect_uri) = (s("code"), s("code_verifier"), s("client_id"), s("redirect_uri"));
    if code.is_empty() || verifier.is_empty() || client_id.is_empty() || redirect_uri.is_empty() {
        return Err(oerr("invalid_request", "code, code_verifier, client_id and redirect_uri are required"));
    }
    type CodeRow = (String, String, String, String, String, String, Option<String>, Option<String>);
    let row: Option<CodeRow> = sqlx::query_as("SELECT user_id, client_id, redirect_uri, code_challenge, scope, expires_at, used_at, key_id FROM psx_oauth_codes WHERE code_hash = $1").bind(hash_secret(&code)).fetch_optional(db).await.map_err(d)?;
    let invalid = || oerr("invalid_grant", "code is invalid, used or expired");
    let Some((user_id, row_client, row_redirect, challenge, scope, expires_at, used_at, key_id)) = row else { return Err(invalid()) };
    if used_at.is_some() {
        // A code presented twice was intercepted or replayed: the token it bought is revoked too.
        if let Some(k) = key_id {
            revoke_key_row(db, &k).await?;
        }
        return Err(invalid());
    }
    let expired = chrono::DateTime::parse_from_rfc3339(&expires_at).map(|t| t.timestamp_millis() < chrono::Utc::now().timestamp_millis()).unwrap_or(true);
    if expired {
        return Err(invalid());
    }
    if row_client != client_id || row_redirect != redirect_uri {
        return Err(oerr("invalid_grant", "client_id or redirect_uri does not match the code"));
    }
    if s256(&verifier) != challenge {
        return Err(oerr("invalid_grant", "code_verifier does not match"));
    }
    let new_key = new_key_id();
    // Single use: only the request that flips used_at gets a token.
    let claimed = sqlx::query("UPDATE psx_oauth_codes SET used_at = $2, key_id = $3 WHERE code_hash = $1 AND used_at IS NULL").bind(hash_secret(&code)).bind(now_iso()).bind(&new_key).execute(db).await.map_err(d)?.rows_affected();
    if claimed != 1 {
        return Err(invalid());
    }
    let client = client_by_id(db, &row_client).await?;
    let (raw, hash) = random_token("pl_live_");
    let name = format!("{} (connected {})", client.map(|c| c.client_name).unwrap_or_else(|| "App".into()), &now_iso()[..10]);
    insert_key(db, &new_key, &user_id, &name, &hash, &raw, &perms_for_scope(&scope), Some(&row_client)).await?;
    Ok(json!({ "access_token": raw, "token_type": "Bearer", "scope": scope }))
}

/// Drops codes that expired more than a day ago (run daily from psx/mod.rs).
pub async fn prune_codes(db: &PgPool) -> Result<u64, Fail> {
    let n = sqlx::query("DELETE FROM psx_oauth_codes WHERE expires_at < $1").bind(iso_in(-86_400_000)).execute(db).await.map_err(d)?.rows_affected();
    let m = sqlx::query("DELETE FROM psx_email_codes WHERE created_at < $1").bind(iso_in(-86_400_000)).execute(db).await.map_err(d)?.rows_affected();
    Ok(n + m)
}

// ------------------------------------------- watchlist, profile, digest ---

async fn watch_symbols(db: &PgPool, user_id: &str) -> Result<Vec<(String, String)>, Fail> {
    sqlx::query_as("SELECT symbol, created_at FROM psx_watchlist WHERE user_id = $1 ORDER BY symbol").bind(user_id).fetch_all(db).await.map_err(d)
}

async fn watchlist_json(db: &PgPool, user_id: &str) -> Res {
    let rows = watch_symbols(db, user_id).await?;
    let items: Vec<Value> = rows.iter().map(|(symbol, added)| {
        let company = store::get("companies", symbol);
        let quote = store::get("quotes", symbol);
        json!({
            "symbol": symbol,
            "name": company.as_ref().and_then(|c| c["name"].as_str()),
            "added_at": added,
            "price": quote.as_ref().and_then(|q| q["price"].as_f64()),
            "change_pct": quote.as_ref().and_then(|q| q["change_pct"].as_f64()),
            "as_of": quote.as_ref().and_then(|q| q["timestamp"].as_str()),
            "url": format!("https://psxlens.com/stocks/{symbol}"),
        })
    }).collect();
    Ok(json!({ "data": { "symbols": rows.iter().map(|r| r.0.clone()).collect::<Vec<_>>(), "items": items, "count": items.len(), "max": MAX_WATCH } }))
}

/// Adds or removes a symbol. `web` selects the website's error codes (the API answers FORBIDDEN at the limit).
async fn set_watch_core(db: &PgPool, user_id: &str, symbol: &str, watched: bool, web: bool) -> Result<String, Fail> {
    let sym = portfolio::normalize_symbol(symbol).ok_or_else(|| fail("INVALID_SYMBOL", format!("invalid symbol {symbol}")))?;
    let existing: Option<(String,)> = sqlx::query_as("SELECT symbol FROM psx_watchlist WHERE user_id = $1 AND symbol = $2").bind(user_id).bind(&sym).fetch_optional(db).await.map_err(d)?;
    if watched && existing.is_none() {
        let count = watch_symbols(db, user_id).await?.len() as i64;
        if count >= MAX_WATCH {
            return Err(fail(if web { "LIMIT" } else { "FORBIDDEN" }, format!("a watchlist holds up to {MAX_WATCH} stocks")));
        }
        if store::get("companies", &sym).is_none() {
            return Err(fail("DATA_NOT_FOUND", if web { format!("{sym} is not listed") } else { format!("{sym} is not a listed company we track") }));
        }
        sqlx::query("INSERT INTO psx_watchlist (user_id, symbol, created_at) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING").bind(user_id).bind(&sym).bind(now_iso()).execute(db).await.map_err(d)?;
    }
    if !watched && existing.is_some() {
        sqlx::query("DELETE FROM psx_watchlist WHERE user_id = $1 AND symbol = $2").bind(user_id).bind(&sym).execute(db).await.map_err(d)?;
    }
    Ok(sym)
}

/// GET /v1/me/profile (profile:read).
pub async fn profile(db: &PgPool, token: &str) -> Res {
    let a = require_perm_msg(db, token, PERM_PROFILE_READ).await?;
    let u = &a.user;
    let mut data = json!({ "id": u.id, "email": u.email, "account_type": u.user_type, "created_at": u.created_at });
    if let Some(ext) = u.external_id.as_deref().filter(|e| !e.starts_with("anon:")) {
        data["external_id"] = json!(ext);
    }
    Ok(json!({ "data": data }))
}

async fn require_perm_msg(db: &PgPool, token: &str, perm: &str) -> Result<Auth, Fail> {
    let a = require_auth(db, token).await?;
    if !a.has(perm) {
        return Err(fail("FORBIDDEN", format!("missing permission {perm}: ask the person to approve it when they sign in with PSX Lens")));
    }
    Ok(a)
}

/// GET /v1/me/watchlist (watchlist:read).
pub async fn watchlist(db: &PgPool, token: &str) -> Res {
    let a = require_perm_msg(db, token, PERM_WATCHLIST_READ).await?;
    watchlist_json(db, &a.user.id).await
}

/// POST and DELETE /v1/me/watchlist (watchlist:write).
pub async fn set_watch(db: &PgPool, token: &str, symbol: &str, watched: bool) -> Res {
    let a = require_perm_msg(db, token, PERM_WATCHLIST_WRITE).await?;
    let sym = set_watch_core(db, &a.user.id, symbol, watched, false).await?;
    Ok(json!({ "data": { "symbol": sym, "watched": watched } }))
}

/// The day's news on the stocks a person follows or holds, from the in-memory quotes and announcements.
pub async fn digest_for(db: &PgPool, user_id: &str) -> Result<Value, Fail> {
    let watched: Vec<String> = watch_symbols(db, user_id).await?.into_iter().map(|r| r.0).collect();
    let held = portfolio::held_symbols(db, user_id).await?;
    let mut symbols: Vec<String> = vec![];
    for s in held.iter().chain(watched.iter()) {
        if !symbols.contains(s) {
            symbols.push(s.clone());
        }
    }
    symbols.truncate(80);
    let today = portfolio::karachi_today();
    let since = crate::psx::calendar::add_days(&today, -3);
    let mut items: Vec<(bool, f64, Value)> = vec![];
    for symbol in &symbols {
        let quote = store::get("quotes", symbol);
        let company = store::get("companies", symbol);
        let chg = quote.as_ref().and_then(|q| q["change_pct"].as_f64());
        let price = quote.as_ref().and_then(|q| q["price"].as_f64());
        let mut events: Vec<(u8, &str, String)> = vec![];
        if let Some(c) = chg.filter(|c| c.abs() >= 5.0) {
            events.push((2, "big_move", format!("{} {:.1}% in the last session.", if c > 0.0 { "Rose" } else { "Fell" }, c.abs())));
        }
        let info = portfolio::quote_info(symbol);
        if let Some((per_share, _, _)) = info.ex_dividend {
            events.push((1, "ex_dividend", format!("Went ex-dividend (Rs {per_share} a share): buyers from now on miss this payout, and the price drop is expected.")));
        } else if quote.as_ref().and_then(|q| q["marker"].as_str()).map(|m| m.eq_ignore_ascii_case("XD")).unwrap_or(false) {
            events.push((1, "ex_dividend", "Went ex-dividend: buyers from now on miss this payout, and the price drop is expected.".into()));
        }
        if let (Some(p), Some(h)) = (price, quote.as_ref().and_then(|q| q["high_52"].as_f64())) {
            if p >= h * 0.99 {
                events.push((3, "high_52w", "At its 52-week high.".into()));
            }
        }
        if let (Some(p), Some(l)) = (price, quote.as_ref().and_then(|q| q["low_52"].as_f64())) {
            if p <= l * 1.01 {
                events.push((3, "low_52w", "At its 52-week low.".into()));
            }
        }
        let anns: Vec<_> = store::prefix("announcements", &format!("{symbol}|")).into_iter().filter(|a| a["announcement_date"].as_str().map(|d| d >= since.as_str()).unwrap_or(false)).collect();
        for a in anns.iter().rev().take(3) {
            events.push((4, "announcement", format!("Filed: {}", a["title"].as_str().unwrap_or(""))));
        }
        events.sort_by_key(|e| e.0);
        let has = !events.is_empty();
        items.push((has, chg.unwrap_or(0.0).abs(), json!({
            "symbol": symbol, "name": company.as_ref().and_then(|c| c["name"].as_str()), "held": held.contains(symbol), "watched": watched.contains(symbol),
            "price": price, "change_pct": chg,
            "events": events.iter().map(|e| json!({ "kind": e.1, "text": e.2 })).collect::<Vec<_>>(),
        })));
    }
    items.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal)));
    let with_news = items.iter().filter(|i| i.0).count();
    let n = items.len();
    let stocks = if n == 1 { "stock" } else { "stocks" };
    let headline = if n == 0 {
        "Add stocks to your watchlist, or record a holding, to see what changes on them each day.".to_string()
    } else if with_news == 0 {
        format!("Nothing notable on your {n} {stocks} today.")
    } else {
        format!("{with_news} of your {n} {stocks} {} news today.", if with_news == 1 { "has" } else { "have" })
    };
    Ok(json!({
        "as_of": today, "count": n, "with_news": with_news, "headline": headline,
        "items": items.into_iter().map(|i| i.2).collect::<Vec<_>>(),
        "note": "Prices are read once a day after the 15:30 PKT close. Announcements cover the last three days.",
    }))
}

/// GET /v1/me/digest (watchlist:read).
pub async fn digest(db: &PgPool, token: &str) -> Res {
    let a = require_perm_msg(db, token, PERM_WATCHLIST_READ).await?;
    Ok(json!({ "data": digest_for(db, &a.user.id).await? }))
}

// -------------------------------------------------- connected apps, apps ---

async fn session_auth(db: &PgPool, token: &str, msg: &str) -> Result<Auth, Fail> {
    let a = require_auth(db, token).await?;
    if a.via != Via::Session {
        return Err(fail("FORBIDDEN", msg));
    }
    Ok(a)
}

/// GET /v1/me/apps: the apps a person connected (keys issued through OAuth).
pub async fn connected_apps(db: &PgPool, token: &str) -> Res {
    let a = session_auth(db, token, "manage connected apps from a signed-in browser").await?;
    let keys = keys_of(db, &a.user.id).await?;
    let mut by: BTreeMap<String, (Vec<String>, String, Option<String>)> = BTreeMap::new();
    for k in keys.iter().filter(|k| k.revoked_at.is_none()) {
        let Some(cid) = &k.client_id else { continue };
        let e = by.entry(cid.clone()).or_insert_with(|| (vec![], k.created_at.clone(), None));
        e.0.extend(k.permissions.iter().cloned());
        if k.created_at < e.1 {
            e.1 = k.created_at.clone();
        }
        if k.last_used_at > e.2 {
            e.2 = k.last_used_at.clone();
        }
    }
    let mut out: Vec<Value> = vec![];
    for (cid, (mut perms, connected, last)) in by {
        perms.sort();
        perms.dedup();
        let name: Option<(String,)> = sqlx::query_as("SELECT client_name FROM psx_oauth_clients WHERE client_id = $1").bind(&cid).fetch_optional(db).await.map_err(d)?;
        out.push(json!({ "client_id": cid, "permissions": perms, "connected_at": connected, "last_used_at": last, "name": name.map(|n| n.0).unwrap_or_else(|| "App".into()) }));
    }
    out.sort_by(|x, y| y["connected_at"].as_str().cmp(&x["connected_at"].as_str()));
    Ok(json!({ "data": out }))
}

/// DELETE /v1/me/apps/{client_id}.
pub async fn disconnect_app(db: &PgPool, token: &str, client_id: &str) -> Res {
    let a = session_auth(db, token, "manage connected apps from a signed-in browser").await?;
    let n = sqlx::query("UPDATE psx_api_keys SET revoked_at = $3 WHERE user_id = $1 AND client_id = $2 AND revoked_at IS NULL").bind(&a.user.id).bind(client_id).bind(now_iso()).execute(db).await.map_err(d)?.rows_affected();
    if n == 0 {
        return Err(fail("DATA_NOT_FOUND", "no connected app with that id"));
    }
    Ok(json!({ "data": { "disconnected": true, "client_id": client_id, "revoked_keys": n } }))
}

async fn owned_apps(db: &PgPool, user_id: &str) -> Result<Vec<ClientRow>, Fail> {
    sqlx::query_as::<_, ClientRow>(client_select!("WHERE owner_user_id = $1 AND deleted_at IS NULL ORDER BY created_at DESC")).bind(user_id).fetch_all(db).await.map_err(d)
}

async fn owned_app(db: &PgPool, user_id: &str, client_id: &str) -> Result<ClientRow, Fail> {
    owned_apps(db, user_id).await?.into_iter().find(|c| c.client_id == client_id).ok_or_else(|| fail("DATA_NOT_FOUND", "no app with that id on your account"))
}

async fn dashboard_user(db: &PgPool, token: &str) -> Result<String, Fail> {
    Ok(session_auth(db, token, "manage your apps from the developer dashboard, signed in").await?.user.id)
}

/// Developer dashboard: apps a developer registered and how many people use each.
pub async fn my_apps(db: &PgPool, token: &str) -> Res {
    let uid = dashboard_user(db, token).await?;
    let apps = owned_apps(db, &uid).await?;
    let mut out = vec![];
    for c in &apps {
        let (connected, last): (i64, Option<String>) = sqlx::query_as("SELECT count(DISTINCT user_id), max(last_used_at) FROM psx_api_keys WHERE client_id = $1 AND revoked_at IS NULL").bind(&c.client_id).fetch_one(db).await.map_err(d)?;
        let (app_users,): (i64,) = sqlx::query_as("SELECT count(*) FROM psx_users WHERE app_client_id = $1 AND status = 'active'").bind(&c.client_id).fetch_one(db).await.map_err(d)?;
        out.push(json!({
            "client_id": c.client_id, "name": c.client_name, "website": c.website, "redirect_uris": c.redirect_uris, "created_at": c.created_at,
            "connected_users": connected, "last_used_at": last, "publishable_key": c.publishable_key, "secret_key_prefix": c.secret_key_prefix,
            "google_client_ids": c.google_client_ids, "user_limit": c.limit(), "app_users": app_users,
        }));
    }
    Ok(json!({ "data": out, "max": MAX_APPS }))
}

pub async fn create_app(db: &PgPool, token: &str, name: &str, redirect_uris: &[String], website: Option<&str>) -> Res {
    let uid = dashboard_user(db, token).await?;
    if owned_apps(db, &uid).await?.len() >= MAX_APPS {
        return Err(fail("FORBIDDEN", format!("up to {MAX_APPS} apps per account")));
    }
    let raw: String = name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
    if raw.is_empty() {
        return Err(fail("INVALID_REQUEST", "give your app a name"));
    }
    let uris: Vec<String> = redirect_uris.iter().map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
    if uris.is_empty() || uris.len() > 10 || !uris.iter().all(|u| ok_redirect(u)) {
        return Err(fail("INVALID_REQUEST", "add 1 to 10 return addresses: https, or http on localhost while you build"));
    }
    let mut site: Option<String> = None;
    if let Some(w) = website.map(str::trim).filter(|w| !w.is_empty()) {
        match reqwest::Url::parse(w) {
            Ok(u) if u.scheme() == "https" || u.scheme() == "http" => site = Some(u.to_string().chars().take(200).collect()),
            _ => return Err(fail("INVALID_REQUEST", "the website must be a full address, like https://myapp.example")),
        }
    }
    let app = ClientRow {
        client_id: format!("pcl_{}", compact_uuid()), client_name: verified_name(&raw, &uris), redirect_uris: uris.clone(), created_at: now_iso(), owner_user_id: Some(uid),
        website: site.clone(), deleted_at: None, publishable_key: Some(format!("pk_app_{}", compact_uuid())), secret_key_hash: None, secret_key_prefix: None, google_client_ids: vec![], user_limit: Some(DEFAULT_USER_LIMIT as i32),
    };
    insert_client(db, &app).await?;
    Ok(json!({ "data": { "client_id": app.client_id, "name": app.client_name, "redirect_uris": uris, "website": site, "created_at": app.created_at } }))
}

pub async fn update_app(db: &PgPool, token: &str, client_id: &str, name: Option<&str>, redirect_uris: Option<&[String]>) -> Res {
    let uid = dashboard_user(db, token).await?;
    let app = owned_app(db, &uid, client_id).await?;
    let mut updated: Vec<&str> = vec![];
    let uris: Option<Vec<String>> = redirect_uris.map(|u| u.iter().map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect());
    if let Some(u) = &uris {
        if u.is_empty() || u.len() > 10 || !u.iter().all(|x| ok_redirect(x)) {
            return Err(fail("INVALID_REQUEST", "add 1 to 10 return addresses: https, or http on localhost"));
        }
        sqlx::query("UPDATE psx_oauth_clients SET redirect_uris = $2 WHERE client_id = $1").bind(client_id).bind(u).execute(db).await.map_err(d)?;
        updated.push("redirect_uris");
    }
    let new_name = if let Some(n) = name {
        let raw: String = n.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
        if raw.is_empty() {
            return Err(fail("INVALID_REQUEST", "give your app a name"));
        }
        Some(verified_name(&raw, uris.as_deref().unwrap_or(&app.redirect_uris)))
    } else {
        uris.as_ref().map(|u| verified_name(app.client_name.trim_end_matches(" (unverified)"), u))
    };
    if let Some(n) = new_name {
        sqlx::query("UPDATE psx_oauth_clients SET client_name = $2 WHERE client_id = $1").bind(client_id).bind(n).execute(db).await.map_err(d)?;
        updated.push("client_name");
    }
    Ok(json!({ "data": { "client_id": client_id, "updated": updated } }))
}

/// Deletes an app: it can no longer sign anyone in and every token for it stops working.
pub async fn delete_app(db: &PgPool, token: &str, client_id: &str) -> Res {
    let uid = dashboard_user(db, token).await?;
    let app = owned_app(db, &uid, client_id).await?;
    let now = now_iso();
    sqlx::query("UPDATE psx_oauth_clients SET deleted_at = $2 WHERE client_id = $1").bind(&app.client_id).bind(&now).execute(db).await.map_err(d)?;
    let revoked = sqlx::query("UPDATE psx_api_keys SET revoked_at = $2 WHERE client_id = $1 AND revoked_at IS NULL").bind(&app.client_id).bind(&now).execute(db).await.map_err(d)?.rows_affected();
    let (all,): (i64,) = sqlx::query_as("SELECT count(*) FROM psx_users WHERE app_client_id = $1").bind(&app.client_id).fetch_one(db).await.map_err(d)?;
    sqlx::query("UPDATE psx_users SET status = 'disabled', last_seen = $2 WHERE app_client_id = $1 AND status = 'active'").bind(&app.client_id).bind(&now).execute(db).await.map_err(d)?;
    Ok(json!({ "data": { "deleted": true, "client_id": app.client_id, "revoked_tokens": revoked, "disabled_app_users": all } }))
}

/// Creates or replaces an app's server secret (shown once).
pub async fn rotate_app_secret(db: &PgPool, token: &str, client_id: &str) -> Res {
    let uid = dashboard_user(db, token).await?;
    let app = owned_app(db, &uid, client_id).await?;
    let (raw, hash) = random_token("sk_app_");
    sqlx::query("UPDATE psx_oauth_clients SET secret_key_hash = $2, secret_key_prefix = $3 WHERE client_id = $1").bind(client_id).bind(&hash).bind(raw.chars().take(14).collect::<String>()).execute(db).await.map_err(d)?;
    ensure_publishable(db, &app).await?;
    Ok(json!({ "data": { "client_id": app.client_id, "secret_key": raw, "note": "shown once: store it on your server, never inside an app" } }))
}

async fn ensure_publishable(db: &PgPool, app: &ClientRow) -> Result<(), Fail> {
    if app.publishable_key.is_none() {
        sqlx::query("UPDATE psx_oauth_clients SET publishable_key = $2, user_limit = COALESCE(user_limit, $3) WHERE client_id = $1").bind(&app.client_id).bind(format!("pk_app_{}", compact_uuid())).bind(DEFAULT_USER_LIMIT as i32).execute(db).await.map_err(d)?;
    }
    Ok(())
}

fn google_client_id_ok(x: &str) -> bool {
    let l = x.to_lowercase();
    l.strip_suffix(".apps.googleusercontent.com").map(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit() || b.is_ascii_lowercase() || b == b'-')).unwrap_or(false)
}

/// The Google OAuth client ids whose ID tokens this app accepts.
pub async fn set_app_google_clients(db: &PgPool, token: &str, client_id: &str, ids: &[String]) -> Res {
    let uid = dashboard_user(db, token).await?;
    let app = owned_app(db, &uid, client_id).await?;
    let mut clean: Vec<String> = vec![];
    for x in ids.iter().map(|x| x.trim().to_string()).filter(|x| !x.is_empty()) {
        if !clean.contains(&x) {
            clean.push(x);
        }
    }
    if clean.len() > 10 || !clean.iter().all(|x| google_client_id_ok(x)) {
        return Err(fail("INVALID_REQUEST", "Google client ids look like 1234-abc.apps.googleusercontent.com (up to 10)"));
    }
    sqlx::query("UPDATE psx_oauth_clients SET google_client_ids = $2 WHERE client_id = $1").bind(client_id).bind(&clean).execute(db).await.map_err(d)?;
    ensure_publishable(db, &app).await?;
    Ok(json!({ "data": { "client_id": app.client_id, "google_client_ids": clean } }))
}

// ------------------------------------------------------------- app users ---

async fn app_by_publishable(db: &PgPool, key: &str) -> Result<ClientRow, Fail> {
    if !key.starts_with("pk_app_") {
        return Err(fail("UNAUTHORIZED", "unknown publishable key"));
    }
    sqlx::query_as::<_, ClientRow>(client_select!("WHERE publishable_key = $1 AND deleted_at IS NULL")).bind(key).fetch_optional(db).await.map_err(d)?.ok_or_else(|| fail("UNAUTHORIZED", "unknown publishable key"))
}

async fn app_by_secret(db: &PgPool, secret: &str) -> Result<ClientRow, Fail> {
    if !secret.starts_with("sk_app_") {
        return Err(fail("UNAUTHORIZED", "unknown app secret"));
    }
    sqlx::query_as::<_, ClientRow>(client_select!("WHERE secret_key_hash = $1 AND deleted_at IS NULL")).bind(hash_secret(secret)).fetch_optional(db).await.map_err(d)?.ok_or_else(|| fail("UNAUTHORIZED", "unknown app secret"))
}

async fn app_user(db: &PgPool, app: &ClientRow, external_id: &str) -> Result<Option<User>, Fail> {
    sqlx::query_as::<_, User>(user_select!("WHERE app_client_id = $1 AND external_id = $2 LIMIT 1")).bind(&app.client_id).bind(external_id).fetch_optional(db).await.map_err(d)
}

/// The app's user with this id, created if new (within the app's user cap). The bool is "created".
async fn find_or_create_app_user(db: &PgPool, app: &ClientRow, external_id: &str, email: Option<&str>) -> Result<(User, bool), Fail> {
    if let Some(u) = app_user(db, app, external_id).await? {
        if u.status != "active" {
            return Err(fail("FORBIDDEN", "this user was deleted by the app"));
        }
        return Ok((u, false));
    }
    let (count,): (i64,) = sqlx::query_as("SELECT count(*) FROM psx_users WHERE app_client_id = $1").bind(&app.client_id).fetch_one(db).await.map_err(d)?;
    if count >= app.limit() {
        return Err(fail("FORBIDDEN", format!("this app has reached its limit of {} users during the free beta; contact PSX Lens to raise it", app.limit())));
    }
    let mut u = new_user("app", email);
    u.app_client_id = Some(app.client_id.clone());
    u.external_id = Some(external_id.to_string());
    insert_user(db, &u).await?;
    Ok((u, true))
}

/// A fresh token for an app user; the oldest beyond the per-user cap are revoked.
async fn issue_app_token(db: &PgPool, app: &ClientRow, user: &User, label: &str) -> Result<Value, Fail> {
    let keys = keys_of(db, &user.id).await?;
    let live: Vec<&KeyRow> = keys.iter().filter(|k| k.revoked_at.is_none()).collect();
    let drop = live.len().saturating_sub(MAX_TOKENS_PER_APP_USER - 1);
    for k in live.iter().take(drop) {
        revoke_key_row(db, &k.id).await?;
    }
    let (raw, hash) = random_token("pl_live_");
    let id = new_key_id();
    insert_key(db, &id, &user.id, &format!("{} ({label})", app.client_name), &hash, &raw, &perms_vec(APP_USER_PERMS), Some(&app.client_id)).await?;
    Ok(json!({ "access_token": raw, "token_type": "Bearer", "token_id": id, "user_id": user.id, "permissions": APP_USER_PERMS }))
}

fn merge(mut base: Value, extra: Value) -> Value {
    if let (Some(b), Some(e)) = (base.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            b.insert(k.clone(), v.clone());
        }
    }
    base
}

/// Publishable key: a new anonymous account for this device.
pub async fn app_sign_in_anonymous(db: &PgPool, publishable_key: &str) -> Res {
    let app = app_by_publishable(db, publishable_key).await?;
    let (user, _) = find_or_create_app_user(db, &app, &format!("anon:{}", compact_uuid()), None).await?;
    let t = issue_app_token(db, &app, &user, "anonymous device").await?;
    Ok(json!({ "data": merge(t, json!({ "created": true, "external_id": user.external_id })) }))
}

/// Publishable key plus a Google ID token from the app's own Google sign-in.
pub async fn app_sign_in_google(db: &PgPool, publishable_key: &str, id_token: &str) -> Res {
    if id_token.is_empty() {
        return Err(fail("INVALID_REQUEST", "send the id_token your app received from Google Sign-In"));
    }
    let app = app_by_publishable(db, publishable_key).await?;
    if app.google_client_ids.is_empty() {
        return Err(fail("FORBIDDEN", "add your Google client id to this app in the developer dashboard first"));
    }
    let g = verify_google_id_token(id_token, &app.google_client_ids).await?;
    let (user, created) = find_or_create_app_user(db, &app, &format!("google:{}", g.sub), g.email.as_deref()).await?;
    if let Some(email) = g.email.as_deref().filter(|e| user.email.as_deref() != Some(*e)) {
        sqlx::query("UPDATE psx_users SET email = $2 WHERE id = $1").bind(&user.id).bind(email).execute(db).await.map_err(d)?;
    }
    let t = issue_app_token(db, &app, &user, "Google sign-in").await?;
    Ok(json!({ "data": merge(t, json!({ "created": created, "external_id": user.external_id })) }))
}

fn ext_id(raw: &str) -> String {
    raw.trim().chars().take(128).collect()
}

fn simple_email_ok(e: &str) -> bool {
    let mut parts = e.splitn(2, '@');
    let (l, r) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    !l.is_empty() && !r.is_empty() && !r.contains('@') && !e.chars().any(char::is_whitespace)
}

/// Server secret: create (or find) a user by the app's own id and return a token.
pub async fn app_server_token(db: &PgPool, secret: &str, external_id: &str, email: Option<&str>) -> Res {
    let app = app_by_secret(db, secret).await?;
    let id = ext_id(external_id);
    if id.is_empty() || id.starts_with("anon:") || id.starts_with("google:") || id.starts_with("email:") {
        return Err(fail("INVALID_REQUEST", "external_id must be your own id for the user (up to 128 characters)"));
    }
    let email = email.filter(|e| simple_email_ok(e)).map(|e| e.chars().take(200).collect::<String>());
    let (user, created) = find_or_create_app_user(db, &app, &id, email.as_deref()).await?;
    let t = issue_app_token(db, &app, &user, "server").await?;
    Ok(json!({ "data": merge(t, json!({ "created": created, "external_id": id })) }))
}

pub async fn app_server_list_users(db: &PgPool, secret: &str) -> Res {
    let app = app_by_secret(db, secret).await?;
    let users = sqlx::query_as::<_, User>(user_select!("WHERE app_client_id = $1 AND status = 'active' ORDER BY created_at")).bind(&app.client_id).fetch_all(db).await.map_err(d)?;
    Ok(json!({
        "data": users.iter().map(|x| json!({ "user_id": x.id, "external_id": x.external_id, "email": x.email, "created_at": x.created_at, "last_seen": x.last_seen })).collect::<Vec<_>>(),
        "count": users.len(), "limit": app.limit(),
    }))
}

/// Deletes one of the app's users: watchlist, portfolios, trades and tokens go.
pub async fn app_server_delete_user(db: &PgPool, secret: &str, external_id: &str) -> Res {
    let app = app_by_secret(db, secret).await?;
    let user = app_user(db, &app, &ext_id(external_id)).await?.filter(|u| u.status == "active").ok_or_else(|| fail("DATA_NOT_FOUND", "no such user in this app"))?;
    let uid = &user.id;
    sqlx::query("DELETE FROM psx_watchlist WHERE user_id = $1").bind(uid).execute(db).await.map_err(d)?;
    sqlx::query("DELETE FROM psx_portfolio_transactions WHERE portfolio_id IN (SELECT id FROM psx_portfolios WHERE user_id = $1)").bind(uid).execute(db).await.map_err(d)?;
    sqlx::query("DELETE FROM psx_portfolios WHERE user_id = $1").bind(uid).execute(db).await.map_err(d)?;
    let now = now_iso();
    sqlx::query("UPDATE psx_api_keys SET revoked_at = $2 WHERE user_id = $1 AND revoked_at IS NULL").bind(uid).bind(&now).execute(db).await.map_err(d)?;
    sqlx::query("UPDATE psx_users SET status = 'disabled', last_seen = $2, email = NULL WHERE id = $1").bind(uid).bind(&now).execute(db).await.map_err(d)?;
    Ok(json!({ "data": { "deleted": true, "external_id": user.external_id } }))
}

// ------------------------------------------------------ email sign-in ------

const EMAIL_CODE_TTL_MS: i64 = 10 * 60_000;
const CODES_PER_EMAIL_HOUR: usize = 3;
const CODE_TRIES: i32 = 5;
const APP_CODES_PER_DAY: i64 = 200;

/// Lowercased email when it looks like one (and is at most 200 characters).
pub fn normalise_email(raw: &str) -> Option<String> {
    let e = raw.trim().to_lowercase();
    if e.len() > 200 || !simple_email_ok(&e) {
        return None;
    }
    let domain = e.split('@').nth(1)?;
    let ok = domain.char_indices().any(|(i, c)| c == '.' && i > 0 && i + 1 < domain.len());
    ok.then_some(e)
}

fn code_hash(app: &str, email: &str, code: &str) -> String {
    hash_secret(&format!("{app}|{email}|{code}"))
}

/// POST /v1/apps/users/email/start: makes a code within the limits and emails it.
pub async fn app_email_start(db: &PgPool, publishable_key: &str, email: &str) -> Res {
    if !email_configured() {
        return Err(fail("SOURCE_UNAVAILABLE", "email sign-in is not available right now"));
    }
    let app = app_by_publishable(db, publishable_key).await?;
    let email = normalise_email(email).ok_or_else(|| fail("INVALID_REQUEST", "that does not look like an email address"))?;
    let hour_ago = iso_in(-3_600_000);
    let recent: Vec<(String,)> = sqlx::query_as("SELECT created_at FROM psx_email_codes WHERE app_client_id = $1 AND email = $2 AND created_at > $3").bind(&app.client_id).bind(&email).bind(&hour_ago).fetch_all(db).await.map_err(d)?;
    if recent.len() >= CODES_PER_EMAIL_HOUR {
        return Err(fail("RATE_LIMITED", "too many codes for this email; try again in an hour"));
    }
    let (today,): (i64,) = sqlx::query_as("SELECT count(*) FROM psx_email_codes WHERE app_client_id = $1 AND created_at >= $2").bind(&app.client_id).bind(iso_in(-86_400_000)).fetch_one(db).await.map_err(d)?;
    if today >= APP_CODES_PER_DAY {
        return Err(fail("RATE_LIMITED", format!("this app has sent its {APP_CODES_PER_DAY} sign-in emails for today during the free beta")));
    }
    if app_user(db, &app, &format!("email:{email}")).await?.is_none() {
        let (count,): (i64,) = sqlx::query_as("SELECT count(*) FROM psx_users WHERE app_client_id = $1").bind(&app.client_id).fetch_one(db).await.map_err(d)?;
        if count >= app.limit() {
            return Err(fail("FORBIDDEN", "this app has reached its user limit during the free beta"));
        }
    }
    // Earlier codes for this email stop working once a new one is sent.
    sqlx::query("UPDATE psx_email_codes SET used_at = $3 WHERE app_client_id = $1 AND email = $2 AND used_at IS NULL").bind(&app.client_id).bind(&email).bind(now_iso()).execute(db).await.map_err(d)?;
    let mut n = [0u8; 4];
    getrandom::fill(&mut n).expect("random");
    let code = format!("{:06}", u32::from_le_bytes(n) % 1_000_000);
    let (code_id,): (i64,) = sqlx::query_as("INSERT INTO psx_email_codes (app_client_id, email, code_hash, created_at, expires_at, attempts) VALUES ($1, $2, $3, $4, $5, 0) RETURNING id")
        .bind(&app.client_id).bind(&email).bind(code_hash(&app.client_id, &email, &code)).bind(now_iso()).bind(iso_in(EMAIL_CODE_TTL_MS)).fetch_one(db).await.map_err(d)?;
    let app_name = app.client_name.trim_end_matches(" (unverified)").to_string();
    let text = format!("Your sign-in code for {app_name} is {code}\n\nIt works for 10 minutes. If you did not ask for it, you can ignore this email.\n\n{app_name} keeps your watchlist and portfolio with PSX Lens (psxlens.com).");
    if let Err(e) = send_email(&email, &format!("{code} is your sign-in code for {app_name}"), &text).await {
        tracing::warn!(error = %e, "psx sign-in email");
        sqlx::query("UPDATE psx_email_codes SET used_at = $2 WHERE id = $1 AND used_at IS NULL").bind(code_id).bind(now_iso()).execute(db).await.map_err(d)?;
        return Err(fail("SOURCE_UNAVAILABLE", "the sign-in email could not be sent; try again shortly"));
    }
    Ok(json!({ "data": { "sent": true, "email": email, "expires_in_seconds": EMAIL_CODE_TTL_MS / 1000 } }))
}

/// POST /v1/apps/users/email/verify: a 6 digit code becomes an app user token.
pub async fn app_email_verify(db: &PgPool, publishable_key: &str, email: &str, code: &str) -> Res {
    let app = app_by_publishable(db, publishable_key).await?;
    let email = normalise_email(email);
    let code: String = code.split_whitespace().collect();
    let (Some(email), true) = (email, code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit())) else {
        return Err(fail("INVALID_REQUEST", "send the email and the 6 digit code"));
    };
    let live: Option<(i64, String, i32)> = sqlx::query_as("SELECT id, code_hash, attempts FROM psx_email_codes WHERE app_client_id = $1 AND email = $2 AND used_at IS NULL AND expires_at > $3 ORDER BY created_at DESC LIMIT 1").bind(&app.client_id).bind(&email).bind(now_iso()).fetch_optional(db).await.map_err(d)?;
    let Some((id, want, attempts)) = live else { return Err(fail("UNAUTHORIZED", "the code has expired or was already used; ask for a new one")) };
    if !secret_equals(&code_hash(&app.client_id, &email, &code), &want) {
        let attempts = attempts + 1;
        if attempts >= CODE_TRIES {
            sqlx::query("UPDATE psx_email_codes SET attempts = $2, used_at = $3 WHERE id = $1").bind(id).bind(attempts).bind(now_iso()).execute(db).await.map_err(d)?;
        } else {
            sqlx::query("UPDATE psx_email_codes SET attempts = $2 WHERE id = $1").bind(id).bind(attempts).execute(db).await.map_err(d)?;
        }
        return Err(fail("UNAUTHORIZED", if attempts >= CODE_TRIES { "too many wrong codes; ask for a new one" } else { "that code is not right" }));
    }
    let used = sqlx::query("UPDATE psx_email_codes SET used_at = $2 WHERE id = $1 AND used_at IS NULL").bind(id).bind(now_iso()).execute(db).await.map_err(d)?.rows_affected();
    if used != 1 {
        return Err(fail("UNAUTHORIZED", "the code has expired or was already used; ask for a new one"));
    }
    let (user, created) = find_or_create_app_user(db, &app, &format!("email:{email}"), Some(&email)).await?;
    let t = issue_app_token(db, &app, &user, "email sign-in").await?;
    Ok(json!({ "data": merge(t, json!({ "created": created, "external_id": user.external_id })) }))
}

// ---------------------------------------------- portfolio API (me.ts) ------

async fn portfolio_summary(db: &PgPool, token: &str, pid: Option<&str>) -> Result<(Auth, PortfolioRow, Value), Fail> {
    let a = require_perm(db, token, PERM_PORTFOLIO_READ).await?;
    let p = portfolio::pick_portfolio(db, &a.user.id, pid).await?;
    let s = portfolio::summary_for(db, &p).await?;
    Ok((a, p, s))
}

pub async fn my_portfolio(db: &PgPool, token: &str, pid: Option<&str>) -> Res {
    let (a, p, s) = portfolio_summary(db, token, pid).await?;
    Ok(json!({ "data": s, "metadata": { "user_id": a.user.id, "portfolio": { "id": p.id, "name": p.name }, "as_of": now_iso() } }))
}

pub async fn my_holdings(db: &PgPool, token: &str, pid: Option<&str>) -> Res {
    Ok(json!({ "data": portfolio_summary(db, token, pid).await?.2["holdings"] }))
}

pub async fn my_allocation(db: &PgPool, token: &str, pid: Option<&str>) -> Res {
    let s = portfolio_summary(db, token, pid).await?.2;
    Ok(json!({ "data": { "by_holding": s["allocation"], "by_sector": s["sector_allocation"] } }))
}

pub async fn my_performance(db: &PgPool, token: &str, pid: Option<&str>) -> Res {
    let s = portfolio_summary(db, token, pid).await?.2;
    Ok(json!({ "data": { "market_value": s["market_value"], "cost_basis": s["cost_basis"], "unrealized_pnl": s["unrealized_pnl"], "realized_pnl": s["realized_pnl"], "return_pct": s["return_pct"], "dividend_income": s["dividend_income"] } }))
}

pub async fn my_dividends(db: &PgPool, token: &str, pid: Option<&str>) -> Res {
    let s = portfolio_summary(db, token, pid).await?.2;
    let holdings: Vec<Value> = s["holdings"].as_array().map(|h| h.iter().map(|x| json!({ "symbol": x["symbol"], "dividend_income": x["dividend_income"] })).collect()).unwrap_or_default();
    Ok(json!({ "data": { "dividend_income": s["dividend_income"], "current_yield": s["current_yield"], "yield_on_cost": s["yield_on_cost"], "holdings": holdings } }))
}

pub async fn analyze_portfolio(db: &PgPool, token: &str, pid: Option<&str>) -> Res {
    let s = portfolio_summary(db, token, pid).await?.2;
    Ok(portfolio::analyze(&s))
}

pub async fn list_transactions(db: &PgPool, token: &str, pid: Option<&str>) -> Res {
    let a = require_perm(db, token, PERM_PORTFOLIO_READ).await?;
    let p = portfolio::pick_portfolio(db, &a.user.id, pid).await?;
    let rows = portfolio::ledger_of(db, &p.id).await?;
    Ok(json!({ "data": rows.iter().map(portfolio::Txn::json).collect::<Vec<_>>() }))
}

/// POST /v1/me/transactions.
#[allow(clippy::too_many_arguments)]
pub async fn add_transaction(db: &PgPool, token: &str, body: &Value, pid: Option<&str>) -> Res {
    let a = require_perm(db, token, PERM_PORTFOLIO_WRITE).await?;
    let kind = body["type"].as_str().or_else(|| body["action"].as_str()).unwrap_or("");
    let opt = |k: &str| if body[k].is_null() { None } else { portfolio::jnum(&body[k]) };
    let t = portfolio::add_transaction_op(db, &a.user.id, pid, body["symbol"].as_str().unwrap_or(""), kind, portfolio::jnum(&body["quantity"]).unwrap_or(0.0), opt("price"), opt("fees"), body["date"].as_str(), body["client_ref"].as_str(), true).await?;
    Ok(json!({ "data": t }))
}

pub async fn add_transactions_bulk(db: &PgPool, token: &str, pid: Option<&str>, trades: &Value, dry_run: bool) -> Res {
    let a = require_perm(db, token, PERM_PORTFOLIO_WRITE).await?;
    Ok(json!({ "data": portfolio::record_transactions_op(db, &a.user.id, pid, trades, dry_run).await? }))
}

pub async fn list_my_portfolios(db: &PgPool, token: &str) -> Res {
    let a = require_perm(db, token, PERM_PORTFOLIO_READ).await?;
    let (rows, max) = portfolio::list_portfolios_op(db, &a.user.id).await?;
    Ok(json!({ "data": rows, "metadata": { "max_portfolios": max } }))
}

pub async fn create_my_portfolio(db: &PgPool, token: &str, name: Option<&str>) -> Res {
    let a = require_perm(db, token, PERM_PORTFOLIO_WRITE).await?;
    Ok(json!({ "data": portfolio::create_portfolio_op(db, &a.user.id, name).await? }))
}

pub async fn rename_my_portfolio(db: &PgPool, token: &str, id: &str, name: Option<&str>) -> Res {
    let a = require_perm(db, token, PERM_PORTFOLIO_WRITE).await?;
    Ok(json!({ "data": portfolio::rename_portfolio_op(db, &a.user.id, id, name).await? }))
}

pub async fn delete_my_portfolio(db: &PgPool, token: &str, id: &str) -> Res {
    let a = require_perm(db, token, PERM_PORTFOLIO_WRITE).await?;
    Ok(json!({ "data": portfolio::delete_portfolio_op(db, &a.user.id, id).await? }))
}

pub async fn update_my_transaction(db: &PgPool, token: &str, id: &str, pid: Option<&str>, body: &Value) -> Res {
    let a = require_perm(db, token, PERM_PORTFOLIO_WRITE).await?;
    let edit = TxnEdit { portfolio_id: pid, id, quantity: portfolio::jnum(&body["quantity"]), price: portfolio::jnum(&body["price"]), fees: portfolio::jnum(&body["fees"]), date: body["date"].as_str() };
    Ok(json!({ "data": portfolio::update_transaction_op(db, &a.user.id, edit).await? }))
}

pub async fn delete_my_transaction(db: &PgPool, token: &str, id: &str, pid: Option<&str>) -> Res {
    let a = require_perm(db, token, PERM_PORTFOLIO_WRITE).await?;
    Ok(json!({ "data": portfolio::delete_transaction_op(db, &a.user.id, pid, id).await? }))
}

// --------------------------------------------- the website's own calls -----

/// Wraps a business failure the way the website expects: `{"__error": [code, message]}` in the data slot.
fn soft(r: Result<Value, Fail>) -> Res {
    match r {
        Err((s, m)) if s < 500 => Ok(json!({ "__error": [code_for(s), m] })),
        other => other,
    }
}

fn arg_str<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a[k].as_str().filter(|s| !s.is_empty())
}

fn str_list(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

const GRANTABLE: &[&str] = SESSION_PERMS;

/// Up to 8 matches on ticker or company name, for the picker.
pub fn search_symbols(q: &str) -> Value {
    let needle = q.trim().to_uppercase();
    if needle.is_empty() {
        return json!([]);
    }
    let mut scored: Vec<(u8, String, Value)> = vec![];
    for r in store::all("screener_stats") {
        let sym = r["symbol"].as_str().unwrap_or("").to_uppercase();
        let name = r["name"].as_str().unwrap_or("").to_uppercase();
        let rank = if sym == needle { 0 } else if sym.starts_with(&needle) { 1 } else if name.starts_with(&needle) { 2 } else if name.contains(&needle) || sym.contains(&needle) { 3 } else { continue };
        scored.push((rank, sym, json!({ "symbol": r["symbol"], "name": r["name"], "sector": r["sector"], "price": r["price"] })));
    }
    scored.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    Value::Array(scored.into_iter().take(8).map(|s| s.2).collect())
}

/// One symbol's name and latest quote, for prefilling the price.
pub fn symbol_preview(symbol: &str) -> Value {
    let Some(sym) = portfolio::normalize_symbol(symbol) else { return Value::Null };
    let Some(c) = store::get("companies", &sym) else { return Value::Null };
    let q = store::get("quotes", &sym);
    let qf = |k: &str| q.as_ref().and_then(|q| q[k].as_f64());
    json!({
        "symbol": sym, "name": c["name"], "sector": c["sector_name"],
        "price": qf("price").or_else(|| qf("ldcp")),
        "as_of": q.as_ref().and_then(|q| q["timestamp"].as_str().or_else(|| q["retrieved_at"].as_str())),
    })
}

/// The portfolio against the KSE-100 constituents, equal weighted, price only, from the first purchase.
async fn benchmark(db: &PgPool, user_id: &str, pid: Option<&str>) -> Result<Value, Fail> {
    let p = portfolio::pick_portfolio(db, user_id, pid).await?;
    let txns = portfolio::ledger_of(db, &p.id).await?;
    let buys: Vec<&portfolio::Txn> = txns.iter().filter(|t| t.txn_type == "buy").collect();
    if buys.is_empty() {
        return Ok(json!({ "comparable": false, "reason": "no purchases recorded yet" }));
    }
    let from = buys.iter().map(|t| t.ts.get(..10).unwrap_or("").to_string()).min().unwrap_or_default();
    let mut by_symbol: BTreeMap<String, f64> = BTreeMap::new();
    for t in &buys {
        *by_symbol.entry(t.symbol.clone()).or_insert(0.0) += t.quantity * t.price + t.fees;
    }
    // (start close, latest close, latest date) for a symbol, from its daily bars.
    let move_of = |symbol: &str| -> Option<(f64, String)> {
        let bars = store::prefix("daily_prices", &format!("{symbol}|"));
        let s0 = bars.iter().find(|b| b["trade_date"].as_str().map(|d| d >= from.as_str()).unwrap_or(false) && b["close"].as_f64().is_some())?;
        let s1 = bars.iter().rev().find(|b| b["close"].as_f64().is_some())?;
        let (c0, c1) = (s0["close"].as_f64()?, s1["close"].as_f64()?);
        (c0 > 0.0).then(|| ((c1 - c0) / c0 * 100.0, s1["trade_date"].as_str().unwrap_or("").to_string()))
    };
    let (mut invested, mut weighted, mut priced) = (0.0, 0.0, 0);
    for (sym, cost) in &by_symbol {
        if let Some((pct, _)) = move_of(sym) {
            invested += cost;
            weighted += cost * pct;
            priced += 1;
        }
    }
    let portfolio_pct = (invested > 0.0).then(|| weighted / invested);
    let (mut sum, mut used, mut to): (f64, i64, Option<String>) = (0.0, 0, None);
    for c in store::all("companies") {
        if c["kse100"].as_bool() != Some(true) {
            continue;
        }
        if let Some((pct, date)) = c["symbol"].as_str().and_then(|s| move_of(s)) {
            sum += pct;
            used += 1;
            if to.as_ref().map(|t| date > *t).unwrap_or(true) {
                to = Some(date);
            }
        }
    }
    let benchmark_pct = (used > 0).then(|| sum / used as f64);
    let latest = to.clone().unwrap_or_else(|| from.clone());
    let days = match (chrono::NaiveDate::parse_from_str(&latest, "%Y-%m-%d"), chrono::NaiveDate::parse_from_str(&from, "%Y-%m-%d")) {
        (Ok(a), Ok(b)) => (a - b).num_days(),
        _ => 0,
    };
    let r2 = |x: f64| (x * 100.0).round() / 100.0;
    Ok(json!({
        "comparable": portfolio_pct.is_some() && benchmark_pct.is_some() && days >= 1,
        "from": from, "to": to,
        "portfolio_pct": portfolio_pct.map(r2), "benchmark_pct": benchmark_pct.map(r2),
        "benchmark_members": used, "priced_holdings": priced, "total_holdings": by_symbol.len(),
        "note": "KSE-100 constituents, equal weighted, price only. Not the exchange's free-float weighted index, and dividends are excluded on both sides.",
    }))
}

/// POST /v1/me/app/{func}: the website's screens. Returns the value for the `data` slot; business failures come back
/// as `{"__error": [code, message]}` there, like the Convex functions did. An unknown name is 404.
pub async fn app_call(db: &PgPool, func: &str, token: &str, args: &Value) -> Res {
    let pid = arg_str(args, "portfolioId");
    match func {
        "searchSymbols" => Ok(search_symbols(args["q"].as_str().unwrap_or(""))),
        "symbolPreview" => Ok(symbol_preview(args["symbol"].as_str().unwrap_or(""))),
        "viewer" => Ok(match active_user(db, token).await? {
            Some(u) => json!({ "authenticated": true, "email": u.email, "name": null, "user_type": u.user_type }),
            None => json!({ "authenticated": false, "email": null, "name": null, "user_type": "anonymous-preview" }),
        }),
        "listApiKeys" => match active_user(db, token).await? {
            None => Ok(json!({ "authenticated": false, "keys": [] })),
            Some(u) => {
                let mut keys = keys_of(db, &u.id).await?;
                keys.reverse();
                Ok(json!({ "authenticated": true, "keys": keys.iter().map(key_json).collect::<Vec<_>>() }))
            }
        },
        "createApiKey" => {
            let Some(u) = active_user(db, token).await? else { return Ok(json!({ "error": "sign in to create an API key" })) };
            let keys = keys_of(db, &u.id).await?;
            if keys.iter().filter(|k| k.revoked_at.is_none()).count() >= 10 {
                return Ok(json!({ "error": "you already have 10 active keys. Revoke one before creating another." }));
            }
            let requested: Vec<String> = str_list(&args["permissions"]).into_iter().filter(|p| GRANTABLE.contains(&p.as_str())).collect();
            let perms = parse_permissions(&if requested.is_empty() { perms_vec(DEFAULT_KEY_PERMS) } else { requested });
            let (raw, hash) = random_token("pl_live_");
            let id = new_key_id();
            let name = args["name"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("Assistant key").to_string();
            let created = insert_key(db, &id, &u.id, &name, &hash, &raw, &perms, None).await?;
            Ok(json!({ "token": raw, "id": id, "name": args["name"].as_str().unwrap_or("Assistant key"), "permissions": perms, "created_at": created }))
        }
        "revokeApiKey" => {
            let Some(u) = active_user(db, token).await? else { return Ok(json!({ "error": "sign in to revoke an API key" })) };
            let id = args["id"].as_str().unwrap_or("");
            let key = sqlx::query_as::<_, KeyRow>(key_select!("WHERE id = $1")).bind(id).fetch_optional(db).await.map_err(d)?;
            if !key.map(|k| k.user_id == u.id && k.revoked_at.is_none()).unwrap_or(false) {
                return Ok(json!({ "error": "key not found" }));
            }
            revoke_key_row(db, id).await?;
            Ok(json!({ "revoked": true, "id": id }))
        }
        "listWatchlist" => soft(async {
            let u = active_user(db, token).await?.ok_or_else(|| fail("UNAUTHORIZED", "sign in to use a watchlist"))?;
            let rows = watch_symbols(db, &u.id).await?;
            Ok(json!({ "symbols": rows.into_iter().map(|r| r.0).collect::<Vec<_>>() }))
        }.await),
        "setWatched" => soft(async {
            let u = active_user(db, token).await?.ok_or_else(|| fail("UNAUTHORIZED", "sign in to use a watchlist"))?;
            let watched = args["watched"].as_bool().unwrap_or(false);
            let sym = set_watch_core(db, &u.id, args["symbol"].as_str().unwrap_or(""), watched, true).await?;
            Ok(json!({ "symbol": sym, "watched": watched }))
        }.await),
        "digest" => soft(async {
            let u = active_user(db, token).await?.ok_or_else(|| fail("UNAUTHORIZED", "sign in to see your stocks"))?;
            digest_for(db, &u.id).await
        }.await),
        "portfolioView" => soft(async {
            let u = identity_user(db, token).await?;
            let p = portfolio::pick_portfolio(db, &u.id, pid).await?;
            let summary = portfolio::summary_for(db, &p).await?;
            let mut txns = portfolio::ledger_of(db, &p.id).await?;
            txns.sort_by(|a, b| b.ts.cmp(&a.ts));
            Ok(json!({
                "summary": summary, "transactions": txns.iter().map(portfolio::Txn::json).collect::<Vec<_>>(),
                "account": { "user_id": u.id, "email": u.email, "user_type": u.user_type },
                "portfolio": { "id": p.id, "name": p.name, "created_at": p.created_at },
            }))
        }.await),
        "benchmark" => soft(async {
            let u = identity_user(db, token).await?;
            benchmark(db, &u.id, pid).await
        }.await),
        "recordTransaction" => soft(async {
            let u = identity_user(db, token).await?;
            let opt = |k: &str| if args[k].is_null() { None } else { portfolio::jnum(&args[k]) };
            let t = portfolio::add_transaction_op(db, &u.id, pid, args["symbol"].as_str().unwrap_or(""), args["type"].as_str().unwrap_or(""), portfolio::jnum(&args["quantity"]).unwrap_or(0.0), opt("price"), opt("fees"), args["date"].as_str().filter(|d| d.len() == 10), None, false).await?;
            Ok(t)
        }.await),
        "listPortfolios" => soft(async {
            let u = identity_user(db, token).await?;
            let (rows, max) = portfolio::list_portfolios_op(db, &u.id).await?;
            Ok(json!({ "portfolios": rows, "max": max }))
        }.await),
        "createPortfolio" => soft(async { portfolio::create_portfolio_op(db, &identity_user(db, token).await?.id, args["name"].as_str()).await }.await),
        "renamePortfolio" => soft(async { portfolio::rename_portfolio_op(db, &identity_user(db, token).await?.id, args["portfolioId"].as_str().unwrap_or(""), args["name"].as_str()).await }.await),
        "deletePortfolio" => soft(async { portfolio::delete_portfolio_op(db, &identity_user(db, token).await?.id, args["portfolioId"].as_str().unwrap_or("")).await }.await),
        "updateTransaction" => soft(async {
            let u = identity_user(db, token).await?;
            let edit = TxnEdit { portfolio_id: pid, id: args["id"].as_str().unwrap_or(""), quantity: portfolio::jnum(&args["quantity"]), price: portfolio::jnum(&args["price"]), fees: portfolio::jnum(&args["fees"]), date: args["date"].as_str() };
            portfolio::update_transaction_op(db, &u.id, edit).await
        }.await),
        "deleteTransaction" => soft(async { portfolio::delete_transaction_op(db, &identity_user(db, token).await?.id, pid, args["id"].as_str().unwrap_or("")).await }.await),
        "connectedApps" => soft(connected_apps(db, token).await),
        "myApps" => soft(my_apps(db, token).await),
        "disconnectApp" => soft(disconnect_app(db, token, args["client_id"].as_str().unwrap_or("")).await),
        "createApp" => soft(create_app(db, token, args["name"].as_str().unwrap_or(""), &str_list(&args["redirect_uris"]), args["website"].as_str()).await),
        "rotateAppSecret" => soft(rotate_app_secret(db, token, args["client_id"].as_str().unwrap_or("")).await),
        "setAppGoogleClients" => soft(set_app_google_clients(db, token, args["client_id"].as_str().unwrap_or(""), &str_list(&args["google_client_ids"])).await),
        "updateApp" => {
            let uris = args["redirect_uris"].is_array().then(|| str_list(&args["redirect_uris"]));
            soft(update_app(db, token, args["client_id"].as_str().unwrap_or(""), args["name"].as_str(), uris.as_deref()).await)
        }
        "deleteApp" => soft(delete_app(db, token, args["client_id"].as_str().unwrap_or("")).await),
        "analyze" => soft(analyze_portfolio(db, token, pid).await),
        _ => Err(fail("DATA_NOT_FOUND", format!("unknown app function '{func}'"))),
    }
}

// ----------------------------------------------------------------- HTTP ----

fn reply(status: u16, body: &Value) -> Response {
    (StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), [("content-type", "application/json; charset=utf-8"), ("cache-control", "no-store")], crate::psx::js_numbers(body.clone()).to_string()).into_response()
}

fn err_reply(f: &Fail) -> Response {
    let msg = if f.0 >= 500 && f.0 != 503 { "something went wrong on our side; try again, and quote the x-request-id header if it keeps happening" } else { f.1.as_str() };
    reply(f.0, &json!({ "error": code_for(f.0), "message": msg }))
}

fn oauth_reply(status: u16, body: &Value) -> Response {
    reply(status, body)
}

fn oauth_err(f: &Fail) -> Response {
    if f.0 >= 500 {
        return oauth_reply(500, &json!({ "error": "server_error", "error_description": "something went wrong on our side" }));
    }
    let (code, desc) = f.1.split_once('|').unwrap_or(("invalid_request", f.1.as_str()));
    oauth_reply(f.0, &json!({ "error": code, "error_description": desc }))
}

fn db_of(app: &crate::App) -> Result<&PgPool, Fail> {
    app.index.db.as_ref().ok_or((503, "database not configured".to_string()))
}

/// Bearer token, or `x-api-key`, whichever the caller used.
fn bearer(h: &HeaderMap) -> String {
    let auth = h.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("").trim();
    if auth.len() > 7 && auth.is_char_boundary(7) && auth[..7].eq_ignore_ascii_case("bearer ") {
        return auth[7..].trim().to_string();
    }
    h.get("x-api-key").and_then(|v| v.to_str().ok()).unwrap_or("").trim().to_string()
}

fn json_body(b: &Bytes) -> Value {
    match serde_json::from_slice::<Value>(b) {
        Ok(v @ Value::Object(_)) => v,
        _ => Value::Object(Map::new()),
    }
}

fn query_pairs(uri: &Uri) -> HashMap<String, String> {
    match uri.query() {
        Some(q) => reqwest::Url::parse(&format!("http://x/?{q}")).map(|u| u.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect()).unwrap_or_default(),
        None => HashMap::new(),
    }
}

fn decode(s: &str) -> String {
    percent_decode(s)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if let Some(v) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn link_secret_ok(h: &HeaderMap) -> bool {
    let given = h.get("x-link-secret").or_else(|| h.get("x-ingest-secret")).and_then(|v| v.to_str().ok()).unwrap_or("");
    let link = std::env::var("LINK_SECRET").unwrap_or_default();
    if !link.is_empty() {
        return secret_equals(given, &link);
    }
    let ingest = std::env::var("INGEST_SECRET").unwrap_or_default();
    !ingest.is_empty() && secret_equals(given, &ingest)
}

fn with_key_notice(h: &HeaderMap, v: Value) -> Value {
    let auth = format!("{} {}", h.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or(""), h.get("x-api-key").and_then(|v| v.to_str().ok()).unwrap_or(""));
    if !auth.contains("pl_live_") || !v.is_object() {
        return v;
    }
    let mut v = v;
    let meta = match v.get("metadata") {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    };
    let mut meta = meta;
    meta.insert("agent_key_notice".into(), json!(AGENT_KEY_NOTICE));
    v["metadata"] = Value::Object(meta);
    v
}

async fn me_handler(State(app): State<crate::App>, method: Method, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    let db = match db_of(&app) {
        Ok(d) => d,
        Err(e) => return err_reply(&e),
    };
    let mut path = uri.path().trim_end_matches('/').to_string();
    if let Some(rest) = path.strip_prefix("/v1/me/portfolio/transactions") {
        if rest.is_empty() || rest.starts_with('/') {
            path = format!("/v1/me/transactions{rest}");
        }
    }
    let token = bearer(&headers);
    let body = json_body(&body);
    let qpid = query_pairs(&uri).remove("portfolio_id").filter(|s| !s.is_empty());
    match me_route(db, method.as_str(), &path, &token, &body, qpid, &headers).await {
        Ok(v) => reply(200, &with_key_notice(&headers, v)),
        Err(e) => err_reply(&e),
    }
}

async fn me_route(db: &PgPool, method: &str, path: &str, token: &str, body: &Value, qpid: Option<String>, headers: &HeaderMap) -> Res {
    let s = |k: &str| body[k].as_str().map(str::to_string);
    if path == "/v1/me/oauth/google" && method == "POST" {
        if !link_secret_ok(headers) {
            return Err(fail("FORBIDDEN", "server-to-server only"));
        }
        return sign_in_with_google(db, body["token"].as_str().filter(|t| !t.is_empty()), body["sub"].as_str().unwrap_or(""), body["email"].as_str().unwrap_or("")).await;
    }
    if path == "/v1/me/session" && method == "POST" {
        return create_session(db).await;
    }
    if path == "/v1/me/signup" && method == "POST" {
        let perms = body["permissions"].is_array().then(|| str_list(&body["permissions"]));
        return signup(db, body["name"].as_str(), perms).await;
    }
    if let Some(func) = path.strip_prefix("/v1/me/app/") {
        if method != "POST" {
            return Err(fail("DATA_NOT_FOUND", format!("unknown account resource '{method} {path}'")));
        }
        let public = func == "searchSymbols" || func == "symbolPreview";
        if !public && token.is_empty() {
            return Err(fail("UNAUTHORIZED", "sign in to use your portfolio"));
        }
        if !public && token.starts_with("pl_live_") {
            return Err(fail("FORBIDDEN", "this endpoint is for the website's signed-in session; with an API key use the /v1/me/* endpoints"));
        }
        let mut args = body.clone();
        if let Some(o) = args.as_object_mut() {
            o.remove("token");
        }
        return Ok(json!({ "data": app_call(db, func, if public { "" } else { token }, &args).await? }));
    }
    if token.is_empty() {
        return Err(fail("UNAUTHORIZED", "send your key as `Authorization: Bearer pl_live_...` or `x-api-key`"));
    }
    touch_key(db, token).await;
    let bpid = s("portfolio_id").filter(|x| !x.is_empty());
    let any_pid = bpid.clone().or(qpid.clone());

    match (method, path) {
        ("GET", "/v1/me") => return get_me(db, token).await,
        ("GET", "/v1/me/usage") => return usage(db, token).await,
        ("GET", "/v1/me/keys") => return list_keys(db, token).await,
        ("POST", "/v1/me/keys") => return create_key(db, token, body["name"].as_str(), body["permissions"].is_array().then(|| str_list(&body["permissions"]))).await,
        ("POST", "/v1/me/link") => return Err(fail("FORBIDDEN", "link an account by signing in with Google on psxlens.com")),
        ("POST", "/v1/me/claim") => return claim_account(db, token, body["api_key"].as_str().unwrap_or("")).await,
        ("POST", "/v1/me/oauth/approve") => {
            let v = |k: &str| body[k].as_str().unwrap_or("").to_string();
            return approve(db, token, &v("client_id"), &v("redirect_uri"), &v("code_challenge"), body["code_challenge_method"].as_str(), body["scope"].as_str(), body["state"].as_str()).await;
        }
        ("POST", "/v1/me/signout") => return end_session(db, token).await,
        ("GET", "/v1/me/portfolio") => return my_portfolio(db, token, qpid.as_deref()).await,
        ("GET", "/v1/me/holdings") => return my_holdings(db, token, qpid.as_deref()).await,
        ("GET", "/v1/me/allocation") => return my_allocation(db, token, qpid.as_deref()).await,
        ("GET", "/v1/me/performance") => return my_performance(db, token, qpid.as_deref()).await,
        ("GET", "/v1/me/dividends") => return my_dividends(db, token, qpid.as_deref()).await,
        ("GET", "/v1/me/analyze") => return analyze_portfolio(db, token, qpid.as_deref()).await,
        ("GET", "/v1/me/transactions") => return list_transactions(db, token, qpid.as_deref()).await,
        ("POST", "/v1/me/transactions/bulk") => return add_transactions_bulk(db, token, any_pid.as_deref(), &body["trades"], body["dry_run"].as_bool() == Some(true)).await,
        ("GET", "/v1/me/profile") => return profile(db, token).await,
        ("GET", "/v1/me/watchlist") => return watchlist(db, token).await,
        ("POST", "/v1/me/watchlist") => return set_watch(db, token, body["symbol"].as_str().unwrap_or(""), true).await,
        ("GET", "/v1/me/digest") => return digest(db, token).await,
        ("GET", "/v1/me/apps") => return connected_apps(db, token).await,
        ("GET", "/v1/me/portfolios") => return list_my_portfolios(db, token).await,
        ("POST", "/v1/me/portfolios") => return create_my_portfolio(db, token, body["name"].as_str()).await,
        ("POST", "/v1/me/transactions") => return add_transaction(db, token, body, any_pid.as_deref()).await,
        _ => {}
    }
    let one = |prefix: &str| path.strip_prefix(prefix).filter(|r| !r.is_empty() && !r.contains('/')).map(decode);
    if let Some(sym) = one("/v1/me/watchlist/").filter(|_| method == "DELETE") {
        return set_watch(db, token, &sym, false).await;
    }
    if let Some(id) = one("/v1/me/keys/").filter(|_| method == "DELETE") {
        return revoke_key(db, token, &id).await;
    }
    if let Some(id) = one("/v1/me/apps/").filter(|_| method == "DELETE") {
        return disconnect_app(db, token, &id).await;
    }
    if let Some(id) = one("/v1/me/portfolios/") {
        match method {
            "PATCH" | "PUT" => return rename_my_portfolio(db, token, &id, body["name"].as_str()).await,
            "DELETE" => return delete_my_portfolio(db, token, &id).await,
            "GET" => return my_portfolio(db, token, Some(&id)).await,
            _ => {}
        }
    }
    if let Some(id) = one("/v1/me/transactions/") {
        match method {
            "PATCH" | "PUT" => return update_my_transaction(db, token, &id, qpid.as_deref().or(bpid.as_deref()), body).await,
            "DELETE" => return delete_my_transaction(db, token, &id, qpid.as_deref()).await,
            _ => {}
        }
    }
    Err(fail("DATA_NOT_FOUND", format!("unknown account resource '{method} {path}'")))
}

async fn apps_handler(State(app): State<crate::App>, method: Method, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    let db = match db_of(&app) {
        Ok(d) => d,
        Err(e) => return err_reply(&e),
    };
    let path = uri.path().trim_end_matches('/').to_string();
    let body = json_body(&body);
    let publishable = headers.get("x-app-key").and_then(|v| v.to_str().ok()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| body["publishable_key"].as_str().unwrap_or("").trim().to_string());
    let secret = bearer(&headers);
    let need_pk = || if publishable.is_empty() { Err(fail("UNAUTHORIZED", "send your app's publishable key in the x-app-key header")) } else { Ok(()) };
    let r: Res = async {
        match (method.as_str(), path.as_str()) {
            ("POST", "/v1/apps/users/anonymous") => {
                need_pk()?;
                return app_sign_in_anonymous(db, &publishable).await;
            }
            ("POST", "/v1/apps/users/google") => {
                need_pk()?;
                return app_sign_in_google(db, &publishable, body["id_token"].as_str().unwrap_or("")).await;
            }
            ("POST", "/v1/apps/users/email/start") => {
                need_pk()?;
                return app_email_start(db, &publishable, body["email"].as_str().unwrap_or("")).await;
            }
            ("POST", "/v1/apps/users/email/verify") => {
                need_pk()?;
                return app_email_verify(db, &publishable, body["email"].as_str().unwrap_or(""), body["code"].as_str().unwrap_or("")).await;
            }
            _ => {}
        }
        if !secret.starts_with("sk_app_") {
            return Err(fail("UNAUTHORIZED", "send your app's server secret as Authorization: Bearer sk_app_… (from the developer dashboard)"));
        }
        if method == Method::GET && path == "/v1/apps/users" {
            return app_server_list_users(db, &secret).await;
        }
        if let Some(rest) = path.strip_prefix("/v1/apps/users/") {
            if method == Method::POST {
                if let Some(id) = rest.strip_suffix("/token").filter(|i| !i.is_empty() && !i.contains('/')) {
                    return app_server_token(db, &secret, &decode(id), body["email"].as_str().filter(|e| !e.is_empty())).await;
                }
            }
            if method == Method::DELETE && !rest.is_empty() && !rest.contains('/') {
                return app_server_delete_user(db, &secret, &decode(rest)).await;
            }
        }
        Err(fail("DATA_NOT_FOUND", format!("unknown app resource '{} {path}'", method.as_str())))
    }.await;
    match r {
        Ok(v) => reply(200, &v),
        Err(e) => err_reply(&e),
    }
}

/// OAuth bodies arrive form-encoded (the spec) or as JSON (some clients).
fn form_or_json(headers: &HeaderMap, body: &Bytes) -> Value {
    let json_ct = headers.get("content-type").and_then(|v| v.to_str().ok()).map(|c| c.contains("json")).unwrap_or(false);
    if json_ct {
        return json_body(body);
    }
    let text = String::from_utf8_lossy(body);
    let map: Map<String, Value> = reqwest::Url::parse(&format!("http://x/?{text}")).map(|u| u.query_pairs().map(|(k, v)| (k.into_owned(), Value::String(v.into_owned()))).collect()).unwrap_or_default();
    Value::Object(map)
}

async fn oauth_register(State(app): State<crate::App>, headers: HeaderMap, body: Bytes) -> Response {
    let db = match db_of(&app) {
        Ok(d) => d,
        Err(e) => return err_reply(&e),
    };
    match register_client(db, &form_or_json(&headers, &body)).await {
        Ok(v) => oauth_reply(201, &v),
        Err(e) => oauth_err(&e),
    }
}

async fn oauth_token(State(app): State<crate::App>, headers: HeaderMap, body: Bytes) -> Response {
    let db = match db_of(&app) {
        Ok(d) => d,
        Err(e) => return err_reply(&e),
    };
    match exchange(db, &form_or_json(&headers, &body)).await {
        Ok(v) => oauth_reply(200, &v),
        Err(e) => oauth_err(&e),
    }
}

async fn oauth_client(State(app): State<crate::App>, Query(q): Query<HashMap<String, String>>) -> Response {
    let db = match db_of(&app) {
        Ok(d) => d,
        Err(e) => return err_reply(&e),
    };
    let id = q.get("client_id").cloned().unwrap_or_default();
    let found = if id.is_empty() { Ok(None) } else { get_client(db, &id).await };
    match found {
        Ok(Some(c)) => oauth_reply(200, &c),
        Ok(None) => oauth_reply(404, &json!({ "error": "invalid_client", "error_description": "unknown client_id" })),
        Err(e) => oauth_err(&e),
    }
}


/// The routes PSX Lens served for accounts, on their original paths. Merge into the app router.
pub fn routes() -> Router<crate::App> {
    Router::new()
        .route("/v1/me", any(me_handler))
        .route("/v1/me/{*rest}", any(me_handler))
        .route("/v1/apps/{*rest}", any(apps_handler))
        .route("/v1/oauth/register", post(oauth_register))
        .route("/v1/oauth/token", post(oauth_token))
        .route("/v1/oauth/client", get(oauth_client))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_and_token_formats() {
        let u = new_user_id();
        assert!(u.starts_with("usr_") && u.len() == 4 + 32 && u[4..].bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(new_key_id().starts_with("key_") && new_portfolio_id().starts_with("pfl_") && new_txn_id().starts_with("txn_"));
        let (raw, hash) = random_token("pl_live_");
        assert!(raw.starts_with("pl_live_") && raw.len() == 8 + 48);
        assert_eq!(hash, hash_secret(&raw));
        assert_eq!(hash.len(), 64);
        let (k, _) = random_token("pls_");
        assert!(k.starts_with("pls_") && k.len() == 4 + 48);
        assert_eq!(raw.chars().take(16).count(), 16);
    }

    #[test]
    fn sha256_known_value() {
        assert_eq!(hash_secret("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn pkce_s256_rfc7636_vector() {
        assert_eq!(s256("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert!(pkce_challenge_ok("E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"));
        assert!(!pkce_challenge_ok("short"));
    }

    #[test]
    fn permissions_and_scopes() {
        assert_eq!(parse_permissions(&["bogus".into()]), vec!["company:read", "market:read"]);
        assert_eq!(parse_permissions(&["portfolio:write".into(), "portfolio:write".into(), "market:read".into()]), vec!["market:read", "portfolio:write"]);
        assert_eq!(normalise_scope("nonsense"), "portfolio:read");
        assert_eq!(normalise_scope("watchlist:write profile:read"), "profile:read watchlist:write");
        assert_eq!(perms_for_scope("portfolio:write"), vec!["market:read", "company:read", "portfolio:read", "portfolio:write"]);
    }

    #[test]
    fn redirects_and_brand_names() {
        assert!(ok_redirect("https://claude.ai/api/mcp/auth_callback"));
        assert!(ok_redirect("http://localhost:3000/cb"));
        assert!(ok_redirect("http://127.0.0.1:9/cb"));
        assert!(ok_redirect("cursor://anysphere.cursor-retrieval/oauth/callback"));
        assert!(!ok_redirect("http://example.com/cb"));
        assert!(!ok_redirect("javascript:alert(1)"));
        assert!(!ok_redirect("https://example.com/cb#frag"));
        assert_eq!(verified_name("Claude", &["https://claude.ai/cb".into()]), "Claude");
        assert_eq!(verified_name("Claude", &["https://evil.example/cb".into()]), "Claude (unverified)");
        assert_eq!(verified_name("My app", &["https://evil.example/cb".into()]), "My app");
    }

    #[test]
    fn session_lifetime() {
        let now = chrono::Utc::now();
        assert!(!session_expired(&iso_in(-86_400_000), now));
        assert!(session_expired(&iso_in(-91 * 86_400_000), now));
        assert!(!session_expired("not a date", now));
    }

    #[test]
    fn google_claims() {
        let aud = vec!["abc.apps.googleusercontent.com".to_string()];
        let ok = json!({ "iss": "https://accounts.google.com", "aud": "abc.apps.googleusercontent.com", "sub": "123", "email": "a@b.co", "email_verified": "true", "exp": "2000000000" });
        let g = check_google_claims(&ok, &aud, 1_900_000_000).unwrap();
        assert_eq!(g, GoogleId { sub: "123".into(), email: Some("a@b.co".into()), aud: aud[0].clone() });
        assert_eq!(check_google_claims(&ok, &aud, 2_000_000_100).unwrap_err(), "token has expired");
        let mut wrong = ok.clone();
        wrong["aud"] = json!("other");
        assert!(check_google_claims(&wrong, &aud, 1_900_000_000).unwrap_err().contains("different app"));
        let mut unverified = ok.clone();
        unverified["email_verified"] = json!("false");
        assert_eq!(check_google_claims(&unverified, &aud, 1_900_000_000).unwrap().email, None);
        let mut bad_iss = ok;
        bad_iss["iss"] = json!("evil.com");
        assert_eq!(check_google_claims(&bad_iss, &aud, 1_900_000_000).unwrap_err(), "token is not from Google");
    }

    #[test]
    fn emails_and_secrets() {
        assert_eq!(normalise_email(" A@B.Co ").as_deref(), Some("a@b.co"));
        assert_eq!(normalise_email("a@b"), None);
        assert_eq!(normalise_email("a b@c.d"), None);
        assert!(secret_equals("abc", "abc") && !secret_equals("abc", "abd") && !secret_equals("abc", "ab"));
        assert!(google_client_id_ok("1234-abc.apps.googleusercontent.com"));
        assert!(!google_client_id_ok("evil.example.com"));
        assert_eq!(code_hash("app", "a@b.co", "123456").len(), 64);
    }

    #[test]
    fn error_codes_round_trip() {
        assert_eq!(status_for("DATA_NOT_FOUND"), 404);
        assert_eq!(code_for(403), "FORBIDDEN");
        assert_eq!(fail("UNAUTHORIZED", "x"), (401, "x".to_string()));
        assert_eq!(percent_decode("a%20b%2Fc"), "a b/c");
    }
}
