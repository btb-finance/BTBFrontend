//! BTB's own DeFi index: every yield market (lending, vaults, staking) in one shape, kept in memory for answers and
//! in Postgres for history and a warm start. Postgres is optional: without DATABASE_URL the index runs from memory.

use serde::Serialize;
use sqlx::postgres::{PgPool, PgPoolOptions};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

/// One place to earn on a token: an Aave reserve, a Morpho vault, a Fluid market, a staking token...
#[derive(Clone, Debug, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct Market {
    /// "{kind}:{chainId}:{address or source id}", stable across refreshes.
    pub id: String,
    /// "lend" | "vault" | "stake" | "savings"
    pub kind: String,
    pub chain_id: i64,
    pub chain: String,
    pub protocol: String,
    pub name: String,
    /// The contract to deposit into (Aave Pool, vault...), when known.
    pub address: Option<String>,
    pub asset_symbol: String,
    pub asset_address: Option<String>,
    pub curator: Option<String>,
    pub tvl_usd: f64,
    /// Yearly yield in %, paid in the asset itself.
    pub apy_base: f64,
    /// Extra yearly % paid in other tokens, which can stop.
    pub apy_reward: f64,
    pub apy_1d: Option<f64>,
    pub apy_7d: Option<f64>,
    pub apy_30d: Option<f64>,
    /// Listed or verified by the protocol (Morpho's listing, Aave's own reserves).
    pub listed: bool,
    pub source: String,
    pub updated_at: i64,
}

