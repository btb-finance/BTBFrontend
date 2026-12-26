//! Auto management of liquidity positions (moved from Convex): the BTB agent checks each position on its owner's
//! schedule and, through the owner's own V6 wallet, moves it next to the price when it left its range, compounds fees or
//! staking rewards, and claims rewards.
//!
//! - Jobs, and every transaction the agent signs, live in Postgres. A transaction is stored before it is sent and what
//!   it did is recorded in one step with its receipt, so a restart follows it instead of sending another.
//! - A charge is stored first (al_outbox) and taken once by its `ref` from the balance in src/btbbal.rs, in one step with
//!   the message to the owner, the position's label (src/inbox.rs) and the XP that belong to it. Nothing of that needs Convex.
//! - The panel on the old site shows a copy of the jobs, balances and messages in Convex. The copy is optional: it runs
//!   beside the checks, gives up on what is a day old, and OLD_SITE_COPY=off ends it.
//! - It runs only when the jobs were imported (which needs AUTO_LP_MOVED in Convex, so Convex has stopped),
//!   REBALANCE_AGENT_KEY is the agent's key, and this server holds the database lock.

mod engine;
pub(crate) mod plan;

use crate::rewards::{now_ms, signer_from, Signer};
use serde_json::{json, Value};
use sqlx::{Connection, PgPool};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

static DB: OnceLock<PgPool> = OnceLock::new();
static LIVE: AtomicBool = AtomicBool::new(false);
static LEADER: AtomicBool = AtomicBool::new(false);
static LAST_ERROR: Mutex<Option<(i64, String)>> = Mutex::new(None);
/// The Postgres lock held by the one server that runs the engine.
const LOCK: i64 = 0x42_5442_4c50;

/// XP the owner gets when the agent moves a position (convex/xpRules.ts).
const REBALANCE_XP: f64 = 100.0;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS al_jobs (id text PRIMARY KEY, address text NOT NULL, wallet text NOT NULL, chain bigint NOT NULL, pm text NOT NULL,
  token_id text NOT NULL, label text NOT NULL, gauge text, restake text, interval_min bigint NOT NULL, active boolean NOT NULL, status text NOT NULL, note text,
  last_in_range boolean, last_checked_at bigint, last_rebalanced_at bigint, last_compounded_at bigint, last_claim_at bigint, next_check_at bigint NOT NULL,
  retry_next boolean NOT NULL DEFAULT false, compound boolean NOT NULL DEFAULT false, checks bigint NOT NULL DEFAULT 0, rebalances bigint NOT NULL DEFAULT 0,
  compounds bigint NOT NULL DEFAULT 0, spent_btb double precision NOT NULL DEFAULT 0, failures bigint NOT NULL DEFAULT 0, gone bigint NOT NULL DEFAULT 0,
  pool text, snapshot text, snapshot_staked boolean NOT NULL DEFAULT false, active_at bigint NOT NULL DEFAULT 0, dirty boolean NOT NULL DEFAULT false,
  created_at bigint NOT NULL, updated_at bigint NOT NULL);
ALTER TABLE al_jobs ADD COLUMN IF NOT EXISTS value_usd double precision;
ALTER TABLE al_jobs ADD COLUMN IF NOT EXISTS cost_said bigint NOT NULL DEFAULT 0;
ALTER TABLE al_jobs ADD COLUMN IF NOT EXISTS convex_id text;
CREATE INDEX IF NOT EXISTS al_jobs_due ON al_jobs (chain, next_check_at) WHERE active;
CREATE INDEX IF NOT EXISTS al_jobs_address ON al_jobs (address);
CREATE TABLE IF NOT EXISTS al_txs (id bigserial PRIMARY KEY, job_id text NOT NULL, chain bigint NOT NULL, kind text NOT NULL, nonce bigint NOT NULL,
  tx_hash text NOT NULL, raw_tx text NOT NULL, meta jsonb NOT NULL, state text NOT NULL, created_at bigint NOT NULL, last_sent_at bigint NOT NULL);
CREATE INDEX IF NOT EXISTS al_txs_sent ON al_txs (chain) WHERE state = 'sent';
CREATE TABLE IF NOT EXISTS al_outbox (id bigserial PRIMARY KEY, ref text NOT NULL UNIQUE, job_id text NOT NULL, body jsonb NOT NULL, created_at bigint NOT NULL);
CREATE TABLE IF NOT EXISTS al_meta (key text PRIMARY KEY, value jsonb NOT NULL)
"#;

#[derive(Clone, Debug, sqlx::FromRow)]
struct Job {
    id: String,
    address: String,
    wallet: String,
    chain: i64,
    pm: String,
    token_id: String,
    label: String,
    gauge: Option<String>,
    /// Taken out of this gauge for a moment, to compound: it goes back even when the server stops in between.
    restake: Option<String>,
    interval_min: i64,
    active: bool,
    status: String,
    note: Option<String>,
    last_in_range: Option<bool>,
    last_checked_at: Option<i64>,
    last_rebalanced_at: Option<i64>,
    last_compounded_at: Option<i64>,
    last_claim_at: Option<i64>,
    next_check_at: i64,
    /// The next check repeats one already paid for.
    retry_next: bool,
    compound: bool,
    checks: i64,
    rebalances: i64,
    compounds: i64,
    spent_btb: f64,
    failures: i64,
    /// Checks in a row that could not find the position.
    gone: i64,
    /// What the position was worth when it was last priced.
    value_usd: Option<f64>,
    /// 1: the owner was told the costs passed the position's value; 2: it was paused for that once.
    cost_said: i64,
    pool: Option<String>,
    snapshot: Option<String>,
    snapshot_staked: bool,
    updated_at: i64,
}

fn se(e: sqlx::Error) -> String {
    e.to_string()
}

pub async fn init(db: &Option<PgPool>) {
    let Some(pool) = db.clone() else { return };
    for stmt in SCHEMA.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        if let Err(e) = sqlx::query(stmt).execute(&pool).await {
            tracing::warn!(error = %e, "auto management schema");
            return;
        }
    }
    reload_live(&pool).await;
    let _ = DB.set(pool);
}

/// Reads again whether the jobs live here (at the start, and after a restore from a backup).
pub async fn reload_live(db: &PgPool) {
    let v: Option<Value> = sqlx::query_scalar("SELECT value FROM al_meta WHERE key = 'live'").fetch_optional(db).await.ok().flatten();
    LIVE.store(v == Some(json!(true)), Relaxed);
}

/// The database, once the jobs live here.
fn live() -> Option<&'static PgPool> {
    DB.get().filter(|_| LIVE.load(Relaxed))
}

fn agent() -> Option<Signer> {
    signer_from("REBALANCE_AGENT_KEY").filter(|s| s.address.eq_ignore_ascii_case(plan::AGENT))
}

/// Whether the jobs live here.
pub(crate) fn is_live() -> bool {
    live().is_some()
}

/// Whether jobs should have been readable here and were not: the database is away. A server without one has no jobs.
pub(crate) fn unreadable() -> bool {
    std::env::var_os("DATABASE_URL").is_some() && (DB.get().is_none() || is_live())
}

// ---- charges and messages ----

/// (free actions left, BTB the owner can spend).
async fn balance(address: &str) -> Result<(i64, f64), String> {
    crate::btbbal::account(crate::btbbal::live().ok_or("the BTB balances are not on this server")?, address).await
}

/// Stores something still to be done for a job: a charge, a message to the owner, a label to carry, XP. `{paid}` in the
/// message becomes what the action cost.
async fn outbox(c: &mut sqlx::PgConnection, job: &str, reference: &str, body: Value) -> Result<(), String> {
    sqlx::query("INSERT INTO al_outbox (ref, job_id, body, created_at) VALUES ($1,$2,$3,$4) ON CONFLICT (ref) DO NOTHING")
        .bind(reference).bind(job).bind(body).bind(now_ms()).execute(c).await.map(|_| ()).map_err(se)
}

