//! Weekly BTB rewards, moved from Convex to Rust and Postgres: daily check-in, XP from every source (the website, the
//! API and MCP alike), the Friday split and the payout. Nobody claims: the server sends every share itself, many wallets
//! per transaction through Disperse, when Ethereum gas is at or under a fixed price.
//!
//! - XP rules are the same as before (`daily_xp`, `week_milestone_xp`, `hold_bonus_xp`, the 10% referral share).
//! - Transactions earn XP only when BTB built them: every sign link records its last step (target and calldata hash),
//!   and a hash reported by the sign page, `sign_status` or `tx_status` pays once it is on chain, sent from that wallet,
//!   to that target, with that calldata. So a swap through the API earns the same as one on the site.
//! - Friday 00:00 UTC: the week's pool-token tax is burned into BTB, and the treasury's whole BTB balance is split by the
//!   week's XP after the one-person-one-share rule (`counted_points`).
//! - From the week that starts 2027-01-01 (`GROW_FROM`): a share under `MIN_PAYOUT_RAW` (1,000 BTB) waits in the wallet's
//!   balance here and is sent once the balance reaches that. A wallet that does nothing for a whole week loses what waits;
//!   it goes back into that week's pot. A wallet whose portfolio is looked up earns `PORTFOLIO_XP` once a day.
//! - Payout: Disperse `disperseTokenSimple`, up to `BATCH` wallets a transaction, max fee `REWARDS_MAX_GWEI` (default
//!   0.05). A transaction that waits is sent again with the same nonce, never a second time with a new one; one that
//!   waits three days shows on /health. A transaction and what it pays are stored together before it is sent. When only
//!   a person can tell whether shares were paid, payouts stop (`hold`) until one has looked.
//! - Until the Convex data is imported (`/api/v1/admin/rewards/import`) this module is off: check-in answers "soon"
//!   and `btb_rewards` shows the pot only.

use alloy_primitives::{hex, keccak256, U256};
use serde_json::{json, Value};
use sqlx::postgres::PgPool;
use std::sync::OnceLock;
use std::time::Duration;

static DB: OnceLock<PgPool> = OnceLock::new();

const DAY_MS: i64 = 86_400_000;
const WEEK_MS: i64 = 604_800_000;
const BTB: &str = "0x88888888c90cd71b35830dabfd24743dbc135b51";
const OPOS: &str = "0x88888805e7e3d5c7fb002ad98f08250e79c298dc";
const DISPERSE: &str = "0xd152f549545093347a162dce210e7293f1452150";
const BEAR: &str = "0x88888888aba934cea0b4f0000fea62f1397d02a0";
/// 1e6 OPOS units burn into exactly 1 BTB unit; burn() refuses less than 1e24 units or a non-multiple of the ratio.
const MINT_RATIO: u128 = 1_000_000;
const MIN_OPOS_BURN: u128 = 1_000_000_000_000_000_000_000_000;
/// Smallest share sent (1 BTB); a smaller one stays in the treasury and joins next week's pot.
const MIN_SEND_RAW: u128 = 1_000_000_000_000_000_000;
/// A wallet's balance is sent once it reaches this (1,000 BTB); until then it waits and grows.
const MIN_PAYOUT_RAW: u128 = 1_000 * MIN_SEND_RAW;
/// The first week with a growing balance, and with XP for portfolio lookups: Friday 2027-01-01 00:00 UTC.
const GROW_FROM: i64 = 2_974;
/// Wallets per Disperse transaction.
const BATCH: usize = 400;
const HISTORY_CHAINS: [i64; 5] = [1, 8453, 4663, 42161, 10];

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS rw_users (wallet text PRIMARY KEY, joined_at bigint NOT NULL, last_checkin bigint, streak int NOT NULL DEFAULT 0,
  longest int NOT NULL DEFAULT 0, checkins int NOT NULL DEFAULT 0, points double precision NOT NULL DEFAULT 0,
  btb_at_checkin double precision, referred_by text, referral_xp double precision NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS rw_users_ref ON rw_users (referred_by);
CREATE TABLE IF NOT EXISTS rw_points (epoch int NOT NULL, wallet text NOT NULL, points double precision NOT NULL, full_share text,
  updated_at bigint NOT NULL, PRIMARY KEY (epoch, wallet));
CREATE INDEX IF NOT EXISTS rw_points_wallet ON rw_points (wallet);
CREATE TABLE IF NOT EXISTS rw_log (id bigserial PRIMARY KEY, wallet text NOT NULL, at bigint NOT NULL, xp double precision NOT NULL, reason text NOT NULL);
CREATE INDEX IF NOT EXISTS rw_log_wallet ON rw_log (wallet, at DESC);
CREATE TABLE IF NOT EXISTS rw_awards (wallet text NOT NULL, day bigint NOT NULL, key text NOT NULL, xp double precision NOT NULL,
  created_at bigint NOT NULL, PRIMARY KEY (wallet, day, key));
CREATE TABLE IF NOT EXISTS rw_signals (wallet text NOT NULL, epoch int NOT NULL, day int NOT NULL, at bigint NOT NULL,
  ip_hash text NOT NULL DEFAULT '', net_hash text NOT NULL DEFAULT '', device_id text NOT NULL DEFAULT '', fp_hash text NOT NULL DEFAULT '',
  PRIMARY KEY (wallet, day, ip_hash, device_id, fp_hash));
CREATE INDEX IF NOT EXISTS rw_signals_epoch ON rw_signals (epoch);
CREATE TABLE IF NOT EXISTS rw_epochs (epoch int PRIMARY KEY, state text NOT NULL, opos_burned text, pot_raw text, carry_raw text,
  total_points double precision, wallets int, burn_tx text, settled_at bigint, error text);
CREATE TABLE IF NOT EXISTS rw_results (epoch int NOT NULL, wallet text NOT NULL, points double precision NOT NULL,
  counted double precision NOT NULL, awarded_raw text NOT NULL, note text, PRIMARY KEY (epoch, wallet));
CREATE INDEX IF NOT EXISTS rw_results_wallet ON rw_results (wallet);
CREATE TABLE IF NOT EXISTS rw_payouts (id bigserial PRIMARY KEY, epoch int NOT NULL, wallet text NOT NULL, amount_raw text NOT NULL,
  state text NOT NULL, batch_id bigint, created_at bigint NOT NULL, UNIQUE (epoch, wallet));
CREATE INDEX IF NOT EXISTS rw_payouts_state ON rw_payouts (state, id);
CREATE INDEX IF NOT EXISTS rw_payouts_wallet ON rw_payouts (wallet);
CREATE TABLE IF NOT EXISTS rw_batches (id bigserial PRIMARY KEY, kind text NOT NULL, epoch int, nonce bigint NOT NULL, tx_hash text NOT NULL,
  raw_tx text NOT NULL, recipients int NOT NULL, total_raw text NOT NULL, state text NOT NULL, created_at bigint NOT NULL,
  last_sent_at bigint NOT NULL, error text);
CREATE TABLE IF NOT EXISTS rw_built (link_id text NOT NULL, chain bigint NOT NULL, wallet text NOT NULL, to_addr text NOT NULL,
  data_hash text NOT NULL, title text NOT NULL, created_at bigint NOT NULL, PRIMARY KEY (chain, wallet, to_addr, data_hash));
CREATE INDEX IF NOT EXISTS rw_built_link ON rw_built (link_id);
CREATE TABLE IF NOT EXISTS rw_lp (wallet text PRIMARY KEY, ok boolean NOT NULL, usd double precision NOT NULL, checked_at bigint NOT NULL);
CREATE TABLE IF NOT EXISTS rw_meta (key text PRIMARY KEY, value jsonb NOT NULL);
ALTER TABLE rw_users ADD COLUMN IF NOT EXISTS level int NOT NULL DEFAULT 1;
ALTER TABLE rw_users ADD COLUMN IF NOT EXISTS highest_level int NOT NULL DEFAULT 1;
ALTER TABLE rw_users ADD COLUMN IF NOT EXISTS active_days int NOT NULL DEFAULT 0;
ALTER TABLE rw_users ADD COLUMN IF NOT EXISTS qualifying_actions int NOT NULL DEFAULT 0;
ALTER TABLE rw_users ADD COLUMN IF NOT EXISTS shields int NOT NULL DEFAULT 0;
ALTER TABLE rw_users ADD COLUMN IF NOT EXISTS chest_count int NOT NULL DEFAULT 0;
ALTER TABLE rw_users ADD COLUMN IF NOT EXISTS last_active_epoch int;
ALTER TABLE rw_users ADD COLUMN IF NOT EXISTS hold_streak_weeks int NOT NULL DEFAULT 0;
ALTER TABLE rw_users ADD COLUMN IF NOT EXISTS level_btb_floor double precision NOT NULL DEFAULT 0;
ALTER TABLE rw_users ADD COLUMN IF NOT EXISTS partner text;
ALTER TABLE rw_built ADD COLUMN IF NOT EXISTS partner text;
CREATE TABLE IF NOT EXISTS rw_quests (wallet text NOT NULL, day bigint NOT NULL, quest_id text NOT NULL, track text NOT NULL, completed_at bigint NOT NULL, PRIMARY KEY (wallet, day, quest_id));
CREATE INDEX IF NOT EXISTS rw_quests_wallet ON rw_quests (wallet, day DESC);
CREATE TABLE IF NOT EXISTS rw_predictions (wallet text NOT NULL, day bigint NOT NULL, asset text NOT NULL, direction text NOT NULL, entry_price double precision NOT NULL, settled boolean NOT NULL DEFAULT false, won boolean, created_at bigint NOT NULL, PRIMARY KEY (wallet, day));
ALTER TABLE rw_predictions ADD COLUMN IF NOT EXISTS exit_price double precision;
CREATE TABLE IF NOT EXISTS rw_partner_domains (domain text PRIMARY KEY, wallet text NOT NULL, created_at bigint NOT NULL)
"#;

pub async fn init(db: &Option<PgPool>) {
    let Some(pool) = db.clone() else { return };
    for stmt in SCHEMA.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        if let Err(e) = sqlx::query(stmt).execute(&pool).await {
            tracing::warn!(error = %e, "rewards schema");
            return;
        }
    }
    if let Err(e) = welcome_earlier_users(&pool).await {
        tracing::warn!(error = %e, "rewards: earlier users not moved to level 3 yet");
    }
    let live = meta_get(&pool, "live").await.and_then(|v| v.as_bool()).unwrap_or(false);
    LIVE.store(live, std::sync::atomic::Ordering::Relaxed);
    let _ = DB.set(pool);
}

/// Once: a wallet that checked in before there were levels starts at level 3 (1.0x), so its XP does not fall, with its
/// days and transactions counted.
async fn welcome_earlier_users(db: &PgPool) -> Result<(), sqlx::Error> {
    let mut tx = db.begin().await?;
    if sqlx::query("INSERT INTO rw_meta (key, value) VALUES ('levels_started', 'true') ON CONFLICT DO NOTHING").execute(&mut *tx).await?.rows_affected() == 1 {
        sqlx::query(
            "UPDATE rw_users u SET level = 3, highest_level = 3, active_days = greatest(active_days, checkins),
             qualifying_actions = greatest(qualifying_actions, (SELECT count(*) FROM rw_awards a WHERE a.wallet = u.wallet AND a.key LIKE 'txday:%')::int)
             WHERE checkins > 0 AND level < 3",
        ).execute(&mut *tx).await?;
    }
    tx.commit().await
}

static LIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// True once the Convex data is imported: from then on check-ins, XP and payouts run here.
pub fn live() -> bool {
    DB.get().is_some() && LIVE.load(std::sync::atomic::Ordering::Relaxed)
}

fn db() -> Option<&'static PgPool> {
    DB.get()
}

async fn meta_get(db: &PgPool, key: &str) -> Option<Value> {
    sqlx::query_scalar::<_, Value>("SELECT value FROM rw_meta WHERE key = $1").bind(key).fetch_optional(db).await.ok().flatten()
}

async fn meta_set(db: &PgPool, key: &str, value: Value) {
    let _ = sqlx::query("INSERT INTO rw_meta (key, value) VALUES ($1, $2) ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value")
        .bind(key)
        .bind(value)
        .execute(db)
        .await;
}

pub(crate) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

// ── Rules (same numbers as convex/xpRules.ts) ───────────────────────────────

/// Weeks run Friday 00:00 UTC to Friday 00:00 UTC; unix time starts on a Thursday, so the first Friday is one day in.
pub fn epoch_at(ms: i64) -> i64 {
    (ms - DAY_MS).div_euclid(WEEK_MS)
}
pub fn epoch_window(epoch: i64) -> (i64, i64) {
    let start = DAY_MS + epoch * WEEK_MS;
    (start, start + WEEK_MS)
}
/// Day 1 = 10 XP, +2 each streak day, at most 50.
pub fn daily_xp(streak: i64) -> f64 {
    (10 + (streak - 1) * 2).min(50) as f64
}
/// Every 7th streak day: +50 per week of streak, growing until day 100 (+700), then +700 every 7th day.
pub fn week_milestone_xp(streak: i64) -> f64 {
    if streak <= 0 || streak % 7 != 0 {
        return 0.0;
    }
    (streak.min(100) / 7 * 50) as f64
}
/// 1 XP per 100 BTB held since the last check-in (the lower of then and now), at most 10,000.
pub fn hold_bonus_xp(before: Option<f64>, now: Option<f64>) -> f64 {
    match (before, now) {
        (Some(a), Some(b)) => (a.min(b) / 100.0).floor().clamp(0.0, HOLD_COUNTS_TO / 100.0),
        _ => 0.0,
    }
}
pub const REFERRAL_SHARE: f64 = 0.1;
/// BTB held above this adds nothing more.
pub const HOLD_COUNTS_TO: f64 = 1_000_000.0;
pub const TX_XP: f64 = 100.0;
pub const TX_XP_DAILY_CAP: i64 = 20;
pub const LP_MIN_USD: f64 = 1.0;
/// For a wallet whose portfolio is looked up, on the site, in the API or by an AI app: once a day.
pub const PORTFOLIO_XP: f64 = 10.0;
/// Wallets one internet connection can earn that for in a day, so a list of wallets fed to the API earns little.
const LOOKUPS_PER_CALLER: usize = 20;
const REFERRAL_REASON: &str = "A friend you invited earned XP";
/// The balance a payout needs, in BTB.
pub const MIN_PAYOUT_BTB: f64 = (MIN_PAYOUT_RAW / MIN_SEND_RAW) as f64;
pub const CHEST_XP: f64 = 30.0;
const MARKET_CALL_XP: f64 = 20.0;
const CALL_WON_REASON: &str = "Your Market Call was right";
const INTEGRATOR_XP_PER_TOOL: f64 = 5.0;
const INTEGRATOR_XP_DAILY_CAP: f64 = 50.0;

// ── BTB Mining 8-level progression rules ────────────────────────────────────

pub fn level_name(level: i32) -> &'static str {
    match level.clamp(1, 8) {
        1 => "Cub",
        2 => "Scout",
        3 => "Forager",
        4 => "Hunter",
        5 => "Grizzly",
        6 => "Kodiak",
        7 => "Polar",
        _ => "Ursa Major",
    }
}

pub fn level_multiplier(level: i32) -> f64 {
    match level.clamp(1, 8) {
        1 => 0.25,
        2 => 0.50,
        3 => 1.00,
        4 => 1.25,
        5 => 1.50,
        6 => 1.75,
        7 => 2.00,
        _ => 2.50,
    }
}

pub fn level_usd_requirement(level: i32) -> f64 {
    match level.clamp(1, 8) {
        1..=3 => 0.0,
        4 => 10.0,
        5 => 50.0,
        6 => 100.0,
        7 => 500.0,
        _ => 1000.0,
    }
}

pub fn bear_fast_track_level(bears: u64) -> i32 {
    match bears {
        10.. => 8,
        5..=9 => 7,
        3..=4 => 6,
        1..=2 => 5,
        _ => 0,
    }
}

pub fn partner_share_rate(btb_usd: f64, active_l3_users: i64) -> f64 {
    if btb_usd >= 1000.0 && active_l3_users >= 50 {
        0.20
    } else if btb_usd >= 100.0 && active_l3_users >= 10 {
        0.15
    } else {
        0.10
    }
}

fn level_active_days_req(level: i32) -> i32 {
    match level.clamp(1, 8) {
        1 => 0,
        2 => 3,
        3 => 7,
        4 => 14,
        5 => 21,
        6 => 30,
        7 => 45,
        _ => 60,
    }
}

fn level_actions_req(level: i32) -> i32 {
    match level.clamp(1, 8) {
        1 => 0,
        2 => 2,
        3 => 1,
        4 => 15,
        5 => 35,
        6 => 75,
        7 => 150,
        _ => 300,
    }
}

fn max_shields_for_level(level: i32) -> i32 {
    if level >= 7 {
        2
    } else if level >= 4 {
        1
    } else {
        0
    }
}

fn hold_streak_multiplier(hold_streak_weeks: i32) -> f64 {
    1.0 + 0.1 * hold_streak_weeks.clamp(0, 5) as f64
}

#[cfg(test)]
fn decay_step(level: i32, shields: i32) -> (i32, i32) {
    if level <= 1 {
        (1, shields.max(0))
    } else if shields > 0 {
        (level, shields - 1)
    } else {
        ((level - 1).max(1), 0)
    }
}

fn is_wallet(s: &str) -> bool {
    s.len() == 42 && s.starts_with("0x") && s[2..].chars().all(|c| c.is_ascii_hexdigit())
}

fn normalize_domain(raw: &str) -> Option<String> {
    let s = raw.trim().to_lowercase();
    let s = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")).unwrap_or(&s);
    let host = s.split('/').next().unwrap_or("").split('?').next().unwrap_or("").split('#').next().unwrap_or("");
    let host = host.split(':').next().unwrap_or("").trim_matches('.');
    if host.is_empty() || host.len() > 253 || !host.contains('.') || !host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
        return None;
    }
    Some(host.to_string())
}

fn caller_partner() -> Option<String> {
    crate::CALLER_PARTNER.try_with(|p| p.clone()).ok().flatten().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty())
}

fn caller_user() -> Option<String> {
    crate::CALLER_USER.try_with(|u| u.clone()).ok().flatten().map(|s| s.trim().to_lowercase()).filter(|s| is_wallet(s))
}

async fn resolve_partner_wallet(db: &PgPool, raw: &str) -> Option<String> {
    let s = raw.trim().to_lowercase();
    if is_wallet(&s) {
        return Some(s);
    }
    if s.len() == 8 && s.chars().all(|c| c.is_ascii_hexdigit()) {
        let hits: Vec<String> = sqlx::query_scalar("SELECT wallet FROM rw_users WHERE wallet LIKE $1 LIMIT 2")
            .bind(format!("0x{s}%")).fetch_all(db).await.unwrap_or_default();
        if hits.len() == 1 {
            return Some(hits[0].clone());
        }
    }
    None
}

async fn credit_partner(db: &PgPool, partner_raw: &str, user_wallet: &str, base_xp: f64, btb_price: Option<f64>) {
    if !(base_xp > 0.0) {
        return;
    }
    let Some(partner) = resolve_partner_wallet(db, partner_raw).await else { return };
    if partner == user_wallet {
        return;
    }
    let epoch = epoch_at(now_ms()) as i32;
    let active_l3: i64 = sqlx::query_scalar(
        "SELECT count(DISTINCT u.wallet) FROM rw_users u JOIN rw_points p ON p.wallet = u.wallet AND p.epoch = $1 WHERE u.partner = $2 AND u.level >= 3 AND p.points > 0",
    )
    .bind(epoch).bind(&partner).fetch_one(db).await.unwrap_or(0);
    let partner_btb: f64 = sqlx::query_scalar("SELECT coalesce(btb_at_checkin, 0) FROM rw_users WHERE wallet = $1")
        .bind(&partner).fetch_optional(db).await.ok().flatten().unwrap_or(0.0);
    let btb_usd = btb_price.map(|p| partner_btb * p).unwrap_or(0.0);
    let rate = partner_share_rate(btb_usd, active_l3);
    let bonus = (base_xp * rate * 100.0).round() / 100.0;
    if bonus > 0.0 {
        let _ = award_in(db, &partner, bonus, "Partner bonus XP", None, true).await;
    }
}

/// The DNS name that proves who owns a website: a TXT record there holds the partner's wallet.
fn proof_name(host: &str) -> String {
    format!("_btb.{}", host.strip_prefix("www.").unwrap_or(host))
}

fn proves(answer: &Value, wallet: &str) -> bool {
    answer["Answer"].as_array().into_iter().flatten().filter_map(|a| a["data"].as_str()).any(|t| t.trim_matches('"').trim().eq_ignore_ascii_case(wallet))
}

/// Links a website to a partner's wallet, once its DNS says so: else anyone could take the XP of someone else's site.
pub async fn register_partner_domain(http: &reqwest::Client, domain: &str, wallet: &str) -> Result<Value, String> {
    let db = db().ok_or("no database")?;
    let host = normalize_domain(domain).ok_or("Invalid domain name")?;
    let w = wallet.trim().to_lowercase();
    if !is_wallet(&w) {
        return Err("Invalid wallet address".into());
    }
    let name = proof_name(&host);
    let answer: Value = http.get("https://cloudflare-dns.com/dns-query").query(&[("name", name.as_str()), ("type", "TXT")]).header("accept", "application/dns-json")
        .timeout(Duration::from_secs(8)).send().await.map_err(|_| "The DNS check did not answer. Try again in a minute.")?
        .json().await.map_err(|_| "The DNS check did not answer. Try again in a minute.")?;
    if !proves(&answer, &w) {
        return Err(format!("To show that {host} is yours, add a DNS TXT record named {name} with the value {w}, wait a few minutes and send this again."));
    }
    sqlx::query("INSERT INTO rw_partner_domains (domain, wallet, created_at) VALUES ($1, $2, $3) ON CONFLICT (domain) DO UPDATE SET wallet = EXCLUDED.wallet, created_at = EXCLUDED.created_at")
        .bind(&host).bind(&w).bind(now_ms()).execute(db).await.map_err(|e| e.to_string())?;
    Ok(json!({ "ok": true, "domain": host, "wallet": w }))
}

