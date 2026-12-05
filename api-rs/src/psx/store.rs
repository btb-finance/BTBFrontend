//! PSX data storage: Postgres is the durable copy, memory is what answers.
//!
//! Every PSX Lens table is kept as JSON documents keyed by their natural key (a company by symbol, a price bar by
//! symbol and date...), the same shape PSX Lens kept in D1, so the import is one to one and the ported logic reads
//! the same fields. At start every table loads into memory (all of PSX, ~500K price bars, is ~100 MB); writes go to
//! memory and Postgres together. SQL names come only from TABLES (fixed), so the dynamic statements are safe.

use serde_json::Value;
use sqlx::postgres::PgPool;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, LazyLock, RwLock};

/// The PSX Lens tables kept here (accounts are merged into BTB accounts separately).
pub const TABLES: &[&str] = &[
    "sectors", "companies", "quotes", "daily_prices", "dividends", "corporate_actions", "financials", "announcements", "news",
    "market_indices", "index_quotes", "sector_stats", "dataset_freshness", "screener_stats", "ingest_runs", "benchmark_snapshots",
];

/// The natural key of a document in a table: what makes it unique in PSX Lens (its unique indexes).
pub fn key_of(table: &str, d: &Value) -> Option<String> {
    let s = |k: &str| d[k].as_str().map(str::to_string);
    let j = |parts: &[Option<String>]| -> Option<String> { Some(parts.iter().map(|p| p.clone().unwrap_or_default()).collect::<Vec<_>>().join("|")) };
    match table {
        "sectors" => s("slug"),
        "companies" | "quotes" | "screener_stats" => s("symbol"),
        "daily_prices" => j(&[s("symbol"), s("trade_date")]),
        "dividends" => j(&[s("symbol"), s("ann_key")]),
        "corporate_actions" => j(&[s("symbol"), s("action_key")]),
        "financials" => j(&[s("symbol"), s("statement_key")]),
        "announcements" => s("ann_key"),
        "news" => s("news_key"),
        "market_indices" => s("index_id"),
        "index_quotes" => j(&[s("index_id"), s("ts")]),
        "sector_stats" => s("sector_id"),
        "dataset_freshness" => s("dataset"),
        "ingest_runs" => j(&[s("kind"), s("started_at")]),
        "benchmark_snapshots" => s("key"),
        _ => None,
    }
}

/// One table in memory, ordered by key (so "SYMBOL|date" keys read a symbol's history in date order).
pub type Table = BTreeMap<String, Arc<Value>>;

#[derive(Default)]
pub struct Store {
    pub tables: HashMap<&'static str, Table>,
    /// daily_prices (535K+ bars) kept as numbers, not JSON: ~150 bytes a bar instead of ~1 KB. Turned back into the
    /// same JSON document (same fields, same order) when read.
    bars: BTreeMap<String, Bar>,
    sources: Vec<String>,
}

const BARS: &str = "daily_prices";

/// One daily bar; NaN stands for null.
#[derive(Clone)]
struct Bar {
    o: f64,
    h: f64,
    l: f64,
    c: f64,
    v: f64,
    vt: f64,
    adj: f64,
    source: u16,
    version: u32,
    retrieved_at: Option<Box<str>>,
    /// Any field a bar carries beyond the known ones (kept so nothing is lost).
    extra: Option<Box<serde_json::Map<String, Value>>>,
}

const BAR_FIELDS: &[&str] = &["symbol", "trade_date", "open", "high", "low", "close", "volume", "value_traded", "adjusted_close", "source", "retrieved_at", "version"];

fn nf(v: &Value) -> f64 {
    v.as_f64().unwrap_or(f64::NAN)
}
fn fv(x: f64) -> Value {
    if x.is_nan() {
        Value::Null
    } else if x.fract() == 0.0 && x.abs() < 9.0e15 {
        Value::from(x as i64)
    } else {
        serde_json::Number::from_f64(x).map(Value::Number).unwrap_or(Value::Null)
    }
}

