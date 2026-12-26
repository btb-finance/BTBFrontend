//! Auto management of liquidity positions (moved from Convex): the BTB agent checks each position on its owner's
//! schedule and, through the owner's own V6 wallet, moves it next to the price when it left its range, compounds fees or
//! staking rewards, and claims rewards.
//!
//! - Jobs, and every transaction the agent signs, live in Postgres. A transaction is stored before it is sent and what
//!   it did is recorded in one step with its receipt, so a restart follows it instead of sending another.
//! - The BTB balance is in src/btbbal.rs once it was imported; until then it is Convex's. A charge is stored here first
//!   (al_outbox) and taken once by its `ref`. Messages for the inbox on btb.finance still go to convex/autoMove.ts.
//! - Convex keeps a copy of every job, so the panel on btb.finance shows and changes the same jobs as before.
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

// ---- Convex: the balance, and its copy of the jobs ----

pub(crate) async fn convex(http: &reqwest::Client, base: &str, kind: &str, path: &str, mut args: Value) -> Result<Value, String> {
    args["secret"] = json!(crate::keys::get("CONVEX_EXPORT_SECRET").ok_or("CONVEX_EXPORT_SECRET is not set")?);
    let r = http.post(format!("{}/api/{kind}", base.trim_end_matches('/'))).json(&json!({ "path": path, "args": args, "format": "json" })).timeout(Duration::from_secs(20)).send().await;
    // An error of the HTTP client is not shown with its request: that holds the secret only in the body, never the URL.
    let v: Value = r.map_err(|e| e.to_string())?.json().await.map_err(|e| e.to_string())?;
    if v["status"] == "success" { Ok(v["value"].clone()) } else { Err(v["errorMessage"].as_str().unwrap_or("Convex did not answer").to_string()) }
}

/// (free actions left, BTB the owner can spend).
async fn balance(http: &reqwest::Client, base: &str, address: &str) -> Result<(i64, f64), String> {
    if let Some(db) = crate::btbbal::live() {
        return crate::btbbal::account(db, address).await;
    }
    let v = convex(http, base, "query", "autoMove:account", json!({ "address": address })).await?;
    Ok((v["freeLeft"].as_f64().ok_or("no balance")? as i64, v["total"].as_f64().ok_or("no balance")?))
}

/// Stores something Convex still has to do for a job: a charge, a message to the owner, XP. `{paid}` in the message
/// becomes what the action cost.
async fn outbox(c: &mut sqlx::PgConnection, job: &str, reference: &str, body: Value) -> Result<(), String> {
    sqlx::query("INSERT INTO al_outbox (ref, job_id, body, created_at) VALUES ($1,$2,$3,$4) ON CONFLICT (ref) DO NOTHING")
        .bind(reference).bind(job).bind(body).bind(now_ms()).execute(c).await.map(|_| ()).map_err(se)
}

/// Delivers one stored item. False when the owner could not pay: the job is paused then.
async fn deliver(http: &reqwest::Client, base: &str, db: &PgPool, reference: &str) -> Result<bool, String> {
    let row: Option<(String, Value)> = sqlx::query_as("SELECT job_id, body FROM al_outbox WHERE ref = $1").bind(reference).fetch_optional(db).await.map_err(se)?;
    let Some((job, mut body)) = row else { return Ok(true) };
    if body["charge"].is_object() && crate::btbbal::live().is_some() {
        return charge_here(db, reference, &job, &body).await;
    }
    // XP goes straight to the weekly rewards once they live here.
    if body["xp"] == true && crate::rewards::live() {
        let j: Option<(String, String)> = sqlx::query_as("SELECT address, label FROM al_jobs WHERE id = $1").bind(&job).fetch_optional(db).await.map_err(se)?;
        if let Some((address, label)) = j {
            crate::rewards::forwarded_award(&json!({ "walletAddress": address, "xp": REBALANCE_XP, "reason": format!("Agent rebalanced {label}"), "fullShare": "rebalance", "key": reference })).await?;
        }
        body["xp"] = json!(false);
    }
    body["ref"] = json!(reference);
    body["id"] = json!(job);
    let r = convex(http, base, "mutation", "autoMove:apply", body).await?;
    delivered(db, reference, &job, r["paid"].as_bool().unwrap_or(true), r["btb"].as_f64().unwrap_or(0.0)).await
}