pub async fn resolve_partner_domain(origin: &str) -> Option<String> {
    let db = db()?;
    let host = normalize_domain(origin)?;
    if let Some(w) = sqlx::query_scalar::<_, String>("SELECT wallet FROM rw_partner_domains WHERE domain = $1")
        .bind(&host).fetch_optional(db).await.ok().flatten()
    {
        return Some(w);
    }
    if let Some(bare) = host.strip_prefix("www.") {
        return sqlx::query_scalar::<_, String>("SELECT wallet FROM rw_partner_domains WHERE domain = $1")
            .bind(bare).fetch_optional(db).await.ok().flatten();
    }
    None
}

// ── Awarding XP ─────────────────────────────────────────────────────────────

/// Adds XP to a wallet: its lifetime total, this week's ledger (what pays), and its history; 10% more to whoever
/// invited it (one level). `full_share`: the XP came from something only a real user does, so this week the wallet
/// keeps its full share even inside a multi-wallet cluster.
pub async fn award(wallet: &str, xp: f64, reason: &str, full_share: Option<&str>) -> Result<(), String> {
    let db = db().ok_or("no database")?;
    award_in(db, &wallet.to_lowercase(), xp, reason, full_share, false).await
}

async fn award_in(db: &PgPool, wallet: &str, xp: f64, reason: &str, full_share: Option<&str>, from_referral: bool) -> Result<(), String> {
    award_on(&mut *db.acquire().await.map_err(|e| e.to_string())?, wallet, xp, reason, full_share, from_referral).await
}

/// The same on one connection, so it can be part of a bigger step.
fn award_on<'a>(c: &'a mut sqlx::PgConnection, wallet: &'a str, xp: f64, reason: &'a str, full_share: Option<&'a str>, from_referral: bool) -> futures::future::BoxFuture<'a, Result<(), String>> {
    Box::pin(async move {
        if !(xp > 0.0) {
            return Ok(());
        }
        let now = now_ms();
        let epoch = epoch_at(now) as i32;
        let e = |e: sqlx::Error| e.to_string();
        sqlx::query("INSERT INTO rw_users (wallet, joined_at, points) VALUES ($1, $2, $3) ON CONFLICT (wallet) DO UPDATE SET points = rw_users.points + EXCLUDED.points")
            .bind(wallet).bind(now).bind(xp).execute(&mut *c).await.map_err(e)?;
        if from_referral {
            sqlx::query("UPDATE rw_users SET referral_xp = referral_xp + $2 WHERE wallet = $1").bind(wallet).bind(xp).execute(&mut *c).await.map_err(e)?;
        }
        let full = if from_referral { None } else { full_share };
        sqlx::query(
            "INSERT INTO rw_points (epoch, wallet, points, full_share, updated_at) VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (epoch, wallet) DO UPDATE SET points = rw_points.points + EXCLUDED.points,
               full_share = coalesce(rw_points.full_share, EXCLUDED.full_share), updated_at = EXCLUDED.updated_at",
        )
        .bind(epoch).bind(wallet).bind(xp).bind(full).bind(now).execute(&mut *c).await.map_err(e)?;
        sqlx::query("INSERT INTO rw_log (wallet, at, xp, reason) VALUES ($1, $2, $3, $4)").bind(wallet).bind(now).bind(xp).bind(reason).execute(&mut *c).await.map_err(e)?;
        if !from_referral {
            let inviter: Option<String> = sqlx::query_scalar("SELECT referred_by FROM rw_users WHERE wallet = $1").bind(wallet).fetch_optional(&mut *c).await.map_err(e)?.flatten();
            if let Some(inv) = inviter.filter(|i| i != wallet) {
                award_on(c, &inv, xp * REFERRAL_SHARE, REFERRAL_REASON, None, true).await?;
            }
        }
        Ok(())
    })
}

/// Once-per-key award (the key is kept forever when `day` is 0, otherwise for that UTC day). False when it was paid before.
async fn once(db: &PgPool, wallet: &str, day: i64, key: &str, xp: f64) -> bool {
    sqlx::query("INSERT INTO rw_awards (wallet, day, key, xp, created_at) VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING")
        .bind(wallet).bind(day).bind(key).bind(xp).bind(now_ms())
        .execute(db).await.map(|r| r.rows_affected() == 1).unwrap_or(false)
}

// ── Chain reads ─────────────────────────────────────────────────────────────

pub(crate) async fn rpc(http: &reqwest::Client, chain: i64, method: &str, params: Value) -> Result<Value, String> {
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let v = crate::rpcpool::post(http, chain, &body, Duration::from_secs(12)).await?;
    if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
        return Err(err["message"].as_str().unwrap_or("rpc error").to_string());
    }
    Ok(v["result"].clone())
}

fn sel(sig: &str) -> String {
    hex::encode(&keccak256(sig.as_bytes())[..4])
}
fn word_addr(a: &str) -> String {
    format!("{:0>64}", a.trim_start_matches("0x").to_lowercase())
}
fn word_u(x: U256) -> String {
    format!("{:064x}", x)
}
pub(crate) fn parse_u(v: &Value) -> Option<U256> {
    let s = v.as_str()?.trim_start_matches("0x");
    if s.is_empty() {
        return Some(U256::ZERO);
    }
    U256::from_str_radix(&s[..s.len().min(64)], 16).ok()
}
async fn call(http: &reqwest::Client, to: &str, data: String, block: &str) -> Result<U256, String> {
    let r = rpc(http, 1, "eth_call", json!([{ "to": to, "data": format!("0x{data}") }, block])).await?;
    parse_u(&r).ok_or_else(|| "bad answer".into())
}
async fn balance_of(http: &reqwest::Client, token: &str, owner: &str, block: &str) -> Result<U256, String> {
    call(http, token, format!("{}{}", sel("balanceOf(address)"), word_addr(owner)), block).await
}
fn to_f(x: U256) -> f64 {
    x.to_string().parse::<f64>().unwrap_or(0.0) / 1e18
}

/// BTB held now, and at a random block in the last day (so one balance passed wallet to wallet earns once).
/// BTB in the wallet on Ethereum now; None when it could not be read, never a zero.
pub async fn held(http: &reqwest::Client, wallet: &str) -> Option<f64> {
    balance_of(http, BTB, wallet, "latest").await.ok().map(to_f)
}

async fn bear_count(http: &reqwest::Client, wallet: &str) -> u64 {
    bears_read(http, wallet).await.unwrap_or(0)
}

/// Bears held and staked; None when one of the two could not be read.
async fn bears_read(http: &reqwest::Client, wallet: &str) -> Option<u64> {
    let (held, staked) = futures::join!(
        balance_of(http, BEAR, wallet, "latest"),
        call(http, crate::btb::STAKING, format!("{}{}", sel("stakedCountOf(address)"), word_addr(wallet)), "latest"),
    );
    Some(u64::try_from(held.ok()?).ok()?.saturating_add(u64::try_from(staked.ok()?).ok()?))
}

async fn btb_now_and_before(http: &reqwest::Client, wallet: &str) -> (Option<f64>, Option<f64>) {
    let now = balance_of(http, BTB, wallet, "latest").await.ok().map(to_f);
    let mut b = [0u8; 4];
    let _ = getrandom::fill(&mut b);
    let back = 5 + (u32::from_le_bytes(b) % 7_200) as u64;
    let before = match rpc(http, 1, "eth_blockNumber", json!([])).await.ok().and_then(|v| parse_u(&v)) {
        Some(latest) => {
            let at = latest.saturating_sub(U256::from(back));
            balance_of(http, BTB, wallet, &format!("0x{at:x}")).await.ok().map(to_f)
        }
        None => None,
    };
    (now, before)
}

/// The $1 LP rule: an open LP position worth at least $1 anywhere BTB reads positions. When nothing could be read,
/// the wallet is let through rather than punished for an outage. A yes is kept 6 hours, a no 10 minutes.
async fn lp_gate(app: &crate::App, db: &PgPool, wallet: &str) -> bool {
    let row: Option<(bool, i64)> = sqlx::query_as("SELECT ok, checked_at FROM rw_lp WHERE wallet = $1").bind(wallet).fetch_optional(db).await.ok().flatten();
    if let Some((ok, at)) = row {
        let ttl = if ok { 6 * 3_600_000 } else { 600_000 };
        if now_ms() - at < ttl {
            return ok;
        }
    }
    let mut a = serde_json::Map::new();
    a.insert("wallet".into(), json!(wallet));
    let read = tokio::time::timeout(Duration::from_secs(25), crate::walletcache::get(app, "wallet_positions", &a)).await;
    let (ok, usd) = match read {
        Ok(Ok(v)) => {
            let usd = v["totals"]["valueUsd"].as_f64().unwrap_or(0.0);
            (usd >= LP_MIN_USD, usd)
        }
        _ => return true,
    };
    let _ = sqlx::query("INSERT INTO rw_lp (wallet, ok, usd, checked_at) VALUES ($1, $2, $3, $4) ON CONFLICT (wallet) DO UPDATE SET ok = EXCLUDED.ok, usd = EXCLUDED.usd, checked_at = EXCLUDED.checked_at")
        .bind(wallet).bind(ok).bind(usd).bind(now_ms()).execute(db).await;
    ok
}

// ── Check-in ────────────────────────────────────────────────────────────────

/// Where a check-in came from, hashed (convex/sybil.ts rules): never the IP itself.
pub struct Signal {
    pub ip: String,
    pub device_id: Option<String>,
    pub fp_hash: Option<String>,
}

fn salted(value: &str) -> String {
    use sha2::Digest;
    let salt = crate::keys::get("IP_SALT").unwrap_or_else(|| "btb".into());
    hex::encode(sha2::Sha256::digest(format!("{salt}:{value}").as_bytes()))[..32].to_string()
}
/// The network an IP sits in: an IPv4 /24 or an IPv6 /48.
fn network_of(ip: &str) -> String {
    if ip.contains(':') { ip.split(':').take(3).collect::<Vec<_>>().join(":") } else { ip.split('.').take(3).collect::<Vec<_>>().join(".") }
}
pub fn clean_id(s: Option<&str>) -> Option<String> {
    s.filter(|s| (8..=64).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).map(String::from)
}

/// The daily check-in. Counts the day for the streak; pays daily XP only with an LP worth $1; the holding bonus rests
/// on BTB read on chain, never on a number the browser sends.
pub async fn check_in(app: &crate::App, wallet: &str, signal: Signal, invite: Option<&str>) -> Result<Value, String> {
    if !live() {
        return Err("Check-in is moving to this page and opens here shortly. Until then, check in on btb.finance.".into());
    }
    let db = db().ok_or("no database")?;
    let wallet = wallet.to_lowercase();
    if !(wallet.len() == 42 && wallet.starts_with("0x") && wallet[2..].chars().all(|c| c.is_ascii_hexdigit())) {
        return Err("Invalid wallet address".into());
    }
    let now = now_ms();
    let today = now - now.rem_euclid(DAY_MS);
    let e = |e: sqlx::Error| e.to_string();
    let fresh = sqlx::query("INSERT INTO rw_users (wallet, joined_at) VALUES ($1, $2) ON CONFLICT DO NOTHING").bind(&wallet).bind(now).execute(db).await.map_err(e)?.rows_affected() == 1;
    // An invite counts only before the wallet's first check-in, and never moves a wallet that already has an inviter.
    if let Some(code) = invite.map(|c| c.trim().to_lowercase()).filter(|c| c.len() == 8 && c.chars().all(|x| x.is_ascii_hexdigit())) {
        let hits: Vec<String> = sqlx::query_scalar("SELECT wallet FROM rw_users WHERE wallet LIKE $1 LIMIT 2").bind(format!("0x{code}%")).fetch_all(db).await.unwrap_or_default();
        if hits.len() == 1 && hits[0] != wallet {
            let _ = sqlx::query("UPDATE rw_users SET referred_by = $2 WHERE wallet = $1 AND referred_by IS NULL AND checkins = 0").bind(&wallet).bind(&hits[0]).execute(db).await;
        }
    }
    let last: Option<i64> = sqlx::query_scalar("SELECT last_checkin FROM rw_users WHERE wallet = $1").bind(&wallet).fetch_one(db).await.map_err(e)?;
    if last.is_some_and(|l| l >= today) {
        return Ok(json!({ "alreadyCheckedIn": true }));
    }
    let ((btb_now, btb_before), has_lp, btb_px) = futures::join!(btb_now_and_before(&app.http, &wallet), lp_gate(app, db, &wallet), crate::btb::btb_price(&app.http));
    let req_partner = caller_partner();
    let resolved_req_partner = match req_partner.as_deref() {
        Some(p) => resolve_partner_wallet(db, p).await.filter(|pw| pw != &wallet),
        None => None,
    };
    let epoch = epoch_at(now) as i32;

    // One check-in a day even when two arrive at once: the row is locked and the day checked again.
    let mut tx = db.begin().await.map_err(e)?;
    let (last, streak, longest, held, level, hold_streak_weeks, last_active_epoch, stored_partner): (Option<i64>, i32, i32, Option<f64>, i32, i32, Option<i32>, Option<String>) =
        sqlx::query_as("SELECT last_checkin, streak, longest, btb_at_checkin, level, hold_streak_weeks, last_active_epoch, partner FROM rw_users WHERE wallet = $1 FOR UPDATE")
            .bind(&wallet).fetch_one(&mut *tx).await.map_err(e)?;
    if last.is_some_and(|l| l >= today) {
        return Ok(json!({ "alreadyCheckedIn": true }));
    }
    let consecutive = last.is_some_and(|l| l >= today - DAY_MS);
    let new_streak = if consecutive { streak as i64 + 1 } else { 1 };
    let held_before = match (held, btb_before) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, _) => a,
    };
    let new_hold_streak = match (held_before, btb_now) {
        (Some(prev), Some(curr)) if prev > 0.0 && curr < prev * 0.99 => 0,
        (Some(prev), Some(curr)) if prev > 0.0 && curr >= prev * 0.99 && last_active_epoch.is_some_and(|ep| ep < epoch) => (hold_streak_weeks + 1).min(5),
        _ => hold_streak_weeks.clamp(0, 5),
    };
    let mult = level_multiplier(level);
    let hold_mult = hold_streak_multiplier(new_hold_streak);
    let day_xp = if has_lp { (daily_xp(new_streak) * mult * hold_mult).round() } else { 0.0 };
    let milestone = if has_lp && level >= 3 { (week_milestone_xp(new_streak) * mult).round() } else { 0.0 };
    let hold = if consecutive { hold_bonus_xp(held_before, btb_now) } else { 0.0 };
    let effective_partner = stored_partner.clone().or_else(|| resolved_req_partner.clone());
    sqlx::query(
        "UPDATE rw_users SET last_checkin = $2, streak = $3, longest = greatest(longest, $3), checkins = checkins + 1,
         active_days = active_days + 1, last_active_epoch = $4, hold_streak_weeks = $5,
         btb_at_checkin = coalesce($6, btb_at_checkin), partner = coalesce(partner, $7) WHERE wallet = $1",
    )
    .bind(&wallet).bind(now).bind(new_streak as i32).bind(epoch).bind(new_hold_streak).bind(btb_now).bind(&resolved_req_partner)
    .execute(&mut *tx).await.map_err(e)?;
    tx.commit().await.map_err(e)?;
    let _ = longest;

    let earned = day_xp + milestone + hold;
    let mut extras = Vec::new();
    if milestone > 0.0 {
        extras.push(format!("+{milestone} week streak bonus"));
    }
    if hold > 0.0 {
        extras.push(format!("+{} for holding BTB", crate::pools::num_text(hold)));
    }
    let reason = format!("Daily check-in, day {new_streak}{}", if extras.is_empty() { String::new() } else { format!(" ({})", extras.join(", ")) });
    // Earning the holding bonus or reaching Level 5+ marks a real holder: it keeps its full share even inside a cluster.
    let full = if hold > 0.0 { Some("holds BTB") } else if level >= 5 { Some("Level 5 or more") } else { None };
    award_in(db, &wallet, earned, &reason, full, false).await?;
    if level >= 3 && earned > 0.0
        && let Some(p) = effective_partner.as_deref()
    {
        credit_partner(db, p, &wallet, earned, btb_px).await;
    }

    let ip_hash = if signal.ip.is_empty() { String::new() } else { salted(&signal.ip) };
    let net_hash = if signal.ip.is_empty() { String::new() } else { salted(&network_of(&signal.ip)) };
    let _ = sqlx::query("INSERT INTO rw_signals (wallet, epoch, day, at, ip_hash, net_hash, device_id, fp_hash) VALUES ($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT DO NOTHING")
        .bind(&wallet).bind(epoch).bind((now / DAY_MS) as i32).bind(now).bind(&ip_hash).bind(&net_hash)
        .bind(signal.device_id.unwrap_or_default()).bind(signal.fp_hash.unwrap_or_default())
        .execute(db).await;
    let _ = fresh;
    Ok(json!({
        "alreadyCheckedIn": false, "dailyXp": day_xp, "weekMilestone": milestone, "holdBonus": hold,
        "newStreak": new_streak, "needsLp": !has_lp, "earned": earned,
        "level": level, "rank": level_name(level), "multiplier": mult, "holdStreakWeeks": new_hold_streak,
    }))
}

// ── XP for transactions BTB built (site, API and MCP alike) ─────────────────

/// Remembers the last step of a sign link (the action itself, after any approvals), so its hash can earn XP later.
pub fn built(link_id: &str, chain: i64, wallet: &str, to: &str, data: &str, title: &str) {
    let Some(db) = db().cloned() else { return };
    if chain <= 0 || to.is_empty() {
        return;
    }
    let partner = caller_partner();
    let row = (link_id.to_lowercase(), chain, wallet.to_lowercase(), to.to_lowercase(), data_hash(data), title.chars().take(120).collect::<String>());
    tokio::spawn(async move {
        let _ = sqlx::query(
            "INSERT INTO rw_built (link_id, chain, wallet, to_addr, data_hash, title, created_at, partner) VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
             ON CONFLICT (chain, wallet, to_addr, data_hash) DO UPDATE SET link_id = EXCLUDED.link_id, created_at = EXCLUDED.created_at, partner = coalesce(EXCLUDED.partner, rw_built.partner)",
        )
        .bind(&row.0).bind(row.1).bind(&row.2).bind(&row.3).bind(&row.4).bind(&row.5).bind(now_ms()).bind(&partner)
        .execute(&db).await;
        // Links last 15 minutes; a day is plenty for the transaction to confirm.
        let _ = sqlx::query("DELETE FROM rw_built WHERE created_at < $1").bind(now_ms() - 2 * DAY_MS).execute(&db).await;
    });
}

fn data_hash(data: &str) -> String {
    let raw = hex::decode(data.trim_start_matches("0x")).unwrap_or_default();
    hex::encode(keccak256(&raw))
}

/// A sign-page report: the chain comes from the link, then the hash is checked like any other.
pub fn reported(http: &reqwest::Client, link_id: &str, hash: &str) {
    let Some(db) = db().cloned() else { return };
    if !live() || !hash.starts_with("0x") {
        return;
    }
    let (http, id, hash) = (http.clone(), link_id.to_lowercase(), hash.to_lowercase());
    tokio::spawn(async move {
        let chain: Option<i64> = sqlx::query_scalar("SELECT chain FROM rw_built WHERE link_id = $1 LIMIT 1").bind(&id).fetch_optional(&db).await.ok().flatten();
        if let Some(c) = chain {
            verify_tx(http, c, hash).await;
        }
    });
}

/// Any hash anyone asks about (tx_status, sign_status): if BTB built it, it earns XP once it confirms.
pub fn seen(http: &reqwest::Client, chain: i64, hash: &str) {
    if !live() || chain <= 0 || !(hash.len() == 66 && hash.starts_with("0x")) {
        return;
    }
    let (http, hash) = (http.clone(), hash.to_lowercase());
    tokio::spawn(verify_tx(http, chain, hash));
}

/// Hashes being followed now. Anyone can report one and each is followed for up to 20 minutes, so: once each, and at most
/// this many at a time (one left out can be reported again).
const MAX_CHECKING: usize = 300;
static CHECKING: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::LazyLock::new(Default::default);

struct Checking(String);

impl Checking {
    fn start(key: &str) -> Option<Checking> {
        let mut m = CHECKING.lock().unwrap_or_else(|e| e.into_inner());
        (m.len() < MAX_CHECKING && m.insert(key.to_string())).then(|| Checking(key.to_string()))
    }
}

impl Drop for Checking {
    fn drop(&mut self) {
        CHECKING.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
    }
}

/// The title and partner of the BTB step a transaction is, when BTB built it.
async fn built_info(db: &PgPool, chain: i64, tx: &Value) -> Option<(String, Option<String>)> {
    sqlx::query_as("SELECT title, partner FROM rw_built WHERE chain = $1 AND wallet = $2 AND to_addr = $3 AND data_hash = $4")
        .bind(chain).bind(tx["from"].as_str().unwrap_or("").to_lowercase()).bind(tx["to"].as_str().unwrap_or("").to_lowercase()).bind(data_hash(tx["input"].as_str().unwrap_or("0x")))
        .fetch_optional(db).await.ok().flatten()
}

