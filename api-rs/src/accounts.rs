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

#[derive(Clone, Serialize, Deserialize)]
pub struct ApiKey {
    pub id: String,
    pub wallet: String,
    pub name: String,
    pub key_hash: String,
    pub key_prefix: String,
    pub created: i64,
    #[serde(default)]
    pub revoked: Option<i64>,
}

#[derive(Default, Serialize, Deserialize)]
struct FileState {
    accounts: HashMap<String, Account>,
    #[serde(default)]
    keys: Vec<ApiKey>,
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
CREATE TABLE IF NOT EXISTS api_keys (id text PRIMARY KEY, wallet text NOT NULL, name text NOT NULL DEFAULT 'Default', key_hash text NOT NULL UNIQUE, key_prefix text NOT NULL, created bigint NOT NULL, revoked bigint);
CREATE INDEX IF NOT EXISTS api_keys_wallet ON api_keys (wallet);
CREATE TABLE IF NOT EXISTS api_topups (tx text PRIMARY KEY, chain bigint NOT NULL, wallet text NOT NULL, amount bigint NOT NULL, at bigint NOT NULL);
CREATE TABLE IF NOT EXISTS api_usage (id bigserial PRIMARY KEY, wallet text NOT NULL, tool text NOT NULL, cost bigint NOT NULL, at bigint NOT NULL);
CREATE INDEX IF NOT EXISTS api_usage_wallet ON api_usage (wallet, at DESC);
CREATE TABLE IF NOT EXISTS api_key_use (key_hash text PRIMARY KEY, calls bigint NOT NULL DEFAULT 0, first_used bigint NOT NULL, last_used bigint NOT NULL)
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
                flush_key_use(&db).await;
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

// ---- how often each key is used (the owner of BTB sees it at /keys) ----

#[derive(Clone, Default, Serialize, Deserialize)]
struct KeyUse {
    calls: i64,
    first: i64,
    last: i64,
}

impl KeyUse {
    fn add(&mut self, o: &KeyUse) {
        self.first = if self.first == 0 { o.first } else { self.first.min(o.first) };
        self.last = self.last.max(o.last);
        self.calls += o.calls;
    }
}

/// Requests per key hash since the last write. Only hashes of keys that exist.
static KEY_USE: LazyLock<Mutex<HashMap<String, KeyUse>>> = LazyLock::new(Default::default);

fn note_key_use(h: &str) {
    if let Ok(mut m) = KEY_USE.lock() {
        let t = now();
        m.entry(h.to_string()).or_default().add(&KeyUse { calls: 1, first: t, last: t });
    }
}

/// Writes the counts. They wait for the next round when the database does not take them.
async fn flush_key_use(db: &PgPool) {
    let batch: Vec<(String, KeyUse)> = match KEY_USE.lock() {
        Ok(mut m) if !m.is_empty() => m.drain().collect(),
        _ => return,
    };
    let hashes: Vec<&str> = batch.iter().map(|(h, _)| h.as_str()).collect();
    let col = |f: fn(&KeyUse) -> i64| batch.iter().map(|(_, u)| f(u)).collect::<Vec<i64>>();
    let done = sqlx::query(
        "INSERT INTO api_key_use (key_hash, calls, first_used, last_used) SELECT * FROM UNNEST($1::text[], $2::bigint[], $3::bigint[], $4::bigint[])
         ON CONFLICT (key_hash) DO UPDATE SET calls = api_key_use.calls + EXCLUDED.calls, last_used = GREATEST(api_key_use.last_used, EXCLUDED.last_used)",
    )
    .bind(&hashes).bind(col(|u| u.calls)).bind(col(|u| u.first)).bind(col(|u| u.last))
    .execute(db)
    .await;
    if let Err(e) = done {
        tracing::warn!(error = %e, "key use not saved; kept for the next round");
        if let Ok(mut m) = KEY_USE.lock() {
            for (h, u) in batch {
                m.entry(h).or_default().add(&u);
            }
        }
    }
}

/// Every key ever made, newest first, for the admin page: whose, when made, how much used. Never the key or its hash.
pub async fn all_keys(db: &Option<PgPool>) -> Result<Vec<Value>, String> {
    let since = now() - 30 * 86_400;
    let e = |e: sqlx::Error| e.to_string();
    // (keys, accounts, stored use, calls and last call of each account in 30 days)
    let (mut keys, accounts, mut used, recent): (Vec<ApiKey>, Vec<Account>, HashMap<String, KeyUse>, HashMap<String, (i64, i64)>) = match db {
        Some(db) => (
            sqlx::query_as::<_, (String, String, String, String, String, i64, Option<i64>)>("SELECT id, wallet, name, key_hash, key_prefix, created, revoked FROM api_keys").fetch_all(db).await.map_err(e)?.into_iter().map(|(id, wallet, name, key_hash, key_prefix, created, revoked)| ApiKey { id, wallet, name, key_hash, key_prefix, created, revoked }).collect(),
            sqlx::query_as::<_, (String, Option<String>, Option<String>, i64, i64)>("SELECT wallet, key_hash, key_prefix, balance, created FROM api_accounts").fetch_all(db).await.map_err(e)?.into_iter().map(|(wallet, key_hash, key_prefix, balance, created)| Account { wallet, key_hash, key_prefix, balance, created }).collect(),
            sqlx::query_as::<_, (String, i64, i64, i64)>("SELECT key_hash, calls, first_used, last_used FROM api_key_use").fetch_all(db).await.map_err(e)?.into_iter().map(|(h, calls, first, last)| (h, KeyUse { calls, first, last })).collect(),
            sqlx::query_as::<_, (String, i64, i64)>("SELECT wallet, count(*), max(at) FROM api_usage WHERE at >= $1 GROUP BY wallet").bind(since).fetch_all(db).await.map_err(e)?.into_iter().map(|(w, n, at)| (w, (n, at))).collect(),
        ),
        None => with_file(|st| {
            let mut recent: HashMap<String, (i64, i64)> = HashMap::new();
            for u in st.usage.iter().filter(|u| u.at >= since) {
                let r = recent.entry(u.wallet.clone()).or_default();
                *r = (r.0 + 1, r.1.max(u.at));
            }
            (st.keys.clone(), st.accounts.values().cloned().collect(), HashMap::new(), recent)
        }),
    };
    if let Ok(m) = KEY_USE.lock() {
        for (h, u) in m.iter() {
            used.entry(h.clone()).or_default().add(u);
        }
    }
    for a in &accounts {
        if let (Some(h), Some(p)) = (&a.key_hash, &a.key_prefix) && !keys.iter().any(|k| &k.key_hash == h) {
            keys.push(ApiKey { id: "legacy".into(), wallet: a.wallet.clone(), name: "Default (legacy)".into(), key_hash: h.clone(), key_prefix: p.clone(), created: a.created, revoked: None });
        }
    }
    keys.sort_by_key(|k| std::cmp::Reverse(k.created));
    Ok(keys.iter().map(|k| {
        let u = used.get(&k.key_hash);
        let r = recent.get(&k.wallet);
        json!({
            "name": k.name, "prefix": k.key_prefix, "owner": k.wallet, "created": k.created, "revoked": k.revoked,
            "calls": u.map_or(0, |u| u.calls), "lastUsed": u.map(|u| u.last),
            "accountCalls30d": r.map_or(0, |r| r.0), "accountLastCall": r.map(|r| r.1),
            "balanceUsd": accounts.iter().find(|a| a.wallet == k.wallet).map_or(0.0, |a| a.balance as f64 / 1e6),
        })
    }).collect())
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

fn rand_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).expect("random bytes");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Creates a new named API key without revoking existing ones (up to 20 active keys per account).
pub async fn create_named_key(db: &Option<PgPool>, wallet: &str, name: &str) -> Result<(ApiKey, String), String> {
    let w = wallet.to_lowercase();
    let existing = list_keys(db, &w).await;
    if existing.len() >= 20 {
        return Err("Maximum of 20 active API keys reached. Revoke an unused key first.".into());
    }
    let clean_name: String = name.trim().chars().filter(|c| !c.is_control()).take(40).collect();
    let label = if clean_name.is_empty() { format!("Key #{}", existing.len() + 1) } else { clean_name };
    let key = format!("btb_{}", rand_hex(24));
    let id = format!("k_{}", rand_hex(8));
    let h = hash(&key);
    let prefix: String = key.chars().take(12).collect();
    let created = now();
    let rec = ApiKey { id: id.clone(), wallet: w.clone(), name: label.clone(), key_hash: h.clone(), key_prefix: prefix.clone(), created, revoked: None };
    let _ = get(db, &w).await;
    match db {
        Some(db) => {
            sqlx::query("INSERT INTO api_keys (id, wallet, name, key_hash, key_prefix, created) VALUES ($1, $2, $3, $4, $5, $6)")
                .bind(&id).bind(&w).bind(&label).bind(&h).bind(&prefix).bind(created)
                .execute(db)
                .await
                .map_err(|_| "The key could not be saved. Try again in a minute.".to_string())?;
        }
        None => with_file(|st| st.keys.push(rec.clone())),
    }
    Ok((rec, key))
}

pub async fn list_keys(db: &Option<PgPool>, wallet: &str) -> Vec<ApiKey> {
    let w = wallet.to_lowercase();
    let mut out: Vec<ApiKey> = match db {
        Some(db) => sqlx::query_as::<_, (String, String, String, String, String, i64, Option<i64>)>(
            "SELECT id, wallet, name, key_hash, key_prefix, created, revoked FROM api_keys WHERE wallet = $1 AND revoked IS NULL ORDER BY created DESC",
        )
        .bind(&w)
        .fetch_all(db)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|(id, wallet, name, key_hash, key_prefix, created, revoked)| ApiKey { id, wallet, name, key_hash, key_prefix, created, revoked })
        .collect(),
        None => with_file(|st| st.keys.iter().filter(|k| k.wallet == w && k.revoked.is_none()).cloned().rev().collect()),
    };
    // Include any legacy single key from `api_accounts` if still set.
    let acct = get(db, &w).await;
    if let (Some(kh), Some(kp)) = (acct.key_hash, acct.key_prefix) {
        if !out.iter().any(|k| k.key_hash == kh) {
            out.push(ApiKey { id: "legacy".into(), wallet: w, name: "Default (legacy)".into(), key_hash: kh, key_prefix: kp, created: acct.created, revoked: None });
        }
    }
    out
}

