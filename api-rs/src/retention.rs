//! What we keep about a looked-up wallet goes 30 days after the last time somebody asked for it. The hourly background
//! refresh does not count as asking. API caller records go 30 days after their last call.
//!
//! The last-asked times live in `wallet_seen`, so the 30 days survive restarts. Not covered here: what a person does in
//! their own BTB account (balance, alerts, points, position labels, followed pools), which stays until they ask for it to be deleted.
//! The messages to an owner go after 90 days (src/inbox.rs).

use sqlx::postgres::PgPool;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

pub const KEEP_DAYS: i64 = 30;
const KEEP_SECS: i64 = KEEP_DAYS * 86_400;
/// First cleanup after the start, then daily.
const FIRST_AFTER: Duration = Duration::from_secs(600);
const EVERY: Duration = Duration::from_secs(86_400);
const FLUSH_EVERY: Duration = Duration::from_secs(60);

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS wallet_seen (wallet text PRIMARY KEY, last_asked bigint NOT NULL)";

/// Wallets asked for since the last write to the database (or all of them, without one): wallet -> unix seconds.
static ASKED: LazyLock<Mutex<HashMap<String, i64>>> = LazyLock::new(Default::default);

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

pub fn cutoff(now: i64) -> i64 {
    now - KEEP_SECS
}

/// Somebody asked for this wallet now. Only for real requests, never for background refreshes.
pub fn asked(wallet: &str) {
    if let Ok(mut m) = ASKED.lock() {
        m.insert(wallet.to_lowercase(), now());
    }
}

/// Writes the pending last-asked times. They stay pending when the database does not take them.
async fn flush(db: &PgPool) -> Result<(), sqlx::Error> {
    let batch: Vec<(String, i64)> = ASKED.lock().map(|m| m.iter().map(|(w, t)| (w.clone(), *t)).collect()).unwrap_or_default();
    if batch.is_empty() {
        return Ok(());
    }
    let (wallets, times): (Vec<&str>, Vec<i64>) = batch.iter().map(|(w, t)| (w.as_str(), *t)).unzip();
    sqlx::query(
        "INSERT INTO wallet_seen (wallet, last_asked) SELECT * FROM UNNEST($1::text[], $2::bigint[])
         ON CONFLICT (wallet) DO UPDATE SET last_asked = GREATEST(wallet_seen.last_asked, EXCLUDED.last_asked)",
    )
    .bind(&wallets)
    .bind(&times)
    .execute(db)
    .await?;
    if let Ok(mut m) = ASKED.lock() {
        // Asked again while writing: keep that newer time for the next write.
        m.retain(|w, t| batch.iter().all(|(bw, bt)| bw != w || bt != t));
    }
    Ok(())
}

async fn purge(db: &PgPool) -> Result<(), sqlx::Error> {
    flush(db).await?;
    let cut = cutoff(now());
    // Wallets stored before last-asked times were kept count from their last full read.
    sqlx::query("INSERT INTO wallet_seen (wallet, last_asked) SELECT wallet, max(scanned_at) FROM wallet_chains GROUP BY wallet ON CONFLICT (wallet) DO NOTHING").execute(db).await?;
    let gone = sqlx::query("DELETE FROM wallet_chains c USING wallet_seen s WHERE s.wallet = c.wallet AND s.last_asked < $1").bind(cut).execute(db).await?.rows_affected();
    // The profit history needs the times too, so it is cleaned before they go.
    let live: HashMap<String, i64> = sqlx::query_as::<_, (String, i64)>("SELECT wallet, last_asked FROM wallet_seen WHERE last_asked >= $1").bind(cut).fetch_all(db).await?.into_iter().collect();
    clean_memory(&live, cut);
    let wallets = sqlx::query("DELETE FROM wallet_seen WHERE last_asked < $1").bind(cut).execute(db).await?.rows_affected();
    let callers = sqlx::query("DELETE FROM btb_api_callers WHERE last_seen < $1").bind(cut).execute(db).await?.rows_affected();
    crate::inbox::purge().await;
    tracing::info!(wallets, chain_rows = gone, callers, "30 day cleanup done");
    Ok(())
}