/// Does one stored item: the charge, its message, the label and the XP are one step, which also removes the item, so a
/// stop in between leaves all of it to be done again. False when the owner could not pay: the job is paused then.
async fn deliver(db: &PgPool, reference: &str) -> Result<bool, String> {
    let mut tx = db.begin().await.map_err(se)?;
    let row: Option<(String, Value)> = sqlx::query_as("DELETE FROM al_outbox WHERE ref = $1 RETURNING job_id, body").bind(reference).fetch_optional(&mut *tx).await.map_err(se)?;
    let Some((job, body)) = row else { return Ok(true) };
    let owner: Option<(String, String, i64, String)> = sqlx::query_as("SELECT address, label, chain, pm FROM al_jobs WHERE id = $1").bind(&job).fetch_optional(&mut *tx).await.map_err(se)?;
    let Some((address, label, chain, pm)) = owner else {
        // Jobs are never deleted, so this does not happen; a charge is kept and reported, the rest has nobody to go to.
        if body["charge"].is_object() {
            return Err(format!("{reference} is for an unknown job {job}"));
        }
        return tx.commit().await.map(|_| true).map_err(se);
    };
    let (mut paid, mut cost) = (true, String::new());
    if body["charge"].is_object() {
        if crate::btbbal::live().is_none() {
            return Err("the BTB balances are not on this server".into());
        }
        let action = body["charge"]["kind"] == "action";
        let c = crate::btbbal::charge(&mut tx, reference, &address, action, body["charge"]["cost"].as_f64().ok_or("a charge without cost")?).await?;
        settle(&mut tx, &job, c.paid, c.btb).await?;
        paid = c.paid;
        if action {
            cost = if c.btb > 0.0 {
                format!("{} BTB used.", crate::btbbal::grouped(c.btb))
            } else if c.paid {
                format!("Free ({} free action{} left).", c.free_left, if c.free_left == 1 { "" } else { "s" })
            } else {
                "Your BTB balance ran out. Top up to resume.".into()
            };
        }
    }
    // What the old site is told too.
    let mut copy = json!({});
    let event = if body["event"].is_object() { &body["event"] } else if !paid { &body["broke"] } else { &Value::Null };
    if let Some(m) = event["message"].as_str() {
        let (title, message) = (event["title"].as_str().unwrap_or("Auto management"), m.replace("{paid}", &cost));
        crate::inbox::add(&mut tx, reference, &address, title, &label, &message).await?;
        copy["event"] = json!({ "title": title, "message": message });
    }
    if let (Some(from), Some(to)) = (body["carry"]["from"].as_str(), body["carry"]["to"].as_str()) {
        crate::inbox::carry(&mut tx, &address, chain, &pm, from, to).await?;
        copy["carry"] = body["carry"].clone();
    }
    if body["xp"] == true {
        if crate::rewards::live() {
            crate::rewards::award_once(&mut tx, &address, reference, REBALANCE_XP, &format!("Agent rebalanced {label}"), Some("rebalance")).await?;
        } else {
            // Only on a server that waits for its rewards: kept for then.
            outbox(&mut tx, &job, &format!("xp:{reference}"), json!({ "xp": true })).await?;
        }
    }
    if copy_on() && !started_here(&job) && copy.as_object().is_some_and(|m| !m.is_empty()) {
        outbox(&mut tx, &job, &format!("copy:{reference}"), copy).await?;
    }
    tx.commit().await.map_err(se)?;
    Ok(paid)
}

/// What a charge changes on its job.
async fn settle(tx: &mut sqlx::PgConnection, job: &str, paid: bool, btb: f64) -> Result<(), String> {
    sqlx::query("UPDATE al_jobs SET spent_btb = spent_btb + $2, active = active AND $3, status = CASE WHEN active AND NOT $3 THEN 'paused' ELSE status END,
                 note = CASE WHEN active AND NOT $3 THEN 'Your BTB balance ran out. Top up to resume.' ELSE note END, dirty = true, updated_at = $4 WHERE id = $1")
        .bind(job).bind(btb).bind(paid).bind(now_ms()).execute(tx).await.map(|_| ()).map_err(se)
}

/// Does everything that waits. One item that fails is tried again next time and holds up none of the others.
async fn sync(db: &PgPool) -> Result<(), String> {
    let (mut after, mut failed) = (0i64, None);
    loop {
        let items: Vec<(i64, String)> = sqlx::query_as("SELECT id, ref FROM al_outbox WHERE id > $1 AND ref NOT LIKE 'copy:%' AND ($2 OR ref NOT LIKE 'xp:%') ORDER BY id LIMIT 50")
            .bind(after).bind(crate::rewards::live()).fetch_all(db).await.map_err(se)?;
        let Some(last) = items.last() else { break };
        after = last.0;
        for (_, r) in &items {
            if let Err(e) = deliver(db, r).await {
                failed = Some(e);
            }
        }
    }
    failed.map_or(Ok(()), Err)
}

// ---- Convex: a copy for the old site, and what is read from there once ----

/// The answer of a Convex function. The outer error: Convex did not answer; the inner one: it answered no.
async fn ask(http: &reqwest::Client, base: &str, kind: &str, path: &str, mut args: Value) -> Result<Result<Value, String>, String> {
    args["secret"] = json!(crate::keys::get("CONVEX_EXPORT_SECRET").ok_or("CONVEX_EXPORT_SECRET is not set")?);
    let r = http.post(format!("{}/api/{kind}", base.trim_end_matches('/'))).json(&json!({ "path": path, "args": args, "format": "json" })).timeout(Duration::from_secs(20)).send().await;
    // An error of the HTTP client is not shown with its request: that holds the secret only in the body, never the URL.
    let v: Value = r.map_err(|e| e.to_string())?.json().await.map_err(|e| e.to_string())?;
    match v["status"].as_str() {
        Some("success") => Ok(Ok(v["value"].clone())),
        Some("error") => Ok(Err(v["errorMessage"].as_str().unwrap_or("Convex said no").to_string())),
        _ => Err("Convex did not answer".into()),
    }
}

pub(crate) async fn convex(http: &reqwest::Client, base: &str, kind: &str, path: &str, args: Value) -> Result<Value, String> {
    ask(http, base, kind, path, args).await?
}

/// The setting OLD_SITE_COPY: on unless it says off, and only where the shared secret is.
fn copy_on() -> bool {
    !std::env::var("OLD_SITE_COPY").is_ok_and(|v| matches!(v.trim().to_lowercase().as_str(), "off" | "0" | "false" | "no")) && crate::keys::get("CONVEX_EXPORT_SECRET").is_some()
}

/// A message or label the old site did not take in this time is not worth telling any more.
const COPY_KEEP_MS: i64 = 86_400_000;
static COPIED_AT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// Tells Convex one thing. Err only when it did not answer: what it refuses would be refused again, so it counts as told.
async fn tell_old_site(http: &reqwest::Client, base: &str, path: &str, args: Value) -> Result<(), String> {
    if let Err(no) = ask(http, base, "mutation", path, args).await? {
        tracing::info!(path, reason = %no, "the old site did not take a copy");
    }
    Ok(())
}

/// One round of the copy for the old site: messages and labels, changed jobs, changed balances. Ends at the first thing
/// Convex does not answer. What is left are marks on rows and at most a day of messages.
async fn copy_round(http: &reqwest::Client, base: &str, db: &PgPool) -> Result<(), String> {
    let on = copy_on();
    sqlx::query("DELETE FROM al_outbox WHERE ref LIKE 'copy:%' AND (NOT $1 OR created_at < $2)").bind(on).bind(now_ms() - COPY_KEEP_MS).execute(db).await.map_err(se)?;
    // Convex has no row for these, so there is nothing to copy.
    sqlx::query("UPDATE al_jobs SET dirty = false WHERE dirty AND starts_with(id, 'btb_')").execute(db).await.map_err(se)?;
    if !on {
        return Ok(());
    }
    let items: Vec<(String, String, Value)> = sqlx::query_as("SELECT ref, job_id, body FROM al_outbox WHERE ref LIKE 'copy:%' ORDER BY id LIMIT 50").fetch_all(db).await.map_err(se)?;
    for (reference, job, mut body) in items {
        body["ref"] = json!(reference);
        body["id"] = json!(job);
        tell_old_site(http, base, "autoMove:apply", body).await?;
        sqlx::query("DELETE FROM al_outbox WHERE ref = $1").bind(&reference).execute(db).await.map_err(se)?;
    }
    let jobs: Vec<Job> = sqlx::query_as("SELECT * FROM al_jobs WHERE dirty ORDER BY updated_at LIMIT 100").fetch_all(db).await.map_err(se)?;
    for j in jobs.iter().filter(|j| !started_here(&j.id)) {
        tell_old_site(http, base, "autoMove:mirror", json!({ "id": j.id, "row": convex_row(j) })).await?;
        // Changed again meanwhile: it stays marked and goes out with the next round.
        sqlx::query("UPDATE al_jobs SET dirty = false WHERE id = $1 AND updated_at = $2").bind(&j.id).bind(j.updated_at).execute(db).await.map_err(se)?;
    }
    if let Some(db) = crate::btbbal::live() {
        for (address, btb, used, at) in crate::btbbal::changed(db).await? {
            tell_old_site(http, base, "autoMove:mirrorBalance", json!({ "address": address, "balance": btb, "used": used })).await?;
            crate::btbbal::copied(db, &address, at).await?;
        }
    }
    COPIED_AT.store(now_ms(), Relaxed);
    Ok(())
}

/// The job as Convex stores it; null clears a field there.
fn convex_row(j: &Job) -> Value {
    json!({
        "tokenId": j.token_id, "gauge": j.gauge, "intervalMin": j.interval_min, "active": j.active, "status": j.status, "note": j.note,
        "lastInRange": j.last_in_range, "lastCheckedAt": j.last_checked_at, "lastRebalancedAt": j.last_rebalanced_at, "nextCheckAt": j.next_check_at,
        "checks": j.checks, "rebalances": j.rebalances, "compound": j.compound, "compounds": j.compounds, "lastCompoundedAt": j.last_compounded_at,
        "lastRewardClaimAt": j.last_claim_at, "pool": j.pool, "spentBtb": j.spent_btb, "failures": j.failures, "snapshot": j.snapshot, "snapshotStaked": j.snapshot_staked,
    })
}

// ---- the worker ----

fn report(e: String) {
    #[cfg(test)]
    println!("  reported: {e}");
    tracing::warn!(error = %e, "auto management");
    *LAST_ERROR.lock().unwrap_or_else(|p| p.into_inner()) = Some((now_ms(), e));
}

/// Takes or keeps the lock. The connection is the lock: when it breaks, Postgres lets the next server have it.
async fn hold_lock(db: &PgPool, held: &mut Option<sqlx::PgConnection>) -> bool {
    if let Some(c) = held.as_mut() {
        if c.ping().await.is_ok() {
            return true;
        }
        *held = None;
    }
    let Ok(c) = db.acquire().await else { return false };
    let mut c = c.detach();
    let got = sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_lock($1)").bind(LOCK).fetch_one(&mut c).await.unwrap_or(false);
    if got {
        *held = Some(c);
    } else {
        let _ = c.close().await;
    }
    got
}

/// Every 15 seconds: positions that are due are checked, one at a time per chain, so the agent never races itself.
pub fn start(http: reqwest::Client, base: String) {
    // The copy for the old site goes on its own, so a slow or missing Convex never holds up a check or a charge.
    let copier = http.clone();
    tokio::spawn(async move {
        let mut wait = 15;
        loop {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            let Some(db) = live().filter(|_| LEADER.load(Relaxed)) else { continue };
            wait = match copy_round(&copier, &base, db).await {
                Ok(()) => 15,
                Err(e) => {
                    tracing::info!(reason = %e, "the copy for the old site waits");
                    (wait * 2).min(900)
                }
            };
        }
    });
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let mut held = None;
        loop {
            if let (Some(db), Some(_)) = (live(), agent()) {
                let leader = hold_lock(db, &mut held).await;
                LEADER.store(leader, Relaxed);
                if leader {
                    let round = |chain: i64| {
                        let http = http.clone();
                        // Its own task, so a panic in one check is logged and the loop goes on.
                        tokio::spawn(async move {
                            let agent = agent().ok_or("REBALANCE_AGENT_KEY is missing")?;
                            engine::Engine { http, db, agent }.round(chain).await
                        })
                    };
                    let (a, b) = tokio::join!(round(8453), round(4663));
                    for r in [a, b] {
                        if let Err(e) = r.unwrap_or_else(|e| Err(format!("a check stopped: {e}"))) {
                            report(e);
                        }
                    }
                    if let Err(e) = sync(db).await {
                        report(e);
                    }
                }
            } else {
                held = None;
                LEADER.store(false, Relaxed);
            }
            tokio::time::sleep(Duration::from_secs(15)).await;
        }
    });
}

