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
    /// When each row was first written (ms since epoch; for imported rows, PSX Lens's own `_creationTime`). Kept beside
    /// the rows, never inside them, so no answer shows it; lists that PSX Lens returned in insert order read it.
    created: HashMap<&'static str, HashMap<String, f64>>,
}

const BARS: &str = "daily_prices";

/// Goes up when stored market data really changes (a new price, payout, filing or news item); a write that only repeats
/// what is held, or moves nothing but a fetch time, leaves it. Cached pages built from an older version are stale.
static VERSION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub fn version() -> u64 {
    VERSION.load(std::sync::atomic::Ordering::Relaxed)
}

fn bump() {
    VERSION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// Bookkeeping tables: written on every run, never shown as market data.
const UNWATCHED: &[&str] = &["ingest_runs", "dataset_freshness"];

/// Fields that record when something was fetched or computed, not what it says.
const STAMPS: &[&str] = &["retrieved_at", "computed_at", "updated_at", "started_at", "finished_at", "ran_at", "loaded_at", "timestamp", "ts", "at"];

/// Same content, fetch and compute times aside (at any depth).
fn same_content(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            let keys = |m: &serde_json::Map<String, Value>| m.iter().filter(|(k, _)| !STAMPS.contains(&k.as_str())).count();
            keys(x) == keys(y) && x.iter().filter(|(k, _)| !STAMPS.contains(&k.as_str())).all(|(k, v)| y.get(k).is_some_and(|w| same_content(v, w)))
        }
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(v, w)| same_content(v, w)),
        _ => a == b,
    }
}

/// Same trading figures (NaN equals NaN: both mean "none").
fn same_bar(a: &Bar, b: &Bar) -> bool {
    let eq = |x: f64, y: f64| (x.is_nan() && y.is_nan()) || x == y;
    eq(a.o, b.o) && eq(a.h, b.h) && eq(a.l, b.l) && eq(a.c, b.c) && eq(a.v, b.v) && eq(a.vt, b.vt) && eq(a.adj, b.adj)
}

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
        let q = format!("ALTER TABLE {} ADD COLUMN IF NOT EXISTS ct double precision", sql_name(t));
        if let Err(e) = sqlx::query(sqlx::AssertSqlSafe(q)).execute(&db).await {
            tracing::warn!(error = %e, table = t, "psx schema ct");
        }
    }
    let mut loaded = 0usize;
    let mut sizes = serde_json::Map::new();
    for t in TABLES {
        let (mut rows_n, mut bytes) = (0usize, 0usize);
        // In pages of 5,000 by key, so a big table never sits in memory as JSON all at once.
        let mut after = String::new();
        loop {
            // Rows written before the ct column existed fall back to their last write time.
            let q = format!("SELECT id, doc, COALESCE(ct, extract(epoch FROM updated_at) * 1000)::float8 FROM {} WHERE id > $1 ORDER BY id LIMIT 5000", sql_name(t));
            let rows: Vec<(String, Value, f64)> = sqlx::query_as(sqlx::AssertSqlSafe(q)).bind(&after).fetch_all(&db).await.unwrap_or_default();
            let Some(last) = rows.last().map(|r| r.0.clone()) else { break };
            after = last;
            loaded += rows.len();
            rows_n += rows.len();
            bytes += rows.iter().map(|r| r.0.len() + r.1.to_string().len()).sum::<usize>();
            load_rows(t, rows);
        }
        sizes.insert(t.to_string(), serde_json::json!({ "rows": rows_n, "jsonMb": bytes / 1_000_000 }));
    }
    let sizes = Value::Object(sizes);
    tracing::info!(tables = %sizes, "psx: table sizes");
    crate::lastrun::note("psxTables", sizes);
    tracing::info!(rows = loaded, "psx: tables loaded into memory");
    let _ = DB.set(db);
}

fn load_rows(t: &'static str, rows: Vec<(String, Value, f64)>) {
    bump();
    {
        let mut st = STORE.write().unwrap();
        if t == BARS {
            for (k, v, _) in rows {
                let b = st.to_bar(&v);
                st.bars.insert(k, b);
            }
        } else {
            for (k, v, ct) in rows {
                st.created.entry(t).or_default().insert(k.clone(), ct);
                st.tables.entry(t).or_default().insert(k, Arc::new(v));
            }
        }
    }
}

fn static_name(table: &str) -> Option<&'static str> {
    TABLES.iter().copied().find(|t| *t == table)
}