fn clean_memory(live: &HashMap<String, i64>, cut: i64) {
    crate::portfolio::forget(|w| live.contains_key(w));
    crate::pnl::forget(|w, last_point| live.contains_key(w) || last_point >= cut);
    crate::walletcache::forget(Duration::from_secs(KEEP_SECS as u64));
    crate::stats::forget_callers(cut);
}

pub async fn init(db: &Option<PgPool>) {
    let Some(db) = db.clone() else {
        tokio::spawn(async {
            loop {
                tokio::time::sleep(EVERY).await;
                let cut = cutoff(now());
                let live = ASKED.lock().map(|mut m| { m.retain(|_, t| *t >= cut); m.clone() }).unwrap_or_default();
                clean_memory(&live, cut);
            }
        });
        return;
    };
    for stmt in [SCHEMA, crate::portfolio::SCHEMA] {
        if let Err(e) = sqlx::query(stmt).execute(&db).await {
            tracing::error!(error = %e, "wallet retention tables");
        }
    }
    let writer = db.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(FLUSH_EVERY).await;
            if let Err(e) = flush(&writer).await {
                tracing::warn!(error = %e, "could not save last-asked times; trying again in a minute");
            }
        }
    });
    tokio::spawn(async move {
        tokio::time::sleep(FIRST_AFTER).await;
        loop {
            // A failed cleanup deletes nothing more and runs again in an hour.
            let wait = match purge(&db).await {
                Ok(()) => EVERY,
                Err(e) => {
                    tracing::error!(error = %e, "30 day cleanup failed");
                    Duration::from_secs(3600)
                }
            };
            tokio::time::sleep(wait).await;
        }
    });
}

/// Graceful shutdown: do not lose the last minute of last-asked times.
pub async fn flush_now(db: &Option<PgPool>) {
    if let Some(db) = db {
        let _ = flush(db).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_thirty_days() {
        assert_eq!(cutoff(100 * 86_400), 70 * 86_400);
    }

    #[test]
    fn asking_is_case_blind() {
        asked("0xABCDEF0000000000000000000000000000000001");
        assert!(ASKED.lock().unwrap().contains_key("0xabcdef0000000000000000000000000000000001"));
    }

    /// Real Postgres: RETENTION_TEST_DB=postgres://... cargo test retention -- --ignored
    #[tokio::test]
    #[ignore]
    async fn purge_keeps_recent_and_deletes_old() {
        let db = PgPool::connect(&std::env::var("RETENTION_TEST_DB").unwrap()).await.unwrap();
        for s in [SCHEMA, crate::portfolio::SCHEMA] {
            sqlx::query(s).execute(&db).await.unwrap();
        }
        crate::stats::init(&Some(db.clone())).await;
        let day = 86_400;
        // (wallet, last full read, last asked)
        for (w, scanned, seen) in [("w_old", 40, Some(31)), ("w_recent", 40, Some(29)), ("w_legacy_old", 31, None), ("w_legacy_new", 5, None)] {
            sqlx::query("INSERT INTO wallet_chains VALUES ($1, 1, 0, '[]', false, $2, 0)").bind(w).bind(now() - scanned * day).execute(&db).await.unwrap();
            if let Some(s) = seen {
                sqlx::query("INSERT INTO wallet_seen VALUES ($1, $2)").bind(w).bind(now() - s * day).execute(&db).await.unwrap();
            }
        }
        for (c, d) in [("c_old", 31), ("c_new", 1)] {
            sqlx::query("INSERT INTO btb_api_callers (caller_id, kind, label, first_seen, last_seen) VALUES ($1, 'rest', 'x', 0, $2)").bind(c).bind(now() - d * day).execute(&db).await.unwrap();
        }
        purge(&db).await.unwrap();
        let left: Vec<(String,)> = sqlx::query_as("SELECT wallet FROM wallet_chains ORDER BY wallet").fetch_all(&db).await.unwrap();
        assert_eq!(left.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["w_legacy_new", "w_recent"]);
        let callers: Vec<(String,)> = sqlx::query_as("SELECT caller_id FROM btb_api_callers").fetch_all(&db).await.unwrap();
        assert_eq!(callers.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["c_new"]);
    }
}