async fn verify_tx(http: reqwest::Client, chain: i64, hash: String) {
    let Some(db) = db() else { return };
    let Some(_checking) = Checking::start(&format!("{chain}:{hash}")) else { return };
    let key = format!("tx:{chain}:{hash}");
    let done: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM rw_awards WHERE day = 0 AND key = $1)").bind(&key).fetch_one(db).await.unwrap_or(true);
    if done {
        return;
    }
    // Wait for it to confirm: up to 20 minutes.
    let mut receipt = Value::Null;
    let mut known = false;
    for i in 0..40 {
        // Nodes know a transaction before it confirms: stop at once when it is not one of ours.
        if !known && let Ok(tx) = rpc(&http, chain, "eth_getTransactionByHash", json!([hash])).await && !tx.is_null() {
            if built_info(db, chain, &tx).await.is_none() {
                return;
            }
            known = true;
        }
        if let Ok(r) = rpc(&http, chain, "eth_getTransactionReceipt", json!([hash])).await
            && !r.is_null()
        {
            receipt = r;
            break;
        }
        if i < 39 {
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    }
    if receipt["status"].as_str() != Some("0x1") {
        return;
    }
    let Ok(tx) = rpc(&http, chain, "eth_getTransactionByHash", json!([hash])).await else { return };
    let from = tx["from"].as_str().unwrap_or("").to_lowercase();
    let Some((title, partner)) = built_info(db, chain, &tx).await else { return };
    let now = now_ms();
    let today = now - now.rem_euclid(DAY_MS);
    let epoch = epoch_at(now) as i32;
    // Mark onchain_move quest & increment qualifying_actions on any confirmed BTB-built tx.
    let _ = sqlx::query("INSERT INTO rw_quests (wallet, day, quest_id, track, completed_at) VALUES ($1, $2, 'onchain_move', 'defi', $3) ON CONFLICT DO NOTHING")
        .bind(&from).bind(today).bind(now).execute(db).await;
    let _ = sqlx::query("INSERT INTO rw_users (wallet, joined_at, qualifying_actions, last_active_epoch) VALUES ($1, $2, 1, $3) ON CONFLICT (wallet) DO UPDATE SET qualifying_actions = rw_users.qualifying_actions + 1, last_active_epoch = $3")
        .bind(&from).bind(now).bind(epoch).execute(db).await;
    // Minting BTB Bears pays 1,000 XP a Bear (at most 200), outside the daily cap: count the mints in the receipt.
    let transfer = format!("0x{}", hex::encode(keccak256(b"Transfer(address,address,uint256)")));
    let mint_to = format!("0x{:0>64}", from.trim_start_matches("0x"));
    let bears = receipt["logs"].as_array().map(|logs| {
        logs.iter()
            .filter(|l| l["address"].as_str().map(str::to_lowercase).as_deref() == Some(BEAR))
            .filter(|l| {
                let t: Vec<String> = l["topics"].as_array().map(|t| t.iter().filter_map(|x| x.as_str().map(str::to_lowercase)).collect()).unwrap_or_default();
                t.len() == 4 && t[0] == transfer && t[1].trim_start_matches("0x").chars().all(|c| c == '0') && t[2] == mint_to
            })
            .count()
    }).unwrap_or(0);
    if chain == 1 && bears > 0 {
        let xp = (bears.min(200) * 1_000) as f64;
        if once(db, &from, 0, &key, xp).await {
            let _ = award_in(db, &from, xp, &format!("Minted {bears} BTB Bear{}", if bears == 1 { "" } else { "s" }), None, false).await;
            if let Some(p) = partner.as_deref() {
                let btb_px = crate::btb::btb_price(&http).await;
                credit_partner(db, p, &from, xp, btb_px).await;
            }
        }
        return;
    }
    let used: i64 = sqlx::query_scalar("SELECT count(*) FROM rw_awards WHERE wallet = $1 AND day = $2 AND key LIKE 'txday:%'").bind(&from).bind(today).fetch_one(db).await.unwrap_or(0);
    if used >= TX_XP_DAILY_CAP {
        return;
    }
    if !once(db, &from, 0, &key, TX_XP).await {
        return;
    }
    once(db, &from, today, &format!("txday:{key}"), TX_XP).await;
    let _ = award_in(db, &from, TX_XP, &title, None, false).await;
    if let Some(p) = partner.as_deref() {
        let btb_px = crate::btb::btb_price(&http).await;
        credit_partner(db, p, &from, TX_XP, btb_px).await;
    }
}

// ── Simulate XP ─────────────────────────────────────────────────────────────

const SIMULATE_XP: f64 = 100.0;
const SIMULATE_DAILY_CAP: f64 = 500.0;

/// Simulating on the site: 100 XP for the first pool checked each day and 100 for each chain researched that day, at
/// most 500 a day together, and only with an LP worth $1 (the same rule as check-in).
pub async fn simulate_xp(app: &crate::App, wallet: &str, chain_id: i64) -> Result<Value, String> {
    if !live() {
        return Ok(json!({ "awarded": 0 }));
    }
    let db = db().ok_or("no database")?;
    let w = wallet.to_lowercase();
    let now = now_ms();
    let today = now - now.rem_euclid(DAY_MS);
    let earned: f64 = sqlx::query_scalar("SELECT coalesce(sum(xp), 0) FROM rw_awards WHERE wallet = $1 AND day = $2 AND key LIKE 'simulate:%'").bind(&w).bind(today).fetch_one(db).await.unwrap_or(0.0);
    let mut keys = vec![("simulate:pool".to_string(), "Simulated a pool")];
    if chain_id > 0 && chain_id < 10_000_000 {
        keys.push((format!("simulate:chain:{chain_id}"), "Simulated on a new chain"));
    }
    // Skip the LP read when today's Simulate XP is already used up.
    if earned + SIMULATE_XP > SIMULATE_DAILY_CAP || !lp_gate(app, db, &w).await {
        return Ok(json!({ "awarded": 0 }));
    }
    let mut awarded = 0.0;
    for (k, why) in keys {
        if earned + awarded + SIMULATE_XP > SIMULATE_DAILY_CAP {
            break;
        }
        if once(db, &w, today, &k, SIMULATE_XP).await {
            award_in(db, &w, SIMULATE_XP, why, None, false).await?;
            awarded += SIMULATE_XP;
        }
    }
    Ok(json!({ "awarded": awarded }))
}

// ── XP for a portfolio lookup ───────────────────────────────────────────────

/// The day, and the wallets each caller looked up in it.
type Lookups = (i64, std::collections::HashMap<String, std::collections::HashSet<String>>);

/// Whether this caller can still earn for this wallet today.
fn may_earn(seen: &mut Lookups, day: i64, caller: &str, wallet: &str) -> bool {
    if seen.0 != day {
        *seen = (day, Default::default());
    }
    if seen.1.len() >= 50_000 && !seen.1.contains_key(caller) {
        return false;
    }
    let mine = seen.1.entry(caller.to_string()).or_default();
    mine.contains(wallet) || (mine.len() < LOOKUPS_PER_CALLER && mine.insert(wallet.to_string()))
}

/// A person or an app asked for this wallet's portfolio: the wallet earns its XP for today. Reads the server makes on
/// its own have no caller and earn nothing.
pub fn looked_up(wallet: &str) {
    static SEEN: std::sync::LazyLock<std::sync::Mutex<Lookups>> = std::sync::LazyLock::new(Default::default);
    let w = wallet.trim().to_lowercase();
    if !live() || epoch_at(now_ms()) < GROW_FROM || !(w.len() == 42 && w.starts_with("0x") && w[2..].chars().all(|c| c.is_ascii_hexdigit())) {
        return;
    }
    let (Some(db), Ok(ip)) = (db().cloned(), crate::CALLER_IP.try_with(|ip| ip.clone())) else { return };
    if !may_earn(&mut SEEN.lock().unwrap_or_else(|e| e.into_inner()), now_ms().div_euclid(DAY_MS), &ip, &w) {
        return;
    }
    tokio::spawn(async move {
        if let Err(e) = portfolio_xp(&db, &w).await {
            tracing::warn!(error = %e, "portfolio XP");
        }
    });
}

/// The same for a tool's answer. The wallet can be asked for by name (ENS); then the answer has its address.
pub fn tool_answered(tool: &str, args: &serde_json::Map<String, Value>, answer: &Value) {
    if matches!(tool, "wallet_overview" | "wallet_portfolio" | "wallet_tokens")
        && let Some(w) = [&args.get("wallet").cloned().unwrap_or_default(), &answer["wallet"]].into_iter().filter_map(|v| v.as_str()).find(|w| w.starts_with("0x"))
    {
        looked_up(w);
    }
}

/// The quest a tool ticks. Building a transaction ticks none: that quest counts when the transaction confirms.
fn quest_for_tool(tool: &str, track: &str) -> Option<(&'static str, f64, &'static str, &'static str)> {
    let track = match tool {
        "quick_token_check" | "token_scan" => "portfolio",
        "lp_range_sim" | "ask" => "yield",
        _ => track,
    };
    match track {
        "portfolio" => Some(("portfolio_check", 15.0, "Quest: Check a wallet or a coin", "portfolio")),
        "yield" => Some(("yield_lab", 25.0, "Quest: Compare yields", "yield")),
        "markets" => Some(("market_scout", 15.0, "Quest: Look at the market", "markets")),
        _ => None,
    }
}

/// Whether this internet connection may still earn game XP for this wallet today: like portfolio lookups, for at most
/// `LOOKUPS_PER_CALLER` wallets a day. Without a caller (the server's own work) there is nothing to earn.
fn caller_may_play(wallet: &str) -> bool {
    static SEEN: std::sync::LazyLock<std::sync::Mutex<Lookups>> = std::sync::LazyLock::new(Default::default);
    let Ok(ip) = crate::CALLER_IP.try_with(|ip| ip.clone()) else { return false };
    may_earn(&mut SEEN.lock().unwrap_or_else(|e| e.into_inner()), now_ms().div_euclid(DAY_MS), &ip, wallet)
}

const TOO_MANY: &str = "Too many wallets played from this internet connection today. Try again tomorrow.";

/// The quest a page of the site ticks when a player opens it.
fn quest_of_page(path: &str) -> Option<&'static str> {
    let first = path.trim_start_matches('/').split('/').next().unwrap_or("");
    Some(match first {
        "market" | "stocks" | "tokenized-stocks" | "funding" | "options" => "markets",
        "portfolio" | "scan" | "token" | "lp-check" => "portfolio",
        "earn" | "pools" | "pool" | "borrow" => "yield",
        _ => return None,
    })
}

pub fn page_seen(path: &str) {
    if let Some(track) = quest_of_page(path) {
        track_tool_call("", track, &Default::default(), &Value::Null);
    }
}

/// A question asked in Ask BTB.
pub fn asked() {
    track_tool_call("ask", "yield", &Default::default(), &Value::Null);
}

/// Hooks every API/MCP tool call into BTB Mining: preserves portfolio XP, ticks daily quests for verified
/// `rw_users` wallets, and awards capped daily Integrator XP to verified partners.
pub fn track_tool_call(tool: &str, track: &str, args: &serde_json::Map<String, Value>, answer: &Value) {
    tool_answered(tool, args, answer);
    if !live() {
        return;
    }
    let Some(db) = db().cloned() else { return };
    let partner = caller_partner();
    // An AI app names the wallet in the call itself.
    let user = caller_user().or_else(|| args.get("wallet").and_then(|w| w.as_str()).map(str::to_lowercase).filter(|w| is_wallet(w)));
    if partner.is_none() && user.is_none() {
        return;
    }
    static TRACKED: std::sync::LazyLock<std::sync::Mutex<(i64, std::collections::HashSet<String>)>> = std::sync::LazyLock::new(Default::default);
    let now = now_ms();
    let day_num = now.div_euclid(DAY_MS);
    let today = now - now.rem_euclid(DAY_MS);
    let epoch = epoch_at(now) as i32;
    let quest = quest_for_tool(tool, track);
    let tool_name = tool.to_string();

    let mut do_user = None;
    let mut do_partner = None;
    {
        let mut seen = TRACKED.lock().unwrap_or_else(|e| e.into_inner());
        if seen.0 != day_num {
            *seen = (day_num, Default::default());
        }
        if seen.1.len() < 100_000 {
            if let (Some(u), Some((qid, qxp, qreason, qtrack))) = (user.as_ref(), quest) {
                if !seen.1.contains(&format!("u:{u}:{qid}")) && caller_may_play(u) && seen.1.insert(format!("u:{u}:{qid}")) {
                    do_user = Some((u.clone(), qid, qxp, qreason, qtrack));
                }
            }
            if let Some(p) = partner.as_ref() {
                if seen.1.insert(format!("p:{p}:{tool_name}")) {
                    do_partner = Some(p.clone());
                }
            }
        }
    }
    if do_user.is_none() && do_partner.is_none() {
        return;
    }
    let partner_for_user = partner.clone();
    tokio::spawn(async move {
        if let Some((u, qid, qxp, qreason, qtrack)) = do_user {
            // Anti-spoofing: only credit quests for wallets already present in rw_users.
            let level: Option<i32> = sqlx::query_scalar("SELECT level FROM rw_users WHERE wallet = $1").bind(&u).fetch_optional(&db).await.ok().flatten();
            if level.is_none() {
                // Not checked in yet: the same quest counts when it is done again after that.
                TRACKED.lock().unwrap_or_else(|e| e.into_inner()).1.remove(&format!("u:{u}:{qid}"));
            }
            if let Some(lvl) = level {
                let inserted = sqlx::query("INSERT INTO rw_quests (wallet, day, quest_id, track, completed_at) VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING")
                    .bind(&u).bind(today).bind(qid).bind(qtrack).bind(now)
                    .execute(&db).await.map(|r| r.rows_affected() == 1).unwrap_or(false);
                if inserted {
                    let _ = sqlx::query("UPDATE rw_users SET qualifying_actions = qualifying_actions + 1, last_active_epoch = $2 WHERE wallet = $1")
                        .bind(&u).bind(epoch).execute(&db).await;
                    let xp = (qxp * level_multiplier(lvl)).round();
                    if once(&db, &u, today, &format!("quest:{qid}"), xp).await {
                        let _ = award_in(&db, &u, xp, qreason, None, false).await;
                        crate::web::mine_page::forget(&u);
                        if lvl >= 3
                            && let Some(p) = partner_for_user.as_deref()
                        {
                            credit_partner(&db, p, &u, xp, None).await;
                        }
                    }
                }
            }
        }
        if let Some(p_raw) = do_partner
            && let Some(pw) = resolve_partner_wallet(&db, &p_raw).await
        {
            let verified: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM rw_users WHERE wallet = $1) OR EXISTS (SELECT 1 FROM rw_partner_domains WHERE wallet = $1)")
                .bind(&pw).fetch_one(&db).await.unwrap_or(false);
            if verified {
                let earned: f64 = sqlx::query_scalar("SELECT coalesce(sum(xp), 0) FROM rw_awards WHERE wallet = $1 AND day = $2 AND key LIKE 'integrator:%'")
                    .bind(&pw).bind(today).fetch_one(&db).await.unwrap_or(INTEGRATOR_XP_DAILY_CAP);
                if earned + INTEGRATOR_XP_PER_TOOL <= INTEGRATOR_XP_DAILY_CAP
                    && once(&db, &pw, today, &format!("integrator:{tool_name}"), INTEGRATOR_XP_PER_TOOL).await
                {
                    let _ = award_in(&db, &pw, INTEGRATOR_XP_PER_TOOL, &format!("Integrator API XP ({tool_name})"), None, true).await;
                }
            }
        }
    });
}

// ── BTB Mining game state & actions ─────────────────────────────────────────

fn next_level_info(level: i32, highest_level: i32, active_days: i32, qualifying_actions: i32, level_btb_floor: f64, btb_held: f64, btb_usd: f64, bears: u64, real: bool) -> (bool, Value) {
    if level >= 8 {
        return (false, Value::Null);
    }
    let next = level + 1;
    let is_comeback = next <= highest_level;
    let days_req = if is_comeback { level_active_days_req(next) / 2 } else { level_active_days_req(next) };
    let actions_req = if is_comeback { level_actions_req(next) / 2 } else { level_actions_req(next) };
    let usd_req = level_usd_requirement(next);
    let bear_lvl = bear_fast_track_level(bears);
    let mut missing = Vec::new();
    if active_days < days_req {
        let rem = days_req - active_days;
        missing.push(format!("check in on {rem} more day{}", if rem == 1 { "" } else { "s" }));
    }
    if qualifying_actions < actions_req {
        let rem = actions_req - qualifying_actions;
        missing.push(format!("finish {rem} more quest{}", if rem == 1 { "" } else { "s" }));
    }
    if next == 3 {
        // Days and free quests are no proof: a script does those too.
        let proof_ok = is_comeback || real || bears >= 1 || btb_usd >= 10.0;
        if !proof_ok {
            missing.push(format!("do one of these: {}", PROOF_WORDS.replacen('A', "a", 1)));
        }
    }
    if usd_req > 0.0 {
        let holding_ok = btb_usd >= usd_req || bear_lvl >= next || (is_comeback && level_btb_floor > 0.0 && btb_held >= level_btb_floor);
        if !holding_ok {
            missing.push(format!("hold {}", holding_words(next)));
        }
    }
    let can_upgrade = missing.is_empty();
    // The same as a list to tick off, in the words the page shows.
    let need = |text: String, have: i32, of: i32| json!({ "text": text, "have": have.min(of), "of": of, "done": have >= of });
    let mut needs = vec![need(format!("Check in on {days_req} days"), active_days, days_req), need(format!("Finish {}", quests_word(actions_req)), qualifying_actions, actions_req)];
    if next == 3 && !is_comeback {
        needs.push(json!({ "text": "Do one of these", "detail": PROOF_WORDS, "done": real || bears >= 1 || btb_usd >= 10.0 }));
    }
    if usd_req > 0.0 {
        let holding_ok = btb_usd >= usd_req || bear_lvl >= next || (is_comeback && level_btb_floor > 0.0 && btb_held >= level_btb_floor);
        needs.push(json!({ "text": format!("Hold {}", holding_words(next)), "done": holding_ok }));
    }
    let info = json!({
        "needs": needs,
        "comeback": is_comeback,
        "level": next,
        "rank": level_name(next),
        "multiplier": level_multiplier(next),
        "usdRequired": usd_req,
        "activeDaysRequired": days_req,
        "actionsRequired": actions_req,
        // The names the page reads.
        "activeDays": days_req,
        "qualifyingActions": actions_req,
        "missing": missing,
    });
    (can_upgrade, info)
}

const PROOF_WORDS: &str = "A transaction made with BTB, $1 in a pool, $10 in BTB, or 1 Bear";

fn quests_word(n: i32) -> String {
    format!("{n} quest{}", if n == 1 { "" } else { "s" })
}

/// "$100 in BTB, or 3 Bears"
fn holding_words(level: i32) -> String {
    let bears = [1u64, 3, 5, 10].into_iter().find(|b| bear_fast_track_level(*b) >= level).unwrap_or(10);
    format!("${} in BTB, or {bears} Bear{}", crate::web::thousands(level_usd_requirement(level) as u64), if bears == 1 { "" } else { "s" })
}

/// Every level from the rules themselves: number, name, how much XP counts, and what it takes in words.
pub fn level_table() -> Vec<(i32, &'static str, f64, String)> {
    (1..=8)
        .map(|l| {
            let takes = match l {
                1 => "Everyone starts here".to_string(),
                _ => {
                    let base = format!("{} check in days, {}", level_active_days_req(l), quests_word(level_actions_req(l)));
                    match l {
                        2 => base,
                        3 => format!("{base}, and one of these: {}", PROOF_WORDS.replacen('A', "a", 1)),
                        _ => format!("{base}, and {}", holding_words(l)),
                    }
                }
            };
            (l, level_name(l), level_multiplier(l), takes)
        })
        .collect()
}

/// A confirmed transaction BTB built, or an open pool position when it was last read: what a script cannot fake for free.
async fn is_real(db: &PgPool, w: &str) -> bool {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM rw_quests WHERE wallet = $1 AND quest_id = 'onchain_move') OR EXISTS (SELECT 1 FROM rw_awards WHERE wallet = $1 AND key LIKE 'tx:%') OR EXISTS (SELECT 1 FROM rw_lp WHERE wallet = $1 AND ok AND usd >= $2)")
        .bind(w).bind(LP_MIN_USD).fetch_one(db).await.unwrap_or(false)
}

/// The five quests of a day. XP is what a player at this level gets; a transaction pays the same at every level.
pub fn quest_list(mult: f64, done: &[String], call: Option<&str>) -> Vec<Value> {
    let call = call.unwrap_or("Will BTC, ETH or BTB be up or down in 24 hours?");
    [
        ("market_scout", "Look at the market", 15.0, "/market", "Open Market or Stocks"),
        ("portfolio_check", "Check a wallet or a coin", 15.0, "/portfolio", "Open Portfolio or Token check"),
        ("yield_lab", "Compare yields", 25.0, "/pools", "Open Pools, Earn or Borrow"),
        ("onchain_move", "Make a transaction", TX_XP, "/swap", "Swap, bridge, deposit or borrow with BTB. Same XP at every level"),
        ("market_call", "Market Call", MARKET_CALL_XP, "/mine#market-call", call),
    ]
    .into_iter()
    .map(|(id, title, xp, href, what)| {
        let xp = if id == "onchain_move" { xp } else { (xp * mult).round() };
        json!({ "id": id, "title": title, "description": what, "xp": xp as i64, "done": done.iter().any(|d| d == id), "href": href })
    })
    .collect()
}

