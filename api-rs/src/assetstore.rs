//! What BTB knows of every tokenized asset, kept in our own Postgres: names, tickers, addresses, pictures, and for every
//! day its price, supply, size, money in pools and trading volume. So an outside service that limits us takes nothing away,
//! and the history is ours. One row an asset and day: 3,000 assets make about 1 million small rows a year.

use crate::rwa::{self, Token};
use crate::snapshot::Snapshot;
use serde_json::json;
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS assets (
  id text PRIMARY KEY, symbol text NOT NULL, name text NOT NULL, ticker text, issuer text, kind text NOT NULL, isin text, logo text,
  chains jsonb NOT NULL, source text, first_seen bigint NOT NULL, updated_at bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS assets_symbol ON assets (lower(symbol));
CREATE TABLE IF NOT EXISTS asset_daily (
  asset_id text NOT NULL, day date NOT NULL, price_usd double precision, price_from text, supply double precision,
  market_cap_usd double precision, in_pools_usd double precision, volume_24h_usd double precision, PRIMARY KEY (asset_id, day)
)";

struct Row {
    id: String,
    price: Option<f64>,
    from: Option<&'static str>,
    supply: Option<f64>,
    cap: Option<f64>,
    pools: f64,
    volume: f64,
}

/// Money and trades of a day in the pools BTB tracks, each pool once for an asset.
fn in_pools(t: &Token, at: &HashMap<(String, String), Vec<usize>>, snap: &Snapshot) -> (f64, f64) {
    let pools: HashSet<usize> = t.chains.iter().filter_map(|(c, a)| at.get(&(c.clone(), a.to_lowercase()))).flatten().copied().collect();
    pools.into_iter().map(|i| &snap.pools[i]).fold((0.0, 0.0), |s, p| (s.0 + p.tvl(), s.1 + p.volume_24h_usd.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(0.0)))
}

fn rows(tokens: &[Token], snap: &Snapshot) -> Vec<Row> {
    let mut at: HashMap<(String, String), Vec<usize>> = HashMap::new();
    for (i, p) in snap.pools.iter().enumerate().filter(|(_, p)| p.tvl() > 0.0) {
        let chain = rwa::chain_alias_pub(&p.chain);
        for a in p.tokens() {
            at.entry((chain.clone(), a.to_lowercase())).or_default().push(i);
        }
    }
    tokens.iter().map(|t| {
        let (price, from) = rwa::resolve_price(t, None);
        let (pools, volume) = in_pools(t, &at, snap);
        Row { id: t.id.clone(), price, from, supply: t.total_supply, cap: Some(t.market_cap).filter(|c| *c > 0.0), pools, volume }
    }).collect()
}

/// Saves the catalog as it is now. The row of today is written again; the days before stay.
pub async fn save(db: &PgPool, snap: &Snapshot) -> Result<(), sqlx::Error> {
    for s in SCHEMA.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        sqlx::query(s).execute(db).await?;
    }
    let Some((_, tokens)) = rwa::catalog_snapshot() else { return Ok(()) };
    let now = chrono::Utc::now();
    let mut tx = db.begin().await?;
    for part in tokens.chunks(500) {
        let list: Vec<serde_json::Value> = part.iter().map(|t| {
            let own = t.own.as_ref();
            json!({ "id": t.id, "symbol": t.symbol, "name": t.name, "ticker": own.and_then(|o| o.ticker.clone()), "issuer": t.issuer, "kind": t.types.first().map_or("other", |k| k.as_str()), "isin": t.isin, "logo": own.and_then(|o| o.logo.clone()), "chains": t.chains, "source": t.source })
        }).collect();
        sqlx::query("INSERT INTO assets (id, symbol, name, ticker, issuer, kind, isin, logo, chains, source, first_seen, updated_at)
            SELECT x.id, x.symbol, x.name, x.ticker, x.issuer, x.kind, x.isin, x.logo, x.chains, x.source, $2, $2
            FROM jsonb_to_recordset($1) AS x(id text, symbol text, name text, ticker text, issuer text, kind text, isin text, logo text, chains jsonb, source text)
            ON CONFLICT (id) DO UPDATE SET symbol = excluded.symbol, name = excluded.name, ticker = coalesce(excluded.ticker, assets.ticker), issuer = coalesce(excluded.issuer, assets.issuer),
              kind = excluded.kind, isin = coalesce(excluded.isin, assets.isin), logo = coalesce(excluded.logo, assets.logo), chains = assets.chains || excluded.chains, source = excluded.source, updated_at = excluded.updated_at")
            .bind(json!(list)).bind(now.timestamp()).execute(&mut *tx).await?;
    }
    for part in rows(&tokens, snap).chunks(1000) {
        let list: Vec<serde_json::Value> = part.iter().map(|r| json!({ "id": r.id, "price": r.price, "from": r.from, "supply": r.supply, "cap": r.cap, "pools": r.pools, "volume": r.volume })).collect();
        sqlx::query("INSERT INTO asset_daily (asset_id, day, price_usd, price_from, supply, market_cap_usd, in_pools_usd, volume_24h_usd)
            SELECT x.id, $2, x.price, x.\"from\", x.supply, x.cap, x.pools, x.volume
            FROM jsonb_to_recordset($1) AS x(id text, price float8, \"from\" text, supply float8, cap float8, pools float8, volume float8)
            ON CONFLICT (asset_id, day) DO UPDATE SET price_usd = coalesce(excluded.price_usd, asset_daily.price_usd), price_from = coalesce(excluded.price_from, asset_daily.price_from),
              supply = coalesce(excluded.supply, asset_daily.supply), market_cap_usd = coalesce(excluded.market_cap_usd, asset_daily.market_cap_usd), in_pools_usd = excluded.in_pools_usd, volume_24h_usd = excluded.volume_24h_usd")
            .bind(json!(list)).bind(now.date_naive()).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    tracing::info!(assets = tokens.len(), "asset store: saved");
    Ok(())
}