/// Takes a charge from the balance kept here, in one step with what it changes on the job. The message, the position's
/// tag and XP that came with it go on as an item of their own.
async fn charge_here(db: &PgPool, reference: &str, job: &str, body: &Value) -> Result<bool, String> {
    let mut tx = db.begin().await.map_err(se)?;
    let address: Option<String> = sqlx::query_scalar("SELECT address FROM al_jobs WHERE id = $1").bind(job).fetch_optional(&mut *tx).await.map_err(se)?;
    let action = body["charge"]["kind"] == "action";
    let Some(address) = address else { return Err(format!("a charge for an unknown job {job}")) };
    let c = crate::btbbal::charge(&mut tx, reference, &address, action, body["charge"]["cost"].as_f64().ok_or("a charge without cost")?).await?;
    settle(&mut tx, reference, job, c.paid, c.btb).await?;
    let mut rest = json!({});
    for k in ["carry", "xp"] {
        if !body[k].is_null() {
            rest[k] = body[k].clone();
        }
    }
    if let Some(m) = body["event"]["message"].as_str() {
        let cost = if !action {
            String::new()
        } else if c.btb > 0.0 {
            format!("{} BTB used.", crate::btbbal::grouped(c.btb))
        } else if c.paid {
            format!("Free ({} free action{} left).", c.free_left, if c.free_left == 1 { "" } else { "s" })
        } else {
            "Your BTB balance ran out. Top up to resume.".into()
        };
        rest["event"] = json!({ "title": body["event"]["title"], "message": m.replace("{paid}", &cost) });
    } else if !c.paid && body["broke"].is_object() {
        rest["event"] = body["broke"].clone();
    }
    if rest.as_object().is_some_and(|m| !m.is_empty()) {
        outbox(&mut tx, job, &format!("then:{reference}"), rest).await?;
    }
    tx.commit().await.map_err(se)?;
    Ok(c.paid)
}

async fn delivered(db: &PgPool, reference: &str, job: &str, paid: bool, btb: f64) -> Result<bool, String> {
    let mut tx = db.begin().await.map_err(se)?;
    settle(&mut tx, reference, job, paid, btb).await?;
    tx.commit().await.map_err(se)?;
    Ok(paid)
}