// ---- reads for the API ----

/// A wallet's jobs in the shape Convex answered them, or None while they still live there.
pub async fn jobs_of(address: &str) -> Option<Vec<Value>> {
    let rows: Vec<Job> = sqlx::query_as("SELECT * FROM al_jobs WHERE address = $1 AND status <> 'stopped' ORDER BY created_at").bind(address.to_lowercase()).fetch_all(live()?).await.map_err(|e| report(se(e))).ok()?;
    Some(rows.iter().map(|j| {
        let mut v = convex_row(j);
        for (k, x) in [("id", json!(j.id)), ("chainId", json!(j.chain)), ("wallet", json!(j.wallet)), ("positionManager", json!(j.pm)), ("label", json!(j.label)), ("rebalanceBtb", json!(plan::action_btb(j.chain))), ("valueUsd", json!(j.value_usd))] {
            v[k] = x;
        }
        if !j.active {
            v["nextCheckAt"] = Value::Null;
        }
        v
    }).collect())
}

/// (free actions left, BTB balance) of an owner. The first two are not used any more.
pub async fn balance_of(_: &reqwest::Client, _: &str, address: &str) -> Option<(i64, f64)> {
    balance(&address.to_lowercase()).await.ok()
}

/// For /health.
pub async fn health() -> Value {
    let Some(db) = DB.get() else { return json!({ "database": false }) };
    let counts: (i64, i64, i64) = sqlx::query_as("SELECT count(*) FILTER (WHERE active), count(*) FILTER (WHERE active AND next_check_at < $1), count(*) FILTER (WHERE status = 'paused') FROM al_jobs")
        .bind(now_ms() - 20 * 60_000).fetch_one(db).await.unwrap_or_default();
    let sent: Vec<(i64, String, String, i64)> = sqlx::query_as("SELECT chain, kind, tx_hash, created_at FROM al_txs WHERE state = 'sent' ORDER BY id LIMIT 4").fetch_all(db).await.unwrap_or_default();
    let (waiting, copies): (i64, i64) = sqlx::query_as("SELECT count(*) FILTER (WHERE ref NOT LIKE 'copy:%'), count(*) FILTER (WHERE ref LIKE 'copy:%') FROM al_outbox").fetch_one(db).await.unwrap_or_default();
    let error = LAST_ERROR.lock().unwrap_or_else(|p| p.into_inner()).clone();
    json!({
        "live": live().is_some(), "agentKey": agent().is_some(), "running": LEADER.load(Relaxed), "active": counts.0, "overdue": counts.1, "paused": counts.2,
        "inFlight": sent.iter().map(|(c, k, h, at)| json!({ "chainId": c, "kind": k, "tx": h, "minutes": (now_ms() - at) / 60_000 })).collect::<Vec<_>>(),
        "undelivered": waiting, "oldSiteCopy": { "on": copy_on(), "waiting": copies, "lastAt": Some(COPIED_AT.load(Relaxed)).filter(|t| *t > 0) }, "lastError": error.map(|(at, m)| json!({ "at": at, "message": m })),
    })
}

// ---- changes ----

/// An owner's change: {active?, intervalMin?, compound?, gauge?, stop?}. The caller has proven who the owner is.
/// `at` is when it was made, so a late "pause" never undoes a newer "resume".
async fn change(db: &PgPool, id: &str, c: &Value, at: i64) -> Result<(), String> {
    let mut tx = db.begin().await.map_err(se)?;
    change_in(&mut tx, id, c, at).await?;
    tx.commit().await.map_err(se)
}