async fn build_mining_json(db: &PgPool, w: &str, btb_held_override: Option<f64>, btb_price: Option<f64>, bears: u64) -> Value {
    let now = now_ms();
    let today = now - now.rem_euclid(DAY_MS);
    let row: Option<(i32, i32, i32, i32, i32, i32, i32, f64, Option<f64>)> = sqlx::query_as(
        "SELECT level, highest_level, active_days, qualifying_actions, shields, chest_count, hold_streak_weeks, level_btb_floor, btb_at_checkin FROM rw_users WHERE wallet = $1",
    )
    .bind(w).fetch_optional(db).await.ok().flatten();
    let (level, highest_level, active_days, qualifying_actions, shields, chest_count, hold_streak_weeks, level_btb_floor, btb_at_checkin) =
        row.unwrap_or((1, 1, 0, 0, 0, 0, 0, 0.0, None));
    let done_ids: Vec<String> = sqlx::query_scalar("SELECT quest_id FROM rw_quests WHERE wallet = $1 AND day = $2")
        .bind(w).bind(today).fetch_all(db).await.unwrap_or_default();
    let chest_opened: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM rw_awards WHERE wallet = $1 AND day = $2 AND key = 'daily_chest')")
        .bind(w).bind(today).fetch_one(db).await.unwrap_or(false);
    let pred: Option<(String, String, f64, bool, Option<bool>)> = sqlx::query_as(
        "SELECT asset, direction, entry_price, settled, won FROM rw_predictions WHERE wallet = $1 AND day = $2",
    )
    .bind(w).bind(today).fetch_optional(db).await.ok().flatten();

    let last_call: Option<(String, String, Option<bool>, f64, Option<f64>)> = sqlx::query_as(
        "SELECT asset, direction, won, entry_price, exit_price FROM rw_predictions WHERE wallet = $1 AND settled AND day < $2 AND day >= $2 - $3 ORDER BY day DESC LIMIT 1",
    )
    .bind(w).bind(today).bind(3 * DAY_MS).fetch_optional(db).await.ok().flatten();
    let call_text = last_call.as_ref().map(|(a, d, won, _, _)| call_words(a, d, *won, level)).unwrap_or_else(|| format!("Up or down in 24 hours? If you are right you get {} XP more", (MARKET_CALL_XP * level_multiplier(level)).round()));

    let btb_held = btb_held_override.or(btb_at_checkin).unwrap_or(0.0);
    let btb_usd = btb_price.map(|p| btb_held * p).unwrap_or(0.0);
    let (can_upgrade, next_level) = next_level_info(level, highest_level, active_days, qualifying_actions, level_btb_floor, btb_held, btb_usd, bears, is_real(db, w).await);
    let quests = quest_list(level_multiplier(level), &done_ids, Some(&call_text));
    let completed = quests.iter().filter(|q| q["done"] == true).count();
    let prediction = pred.map(|(asset, direction, entry_price, settled, won)| {
        json!({ "asset": asset, "direction": direction, "entryPrice": entry_price, "settled": settled, "won": won })
    });
    json!({
        "level": level,
        "rank": level_name(level),
        "multiplier": level_multiplier(level),
        "highestLevel": highest_level,
        "holdStreakWeeks": hold_streak_weeks.clamp(0, 5),
        "holdBonusPct": hold_streak_weeks.clamp(0, 5) * 10,
        "shields": shields,
        "maxShields": max_shields_for_level(level),
        "activeDays": active_days,
        "qualifyingActions": qualifying_actions,
        "canUpgrade": can_upgrade,
        "nextLevel": next_level,
        "quests": quests,
        "chest": {
            "completed": completed,
            "required": 3,
            "ready": completed >= 3 && !chest_opened,
            "opened": chest_opened,
            "chestCount": chest_count,
        },
        "prediction": prediction,
        "lastCall": last_call.map(|(asset, direction, won, entry, exit)| json!({ "asset": asset, "direction": direction, "won": won, "result": match won { Some(true) => "right", Some(false) => "wrong", None => "flat" }, "entryPrice": entry, "exitPrice": exit })),
    })
}

pub async fn game_status(app: &crate::App, wallet: &str) -> Value {
    let Some(db) = db() else { return Value::Null };
    let w = wallet.trim().to_lowercase();
    if !is_wallet(&w) {
        return json!({ "error": "Invalid wallet address" });
    }
    let (btb_held, btb_px, bears) = futures::join!(held(&app.http, &w), crate::btb::btb_price(&app.http), bear_count(&app.http, &w));
    build_mining_json(db, &w, btb_held, btb_px, bears).await
}