#[derive(Clone, Default)]
pub struct Index {
    pub markets: Arc<RwLock<HashMap<String, Market>>>,
    pub db: Option<PgPool>,
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS markets (
  id text PRIMARY KEY, kind text NOT NULL, chain_id bigint NOT NULL, chain text NOT NULL, protocol text NOT NULL,
  name text NOT NULL, address text, asset_symbol text NOT NULL, asset_address text, curator text,
  tvl_usd double precision NOT NULL, apy_base double precision NOT NULL, apy_reward double precision NOT NULL,
  apy_1d double precision, apy_7d double precision, apy_30d double precision, listed boolean NOT NULL,
  source text NOT NULL, updated_at bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS markets_asset ON markets (lower(asset_symbol));
CREATE INDEX IF NOT EXISTS markets_source ON markets (source);
CREATE TABLE IF NOT EXISTS market_history (
  market_id text NOT NULL, hour bigint NOT NULL, apy_base double precision NOT NULL, apy_reward double precision NOT NULL,
  tvl_usd double precision NOT NULL, PRIMARY KEY (market_id, hour)
);
CREATE TABLE IF NOT EXISTS funding_history (
  venue text NOT NULL, symbol text NOT NULL, hour bigint NOT NULL,
  rate_8h_pct double precision NOT NULL, apr_pct double precision NOT NULL,
  mark_price double precision, open_interest_usd double precision, volume_24h_usd double precision,
  PRIMARY KEY (venue, symbol, hour)
);
CREATE INDEX IF NOT EXISTS funding_history_sym ON funding_history (symbol, hour);
CREATE TABLE IF NOT EXISTS stock_market_daily (
  day text NOT NULL, chain text NOT NULL, venue text NOT NULL, issuer text NOT NULL,
  symbol text NOT NULL, volume_usd double precision NOT NULL, liquidity_usd double precision NOT NULL,
  trades bigint NOT NULL, fees_usd double precision NOT NULL, after_hours_volume_usd double precision NOT NULL,
  PRIMARY KEY (day, chain, venue, issuer, symbol)
);
CREATE TABLE IF NOT EXISTS token_scan_daily (
  chain text NOT NULL, token text NOT NULL, day text NOT NULL,
  score double precision NOT NULL, holders bigint, top10_share double precision,
  price_usd double precision, market_cap_usd double precision,
  liquidity_usd double precision NOT NULL, volume_24h_usd double precision NOT NULL,
  cohorts jsonb, concentration jsonb, top_holder_addrs jsonb,
  updated_at bigint NOT NULL,
  PRIMARY KEY (chain, token, day)
);
ALTER TABLE token_scan_daily ADD COLUMN IF NOT EXISTS grade jsonb;
CREATE TABLE IF NOT EXISTS smart_money_wallets (
  chain text NOT NULL, wallet text NOT NULL,
  wins bigint NOT NULL DEFAULT 0, losses bigint NOT NULL DEFAULT 0,
  total_realized_pnl_usd double precision NOT NULL DEFAULT 0,
  tokens_seen jsonb NOT NULL DEFAULT '[]'::jsonb,
  updated_at bigint NOT NULL,
  PRIMARY KEY (chain, wallet)
);
"#;

impl Index {
    /// Connects when DATABASE_URL is set, creates the tables, and loads the last saved markets for a warm start.
    pub async fn open() -> Index {
        let Ok(url) = std::env::var("DATABASE_URL") else {
            tracing::info!("no DATABASE_URL: yield index runs from memory only");
            return Index::default();
        };
        // The database container may still be starting (first start initializes it): retry for about two minutes.
        let mut tries = 0;
        let db = loop {
            match PgPoolOptions::new().max_connections(10).acquire_timeout(std::time::Duration::from_secs(10)).connect(&url).await {
                Ok(db) => break db,
                Err(e) if tries < 24 => {
                    tries += 1;
                    tracing::info!(error = %e, tries, "database not ready yet, retrying in 5s");
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                }
                Err(e) => {
                    tracing::warn!(error = %e, "database unavailable: yield index runs from memory only");
                    return Index::default();
                }
            }
        };
        for stmt in SCHEMA.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            if let Err(e) = sqlx::query(stmt).execute(&db).await {
                tracing::warn!(error = %e, "schema");
            }
        }
        let index = Index { markets: Arc::new(RwLock::new(HashMap::new())), db: Some(db) };
        index.load().await;
        index
    }

    async fn load(&self) {
        let Some(db) = &self.db else { return };
        let rows = sqlx::query_as::<_, Market>(
            "SELECT id, kind, chain_id, chain, protocol, name, address, asset_symbol, asset_address, curator, tvl_usd, apy_base, apy_reward, apy_1d, apy_7d, apy_30d, listed, source, updated_at FROM markets",
        )
        .fetch_all(db)
        .await
        .unwrap_or_default();
        let mut m = self.markets.write().await;
        for r in rows {
            m.insert(r.id.clone(), r);
        }
        tracing::info!(markets = m.len(), "yield index loaded from the database");
    }

    /// Replaces every market from one source with a fresh set, and records this hour's rates.
    pub async fn replace_source(&self, source: &str, fresh: Vec<Market>) {
        {
            let mut m = self.markets.write().await;
            m.retain(|_, x| x.source != source);
            for x in &fresh {
                m.insert(x.id.clone(), x.clone());
            }
        }
        let Some(db) = &self.db else { return };
        let hour = chrono::Utc::now().timestamp() / 3600;
        let mut tx = match db.begin().await {
            Ok(t) => t,
            Err(e) => return tracing::warn!(error = %e, "db begin"),
        };
        let ids: Vec<&str> = fresh.iter().map(|x| x.id.as_str()).collect();
        let _ = sqlx::query("DELETE FROM markets WHERE source = $1 AND NOT (id = ANY($2))").bind(source).bind(&ids).execute(&mut *tx).await;
        for chunk in fresh.chunks(1000) {
            let c_id: Vec<&str> = chunk.iter().map(|x| x.id.as_str()).collect();
            let c_kind: Vec<&str> = chunk.iter().map(|x| x.kind.as_str()).collect();
            let c_cid: Vec<i64> = chunk.iter().map(|x| x.chain_id).collect();
            let c_chain: Vec<&str> = chunk.iter().map(|x| x.chain.as_str()).collect();
            let c_proto: Vec<&str> = chunk.iter().map(|x| x.protocol.as_str()).collect();
            let c_name: Vec<&str> = chunk.iter().map(|x| x.name.as_str()).collect();
            let c_addr: Vec<Option<&str>> = chunk.iter().map(|x| x.address.as_deref()).collect();
            let c_sym: Vec<&str> = chunk.iter().map(|x| x.asset_symbol.as_str()).collect();
            let c_aaddr: Vec<Option<&str>> = chunk.iter().map(|x| x.asset_address.as_deref()).collect();
            let c_cur: Vec<Option<&str>> = chunk.iter().map(|x| x.curator.as_deref()).collect();
            let c_tvl: Vec<f64> = chunk.iter().map(|x| x.tvl_usd).collect();
            let c_base: Vec<f64> = chunk.iter().map(|x| x.apy_base).collect();
            let c_rew: Vec<f64> = chunk.iter().map(|x| x.apy_reward).collect();
            let c_1d: Vec<Option<f64>> = chunk.iter().map(|x| x.apy_1d).collect();
            let c_7d: Vec<Option<f64>> = chunk.iter().map(|x| x.apy_7d).collect();
            let c_30d: Vec<Option<f64>> = chunk.iter().map(|x| x.apy_30d).collect();
            let c_list: Vec<bool> = chunk.iter().map(|x| x.listed).collect();
            let c_src: Vec<&str> = chunk.iter().map(|x| x.source.as_str()).collect();
            let c_upd: Vec<i64> = chunk.iter().map(|x| x.updated_at).collect();
            let _ = sqlx::query(
                "INSERT INTO markets (id, kind, chain_id, chain, protocol, name, address, asset_symbol, asset_address, curator, tvl_usd, apy_base, apy_reward, apy_1d, apy_7d, apy_30d, listed, source, updated_at)
                 SELECT * FROM UNNEST($1::text[],$2::text[],$3::bigint[],$4::text[],$5::text[],$6::text[],$7::text[],$8::text[],$9::text[],$10::text[],$11::float8[],$12::float8[],$13::float8[],$14::float8[],$15::float8[],$16::float8[],$17::boolean[],$18::text[],$19::bigint[])
                 ON CONFLICT (id) DO UPDATE SET kind=EXCLUDED.kind, chain_id=EXCLUDED.chain_id, chain=EXCLUDED.chain, protocol=EXCLUDED.protocol, name=EXCLUDED.name,
                 address=EXCLUDED.address, asset_symbol=EXCLUDED.asset_symbol, asset_address=EXCLUDED.asset_address, curator=EXCLUDED.curator, tvl_usd=EXCLUDED.tvl_usd,
                 apy_base=EXCLUDED.apy_base, apy_reward=EXCLUDED.apy_reward, apy_1d=EXCLUDED.apy_1d, apy_7d=EXCLUDED.apy_7d, apy_30d=EXCLUDED.apy_30d,
                 listed=EXCLUDED.listed, source=EXCLUDED.source, updated_at=EXCLUDED.updated_at",
            )
            .bind(&c_id).bind(&c_kind).bind(&c_cid).bind(&c_chain).bind(&c_proto).bind(&c_name).bind(&c_addr).bind(&c_sym)
            .bind(&c_aaddr).bind(&c_cur).bind(&c_tvl).bind(&c_base).bind(&c_rew).bind(&c_1d).bind(&c_7d).bind(&c_30d)
            .bind(&c_list).bind(&c_src).bind(&c_upd)
            .execute(&mut *tx)
            .await;
            let c_hrs: Vec<i64> = vec![hour; chunk.len()];
            let _ = sqlx::query(
                "INSERT INTO market_history (market_id, hour, apy_base, apy_reward, tvl_usd)
                 SELECT * FROM UNNEST($1::text[],$2::bigint[],$3::float8[],$4::float8[],$5::float8[])
                 ON CONFLICT DO NOTHING",
            )
            .bind(&c_id).bind(&c_hrs).bind(&c_base).bind(&c_rew).bind(&c_tvl)
            .execute(&mut *tx)
            .await;
        }
        if let Err(e) = tx.commit().await {
            tracing::warn!(error = %e, "db commit");
        }
    }

    /// Average base APY over the last `hours` from our own history, when we have it.
    pub async fn history_avg(&self, ids: &[String], hours: i64) -> HashMap<String, f64> {
        let Some(db) = &self.db else { return HashMap::new() };
        let since = chrono::Utc::now().timestamp() / 3600 - hours;
        sqlx::query_as::<_, (String, f64)>("SELECT market_id, avg(apy_base) FROM market_history WHERE market_id = ANY($1) AND hour >= $2 GROUP BY market_id")
            .bind(ids)
            .bind(since)
            .fetch_all(db)
            .await
            .unwrap_or_default()
            .into_iter()
            .collect()
    }

    /// Persist normalized hourly funding rates to Postgres when DATABASE_URL is configured.
    pub async fn record_funding(&self, rows: &[(String, String, f64, f64, Option<f64>, Option<f64>, Option<f64>)]) {
        let Some(db) = &self.db else { return };
        if rows.is_empty() {
            return;
        }
        let hour = chrono::Utc::now().timestamp() / 3600;
        for chunk in rows.chunks(500) {
            let v: Vec<&str> = chunk.iter().map(|r| r.0.as_str()).collect();
            let s: Vec<&str> = chunk.iter().map(|r| r.1.as_str()).collect();
            let h: Vec<i64> = vec![hour; chunk.len()];
            let r8: Vec<f64> = chunk.iter().map(|r| r.2).collect();
            let apr: Vec<f64> = chunk.iter().map(|r| r.3).collect();
            let mp: Vec<Option<f64>> = chunk.iter().map(|r| r.4).collect();
            let oi: Vec<Option<f64>> = chunk.iter().map(|r| r.5).collect();
            let vol: Vec<Option<f64>> = chunk.iter().map(|r| r.6).collect();
            let _ = sqlx::query(
                "INSERT INTO funding_history (venue, symbol, hour, rate_8h_pct, apr_pct, mark_price, open_interest_usd, volume_24h_usd)
                 SELECT * FROM UNNEST($1::text[],$2::text[],$3::bigint[],$4::float8[],$5::float8[],$6::float8[],$7::float8[],$8::float8[])
                 ON CONFLICT (venue, symbol, hour) DO UPDATE SET rate_8h_pct=EXCLUDED.rate_8h_pct, apr_pct=EXCLUDED.apr_pct,
                 mark_price=EXCLUDED.mark_price, open_interest_usd=EXCLUDED.open_interest_usd, volume_24h_usd=EXCLUDED.volume_24h_usd",
            )
            .bind(&v).bind(&s).bind(&h).bind(&r8).bind(&apr).bind(&mp).bind(&oi).bind(&vol)
            .execute(db)
            .await;
        }
    }
}