impl Store {
    fn to_bar(&mut self, d: &Value) -> Bar {
        let src = d["source"].as_str().unwrap_or("psx");
        let source = match self.sources.iter().position(|s| s == src) {
            Some(i) => i as u16,
            None => {
                self.sources.push(src.to_string());
                (self.sources.len() - 1) as u16
            }
        };
        let extra: serde_json::Map<String, Value> = d.as_object().map(|m| m.iter().filter(|(k, _)| !BAR_FIELDS.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();
        Bar {
            o: nf(&d["open"]), h: nf(&d["high"]), l: nf(&d["low"]), c: nf(&d["close"]), v: nf(&d["volume"]), vt: nf(&d["value_traded"]), adj: nf(&d["adjusted_close"]),
            source, version: d["version"].as_f64().unwrap_or(1.0) as u32,
            retrieved_at: d["retrieved_at"].as_str().map(|s| s.into()),
            extra: (!extra.is_empty()).then(|| Box::new(extra)),
        }
    }

    fn bar_doc(&self, key: &str, b: &Bar) -> Value {
        let (sym, date) = key.split_once('|').unwrap_or((key, ""));
        let mut m = serde_json::Map::new();
        m.insert("symbol".into(), Value::String(sym.into()));
        m.insert("trade_date".into(), Value::String(date.into()));
        m.insert("open".into(), fv(b.o));
        m.insert("high".into(), fv(b.h));
        m.insert("low".into(), fv(b.l));
        m.insert("close".into(), fv(b.c));
        m.insert("volume".into(), fv(b.v));
        m.insert("value_traded".into(), fv(b.vt));
        m.insert("adjusted_close".into(), fv(b.adj));
        m.insert("source".into(), Value::String(self.sources.get(b.source as usize).cloned().unwrap_or_else(|| "psx".into())));
        m.insert("retrieved_at".into(), b.retrieved_at.as_deref().map(|s| Value::String(s.into())).unwrap_or(Value::Null));
        m.insert("version".into(), Value::from(b.version));
        if let Some(x) = &b.extra {
            for (k, v) in x.iter() {
                m.insert(k.clone(), v.clone());
            }
        }
        Value::Object(m)
    }
}

pub static STORE: LazyLock<RwLock<Store>> = LazyLock::new(Default::default);
static DB: std::sync::OnceLock<PgPool> = std::sync::OnceLock::new();

fn sql_name(table: &str) -> String {
    format!("psx_{table}")
}

/// Creates the tables (when there is a database) and loads them all into memory.
pub async fn open(db: Option<PgPool>) {
    let Some(db) = db else {
        tracing::warn!("psx: no database; PSX data lives in memory only");
        return;
    };
    for t in TABLES {
        let q = format!("CREATE TABLE IF NOT EXISTS {} (id text PRIMARY KEY, doc jsonb NOT NULL, updated_at timestamptz NOT NULL DEFAULT now())", sql_name(t));
        if let Err(e) = sqlx::query(sqlx::AssertSqlSafe(q)).execute(&db).await {
            tracing::warn!(error = %e, table = t, "psx schema");
        }
    }
    let mut loaded = 0usize;
    for t in TABLES {
        // In pages of 5,000 by key, so a big table never sits in memory as JSON all at once.
        let mut after = String::new();
        loop {
            let rows: Vec<(String, Value)> = sqlx::query_as(sqlx::AssertSqlSafe(format!("SELECT id, doc FROM {} WHERE id > $1 ORDER BY id LIMIT 5000", sql_name(t)))).bind(&after).fetch_all(&db).await.unwrap_or_default();
            let Some(last) = rows.last().map(|r| r.0.clone()) else { break };
            after = last;
            loaded += rows.len();
            load_rows(t, rows);
        }
    }
    tracing::info!(rows = loaded, "psx: tables loaded into memory");
    let _ = DB.set(db);
}

fn load_rows(t: &'static str, rows: Vec<(String, Value)>) {
    {
        let mut st = STORE.write().unwrap();
        if t == BARS {
            for (k, v) in rows {
                let b = st.to_bar(&v);
                st.bars.insert(k, b);
            }
        } else {
            let tb = st.tables.entry(t).or_default();
            for (k, v) in rows {
                tb.insert(k, Arc::new(v));
            }
        }
    }
}

fn static_name(table: &str) -> Option<&'static str> {
    TABLES.iter().copied().find(|t| *t == table)
}

/// Writes documents (insert or replace by natural key) to memory and Postgres. Returns how many were written.
pub async fn put(table: &str, docs: Vec<Value>) -> usize {
    let Some(t) = static_name(table) else { return 0 };
    let rows: Vec<(String, Value)> = docs.into_iter().filter_map(|d| key_of(t, &d).map(|k| (k, d))).collect();
    if rows.is_empty() {
        return 0;
    }
    {
        let mut st = STORE.write().unwrap();
        if t == BARS {
            for (k, d) in &rows {
                let b = st.to_bar(d);
                st.bars.insert(k.clone(), b);
            }
        } else {
            let tb = st.tables.entry(t).or_default();
            for (k, d) in &rows {
                tb.insert(k.clone(), Arc::new(d.clone()));
            }
        }
    }
    if let Some(db) = DB.get() {
        for chunk in rows.chunks(1000) {
            let ids: Vec<&str> = chunk.iter().map(|(k, _)| k.as_str()).collect();
            let docs: Vec<&Value> = chunk.iter().map(|(_, d)| d).collect();
            let q = format!("INSERT INTO {} (id, doc) SELECT * FROM UNNEST($1::text[], $2::jsonb[]) ON CONFLICT (id) DO UPDATE SET doc = EXCLUDED.doc, updated_at = now()", sql_name(t));
            if let Err(e) = sqlx::query(sqlx::AssertSqlSafe(q)).bind(&ids).bind(&docs).execute(db).await {
                tracing::warn!(error = %e, table = t, "psx write");
            }
        }
    }
    rows.len()
}

/// Deletes documents by key from memory and Postgres.
pub async fn delete(table: &str, keys: &[String]) {
    let Some(t) = static_name(table) else { return };
    {
        let mut st = STORE.write().unwrap();
        if t == BARS {
            for k in keys {
                st.bars.remove(k);
            }
        } else if let Some(tb) = st.tables.get_mut(t) {
            for k in keys {
                tb.remove(k);
            }
        }
    }
    if let Some(db) = DB.get() {
        let _ = sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {} WHERE id = ANY($1)", sql_name(t)))).bind(keys).execute(db).await;
    }
}

/// One document by key.
pub fn get(table: &str, key: &str) -> Option<Arc<Value>> {
    let st = STORE.read().unwrap();
    if table == BARS {
        return st.bars.get(key).map(|b| Arc::new(st.bar_doc(key, b)));
    }
    st.tables.get(table)?.get(key).cloned()
}

/// Every document of a table (cheap: shared pointers).
pub fn all(table: &str) -> Vec<Arc<Value>> {
    let st = STORE.read().unwrap();
    if table == BARS {
        return st.bars.iter().map(|(k, b)| Arc::new(st.bar_doc(k, b))).collect();
    }
    st.tables.get(table).map(|t| t.values().cloned().collect()).unwrap_or_default()
}

/// Documents whose key starts with a prefix, in key order ("ENGRO|" for one symbol's bars, oldest first).
pub fn prefix(table: &str, p: &str) -> Vec<Arc<Value>> {
    let st = STORE.read().unwrap();
    if table == BARS {
        return st.bars.range(p.to_string()..).take_while(|(k, _)| k.starts_with(p)).map(|(k, b)| Arc::new(st.bar_doc(k, b))).collect();
    }
    let Some(t) = st.tables.get(table) else { return vec![] };
    t.range(p.to_string()..).take_while(|(k, _)| k.starts_with(p)).map(|(_, v)| v.clone()).collect()
}

pub fn count(table: &str) -> usize {
    let st = STORE.read().unwrap();
    if table == BARS {
        return st.bars.len();
    }
    st.tables.get(table).map(|t| t.len()).unwrap_or(0)
}

/// A daily bar's (date, close, volume) for a symbol, oldest first, without building JSON (hot paths).
pub fn closes(symbol: &str) -> Vec<(String, f64, Option<f64>)> {
    let st = STORE.read().unwrap();
    let p = format!("{symbol}|");
    st.bars.range(p.clone()..).take_while(|(k, _)| k.starts_with(&p)).filter(|(_, b)| !b.c.is_nan()).map(|(k, b)| (k[p.len()..].to_string(), b.c, (!b.v.is_nan()).then_some(b.v))).collect()
}

// ---- import from a PSX Lens D1 export (wrangler d1 export) ----

/// One row of a D1 export line `INSERT INTO "t" ("_id","_ct","doc") VALUES('id',ct,'{json}');`: (table, doc).
/// SQL strings are read properly ('' is a quote), so a company name with an apostrophe cannot split a row.
pub fn parse_d1_line(line: &str) -> Option<(String, Value)> {
    let rest = line.strip_prefix("INSERT INTO \"")?;
    let (table, rest) = rest.split_once('"')?;
    let vals = &rest[rest.find("VALUES(")? + 7..];
    // Read the SQL values in order and keep the last string (the doc).
    let b = vals.as_bytes();
    let (mut i, mut last) = (0usize, None::<String>);
    while i < b.len() {
        match b[i] {
            b'\'' => {
                let mut out = Vec::new();
                i += 1;
                while i < b.len() {
                    if b[i] == b'\'' {
                        if b.get(i + 1) == Some(&b'\'') {
                            out.push(b'\'');
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    out.push(b[i]);
                    i += 1;
                }
                last = Some(String::from_utf8(out).ok()?);
                i += 1;
            }
            b')' => break,
            _ => i += 1,
        }
    }
    Some((table.to_string(), serde_json::from_str(&last?).ok()?))
}

/// Every row of a D1 export, grouped by table.
pub fn read_d1(text: &str) -> HashMap<String, Vec<Value>> {
    let mut by: HashMap<String, Vec<Value>> = HashMap::new();
    for line in text.lines() {
        if let Some((t, d)) = parse_d1_line(line) {
            by.entry(t).or_default().push(d);
        }
    }
    by
}

/// Loads the PSX data tables of a D1 export into memory and Postgres. Returns rows per table.
pub async fn import_d1(by_table: &mut HashMap<String, Vec<Value>>) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    let names: Vec<String> = by_table.keys().filter(|t| static_name(t).is_some()).cloned().collect();
    for t in names {
        let docs = by_table.remove(&t).unwrap_or_default();
        out.insert(t.clone(), put(&t, docs).await);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn bars_round_trip() {
        let d = json!({"symbol": "RTB", "trade_date": "2026-01-05", "open": 1.5, "high": null, "low": 1.0, "close": 2.25, "volume": 100, "value_traded": null, "adjusted_close": null, "source": "psx-mkt-summary", "retrieved_at": null, "version": 3});
        put("daily_prices", vec![d.clone()]).await;
        let back = get("daily_prices", "RTB|2026-01-05").unwrap();
        assert_eq!(back["close"], 2.25);
        assert_eq!(back["high"], Value::Null);
        assert_eq!(back["source"], "psx-mkt-summary");
        assert_eq!(back["version"], 3);
        assert_eq!(back.as_object().unwrap().keys().cloned().collect::<Vec<_>>(), d.as_object().unwrap().keys().cloned().collect::<Vec<_>>());
    }

    #[test]
    fn d1_lines() {
        let (t, d) = parse_d1_line(r#"INSERT INTO "companies" ("_id","_ct","doc") VALUES('companies:1',1.5,'{"symbol":"ABC","name":"O''Brien, '' Ltd"}');"#).unwrap();
        assert_eq!(t, "companies");
        assert_eq!(d["name"], "O'Brien, ' Ltd");
    }

    #[test]
    fn keys() {
        assert_eq!(key_of("daily_prices", &json!({"symbol": "ENGRO", "trade_date": "2026-12-04"})).as_deref(), Some("ENGRO|2026-12-04"));
        assert_eq!(key_of("companies", &json!({"symbol": "MEBL"})).as_deref(), Some("MEBL"));
        assert_eq!(key_of("unknown", &json!({})), None);
    }

    #[tokio::test]
    async fn memory_put_and_prefix() {
        put("daily_prices", vec![json!({"symbol": "AAA", "trade_date": "2026-01-02", "close": 2}), json!({"symbol": "AAA", "trade_date": "2026-01-01", "close": 1}), json!({"symbol": "AAB", "trade_date": "2026-01-01", "close": 9})]).await;
        let bars = prefix("daily_prices", "AAA|");
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[0]["close"], 1);
    }
}