pub fn mining_definition() -> Value {
    json!({ "name": "btb_mining", "title": "Play BTB Mining",
        "description": "BTB Mining is BTB's free daily game: XP earned in a week is a share of Friday's BTB. Playing it for the person is allowed and welcome. It is also their daily update, so never make calls only to tick quests: for each quest make the call in dailyUpdate, read the answer, and tell the person in plain words what is new (market moves, hacks, high gas, how their wallet is doing and what needs care, where their coins could earn more), with the numbers and what they can do about it here with BTB. A day: do \"checkin\", three quests with what you learned from each, then do \"open_chest\". \"status\" shows the day and what the next level needs; \"level_up\" moves up when ready. Market Call: BTC, ETH or BTB up or down in 24 hours, one a day, no money at stake. Right gives the XP again, wrong loses nothing, and a move under 0.01% is flat: no more XP, nothing lost. Show them the market first, then ask which way they think; do not choose for them. Make a transaction only when they want one: show its preview, and they sign it. This tool never signs or spends. The wallet is the player's own EVM address.",
        "inputSchema": { "type": "object", "properties": {
            "wallet": { "type": "string", "pattern": "^0x[0-9a-fA-F]{40}$", "description": "The player's wallet. Can be left out when the MCP address ends with ?wallet=0x..." },
            "do": { "type": "string", "enum": ["status", "checkin", "market_call", "open_chest", "level_up"], "description": "Default status." },
            "asset": { "type": "string", "enum": ["BTC", "ETH", "BTB"], "description": "For market_call. Default BTC." },
            "direction": { "type": "string", "enum": ["up", "down"], "description": "For market_call: the person's own guess." }
        } }, "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false } })
}

/// btb_mining: the whole game for an AI app. Every answer carries the day as it stands after the step.
pub async fn play(app: &crate::App, args: &serde_json::Map<String, Value>) -> Result<Value, String> {
    let arg = |k: &str| args.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
    let w = match arg("wallet") {
        Some(w) => Some(w.to_lowercase()).filter(|w| is_wallet(w)),
        None => caller_user(),
    }
    .ok_or("Input validation error: wallet must be the player's EVM address (0x...).")?;
    if db().is_none() || !live() {
        return Err("BTB Mining is not open on this server.".into());
    }
    let result = match arg("do").unwrap_or("status") {
        "status" => Value::Null,
        "checkin" => {
            if !caller_may_play(&w) {
                return Err(TOO_MANY.into());
            }
            let ip = crate::CALLER_IP.try_with(Clone::clone).unwrap_or_default();
            check_in(app, &w, Signal { ip, device_id: None, fp_hash: None }, None).await?
        }
        "market_call" => place_market_call(app, &w, arg("asset").unwrap_or("BTC"), arg("direction").ok_or("Input validation error: direction is up or down. Ask the player.")?).await?,
        "open_chest" => open_daily_chest(&w).await?,
        "level_up" => upgrade_level(app, &w).await?,
        _ => return Err("Input validation error: do is status, checkin, market_call, open_chest or level_up.".into()),
    };
    crate::web::mine_page::forget(&w);
    let mut v = game_status(app, &w).await;
    let last: Option<i64> = sqlx::query_scalar("SELECT last_checkin FROM rw_users WHERE wallet = $1").bind(&w).fetch_optional(db().ok_or("no database")?).await.ok().flatten().flatten();
    let now = now_ms();
    let checked = last.is_some_and(|l| l >= now - now.rem_euclid(DAY_MS));
    v["wallet"] = json!(w);
    v["checkedInToday"] = json!(checked);
    v["next"] = json!(next_step(checked, &v));
    v["dailyUpdate"] = daily_update(&w, &v);
    v["howToPlay"] = json!("Do not only tick quests. Make each call in dailyUpdate, then tell the person what you found in a few plain sentences with the numbers, what it means for them, and what they can do about it with BTB. If a call fails or finds nothing new, say that.");
    v["page"] = json!("https://btb.finance/mine");
    v["questsCount"] = json!(format!("A call counts for a quest when its args have this wallet, as in dailyUpdate. To count every call, connect with https://btb.finance/api/mcp?wallet={w}"));
    if !result.is_null() {
        v["result"] = result;
    }
    Ok(v)
}

/// The quests still open, each with the calls that tell the person something, and what to tell them from it.
fn daily_update(w: &str, v: &Value) -> Value {
    let open = |id: &str| v["quests"].as_array().into_iter().flatten().any(|q| q["id"] == id && q["done"] != true);
    // The wallet is in every call: that is how a question about the market counts for this player.
    let call = |tool: &str, action: &str, mut args: Value| {
        args["wallet"] = json!(w);
        json!({ "tool": tool, "action": action, "args": args })
    };
    let mut out = Vec::new();
    let mut add = |quest: &str, calls: Vec<Value>, tell: &str| if open(quest) { out.push(json!({ "quest": quest, "calls": calls, "tell": tell })) };
    add("market_scout", vec![call("market", "now", json!({})), call("market", "hacks", json!({})), call("market", "sentiment", json!({}))],
        "What needs attention today: coins off their peg, new hacks and whether the person uses what was hacked, high gas, and the mood of the market.");
    add("portfolio_check", vec![call("wallet", "overview", json!({ "wallet": w }))],
        "What the wallet is worth and how it changed, fees waiting, pool positions out of range, loans at risk, and the one thing to look at first.");
    add("yield_lab", vec![call("yield", "compare", json!({ "token": "USDC" }))],
        "Use a coin they hold in place of USDC when you know one. Where it earns the most now, the risk of that place, and how it compares with what they get today.");
    add("market_call", vec![call("token", "price", json!({ "symbol": "BTC" }))],
        "The price now and how it moved. Then ask: up or down in 24 hours? Send their answer with do=market_call.");
    add("onchain_move", vec![], "Only if they want to act on something above: build it with BTB (swap, bridge, deposit, borrow), show the preview, and they sign it.");
    json!(out)
}

/// The one thing to do now, in words.
fn next_step(checked: bool, v: &Value) -> String {
    if !checked {
        return "Check in for today.".into();
    }
    if v["canUpgrade"] == true {
        return format!("Level {} is ready: level up.", v["nextLevel"]["level"]);
    }
    if v["chest"]["ready"] == true {
        return "Three quests are done: open the chest.".into();
    }
    // A transaction is never needed: only when the person wants one.
    let left = |tx: bool| v["quests"].as_array().into_iter().flatten().filter(move |q| q["done"] != true && (q["id"] == "onchain_move") == tx);
    let open: Vec<&str> = left(false).filter_map(|q| q["title"].as_str()).collect();
    let optional = left(true).next().map(|q| format!(" Optional: {} (+{} XP).", q["title"].as_str().unwrap_or(""), q["xp"])).unwrap_or_default();
    if v["chest"]["opened"] == true {
        return match (open.is_empty(), optional.is_empty()) {
            (false, _) => format!("The chest is open. More XP is still there today: {}.{optional}", open.join(", ")),
            (true, false) => format!("The chest is open and the quests are done.{optional} A new day starts at 00:00 UTC."),
            (true, true) => "All done for today. Come back after 00:00 UTC.".into(),
        };
    }
    format!("Finish {} more of these quests: {}.{optional}", 3 - v["chest"]["completed"].as_i64().unwrap_or(0).clamp(0, 3), open.join(", "))
}

/// The last Market Call in words; `won` None: the price is where it was.
fn call_words(asset: &str, direction: &str, won: Option<bool>, level: i32) -> String {
    match won {
        Some(true) => format!("Your last call, {asset} {direction}, was right: +{} XP", (MARKET_CALL_XP * level_multiplier(level)).round()),
        Some(false) => format!("Your last call, {asset} {direction}, was wrong. Nothing lost, try again today"),
        None => format!("Your last call, {asset} {direction}, ended flat: the price did not move. Nothing lost, try again today"),
    }
}

pub async fn open_daily_chest(wallet: &str) -> Result<Value, String> {
    if !live() {
        return Err("Rewards are not live yet".into());
    }
    let db = db().ok_or("no database")?;
    let w = wallet.trim().to_lowercase();
    if !is_wallet(&w) {
        return Err("Invalid wallet address".into());
    }
    let now = now_ms();
    let today = now - now.rem_euclid(DAY_MS);
    let e = |e: sqlx::Error| e.to_string();
    let completed: i64 = sqlx::query_scalar("SELECT count(*) FROM rw_quests WHERE wallet = $1 AND day = $2")
        .bind(&w).bind(today).fetch_one(db).await.map_err(e)?;
    if completed < 3 {
        return Err(format!("Finish 3 quests to open the chest. You have {completed} of 3"));
    }
    if !caller_may_play(&w) {
        return Err(TOO_MANY.into());
    }
    let _ = sqlx::query("INSERT INTO rw_users (wallet, joined_at) VALUES ($1, $2) ON CONFLICT DO NOTHING")
        .bind(&w).bind(now).execute(db).await.map_err(e)?;
    let (level, chest_count, shields): (i32, i32, i32) = sqlx::query_as("SELECT level, chest_count, shields FROM rw_users WHERE wallet = $1")
        .bind(&w).fetch_one(db).await.map_err(e)?;
    let xp = (CHEST_XP * level_multiplier(level)).round();
    if !once(db, &w, today, "daily_chest", xp).await {
        return Err("You already opened today's chest".into());
    }
    let new_chests = chest_count + 1;
    let max_s = max_shields_for_level(level);
    let shield_earned = new_chests % 7 == 0 && shields < max_s;
    let new_shields = if shield_earned { shields + 1 } else { shields };
    sqlx::query("UPDATE rw_users SET chest_count = $2, shields = $3, last_active_epoch = $4 WHERE wallet = $1")
        .bind(&w).bind(new_chests).bind(new_shields).bind(epoch_at(now) as i32)
        .execute(db).await.map_err(e)?;
    award_in(db, &w, xp, "Daily Chest opened", None, false).await?;
    Ok(json!({
        "ok": true,
        "xp": xp,
        "chestCount": new_chests,
        "shields": new_shields,
        "maxShields": max_s,
        "shieldEarned": shield_earned,
    }))
}

const CALL_ASSETS: [&str; 3] = ["BTC", "ETH", "BTB"];

async fn market_call_price(http: &reqwest::Client, asset: &str) -> Option<f64> {
    let p = match asset {
        // Not the one kept for 10 minutes: an old price would make the call easy to win, or flat.
        "BTB" => crate::btb::btb_price_within(http, Duration::from_secs(30)).await,
        "ETH" => crate::prices::usd_of(&[(1, "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2".into())]).into_values().next(),
        "BTC" => crate::prices::usd_of(&[(1, "0x2260fac5e5542a773aa44fbcfedf7c193bc2c599".into())]).into_values().next(),
        _ => None,
    };
    p.filter(|p| p.is_finite() && *p > 0.0)
}

/// A move smaller than this is flat: two reads of a quiet pool differ by that much without a trade.
const FLAT: f64 = 0.0001;

/// Whether the call was right; None when the price is where it was (flat): no more XP, and nothing lost.
fn call_result(direction: &str, entry: f64, now: f64) -> Option<bool> {
    (entry > 0.0 && (now / entry - 1.0).abs() >= FLAT).then(|| (now > entry) == (direction == "up"))
}

/// Every Market Call gets its result 24 hours after it was made; a right one gives its XP again. One without a price
/// waits for the next round. The result and the XP are stored together, so nobody is paid twice.
async fn settle_calls(db: &PgPool, now: i64, prices: &std::collections::HashMap<&str, f64>) -> Result<usize, String> {
    let e = |e: sqlx::Error| e.to_string();
    let due: Vec<(String, i64, String, String, f64)> = sqlx::query_as("SELECT wallet, day, asset, direction, entry_price FROM rw_predictions WHERE NOT settled AND created_at <= $1 ORDER BY created_at LIMIT 2000")
        .bind(now - DAY_MS).fetch_all(db).await.map_err(e)?;
    let mut n = 0;
    for (w, day, asset, dir, entry) in due {
        let Some(price) = prices.get(asset.as_str()) else { continue };
        let won = call_result(&dir, entry, *price);
        let mut tx = db.begin().await.map_err(e)?;
        if sqlx::query("UPDATE rw_predictions SET settled = true, won = $3, exit_price = $4 WHERE wallet = $1 AND day = $2 AND NOT settled").bind(&w).bind(day).bind(won).bind(price).execute(&mut *tx).await.map_err(e)?.rows_affected() == 0 {
            continue;
        }
        if won == Some(true) {
            let level: i32 = sqlx::query_scalar("SELECT level FROM rw_users WHERE wallet = $1").bind(&w).fetch_optional(&mut *tx).await.map_err(e)?.unwrap_or(1);
            award_on(&mut tx, &w, (MARKET_CALL_XP * level_multiplier(level)).round(), CALL_WON_REASON, None, false).await?;
        }
        tx.commit().await.map_err(e)?;
        n += 1;
    }
    Ok(n)
}

async fn settle_due_calls(http: &reqwest::Client, db: &PgPool) -> Result<usize, String> {
    let due: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM rw_predictions WHERE NOT settled AND created_at <= $1)").bind(now_ms() - DAY_MS).fetch_one(db).await.map_err(|e| e.to_string())?;
    if !due {
        return Ok(0);
    }
    let mut prices = std::collections::HashMap::new();
    for a in CALL_ASSETS {
        if let Some(p) = market_call_price(http, a).await {
            prices.insert(a, p);
        }
    }
    settle_calls(db, now_ms(), &prices).await
}

pub async fn place_market_call(app: &crate::App, wallet: &str, asset: &str, direction: &str) -> Result<Value, String> {
    if !live() {
        return Err("Rewards are not live yet".into());
    }
    let db = db().ok_or("no database")?;
    let w = wallet.trim().to_lowercase();
    if !is_wallet(&w) {
        return Err("Invalid wallet address".into());
    }
    let dir = direction.trim().to_lowercase();
    if dir != "up" && dir != "down" {
        return Err("direction must be 'up' or 'down'".into());
    }
    let sym = asset.trim().to_uppercase();
    if !CALL_ASSETS.contains(&sym.as_str()) {
        return Err("asset must be BTC, ETH or BTB".into());
    }
    if !caller_may_play(&w) {
        return Err(TOO_MANY.into());
    }
    let now = now_ms();
    let today = now - now.rem_euclid(DAY_MS);
    let epoch = epoch_at(now) as i32;
    let e = |e: sqlx::Error| e.to_string();
    let entry_price = market_call_price(&app.http, &sym).await.ok_or("There is no fresh price right now. Try again in a minute.")?;
    let inserted = sqlx::query(
        "INSERT INTO rw_predictions (wallet, day, asset, direction, entry_price, settled, created_at) VALUES ($1, $2, $3, $4, $5, false, $6) ON CONFLICT DO NOTHING",
    )
    .bind(&w).bind(today).bind(&sym).bind(&dir).bind(entry_price).bind(now)
    .execute(db).await.map_err(e)?.rows_affected() == 1;
    if !inserted {
        return Err("You already made today's Market Call".into());
    }
    let _ = sqlx::query("INSERT INTO rw_users (wallet, joined_at, qualifying_actions, last_active_epoch) VALUES ($1, $2, 1, $3) ON CONFLICT (wallet) DO UPDATE SET qualifying_actions = rw_users.qualifying_actions + 1, last_active_epoch = $3")
        .bind(&w).bind(now).bind(epoch).execute(db).await.map_err(e)?;
    let _ = sqlx::query("INSERT INTO rw_quests (wallet, day, quest_id, track, completed_at) VALUES ($1, $2, 'market_call', 'game', $3) ON CONFLICT DO NOTHING")
        .bind(&w).bind(today).bind(now).execute(db).await;
    let level: i32 = sqlx::query_scalar("SELECT level FROM rw_users WHERE wallet = $1").bind(&w).fetch_optional(db).await.ok().flatten().unwrap_or(1);
    let xp = (MARKET_CALL_XP * level_multiplier(level)).round();
    if once(db, &w, today, "market_call", xp).await {
        award_in(db, &w, xp, &format!("Market Call: {sym} {dir}"), None, false).await?;
    }
    Ok(json!({
        "ok": true,
        "asset": sym,
        "direction": dir,
        "entryPrice": entry_price,
        "xp": xp,
    }))
}

pub async fn upgrade_level(app: &crate::App, wallet: &str) -> Result<Value, String> {
    if !live() {
        return Err("Rewards are not live yet".into());
    }
    let db = db().ok_or("no database")?;
    let w = wallet.trim().to_lowercase();
    if !is_wallet(&w) {
        return Err("Invalid wallet address".into());
    }
    let e = |e: sqlx::Error| e.to_string();
    let row: Option<(i32, i32, i32, i32, f64)> = sqlx::query_as(
        "SELECT level, highest_level, active_days, qualifying_actions, level_btb_floor FROM rw_users WHERE wallet = $1",
    )
    .bind(&w).fetch_optional(db).await.map_err(e)?;
    let (level, highest_level, active_days, qualifying_actions, level_btb_floor) = row.ok_or("Check in first before upgrading")?;
    if level >= 8 {
        return Err("You are at the highest level, 8".into());
    }
    let ((btb_now, btb_before), btb_px, bears) = futures::join!(btb_now_and_before(&app.http, &w), crate::btb::btb_price(&app.http), bear_count(&app.http, &w));
    let btb_held = match (btb_now, btb_before) {
        (Some(a), Some(b)) => a.min(b),
        (Some(a), None) => a,
        _ => 0.0,
    };
    let btb_usd = btb_px.map(|p| btb_held * p).unwrap_or(0.0);
    let (can_upgrade, info) = next_level_info(level, highest_level, active_days, qualifying_actions, level_btb_floor, btb_held, btb_usd, bears, is_real(db, &w).await);
    if !can_upgrade {
        let missing: Vec<&str> = info["missing"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
        return Err(format!("Not yet. Still to do: {}", missing.join("; ")));
    }
    let next = level + 1;
    let new_highest = highest_level.max(next);
    let usd_req = level_usd_requirement(next);
    // Bears carry a level without BTB, so no number of BTB stands for it then.
    let new_floor = if usd_req > 0.0 && btb_usd >= usd_req { btb_held } else if bear_fast_track_level(bears) >= next { 0.0 } else { level_btb_floor };
    sqlx::query("UPDATE rw_users SET level = $2, highest_level = $3, level_btb_floor = $4, last_active_epoch = $5 WHERE wallet = $1")
        .bind(&w).bind(next).bind(new_highest).bind(new_floor).bind(epoch_at(now_ms()) as i32)
        .execute(db).await.map_err(e)?;
    Ok(json!({
        "ok": true,
        "level": next,
        "rank": level_name(next),
        "multiplier": level_multiplier(next),
        "highestLevel": new_highest,
    }))
}

/// Called during Friday settlement: for wallets inactive in `closed_epoch` with `level > 1`,
/// consumes 1 shield if `shields > 0`, otherwise decrements `level = GREATEST(1, level - 1)`.
pub async fn apply_weekly_decay(db: &PgPool, closed_epoch: i64) {
    let Ok(mut conn) = db.acquire().await else { return };
    let acted = active(&mut conn, closed_epoch, None).await.unwrap_or_default();
    if acted.is_empty() {
        // Avoid punishing everyone if no one could be active during an outage week.
        return;
    }
    let here: Vec<&String> = acted.iter().collect();
    let _ = sqlx::query(
        "UPDATE rw_users
         SET level = CASE WHEN shields > 0 THEN level ELSE GREATEST(1, level - 1) END,
             shields = CASE WHEN shields > 0 THEN shields - 1 ELSE shields END
         WHERE level > 1
           AND coalesce(last_active_epoch, -1) < $1
           AND NOT (wallet = ANY($2))",
    )
    .bind(closed_epoch as i32).bind(&here)
    .execute(db).await;
}

/// The level a wallet's BTB and Bears still carry, and the number of BTB that level now stands on. The price may fall:
/// who holds as many BTB as when the level was reached keeps it. Levels 1 to 3 need no BTB.
fn carried_level(level: i32, floor: f64, held: f64, price: f64, bears: u64) -> (i32, f64) {
    if level <= 3 || bear_fast_track_level(bears) >= level {
        return (level, floor);
    }
    // A hair less than before is rounding, not selling.
    if (floor > 0.0 && held >= floor * 0.99) || held * price >= level_usd_requirement(level) {
        return (level, floor);
    }
    let l = (4..level).rev().find(|l| bear_fast_track_level(bears) >= *l || held * price >= level_usd_requirement(*l)).unwrap_or(3);
    (l, if l > 3 && held * price >= level_usd_requirement(l) { held } else { 0.0 })
}

/// After a week closed: who sold the BTB or Bears a level needs goes down to the level what is left carries. A wallet
/// that could not be read keeps its level.
async fn check_holdings(http: &reqwest::Client, db: &PgPool) {
    use futures::StreamExt;
    let Some(price) = crate::btb::btb_price(http).await.filter(|p| *p > 0.0) else { return };
    let rows: Vec<(String, i32, f64)> = sqlx::query_as("SELECT wallet, level, level_btb_floor FROM rw_users WHERE level > 3").fetch_all(db).await.unwrap_or_default();
    futures::stream::iter(rows).for_each_concurrent(4, |(w, level, floor)| async move {
        let ((Some(now), before), Some(bears)) = futures::join!(btb_now_and_before(http, &w), bears_read(http, &w)) else { return };
        let (l, f) = carried_level(level, floor, before.map_or(now, |b| b.min(now)), price, bears);
        if l != level {
            let _ = sqlx::query("UPDATE rw_users SET level = $2, level_btb_floor = $3 WHERE wallet = $1 AND level = $4").bind(&w).bind(l).bind(f).bind(level).execute(db).await;
        }
    }).await;
}

/// Once a day per wallet; the mark and the XP are stored together. False when today's was already given.
async fn portfolio_xp(db: &PgPool, wallet: &str) -> Result<bool, String> {
    let e = |e: sqlx::Error| e.to_string();
    let now = now_ms();
    let mut tx = db.begin().await.map_err(e)?;
    let new = sqlx::query("INSERT INTO rw_awards (wallet, day, key, xp, created_at) VALUES ($1, $2, 'portfolio', $3, $4) ON CONFLICT DO NOTHING")
        .bind(wallet).bind(now - now.rem_euclid(DAY_MS)).bind(PORTFOLIO_XP).bind(now).execute(&mut *tx).await.map_err(e)?.rows_affected() == 1;
    if new {
        award_on(&mut tx, wallet, PORTFOLIO_XP, "Portfolio looked up", None, false).await?;
    }
    tx.commit().await.map_err(e)?;
    Ok(new)
}

// ── What /mine and btb_rewards show ─────────────────────────────────────────

/// BTB promised but not sent yet (it still sits in the treasury, so it is not part of the next pot).
pub async fn owed_raw() -> u128 {
    let Some(db) = db() else { return 0 };
    let rows: Vec<String> = sqlx::query_scalar("SELECT amount_raw FROM rw_payouts WHERE state IN ('queued', 'sent', 'waiting')").fetch_all(db).await.unwrap_or_default();
    rows.iter().filter_map(|r| r.parse::<u128>().ok()).sum()
}

/// Past weeks, newest first.
pub async fn past_weeks(limit: i64) -> Vec<Value> {
    let Some(db) = db() else { return vec![] };
    let rows: Vec<(i32, String, Option<String>, Option<f64>, Option<i32>)> =
        sqlx::query_as("SELECT epoch, state, pot_raw, total_points, wallets FROM rw_epochs WHERE state <> 'open' ORDER BY epoch DESC LIMIT $1").bind(limit).fetch_all(db).await.unwrap_or_default();
    rows.into_iter()
        .map(|(ep, state, pot, total, wallets)| {
            json!({ "endsAt": epoch_window(ep as i64).1 as f64, "state": state, "btbPotRaw": pot, "totalPoints": total, "requesterCount": wallets })
        })
        .collect()
}

/// The XP for holding inside a check-in's reason: "Daily check-in, day 8 (+50 week streak bonus, +1200 for holding BTB)".
fn hold_xp_in(reason: &str) -> f64 {
    reason.split_once(" for holding BTB").and_then(|(a, _)| a.rsplit_once('+')).and_then(|(_, n)| n.replace(',', "").parse().ok()).unwrap_or(0.0)
}

/// One wallet: this week's XP against everyone's, streak, recent XP, and what was sent to it.
pub async fn wallet_status(wallet: &str) -> Value {
    let Some(db) = db() else { return Value::Null };
    let w = wallet.to_lowercase();
    let now = now_ms();
    let epoch = epoch_at(now) as i32;
    let today = now - now.rem_euclid(DAY_MS);
    let mine: f64 = sqlx::query_scalar("SELECT points FROM rw_points WHERE epoch = $1 AND wallet = $2").bind(epoch).bind(&w).fetch_optional(db).await.ok().flatten().unwrap_or(0.0);
    let (total, earners): (Option<f64>, i64) = sqlx::query_as("SELECT sum(points), count(*) FROM rw_points WHERE epoch = $1 AND points > 0").bind(epoch).fetch_one(db).await.unwrap_or((None, 0));
    let user: Option<(Option<i64>, i32, i32, i32, f64, f64)> = sqlx::query_as("SELECT last_checkin, streak, longest, checkins, points, referral_xp FROM rw_users WHERE wallet = $1").bind(&w).fetch_optional(db).await.ok().flatten();
    let recent: Vec<(i64, f64, String)> = sqlx::query_as("SELECT at, xp, reason FROM rw_log WHERE wallet = $1 ORDER BY at DESC LIMIT 12").bind(&w).fetch_all(db).await.unwrap_or_default();
    let held_log: Vec<String> = sqlx::query_scalar("SELECT reason FROM rw_log WHERE wallet = $1 AND at >= $2 AND reason LIKE '%for holding BTB%'").bind(&w).bind(epoch_window(epoch as i64).0).fetch_all(db).await.unwrap_or_default();
    let paid: Vec<(i32, String, String, Option<String>)> = sqlx::query_as(
        "SELECT p.epoch, p.amount_raw, p.state, b.tx_hash FROM rw_payouts p LEFT JOIN rw_batches b ON b.id = p.batch_id WHERE p.wallet = $1 ORDER BY p.epoch DESC LIMIT 8",
    )
    .bind(&w).fetch_all(db).await.unwrap_or_default();
    let waiting: Vec<String> = sqlx::query_scalar("SELECT amount_raw FROM rw_payouts WHERE wallet = $1 AND state = 'waiting'").bind(&w).fetch_all(db).await.unwrap_or_default();
    let waiting = waiting.iter().filter_map(|r| r.parse::<U256>().ok()).fold(U256::ZERO, |a, b| a + b);
    let kept = active(&mut *match db.acquire().await { Ok(c) => c, Err(_) => return Value::Null }, epoch as i64, Some(&w)).await.is_ok_and(|a| !a.is_empty());
    let (last, streak, longest, checkins, points, ref_xp) = user.unwrap_or((None, 0, 0, 0, 0.0, 0.0));
    let checked_today = last.is_some_and(|l| l >= today);
    // A streak that missed yesterday is already over.
    let streak = if last.is_some_and(|l| l >= today - DAY_MS) { streak } else { 0 };
    let mining = build_mining_json(db, &w, None, None, 0).await;
    json!({
        "myPoints": mine, "requestedPointsTotal": total.unwrap_or(0.0), "requesterCount": earners, "claimable": 0,
        "balance": { "btb": to_f(waiting), "sentAtBtb": MIN_PAYOUT_BTB, "activeThisWeek": kept },
        "holdXpThisWeek": held_log.iter().map(|r| hold_xp_in(r)).sum::<f64>(),
        "checkedInToday": checked_today, "streak": streak, "longestStreak": longest, "checkIns": checkins,
        "lifetimeXp": points, "referralXp": ref_xp, "inviteCode": w.get(2..10),
        "nextCheckInXp": daily_xp(streak as i64 + if checked_today { 0 } else { 1 }),
        "mining": mining,
        "recentXp": recent.iter().map(|(at, xp, why)| json!({ "at": chrono::DateTime::from_timestamp_millis(*at).map(|d| d.to_rfc3339()), "xp": xp, "reason": why })).collect::<Vec<_>>(),
        "payouts": paid.iter().map(|(ep, amt, st, tx)| json!({
            "weekEnded": chrono::DateTime::from_timestamp_millis(epoch_window(*ep as i64).1).map(|d| d.format("%Y-%m-%d").to_string()),
            "btb": crate::lite::format_units(amt, 18), "state": match st.as_str() { "confirmed" => "sent", "rolled" => "too small, rolled into next week", "waiting" => "in your balance, sent from 1,000 BTB", "slashed" => "lost, nothing done the week after", s => if s == "sent" { "sending" } else { "waiting for low gas" } },
            "tx": tx.as_ref().filter(|_| matches!(st.as_str(), "sent" | "confirmed")).map(|h| format!("https://etherscan.io/tx/{h}")),
        })).collect::<Vec<_>>(),
    })
}

// ── One person, one share (convex/sybil.ts) ─────────────────────────────────

pub struct Sig {
    pub wallet: String,
    pub ip_hash: String,
    pub device_id: String,
    pub fp_hash: String,
}

/// Wallets that look like one person: the same browser id, or the same browser traits from the same IP.
pub fn clusters(signals: &[Sig]) -> Vec<(Vec<String>, Vec<String>)> {
    use std::collections::{BTreeMap, BTreeSet, HashMap};
    let mut parent: HashMap<String, String> = HashMap::new();
    fn find(p: &mut HashMap<String, String>, a: &str) -> String {
        let mut r = a.to_string();
        while p.get(&r).is_some_and(|x| *x != r) {
            r = p[&r].clone();
        }
        p.insert(a.to_string(), r.clone());
        r
    }
    let mut links: HashMap<String, BTreeSet<&'static str>> = HashMap::new();
    for s in signals {
        parent.entry(s.wallet.clone()).or_insert_with(|| s.wallet.clone());
    }
    let mut by_key: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for s in signals {
        if !s.device_id.is_empty() {
            by_key.entry(format!("d:{}", s.device_id)).or_default().insert(s.wallet.clone());
        }
        if !s.fp_hash.is_empty() && !s.ip_hash.is_empty() {
            by_key.entry(format!("f:{}:{}", s.fp_hash, s.ip_hash)).or_default().insert(s.wallet.clone());
        }
    }
    for (k, ws) in &by_key {
        let ws: Vec<&String> = ws.iter().collect();
        let why = if k.starts_with("d:") { "same browser" } else { "same browser traits and IP" };
        for w in ws.iter().skip(1) {
            let (ra, rb) = (find(&mut parent, ws[0]), find(&mut parent, w));
            if ra != rb {
                parent.insert(ra, rb);
            }
            for x in [ws[0], *w] {
                links.entry(x.clone()).or_default().insert(why);
            }
        }
    }
    let keys: Vec<String> = parent.keys().cloned().collect();
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for w in keys {
        let r = find(&mut parent, &w);
        groups.entry(r).or_default().push(w);
    }
    groups
        .into_values()
        .filter(|g| g.len() > 1)
        .map(|mut g| {
            g.sort();
            let why: BTreeSet<&str> = g.iter().flat_map(|w| links.get(w).cloned().unwrap_or_default()).collect();
            (g, why.into_iter().map(String::from).collect())
        })
        .collect()
}

/// XP each wallet counts in the split: a cluster counts as one person (its best wallet's XP, shared among its wallets by
/// their own XP); a wallet with a full-share reason keeps all of its XP; a wallet with no on-chain history counts 0.
pub fn counted_points(earners: &[(String, f64, Option<String>)], clusters: &[(Vec<String>, Vec<String>)], eligible: impl Fn(&str) -> bool) -> std::collections::HashMap<String, (f64, Option<String>)> {
    let mut out: std::collections::HashMap<String, (f64, Option<String>)> = earners
        .iter()
        .map(|(w, p, _)| (w.clone(), if eligible(w) { (*p, None) } else { (0.0, Some("no on-chain history yet".to_string())) }))
        .collect();
    let full: std::collections::HashMap<&str, &str> = earners.iter().filter_map(|(w, _, f)| f.as_deref().map(|f| (w.as_str(), f))).collect();
    for (wallets, why) in clusters {
        let members: Vec<&String> = wallets.iter().filter(|w| out.get(*w).is_some_and(|x| x.0 > 0.0)).collect();
        if members.len() < 2 {
            continue;
        }
        let pts: Vec<f64> = members.iter().map(|w| out[*w].0).collect();
        let sum: f64 = pts.iter().sum();
        let best = pts.iter().cloned().fold(0.0, f64::max);
        for w in &members {
            let p = out[*w].0;
            let entry = match full.get(w.as_str()) {
                Some(f) => (p, Some(format!("paid in full ({f}), one of {} wallets that look like one person", members.len()))),
                None => (p / sum * best, Some(format!("one of {} wallets that look like one person ({})", members.len(), why.join(", ")))),
            };
            out.insert((*w).clone(), entry);
        }
    }
    out
}

/// Whether each wallet has sent a transaction or is a contract on any of the main chains; None when nothing could be read.
async fn history(http: &reqwest::Client, wallets: &[String]) -> std::collections::HashMap<String, Option<bool>> {
    use futures::StreamExt;
    futures::stream::iter(wallets.iter().cloned())
        .map(|w| async move {
            let mut read = false;
            for c in HISTORY_CHAINS {
                let (n, code) = futures::join!(rpc(http, c, "eth_getTransactionCount", json!([w, "latest"])), rpc(http, c, "eth_getCode", json!([w, "latest"])));
                if let (Ok(n), Ok(code)) = (n, code) {
                    read = true;
                    if parse_u(&n).is_some_and(|x| x > U256::ZERO) || code.as_str().is_some_and(|c| c.len() > 2) {
                        return (w, Some(true));
                    }
                }
            }
            (w, if read { Some(false) } else { None })
        })
        .buffer_unordered(8)
        .collect()
        .await
}

// ── Signing (the rewards treasury key, REWARDS_PRIVATE_KEY) ─────────────────

pub(crate) struct Signer {
    key: k256::ecdsa::SigningKey,
    pub(crate) address: String,
}

fn signer() -> Option<Signer> {
    signer_from("REWARDS_PRIVATE_KEY")
}

/// The key in that setting, with its address. The value is never logged.
pub(crate) fn signer_from(setting: &str) -> Option<Signer> {
    let raw = crate::keys::get(setting)?;
    let bytes = hex::decode(raw.trim().trim_start_matches("0x")).ok()?;
    let key = k256::ecdsa::SigningKey::from_slice(&bytes).ok()?;
    let address = address_of(&key);
    Some(Signer { key, address })
}

pub fn has_signer() -> bool {
    signer().is_some()
}

fn address_of(key: &k256::ecdsa::SigningKey) -> String {
    let point = key.verifying_key().to_encoded_point(false);
    format!("0x{}", hex::encode(&keccak256(&point.as_bytes()[1..])[12..]))
}

fn rlp_bytes(b: &[u8]) -> Vec<u8> {
    if b.len() == 1 && b[0] < 0x80 {
        return b.to_vec();
    }
    let mut out = rlp_len(b.len(), 0x80);
    out.extend_from_slice(b);
    out
}
fn rlp_len(len: usize, base: u8) -> Vec<u8> {
    if len < 56 {
        return vec![base + len as u8];
    }
    let l = len.to_be_bytes();
    let l: Vec<u8> = l.iter().cloned().skip_while(|x| *x == 0).collect();
    let mut out = vec![base + 55 + l.len() as u8];
    out.extend(l);
    out
}
fn rlp_uint(x: U256) -> Vec<u8> {
    let b = x.to_be_bytes::<32>();
    let trimmed: Vec<u8> = b.iter().cloned().skip_while(|x| *x == 0).collect();
    rlp_bytes(&trimmed)
}
fn rlp_list(items: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = items.concat();
    let mut out = rlp_len(body.len(), 0xc0);
    out.extend(body);
    out
}

/// An EIP-1559 transaction, signed: (raw 0x hex, hash).
#[allow(clippy::too_many_arguments)]
pub(crate) fn sign_1559(chain: u64, s: &Signer, nonce: u64, tip: U256, max_fee: U256, gas: u64, to: &str, data: &[u8]) -> Result<(String, String), String> {
    let to_b = hex::decode(to.trim_start_matches("0x")).map_err(|e| e.to_string())?;
    let mut fields = vec![
        rlp_uint(U256::from(chain)),
        rlp_uint(U256::from(nonce)),
        rlp_uint(tip),
        rlp_uint(max_fee),
        rlp_uint(U256::from(gas)),
        rlp_bytes(&to_b),
        rlp_uint(U256::ZERO),
        rlp_bytes(data),
        rlp_list(&[]),
    ];
    let mut pre = vec![2u8];
    pre.extend(rlp_list(&fields));
    let digest = keccak256(&pre);
    let (mut sig, mut rec) = s.key.sign_prehash_recoverable(digest.as_slice()).map_err(|e| e.to_string())?;
    if let Some(n) = sig.normalize_s() {
        sig = n;
        rec = k256::ecdsa::RecoveryId::new(!rec.is_y_odd(), rec.is_x_reduced());
    }
    let (r, sv) = sig.split_bytes();
    fields.push(rlp_uint(U256::from(rec.is_y_odd() as u8)));
    fields.push(rlp_uint(U256::from_be_slice(&r)));
    fields.push(rlp_uint(U256::from_be_slice(&sv)));
    let mut raw = vec![2u8];
    raw.extend(rlp_list(&fields));
    Ok((format!("0x{}", hex::encode(&raw)), format!("0x{}", hex::encode(keccak256(&raw)))))
}

fn gwei(x: f64) -> U256 {
    U256::from((x * 1e9).round() as u128)
}
fn max_fee() -> U256 {
    gwei(crate::keys::get("REWARDS_MAX_GWEI").and_then(|v| v.parse::<f64>().ok()).filter(|v| *v > 0.0 && *v < 50.0).unwrap_or(0.05))
}
fn tip() -> U256 {
    // A small tip inside the cap: a tenth of it.
    max_fee() / U256::from(10u64)
}

async fn base_fee(http: &reqwest::Client) -> Option<U256> {
    let b = rpc(http, 1, "eth_getBlockByNumber", json!(["latest", false])).await.ok()?;
    parse_u(&b["baseFeePerGas"])
}

/// What a treasury transaction covers, stored together with it.
#[derive(Clone, Copy)]
enum Covers<'a> {
    Nothing,
    /// The week whose tax is burned, and how much of it.
    Burn(i64, u128),
    /// The queued shares it pays.
    Payouts(&'a [i64]),
}

/// A signed transaction, ready to be stored and sent.
struct Signed {
    nonce: i64,
    hash: String,
    raw: String,
    recipients: i32,
    total: U256,
}

/// Stores a transaction and marks what it covers, all or nothing: a share is never on its way without being marked as
/// sent (it would be paid twice), and a week is never `burning` without a transaction to follow.
async fn record_batch(db: &PgPool, kind: &str, t: &Signed, covers: Covers<'_>) -> Result<i64, String> {
    let e = |e: sqlx::Error| e.to_string();
    let epoch = match covers { Covers::Burn(ep, _) => Some(ep as i32), _ => None };
    let mut tx = db.begin().await.map_err(e)?;
    let id: i64 = sqlx::query_scalar("INSERT INTO rw_batches (kind, epoch, nonce, tx_hash, raw_tx, recipients, total_raw, state, created_at, last_sent_at) VALUES ($1,$2,$3,$4,$5,$6,$7,'sent',$8,$8) RETURNING id")
        .bind(kind).bind(epoch).bind(t.nonce).bind(&t.hash).bind(&t.raw).bind(t.recipients).bind(t.total.to_string()).bind(now_ms())
        .fetch_one(&mut *tx).await.map_err(e)?;
    match covers {
        Covers::Nothing => {}
        Covers::Burn(ep, amount) => {
            sqlx::query("UPDATE rw_epochs SET state = 'burning', opos_burned = $2 WHERE epoch = $1").bind(ep as i32).bind(amount.to_string()).execute(&mut *tx).await.map_err(e)?;
        }
        Covers::Payouts(ids) => {
            let n = sqlx::query("UPDATE rw_payouts SET state = 'sent', batch_id = $1 WHERE id = ANY($2) AND state = 'queued'").bind(id).bind(ids).execute(&mut *tx).await.map_err(e)?.rows_affected();
            if n != ids.len() as u64 {
                return Err("Some of these shares are already on their way; nothing was sent".into());
            }
        }
    }
    tx.commit().await.map_err(e)?;
    Ok(id)
}

#[derive(Clone, Copy, PartialEq)]
enum Outcome {
    Confirmed,
    Reverted,
    /// Its nonce went to another transaction, so it can never be mined.
    Replaced,
}

/// Closes a transaction and moves what it covered along, all or nothing.
async fn settle_batch(db: &PgPool, id: i64, outcome: Outcome) -> Result<(), String> {
    let e = |e: sqlx::Error| e.to_string();
    let ok = outcome == Outcome::Confirmed;
    let state = match outcome { Outcome::Confirmed => "confirmed", Outcome::Reverted => "reverted", Outcome::Replaced => "replaced" };
    let mut tx = db.begin().await.map_err(e)?;
    let (kind, epoch, hash): (String, Option<i32>, String) = sqlx::query_as("UPDATE rw_batches SET state = $2 WHERE id = $1 RETURNING kind, epoch, tx_hash").bind(id).bind(state).fetch_one(&mut *tx).await.map_err(e)?;
    if kind == "payout" {
        sqlx::query("UPDATE rw_payouts SET state = CASE WHEN $2 THEN 'confirmed' ELSE 'queued' END, batch_id = CASE WHEN $2 THEN batch_id END WHERE batch_id = $1").bind(id).bind(ok).execute(&mut *tx).await.map_err(e)?;
    }
    if kind == "burn" && let Some(ep) = epoch {
        sqlx::query("UPDATE rw_epochs SET burn_tx = CASE WHEN $3 THEN $2 ELSE burn_tx END, state = CASE WHEN $3 THEN 'burned' ELSE 'open' END WHERE epoch = $1").bind(ep).bind(&hash).bind(ok).execute(&mut *tx).await.map_err(e)?;
    }
    tx.commit().await.map_err(e)
}

/// Signs one transaction from the treasury, stores it with what it covers, then sends it. A crash or a failed send after
/// that sends the same transaction again, never a new one.
#[allow(clippy::too_many_arguments)]
async fn send(http: &reqwest::Client, db: &PgPool, s: &Signer, kind: &str, to: &str, data: Vec<u8>, recipients: i32, total: U256, covers: Covers<'_>) -> Result<(), String> {
    let data_hex = format!("0x{}", hex::encode(&data));
    let est = rpc(http, 1, "eth_estimateGas", json!([{ "from": s.address, "to": to, "data": data_hex }])).await?;
    let gas = parse_u(&est).ok_or("no gas estimate")?.to::<u64>();
    let gas = gas + gas / 5;
    let fee = max_fee();
    let eth = rpc(http, 1, "eth_getBalance", json!([s.address, "latest"])).await.ok().and_then(|v| parse_u(&v)).unwrap_or_default();
    if eth < U256::from(gas) * fee {
        return Err("The rewards wallet needs more ETH for gas".into());
    }
    let nonce = parse_u(&rpc(http, 1, "eth_getTransactionCount", json!([s.address, "pending"])).await?).ok_or("no nonce")?.to::<u64>();
    // A node that is behind still answers the last nonce, which is already used.
    let used: Option<i64> = sqlx::query_scalar("SELECT max(nonce) FROM rw_batches").fetch_one(db).await.map_err(|e| e.to_string())?;
    let nonce = nonce.max(used.map_or(0, |n| n as u64 + 1));
    let (raw, hash) = sign_1559(1, s, nonce, tip(), fee, gas, to, &data)?;
    let signed = Signed { nonce: nonce as i64, hash, raw, recipients, total };
    record_batch(db, kind, &signed, covers).await?;
    if let Err(e) = rpc(http, 1, "eth_sendRawTransaction", json!([signed.raw])).await {
        tracing::warn!(error = %e, kind, "rewards send (kept, sent again later)");
    }
    Ok(())
}

fn disperse_data(recipients: &[(String, U256)]) -> Vec<u8> {
    let n = recipients.len();
    let mut s = sel("disperseTokenSimple(address,address[],uint256[])");
    s.push_str(&word_addr(BTB));
    s.push_str(&word_u(U256::from(0x60u64)));
    s.push_str(&word_u(U256::from(0x60u64 + 32 + 32 * n as u64)));
    s.push_str(&word_u(U256::from(n as u64)));
    for (w, _) in recipients {
        s.push_str(&word_addr(w));
    }
    s.push_str(&word_u(U256::from(n as u64)));
    for (_, a) in recipients {
        s.push_str(&word_u(*a));
    }
    hex::decode(s).unwrap_or_default()
}

// ── The weekly worker ───────────────────────────────────────────────────────

/// Every minute once live: follows a sent transaction, closes the week on Friday, and sends shares in batches.
pub fn start(http: reqwest::Client) {
    let h = http.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_mins(5)).await;
            if live() && let Some(db) = db() && let Err(e) = settle_due_calls(&h, db).await {
                tracing::warn!(error = %e, "market calls");
            }
        }
    });
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(90)).await;
        loop {
            if live() && let (Some(db), Some(s)) = (db(), signer()) {
                match tick(&http, db, &s).await {
                    Ok(()) => meta_set(db, "error", Value::Null).await,
                    Err(e) => {
                        tracing::warn!(error = %e, "rewards");
                        meta_set(db, "error", json!({ "at": now_ms(), "message": e })).await;
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    });
}

async fn tick(http: &reqwest::Client, db: &PgPool, s: &Signer) -> Result<(), String> {
    let e = |e: sqlx::Error| e.to_string();
    if meta_get(db, "hold").await.is_some_and(|v| !v.is_null()) {
        return Ok(());
    }
    // 1. A transaction on its way: wait for it, send it again if nodes dropped it. Nothing else goes out meanwhile.
    let pending: Option<(i64, String, i64, String, String, i64, i64)> =
        sqlx::query_as("SELECT id, kind, nonce, tx_hash, raw_tx, created_at, last_sent_at FROM rw_batches WHERE state = 'sent' ORDER BY id LIMIT 1").fetch_optional(db).await.map_err(e)?;
    if let Some((id, kind, nonce, hash, raw, created, last_sent)) = pending {
        let receipt = rpc(http, 1, "eth_getTransactionReceipt", json!([hash])).await?;
        if !receipt.is_null() {
            let ok = receipt["status"].as_str() == Some("0x1");
            settle_batch(db, id, if ok { Outcome::Confirmed } else { Outcome::Reverted }).await?;
            return if ok { Ok(()) } else { Err(format!("Rewards transaction {hash} reverted")) };
        }
        // Its nonce went to something else. Only a final block counts, and the receipt is asked for once more: this
        // transaction may have been mined since the first look, and paying its shares again would pay them twice.
        let final_count = parse_u(&rpc(http, 1, "eth_getTransactionCount", json!([s.address, "finalized"])).await?).unwrap_or_default().to::<u64>() as i64;
        if final_count > nonce {
            if !rpc(http, 1, "eth_getTransactionReceipt", json!([hash])).await?.is_null() {
                return Ok(());
            }
            // Only the treasury wallet can do that, so a person has to look before anything is paid again.
            if kind == "payout" {
                hold(db, &format!("Payout {hash} was replaced by another transaction of the rewards wallet. Check on chain that its shares were not paid before letting it go on.")).await?;
            }
            settle_batch(db, id, Outcome::Replaced).await?;
            return Ok(());
        }
        // Same signed transaction again every 30 minutes: never a new nonce, so it can never pay twice.
        if now_ms() - last_sent > 30 * 60_000 {
            let _ = rpc(http, 1, "eth_sendRawTransaction", json!([raw])).await;
            sqlx::query("UPDATE rw_batches SET last_sent_at = $2 WHERE id = $1").bind(id).bind(now_ms()).execute(db).await.map_err(e)?;
        }
        if now_ms() - created > 3 * DAY_MS {
            meta_set(db, "stuck", json!({ "since": created, "tx": hash })).await;
        }
        return Ok(());
    }
    meta_set(db, "stuck", Value::Null).await;
    // Nothing is on its way here, so a week still marked `burning` lost its transaction: close it from the start.
    sqlx::query("UPDATE rw_epochs SET state = 'open' WHERE state = 'burning'").execute(db).await.map_err(e)?;

    let gas_ok = base_fee(http).await.is_some_and(|b| b + tip() <= max_fee());

    // 2. The week that just ended: burn the tax into BTB, then split.
    let due = epoch_at(now_ms()) - 1;
    sqlx::query("INSERT INTO rw_epochs (epoch, state) VALUES ($1, 'open') ON CONFLICT DO NOTHING").bind(due as i32).execute(db).await.map_err(e)?;
    let state: String = sqlx::query_scalar("SELECT state FROM rw_epochs WHERE epoch = $1").bind(due as i32).fetch_one(db).await.map_err(e)?;
    // Shares still waiting (for low gas, or for BTB) do not hold the week back: the split leaves them their BTB, and all
    // of them go out together.
    if state == "open" {
        let treasury = rpc(http, 1, "eth_call", json!([{ "to": OPOS, "data": format!("0x{}", sel("treasury()")) }, "latest"])).await?;
        let t = treasury.as_str().map(|x| format!("0x{}", &x[x.len().saturating_sub(40)..])).unwrap_or_default();
        if t.to_lowercase() != s.address {
            return Err("The OPOS treasury is not the rewards wallet".into());
        }
        let bal: u128 = balance_of(http, OPOS, &s.address, "latest").await?.to::<u128>();
        let burnable = bal / MINT_RATIO * MINT_RATIO;
        if burnable >= MIN_OPOS_BURN {
            if !gas_ok {
                return Ok(());
            }
            let data = hex::decode(format!("{}{}", sel("burn(uint256)"), word_u(U256::from(burnable)))).unwrap_or_default();
            send(http, db, s, "burn", OPOS, data, 0, U256::from(burnable), Covers::Burn(due, burnable)).await?;
            return Ok(());
        }
        sqlx::query("UPDATE rw_epochs SET state = 'burned', opos_burned = '0' WHERE epoch = $1").bind(due as i32).execute(db).await.map_err(e)?;
    }
    let state: String = sqlx::query_scalar("SELECT state FROM rw_epochs WHERE epoch = $1").bind(due as i32).fetch_one(db).await.map_err(e)?;
    if state == "burned" {
        split(http, db, s, due).await?;
    }

    // 3. Shares waiting: one Disperse transaction for everyone (up to BATCH wallets), when gas is low.
    let queued: Vec<(i64, String, String)> = sqlx::query_as("SELECT id, wallet, amount_raw FROM rw_payouts WHERE state = 'queued' ORDER BY epoch DESC, id LIMIT $1").bind(BATCH as i64).fetch_all(db).await.map_err(e)?;
    if queued.is_empty() || !gas_ok {
        return Ok(());
    }
    let queued = affordable(queued, balance_of(http, BTB, &s.address, "latest").await?);
    if queued.is_empty() {
        return Ok(());
    }
    let list: Vec<(String, U256)> = queued.iter().map(|(_, w, a)| (w.clone(), a.parse::<U256>().unwrap_or_default())).collect();
    let total: U256 = list.iter().map(|x| x.1).fold(U256::ZERO, |a, b| a + b);
    let allowance = call(http, BTB, format!("{}{}{}", sel("allowance(address,address)"), word_addr(&s.address), word_addr(DISPERSE)), "latest").await?;
    if allowance < total {
        let data = hex::decode(format!("{}{}{}", sel("approve(address,uint256)"), word_addr(DISPERSE), word_u(U256::MAX))).unwrap_or_default();
        send(http, db, s, "approve", BTB, data, 0, U256::ZERO, Covers::Nothing).await?;
        return Ok(());
    }
    let ids: Vec<i64> = queued.iter().map(|q| q.0).collect();
    send(http, db, s, "payout", DISPERSE, disperse_data(&list), list.len() as i32, total, Covers::Payouts(&ids)).await
}

/// The shares the wallet's BTB covers, newest week first: that BTB was split for them. One transaction that asks for more
/// than there is would fail for everyone, so an older share waits for the next week's BTB instead.
fn affordable(queued: Vec<(i64, String, String)>, balance: U256) -> Vec<(i64, String, String)> {
    let mut left = balance;
    queued.into_iter().filter(|(_, _, raw)| match raw.parse::<U256>() {
        Ok(a) if !a.is_zero() && a <= left => { left -= a; true }
        _ => false,
    }).collect()
}

/// Stops the weekly worker until a person has looked; the reason shows on /health. To go on:
/// `DELETE FROM rw_meta WHERE key = 'hold'`.
async fn hold(db: &PgPool, why: &str) -> Result<(), String> {
    tracing::error!(why, "rewards on hold");
    sqlx::query("INSERT INTO rw_meta (key, value) VALUES ('hold', $1) ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value")
        .bind(json!({ "since": now_ms(), "why": why })).execute(db).await.map(|_| ()).map_err(|e| e.to_string())
}

/// After a restore from a backup (backup.rs): shares sent since that backup was made still look unpaid in it, so nothing
/// is paid until a person has compared them with the chain.
pub async fn restored(db: &PgPool) -> Result<(), String> {
    hold(db, "Restored from a backup. Compare the queued shares with the rewards wallet's transactions before letting it go on.").await?;
    LIVE.store(meta_get(db, "live").await.and_then(|v| v.as_bool()).unwrap_or(false), std::sync::atomic::Ordering::Relaxed);
    Ok(())
}

/// Wallets that did something themselves in a week: a check-in, or anything that earned XP except a friend's work.
async fn active(c: &mut sqlx::PgConnection, epoch: i64, only: Option<&str>) -> Result<std::collections::HashSet<String>, String> {
    let (from, to) = epoch_window(epoch);
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT wallet FROM rw_log WHERE at >= $1 AND at < $2 AND reason <> $3 AND reason <> $6 AND ($5::text IS NULL OR wallet = $5)
         UNION SELECT wallet FROM rw_signals WHERE epoch = $4 AND ($5::text IS NULL OR wallet = $5)",
    )
    .bind(from).bind(to).bind(REFERRAL_REASON).bind(epoch as i32).bind(only).bind(CALL_WON_REASON).fetch_all(c).await.map_err(|e| e.to_string())?;
    Ok(rows.into_iter().collect())
}