async fn change_in(tx: &mut sqlx::PgConnection, id: &str, c: &Value, at: i64) -> Result<(), String> {
    let j: Job = sqlx::query_as("SELECT * FROM al_jobs WHERE id = $1 FOR UPDATE").bind(id).fetch_optional(&mut *tx).await.map_err(se)?.ok_or("Not found.")?;
    let now = now_ms();
    if let Some(min) = c["intervalMin"].as_f64().map(|m| m as i64) {
        if !plan::INTERVALS.contains(&min) {
            return Err("Pick one of the listed intervals.".into());
        }
        let next = (j.last_checked_at.unwrap_or(now) + min * 60_000).max(now + 5_000);
        sqlx::query("UPDATE al_jobs SET interval_min = $2, next_check_at = CASE WHEN active THEN $3 ELSE next_check_at END WHERE id = $1").bind(id).bind(min).bind(next).execute(&mut *tx).await.map_err(se)?;
    }
    if let Some(on) = c["compound"].as_bool() {
        sqlx::query("UPDATE al_jobs SET compound = $2 WHERE id = $1").bind(id).bind(on).execute(&mut *tx).await.map_err(se)?;
    }
    if let Some(g) = c.get("gauge") {
        let g = g.as_str().map(str::to_lowercase);
        if g.as_deref().is_some_and(|g| !crate::launchpads::is_addr(g)) {
            return Err("Invalid gauge.".into());
        }
        sqlx::query("UPDATE al_jobs SET gauge = $2 WHERE id = $1").bind(id).bind(g).execute(&mut *tx).await.map_err(se)?;
    }
    let stop = c["stop"].as_bool() == Some(true);
    if let Some(on) = c["active"].as_bool().or(stop.then_some(false)) {
        let status = if stop { "stopped" } else if on { "watching" } else { "paused" };
        sqlx::query("UPDATE al_jobs SET active = $2, status = $3, note = NULL, failures = 0, gone = 0, next_check_at = $4, retry_next = false, active_at = $5 WHERE id = $1 AND active_at <= $5")
            .bind(id).bind(on).bind(status).bind(now + 5_000).bind(at).execute(&mut *tx).await.map_err(se)?;
    }
    sqlx::query("UPDATE al_jobs SET dirty = true, updated_at = $2 WHERE id = $1").bind(id).bind(now).execute(&mut *tx).await.map_err(se)?;
    Ok(())
}

// ---- jobs started on this site ----

/// Whether a job was started on the new site. Convex has no row for it, so nothing about it goes there.
pub(crate) fn started_here(id: &str) -> bool {
    id.starts_with("btb_")
}

/// A position to look after. Every fact was read from the chain (src/autostart.rs).
#[derive(Clone, Debug)]
pub(crate) struct Start {
    pub address: String,
    pub wallet: String,
    pub chain: i64,
    pub pm: String,
    pub token: String,
    pub label: String,
    pub gauge: Option<String>,
    pub every: i64,
    pub compound: bool,
}

/// How the owner was proven.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Proof {
    /// Signed in with the wallet: may change a job that exists.
    Signed,
    /// Their own transaction moved the position in, at this time (ms). It starts a job, or turns one on that stopped
    /// before it, and never touches one that runs: an old transaction is public and anybody could send it again.
    Moved(i64),
}

const BUSY: &str = "A rebalance just ran in this BTB smart wallet. Try again in a few minutes.";

/// One start at a time for a position, until the end of the caller's step.
async fn hold_position(c: &mut sqlx::PgConnection, address: &str, chain: i64, pm: &str, token: &str) -> Result<(), String> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))").bind(format!("al:{address}:{chain}:{pm}:{token}").to_lowercase()).execute(c).await.map(|_| ()).map_err(se)
}

/// The job of a position, running or not; the running one first.
async fn job_at(c: &mut sqlx::PgConnection, address: &str, chain: i64, pm: &str, token: &str) -> Result<Option<Job>, String> {
    sqlx::query_as("SELECT * FROM al_jobs WHERE address = $1 AND chain = $2 AND pm = $3 AND token_id = $4 ORDER BY active DESC, status <> 'stopped' DESC, updated_at DESC LIMIT 1 FOR UPDATE")
        .bind(address.to_lowercase()).bind(chain).bind(pm.to_lowercase()).bind(token).fetch_optional(c).await.map_err(se)
}

/// Starts looking after a position, or takes up its earlier job again: one job per position, however often it is asked.
/// Returns the job's id.
pub(crate) async fn begin(s: &Start, proof: Proof) -> Result<String, String> {
    begin_on(live().ok_or("Auto rebalance is not reachable right now. Try again in a few minutes.")?, s, proof).await
}

async fn begin_on(db: &PgPool, s: &Start, proof: Proof) -> Result<String, String> {
    if !plan::INTERVALS.contains(&s.every) {
        return Err("Pick one of the listed intervals.".into());
    }
    let mut tx = db.begin().await.map_err(se)?;
    hold_position(&mut tx, &s.address, s.chain, &s.pm, &s.token).await?;
    let now = now_ms();
    let old = job_at(&mut tx, &s.address, s.chain, &s.pm, &s.token).await?;
    let id = match old {
        Some(j) => {
            if let Proof::Moved(moved) = proof {
                if j.active {
                    return Ok(j.id);
                }
                let set: i64 = sqlx::query_scalar("SELECT CASE WHEN active_at > 0 THEN active_at ELSE updated_at END FROM al_jobs WHERE id = $1").bind(&j.id).fetch_one(&mut *tx).await.map_err(se)?;
                if moved <= set {
                    return Err("This position has a job that is off. Sign in to turn it on.".into());
                }
            }
            sqlx::query("UPDATE al_jobs SET wallet = $2, label = $3 WHERE id = $1").bind(&j.id).bind(s.wallet.to_lowercase()).bind(&s.label).execute(&mut *tx).await.map_err(se)?;
            change_in(&mut tx, &j.id, &json!({ "active": true, "intervalMin": s.every, "compound": s.compound, "gauge": s.gauge }), now).await?;
            j.id
        }
        None => {
            // A rebalance mints the new position a moment before its job follows: it must not get a second job then.
            let busy: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM al_jobs j WHERE j.wallet = $1 AND j.chain = $2 AND (j.last_rebalanced_at > $3
                    OR EXISTS (SELECT 1 FROM al_txs t WHERE t.job_id = j.id AND t.state = 'sent' AND t.kind = 'rebalance')))")
                .bind(s.wallet.to_lowercase()).bind(s.chain).bind(now - 180_000).fetch_one(&mut *tx).await.map_err(se)?;
            if busy {
                return Err(BUSY.into());
            }
            // The same id for the same position, so even two rows of one position cannot be written.
            let id = format!("btb_{}", alloy_primitives::hex::encode(&crate::launchpads::keccak(format!("{}:{}:{}:{}", s.address, s.chain, s.pm, s.token).to_lowercase().as_bytes())[..12]));
            let row = json!({
                "_id": id, "address": s.address, "wallet": s.wallet, "chainId": s.chain, "positionManager": s.pm, "tokenId": s.token, "label": s.label, "gauge": s.gauge, "intervalMin": s.every,
                "compound": s.compound, "active": true, "status": "watching", "nextCheckAt": now + 5_000, "createdAt": now,
            });
            if !insert(&mut tx, &row).await? {
                // That job moved on to another position; this one is back under its old number, which cannot happen on chain.
                return Err("This position was managed before and cannot be started again here.".into());
            }
            sqlx::query("UPDATE al_jobs SET active_at = $2 WHERE id = $1").bind(&id).bind(now).execute(&mut *tx).await.map_err(se)?;
            id
        }
    };
    tx.commit().await.map_err(se)?;
    Ok(id)
}

/// Where a job's position should be: (owner, wallet, chain, position manager, position id, when it was turned on).
pub(crate) async fn place_of(id: &str) -> Result<Option<(String, String, i64, String, String, i64)>, String> {
    sqlx::query_as("SELECT address, wallet, chain, pm, token_id, active_at FROM al_jobs WHERE id = $1 AND status <> 'stopped'").bind(id).fetch_optional(live().ok_or("not live yet")?).await.map_err(se)
}

/// Ends the job of a position seen back in its owner's own wallet. Not when it follows another position by now, or was
/// started in the last minute: what was seen may be from before that.
pub(crate) async fn taken_out(id: &str, token: &str) -> Result<bool, String> {
    taken_out_on(live().ok_or("not live yet")?, id, token).await
}