/// What a delivery changes here, once: the item is removed in the same step.
async fn settle(tx: &mut sqlx::PgConnection, reference: &str, job: &str, paid: bool, btb: f64) -> Result<(), String> {
    if sqlx::query("DELETE FROM al_outbox WHERE ref = $1").bind(reference).execute(&mut *tx).await.map_err(se)?.rows_affected() == 1 {
        sqlx::query("UPDATE al_jobs SET spent_btb = spent_btb + $2, active = active AND $3, status = CASE WHEN active AND NOT $3 THEN 'paused' ELSE status END,
                     note = CASE WHEN active AND NOT $3 THEN 'Your BTB balance ran out. Top up to resume.' ELSE note END, dirty = true, updated_at = $4 WHERE id = $1")
            .bind(job).bind(btb).bind(paid).bind(now_ms()).execute(&mut *tx).await.map_err(se)?;
    }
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

/// Delivers what is waiting and copies changed jobs to Convex. Convex being away only delays both.
async fn sync(http: &reqwest::Client, base: &str, db: &PgPool) -> Result<(), String> {
    let refs: Vec<String> = sqlx::query_scalar("SELECT ref FROM al_outbox ORDER BY id LIMIT 50").fetch_all(db).await.map_err(se)?;
    let mut failed = None;
    for r in &refs {
        if let Err(e) = deliver(http, base, db, r).await {
            failed = Some(e);
        }
    }
    let jobs: Vec<Job> = sqlx::query_as("SELECT * FROM al_jobs WHERE dirty ORDER BY updated_at LIMIT 100").fetch_all(db).await.map_err(se)?;
    for j in &jobs {
        match convex(http, base, "mutation", "autoMove:mirror", json!({ "id": j.id, "row": convex_row(j) })).await {
            // Changed again meanwhile: it stays marked and goes out with the next round.
            Ok(_) => { sqlx::query("UPDATE al_jobs SET dirty = false WHERE id = $1 AND updated_at = $2").bind(&j.id).bind(j.updated_at).execute(db).await.map_err(se)?; }
            Err(e) => failed = Some(e),
        }
    }
    if let Some(db) = crate::btbbal::live() {
        for (address, btb, used, at) in crate::btbbal::changed(db).await? {
            match convex(http, base, "mutation", "autoMove:mirrorBalance", json!({ "address": address, "balance": btb, "used": used })).await {
                Ok(_) => crate::btbbal::copied(db, &address, at).await?,
                Err(e) => failed = Some(e),
            }
        }
    }
    failed.map_or(Ok(()), |e| Err(format!("Convex: {e}")))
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
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let mut held = None;
        loop {
            if let (Some(db), Some(_)) = (live(), agent()) {
                let leader = hold_lock(db, &mut held).await;
                LEADER.store(leader, Relaxed);
                if leader {
                    let round = |chain: i64| {
                        let (http, base) = (http.clone(), base.clone());
                        // Its own task, so a panic in one check is logged and the loop goes on.
                        tokio::spawn(async move {
                            let agent = agent().ok_or("REBALANCE_AGENT_KEY is missing")?;
                            engine::Engine { http, base, db, agent }.round(chain).await
                        })
                    };
                    let (a, b) = tokio::join!(round(8453), round(4663));
                    for r in [a, b] {
                        if let Err(e) = r.unwrap_or_else(|e| Err(format!("a check stopped: {e}"))) {
                            report(e);
                        }
                    }
                    if let Err(e) = sync(&http, &base, db).await {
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

/// (free actions left, BTB balance) of an owner.
pub async fn balance_of(http: &reqwest::Client, base: &str, address: &str) -> Option<(i64, f64)> {
    balance(http, base, &address.to_lowercase()).await.ok()
}

/// For /health.
pub async fn health() -> Value {
    let Some(db) = DB.get() else { return json!({ "database": false }) };
    let counts: (i64, i64, i64) = sqlx::query_as("SELECT count(*) FILTER (WHERE active), count(*) FILTER (WHERE active AND next_check_at < $1), count(*) FILTER (WHERE status = 'paused') FROM al_jobs")
        .bind(now_ms() - 20 * 60_000).fetch_one(db).await.unwrap_or_default();
    let sent: Vec<(i64, String, String, i64)> = sqlx::query_as("SELECT chain, kind, tx_hash, created_at FROM al_txs WHERE state = 'sent' ORDER BY id LIMIT 4").fetch_all(db).await.unwrap_or_default();
    let waiting: i64 = sqlx::query_scalar("SELECT count(*) FROM al_outbox").fetch_one(db).await.unwrap_or(0);
    let error = LAST_ERROR.lock().unwrap_or_else(|p| p.into_inner()).clone();
    json!({
        "live": live().is_some(), "agentKey": agent().is_some(), "running": LEADER.load(Relaxed), "active": counts.0, "overdue": counts.1, "paused": counts.2,
        "inFlight": sent.iter().map(|(c, k, h, at)| json!({ "chainId": c, "kind": k, "tx": h, "minutes": (now_ms() - at) / 60_000 })).collect::<Vec<_>>(),
        "undelivered": waiting, "lastError": error.map(|(at, m)| json!({ "at": at, "message": m })),
    })
}

// ---- changes ----

/// An owner's change: {active?, intervalMin?, compound?, gauge?, stop?}. The caller has proven who the owner is.
/// `at` is when it was made, so a late "pause" never undoes a newer "resume".
async fn change(db: &PgPool, id: &str, c: &Value, at: i64) -> Result<(), String> {
    let mut tx = db.begin().await.map_err(se)?;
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
    tx.commit().await.map_err(se)
}

/// The owner changes one of their jobs, signed in on this site: {active?, every? (minutes), compound?}.
pub async fn owner_change(address: &str, id: &str, body: &Value) -> Result<Value, String> {
    let db = live().ok_or("Auto management is changed on btb.finance (Portfolio) for now.")?;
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
    change(db, id, &c, now_ms()).await?;
    Ok(json!({ "ok": true, "position": jobs_of(address).await.unwrap_or_default().into_iter().find(|j| j["id"] == id) }))
}

/// What Convex passes on after the move (convex/autoMove.ts, with the shared secret): a job started, changed or to be
/// looked at now, and a balance that was topped up.
pub async fn command(v: &Value) -> Result<Value, String> {
    let db = live().ok_or("not live yet")?;
    let id = v["id"].as_str().unwrap_or("");
    match v["kind"].as_str() {
        Some("start") => {
            let row = &v["row"];
            let mut tx = db.begin().await.map_err(se)?;
            if !insert(&mut tx, row).await? {
                let at = v["at"].as_f64().unwrap_or(0.0) as i64;
                tx.rollback().await.map_err(se)?;
                let c = json!({ "active": true, "intervalMin": row["intervalMin"], "compound": row["compound"].as_bool().unwrap_or(false), "gauge": row["gauge"] });
                change(db, row["_id"].as_str().unwrap_or(""), &c, at).await?;
            } else {
                tx.commit().await.map_err(se)?;
            }
        }
        Some("change") => change(db, id, &v["change"], v["at"].as_f64().unwrap_or(0.0) as i64).await?,
        // Not charged, and at most once a minute: anyone may ask for a look.
        Some("sync") => {
            sqlx::query("UPDATE al_jobs SET next_check_at = $2, retry_next = true WHERE id = $1 AND active AND coalesce(last_checked_at, 0) < $2 - 60000 AND next_check_at > $2").bind(id).bind(now_ms()).execute(db).await.map_err(se)?;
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

        // Delivered twice, counted once; an owner who cannot pay is paused.
        for _ in 0..2 {
            assert!(!delivered(&db, "tx:0xh1", "a", false, 10.0).await.unwrap());
        }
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

    /// Real Postgres, an empty database: AUTOLP_TEST_DB=postgres://... cargo test a_charge_is_taken_here -- --ignored
    #[tokio::test]
    #[ignore = "needs an empty Postgres"]
    async fn a_charge_is_taken_here_once() {
        let db = PgPool::connect(&std::env::var("AUTOLP_TEST_DB").unwrap()).await.unwrap();
        crate::btbbal::init(&Some(db.clone())).await;
        init(&Some(db.clone())).await;
        load(&db, &[row("a", "7")]).await.unwrap();
        crate::btbbal::load(&db, &crate::btbbal::tests::export()).await.unwrap();
        // No Convex at all: a charge does not need it.
        let (http, base) = (reqwest::Client::new(), "http://127.0.0.1:9".to_string());
        let act = json!({ "charge": { "kind": "action", "cost": 3333 }, "event": { "title": "Rebalanced", "message": "Moved. {paid}" }, "carry": { "from": "1", "to": "2" }, "xp": true });
        let mut said = vec![];
        for (r, paid) in [("tx:1", true), ("tx:2", true), ("tx:2", true), ("tx:3", false)] {
            outbox(&mut db.acquire().await.unwrap(), "a", r, act.clone()).await.unwrap();
            assert_eq!(deliver(&http, &base, &db, r).await.unwrap(), paid, "{r}");
            let b: Value = sqlx::query_scalar("SELECT body FROM al_outbox WHERE ref = $1").bind(format!("then:{r}")).fetch_one(&db).await.unwrap();
            assert!(b["charge"].is_null() && b["xp"] == true && b["carry"]["to"] == "2");
            said.push(b["event"]["message"].as_str().unwrap().to_string());
        }
        assert_eq!(said, ["Moved. Free (0 free actions left).", "Moved. 3,333 BTB used.", "Moved. 3,333 BTB used.", "Moved. Your BTB balance ran out. Top up to resume."]);
        let j: Job = sqlx::query_as("SELECT * FROM al_jobs WHERE id = 'a'").fetch_one(&db).await.unwrap();
        assert_eq!((j.spent_btb, j.active, j.status.as_str()), (2.0 + 3333.0 * 2.0, false, "paused"));
        assert_eq!(balance(&http, &base, &j.address).await.unwrap(), (0, 67.5));
        // Convex away: the messages wait, nothing is lost.
        assert!(sync(&http, &base, &db).await.is_err());
        assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM al_outbox").fetch_one(&db).await.unwrap(), 3);
        // What the old site credits arrives once.
        let me = "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        for _ in 0..2 {
            command(&json!({ "kind": "credit", "ref": "pay:1:0x9", "address": me, "btb": 100.0, "source": "payment" })).await.unwrap();
        }
        assert_eq!(balance(&http, &base, me).await.unwrap(), (0, 167.5));
    }

    /// Against a Convex (or a stand-in that runs convex/autoMove.ts) at AUTOLP_CONVEX, with CONVEX_EXPORT_SECRET set.
    #[tokio::test]
    #[ignore]
    async fn convex_keeps_the_balance_and_the_copy() {
        let db = PgPool::connect(&std::env::var("AUTOLP_TEST_DB").unwrap()).await.unwrap();
        init(&Some(db.clone())).await;
        let (http, base) = (reqwest::Client::new(), std::env::var("AUTOLP_CONVEX").unwrap());
        let secret = crate::keys::get("CONVEX_EXPORT_SECRET").unwrap();
        assert_eq!(convex(&http, &base, "query", "autoMove:state", json!({})).await.unwrap()["moved"], true);
        let rows = crate::rewards::convex_all(&http, &base, &secret, "autoRebalances").await.unwrap();
        load(&db, &rows).await.unwrap();
        let id = rows[0]["_id"].as_str().unwrap();
        let owner = rows[0]["address"].as_str().unwrap();
        // The stand-in starts this owner with one free action and 3400 BTB: one action free, one paid, then nothing left.
        assert_eq!(balance(&http, &base, owner).await.unwrap(), (1, 3400.0));
        let act = |n: i64| json!({ "charge": { "kind": "action", "cost": 3333 }, "event": { "title": "Rebalanced", "message": format!("Moved {n}. {{paid}}") }, "carry": { "from": "1", "to": "2" }, "xp": true });
        let check = json!({ "charge": { "kind": "check", "cost": 1 }, "broke": { "title": "Paused", "message": "No BTB" } });
        for (r, body, paid, left) in [("c0", check.clone(), true, (1, 3400.0)), ("a1", act(1), true, (0, 3400.0)), ("c1", check, true, (0, 3399.0)), ("a2", act(2), true, (0, 66.0)), ("a3", act(3), false, (0, 66.0))] {
            outbox(&mut db.acquire().await.unwrap(), id, r, body.clone()).await.unwrap();
            assert_eq!(deliver(&http, &base, &db, r).await.unwrap(), paid, "{r}");
            // The same item again (a crash before the answer was written down) changes nothing there.
            outbox(&mut db.acquire().await.unwrap(), id, r, body).await.unwrap();
            assert_eq!(deliver(&http, &base, &db, r).await.unwrap(), paid, "{r} again");
            assert_eq!(balance(&http, &base, owner).await.unwrap(), left, "{r}");
        }
        assert_eq!(jobs_of(owner).await.unwrap()[0]["status"], "paused");
        sync(&http, &base, &db).await.unwrap();
        let after = crate::rewards::convex_all(&http, &base, &secret, "autoRebalances").await.unwrap();
        assert_eq!((&after[0]["status"], &after[0]["active"], after.len()), (&json!("paused"), &json!(false), rows.len()));
        assert!(import(&http, &base, &secret).await.unwrap_err().contains("already"));
        assert!(convex(&http, &base, "query", "autoMove:account", json!({ "address": 5 })).await.is_err());
    }
}
