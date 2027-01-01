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
CREATE TABLE IF NOT EXISTS rw_meta (key text PRIMARY KEY, value jsonb NOT NULL)
"#;

pub async fn init(db: &Option<PgPool>) {
    let Some(pool) = db.clone() else { return };
    for stmt in SCHEMA.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        if let Err(e) = sqlx::query(stmt).execute(&pool).await {
            tracing::warn!(error = %e, "rewards schema");
            return;
        }
    }
    let live = meta_get(&pool, "live").await.and_then(|v| v.as_bool()).unwrap_or(false);
    LIVE.store(live, std::sync::atomic::Ordering::Relaxed);
    let _ = DB.set(pool);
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
    let ((btb_now, btb_before), has_lp) = futures::join!(btb_now_and_before(&app.http, &wallet), lp_gate(app, db, &wallet));

    // One check-in a day even when two arrive at once: the row is locked and the day checked again.
    let mut tx = db.begin().await.map_err(e)?;
    let (last, streak, longest, held): (Option<i64>, i32, i32, Option<f64>) =
        sqlx::query_as("SELECT last_checkin, streak, longest, btb_at_checkin FROM rw_users WHERE wallet = $1 FOR UPDATE").bind(&wallet).fetch_one(&mut *tx).await.map_err(e)?;
    if last.is_some_and(|l| l >= today) {
        return Ok(json!({ "alreadyCheckedIn": true }));
    }
    let consecutive = last.is_some_and(|l| l >= today - DAY_MS);
    let new_streak = if consecutive { streak as i64 + 1 } else { 1 };
    let day_xp = if has_lp { daily_xp(new_streak) } else { 0.0 };
    let milestone = if has_lp { week_milestone_xp(new_streak) } else { 0.0 };
    let held_before = match (held, btb_before) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, _) => a,
    };
    let hold = if consecutive { hold_bonus_xp(held_before, btb_now) } else { 0.0 };
    sqlx::query("UPDATE rw_users SET last_checkin = $2, streak = $3, longest = greatest(longest, $3), checkins = checkins + 1, btb_at_checkin = coalesce($4, btb_at_checkin) WHERE wallet = $1")
        .bind(&wallet).bind(now).bind(new_streak as i32).bind(btb_now).execute(&mut *tx).await.map_err(e)?;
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
    // Earning the holding bonus marks a real holder: it keeps its full share even inside a cluster.
    award_in(db, &wallet, earned, &reason, (hold > 0.0).then_some("holds BTB"), false).await?;

    let ip_hash = if signal.ip.is_empty() { String::new() } else { salted(&signal.ip) };
    let net_hash = if signal.ip.is_empty() { String::new() } else { salted(&network_of(&signal.ip)) };
    let _ = sqlx::query("INSERT INTO rw_signals (wallet, epoch, day, at, ip_hash, net_hash, device_id, fp_hash) VALUES ($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT DO NOTHING")
        .bind(&wallet).bind(epoch_at(now) as i32).bind((now / DAY_MS) as i32).bind(now).bind(&ip_hash).bind(&net_hash)
        .bind(signal.device_id.unwrap_or_default()).bind(signal.fp_hash.unwrap_or_default())
        .execute(db).await;
    let _ = fresh;
    Ok(json!({ "alreadyCheckedIn": false, "dailyXp": day_xp, "weekMilestone": milestone, "holdBonus": hold, "newStreak": new_streak, "needsLp": !has_lp, "earned": earned }))
}

// ── XP for transactions BTB built (site, API and MCP alike) ─────────────────