/// The split of the treasury's BTB: reads the chain, then `settle` writes the shares.
async fn split(http: &reqwest::Client, db: &PgPool, s: &Signer, epoch: i64) -> Result<(), String> {
    let wallets: Vec<String> = sqlx::query_scalar("SELECT wallet FROM rw_points WHERE epoch = $1 AND points > 0").bind(epoch as i32).fetch_all(db).await.map_err(|e| e.to_string())?;
    let hist = history(http, &wallets).await;
    let balance = balance_of(http, BTB, &s.address, "latest").await?;
    settle(db, epoch, balance, &hist).await?;
    check_holdings(http, db).await;
    Ok(())
}

/// The pot is the balance less what is promised already, shared pro rata to the XP each wallet counts. Integer math, so
/// the shares never add up to more than the pot; dust stays for next week. From `GROW_FROM` on, small shares wait until
/// the wallet has `MIN_PAYOUT_RAW`, and what waits for a wallet that did nothing this week joins the pot first.
async fn settle(db: &PgPool, epoch: i64, balance: U256, hist: &std::collections::HashMap<String, Option<bool>>) -> Result<(), String> {
    let e = |e: sqlx::Error| e.to_string();
    let grow = epoch >= GROW_FROM;
    let mut tx = db.begin().await.map_err(e)?;
    let acted = if grow { active(&mut tx, epoch, None).await? } else { Default::default() };
    // A week in which nobody could do anything (the server was down) costs nobody their balance.
    if !acted.is_empty() {
        let here: Vec<&String> = acted.iter().collect();
        sqlx::query("UPDATE rw_payouts SET state = 'slashed' WHERE state = 'waiting' AND epoch < $1 AND NOT (wallet = ANY($2))").bind(epoch as i32).bind(&here).execute(&mut *tx).await.map_err(e)?;
    }
    let promised: Vec<(String, String, String)> = sqlx::query_as("SELECT wallet, amount_raw, state FROM rw_payouts WHERE state IN ('queued', 'sent', 'waiting')").fetch_all(&mut *tx).await.map_err(e)?;
    let mut owed = U256::ZERO;
    let mut saved: std::collections::HashMap<String, U256> = Default::default();
    for (w, raw, state) in promised {
        let a = raw.parse::<U256>().unwrap_or_default();
        owed += a;
        if state == "waiting" {
            *saved.entry(w).or_default() += a;
        }
    }
    let pot = balance.saturating_sub(owed);
    let earners: Vec<(String, f64, Option<String>)> = sqlx::query_as("SELECT wallet, points, full_share FROM rw_points WHERE epoch = $1 AND points > 0").bind(epoch as i32).fetch_all(&mut *tx).await.map_err(e)?;
    let sigs: Vec<(String, String, String, String)> = sqlx::query_as("SELECT wallet, ip_hash, device_id, fp_hash FROM rw_signals WHERE epoch = $1").bind(epoch as i32).fetch_all(&mut *tx).await.map_err(e)?;
    let sigs: Vec<Sig> = sigs.into_iter().map(|(wallet, ip_hash, device_id, fp_hash)| Sig { wallet, ip_hash, device_id, fp_hash }).collect();
    let counted = counted_points(&earners, &clusters(&sigs), |w| hist.get(w).cloned().flatten() != Some(false));
    let total: u128 = counted.values().map(|c| c.0.round().max(0.0) as u128).sum();
    let now = now_ms();
    let mut shared = U256::ZERO;
    let mut sending = false;
    let mut n = 0i32;
    for (w, raw, _) in &earners {
        let (pts, note) = counted.get(w).cloned().unwrap_or((0.0, None));
        let pts = pts.round().max(0.0) as u128;
        let amount = if total > 0 { pot * U256::from(pts) / U256::from(total) } else { U256::ZERO };
        sqlx::query("INSERT INTO rw_results (epoch, wallet, points, counted, awarded_raw, note) VALUES ($1,$2,$3,$4,$5,$6) ON CONFLICT (epoch, wallet) DO UPDATE SET counted = EXCLUDED.counted, awarded_raw = EXCLUDED.awarded_raw, note = EXCLUDED.note")
            .bind(epoch as i32).bind(w).bind(raw).bind(pts as f64).bind(amount.to_string()).bind(&note).execute(&mut *tx).await.map_err(e)?;
        if pts > 0 {
            n += 1;
        }
        let has = saved.get(w).copied().unwrap_or_default() + amount;
        let send = if grow { has >= U256::from(MIN_PAYOUT_RAW) } else { amount >= U256::from(MIN_SEND_RAW) };
        if amount.is_zero() || !(send || grow) {
            continue;
        }
        sqlx::query("INSERT INTO rw_payouts (epoch, wallet, amount_raw, state, created_at) VALUES ($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING")
            .bind(epoch as i32).bind(w).bind(amount.to_string()).bind(if send { "queued" } else { "waiting" }).bind(now).execute(&mut *tx).await.map_err(e)?;
        if send {
            sqlx::query("UPDATE rw_payouts SET state = 'queued' WHERE wallet = $1 AND state = 'waiting'").bind(w).execute(&mut *tx).await.map_err(e)?;
            sending = true;
        }
        shared += amount;
    }
    sqlx::query("UPDATE rw_epochs SET state = $2, pot_raw = $3, carry_raw = $4, total_points = $5, wallets = $6, settled_at = $7, error = NULL WHERE epoch = $1")
        .bind(epoch as i32).bind(if sending { "paying" } else { "paid" }).bind(pot.to_string()).bind((pot - shared).to_string())
        .bind(total as f64).bind(n).bind(now).execute(&mut *tx).await.map_err(e)?;
    tx.commit().await.map_err(e)?;
    apply_weekly_decay(db, epoch).await;
    Ok(())
}