/// Writes documents (insert or replace by natural key) to memory and Postgres. Returns how many were written.
/// A `_creationTime` field (an imported row's original time) is taken out of the document and kept as its first-write
/// time; otherwise a replaced row keeps its first-write time and a new row gets now.
pub async fn put(table: &str, docs: Vec<Value>) -> usize {
    let Some(t) = static_name(table) else { return 0 };
    let mut rows: Vec<(String, Value, Option<f64>)> = docs
        .into_iter()
        .filter_map(|mut d| {
            let ct = d.as_object_mut().and_then(|m| m.remove("_creationTime")).and_then(|v| v.as_f64());
            key_of(t, &d).map(|k| (k, d, ct))
        })
        .collect();
    if rows.is_empty() {
        return 0;
    }
    {
        let mut st = STORE.write().unwrap();
        let mut changed = false;
        if t == BARS {
            for (k, d, ct) in rows.iter_mut() {
                let b = st.to_bar(d);
                changed |= st.bars.get(k.as_str()).is_none_or(|old| !same_bar(old, &b));
                st.bars.insert(k.clone(), b);
                *ct = None;
            }
        } else {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as f64).unwrap_or(0.0);
            for (k, d, ct) in rows.iter_mut() {
                let created = st.created.entry(t).or_default();
                let first = ct.or_else(|| created.get(k.as_str()).copied()).unwrap_or(now);
                created.insert(k.clone(), first);
                *ct = Some(first);
                let tb = st.tables.entry(t).or_default();
                changed |= tb.get(k.as_str()).is_none_or(|old| !same_content(old, d));
                tb.insert(k.clone(), Arc::new(d.clone()));
            }
        }
        if changed && !UNWATCHED.contains(&t) {
            bump();
        }
    }
    if let Some(db) = DB.get() {
        for chunk in rows.chunks(1000) {
            let ids: Vec<&str> = chunk.iter().map(|(k, _, _)| k.as_str()).collect();
            let docs: Vec<&Value> = chunk.iter().map(|(_, d, _)| d).collect();
            let cts: Vec<Option<f64>> = chunk.iter().map(|(_, _, c)| *c).collect();
            let q = format!("INSERT INTO {} (id, doc, ct) SELECT * FROM UNNEST($1::text[], $2::jsonb[], $3::float8[]) ON CONFLICT (id) DO UPDATE SET doc = EXCLUDED.doc, ct = EXCLUDED.ct, updated_at = now()", sql_name(t));
            if let Err(e) = sqlx::query(sqlx::AssertSqlSafe(q)).bind(&ids).bind(&docs).bind(&cts).execute(db).await {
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
        if !UNWATCHED.contains(&t) && !keys.is_empty() {
            bump();
        }
        if t == BARS {
            for k in keys {
                st.bars.remove(k);
            }
        } else {
            if let Some(tb) = st.tables.get_mut(t) {
                for k in keys {
                    tb.remove(k);
                }
            }
            if let Some(c) = st.created.get_mut(t) {
                for k in keys {
                    c.remove(k);
                }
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

/// Every document of a table in first-write order (the order PSX Lens listed rows in), key order on ties.
pub fn all_ordered(table: &str) -> Vec<Arc<Value>> {
    ordered(table, "")
}

/// Documents whose key starts with a prefix, in first-write order (as PSX Lens's per-symbol indexes listed them).
pub fn prefix_ordered(table: &str, p: &str) -> Vec<Arc<Value>> {
    ordered(table, p)
}

fn ordered(table: &str, p: &str) -> Vec<Arc<Value>> {
    let st = STORE.read().unwrap();
    let Some(tb) = st.tables.get(table) else { return Vec::new() };
    let created = st.created.get(table);
    let mut rows: Vec<(f64, &String, &Arc<Value>)> = tb
        .range(p.to_string()..)
        .take_while(|(k, _)| k.starts_with(p))
        .map(|(k, v)| (created.and_then(|c| c.get(k)).copied().unwrap_or(f64::MAX), k, v))
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(b.1)));
    rows.into_iter().map(|(_, _, v)| v.clone()).collect()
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

/// Every bar as (date, symbol, close, volume), straight from the compact bars: no JSON document is made, so reading all
/// ~650K bars costs tens of MB, not the ~1 GB that turning each into a document took. A missing close reads as 0.
pub fn session_closes() -> Vec<(String, String, f64, Option<f64>)> {
    let st = STORE.read().unwrap();
    st.bars
        .iter()
        .map(|(k, b)| {
            let (sym, date) = k.split_once('|').unwrap_or((k.as_str(), ""));
            (date.to_string(), sym.to_string(), if b.c.is_nan() { 0.0 } else { b.c }, (!b.v.is_nan()).then_some(b.v))
        })
        .collect()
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
    let (mut i, mut last, mut ct) = (0usize, None::<String>, None::<f64>);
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
            b'0'..=b'9' | b'-' if ct.is_none() => {
                let start = i;
                while i < b.len() && matches!(b[i], b'0'..=b'9' | b'.' | b'-' | b'e' | b'E' | b'+') {
                    i += 1;
                }
                ct = std::str::from_utf8(&b[start..i]).ok().and_then(|n| n.parse().ok());
            }
            _ => i += 1,
        }
    }
    let mut doc: Value = serde_json::from_str(&last?).ok()?;
    // The row's original time travels in the document; store::put takes it out again.
    if let (Some(ct), Some(m)) = (ct, doc.as_object_mut()) {
        m.insert("_creationTime".into(), serde_json::json!(ct));
    }
    Some((table.to_string(), doc))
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
    async fn first_write_order_survives_and_stays_hidden() {
        let line = |id: &str, ct: f64| format!(r#"INSERT INTO "sectors" ("_id","_ct","doc") VALUES('sectors:{id}',{ct},'{{"slug":"ord-{id}","name":"N {id}"}}');"#);
        let docs: Vec<Value> = [line("b", 1.0), line("a", 2.0)].iter().map(|l| parse_d1_line(l).unwrap().1).collect();
        put("sectors", docs).await;
        put("sectors", vec![json!({"slug": "ord-b", "name": "N b2"})]).await;
        let got: Vec<String> = prefix_ordered("sectors", "ord-").iter().map(|d| d["slug"].as_str().unwrap().to_string()).collect();
        assert_eq!(got, ["ord-b", "ord-a"]);
        let b = get("sectors", "ord-b").unwrap();
        assert_eq!(b["name"], "N b2");
        assert!(b.get("_creationTime").is_none());
    }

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

#[cfg(test)]
mod session_closes_test {
    /// The compact read gives the same symbol, close and volume as the JSON documents, with a null close as 0.
    #[tokio::test]
    async fn same_as_documents() {
        super::put("daily_prices", vec![
            serde_json::json!({"symbol": "TSTA", "trade_date": "2026-12-10", "open": 1, "high": 2, "low": 1, "close": 1.5, "volume": 100}),
            serde_json::json!({"symbol": "TSTA", "trade_date": "2026-12-11", "close": null, "volume": null}),
        ])
        .await;
        let rows: Vec<_> = super::session_closes().into_iter().filter(|r| r.1 == "TSTA").collect();
        assert_eq!(rows, vec![("2026-12-10".to_string(), "TSTA".to_string(), 1.5, Some(100.0)), ("2026-12-11".to_string(), "TSTA".to_string(), 0.0, None)]);
        let doc = super::get("daily_prices", "TSTA|2026-12-10").unwrap();
        assert_eq!((doc["close"].as_f64(), doc["volume"].as_f64()), (Some(1.5), Some(100.0)));
    }
}

/// For /health: the PSX tables in memory (price bars compact, the other tables as JSON).
pub fn mem_stats() -> Vec<(&'static str, Value)> {
    let st = STORE.read().unwrap();
    let bars: usize = st
        .bars
        .iter()
        .map(|(k, b)| k.capacity() + std::mem::size_of::<Bar>() + 24 + b.retrieved_at.as_ref().map_or(0, |s| s.len()) + b.extra.as_ref().map_or(0, |x| crate::memreport::map_bytes(x)))
        .sum();
    let rows: usize = st.tables.values().map(|t| t.len()).sum();
    let tables: usize = st.tables.values().flat_map(|t| t.iter()).map(|(k, v)| k.capacity() + 48 + crate::memreport::value_bytes(v)).sum::<usize>()
        + st.created.values().map(|m| m.len() * 64).sum::<usize>();
    vec![("psxPriceBars", crate::memreport::line(st.bars.len(), bars)), ("psxTables", crate::memreport::line(rows, tables))]
}

#[cfg(test)]
mod version_tests {
    use serde_json::json;

    #[test]
    fn only_real_changes_count() {
        let a = json!({"symbol": "MEBL", "price": 540.0, "retrieved_at": "2026-12-14T10:00:00Z", "stats": {"pe": 10.9, "computed_at": "x"}});
        let same = json!({"symbol": "MEBL", "price": 540.0, "retrieved_at": "2026-12-14T10:10:00Z", "stats": {"pe": 10.9, "computed_at": "y"}});
        let moved = json!({"symbol": "MEBL", "price": 541.0, "retrieved_at": "2026-12-14T10:10:00Z", "stats": {"pe": 10.9}});
        assert!(super::same_content(&a, &same));
        assert!(!super::same_content(&a, &moved));
        assert!(!super::same_content(&a, &json!({"symbol": "MEBL", "price": 540.0, "extra": 1, "stats": {"pe": 10.9}})));
    }
}