/// Remembers the last step of a sign link (the action itself, after any approvals), so its hash can earn XP later.
pub fn built(link_id: &str, chain: i64, wallet: &str, to: &str, data: &str, title: &str) {
    let Some(db) = db().cloned() else { return };
    if chain <= 0 || to.is_empty() {
        return;
    }
    let row = (link_id.to_lowercase(), chain, wallet.to_lowercase(), to.to_lowercase(), data_hash(data), title.chars().take(120).collect::<String>());
    tokio::spawn(async move {
        let _ = sqlx::query("INSERT INTO rw_built (link_id, chain, wallet, to_addr, data_hash, title, created_at) VALUES ($1,$2,$3,$4,$5,$6,$7) ON CONFLICT (chain, wallet, to_addr, data_hash) DO UPDATE SET link_id = EXCLUDED.link_id, created_at = EXCLUDED.created_at")
            .bind(&row.0).bind(row.1).bind(&row.2).bind(&row.3).bind(&row.4).bind(&row.5).bind(now_ms()).execute(&db).await;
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

/// The title of the BTB step a transaction is, when BTB built it.
async fn built_title(db: &PgPool, chain: i64, tx: &Value) -> Option<String> {
    sqlx::query_scalar("SELECT title FROM rw_built WHERE chain = $1 AND wallet = $2 AND to_addr = $3 AND data_hash = $4")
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
            if built_title(db, chain, &tx).await.is_none() {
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
    let Some(title) = built_title(db, chain, &tx).await else { return };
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
        }
        return;
    }
    let now = now_ms();
    let today = now - now.rem_euclid(DAY_MS);
    let used: i64 = sqlx::query_scalar("SELECT count(*) FROM rw_awards WHERE wallet = $1 AND day = $2 AND key LIKE 'txday:%'").bind(&from).bind(today).fetch_one(db).await.unwrap_or(0);
    if used >= TX_XP_DAILY_CAP {
        return;
    }
    if !once(db, &from, 0, &key, TX_XP).await {
        return;
    }
    once(db, &from, today, &format!("txday:{key}"), TX_XP).await;
    let _ = award_in(db, &from, TX_XP, &title, None, false).await;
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
    json!({
        "myPoints": mine, "requestedPointsTotal": total.unwrap_or(0.0), "requesterCount": earners, "claimable": 0,
        "balance": { "btb": to_f(waiting), "sentAtBtb": MIN_PAYOUT_BTB, "activeThisWeek": kept },
        "holdXpThisWeek": held_log.iter().map(|r| hold_xp_in(r)).sum::<f64>(),
        "checkedInToday": checked_today, "streak": streak, "longestStreak": longest, "checkIns": checkins,
        "lifetimeXp": points, "referralXp": ref_xp, "inviteCode": w.get(2..10),
        "nextCheckInXp": daily_xp(streak as i64 + if checked_today { 0 } else { 1 }),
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
        "SELECT wallet FROM rw_log WHERE at >= $1 AND at < $2 AND reason <> $3 AND ($5::text IS NULL OR wallet = $5)
         UNION SELECT wallet FROM rw_signals WHERE epoch = $4 AND ($5::text IS NULL OR wallet = $5)",
    )
    .bind(from).bind(to).bind(REFERRAL_REASON).bind(epoch as i32).bind(only).fetch_all(c).await.map_err(|e| e.to_string())?;
    Ok(rows.into_iter().collect())
}

/// The split of the treasury's BTB: reads the chain, then `settle` writes the shares.
async fn split(http: &reqwest::Client, db: &PgPool, s: &Signer, epoch: i64) -> Result<(), String> {
    let wallets: Vec<String> = sqlx::query_scalar("SELECT wallet FROM rw_points WHERE epoch = $1 AND points > 0").bind(epoch as i32).fetch_all(db).await.map_err(|e| e.to_string())?;
    let hist = history(http, &wallets).await;
    let balance = balance_of(http, BTB, &s.address, "latest").await?;
    settle(db, epoch, balance, &hist).await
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
    tx.commit().await.map_err(e)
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
        assert_eq!((&s["balance"]["btb"], &s["balance"]["activeThisWeek"]), (&json!(100.0), &json!(false)));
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