pub async fn revoke_key(db: &Option<PgPool>, wallet: &str, id: &str) -> bool {
    let w = wallet.to_lowercase();
    let changed = if id == "legacy" {
        match db {
            Some(db) => sqlx::query("UPDATE api_accounts SET key_hash = NULL, key_prefix = NULL WHERE wallet = $1").bind(&w).execute(db).await.map(|r| r.rows_affected() > 0).unwrap_or(false),
            None => with_file(|st| {
                if let Some(a) = st.accounts.get_mut(&w) { a.key_hash = None; a.key_prefix = None; true } else { false }
            }),
        }
    } else {
        let ts = now();
        match db {
            Some(db) => sqlx::query("UPDATE api_keys SET revoked = $3 WHERE id = $1 AND wallet = $2 AND revoked IS NULL").bind(id).bind(&w).bind(ts).execute(db).await.map(|r| r.rows_affected() > 0).unwrap_or(false),
            None => with_file(|st| {
                if let Some(k) = st.keys.iter_mut().find(|k| k.id == id && k.wallet == w && k.revoked.is_none()) { k.revoked = Some(ts); true } else { false }
            }),
        }
    };
    if changed && let Ok(mut k) = KEYS.lock() {
        k.clear();
    }
    changed
}

/// The account of a key somebody called with. Counts the request for the key.
pub async fn by_key(db: &Option<PgPool>, key: &str) -> Option<Account> {
    let a = find_key(db, key).await;
    if a.is_some() {
        note_key_use(&hash(key.trim()));
    }
    a
}