async fn taken_out_on(db: &PgPool, id: &str, token: &str) -> Result<bool, String> {
    let mut tx = db.begin().await.map_err(se)?;
    let now = now_ms();
    let there: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM al_jobs WHERE id = $1 AND token_id = $2 AND active_at < $3 AND status <> 'stopped')").bind(id).bind(token).bind(now - 60_000).fetch_one(&mut *tx).await.map_err(se)?;
    if there {
        change_in(&mut tx, id, &json!({ "stop": true }), now).await?;
        tx.commit().await.map_err(se)?;
    }
    Ok(there)
}

/// The job behind an id of the old site: its own row, or a job started here that the old site started as well.
async fn known_as(db: &PgPool, id: &str) -> Result<String, String> {
    let found: Option<String> = sqlx::query_scalar("SELECT id FROM al_jobs WHERE id = $1 OR convex_id = $1 ORDER BY id = $1 DESC LIMIT 1").bind(id).fetch_optional(db).await.map_err(se)?;
    Ok(found.unwrap_or_else(|| id.to_string()))
}

/// The owner changes one of their jobs, signed in on this site: {active?, every? (minutes), compound?}.
pub async fn owner_change(address: &str, id: &str, body: &Value) -> Result<Value, String> {
    owner_change_on(live().ok_or("Auto rebalance is not reachable right now. Try again in a few minutes.")?, address, id, body).await?;
    Ok(json!({ "ok": true, "position": jobs_of(address).await.unwrap_or_default().into_iter().find(|j| j["id"] == id) }))
}

async fn owner_change_on(db: &PgPool, address: &str, id: &str, body: &Value) -> Result<(), String> {
    let owner: Option<String> = sqlx::query_scalar("SELECT address FROM al_jobs WHERE id = $1 AND status <> 'stopped'").bind(id).fetch_optional(db).await.map_err(se)?;
    if owner.is_none_or(|o| !o.eq_ignore_ascii_case(address)) {
        return Err("Not found.".into());
    }
    let mut c = json!({});
    for (from, to) in [("active", "active"), ("every", "intervalMin"), ("compound", "compound")] {
        if !body[from].is_null() {
            c[to] = body[from].clone();
        }
    }
    if c.as_object().is_none_or(|m| m.is_empty()) {
        return Err("Send active (true or false), every (minutes: 5, 15, 30, 60, 240 or 1440) or compound (true or false).".into());
    }
    change(db, id, &c, now_ms()).await
}

/// What Convex passes on after the move (convex/autoMove.ts, with the shared secret): a job started, changed or to be
/// looked at now, and a balance that was topped up.
pub async fn command(v: &Value) -> Result<Value, String> {
    command_on(live().ok_or("not live yet")?, v).await
}

async fn command_on(db: &PgPool, v: &Value) -> Result<Value, String> {
    let id = v["id"].as_str().unwrap_or("");
    match v["kind"].as_str() {
        Some("start") => {
            let row = &v["row"];
            let theirs = row["_id"].as_str().unwrap_or("");
            let text = |k: &str| row[k].as_str().unwrap_or("").to_lowercase();
            let (address, chain, pm, token) = (text("address"), row["chainId"].as_f64().unwrap_or(0.0) as i64, text("positionManager"), text("tokenId"));
            let mut tx = db.begin().await.map_err(se)?;
            hold_position(&mut tx, &address, chain, &pm, &token).await?;
            let named: Option<String> = sqlx::query_scalar("SELECT id FROM al_jobs WHERE id = $1 OR convex_id = $1 ORDER BY id = $1 DESC LIMIT 1").bind(theirs).fetch_optional(&mut *tx).await.map_err(se)?;
            let have = match named {
                Some(id) => Some(id),
                // Started here before: the same job, known by both ids from now on, never a second one.
                None => match job_at(&mut tx, &address, chain, &pm, &token).await? {
                    Some(j) => {
                        sqlx::query("UPDATE al_jobs SET convex_id = $2 WHERE id = $1").bind(&j.id).bind(theirs).execute(&mut *tx).await.map_err(se)?;
                        Some(j.id)
                    }
                    None => None,
                },
            };
            match have {
                Some(id) => {
                    let at = v["at"].as_f64().unwrap_or(0.0) as i64;
                    let c = json!({ "active": true, "intervalMin": row["intervalMin"], "compound": row["compound"].as_bool().unwrap_or(false), "gauge": row["gauge"] });
                    change_in(&mut tx, &id, &c, at).await?;
                }
                None => {
                    insert(&mut tx, row).await?;
                }
            }
            tx.commit().await.map_err(se)?;
        }
        Some("change") => change(db, &known_as(db, id).await?, &v["change"], v["at"].as_f64().unwrap_or(0.0) as i64).await?,
        // Not charged, and at most once a minute: anyone may ask for a look.
        Some("sync") => {
            sqlx::query("UPDATE al_jobs SET next_check_at = $2, retry_next = true WHERE id = $1 AND active AND coalesce(last_checked_at, 0) < $2 - 60000 AND next_check_at > $2").bind(known_as(db, id).await?).bind(now_ms()).execute(db).await.map_err(se)?;
        }
        Some("wake") => wake(v["address"].as_str().unwrap_or("")).await,
        // A payment or grant the old site counted.
        Some("credit") => {
            let db = crate::btbbal::live().ok_or("balances not live yet")?;
            crate::btbbal::credit(db, v["ref"].as_str().ok_or("no ref")?, v["address"].as_str().unwrap_or(""), v["btb"].as_f64().unwrap_or(0.0), v["source"].as_str().unwrap_or("tx"), Value::Null).await?;
        }
        _ => return Err("unknown command".into()),
    }
    Ok(json!({ "ok": true }))
}

/// A balance was topped up: positions that waited for BTB are checked now.
pub async fn wake(address: &str) {
    let Some(db) = live() else { return };
    if let Err(e) = sqlx::query("UPDATE al_jobs SET next_check_at = $2 WHERE address = $1 AND active AND status = 'short' AND next_check_at > $2").bind(address.to_lowercase()).bind(now_ms()).execute(db).await {
        report(se(e));
    }
}

/// Copies the balances from Convex (src/btbbal.rs) and takes charges here from then on.
pub async fn import_balances(http: &reqwest::Client, base: &str, db: &PgPool) -> Result<Value, String> {
    if live().is_none() {
        return Err("Auto management has to live here first.".into());
    }
    crate::btbbal::load(db, &convex(http, base, "query", "autoMove:balances", json!({})).await?).await
}

/// Adds a job from Convex's row. False when it is already here.
async fn insert(c: &mut sqlx::PgConnection, r: &Value) -> Result<bool, String> {
    let s = |k: &str| r[k].as_str().map(str::to_lowercase);
    let n = |k: &str| r[k].as_f64().map(|x| x as i64);
    let need = |k: &str| s(k).ok_or(format!("a job without {k}"));
    let id = r["_id"].as_str().ok_or("a job without id")?;
    let (chain, pm, token) = (n("chainId").ok_or("a job without chain")?, need("positionManager")?, need("tokenId")?);
    if token.parse::<u128>().is_err() {
        return Err(format!("job {id}: bad position id"));
    }
    let done = sqlx::query("INSERT INTO al_jobs (id, address, wallet, chain, pm, token_id, label, gauge, interval_min, active, status, note, last_in_range, last_checked_at, last_rebalanced_at,
            last_compounded_at, last_claim_at, next_check_at, retry_next, compound, checks, rebalances, compounds, spent_btb, failures, pool, snapshot, snapshot_staked, created_at, updated_at)
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23,$24,$25,$26,$27,$28,$29,$30) ON CONFLICT (id) DO NOTHING")
        .bind(id).bind(need("address")?).bind(need("wallet")?).bind(chain).bind(pm).bind(token).bind(r["label"].as_str().unwrap_or("Position")).bind(s("gauge"))
        .bind(n("intervalMin").unwrap_or(60)).bind(r["active"].as_bool().unwrap_or(false)).bind(r["status"].as_str().unwrap_or("paused")).bind(r["note"].as_str()).bind(r["lastInRange"].as_bool())
        .bind(n("lastCheckedAt")).bind(n("lastRebalancedAt")).bind(n("lastCompoundedAt")).bind(n("lastRewardClaimAt")).bind(n("nextCheckAt").unwrap_or(0)).bind(r["retryNext"].as_bool().unwrap_or(false))
        .bind(r["compound"].as_bool().unwrap_or(false)).bind(n("checks").unwrap_or(0)).bind(n("rebalances").unwrap_or(0)).bind(n("compounds").unwrap_or(0)).bind(r["spentBtb"].as_f64().unwrap_or(0.0))
        .bind(n("failures").unwrap_or(0)).bind(s("pool")).bind(r["snapshot"].as_str()).bind(r["snapshotStaked"].as_bool().unwrap_or(false)).bind(n("createdAt").unwrap_or(0)).bind(now_ms())
        .execute(c).await.map_err(se)?;
    Ok(done.rows_affected() == 1)
}