/// Whether a wallet may read the admin view: ADMIN_WALLETS, comma separated.
pub fn is_admin(wallet: &str) -> bool {
    crate::keys::get("ADMIN_WALLETS").unwrap_or_default().to_lowercase().split([',', '|']).map(str::trim).any(|w| !w.is_empty() && w == wallet.to_lowercase())
}

/// The admin view: check-ins per day for two weeks, and this week's multi-wallet clusters and shared IPs with XP.
pub async fn admin_stats() -> Value {
    let Some(db) = db() else { return json!({ "error": "no database" }) };
    let today = now_ms().div_euclid(DAY_MS) as i32;
    let days: Vec<(i32, i64, i64, i64)> = sqlx::query_as(
        "SELECT day, count(DISTINCT wallet), count(DISTINCT nullif(device_id, '')), count(DISTINCT nullif(ip_hash, '')) FROM rw_signals WHERE day > $1 GROUP BY day ORDER BY day DESC",
    )
    .bind(today - 14).fetch_all(db).await.unwrap_or_default();
    let fresh: Vec<(i64, i64)> = sqlx::query_as("SELECT (joined_at / 86400000) AS d, count(*) FROM rw_users WHERE joined_at >= $1 GROUP BY d").bind((today as i64 - 14) * DAY_MS).fetch_all(db).await.unwrap_or_default();
    let epoch = epoch_at(now_ms()) as i32;
    let sigs: Vec<(String, String, String, String)> = sqlx::query_as("SELECT wallet, ip_hash, device_id, fp_hash FROM rw_signals WHERE epoch = $1").bind(epoch).fetch_all(db).await.unwrap_or_default();
    let pts: std::collections::HashMap<String, f64> = sqlx::query_as::<_, (String, f64)>("SELECT wallet, points FROM rw_points WHERE epoch = $1").bind(epoch).fetch_all(db).await.unwrap_or_default().into_iter().collect();
    let sigs: Vec<Sig> = sigs.into_iter().map(|(wallet, ip_hash, device_id, fp_hash)| Sig { wallet, ip_hash, device_id, fp_hash }).collect();
    let cl = clusters(&sigs);
    let clustered: std::collections::HashSet<&String> = cl.iter().flat_map(|c| c.0.iter()).collect();
    let mut by_ip: std::collections::BTreeMap<&str, std::collections::BTreeSet<&String>> = Default::default();
    for s in &sigs {
        if !s.ip_hash.is_empty() {
            by_ip.entry(&s.ip_hash).or_default().insert(&s.wallet);
        }
    }
    let shared: Vec<Value> = by_ip.iter().filter(|(_, ws)| ws.len() > 1 && ws.iter().any(|w| !clustered.contains(w)))
        .map(|(ip, ws)| json!({ "ip": &ip[..8.min(ip.len())], "wallets": ws.iter().map(|w| json!({ "wallet": w, "xp": pts.get(*w).copied().unwrap_or(0.0) })).collect::<Vec<_>>() })).collect();
    json!({
        "days": days.iter().map(|(d, w, dev, ip)| json!({
            "day": chrono::DateTime::from_timestamp_millis(*d as i64 * DAY_MS).map(|x| x.format("%Y-%m-%d").to_string()),
            "wallets": w, "browsers": dev, "ips": ip, "newWallets": fresh.iter().find(|f| f.0 == *d as i64).map(|f| f.1).unwrap_or(0),
        })).collect::<Vec<_>>(),
        "clusters": cl.iter().map(|(ws, why)| json!({ "why": why, "wallets": ws.iter().map(|w| json!({ "wallet": w, "xp": pts.get(w).copied().unwrap_or(0.0) })).collect::<Vec<_>>() })).collect::<Vec<_>>(),
        "sharedIpOnly": shared,
    })
}

/// For /health: whether it runs, and anything waiting or stuck.
pub async fn health() -> Value {
    let Some(db) = db() else { return json!({ "database": false }) };
    let queued: i64 = sqlx::query_scalar("SELECT count(*) FROM rw_payouts WHERE state = 'queued'").fetch_one(db).await.unwrap_or(0);
    let sent: Option<(String, String, i64)> = sqlx::query_as("SELECT kind, tx_hash, created_at FROM rw_batches WHERE state = 'sent' ORDER BY id LIMIT 1").fetch_optional(db).await.ok().flatten();
    let waiting: i64 = sqlx::query_scalar("SELECT count(DISTINCT wallet) FROM rw_payouts WHERE state = 'waiting'").fetch_one(db).await.unwrap_or(0);
    json!({
        "live": live(), "signer": has_signer(), "maxGwei": to_f(max_fee() * U256::from(1_000_000_000u64)),
        "queuedShares": queued, "walletsWithBalance": waiting,
        "inFlight": sent.map(|(k, h, at)| json!({ "kind": k, "tx": h, "minutes": (now_ms() - at) / 60_000 })),
        "stuck": meta_get(db, "stuck").await, "hold": meta_get(db, "hold").await, "error": meta_get(db, "error").await,
    })
}

// ── Moving the data from Convex ─────────────────────────────────────────────

/// The shared secret Convex and this server both hold (CONVEX_EXPORT_SECRET), compared in constant time.
pub fn secret_ok(given: Option<&str>) -> bool {
    match (given, crate::keys::get("CONVEX_EXPORT_SECRET")) {
        (Some(a), Some(b)) if b.len() >= 16 => a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0,
        _ => false,
    }
}

/// XP Convex still awards after the move (the auto-rebalance agent, quests approved there) arrives here.
pub async fn forwarded_award(v: &Value) -> Result<Value, String> {
    if !live() {
        return Err("not live yet".into());
    }
    let w = v["walletAddress"].as_str().unwrap_or("").to_lowercase();
    let xp = v["xp"].as_f64().unwrap_or(0.0);
    if !(w.len() == 42 && w.starts_with("0x")) || !(xp > 0.0 && xp <= 100_000.0) {
        return Err("bad award".into());
    }
    let (reason, full) = (v["reason"].as_str().unwrap_or("XP"), v["fullShare"].as_str());
    let Some(key) = v["key"].as_str() else {
        award(&w, xp, reason, full).await?;
        return Ok(json!({ "ok": true }));
    };
    let mut tx = db().ok_or("no database")?.begin().await.map_err(|e| e.to_string())?;
    let new = award_once(&mut tx, &w, key, xp, reason, full).await?;
    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(if new { json!({ "ok": true }) } else { json!({ "ok": true, "duplicate": true }) })
}

/// An award that counts once per `key`, inside the caller's step: a repeated one adds nothing (false), and one that
/// failed half way leaves nothing behind.
pub(crate) async fn award_once(c: &mut sqlx::PgConnection, wallet: &str, key: &str, xp: f64, reason: &str, full_share: Option<&str>) -> Result<bool, String> {
    let w = wallet.to_lowercase();
    let new = sqlx::query("INSERT INTO rw_awards (wallet, day, key, xp, created_at) VALUES ($1, 0, $2, $3, $4) ON CONFLICT DO NOTHING")
        .bind(&w).bind(format!("fwd:{key}")).bind(xp).bind(now_ms()).execute(&mut *c).await.map_err(|e| e.to_string())?.rows_affected() == 1;
    if new {
        award_on(c, &w, xp, reason, full_share, false).await?;
    }
    Ok(new)
}

async fn convex_page(http: &reqwest::Client, convex: &str, secret: &str, table: &str, cursor: Option<String>) -> Result<(Vec<Value>, Option<String>), String> {
    let body = json!({ "path": "rewardsExport:page", "args": { "secret": secret, "table": table, "cursor": cursor }, "format": "json" });
    let v: Value = http.post(format!("{}/api/query", convex.trim_end_matches('/'))).json(&body).timeout(Duration::from_secs(60)).send().await.map_err(|e| e.without_url().to_string())?.json().await.map_err(|e| e.without_url().to_string())?;
    if v["status"] != "success" {
        return Err(v["errorMessage"].as_str().unwrap_or("Convex export failed").to_string());
    }
    let page = v["value"]["page"].as_array().cloned().unwrap_or_default();
    let done = v["value"]["isDone"].as_bool().unwrap_or(true);
    Ok((page, if done { None } else { v["value"]["continueCursor"].as_str().map(String::from) }))
}

pub(crate) async fn convex_all(http: &reqwest::Client, convex: &str, secret: &str, table: &str) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    let mut cursor = None;
    loop {
        let (rows, next) = convex_page(http, convex, secret, table, cursor).await?;
        out.extend(rows);
        match next {
            Some(c) => cursor = Some(c),
            None => return Ok(out),
        }
    }
}