async fn find_key(db: &Option<PgPool>, key: &str) -> Option<Account> {
    let trimmed = key.trim();
    let h = hash(trimmed);
    match db {
        Some(db) => {
            let hit = KEYS.lock().ok().and_then(|k| k.get(&h).filter(|(at, _)| at.elapsed() < KEY_TTL).map(|(_, a)| a.clone()));
            let acct = match hit {
                Some(a) => a,
                None => {
                    let a = if trimmed.starts_with("pl_live_") {
                        crate::psx::accounts::resolve_auth(db, trimmed).await.ok().flatten().map(|auth| {
                            let label = auth.user.email.unwrap_or(auth.user.id);
                            Account {
                                wallet: format!("psx:{label}"),
                                key_hash: Some(h.clone()),
                                key_prefix: Some(trimmed.chars().take(14).collect()),
                                balance: 0,
                                created: 0,
                            }
                        })
                    } else {
                        // Check multi-key `api_keys` table first, then fall back to legacy `api_accounts.key_hash`.
                        let mk_wallet: Option<String> = sqlx::query_scalar("SELECT wallet FROM api_keys WHERE key_hash = $1 AND revoked IS NULL").bind(&h).fetch_optional(db).await.ok().flatten();
                        if let Some(w) = mk_wallet {
                            Some(get(&Some(db.clone()), &w).await)
                        } else {
                            let row: Option<(String, Option<String>, Option<String>, i64, i64)> = sqlx::query_as("SELECT wallet, key_hash, key_prefix, balance, created FROM api_accounts WHERE key_hash = $1").bind(&h).fetch_optional(db).await.ok().flatten();
                            row.map(|(wallet, key_hash, key_prefix, balance, created)| Account { wallet, key_hash, key_prefix, balance, created })
                        }
                    };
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
        None => with_file(|st| {
            if let Some(k) = st.keys.iter().find(|k| k.key_hash == h && k.revoked.is_none()) {
                return st.accounts.get(&k.wallet).cloned().or_else(|| Some(Account { wallet: k.wallet.clone(), key_hash: Some(k.key_hash.clone()), key_prefix: Some(k.key_prefix.clone()), balance: 0, created: k.created }));
            }
            st.accounts.values().find(|a| a.key_hash.as_deref() == Some(h.as_str())).cloned()
        }),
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

/// (calls, spent) of a wallet since a time, over every call and not only the listed ones.
async fn used_since(db: &Option<PgPool>, wallet: &str, since: i64) -> (i64, i64) {
    let w = wallet.to_lowercase();
    match db {
        Some(db) => sqlx::query_as("SELECT count(*), coalesce(sum(cost), 0)::bigint FROM api_usage WHERE wallet = $1 AND at >= $2").bind(&w).bind(since).fetch_one(db).await.unwrap_or_default(),
        None => with_file(|st| st.usage.iter().filter(|u| u.wallet == w && u.at >= since).fold((0, 0), |(n, sum), u| (n + 1, sum + u.cost))),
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

/// Checks the signature over the message given out for this wallet.
pub fn verify(wallet: &str, signature: &str) -> Result<(), String> {
    let w = wallet.to_lowercase();
    let (msg, _) = NONCES.lock().unwrap().remove(&w).filter(|(_, at)| at.elapsed() < Duration::from_mins(10)).ok_or("The sign-in message expired: try again.")?;
    let sig: alloy_primitives::Signature = signature.trim().parse().map_err(|_| "Not a valid signature.")?;
    let addr = sig.recover_address_from_msg(msg.as_bytes()).map_err(|_| "Could not read the signature.")?;
    if addr.to_string().to_lowercase() != w {
        return Err("The signature is from another wallet.".into());
    }
    Ok(())
}

/// The key that signs session cookies. From SESSION_SECRET or another server secret; without any, a random one that lasts
/// until the restart, so nobody can sign a cookie of their own.
fn secret() -> &'static [u8] {
    static K: LazyLock<Vec<u8>> = LazyLock::new(|| match ["SESSION_SECRET", "SIGN_LINK_SECRET", "BTB_API_SECRET"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty())) {
        Some(s) => Sha256::digest(format!("btb-session:{s}").as_bytes()).to_vec(),
        None => {
            let mut b = vec![0u8; 32];
            getrandom::fill(&mut b).expect("random bytes");
            b
        }
    });
    &K
}

fn session_token(wallet: &str) -> String {
    let exp = now() + 30 * 86_400;
    let body = format!("{wallet}.{exp}");
    let mut m = <Hmac<Sha256>>::new_from_slice(secret()).expect("hmac");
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
    let (wallet, exp) = body.rsplit_once('.')?;
    if exp.parse::<i64>().ok()? < now() {
        return None;
    }
    let mut m = <Hmac<Sha256>>::new_from_slice(secret()).ok()?;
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

pub fn reply(code: StatusCode, v: Value) -> Response {
    (code, [("content-type", "application/json"), ("cache-control", "no-store")], v.to_string()).into_response()
}
fn err(code: StatusCode, msg: &str) -> Response {
    reply(code, json!({ "error": msg }))
}
pub fn is_evm(w: &str) -> bool {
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
        Ok(()) => signed_in(&h, w),
        Err(e) => err(StatusCode::UNAUTHORIZED, &e),
    }
}

/// The answer that starts a session. Only for a wallet that has just proven itself.
pub fn signed_in(h: &HeaderMap, wallet: &str) -> Response {
    let w = wallet.to_lowercase();
    let cookie = format!("btb_session={}; Path=/; Max-Age=2592000; HttpOnly; SameSite=Lax{}", session_token(&w), if crate::base_url(h).starts_with("https://") { "; Secure" } else { "" });
    let mut r = reply(StatusCode::OK, json!({ "ok": true, "wallet": w }));
    if let Ok(c) = cookie.parse() {
        r.headers_mut().insert("set-cookie", c);
    }
    r
}

pub async fn http_logout() -> Response {
    let mut r = reply(StatusCode::OK, json!({ "ok": true }));
    if let Ok(c) = "btb_session=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax".parse() {
        r.headers_mut().insert("set-cookie", c);
    }
    r
}

fn pct_enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Where Google sends the person back. This exact path is in the list of allowed addresses in Google Cloud, for
/// btb.finance and mcp.btb.finance; Google refuses any other.
pub const GOOGLE_BACK: &str = "/api/auth/google/callback";

/// GET /api/v1/auth/google: start Google (Gmail) sign-in using the shared GOOGLE_CLIENT_ID.
pub async fn http_google_start(h: HeaderMap) -> Response {
    let Some(cid) = std::env::var("GOOGLE_CLIENT_ID").ok().filter(|s| !s.trim().is_empty()) else {
        return axum::response::Redirect::temporary("/account?err=google-not-configured").into_response();
    };
    let mut buf = [0u8; 24];
    let _ = getrandom::fill(&mut buf);
    let state: String = buf.iter().map(|b| format!("{b:02x}")).collect();
    let base = crate::base_url(&h);
    let redir = format!("{base}{GOOGLE_BACK}");
    let url = format!(
        "https://accounts.google.com/o/oauth2/v2/auth?client_id={}&redirect_uri={}&response_type=code&scope={}&state={}&prompt=select_account",
        pct_enc(&cid), pct_enc(&redir), pct_enc("openid email profile"), state
    );
    let secure = base.starts_with("https://");
    let cookie = format!("btb_gstate={state}; Path=/; Max-Age=600; HttpOnly; SameSite=Lax{}", if secure { "; Secure" } else { "" });
    let mut r = axum::response::Redirect::temporary(&url).into_response();
    if let Ok(c) = cookie.parse() {
        r.headers_mut().append("set-cookie", c);
    }
    r
}

/// GET /api/auth/google/callback: verify Google ID token and sign in with a BTB session cookie (no wallet needed).
pub async fn http_google_callback(State(app): State<crate::App>, h: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    let base = crate::base_url(&h);
    let secure = base.starts_with("https://");
    let fail = |why: &str| {
        let mut r = axum::response::Redirect::temporary(&format!("/account?err={why}")).into_response();
        if let Ok(c) = format!("btb_gstate=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax{}", if secure { "; Secure" } else { "" }).parse() {
            r.headers_mut().append("set-cookie", c);
        }
        r
    };
    if q.contains_key("error") {
        return fail("cancelled");
    }
    let (Ok(cid), Ok(csec)) = (std::env::var("GOOGLE_CLIENT_ID"), std::env::var("GOOGLE_CLIENT_SECRET")) else {
        return fail("not-configured");
    };
    let saved = h.get("cookie").and_then(|v| v.to_str().ok()).and_then(|c| c.split(';').map(str::trim).find_map(|p| p.strip_prefix("btb_gstate=")));
    let (Some(code), Some(st)) = (q.get("code"), saved) else { return fail("state") };
    if q.get("state").map(String::as_str) != Some(st) {
        return fail("state");
    }
    let redir = format!("{base}{GOOGLE_BACK}");
    let form = [("code", code.as_str()), ("client_id", cid.as_str()), ("client_secret", csec.as_str()), ("redirect_uri", redir.as_str()), ("grant_type", "authorization_code")];
    let Ok(resp) = app.http.post("https://oauth2.googleapis.com/token").form(&form).timeout(Duration::from_secs(20)).send().await else { return fail("google") };
    if !resp.status().is_success() {
        return fail("google");
    }
    let tok: Value = resp.json().await.unwrap_or(Value::Null);
    let Some(jwt) = tok["id_token"].as_str() else { return fail("google") };
    let payload = jwt.split('.').nth(1).unwrap_or("");
    let claims: Value = {
        use base64::Engine;
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload.trim_end_matches('='))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or(Value::Null)
    };
    let iss_ok = matches!(claims["iss"].as_str(), Some("https://accounts.google.com" | "accounts.google.com"));
    let email = claims["email"].as_str().unwrap_or("").trim().to_lowercase();
    if claims["aud"].as_str() != Some(cid.as_str()) || !iss_ok || claims["exp"].as_i64().unwrap_or(0) < now() || email.is_empty() || claims["email_verified"].as_bool() != Some(true) {
        return fail("unverified");
    }
    let acct_id = format!("email:{email}");
    let _ = get(&app.index.db, &acct_id).await;
    let session = session_token(&acct_id);
    let sc = format!("btb_session={session}; Path=/; Max-Age=2592000; HttpOnly; SameSite=Lax{}", if secure { "; Secure" } else { "" });
    let clr = format!("btb_gstate=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax{}", if secure { "; Secure" } else { "" });
    let mut r = axum::response::Redirect::temporary("/account").into_response();
    if let Ok(c) = sc.parse() {
        r.headers_mut().append("set-cookie", c);
    }
    if let Ok(c) = clr.parse() {
        r.headers_mut().append("set-cookie", c);
    }
    r
}

/// GET /api/v1/account: the signed-in account, active API keys, recent usage and top-ups.
pub async fn http_account(State(app): State<crate::App>, h: HeaderMap) -> Response {
    let Some(w) = session_wallet(&h) else { return err(StatusCode::UNAUTHORIZED, "Sign in first.") };
    let db = &app.index.db;
    let (a, ks, u, t) = (get(db, &w).await, list_keys(db, &w).await, usage(db, &w, 50).await, topups(db, &w).await);
    let (calls, spent) = used_since(db, &w, now() - 86_400).await;
    reply(StatusCode::OK, json!({
        "account": account_json(&a),
        "keys": ks.iter().map(|k| json!({ "id": k.id, "name": k.name, "prefix": k.key_prefix, "created": k.created })).collect::<Vec<_>>(),
        "last24h": { "calls": calls, "spentUsd": spent as f64 / 1e6 },
        "usage": u.iter().map(|x| json!({ "tool": x.tool, "costUsd": x.cost as f64 / 1e6, "at": x.at })).collect::<Vec<_>>(),
        "topups": t.iter().map(|x| json!({ "tx": x.tx, "chainId": x.chain, "usd": x.amount as f64 / 1e6, "at": x.at })).collect::<Vec<_>>(),
        "topup": { "open": durable(db), "payTo": PAY_TO, "chains": TOPUP_CHAINS.iter().map(|(id, n, a)| json!({ "chainId": id, "chain": n, "usdc": a })).collect::<Vec<_>>() },
    }))
}

/// New accounts that may get their first key from one address in a day.
const NEW_ACCOUNTS_A_DAY: usize = 3;

/// Whether `wallet` may get its first key from `ip` today. The same account asking again never counts twice.
fn may_start(seen: &mut (i64, HashMap<String, Vec<String>>), day: i64, ip: &str, wallet: &str) -> bool {
    if seen.0 != day {
        *seen = (day, HashMap::new());
    }
    let list = seen.1.entry(ip.into()).or_default();
    if list.iter().any(|w| w == wallet) {
        return true;
    }
    if list.len() >= NEW_ACCOUNTS_A_DAY {
        return false;
    }
    list.push(wallet.into());
    true
}
static STARTED: LazyLock<Mutex<(i64, HashMap<String, Vec<String>>)>> = LazyLock::new(Default::default);

/// POST /api/v1/account/key {name?}: create a new named API key (does not revoke existing keys).
pub async fn http_new_key(State(app): State<crate::App>, h: HeaderMap, body: axum::body::Bytes) -> Response {
    let Some(w) = session_wallet(&h) else { return err(StatusCode::UNAUTHORIZED, "Sign in first.") };
    let v: Value = serde_json::from_slice(&body).unwrap_or_default();
    let name = v["name"].as_str().unwrap_or("");
    // An account with a key or a balance is not new, so it is never held up here.
    if list_keys(&app.index.db, &w).await.is_empty()
        && get(&app.index.db, &w).await.balance <= 0
        && !may_start(&mut STARTED.lock().unwrap(), now() / 86_400, &crate::client_ip(&h), &w)
    {
        return err(StatusCode::TOO_MANY_REQUESTS, "Too many new accounts from your connection today. Use the key you have, or try again tomorrow. Need more calls? Write to hello@btb.finance.");
    }
    match create_named_key(&app.index.db, &w, name).await {
        Ok((meta, key)) => reply(StatusCode::OK, json!({
            "key": key, "id": meta.id, "name": meta.name, "prefix": meta.key_prefix,
            "note": "Copy this key now — for security it is shown once. Your other active keys keep working."
        })),
        Err(e) => err(StatusCode::BAD_REQUEST, &e),
    }
}

/// POST /api/v1/account/heard: how a signed in person heard about BTB, one of `stats::HEARD`. Only the total is kept.
pub async fn http_heard(h: HeaderMap, body: axum::body::Bytes) -> Response {
    static SAID: LazyLock<Mutex<std::collections::HashSet<String>>> = LazyLock::new(Default::default);
    let Some(w) = session_wallet(&h) else { return err(StatusCode::UNAUTHORIZED, "Sign in first.") };
    let v: Value = serde_json::from_slice(&body).unwrap_or_default();
    let Some(from) = crate::stats::HEARD.iter().find(|x| v["from"] == **x) else { return err(StatusCode::BAD_REQUEST, "Pick one of the answers shown.") };
    if SAID.lock().unwrap().insert(w) {
        crate::stats::record_heard(from);
    }
    reply(StatusCode::OK, json!({ "ok": true }))
}

/// DELETE /api/v1/account/key/{id}: revoke one specific API key.
pub async fn http_revoke_key(State(app): State<crate::App>, h: HeaderMap, axum::extract::Path(id): axum::extract::Path<String>) -> Response {
    let Some(w) = session_wallet(&h) else { return err(StatusCode::UNAUTHORIZED, "Sign in first.") };
    if revoke_key(&app.index.db, &w, &id).await {
        reply(StatusCode::OK, json!({ "ok": true, "revoked": id }))
    } else {
        err(StatusCode::NOT_FOUND, "Key not found.")
    }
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
    fn a_pile_of_new_accounts_stops() {
        use super::may_start;
        let mut s = Default::default();
        assert!(["a", "b", "c", "a"].iter().all(|w| may_start(&mut s, 1, "ip", w)));
        assert!(!may_start(&mut s, 1, "ip", "d") && may_start(&mut s, 1, "other", "d") && may_start(&mut s, 2, "ip", "d"));
    }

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

    /// Writes the account file, so only with a data folder of its own:
    /// BTB_DATA_DIR=/some/empty/folder cargo test backup_keeps_named_keys -- --ignored
    #[tokio::test]
    #[ignore]
    async fn backup_keeps_named_keys() {
        assert!(std::env::var("BTB_DATA_DIR").is_ok(), "set BTB_DATA_DIR to an empty folder");
        let (_, key) = super::create_named_key(&None, "0xAA", "bot").await.unwrap();
        let saved = super::export(&None).await.unwrap();
        super::with_file(|st| *st = Default::default());
        assert!(super::by_key(&None, &key).await.is_none());
        super::KEYS.lock().unwrap().clear();
        assert_eq!(super::import(&None, &saved).await.unwrap(), 1);
        assert_eq!(super::by_key(&None, &key).await.unwrap().wallet, "0xaa");
        // The admin list counts the calls of a known key and never holds the key or its hash.
        assert!(super::by_key(&None, "btb_unknown").await.is_none());
        let l = super::all_keys(&None).await.unwrap();
        assert_eq!((l.len(), l[0]["calls"].as_i64(), l[0]["owner"].as_str(), l[0]["name"].as_str()), (1, Some(1), Some("0xaa"), Some("bot")));
        let text = serde_json::to_string(&l).unwrap();
        assert!(!text.contains(&key) && !text.contains(&super::hash(&key)));
    }
}

// ---- backup and restore (src/backup.rs) ----

/// Everything needed to restore the accounts. An error when a table cannot be read: a partial backup would replace a good one.
pub async fn export(db: &Option<PgPool>) -> Result<Value, String> {
    let e = |e: sqlx::Error| e.to_string();
    Ok(match db {
        Some(db) => {
            let accounts: Vec<(String, Option<String>, Option<String>, i64, i64)> = sqlx::query_as("SELECT wallet, key_hash, key_prefix, balance, created FROM api_accounts").fetch_all(db).await.map_err(e)?;
            let keys: Vec<(String, String, String, String, String, i64, Option<i64>)> = sqlx::query_as("SELECT id, wallet, name, key_hash, key_prefix, created, revoked FROM api_keys").fetch_all(db).await.map_err(e)?;
            let topups: Vec<(String, i64, String, i64, i64)> = sqlx::query_as("SELECT tx, chain, wallet, amount, at FROM api_topups").fetch_all(db).await.map_err(e)?;
            let since = now() - 90 * 86_400;
            let usage: Vec<(String, String, i64, i64)> = sqlx::query_as("SELECT wallet, tool, cost, at FROM api_usage WHERE at >= $1").bind(since).fetch_all(db).await.map_err(e)?;
            json!({
                "version": 1, "at": now(),
                "accounts": accounts.into_iter().map(|(wallet, key_hash, key_prefix, balance, created)| Account { wallet, key_hash, key_prefix, balance, created }).collect::<Vec<_>>(),
                "keys": keys.into_iter().map(|(id, wallet, name, key_hash, key_prefix, created, revoked)| ApiKey { id, wallet, name, key_hash, key_prefix, created, revoked }).collect::<Vec<_>>(),
                "topups": topups.into_iter().map(|(tx, chain, wallet, amount, at)| Topup { tx, chain, wallet, amount, at }).collect::<Vec<_>>(),
                "usage": usage.into_iter().map(|(wallet, tool, cost, at)| Use { wallet, tool, cost, at }).collect::<Vec<_>>(),
            })
        }
        None => with_file(|st| json!({ "version": 1, "at": now(), "accounts": st.accounts.values().cloned().collect::<Vec<_>>(), "keys": st.keys, "topups": st.topups, "usage": st.usage })),
    })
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
    // Backups made before named keys were included have none.
    let keys: Vec<ApiKey> = serde_json::from_value(v["keys"].clone()).unwrap_or_default();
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
            for k in &keys {
                sqlx::query("INSERT INTO api_keys (id, wallet, name, key_hash, key_prefix, created, revoked) VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT DO NOTHING").bind(&k.id).bind(&k.wallet).bind(&k.name).bind(&k.key_hash).bind(&k.key_prefix).bind(k.created).bind(k.revoked).execute(&mut *t).await.map_err(|e| e.to_string())?;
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
            st.keys = keys;
            st.topups = topups;
            st.usage = usage;
        }),
    }
    Ok(n)
}