/// Copies every job from Convex and turns this module on. Refuses until Convex has stopped, and without the agent's key,
/// so a position is always looked after by exactly one side.
pub async fn import(http: &reqwest::Client, base: &str, secret: &str) -> Result<Value, String> {
    let db = DB.get().ok_or("no database")?;
    if live().is_some() {
        return Err("Auto management already runs here.".into());
    }
    if agent().is_none() {
        return Err("Set REBALANCE_AGENT_KEY (the agent's key, the same value as in Convex) first.".into());
    }
    let s = convex(http, base, "query", "autoMove:state", json!({})).await?;
    if s["moved"] != true {
        return Err("Set AUTO_LP_MOVED=1 in Convex first, so it stops acting on these positions.".into());
    }
    if s["busyUntil"].as_f64().unwrap_or(0.0) as i64 > now_ms() {
        return Err("Convex is finishing a transaction. Try again in a few minutes.".into());
    }
    let rows = crate::rewards::convex_all(http, base, secret, "autoRebalances").await?;
    load(db, &rows).await
}

async fn load(db: &PgPool, rows: &[Value]) -> Result<Value, String> {
    let mut tx = db.begin().await.map_err(se)?;
    let mut active = 0;
    for r in rows {
        insert(&mut tx, r).await?;
        active += (r["active"] == true) as i64;
    }
    sqlx::query("INSERT INTO al_meta (key, value) VALUES ('live', 'true'), ('imported', $1) ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value").bind(json!({ "at": now_ms(), "jobs": rows.len() })).execute(&mut *tx).await.map_err(se)?;
    tx.commit().await.map_err(se)?;
    LIVE.store(true, Relaxed);
    Ok(json!({ "ok": true, "jobs": rows.len(), "active": active }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WALLET: &str = "0x1111111111111111111111111111111111111111";

    fn row(id: &str, token: &str) -> Value {
        json!({ "_id": id, "address": "0xAAaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "wallet": WALLET, "chainId": 8453.0, "positionManager": plan::AERO_PM, "tokenId": token,
            "label": "WETH / USDC on Base", "gauge": "0x46A9dca72d78366571be583aa69c1dc16e6889fb", "intervalMin": 60.0, "active": true, "status": "watching", "nextCheckAt": 5.0,
            "checks": 3.0, "rebalances": 1.0, "spentBtb": 2.0, "failures": 0.0, "createdAt": 1.0 })
    }

    /// Real Postgres, an empty database: AUTOLP_TEST_DB=postgres://... cargo test a_job_moves -- --ignored
    #[tokio::test]
    #[ignore]
    async fn a_job_moves_once_and_is_charged_once() {
        let db = PgPool::connect(&std::env::var("AUTOLP_TEST_DB").unwrap()).await.unwrap();
        init(&Some(db.clone())).await;
        assert!(jobs_of("0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").await.is_none(), "Convex answers until the import");
        assert_eq!(load(&db, &[row("a", "7"), row("b", "8")]).await.unwrap()["active"], 2);
        let job = |id: &'static str| { let db = db.clone(); async move { sqlx::query_as::<_, Job>("SELECT * FROM al_jobs WHERE id = $1").bind(id).fetch_one(&db).await.unwrap() } };
        let waiting = || async { sqlx::query_as::<_, (String, Value)>("SELECT ref, body FROM al_outbox ORDER BY id").fetch_all(&db).await.unwrap() };
        assert_eq!(jobs_of("0xAAAAaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").await.unwrap().len(), 2);

        // A mined rebalance: the job follows the new position, and one charge waits, however often the receipt is seen.
        let pad = |x: &str| format!("0x{:0>64}", x.trim_start_matches("0x"));
        let t = format!("0x{}", alloy_primitives::hex::encode(crate::launchpads::keccak(b"Transfer(address,address,uint256)")));
        let receipt = json!({ "status": "0x1", "logs": [{ "address": plan::AERO_PM, "topics": [t, pad("0"), pad(WALLET), pad("9c4")], "data": "0x" }] });
        let sent = |hash: &'static str, kind: &'static str, meta: Value| { let db = db.clone(); async move {
            sqlx::query_scalar::<_, i64>("INSERT INTO al_txs (job_id, chain, kind, nonce, tx_hash, raw_tx, meta, state, created_at, last_sent_at) VALUES ('a', 8453, $2, 1, $1, '0x', $3, 'sent', 1, 1) RETURNING id").bind(hash).bind(kind).bind(meta).fetch_one(&db).await.unwrap()
        } };
        let id = sent("0xh1", "rebalance", json!({ "staked": true })).await;
        for _ in 0..2 {
            assert!(engine::record(&db, id, &receipt).await.unwrap());
        }
        let j = job("a").await;
        assert_eq!((j.token_id.as_str(), j.rebalances, j.gauge.is_some()), ("2500", 2, true));
        let w = waiting().await;
        assert_eq!((w.len(), w[0].0.as_str(), &w[0].1["carry"]["to"], &w[0].1["charge"]["cost"]), (1, "tx:0xh1", &json!("2500"), &json!(3333)));

        // An owner who cannot pay is paused. The item is gone with its charge (a_charge_is_taken_here_once).
        let mut tx = db.begin().await.unwrap();
        sqlx::query("DELETE FROM al_outbox").execute(&mut *tx).await.unwrap();
        settle(&mut tx, "a", false, 10.0).await.unwrap();
        tx.commit().await.unwrap();
        let j = job("a").await;
        assert_eq!((j.spent_btb, j.active, j.status.as_str()), (12.0, false, "paused"));
        assert!(waiting().await.is_empty());

        // A reverted one changes nothing. A stake back clears its marker.
        let id = sent("0xh2", "rebalance", json!({ "staked": true })).await;
        assert!(!engine::record(&db, id, &json!({ "status": "0x0", "logs": [] })).await.unwrap());
        assert_eq!((job("a").await.rebalances, waiting().await.len()), (2, 0));
        sqlx::query("UPDATE al_jobs SET restake = '0xg' WHERE id = 'a'").execute(&db).await.unwrap();
        let id = sent("0xh3", "stake", json!({})).await;
        engine::record(&db, id, &json!({ "status": "0x1", "logs": [] })).await.unwrap();
        assert!(job("a").await.restake.is_none());

        // The owner's changes: only theirs, only listed intervals, and a late pause does not undo a newer resume.
        assert!(owner_change(WALLET, "a", &json!({ "active": true })).await.is_err());
        let me = "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        assert!(owner_change(me, "a", &json!({ "every": 7 })).await.is_err());
        assert!(owner_change(me, "a", &json!({})).await.is_err());
        owner_change(me, "a", &json!({ "active": true, "every": 1440, "compound": true })).await.unwrap();
        command(&json!({ "kind": "change", "id": "a", "at": 5.0, "change": { "active": false } })).await.unwrap();
        let j = job("a").await;
        assert_eq!((j.active, j.interval_min, j.compound), (true, 1440, true));
        command(&json!({ "kind": "change", "id": "b", "at": now_ms() as f64, "change": { "stop": true } })).await.unwrap();
        assert_eq!(job("b").await.status, "stopped");
        command(&json!({ "kind": "start", "at": now_ms() as f64, "row": row("b", "8") })).await.unwrap();
        command(&json!({ "kind": "start", "at": now_ms() as f64, "row": row("c", "9") })).await.unwrap();
        assert!(job("b").await.active && job("c").await.active);

        // One server at a time.
        let (mut one, mut two) = (None, None);
        assert!(hold_lock(&db, &mut one).await && !hold_lock(&db, &mut two).await && hold_lock(&db, &mut one).await);
        drop(one);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(hold_lock(&db, &mut two).await);
    }

    const ME: &str = "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    /// Balances, rewards, messages and these jobs on an empty test database.
    async fn all_here(rows: &[Value]) -> PgPool {
        let db = PgPool::connect(&std::env::var("AUTOLP_TEST_DB").unwrap()).await.unwrap();
        crate::rewards::init(&Some(db.clone())).await;
        sqlx::query("INSERT INTO rw_meta VALUES ('live', 'true')").execute(&db).await.unwrap();
        crate::rewards::init(&Some(db.clone())).await;
        crate::btbbal::init(&Some(db.clone())).await;
        crate::inbox::init(&Some(db.clone())).await;
        init(&Some(db.clone())).await;
        load(&db, rows).await.unwrap();
        crate::btbbal::load(&db, &crate::btbbal::tests::export()).await.unwrap();
        db
    }

    fn act(from: &str, to: &str) -> Value {
        json!({ "charge": { "kind": "action", "cost": 3333 }, "event": { "title": "Rebalanced", "message": "Moved. {paid}" }, "carry": { "from": from, "to": to }, "xp": true })
    }

    async fn count(db: &PgPool, table: &'static str) -> i64 {
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}"))).fetch_one(db).await.unwrap()
    }

    /// A stand-in for Convex: refuses ids it does not know the way v.id does, and keeps what it was sent.
    async fn stand_in() -> (String, std::sync::Arc<Mutex<Vec<Value>>>) {
        let seen: std::sync::Arc<Mutex<Vec<Value>>> = Default::default();
        let s = seen.clone();
        let answer = move |body: axum::body::Bytes| {
            let s = s.clone();
            async move {
                let v: Value = serde_json::from_slice(&body).unwrap();
                let bad = v["args"]["id"].as_str().is_some_and(|i| i.starts_with("btb_") || i == "refused");
                s.lock().unwrap().push(v);
                axum::Json(if bad { json!({ "status": "error", "errorMessage": "ArgumentValidationError" }) } else { json!({ "status": "success", "value": null }) })
            }
        };
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, axum::Router::new().route("/api/{kind}", axum::routing::post(answer))).await.unwrap() });
        (base, seen)
    }

    /// Real Postgres, an empty database: AUTOLP_TEST_DB=postgres://... cargo test a_charge_is_taken_here -- --ignored
    #[tokio::test]
    #[ignore = "needs an empty Postgres"]
    async fn a_charge_is_taken_here_once() {
        let db = all_here(&[row("a", "7")]).await;
        // No Convex and no secret for it: nothing of a charge needs them.
        sqlx::query("INSERT INTO pos_labels VALUES ($1, 8453, $2, '7', '76.84 when invested', 1)").bind(ME).bind(plan::AERO_PM).execute(&db).await.unwrap();
        for (r, body, paid) in [("tx:1", act("7", "8"), true), ("tx:2", act("8", "9"), true), ("tx:2", act("8", "9"), true), ("tx:3", act("9", "10"), false)] {
            outbox(&mut db.acquire().await.unwrap(), "a", r, body).await.unwrap();
            assert_eq!(deliver(&db, r).await.unwrap(), paid, "{r}");
            // Asked for again after it was done: nothing happens.
            assert!(deliver(&db, r).await.unwrap());
        }
        let said: Vec<(String, String, String)> = sqlx::query_as("SELECT ref, label, message FROM inbox_msgs WHERE address = $1 ORDER BY ref").bind(ME).fetch_all(&db).await.unwrap();
        assert_eq!(said.iter().map(|m| (m.0.as_str(), m.2.as_str())).collect::<Vec<_>>(), [("tx:1", "Moved. Free (0 free actions left)."), ("tx:2", "Moved. 3,333 BTB used."), ("tx:3", "Moved. Your BTB balance ran out. Top up to resume.")]);
        assert_eq!(said[0].1, "WETH / USDC on Base");
        let j: Job = sqlx::query_as("SELECT * FROM al_jobs WHERE id = 'a'").fetch_one(&db).await.unwrap();
        assert_eq!((j.spent_btb, j.active, j.status.as_str()), (2.0 + 3333.0 * 2.0, false, "paused"));
        assert_eq!(balance(&j.address).await.unwrap(), (0, 67.5));
        // The label followed the position, XP came once per move, and nothing waits.
        assert_eq!(sqlx::query_as::<_, (String, String)>("SELECT token_id, label FROM pos_labels").fetch_all(&db).await.unwrap(), [("10".to_string(), "76.84 when invested".to_string())]);
        assert_eq!(sqlx::query_as::<_, (i64, f64)>("SELECT count(*), sum(xp) FROM rw_log").fetch_one(&db).await.unwrap(), (3, 300.0));
        assert_eq!(count(&db, "al_outbox").await, 0);

        // A step that breaks half way takes nothing and says nothing; the item stays, and the next one is not held up.
        sqlx::query("ALTER TABLE inbox_msgs ADD CONSTRAINT broken CHECK (ref <> 'tx:4')").execute(&db).await.unwrap();
        crate::btbbal::credit(&db, "pay:1:0x8", ME, 9999.0, "payment", Value::Null).await.unwrap();
        for r in ["tx:4", "tx:5"] {
            outbox(&mut db.acquire().await.unwrap(), "a", r, act("0", "0")).await.unwrap();
        }
        assert!(sync(&db).await.is_err());
        assert_eq!(balance(ME).await.unwrap(), (0, 67.5 + 9999.0 - 3333.0));
        assert_eq!(sqlx::query_scalar::<_, String>("SELECT ref FROM al_outbox").fetch_all(&db).await.unwrap(), ["tx:4"]);
        sqlx::query("ALTER TABLE inbox_msgs DROP CONSTRAINT broken").execute(&db).await.unwrap();
        sync(&db).await.unwrap();
        assert_eq!((balance(ME).await.unwrap(), count(&db, "al_outbox").await, count(&db, "inbox_msgs").await, count(&db, "rw_log").await), ((0, 67.5 + 3333.0), 0, 5, 5));
        // More items that keep failing than one page holds do not hide the good one behind them.
        for i in 0..60 {
            outbox(&mut db.acquire().await.unwrap(), "nobody", &format!("bad:{i}"), json!({ "charge": { "kind": "check", "cost": 1 } })).await.unwrap();
        }
        outbox(&mut db.acquire().await.unwrap(), "a", "tell:last", json!({ "event": { "title": "T", "message": "M" } })).await.unwrap();
        assert!(sync(&db).await.is_err());
        assert_eq!((count(&db, "al_outbox").await, count(&db, "inbox_msgs").await), (60, 6));

        // What the old site credits arrives once.
        for _ in 0..2 {
            command(&json!({ "kind": "credit", "ref": "pay:1:0x9", "address": ME, "btb": 100.0, "source": "payment" })).await.unwrap();
        }
        assert_eq!(balance(ME).await.unwrap(), (0, 67.5 + 3333.0 + 100.0));
    }

    /// Real Postgres, an empty database: AUTOLP_TEST_DB=postgres://... cargo test a_position_has_one_job -- --ignored
    #[tokio::test]
    #[ignore = "needs an empty Postgres"]
    async fn a_position_has_one_job() {
        let db = PgPool::connect(&std::env::var("AUTOLP_TEST_DB").unwrap()).await.unwrap();
        init(&Some(db.clone())).await;
        let (me, other) = ("0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
        let st = Start { address: me.into(), wallet: "0xcccccccccccccccccccccccccccccccccccccccc".into(), chain: 8453, pm: plan::AERO_PM.into(), token: "7".into(), label: "A / B on Base".into(), gauge: None, every: 60, compound: true };
        let get = |id: String| { let db = db.clone(); async move { sqlx::query_as::<_, Job>("SELECT * FROM al_jobs WHERE id = $1").bind(id).fetch_one(&db).await.unwrap() } };
        let count = || async { sqlx::query_scalar::<_, i64>("SELECT count(*) FROM al_jobs").fetch_one(&db).await.unwrap() };
        // Ten at once: one job.
        let ids = futures::future::join_all((0..10).map(|i| { let (db, st) = (db.clone(), st.clone()); async move { begin_on(&db, &st, if i % 2 == 0 { Proof::Signed } else { Proof::Moved(now_ms()) }).await.unwrap() } })).await;
        let id = ids[0].clone();
        assert!(started_here(&id) && ids.iter().all(|x| *x == id));
        assert_eq!(count().await, 1);
        // An old transaction leaves a running job as it is; a signed start changes it.
        let slow = Start { every: 1440, compound: false, ..st.clone() };
        assert_eq!(begin_on(&db, &slow, Proof::Moved(now_ms())).await.unwrap(), id);
        assert!(get(id.clone()).await.interval_min == 60);
        begin_on(&db, &slow, Proof::Signed).await.unwrap();
        let j = get(id.clone()).await;
        assert!(j.interval_min == 1440 && !j.compound);
        // Somebody else cannot change it, its owner can.
        assert_eq!(owner_change_on(&db, other, &id, &json!({ "active": false })).await.unwrap_err(), "Not found.");
        assert!(get(id.clone()).await.active);
        owner_change_on(&db, me, &id, &json!({ "active": false })).await.unwrap();
        assert!(!get(id.clone()).await.active);
        // Paused: the move from before the pause does not turn it on, signing does.
        assert!(begin_on(&db, &st, Proof::Moved(now_ms() - 60_000)).await.unwrap_err().contains("Sign in"));
        owner_change_on(&db, me, &id, &json!({ "active": true })).await.unwrap();
        assert!(get(id.clone()).await.active);
        // Taken out: not while it was only just turned on, nor for another position; then it stops, and its owner cannot
        // reach it any more.
        assert!(!taken_out_on(&db, &id, "7").await.unwrap());
        sqlx::query("UPDATE al_jobs SET active_at = active_at - 120000").execute(&db).await.unwrap();
        assert!(!taken_out_on(&db, &id, "8").await.unwrap());
        assert!(taken_out_on(&db, &id, "7").await.unwrap());
        assert_eq!(get(id.clone()).await.status, "stopped");
        assert!(owner_change_on(&db, me, &id, &json!({ "active": true })).await.is_err());
        assert!(!taken_out_on(&db, &id, "7").await.unwrap());
        // Moved in again later: the same job, once more.
        tokio::time::sleep(Duration::from_millis(5)).await;
        assert_eq!(begin_on(&db, &st, Proof::Moved(now_ms())).await.unwrap(), id);
        let j = get(id.clone()).await;
        assert!(j.active && j.status == "watching" && j.interval_min == 60 && count().await == 1);
        // The old site starts and changes the same position under its own id: still one job.
        let mut theirs = row("cvx1", "7");
        for (k, v) in [("address", json!(me)), ("chainId", json!(8453)), ("positionManager", json!(plan::AERO_PM)), ("tokenId", json!("7")), ("intervalMin", json!(30)), ("gauge", Value::Null)] {
            theirs[k] = v;
        }
        for _ in 0..2 {
            command_on(&db, &json!({ "kind": "start", "row": theirs, "at": now_ms() })).await.unwrap();
        }
        assert_eq!((count().await, get(id.clone()).await.interval_min), (1, 30));
        command_on(&db, &json!({ "kind": "change", "id": "cvx1", "change": { "intervalMin": 15 }, "at": now_ms() + 5 })).await.unwrap();
        assert_eq!(get(id.clone()).await.interval_min, 15);
        // A position a rebalance made a moment ago does not get a second job.
        sqlx::query("UPDATE al_jobs SET last_rebalanced_at = $1").bind(now_ms()).execute(&db).await.unwrap();
        assert_eq!(begin_on(&db, &Start { token: "8".into(), ..st.clone() }, Proof::Signed).await.unwrap_err(), BUSY);
        assert_eq!(count().await, 1);
    }

    /// The copy for the old site: there, away, refused, switched off. Real Postgres, an empty database:
    /// AUTOLP_TEST_DB=postgres://... cargo test the_old_site -- --ignored
    #[tokio::test]
    #[ignore = "needs an empty Postgres"]
    async fn the_old_site_is_optional() {
        // Only this test runs in its process (it needs its own database).
        unsafe { std::env::set_var("CONVEX_EXPORT_SECRET", "throwaway-test-value-0") };
        let mut poor = row("btb_1", "20");
        poor["wallet"] = json!("0x2222222222222222222222222222222222222222");
        let db = all_here(&[row("a", "7"), poor, row("refused", "30")]).await;
        let http = reqwest::Client::new();
        let put = |job: &'static str, r: &'static str, body: Value| { let db = db.clone(); async move { outbox(&mut db.acquire().await.unwrap(), job, r, body).await.unwrap() } };

        // Convex on. A job started here comes first, with a charge and a message, then one Convex refuses, then an old one.
        let (base, seen) = stand_in().await;
        crate::btbbal::credit(&db, "pay:1:0x1", ME, 1e6, "payment", Value::Null).await.unwrap();
        sqlx::query("UPDATE al_jobs SET dirty = true").execute(&db).await.unwrap();
        put("btb_1", "tx:new", act("20", "21")).await;
        put("refused", "tx:no", act("30", "31")).await;
        put("a", "tx:old", act("7", "8")).await;
        sync(&db).await.unwrap();
        assert_eq!((count(&db, "inbox_msgs").await, count(&db, "rw_log").await, count(&db, "al_outbox").await), (3, 3, 2), "only the copies wait");
        copy_round(&http, &base, &db).await.unwrap();
        let marks = || async { sqlx::query_scalar::<_, i64>("SELECT (SELECT count(*) FROM al_jobs WHERE dirty) + (SELECT count(*) FROM bal_accounts WHERE dirty)").fetch_one(&db).await.unwrap() };
        assert_eq!((count(&db, "al_outbox").await, marks().await), (0, 0));
        let told: Vec<String> = seen.lock().unwrap().iter().map(|v| format!("{} {}", v["path"].as_str().unwrap(), v["args"]["id"].as_str().unwrap_or("-"))).collect();
        assert!(!told.iter().any(|t| t.contains("btb_")), "{told:?}");
        for want in ["autoMove:apply a", "autoMove:mirror a", "autoMove:apply refused", "autoMove:mirrorBalance -"] {
            assert_eq!(told.iter().filter(|t| *t == want).count(), 1, "{want} in {told:?}");
        }
        {
            let s = seen.lock().unwrap();
            let a = &s.iter().find(|v| v["path"] == "autoMove:apply" && v["args"]["id"] == "a").unwrap()["args"];
            assert!(a["charge"].is_null() && a["xp"].is_null() && a["carry"]["to"] == "8" && a["event"]["message"] == "Moved. 3,333 BTB used.", "{a}");
        }

        // Convex away: a charge, its message and the record of the move are done all the same; only the copy waits.
        let gone = "http://127.0.0.1:9";
        put("a", "tx:away", act("8", "9")).await;
        assert!(deliver(&db, "tx:away").await.unwrap());
        sync(&db).await.unwrap();
        assert!(copy_round(&http, gone, &db).await.is_err());
        let h = health().await;
        assert_eq!((&h["undelivered"], &h["oldSiteCopy"]["waiting"], &h["lastError"], count(&db, "inbox_msgs").await), (&json!(0), &json!(1), &Value::Null, 4));
        // Nothing piles up: a day later it is dropped.
        sqlx::query("UPDATE al_outbox SET created_at = created_at - 86400001").execute(&db).await.unwrap();
        assert!(copy_round(&http, gone, &db).await.is_err());
        assert_eq!(count(&db, "al_outbox").await, 0);

        // Switched off: no copy is kept, also none from before, and nothing is an error.
        put("a", "copy:before", json!({ "event": { "title": "T", "message": "M" } })).await;
        unsafe { std::env::set_var("OLD_SITE_COPY", "off") };
        put("a", "tx:off", act("9", "10")).await;
        sync(&db).await.unwrap();
        copy_round(&http, gone, &db).await.unwrap();
        let h = health().await;
        assert_eq!((count(&db, "al_outbox").await, count(&db, "inbox_msgs").await, &h["oldSiteCopy"]["on"], &h["lastError"]), (0, 5, &json!(false), &Value::Null));
        // On again: what changed meanwhile is still marked and goes out.
        unsafe { std::env::remove_var("OLD_SITE_COPY") };
        copy_round(&http, &base, &db).await.unwrap();
        assert_eq!(marks().await, 0);
    }
}