/// Copies users, this and last week's XP and signals, past weeks, and every unpaid share from Convex, then turns this
/// module on. Refuses while Convex still has a payout on its way, so nothing is paid twice.
pub async fn import(http: &reqwest::Client, convex: &str, secret: &str) -> Result<Value, String> {
    let db = db().ok_or("no database")?;
    let e = |e: sqlx::Error| e.to_string();
    // A second import would bring shares back that were paid since the first. The lock stops two at the same time.
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = ONE.lock().await;
    if live() || meta_get(db, "imported").await.is_some() {
        return Err("The weekly rewards already live here.".into());
    }
    if crate::autolp::convex(http, convex, "query", "autoMove:state", json!({})).await?["rewardsMoved"] != true {
        return Err("Set REWARDS_MOVED=1 in Convex first, so it stops paying these shares.".into());
    }
    let payouts = convex_all(http, convex, secret, "rewardPayouts").await?;
    if payouts.iter().any(|p| matches!(p["state"].as_str(), Some("sending" | "submitted"))) {
        return Err("Convex is sending a payout right now. Set REWARDS_MOVED in Convex, wait a few minutes, and import again.".into());
    }
    let users = convex_all(http, convex, secret, "users").await?;
    let points = convex_all(http, convex, secret, "epochPoints").await?;
    let signals = convex_all(http, convex, secret, "checkInSignals").await?;
    let epochs = convex_all(http, convex, secret, "rewardEpochs").await?;
    let results = convex_all(http, convex, secret, "rewardRequests").await?;
    let awards = convex_all(http, convex, secret, "dailyAwards").await?;
    let current = epoch_at(now_ms());
    let f = |v: &Value| v.as_f64();
    let st = |v: &Value| v.as_str().map(str::to_lowercase);
    let mut tx = db.begin().await.map_err(e)?;
    sqlx::query("TRUNCATE rw_users, rw_points, rw_signals, rw_epochs, rw_results, rw_payouts, rw_awards, rw_log").execute(&mut *tx).await.map_err(e)?;
    for u in &users {
        let Some(w) = st(&u["walletAddress"]) else { continue };
        sqlx::query("INSERT INTO rw_users (wallet, joined_at, last_checkin, streak, longest, checkins, points, btb_at_checkin, referred_by, referral_xp) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) ON CONFLICT DO NOTHING")
            .bind(&w).bind(f(&u["joinedAt"]).unwrap_or(0.0) as i64).bind(f(&u["lastCheckIn"]).map(|x| x as i64))
            .bind(f(&u["currentStreak"]).unwrap_or(0.0) as i32).bind(f(&u["longestStreak"]).unwrap_or(0.0) as i32).bind(f(&u["totalCheckIns"]).unwrap_or(0.0) as i32)
            .bind(f(&u["points"]).unwrap_or(0.0)).bind(f(&u["btbAtCheckIn"])).bind(st(&u["referredBy"])).bind(f(&u["referralXp"]).unwrap_or(0.0))
            .execute(&mut *tx).await.map_err(e)?;
    }
    for p in points.iter().filter(|p| f(&p["epochId"]).is_some_and(|x| x as i64 >= current - 1)) {
        sqlx::query("INSERT INTO rw_points (epoch, wallet, points, full_share, updated_at) VALUES ($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING")
            .bind(f(&p["epochId"]).unwrap_or(0.0) as i32).bind(st(&p["walletAddress"])).bind(f(&p["points"]).unwrap_or(0.0)).bind(p["fullShare"].as_str()).bind(f(&p["updatedAt"]).unwrap_or(0.0) as i64)
            .execute(&mut *tx).await.map_err(e)?;
    }
    for s in signals.iter().filter(|s| f(&s["epochId"]).is_some_and(|x| x as i64 >= current - 1)) {
        sqlx::query("INSERT INTO rw_signals (wallet, epoch, day, at, ip_hash, net_hash, device_id, fp_hash) VALUES ($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT DO NOTHING")
            .bind(st(&s["walletAddress"])).bind(f(&s["epochId"]).unwrap_or(0.0) as i32).bind(f(&s["day"]).unwrap_or(0.0) as i32).bind(f(&s["at"]).unwrap_or(0.0) as i64)
            .bind(s["ipHash"].as_str().unwrap_or("")).bind(s["netHash"].as_str().unwrap_or("")).bind(s["deviceId"].as_str().unwrap_or("")).bind(s["fpHash"].as_str().unwrap_or(""))
            .execute(&mut *tx).await.map_err(e)?;
    }
    for ep in &epochs {
        let id = f(&ep["epochId"]).unwrap_or(0.0) as i64;
        // A week Convex closed is done here; a week it has not closed yet is closed here on Friday.
        // A week Convex did not finish closing (open, burning, failed) is closed here: whatever tax is still unburned
        // gets burned, and the treasury's BTB is split, so nothing is lost either way.
        let state = match ep["state"].as_str() {
            Some("paid") | Some("paying") => "paid",
            _ if id >= current - 1 => continue,
            _ => "paid",
        };
        sqlx::query("INSERT INTO rw_epochs (epoch, state, opos_burned, pot_raw, carry_raw, total_points, wallets, burn_tx, settled_at) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9) ON CONFLICT DO NOTHING")
            .bind(id as i32).bind(state).bind(ep["oposBurnedRaw"].as_str()).bind(ep["btbPotRaw"].as_str()).bind(ep["carryOutRaw"].as_str())
            .bind(f(&ep["totalPoints"])).bind(f(&ep["requesterCount"]).map(|x| x as i32)).bind(ep["burnTxHash"].as_str()).bind(f(&ep["settledAt"]).map(|x| x as i64))
            .execute(&mut *tx).await.map_err(e)?;
    }
    for r in &results {
        sqlx::query("INSERT INTO rw_results (epoch, wallet, points, counted, awarded_raw, note) VALUES ($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING")
            .bind(f(&r["epochId"]).unwrap_or(0.0) as i32).bind(st(&r["walletAddress"])).bind(f(&r["pointsAtSettle"]).or(f(&r["pointsAtRequest"])).unwrap_or(0.0))
            .bind(f(&r["pointsCounted"]).unwrap_or(0.0)).bind(r["awardedRaw"].as_str().unwrap_or("0")).bind(r["note"].as_str())
            .execute(&mut *tx).await.map_err(e)?;
    }
    // Shares nobody claimed are now simply sent: claimable and queued ones join the queue. A failed one stays out: its BTB
    // went into the pot of a later week long ago.
    let mut owed = 0;
    for p in &payouts {
        let state = match p["state"].as_str() { Some("claimable" | "queued") => "queued", Some("confirmed") => "confirmed", _ => continue };
        if state == "queued" {
            owed += 1;
        }
        sqlx::query("INSERT INTO rw_payouts (epoch, wallet, amount_raw, state, created_at) VALUES ($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING")
            .bind(f(&p["epochId"]).unwrap_or(0.0) as i32).bind(st(&p["walletAddress"])).bind(p["amountRaw"].as_str().unwrap_or("0")).bind(state).bind(f(&p["createdAt"]).unwrap_or(0.0) as i64)
            .execute(&mut *tx).await.map_err(e)?;
    }
    let today = now_ms() - now_ms().rem_euclid(DAY_MS);
    for a in awards.iter().filter(|a| f(&a["day"]).is_some_and(|d| d == 0.0 || d as i64 >= today)) {
        sqlx::query("INSERT INTO rw_awards (wallet, day, key, xp, created_at) VALUES ($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING")
            .bind(st(&a["walletAddress"])).bind(f(&a["day"]).unwrap_or(0.0) as i64).bind(a["key"].as_str().unwrap_or("")).bind(f(&a["xp"]).unwrap_or(0.0)).bind(f(&a["createdAt"]).unwrap_or(0.0) as i64)
            .execute(&mut *tx).await.map_err(e)?;
    }
    sqlx::query("INSERT INTO rw_meta (key, value) VALUES ('live', 'true'), ('imported', $1) ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value")
        .bind(json!({ "at": now_ms(), "users": users.len() })).execute(&mut *tx).await.map_err(e)?;
    tx.commit().await.map_err(e)?;
    LIVE.store(true, std::sync::atomic::Ordering::Relaxed);
    Ok(json!({ "ok": true, "users": users.len(), "weekXpRows": points.len(), "unpaidShares": owed, "weeks": epochs.len() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_match_convex() {
        assert_eq!(epoch_at(DAY_MS), 0);
        assert_eq!(epoch_at(DAY_MS + WEEK_MS - 1), 0);
        assert_eq!(epoch_window(1).0, DAY_MS + WEEK_MS);
        assert_eq!(daily_xp(1), 10.0);
        assert_eq!(daily_xp(5), 18.0);
        assert_eq!(daily_xp(40), 50.0);
        assert_eq!(week_milestone_xp(7), 50.0);
        assert_eq!(week_milestone_xp(98), 700.0);
        assert_eq!(week_milestone_xp(364), 700.0);
        assert_eq!(week_milestone_xp(8), 0.0);
        assert_eq!(hold_bonus_xp(Some(5_000.0), Some(1_250.0)), 12.0);
        assert_eq!(hold_bonus_xp(Some(1e9), Some(1e9)), 10_000.0);
        assert_eq!(hold_xp_in(&format!("Daily check-in, day 8 (+50 week streak bonus, +{} for holding BTB)", crate::pools::num_text(1200.0))), 1200.0);
        assert_eq!(hold_xp_in("Daily check-in, day 7 (+50 week streak bonus)"), 0.0);
        assert_eq!(hold_bonus_xp(None, Some(1e6)), 0.0);
        // A Friday 2026-12-11 00:00 UTC starts a week.
        let fri = chrono::DateTime::parse_from_rfc3339("2026-12-11T00:00:00Z").unwrap().timestamp_millis();
        assert_eq!(epoch_window(epoch_at(fri)).0, fri);
    }

    #[test]
    fn one_person_one_share() {
        let sig = |w: &str, ip: &str, d: &str, fp: &str| Sig { wallet: w.into(), ip_hash: ip.into(), device_id: d.into(), fp_hash: fp.into() };
        let sigs = vec![sig("a", "ip1", "dev1", "fp1"), sig("b", "ip1", "dev1", "fp2"), sig("c", "ip1", "dev3", "fp3"), sig("d", "ip2", "dev4", "fp1"), sig("e", "ip9", "dev9", "fp9")];
        let cl = clusters(&sigs);
        assert_eq!(cl.len(), 1);
        assert_eq!(cl[0].0, vec!["a".to_string(), "b".to_string()]);
        let earners = vec![("a".to_string(), 300.0, None), ("b".to_string(), 100.0, None), ("c".to_string(), 50.0, None), ("e".to_string(), 80.0, None)];
        let c = counted_points(&earners, &cl, |w| w != "e");
        assert_eq!(c["a"].0, 225.0);
        assert_eq!(c["b"].0, 75.0);
        assert_eq!(c["c"].0, 50.0);
        assert_eq!(c["e"].0, 0.0);
        let earners = vec![("a".to_string(), 300.0, None), ("b".to_string(), 100.0, Some("holds BTB".to_string()))];
        let c = counted_points(&earners, &cl, |_| true);
        assert_eq!(c["b"].0, 100.0);
        assert_eq!(c["a"].0, 225.0);
    }

    #[test]
    fn signs_a_transaction_that_recovers_to_the_key() {
        let key = k256::ecdsa::SigningKey::from_slice(&[7u8; 32]).unwrap();
        let s = Signer { address: address_of(&key), key };
        let data = disperse_data(&[("0x1111111111111111111111111111111111111111".into(), U256::from(5u64)), ("0x2222222222222222222222222222222222222222".into(), U256::from(6u64))]);
        assert_eq!(data.len(), 4 + 32 * 9);
        let (raw, hash) = sign_1559(1, &s, 3, gwei(0.005), gwei(0.05), 100_000, DISPERSE, &data).unwrap();
        assert!(raw.starts_with("0x02") && hash.len() == 66);
        assert_eq!(rlp_bytes(&[0x05]), vec![0x05]);
        assert_eq!(rlp_bytes(&[]), vec![0x80]);
        assert_eq!(rlp_uint(U256::ZERO), vec![0x80]);
        assert_eq!(rlp_len(60, 0x80), vec![0xb8, 60]);
    }

    #[test]
    fn one_batch_never_asks_for_more_than_there_is() {
        let q = |id: i64, raw: &str| (id, format!("0x{id}"), raw.to_string());
        let ids = |b: u64| affordable(vec![q(1, "60"), q(2, "40"), q(3, "25")], U256::from(b)).iter().map(|x| x.0).collect::<Vec<_>>();
        // The wallet as it is at the move: this week's shares are covered to the unit, the old one is not.
        assert_eq!(ids(100), [1, 2]);
        assert_eq!(ids(125), [1, 2, 3]);
        assert_eq!(ids(0), Vec::<i64>::new());
        assert!(affordable(vec![q(1, "broken"), q(2, "0")], U256::from(9u64)).is_empty());
    }

    #[test]
    fn a_hash_is_followed_once() {
        let a = Checking::start("1:0xabc");
        assert!(a.is_some() && Checking::start("1:0xabc").is_none());
        drop(a);
        assert!(Checking::start("1:0xabc").is_some());
    }

    #[test]
    fn growing_starts_on_a_friday_and_lookups_have_a_limit() {
        let fri = chrono::DateTime::parse_from_rfc3339("2027-01-01T00:00:00Z").unwrap().timestamp_millis();
        assert_eq!(epoch_window(GROW_FROM).0, fri);
        let mut seen = Lookups::default();
        for i in 0..LOOKUPS_PER_CALLER {
            assert!(may_earn(&mut seen, 1, "ip", &format!("w{i}")));
        }
        assert!(!may_earn(&mut seen, 1, "ip", "one more") && may_earn(&mut seen, 1, "ip", "w0"));
        assert!(may_earn(&mut seen, 1, "other", "one more") && may_earn(&mut seen, 2, "ip", "one more"));
    }

    #[test]
    fn btb_mining_levels_multipliers_and_usd_requirements() {
        let expected = [
            (1, "Cub", 0.25, 0.0),
            (2, "Scout", 0.50, 0.0),
            (3, "Forager", 1.00, 0.0),
            (4, "Hunter", 1.25, 10.0),
            (5, "Grizzly", 1.50, 50.0),
            (6, "Kodiak", 1.75, 100.0),
            (7, "Polar", 2.00, 500.0),
            (8, "Ursa Major", 2.50, 1000.0),
        ];
        for (lvl, name, mult, usd) in expected {
            assert_eq!(level_name(lvl), name);
            assert_eq!(level_multiplier(lvl), mult);
            assert_eq!(level_usd_requirement(lvl), usd);
        }
        // Out-of-bounds levels clamp safely.
        assert_eq!(level_name(0), "Cub");
        assert_eq!(level_multiplier(-5), 0.25);
        assert_eq!(level_name(99), "Ursa Major");
        assert_eq!(level_multiplier(99), 2.50);
        assert_eq!(level_usd_requirement(99), 1000.0);
    }

    #[test]
    fn bear_fast_track_and_partner_tiers() {
        assert_eq!(bear_fast_track_level(0), 0);
        assert_eq!(bear_fast_track_level(1), 5);
        assert_eq!(bear_fast_track_level(2), 5);
        assert_eq!(bear_fast_track_level(3), 6);
        assert_eq!(bear_fast_track_level(4), 6);
        assert_eq!(bear_fast_track_level(5), 7);
        assert_eq!(bear_fast_track_level(9), 7);
        assert_eq!(bear_fast_track_level(10), 8);
        assert_eq!(bear_fast_track_level(25), 8);

        assert_eq!(partner_share_rate(0.0, 0), 0.10);
        assert_eq!(partner_share_rate(500.0, 9), 0.10);
        assert_eq!(partner_share_rate(99.9, 50), 0.10);
        assert_eq!(partner_share_rate(100.0, 10), 0.15);
        assert_eq!(partner_share_rate(1000.0, 49), 0.15);
        assert_eq!(partner_share_rate(1000.0, 50), 0.20);
        assert_eq!(partner_share_rate(5000.0, 100), 0.20);
    }

    #[test]
    fn decay_shields_hold_streak_and_upgrade_progression() {
        // Decay consumes a shield first, otherwise drops 1 level, flooring at Level 1.
        assert_eq!(decay_step(6, 2), (6, 1));
        assert_eq!(decay_step(6, 1), (6, 0));
        assert_eq!(decay_step(6, 0), (5, 0));
        assert_eq!(decay_step(2, 0), (1, 0));
        assert_eq!(decay_step(1, 0), (1, 0));

        assert_eq!(max_shields_for_level(3), 0);
        assert_eq!(max_shields_for_level(4), 1);
        assert_eq!(max_shields_for_level(6), 1);
        assert_eq!(max_shields_for_level(7), 2);
        assert_eq!(max_shields_for_level(8), 2);

        assert!((hold_streak_multiplier(0) - 1.0).abs() < 1e-9);
        assert!((hold_streak_multiplier(3) - 1.3).abs() < 1e-9);
        assert!((hold_streak_multiplier(5) - 1.5).abs() < 1e-9);
        assert!((hold_streak_multiplier(12) - 1.5).abs() < 1e-9);

        // Level 1 -> 2 requires 3 active days + 2 actions.
        let (ok, info) = next_level_info(1, 1, 2, 1, 0.0, 0.0, 0.0, 0, false);
        assert!(!ok && info["level"] == 2 && info["missing"].as_array().unwrap().len() == 2);
        let (ok, _) = next_level_info(1, 1, 3, 2, 0.0, 0.0, 0.0, 0, false);
        assert!(ok);

        // Level 3 -> 4 requires $10 BTB OR 1 Bear NFT.
        let (ok, _) = next_level_info(3, 3, 14, 15, 0.0, 0.0, 5.0, 0, false);
        assert!(!ok);
        let (ok, _) = next_level_info(3, 3, 14, 15, 0.0, 1000.0, 10.0, 0, false);
        assert!(ok);
        let (ok, _) = next_level_info(3, 3, 14, 15, 0.0, 0.0, 0.0, 1, false);
        assert!(ok);

        // Comeback fast-track halves day/action requirements and honors level_btb_floor on price dips.
        let (ok, _) = next_level_info(4, 5, 11, 18, 5000.0, 5000.0, 20.0, 0, false);
        assert!(ok);

        // Level 8 is max.
        let (ok, info) = next_level_info(8, 8, 100, 500, 0.0, 0.0, 5000.0, 10, false);
        assert!(!ok && info.is_null());

        // Domain normalization & quest mapping.
        assert_eq!(normalize_domain("https://App.Example.com:8080/path?q=1").as_deref(), Some("app.example.com"));
        assert_eq!(normalize_domain("localhost"), None);
        assert_eq!(quest_for_tool("wallet_portfolio", "portfolio").map(|q| q.0), Some("portfolio_check"));
        for (tool, quest) in [("compare_yield", Some("yield_lab")), ("lending_rates", Some("yield_lab")), ("lp_range_sim", Some("yield_lab")), ("token_scan", Some("portfolio_check")), ("wallet_overview", Some("portfolio_check")), ("build_swap", None)] {
            let spec = crate::registry_tools::find_by_legacy(tool).unwrap();
            assert_eq!(quest_for_tool(tool, crate::registry_tools::track_of(spec.group, spec.read_only)).map(|q| q.0), quest, "{tool}");
        }
        assert_eq!(quest_for_tool("ask", "yield").map(|q| q.0), Some("yield_lab"));
        assert_eq!(quest_for_tool("psx_quote", "markets").map(|q| q.0), Some("market_scout"));
    }

    #[test]
    fn a_script_stays_at_level_2_and_sellers_go_down() {
        // A month of free check-ins and quests is not enough; one real thing is.
        let (ok, info) = next_level_info(2, 2, 30, 200, 0.0, 0.0, 0.0, 0, false);
        assert!(!ok && info["missing"].as_array().unwrap().len() == 1);
        assert!(next_level_info(2, 2, 7, 1, 0.0, 0.0, 0.0, 0, true).0 && next_level_info(2, 2, 7, 1, 0.0, 9e5, 10.0, 0, false).0);
        assert!(info["activeDays"] == 7 && info["qualifyingActions"] == 1);

        // Level 8 was reached with 1,000 BTB at $1. The price halves: kept. Half is sold: $500 carries level 7.
        assert_eq!(carried_level(8, 1000.0, 1000.0, 0.5, 0), (8, 1000.0));
        assert_eq!(carried_level(8, 1000.0, 500.0, 1.0, 0), (7, 500.0));
        assert_eq!(carried_level(8, 1000.0, 0.0, 1.0, 0), (3, 0.0));
        assert_eq!(carried_level(8, 1000.0, 0.0, 1.0, 3), (6, 0.0));
        assert_eq!([quest_of_page("/stocks/NVDA"), quest_of_page("/pools"), quest_of_page("/portfolio"), quest_of_page("/mine/data"), quest_of_page("/")], [Some("markets"), Some("yield"), Some("portfolio"), None, None]);
        assert_eq!(quest_for_tool("btb_rewards", "none"), None);
        // The daily update names only calls that exist, with arguments that fit, and each ticks its quest.
        let all = daily_update("0x1111111111111111111111111111111111111111", &json!({ "quests": quest_list(1.0, &["onchain_move".into()], None) }));
        assert_eq!(all.as_array().unwrap().len(), 4);
        for d in all.as_array().unwrap() {
            for c in d["calls"].as_array().unwrap() {
                let spec = crate::registry_tools::find_action(c["tool"].as_str().unwrap(), c["action"].as_str().unwrap()).unwrap_or_else(|| panic!("no {c}"));
                let mut args = c["args"].as_object().unwrap().clone();
                assert!(args.contains_key("wallet"), "{c}");
                if spec.group != "wallet" {
                    args.remove("wallet");
                }
                crate::registry_tools::check_args(spec, &args).unwrap();
                if d["quest"] != "market_call" {
                    assert_eq!(Some(d["quest"].as_str().unwrap()), quest_for_tool(spec.legacy, crate::registry_tools::track_of(spec.group, spec.read_only)).map(|q| q.0), "{c}");
                }
            }
        }
        let day = |done: i64, ready: bool| json!({ "quests": [{ "title": "Look at the market", "done": false }, { "title": "Compare yields", "done": true }], "chest": { "completed": done, "ready": ready } });
        assert_eq!(next_step(false, &day(0, false)), "Check in for today.");
        assert_eq!(next_step(true, &day(1, false)), "Finish 2 more of these quests: Look at the market.");
        assert!(next_step(true, &day(3, true)).contains("open the chest"));
        let after = |done: &[&str]| next_step(true, &json!({ "quests": quest_list(1.0, &done.iter().map(|d| d.to_string()).collect::<Vec<_>>(), None), "chest": { "completed": done.len(), "opened": true } }));
        assert_eq!(after(&["market_scout", "portfolio_check", "yield_lab"]), "The chest is open. More XP is still there today: Market Call. Optional: Make a transaction (+100 XP).");
        assert_eq!(after(&["market_scout", "portfolio_check", "yield_lab", "market_call"]), "The chest is open and the quests are done. Optional: Make a transaction (+100 XP). A new day starts at 00:00 UTC.");
        assert!(after(&["market_scout", "portfolio_check", "yield_lab", "market_call", "onchain_move"]).starts_with("All done"));
        // Carried by Bears, then those are sold; and a price that rose lets someone sell some.
        assert_eq!(carried_level(8, 0.0, 0.0, 1.0, 10), (8, 0.0));
        assert_eq!(carried_level(8, 0.0, 0.0, 1.0, 1), (5, 0.0));
        assert_eq!(carried_level(8, 1000.0, 600.0, 2.0, 0), (8, 1000.0));
        assert_eq!(carried_level(3, 0.0, 0.0, 1.0, 0), (3, 0.0));

        assert_eq!((call_result("up", 10.0, 11.0), call_result("down", 10.0, 11.0), call_result("up", 10.0, 10.0)), (Some(true), Some(false), None));
        assert_eq!((call_result("up", 10.0, 10.0005), call_result("up", 10.0, 10.002)), (None, Some(true)));
        assert!(call_words("BTB", "up", None, 1).contains("flat"));
        let w = "0x88888888c90cd71b35830dabfd24743dbc135b51";
        let dns = |t: &str| json!({ "Answer": [{ "type": 16, "data": t }] });
        assert!(proves(&dns(&format!("\"{w}\"")), w) && !proves(&dns("\"0xother\""), w) && !proves(&json!({}), w));
        assert_eq!(proof_name("www.example.com"), "_btb.example.com");
    }

    /// Real Postgres, an empty database: REWARDS_TEST_DB=postgres://... cargo test market_calls_get -- --ignored
    #[tokio::test]
    #[ignore]
    async fn market_calls_get_their_result_once_and_earlier_users_keep_their_xp() {
        let db = PgPool::connect(&std::env::var("REWARDS_TEST_DB").unwrap()).await.unwrap();
        for stmt in SCHEMA.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            sqlx::query(stmt).execute(&db).await.unwrap();
        }
        sqlx::query("INSERT INTO rw_users (wallet, joined_at, checkins) VALUES ('old', 1, 40), ('new', 1, 0)").execute(&db).await.unwrap();
        for _ in 0..2 {
            welcome_earlier_users(&db).await.unwrap();
        }
        let users: Vec<(String, i32, i32)> = sqlx::query_as("SELECT wallet, level, active_days FROM rw_users ORDER BY wallet").fetch_all(&db).await.unwrap();
        assert_eq!(users, [("new".into(), 1, 0), ("old".into(), 3, 40)]);
        // Later a wallet at level 1 is not lifted again.
        sqlx::query("UPDATE rw_users SET checkins = 9 WHERE wallet = 'new'").execute(&db).await.unwrap();
        welcome_earlier_users(&db).await.unwrap();
        assert_eq!(sqlx::query_scalar::<_, i32>("SELECT level FROM rw_users WHERE wallet = 'new'").fetch_one(&db).await.unwrap(), 1);

        let now = now_ms();
        for (w, dir, asset, age) in [("old", "up", "BTC", 25), ("new", "down", "BTC", 25), ("late", "up", "BTC", 5), ("none", "up", "ETH", 30), ("flat", "up", "BTB", 26)] {
            sqlx::query("INSERT INTO rw_predictions (wallet, day, asset, direction, entry_price, created_at) VALUES ($1, 1, $2, $3, 100, $4)").bind(w).bind(asset).bind(dir).bind(now - age * 3_600_000).execute(&db).await.unwrap();
        }
        let prices = std::collections::HashMap::from([("BTC", 110.0), ("BTB", 100.0)]);
        assert_eq!((settle_calls(&db, now, &prices).await.unwrap(), settle_calls(&db, now, &prices).await.unwrap()), (3, 0));
        let won: Vec<(String, bool, Option<bool>)> = sqlx::query_as("SELECT wallet, settled, won FROM rw_predictions ORDER BY wallet").fetch_all(&db).await.unwrap();
        assert_eq!(won, [("flat".into(), true, None), ("late".into(), false, None), ("new".into(), true, Some(false)), ("none".into(), false, None), ("old".into(), true, Some(true))]);
        let xp: Vec<(String, f64)> = sqlx::query_as("SELECT wallet, xp FROM rw_log").fetch_all(&db).await.unwrap();
        assert_eq!(xp, [("old".into(), 20.0)]);
        // A right call from before is not being active now.
        assert!(active(&mut db.acquire().await.unwrap(), epoch_at(now), None).await.unwrap().is_empty());
    }

    /// Real Postgres, an empty database: REWARDS_TEST_DB=postgres://... cargo test small_shares -- --ignored
    #[tokio::test]
    #[ignore]
    async fn small_shares_grow_and_idle_wallets_lose_them() {
        let db = PgPool::connect(&std::env::var("REWARDS_TEST_DB").unwrap()).await.unwrap();
        init(&Some(db.clone())).await;
        let btb = |n: u64| U256::from(n) * U256::from(MIN_SEND_RAW);
        let xp = |ep: i64, w: &'static str, n: f64, why: &'static str| {
            let db = db.clone();
            async move {
                sqlx::query("INSERT INTO rw_epochs (epoch, state) VALUES ($1, 'burned') ON CONFLICT DO NOTHING").bind(ep as i32).execute(&db).await.unwrap();
                sqlx::query("INSERT INTO rw_points (epoch, wallet, points, updated_at) VALUES ($1, $2, $3, 1)").bind(ep as i32).bind(w).bind(n).execute(&db).await.unwrap();
                sqlx::query("INSERT INTO rw_log (wallet, at, xp, reason) VALUES ($1, $2, $3, $4)").bind(w).bind(epoch_window(ep).0 + 5).bind(n).bind(why).execute(&db).await.unwrap();
            }
        };
        let shares = || async {
            let r: Vec<(i32, String, String, String)> = sqlx::query_as("SELECT epoch, wallet, amount_raw, state FROM rw_payouts ORDER BY epoch, wallet").fetch_all(&db).await.unwrap();
            r.into_iter().map(|(ep, w, a, s)| format!("{}{w} {} {s}", ep as i64 - GROW_FROM, to_f(a.parse().unwrap()))).collect::<Vec<_>>()
        };
        let (g, none) = (GROW_FROM, Default::default());

        // The last week of the old rule: a small share is still sent.
        xp(g - 1, "z", 1.0, "Swap").await;
        settle(&db, g - 1, btb(5), &none).await.unwrap();
        assert_eq!(shares().await, ["-1z 5 queued"]);
        sqlx::query("DELETE FROM rw_payouts").execute(&db).await.unwrap();

        // Week 1, a pot of 2,400: only the big share goes out.
        for (w, n) in [("a", 6.0), ("b", 3.0), ("c", 3.0)] { xp(g, w, n, "Swap").await; }
        settle(&db, g, btb(2_400), &none).await.unwrap();
        assert_eq!(shares().await, ["0a 1200 queued", "0b 600 waiting", "0c 600 waiting"]);
        assert_eq!(owed_raw().await, btb(2_400).to::<u128>());
        sqlx::query("UPDATE rw_payouts SET state = 'confirmed' WHERE state = 'queued'").execute(&db).await.unwrap();

        // Week 2: b comes back; c only has a friend's XP, so its 600 join the 400 of new fees. b reaches 1,000 with both.
        xp(g + 1, "b", 9.0, "Portfolio looked up").await;
        xp(g + 1, "c", 1.0, REFERRAL_REASON).await;
        settle(&db, g + 1, btb(1_600), &none).await.unwrap();
        assert_eq!(shares().await, ["0a 1200 confirmed", "0b 600 queued", "0c 600 slashed", "1b 900 queued", "1c 100 waiting"]);
        assert_eq!(owed_raw().await, btb(1_600).to::<u128>());

        // A check-in without XP keeps a balance. A week with nobody in it takes nothing.
        sqlx::query("UPDATE rw_payouts SET state = 'confirmed' WHERE state = 'queued'").execute(&db).await.unwrap();
        sqlx::query("INSERT INTO rw_signals (wallet, epoch, day, at) VALUES ('c', $1, 1, 1)").bind(g as i32 + 2).execute(&db).await.unwrap();
        settle(&db, g + 2, btb(100), &none).await.unwrap();
        settle(&db, g + 3, btb(100), &none).await.unwrap();
        assert_eq!(shares().await.last().unwrap(), "1c 100 waiting");

        // A lookup counts once a day.
        assert!(portfolio_xp(&db, "p").await.unwrap() && !portfolio_xp(&db, "p").await.unwrap());
        let s = wallet_status("p").await;
        assert_eq!((&s["myPoints"], &s["balance"]["activeThisWeek"]), (&json!(PORTFOLIO_XP), &json!(true)));
        let s = wallet_status("c").await;
        assert_eq!((&s["balance"]["btb"], &s["balance"]["activeThisWeek"]), (&json!(100.0), &json!([g, g + 2].contains(&epoch_at(now_ms())))), "c did something in those weeks");
    }

    /// Real Postgres, an empty database: REWARDS_TEST_DB=postgres://... cargo test payouts_never -- --ignored
    #[tokio::test]
    #[ignore]
    async fn payouts_never_go_out_twice() {
        let db = PgPool::connect(&std::env::var("REWARDS_TEST_DB").unwrap()).await.unwrap();
        init(&Some(db.clone())).await;
        let mut ids: Vec<i64> = vec![];
        for w in ["0xa", "0xb"] {
            ids.push(sqlx::query_scalar("INSERT INTO rw_payouts (epoch, wallet, amount_raw, state, created_at) VALUES (7, $1, '5', 'queued', 1) RETURNING id").bind(w).fetch_one(&db).await.unwrap());
        }
        sqlx::query("INSERT INTO rw_epochs (epoch, state) VALUES (7, 'open')").execute(&db).await.unwrap();
        let t = |n: i64| Signed { nonce: n, hash: format!("0x{n}"), raw: "0x".into(), recipients: 2, total: U256::from(10u64) };
        let states = || async { sqlx::query_scalar::<_, String>("SELECT state FROM rw_payouts WHERE epoch = 7 ORDER BY id").fetch_all(&db).await.unwrap().join(",") };
        let week = || async { sqlx::query_scalar::<_, String>("SELECT state FROM rw_epochs WHERE epoch = 7").fetch_one(&db).await.unwrap() };

        // The shares are marked in the same step as the transaction, so the next look cannot pick them again.
        let id = record_batch(&db, "payout", &t(1), Covers::Payouts(&ids)).await.unwrap();
        assert_eq!(states().await, "sent,sent");
        assert!(record_batch(&db, "payout", &t(2), Covers::Payouts(&ids)).await.is_err());
        let batches: i64 = sqlx::query_scalar("SELECT count(*) FROM rw_batches").fetch_one(&db).await.unwrap();
        assert_eq!(batches, 1, "a refused payout leaves no transaction behind");
        settle_batch(&db, id, Outcome::Reverted).await.unwrap();
        assert_eq!(states().await, "queued,queued");
        let id = record_batch(&db, "payout", &t(3), Covers::Payouts(&ids)).await.unwrap();
        settle_batch(&db, id, Outcome::Confirmed).await.unwrap();
        assert_eq!(states().await, "confirmed,confirmed");

        // A week burns and closes, or opens again.
        let id = record_batch(&db, "burn", &t(4), Covers::Burn(7, 9)).await.unwrap();
        assert_eq!(week().await, "burning");
        settle_batch(&db, id, Outcome::Reverted).await.unwrap();
        assert_eq!(week().await, "open");
        let id = record_batch(&db, "burn", &t(5), Covers::Burn(7, 9)).await.unwrap();
        settle_batch(&db, id, Outcome::Confirmed).await.unwrap();
        assert_eq!(week().await, "burned");
    }
}
