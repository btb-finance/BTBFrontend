//! PSX Lens market, price, dividend, filing and sector endpoints, ported from convex/api.ts (lines 1 to 1148) and
//! the matching routes of convex/http.ts. Every endpoint is a pure function over the in memory store that returns
//! the exact JSON body or `(status, error body)`; `routes()` mounts them on the original /v1 paths with the same
//! parameters, limits and cache-control headers.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Path, Query};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use regex::Regex;
use serde_json::{json, Map, Value};

use super::calendar::{self, is_trading_day, next_trading_day, previous_trading_day};
use super::eodcheck;
use super::explain::{self, WrapBar, WrapIndex, WrapMeta};
use super::metrics::{self, date10, js_round, num, round2, text};
use super::render::{self, ApiErrorCode, LiveCtx};
use super::store;
use crate::pools::num as jn;

pub type Res = Result<Value, (u16, Value)>;

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

fn err(code: ApiErrorCode, message: &str, symbol: Option<&str>) -> (u16, Value) {
    (render::status_for_code(code), render::error_body(code, message, symbol))
}

/// A JSON number the way JavaScript prints it (5 not 5.0); None is null.
fn nv(x: Option<f64>) -> Value {
    x.map(jn).unwrap_or(Value::Null)
}

/// `doc[key] ?? null`.
fn g(v: &Value, k: &str) -> Value {
    v.get(k).cloned().unwrap_or(Value::Null)
}

/// The document without Convex's bookkeeping fields.
fn stripped(v: &Value) -> Value {
    let mut c = v.clone();
    if let Some(m) = c.as_object_mut() {
        m.shift_remove("_id");
        m.shift_remove("_creationTime");
    }
    c
}

/// An object builder with JavaScript semantics: `raw` copies a field only when the document has it (an undefined
/// field is dropped from JSON), `nn` is `?? null`.
struct Obj(Map<String, Value>);

impl Obj {
    fn new() -> Self {
        Obj(Map::new())
    }
    fn raw(mut self, out: &str, src: &Value, key: &str) -> Self {
        if let Some(v) = src.get(key) {
            self.0.insert(out.to_string(), v.clone());
        }
        self
    }
    fn nn(mut self, out: &str, src: &Value, key: &str) -> Self {
        self.0.insert(out.to_string(), g(src, key));
        self
    }
    fn set(mut self, out: &str, v: Value) -> Self {
        self.0.insert(out.to_string(), v);
        self
    }
    fn done(self) -> Value {
        Value::Object(self.0)
    }
}

/// Approximation of `String.prototype.localeCompare` for the ASCII names and tickers PSX uses.
fn lc(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| b.cmp(a))
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// `Math.min(Math.max(Math.round(x ?? def), lo), hi)`.
fn clamp(x: Option<f64>, def: f64, lo: f64, hi: f64) -> usize {
    js_round(x.unwrap_or(def)).max(lo).min(hi) as usize
}

fn non_empty(s: Option<&str>) -> Option<&str> {
    s.filter(|x| !x.is_empty())
}

static DATE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}$").unwrap());

fn pkt_day(ts: &str) -> Option<String> {
    let ms = render::parse_ms(ts)? + 5 * 3_600_000;
    Some(chrono::DateTime::from_timestamp_millis(ms)?.format("%Y-%m-%d").to_string())
}

// ---------------------------------------------------------------------------
// Cached indexes over the two big tables (rebuilt when the row count changes or after a short while)
// ---------------------------------------------------------------------------

/// The closes of the sessions somebody asked for, as plain numbers. Every session at once took 45 MB and a third of a
/// second to gather again; one takes a fifth of a millisecond.
#[derive(Default)]
struct BarsByDate {
    by_date: Mutex<HashMap<String, Arc<Vec<WrapBar>>>>,
    /// Whether a day has bars, for days only asked about.
    known: Mutex<HashMap<String, bool>>,
}

impl BarsByDate {
    fn on(&self, date: &str) -> Arc<Vec<WrapBar>> {
        if let Some(b) = self.by_date.lock().unwrap().get(date) {
            return b.clone();
        }
        let b: Arc<Vec<WrapBar>> = Arc::new(store::session(date).into_iter().map(|(symbol, close, volume)| WrapBar { symbol, close, volume }).collect());
        self.by_date.lock().unwrap().insert(date.to_string(), b.clone());
        b
    }
}

/// The latest reading per index, and the last KSE-100 reading of each PKT day.
struct IndexView {
    latest: HashMap<String, Arc<Value>>,
    kse_by_day: HashMap<String, Arc<Value>>,
}

type Slot<T> = Mutex<Option<(usize, Instant, Arc<T>)>>;

fn cached<T>(slot: &'static Slot<T>, table: &str, ttl: Duration, build: impl FnOnce() -> T) -> Arc<T> {
    let n = store::count(table);
    {
        let g = slot.lock().unwrap();
        if let Some((count, at, v)) = g.as_ref()
            && *count == n
            && at.elapsed() < ttl
        {
            return v.clone();
        }
    }
    let v = Arc::new(build());
    *slot.lock().unwrap() = Some((n, Instant::now(), v.clone()));
    v
}

static BARS_SLOT: Slot<BarsByDate> = Mutex::new(None);
static INDEX_SLOT: Slot<IndexView> = Mutex::new(None);

fn bars_by_date() -> Arc<BarsByDate> {
    cached(&BARS_SLOT, "daily_prices", Duration::from_secs(120), BarsByDate::default)
}

fn index_view() -> Arc<IndexView> {
    cached(&INDEX_SLOT, "index_quotes", Duration::from_secs(30), || {
        let mut latest: HashMap<String, Arc<Value>> = HashMap::new();
        let mut kse: HashMap<String, Arc<Value>> = HashMap::new();
        for r in store::all("index_quotes") {
            let id = text(&r, "index_id").unwrap_or("").to_string();
            if id == "KSE100"
                && num(&r, "value").is_some()
                && let Some(day) = text(&r, "ts").and_then(pkt_day)
            {
                let newer = kse.get(&day).is_none_or(|old| text(&r, "ts").unwrap_or("") >= text(old, "ts").unwrap_or(""));
                if newer {
                    kse.insert(day, r.clone());
                }
            }
            let newer = latest.get(&id).is_none_or(|old| text(&r, "ts").unwrap_or("") >= text(old, "ts").unwrap_or(""));
            if newer {
                latest.insert(id, r);
            }
        }
        IndexView { latest, kse_by_day: kse }
    })
}

// ---------------------------------------------------------------------------
// JSON shapes
// ---------------------------------------------------------------------------

/// Each bar's change against the exchange's own previous close (`ldcp`, from the daily summary), else against the previous bar when
/// that is the previous trading session. `session_gap` marks a bar whose previous session is not stored, so the change is not
/// measured against an old price; the gaps are also listed on their own.
fn annotate_changes(data: &mut [Value], src: &[Value]) -> Vec<Value> {
    let mut gaps = Vec::new();
    for i in 0..data.len() {
        let date = src[i].get("trade_date").and_then(|d| d.as_str()).unwrap_or("").to_string();
        let close = num(&src[i], "close");
        let ldcp = num(&src[i], "ldcp").filter(|l| *l > 0.0);
        let mut contiguous = None;
        let mut prev_bar_close = None;
        if i > 0 {
            let pd = src[i - 1].get("trade_date").and_then(|d| d.as_str()).unwrap_or("");
            contiguous = Some(calendar::previous_trading_day(&date) == pd);
            if contiguous == Some(true) {
                prev_bar_close = num(&src[i - 1], "close");
            } else {
                let mut missing = 0;
                let mut x = calendar::next_trading_day(pd);
                while x.as_str() < date.as_str() && missing < 500 {
                    missing += 1;
                    x = calendar::next_trading_day(&x);
                }
                gaps.push(json!({"after": pd, "before": date, "missing_sessions": missing}));
            }
        }
        let prev = ldcp.or(prev_bar_close);
        let change = match (close, prev) {
            (Some(c), Some(p)) if p > 0.0 => jn(js_round((c / p - 1.0) * 10000.0) / 100.0),
            _ => Value::Null,
        };
        if let Some(m) = data[i].as_object_mut() {
            m.insert("previous_close".into(), prev.map(jn).unwrap_or(Value::Null));
            m.insert("change_pct".into(), change);
            m.insert("session_gap".into(), contiguous.map(|c| json!(!c)).unwrap_or(Value::Null));
        }
    }
    gaps
}

fn price_json(p: &Value) -> Value {
    Obj::new()
        .raw("date", p, "trade_date")
        .raw("open", p, "open")
        .raw("high", p, "high")
        .raw("low", p, "low")
        .raw("close", p, "close")
        .raw("volume", p, "volume")
        .nn("value_traded", p, "value_traded")
        .nn("adjusted_close", p, "adjusted_close")
        .nn("ldcp", p, "ldcp")
        .raw("source", p, "source")
        .nn("retrieved_at", p, "retrieved_at")
        .done()
}

fn dividend_kind(t: Option<&str>) -> &'static str {
    match t.unwrap_or("").to_lowercase().as_str() {
        "special" => "special_cash",
        "bonus" => "bonus",
        "right" => "right",
        _ => "ordinary_cash",
    }
}

fn first_present(d: &Value, keys: &[&str]) -> Value {
    for k in keys {
        match d.get(*k) {
            Some(v) if !v.is_null() => return v.clone(),
            _ => {}
        }
    }
    Value::Null
}

fn dividend_json(d: &Value) -> Value {
    Obj::new()
        .nn("fiscal_year", d, "fiscal_year")
        .nn("period", d, "period")
        .set("type", json!(dividend_kind(text(d, "dividend_type"))))
        .raw("dps", d, "dps")
        .raw("percent", d, "percent")
        .raw("announced_date", d, "announced_date")
        .set("ex_date", first_present(d, &["ex_date", "book_closure_from"]))
        .nn("book_closure_from", d, "book_closure_from")
        .nn("book_closure_to", d, "book_closure_to")
        .set("book_closure_date", first_present(d, &["book_closure_date", "book_closure_from"]))
        .nn("payment_date", d, "payment_date")
        .set("is_special", json!(text(d, "dividend_type").is_some_and(|t| t.to_lowercase() == "special")))
        .nn("raw", d, "raw")
        .done()
}

fn announcement_json(a: &Value) -> Value {
    Obj::new()
        .raw("symbol", a, "symbol")
        .raw("date", a, "announcement_date")
        .raw("published_at", a, "announcement_date")
        .nn("event_date", a, "event_date")
        .raw("title", a, "title")
        .nn("type", a, "category")
        .raw("source_name", a, "source")
        .nn("source_url", a, "source_url")
        .nn("document_url", a, "doc_url")
        .set("is_primary_source", json!(true))
        .done()
}

fn financial_json(f: &Value) -> Value {
    Obj::new()
        .raw("statement_type", f, "statement_type")
        .raw("period", f, "period_label")
        .raw("period_label", f, "period_label")
        .raw("period_type", f, "period_type")
        .nn("period_start", f, "period_start")
        .nn("period_end", f, "period_end")
        .nn("is_audited", f, "audited")
        .nn("audited", f, "audited")
        .raw("revenue", f, "revenue")
        .raw("net_profit", f, "net_profit")
        .raw("profit_after_tax", f, "net_profit")
        .raw("eps", f, "eps")
        .nn("operating_cash_flow", f, "operating_cash_flow")
        .nn("capex", f, "capex")
        .nn("total_debt", f, "debt")
        .nn("cash", f, "cash")
        .nn("equity", f, "equity")
        .nn("assets", f, "assets")
        .set("dividends", Value::Null)
        .raw("source", f, "source")
        .nn("source_url", f, "source_url")
        .nn("retrieved_at", f, "retrieved_at")
        .done()
}

// ---------------------------------------------------------------------------
// Market status, snapshot, summary
// ---------------------------------------------------------------------------

/// GET /v1/market/status. api.psxlens.com answered this at its edge, in this envelope (kept for existing clients).
pub fn market_status() -> Res {
    let st = calendar::status();
    let pick = |k: &str| st.get(k).cloned().unwrap_or(Value::Null);
    Ok(serde_json::json!({
        "data": {
            "timezone": pick("timezone"), "now": pick("now"), "state": pick("state"), "is_open": pick("is_open"),
            "is_trading_day": pick("is_trading_day"), "holiday_name": pick("holiday_name"),
            "last_trading_day": pick("last_trading_day"), "next_trading_day": pick("next_trading_day"), "current_session": pick("current_session"),
            "computed_on": "btb-api",
        },
        "metadata": { "source": "computed", "status": "fresh" },
    }))
}

pub fn market_snapshot() -> Res {
    let status = calendar::status();
    let view = index_view();
    let mut indices: Vec<Value> = Vec::new();
    for idx in store::all("market_indices") {
        let id = text(&idx, "index_id").unwrap_or("");
        let Some(latest) = view.latest.get(id) else { continue };
        let mut r = stripped(latest);
        // The feed publishes the level and the point change but no percentage: derive it from the previous level.
        let value = num(latest, "value");
        let change = num(latest, "change");
        let mut change_pct = num(latest, "change_pct");
        if change_pct.is_none()
            && let (Some(v), Some(c)) = (value, change)
        {
            let previous = v - c;
            if previous != 0.0 {
                change_pct = Some(c / previous * 100.0);
            }
        }
        if let Some(m) = r.as_object_mut() {
            m.insert("change_pct".into(), nv(change_pct));
            m.insert("name".into(), match idx.get("name") {
                Some(n) if !n.is_null() => n.clone(),
                _ => g(&idx, "index_id"),
            });
        }
        indices.push(r);
    }
    let quotes = store::all("quotes");
    let (mut advancing, mut declining, mut unchanged, mut untraded) = (0i64, 0i64, 0i64, 0i64);
    let (mut volume, mut value, mut value_known) = (0.0f64, 0.0f64, 0i64);
    for q in &quotes {
        let c = num(q, "change").or_else(|| match (num(q, "price"), num(q, "ldcp")) {
            (Some(p), Some(l)) => Some(p - l),
            _ => None,
        });
        match c {
            None => untraded += 1,
            Some(c) if c > 0.0 => advancing += 1,
            Some(c) if c < 0.0 => declining += 1,
            Some(_) => unchanged += 1,
        }
        volume += num(q, "volume").unwrap_or(0.0);
        if let Some(v) = num(q, "value_traded") {
            value += v;
            value_known += 1;
        }
    }
    let freshness: Vec<Value> = store::all_ordered("dataset_freshness")
        .iter()
        .filter(|r| !text(r, "dataset").unwrap_or("").starts_with("discover"))
        .map(|r| stripped(r))
        .collect();
    Ok(json!({
        "status": status,
        "indices": indices,
        "breadth": {
            "advancing": advancing,
            "advancers": advancing,
            "declining": declining,
            "decliners": declining,
            "unchanged": unchanged,
            "untraded": untraded,
            "total": quotes.len(),
            "volume": jn(volume),
            // A zero here means "not published", not "nothing traded".
            "value": if value_known > 0 { jn(value) } else { Value::Null },
            "value_symbols": value_known,
        },
        "quote_count": quotes.len(),
        "freshness": freshness,
        "contact": render::contact_email(),
    }))
}

/// The day's closing sheet: every share that traded in the latest session, by sector.
pub fn market_summary() -> Res {
    let quotes = store::all("quotes");
    let stats: HashMap<String, Arc<Value>> = store::all("screener_stats")
        .into_iter()
        .filter_map(|r| text(&r, "symbol").map(|s| (s.to_string(), r.clone())))
        .collect();
    let day = |q: &Value| -> String {
        let s = match text(q, "timestamp") {
            Some(t) => t,
            None => text(q, "retrieved_at").unwrap_or(""),
        };
        date10(s)
    };
    let session = quotes.iter().map(|q| day(q)).fold(String::new(), |m, d| if d > m { d } else { m });

    struct Group {
        id: Value,
        name: String,
        rows: Vec<(String, Value, f64)>,
    }
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Group> = HashMap::new();
    let (mut advancing, mut declining, mut unchanged, mut not_traded) = (0i64, 0i64, 0i64, 0i64);
    let mut volume = 0.0f64;
    for q in &quotes {
        let price = num(q, "price");
        if session.is_empty() || day(q) != session || price.is_none() {
            not_traded += 1;
            continue;
        }
        let price = price.unwrap();
        let sym = text(q, "symbol").unwrap_or("");
        let m = stats.get(sym);
        let ldcp = num(q, "ldcp");
        let change = num(q, "change").or_else(|| ldcp.map(|l| price - l));
        // quotes.change_pct is stored as a fraction; the percentage comes from the change over the previous close.
        let change_pct = match (change, ldcp) {
            (Some(c), Some(l)) if l != 0.0 => Some(c / l * 100.0),
            _ => num(q, "change_pct").map(|c| if c.abs() <= 1.0 { c * 100.0 } else { c }),
        };
        match change {
            None => unchanged += 1,
            Some(c) if c == 0.0 => unchanged += 1,
            Some(c) if c > 0.0 => advancing += 1,
            Some(_) => declining += 1,
        }
        let vol = num(q, "volume");
        volume += vol.unwrap_or(0.0);
        let name = m
            .and_then(|m| text(m, "sector"))
            .or_else(|| text(q, "sector_name"))
            .unwrap_or("Other")
            .to_string();
        let sector_id = m.and_then(|m| text(m, "sector_id")).map(str::to_string);
        let key = sector_id.clone().unwrap_or_else(|| name.clone());
        if !groups.contains_key(&key) {
            order.push(key.clone());
            groups.insert(key.clone(), Group { id: sector_id.map(Value::String).unwrap_or(Value::Null), name: name.clone(), rows: vec![] });
        }
        let row = json!({
            "symbol": g(q, "symbol"),
            "name": m.map(|m| g(m, "name")).unwrap_or(Value::Null),
            "ldcp": g(q, "ldcp"),
            "open": g(q, "open"),
            "high": g(q, "high"),
            "low": g(q, "low"),
            "close": jn(price),
            "change": nv(change.map(round2)),
            "change_pct": nv(change_pct.map(round2)),
            "volume": g(q, "volume"),
        });
        groups.get_mut(&key).unwrap().rows.push((sym.to_string(), row, vol.unwrap_or(0.0)));
    }
    let mut list: Vec<Group> = order.into_iter().filter_map(|k| groups.remove(&k)).collect();
    list.sort_by(|a, b| lc(&a.name, &b.name));
    let sectors: Vec<Value> = list
        .into_iter()
        .map(|mut gp| {
            gp.rows.sort_by(|a, b| lc(&a.0, &b.0));
            let vol: f64 = gp.rows.iter().map(|r| r.2).sum();
            let count = gp.rows.len();
            json!({
                "id": gp.id,
                "name": gp.name,
                "rows": gp.rows.into_iter().map(|r| r.1).collect::<Vec<_>>(),
                "count": count,
                "volume": jn(vol),
            })
        })
        .collect();
    Ok(json!({
        "session_date": if session.is_empty() { Value::Null } else { Value::String(session) },
        "status": calendar::status(),
        "totals": {
            "traded": advancing + declining + unchanged,
            "advancing": advancing,
            "declining": declining,
            "unchanged": unchanged,
            "not_traded": not_traded,
            "volume": jn(volume),
        },
        "sectors": sectors,
        "source": "PSX company pages, delayed; one quote per share per session",
        "attribution": "Data: PSX Lens (psxlens.com), CC BY 4.0",
    }))
}

// ---------------------------------------------------------------------------
// Market wrap
// ---------------------------------------------------------------------------

fn has_bars(idx: &BarsByDate, date: &str) -> bool {
    if let Some(&k) = idx.known.lock().unwrap().get(date) {
        return k;
    }
    let has = store::has_session(date);
    idx.known.lock().unwrap().insert(date.to_string(), has);
    has
}

/// The latest trading day on or before `from` that has bars, looking back up to `days` calendar days.
fn session_on_or_before(idx: &BarsByDate, from: &str, days: usize) -> Option<String> {
    let mut d = if is_trading_day(from) { from.to_string() } else { previous_trading_day(from) };
    for _ in 0..days {
        if has_bars(idx, &d) {
            return Some(d);
        }
        d = previous_trading_day(&d);
    }
    None
}

fn wrap_for(date: &str) -> Res {
    let idx = bars_by_date();
    let bars = idx.on(date);
    if bars.is_empty() {
        return Err(err(ApiErrorCode::DataNotFound, &format!("no bars on record for {date}"), Some(date)));
    }
    let Some(previous_date) = session_on_or_before(&idx, &previous_trading_day(date), 10) else {
        return Err(err(ApiErrorCode::DataNotFound, &format!("no session before {date} to compare with"), Some(date)));
    };
    let prev = idx.on(&previous_date);
    let stat_of: HashMap<String, Arc<Value>> = store::all("screener_stats")
        .into_iter()
        .filter_map(|r| text(&r, "symbol").map(|s| (s.to_string(), r.clone())))
        .collect();
    let mut meta: HashMap<String, WrapMeta> = HashMap::new();
    for c in store::all("companies") {
        let Some(sym) = text(&c, "symbol") else { continue };
        let st = stat_of.get(sym);
        let from_stat = |k: &str| st.and_then(|s| text(s, k));
        let kse100 = st
            .and_then(|s| s.get("inside_kse100").filter(|v| !v.is_null()))
            .or_else(|| c.get("kse100"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        meta.insert(
            sym.to_string(),
            WrapMeta {
                name: from_stat("name").or(text(&c, "name")).map(str::to_string),
                sector: from_stat("sector").or(text(&c, "sector_name")).map(str::to_string),
                kse100,
                equity: explain::is_ordinary_share(sym, text(&c, "instrument_kind")),
            },
        );
    }
    let view = index_view();
    let kse = view.kse_by_day.get(date).and_then(|k| num(k, "value").map(|v| WrapIndex { value: v, change: num(k, "change") }));
    let mut wrap = explain::build_wrap(date, &previous_date, &bars, &prev, &meta, kse.as_ref());
    // The 20 sessions before this one, for "busier or quieter than usual".
    let mut recent: Vec<f64> = Vec::new();
    let mut d = previous_date.clone();
    let mut misses = 0;
    while recent.len() < 20 && misses < 10 {
        let b = idx.on(&d);
        if b.is_empty() {
            misses += 1;
        } else {
            recent.push(explain::session_value(&b, &meta));
            misses = 0;
        }
        d = previous_trading_day(&d);
    }
    let line = explain::activity_line(explain::session_value(&bars, &meta), &recent);
    let next = next_trading_day(date);
    if let Some(m) = wrap.as_object_mut() {
        if let (Some(l), Some(Value::Array(a))) = (line, m.get_mut("analysis")) {
            a.insert(0, Value::String(l));
        }
        m.insert("next_date".into(), if has_bars(&idx, &next) { Value::String(next) } else { Value::Null });
        m.insert("page_url".into(), json!(format!("https://psxlens.com/market-wrap/{date}")));
        m.insert("source".into(), json!("Daily closing prices from PSX; delayed. Not investment advice."));
        m.insert("attribution".into(), json!("Data: PSX Lens (psxlens.com), CC BY 4.0"));
    }
    Ok(wrap)
}

/// One session in plain words; `date` omitted (or empty) means the latest session on record.
pub fn market_wrap(date: Option<&str>) -> Res {
    let asked = date.map(str::trim).filter(|d| !d.is_empty());
    if let Some(a) = asked
        && !DATE_RE.is_match(a)
    {
        return Err(err(ApiErrorCode::InvalidRequest, "date must be YYYY-MM-DD", Some(a)));
    }
    let date = match asked {
        Some(a) => a.to_string(),
        None => match session_on_or_before(&bars_by_date(), &calendar::today(), 10) {
            Some(d) => d,
            None => return Err(err(ApiErrorCode::DataNotFound, "no session on record", None)),
        },
    };
    if !is_trading_day(&date) {
        return Err(err(ApiErrorCode::DataNotFound, &format!("{date} was not a trading day"), Some(&date)));
    }
    wrap_for(&date)
}

/// Sessions with a wrap, newest first.
pub fn market_wraps(limit: Option<f64>) -> Res {
    let limit = clamp(limit, 30.0, 1.0, 250.0);
    let idx = bars_by_date();
    let mut dates: Vec<String> = Vec::new();
    let mut d = session_on_or_before(&idx, &calendar::today(), 10);
    let mut misses = 0;
    while let Some(cur) = d {
        if dates.len() >= limit || misses >= 10 {
            break;
        }
        if has_bars(&idx, &cur) {
            dates.push(cur.clone());
            misses = 0;
        } else {
            misses += 1;
        }
        d = Some(previous_trading_day(&cur));
    }
    let data: Vec<Value> = dates.iter().map(|d| json!({"date": d, "page_url": format!("https://psxlens.com/market-wrap/{d}")})).collect();
    Ok(json!({"data": data, "count": dates.len()}))
}

// ---------------------------------------------------------------------------
// Quotes
// ---------------------------------------------------------------------------

/// The stored quote with its freshness class.
pub fn quote_with_status(symbol: &str) -> Option<Value> {
    let q = store::get("quotes", symbol)?;
    let mut q = stripped(&q);
    let status = render::classify_data_status(text(&q, "retrieved_at").unwrap_or(""), now_ms(), true);
    q.as_object_mut()?.insert("data_status".into(), json!(status));
    Some(q)
}

pub fn list_quotes() -> Res {
    let now = now_ms();
    let data: Vec<Value> = store::all("quotes")
        .iter()
        .map(|q| {
            let mut q = stripped(q);
            let status = render::classify_data_status(text(&q, "retrieved_at").unwrap_or(""), now, true);
            if let Some(m) = q.as_object_mut() {
                m.insert("data_status".into(), json!(status));
            }
            render::quote_json(&q)
        })
        .collect();
    Ok(json!({"data": data}))
}

/// The session a quote belongs to, and the close of the session before it.
pub fn live_for_corporate_action(q: &Value) -> LiveCtx {
    let session = text(q, "timestamp").filter(|t| !t.is_empty()).map(date10);
    let mut live = LiveCtx { session: session.clone(), ldcp: num(q, "ldcp"), prev_close: None, prev_date: None };
    if let Some(s) = session
        && text(q, "marker").unwrap_or("").to_uppercase() == "XD"
    {
        let sym = text(q, "symbol").unwrap_or("");
        let bars = store::prefix("daily_prices", &format!("{sym}|"));
        if let Some(bar) = bars.iter().rev().find(|b| text(b, "trade_date").unwrap_or("") < s.as_str()) {
            live.prev_close = num(bar, "close");
            live.prev_date = text(bar, "trade_date").map(str::to_string);
        }
    }
    live
}

pub fn get_quote(symbol: &str) -> Res {
    let Some(sym) = render::normalize_symbol(symbol) else {
        return Err(err(ApiErrorCode::InvalidSymbol, &format!("invalid symbol {symbol}"), Some(symbol)));
    };
    let Some(mut q) = quote_with_status(&sym) else {
        return Err(err(ApiErrorCode::DataNotFound, &format!("quote {sym} not found"), Some(&sym)));
    };
    if text(&q, "data_status") == Some("unverified") {
        return Err(err(ApiErrorCode::DataUnverified, "latest psx quote could not be verified", Some(&sym)));
    }
    let status = calendar::status();
    let divs = store::prefix("dividends", &format!("{sym}|"));
    let ca = render::corporate_action_for(text(&q, "marker"), &divs, &calendar::today(), &live_for_corporate_action(&q));
    q.as_object_mut().unwrap().insert("corporate_action".into(), ca);
    let mut out = render::quote_json(&q);
    if let Some(m) = out.as_object_mut() {
        m.insert(
            "market".into(),
            json!({
                "status": g(&status, "state"),
                "is_open": g(&status, "is_open"),
                "is_trading_day": g(&status, "is_trading_day"),
                "timezone": "Asia/Karachi",
                "exchange": "psx",
            }),
        );
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Price history
// ---------------------------------------------------------------------------

/// The newest `limit` bars of the window, oldest first. A date_to without a date_from is ignored, as it always was.
fn price_rows(symbol: &str, from: Option<&str>, to: Option<&str>, limit: usize) -> Vec<Arc<Value>> {
    let from = non_empty(from);
    let to = non_empty(to);
    let rows: Vec<Arc<Value>> = store::prefix("daily_prices", &format!("{symbol}|"))
        .into_iter()
        .filter(|r| {
            let d = text(r, "trade_date").unwrap_or("");
            match (from, to) {
                (Some(f), Some(t)) => d >= f && d <= t,
                (Some(f), None) => d >= f,
                (None, Some(t)) => d <= t,
                _ => true,
            }
        })
        .collect();
    let skip = rows.len().saturating_sub(limit);
    rows.into_iter().skip(skip).collect()
}

/// The day adjustment factors start being recorded (first XD/XB/XR captured).
const ADJUSTMENT_COVERAGE_START: &str = "2026-11-09";

/// Rows with `adjusted_close`: every bar before an ex-event times that event's factor.
fn adjusted_rows(symbol: &str, rows: &[Arc<Value>]) -> (Vec<Value>, Value) {
    let mut events: Vec<(String, f64, Value)> = store::prefix("corporate_actions", &format!("{symbol}|"))
        .iter()
        .filter_map(|a| {
            let date = text(a, "effective_date").filter(|d| !d.is_empty())?;
            let factor = a.get("details").and_then(|d| num(d, "factor"))?;
            (factor > 0.0 && factor < 1.0).then(|| (date.to_string(), factor, g(a, "action_type")))
        })
        .collect();
    events.sort_by(|a, b| a.0.cmp(&b.0));
    let out: Vec<Value> = rows
        .iter()
        .map(|r| {
            let mut f = 1.0;
            let d = text(r, "trade_date").unwrap_or("");
            for e in &events {
                if d < e.0.as_str() {
                    f *= e.1;
                }
            }
            let mut r = stripped(r);
            let adj = num(&r, "close").map(|c| js_round(c * f * 100.0) / 100.0);
            if let Some(m) = r.as_object_mut() {
                m.insert("adjusted_close".into(), nv(adj));
            }
            r
        })
        .collect();
    let adjustment = json!({
        "events": events.iter().map(|e| json!({"date": e.0, "type": e.2, "factor": jn(e.1)})).collect::<Vec<_>>(),
        "coverage_start": ADJUSTMENT_COVERAGE_START,
        "note": format!("adjusted_close back-adjusts for dividends, bonus and rights issues that went ex on or after {ADJUSTMENT_COVERAGE_START}, using PSX's reference price. Events before that date are not adjusted."),
    });
    (out, adjustment)
}

/// Days back for each named range; None is year to date.
fn range_days(range: &str) -> Option<Option<i64>> {
    Some(match range {
        "1M" => Some(31),
        "3M" => Some(92),
        "6M" => Some(184),
        "YTD" => None,
        "1Y" => Some(366),
        "5Y" => Some(1827),
        "MAX" => Some(100000),
        _ => return None,
    })
}

pub fn get_price_history(symbol: &str, date_from: Option<&str>, date_to: Option<&str>, limit: Option<f64>, range: Option<&str>) -> Res {
    let Some(sym) = render::normalize_symbol(symbol) else {
        return Err(err(ApiErrorCode::InvalidSymbol, &format!("invalid symbol {symbol}"), Some(symbol)));
    };
    if store::get("companies", &sym).is_none() {
        return Err(err(ApiErrorCode::DataNotFound, &format!("company {sym} not found"), Some(&sym)));
    }
    let limit = clamp(limit, 30.0, 1.0, 5000.0);
    let mut from: Option<String> = non_empty(date_from).map(str::to_string);
    let range = non_empty(range).map(|r| r.to_uppercase());
    if let Some(spec) = range.as_deref().and_then(range_days) {
        let today = calendar::today();
        from = Some(match spec {
            None => format!("{}-01-01", &today[..4]),
            Some(n) => calendar::add_days(&today, -n),
        });
    }
    let raw = price_rows(&sym, from.as_deref(), date_to, limit);
    let (rows, adjustment) = adjusted_rows(&sym, &raw);
    let first = rows.first();
    let last = rows.last();
    let closes: Vec<f64> = rows.iter().filter_map(|r| num(r, "close")).collect();
    let window = match (first, last) {
        (Some(f), Some(l)) if rows.len() >= 2 && num(f, "close").is_some_and(|c| c > 0.0) => {
            let (fc, lc_) = (num(f, "close").unwrap(), num(l, "close").unwrap_or(f64::NAN));
            json!({
                "from": g(f, "trade_date"),
                "to": g(l, "trade_date"),
                "open": jn(fc),
                "close": jn(lc_),
                "low": if closes.is_empty() { Value::Null } else { jn(closes.iter().cloned().fold(f64::INFINITY, f64::min)) },
                "high": if closes.is_empty() { Value::Null } else { jn(closes.iter().cloned().fold(f64::NEG_INFINITY, f64::max)) },
                "change_pct": jn(js_round((lc_ - fc) / fc * 10000.0) / 100.0),
            })
        }
        _ => Value::Null,
    };
    let mut data: Vec<Value> = rows.iter().map(price_json).collect();
    let history_gaps = annotate_changes(&mut data, &rows);
    Ok(json!({
        "symbol": sym,
        "data": data,
        "history_gaps": history_gaps,
        "count": rows.len(),
        "range": range.map(Value::String).unwrap_or(Value::Null),
        "window": window,
        "order": "oldest_first",
        "date_format": "ISO-8601",
        "adjusted": false,
        "adjustment": adjustment,
        "high_low_note": "high/low are null when the PSX EOD feed did not publish them; close/open/volume are always from that feed",
    }))
}

/// The `?symbols=` of the bulk route: normalised, de-duplicated, at least one and at most 25.
pub fn bulk_symbols(raw: &str) -> Result<Vec<String>, (u16, Value)> {
    let mut symbols: Vec<String> = Vec::new();
    for s in raw.split(',') {
        if let Some(n) = render::normalize_symbol(s)
            && !symbols.contains(&n)
        {
            symbols.push(n);
        }
    }
    if symbols.is_empty() {
        return Err(err(ApiErrorCode::InvalidRequest, "pass ?symbols=HUBC,OGDC,ABL", None));
    }
    if symbols.len() > 25 {
        return Err(err(ApiErrorCode::InvalidRequest, "at most 25 symbols per bulk prices request", None));
    }
    Ok(symbols)
}

pub fn list_prices_bulk(symbols: &[String], date_from: Option<&str>, date_to: Option<&str>, limit: Option<f64>) -> Res {
    let limit = clamp(limit, 30.0, 1.0, 500.0);
    let mut data = Map::new();
    let mut missing: Vec<String> = Vec::new();
    for s in symbols {
        let rows = price_rows(s, date_from, date_to, limit);
        if rows.is_empty() {
            missing.push(s.clone());
        } else {
            data.insert(s.clone(), json!({"symbol": s, "data": rows.iter().map(|r| price_json(r)).collect::<Vec<_>>(), "count": rows.len()}));
        }
    }
    let returned = data.len();
    let mut o = Map::new();
    o.insert("data".into(), Value::Object(data));
    o.insert("missing".into(), json!(missing));
    o.insert("requested".into(), json!(symbols.len()));
    o.insert("returned".into(), json!(returned));
    o.insert("order".into(), json!("oldest_first"));
    o.insert("adjusted".into(), json!(false));
    Ok(Value::Object(o))
}

// ---------------------------------------------------------------------------
// Financials, dividends, corporate actions
// ---------------------------------------------------------------------------

static YEAR_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([0-9]{4})").unwrap());
static Q_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)Q([0-9])").unwrap());

pub fn get_financials(symbol: &str) -> Res {
    let Some(sym) = render::normalize_symbol(symbol) else {
        return Err(err(ApiErrorCode::InvalidSymbol, &format!("invalid symbol {symbol}"), Some(symbol)));
    };
    let rows = store::prefix_ordered("financials", &format!("{sym}|"));
    // Oldest first within each kind: annual by year, quarters by year then quarter.
    let key = |r: &Value| -> f64 {
        let p = text(r, "period_label").or(text(r, "period")).unwrap_or("");
        let y: f64 = YEAR_RE.captures(p).and_then(|c| c[1].parse().ok()).unwrap_or(0.0);
        let q: f64 = Q_RE.captures(p).and_then(|c| c[1].parse().ok()).unwrap_or(0.0);
        (if text(r, "period_type") == Some("annual") { 0.0 } else { 1.0 }) * 1e6 + y * 10.0 + q
    };
    let mut sorted: Vec<&Arc<Value>> = rows.iter().collect();
    sorted.sort_by(|a, b| key(a).total_cmp(&key(b)));
    Ok(json!({
        "symbol": sym,
        "units": {"currency": "PKR", "scale": "millions", "note": "revenue, profit, cash flow and balance-sheet figures are in millions of rupees; eps is in rupees per share"},
        "data": sorted.iter().map(|r| financial_json(r)).collect::<Vec<_>>(),
    }))
}

/// Withholding tax on cash dividends: 15% for a filer on the Active Taxpayers List, 30% for a non-filer.
fn after_tax(dps: Option<f64>, yield_pct: Option<f64>) -> Value {
    let at = |rate: f64| {
        json!({
            "rate_pct": jn(rate * 100.0),
            "dps_12m": nv(dps.map(|d| round2(d * (1.0 - rate)))),
            "yield_pct": nv(yield_pct.map(|y| round2(y * (1.0 - rate)))),
        })
    };
    json!({
        "filer": at(0.15),
        "non_filer": at(0.3),
        "note": "Withholding tax on cash dividends: 15% for filers on the Active Taxpayers List, 30% for non-filers. Some companies (for example power producers) are taxed at other rates; check your broker statement.",
    })
}

pub fn get_dividends(symbol: &str) -> Res {
    let Some(sym) = render::normalize_symbol(symbol) else {
        return Err(err(ApiErrorCode::InvalidSymbol, &format!("invalid symbol {symbol}"), Some(symbol)));
    };
    let rows = store::prefix("dividends", &format!("{sym}|"));
    let quote = store::get("quotes", &sym);
    let as_of = quote.as_ref().and_then(|q| text(q, "timestamp")).filter(|t| !t.is_empty()).map(date10).unwrap_or_else(calendar::today);
    let trailing = metrics::trailing_dps(&rows, &as_of);
    let y_raw = metrics::dividend_yield(quote.as_ref().and_then(|q| num(q, "price")), trailing);
    let yield_pct = y_raw.map(|y| js_round(y * 10000.0) / 100.0);
    let (avg, growth, consistency, years_covered) = metrics::five_year_dps_stats(&rows, &as_of);
    // Listed as PSX Lens did: in the order the payouts were recorded.
    let history: Vec<Value> = store::prefix_ordered("dividends", &format!("{sym}|")).iter().map(|r| dividend_json(r)).collect();
    let fy = metrics::five_year_history(&rows);
    Ok(json!({
        "symbol": sym,
        "trailing_dps": nv(trailing),
        "trailing_12m_dps": nv(trailing),
        "trailing_yield_pct": nv(yield_pct),
        // What lands in the account after withholding tax (filer on the ATL vs not).
        "after_tax": after_tax(trailing, yield_pct),
        "five_year_average_dps": nv(avg),
        "five_year_dividend_growth": nv(growth),
        "five_year_dividend_consistency": nv(consistency),
        "five_year": {
            "years_paid": fy.iter().filter(|y| y.total_dps > 0.0).count(),
            "years_covered": years_covered,
            "cagr_pct": nv(growth.map(|g| js_round(g * 10000.0) / 100.0)),
            "payout_ratio_avg": null,
            "years_paid_in_window": nv(consistency.map(|c| js_round(c * years_covered as f64))),
            "data_coverage_start": metrics::DIVIDEND_COVERAGE_START,
        },
        "five_year_history": fy.iter().map(|y| json!({
            "fiscal_year": y.fiscal_year,
            "ordinary_dps": jn(y.ordinary_dps),
            "special_dps": jn(y.special_dps),
            "total_dps": jn(y.total_dps),
            "payout_ratio": nv(y.payout_ratio),
        })).collect::<Vec<_>>(),
        "history": history.clone(),
        "data": history,
    }))
}

struct Payout {
    json: Value,
    symbol: String,
    ex_date: String,
    eligible: bool,
    days_until_ex: Option<i64>,
    payout_yield: Option<f64>,
}

fn median2(xs: &[f64]) -> Option<f64> {
    if xs.is_empty() {
        return None;
    }
    let mut a = xs.to_vec();
    a.sort_by(|x, y| x.total_cmp(y));
    let m = a.len() / 2;
    Some(js_round((if a.len() % 2 == 1 { a[m] } else { (a[m - 1] + a[m]) / 2.0 }) * 100.0) / 100.0)
}

/// Dividends whose entitlement date has not passed (and, with `past_days`, those that recently did), market wide.
pub fn upcoming_dividends(days: Option<f64>, limit: Option<f64>, past_days: Option<f64>, inside_kse100: Option<bool>) -> Res {
    let today = calendar::today();
    let horizon = clamp(days, 120.0, 1.0, 400.0) as i64;
    let limit = clamp(limit, 100.0, 1.0, 300.0);
    let past = clamp(past_days, 0.0, 0.0, 400.0) as i64;
    let end_str = calendar::add_days(&today, horizon);
    let start_str = calendar::add_days(&today, -past);
    let only_kse = inside_kse100 == Some(true);
    let kse_of = |c: Option<&Arc<Value>>| c.and_then(|c| c.get("kse100")).and_then(|v| v.as_bool()).unwrap_or(false);

    let rows = store::all("dividends");
    let mut out: Vec<Payout> = Vec::new();
    for d in &rows {
        // The entitlement date PSX publishes: book_closure_from is present most often; ex_date equals it.
        let closure = first_present(d, &["book_closure_from", "book_closure_date"]);
        let ex = first_present(d, &["ex_date"]);
        let ex_date = match (&ex, &closure) {
            (Value::String(e), _) => e.clone(),
            (_, Value::String(c)) => c.clone(),
            _ => continue,
        };
        if ex_date.is_empty() || ex_date.as_str() < start_str.as_str() || ex_date.as_str() > end_str.as_str() {
            continue;
        }
        let sym = text(d, "symbol").unwrap_or("");
        let quote = store::get("quotes", sym);
        let company = store::get("companies", sym);
        if only_kse && !kse_of(company.as_ref()) {
            continue;
        }
        let price = quote.as_ref().and_then(|q| num(q, "price").or(num(q, "ldcp")));
        let dps = num(d, "dps");
        let payout_yield = match (dps, price) {
            (Some(dp), Some(p)) if p > 0.0 => Some(dp / p * 100.0),
            _ => None,
        };
        let days_until_ex = metrics::days_between(&ex_date, &today);
        let eligible = today.as_str() < ex_date.as_str();
        let row = Obj::new()
            .set("symbol", g(d, "symbol"))
            .set("name", company.as_ref().map(|c| g(c, "name")).unwrap_or(Value::Null))
            .set("sector", company.as_ref().map(|c| g(c, "sector_name")).unwrap_or(Value::Null))
            .set("inside_kse100", json!(kse_of(company.as_ref())))
            .raw("announced_date", d, "announced_date")
            .set("ex_date", json!(ex_date))
            .raw("book_closure_from", d, "book_closure_from")
            .raw("book_closure_to", d, "book_closure_to")
            .set("dps", nv(dps))
            .set("percent_of_face", g(d, "percent"))
            .raw("period", d, "period")
            .raw("fiscal_year", d, "fiscal_year")
            .raw("dividend_type", d, "dividend_type")
            .set("is_special", json!(d.get("is_special").and_then(|v| v.as_bool()).unwrap_or(false)))
            .set("price", nv(price))
            .set("payout_yield_pct", nv(payout_yield.map(round2)))
            // Buy on or before this day and the shares carry the dividend; from the ex date they do not.
            .set("last_buy_date", json!(previous_trading_day(&ex_date)))
            .set("eligible_if_bought_today", json!(eligible))
            .set("days_until_ex", days_until_ex.map(|n| json!(n)).unwrap_or(Value::Null))
            .done();
        out.push(Payout {
            json: row,
            symbol: sym.to_string(),
            ex_date,
            eligible,
            days_until_ex,
            payout_yield: payout_yield.map(round2),
        });
    }
    out.sort_by(|a, b| a.ex_date.cmp(&b.ex_date).then_with(|| lc(&a.symbol, &b.symbol)));

    // Shares PSX marks ex-dividend in the latest session; the amount is implied when not recorded.
    let all_quotes = store::all("quotes");
    let latest_session: Option<String> = all_quotes
        .iter()
        .filter_map(|q| text(q, "timestamp").filter(|t| !t.is_empty()).map(date10))
        .max();
    let xd: Vec<&Arc<Value>> = all_quotes
        .iter()
        .filter(|q| text(q, "marker").unwrap_or("").to_uppercase() == "XD" && text(q, "timestamp").filter(|t| !t.is_empty()).map(date10) == latest_session)
        .collect();
    let mut just_ex: Vec<(f64, Value)> = Vec::new();
    let mut still_xd = 0;
    for q in xd {
        let sym = text(q, "symbol").unwrap_or("");
        let company = store::get("companies", sym);
        if only_kse && !kse_of(company.as_ref()) {
            continue;
        }
        let divs: Vec<Arc<Value>> = rows.iter().filter(|d| text(d, "symbol") == Some(sym)).cloned().collect();
        let ca = render::corporate_action_for(text(q, "marker"), &divs, &today, &live_for_corporate_action(q));
        if ca.get("ex_date").is_none_or(|v| v.is_null()) {
            still_xd += 1;
            continue;
        }
        let cap = num(q, "market_cap_m");
        just_ex.push((
            cap.unwrap_or(0.0),
            json!({
                "symbol": g(q, "symbol"),
                "name": company.as_ref().map(|c| g(c, "name")).unwrap_or(Value::Null),
                "inside_kse100": kse_of(company.as_ref()),
                "ex_date": g(&ca, "ex_date"),
                "cash_dividend": g(&ca, "cash_dividend"),
                "cash_dividend_source": g(&ca, "cash_dividend_source"),
                "price": g(q, "price"),
                "market_cap_m": g(q, "market_cap_m"),
            }),
        ));
    }
    just_ex.sort_by(|a, b| b.0.total_cmp(&a.0));

    let open: Vec<&Payout> = out.iter().filter(|d| d.eligible).collect();
    let recent: Vec<&Payout> = out.iter().filter(|d| !d.eligible).rev().collect();
    let last90 = recent.iter().filter(|d| d.days_until_ex.is_some_and(|n| n >= -90)).count();
    let most_recent_ex = recent.first().map(|d| d.ex_date.clone());
    let payout_yields: Vec<f64> = recent.iter().filter_map(|d| d.payout_yield).collect();
    let mut largest: Vec<&&Payout> = recent.iter().filter(|d| d.payout_yield.is_some()).collect();
    largest.sort_by(|a, b| b.payout_yield.unwrap().total_cmp(&a.payout_yield.unwrap()));
    let records_through = rows.iter().fold(None::<String>, |m, d| match text(d, "announced_date").filter(|a| !a.is_empty()) {
        Some(a) if m.as_deref().is_none_or(|m| a > m) => Some(a.to_string()),
        _ => m,
    });
    let jsons = |v: &[&Payout]| -> Vec<Value> { v.iter().take(limit).map(|p| p.json.clone()).collect() };
    Ok(json!({
        "as_of": today,
        "is_trading_day": is_trading_day(&today),
        "horizon_days": horizon,
        "past_days": past,
        "count": out.len(),
        "data": out.iter().take(limit).map(|p| p.json.clone()).collect::<Vec<_>>(),
        // Still open to a new buyer, soonest deadline first.
        "open": jsons(&open),
        // Already ex (within past_days), newest first.
        "recent": jsons(&recent),
        // Marked ex-dividend by PSX in the latest session (biggest first).
        "just_ex": just_ex.into_iter().map(|j| j.1).collect::<Vec<_>>(),
        // Shares PSX still tags XD from an earlier ex-date we do not hold.
        "still_xd_unknown_date": still_xd,
        // The newest payout announcement we hold: lists after it are incomplete.
        "records_through": records_through,
        "summary": {
            "open_count": open.len(),
            "next_last_buy_date": open.first().map(|d| g(&d.json, "last_buy_date")).unwrap_or(Value::Null),
            "recent_count": recent.len(),
            "ex_last_90_days": last90,
            "ex_last_90_days_pct": if recent.is_empty() { json!(0) } else { jn(js_round(last90 as f64 / recent.len() as f64 * 100.0)) },
            "most_recent_ex_date": most_recent_ex,
            "most_recent_ex_symbols": match &most_recent_ex {
                Some(m) => recent.iter().filter(|d| &d.ex_date == m).map(|d| d.symbol.clone()).collect::<Vec<_>>(),
                None => vec![],
            },
            "median_payout_yield_pct": nv(median2(&payout_yields)),
            "largest_vs_price": largest.iter().take(14).map(|d| json!({
                "symbol": d.symbol,
                "ex_date": d.ex_date,
                "payout_yield_pct": nv(d.payout_yield),
            })).collect::<Vec<_>>(),
        },
        "note": "eligibility follows the ex date published by PSX. buying on or after the ex date does not carry the payout.",
    }))
}

pub fn get_actions(symbol: &str) -> Res {
    let Some(sym) = render::normalize_symbol(symbol) else {
        return Err(err(ApiErrorCode::InvalidSymbol, &format!("invalid symbol {symbol}"), Some(symbol)));
    };
    let data: Vec<Value> = store::prefix("corporate_actions", &format!("{sym}|")).iter().map(|r| stripped(r)).collect();
    Ok(json!({"symbol": sym, "data": data}))
}

// ---------------------------------------------------------------------------
// Announcements and news
// ---------------------------------------------------------------------------

/// Newest first by a date field; rows with no date go last, like Convex's descending index.
fn newest_first(mut rows: Vec<Arc<Value>>, field: &str) -> Vec<Arc<Value>> {
    rows.sort_by(|a, b| text(a, field).cmp(&text(b, field)));
    rows.reverse();
    rows
}

pub fn list_announcements(symbol: Option<&str>, limit: Option<f64>, cursor: Option<&str>) -> Res {
    let limit = clamp(limit, 50.0, 1.0, 500.0);
    let offset = cursor.and_then(|c| c.trim().parse::<f64>().ok()).filter(|n| n.is_finite() && *n > 0.0).map(|n| n as usize).unwrap_or(0);
    let symbol = non_empty(symbol);
    let (rows, norm) = match symbol {
        Some(s) => {
            let Some(sym) = render::normalize_symbol(s) else {
                return Err(err(ApiErrorCode::InvalidSymbol, &format!("invalid symbol {s}"), Some(s)));
            };
            (newest_first(store::prefix_ordered("announcements", &format!("{sym}|")), "announcement_date"), Some(sym))
        }
        None => (newest_first(store::all_ordered("announcements"), "announcement_date"), None),
    };
    let page: Vec<Value> = rows.iter().take(offset + limit).skip(offset).map(|r| announcement_json(&stripped(r))).collect();
    let mut out = Map::new();
    if let Some(n) = norm {
        out.insert("symbol".into(), json!(n));
    }
    out.insert("total".into(), json!(page.len()));
    out.insert("data".into(), Value::Array(page));
    // JSON key order of the original: symbol, data, total.
    let total = out.shift_remove("total").unwrap();
    out.insert("total".into(), total);
    Ok(Value::Object(out))
}

pub fn list_news(limit: Option<f64>, symbol: Option<&str>) -> Res {
    let limit = clamp(limit, 50.0, 1.0, 500.0);
    let rows: Vec<Arc<Value>> = match non_empty(symbol) {
        Some(s) => match render::normalize_symbol(s) {
            Some(sym) => newest_first(store::all_ordered("news").into_iter().filter(|n| text(n, "symbol") == Some(sym.as_str())).collect(), "published"),
            None => vec![],
        },
        None => newest_first(store::all_ordered("news"), "published"),
    };
    Ok(json!({"data": rows.iter().take(limit).map(|r| stripped(r)).collect::<Vec<_>>()}))
}

// ---------------------------------------------------------------------------
// Sectors
// ---------------------------------------------------------------------------

pub fn list_sectors() -> Res {
    let rows = store::all_ordered("sectors");
    if !rows.is_empty() {
        let data: Vec<Value> = rows.iter().map(|r| json!({"id": g(r, "slug"), "name": g(r, "name")})).collect();
        return Ok(json!({"data": data}));
    }
    // The sector list has not been built yet: the companies name every sector.
    let mut names: Vec<(String, String)> = Vec::new();
    for c in store::all("companies") {
        if let Some(id) = text(&c, "sector_id").filter(|i| !i.is_empty() && *i != "unknown")
            && !names.iter().any(|n| n.0 == id)
        {
            names.push((id.to_string(), text(&c, "sector_name").unwrap_or(id).to_string()));
        }
    }
    names.sort_by(|a, b| lc(&a.1, &b.1));
    Ok(json!({"data": names.into_iter().map(|(id, name)| json!({"id": id, "name": name})).collect::<Vec<_>>()}))
}

/// (slug, name) of a sector: the sector list, else any company filed under it.
fn load_sector(id: &str) -> Option<(Value, Value)> {
    if let Some(row) = store::get("sectors", id) {
        return Some((g(&row, "slug"), g(&row, "name")));
    }
    let c = store::all("companies").into_iter().find(|c| text(c, "sector_id") == Some(id))?;
    let name = match c.get("sector_name") {
        Some(n) if !n.is_null() => n.clone(),
        _ => json!(id),
    };
    Some((json!(id), name))
}

fn sector_not_found(id: &str) -> (u16, Value) {
    err(ApiErrorCode::DataNotFound, &format!("sector {id} not found"), None)
}

pub fn get_sector(id: &str) -> Res {
    let (slug, name) = load_sector(id).ok_or_else(|| sector_not_found(id))?;
    let valuation = match store::get("sector_stats", id) {
        Some(st) => {
            let mut m = Map::new();
            m.insert("sector_id".into(), g(&st, "sector_id"));
            if let Some(s) = st.get("stats").and_then(|s| s.as_object()) {
                for (k, v) in s {
                    m.insert(k.clone(), v.clone());
                }
            }
            Value::Object(m)
        }
        None => Value::Null,
    };
    Ok(json!({"sector": {"id": slug, "name": name}, "valuation": valuation}))
}

pub fn get_sector_valuation(id: &str) -> Res {
    let (slug, name) = load_sector(id).ok_or_else(|| sector_not_found(id))?;
    let stats = store::get("sector_stats", id);
    let s = stats.as_ref().and_then(|st| st.get("stats")).cloned().unwrap_or(Value::Null);
    let pick = |k: &str| g(&s, k);
    let computed_at = match s.get("computed_at") {
        Some(v) if !v.is_null() => v.clone(),
        _ => stats.as_ref().map(|st| g(st, "computed_at")).unwrap_or(Value::Null),
    };
    Ok(json!({
        "sector": {"id": slug, "name": name},
        "company_count": pick("company_count"),
        "median_pe": pick("median_pe"),
        "median_pb": pick("median_pb"),
        "median_roe": pick("median_roe"),
        "median_dividend_yield": pick("median_dividend_yield"),
        "median_market_cap": pick("median_market_cap"),
        "valid_pe_company_count": pick("valid_pe_company_count"),
        "valid_pb_company_count": pick("valid_pb_company_count"),
        "computed_at": computed_at,
    }))
}

pub fn get_peers(id: &str) -> Res {
    let (slug, name) = load_sector(id).ok_or_else(|| sector_not_found(id))?;
    let mut out: Vec<Value> = Vec::new();
    for c in store::all("companies").iter().filter(|c| text(c, "sector_id") == Some(id)).take(500) {
        let sym = text(c, "symbol").unwrap_or("");
        let q = quote_with_status(sym);
        let divs = store::prefix("dividends", &format!("{sym}|"));
        let fins = store::prefix_ordered("financials", &format!("{sym}|"));
        let ratios = metrics::compute_ratios_json(c, q.as_ref(), &divs, &fins);
        let price = q.as_ref().and_then(|q| num(q, "price"));
        out.push(json!({
            "symbol": g(c, "symbol"),
            "name": g(c, "name"),
            "sector_id": g(c, "sector_id"),
            "inside_kse100": g(c, "kse100"),
            "price": nv(price),
            "previous_close": nv(q.as_ref().and_then(|q| num(q, "ldcp"))),
            "change_pct": nv(q.as_ref().and_then(|q| num(q, "change_pct")).map(|c| js_round(c * 10000.0) / 100.0)),
            "pe_ttm": nv(ratios.pe),
            "pb": nv(ratios.pb),
            "roe": nv(ratios.roe),
            "dividend_yield": nv(ratios.dividend_yield.map(|y| js_round(y * 10000.0) / 100.0)),
            "market_cap": nv(q.as_ref().and_then(|q| metrics::market_cap(q, c))),
        }));
    }
    Ok(json!({"sector": {"id": slug, "name": name}, "peers": out}))
}

fn median(xs: &[f64]) -> Option<f64> {
    if xs.is_empty() {
        return None;
    }
    let mut a = xs.to_vec();
    a.sort_by(|x, y| x.total_cmp(y));
    let m = a.len() / 2;
    Some(if a.len() % 2 == 1 { a[m] } else { (a[m - 1] + a[m]) / 2.0 })
}

fn slugify(name: &str) -> String {
    let mut s = String::new();
    let mut dash = false;
    for ch in name.to_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            if dash && !s.is_empty() {
                s.push('-');
            }
            dash = false;
            s.push(ch);
        } else {
            dash = true;
        }
    }
    s
}

static INSTRUMENT_SYM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(R1$|R2$|R3$|CPS$|PRS$)").unwrap());
static INSTRUMENT_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(\(Right|\(PRS)").unwrap());

/// Every sector with its medians, breadth and (for the sector asked about) constituents.
pub fn sector_board(sector: Option<&str>) -> Res {
    let rows_all = store::all("screener_stats");
    let sectors = store::all("sectors");
    let ts_by: HashMap<String, Option<String>> =
        store::all("quotes").iter().filter_map(|q| Some((text(q, "symbol")?.to_string(), text(q, "timestamp").map(str::to_string)))).collect();
    let today = calendar::today();
    // Medians speak for stocks that trade; a suspended line's years-old price would skew them.
    let rows: Vec<&Arc<Value>> = rows_all
        .iter()
        .filter(|r| {
            let ts = ts_by.get(text(r, "symbol").unwrap_or("")).and_then(|t| t.as_deref());
            metrics::trading_status(ts, &today).trading_status != "not_trading"
        })
        .collect();
    let id_by_name: HashMap<String, Value> = sectors.iter().map(|s| (text(s, "name").unwrap_or("").to_uppercase(), g(s, "slug"))).collect();

    let mut order: Vec<String> = Vec::new();
    let mut grouped: HashMap<String, Vec<&Arc<Value>>> = HashMap::new();
    for r in rows {
        let Some(sec) = text(r, "sector").filter(|s| !s.is_empty()) else { continue };
        let is_instrument = INSTRUMENT_SYM.is_match(text(r, "symbol").unwrap_or("")) || INSTRUMENT_NAME.is_match(text(r, "name").unwrap_or(""));
        if num(r, "price").is_none() || is_instrument {
            continue;
        }
        if !grouped.contains_key(sec) {
            order.push(sec.to_string());
        }
        grouped.entry(sec.to_string()).or_default().push(r);
    }

    let mut out: Vec<(Option<f64>, usize, Value)> = Vec::new();
    for name in order {
        let members = &grouped[&name];
        let id = id_by_name.get(&name.to_uppercase()).cloned().unwrap_or_else(|| json!(slugify(&name)));
        let changes: Vec<f64> = members.iter().filter_map(|m| num(m, "daily_change_pct")).collect();
        let pes: Vec<f64> = members.iter().filter_map(|m| num(m, "pe_ttm").or(num(m, "pe"))).filter(|v| *v > 0.0).collect();
        let ylds: Vec<f64> = members.iter().filter_map(|m| num(m, "dividend_yield")).collect();
        let mut by_cap: Vec<&&Arc<Value>> = members.iter().collect();
        by_cap.sort_by(|a, b| num(b, "market_cap").unwrap_or(0.0).total_cmp(&num(a, "market_cap").unwrap_or(0.0)));
        let leaders: Vec<Value> = by_cap
            .iter()
            .filter(|m| num(m, "market_cap").is_some())
            .take(3)
            .map(|m| {
                json!({
                    "symbol": g(m, "symbol"),
                    "name": g(m, "name"),
                    "price": g(m, "price"),
                    "change_pct": g(m, "daily_change_pct"),
                    "market_cap": nv(num(m, "market_cap").map(|c| c * 1_000_000.0)),
                    "avg_value_traded_30d": g(m, "avg_value_traded_30d"),
                })
            })
            .collect();
        let median_change = median(&changes).map(round2);
        let total_cap = members.iter().fold(0.0, |a, m| a + num(m, "market_cap").unwrap_or(0.0)) * 1_000_000.0;
        let wanted = sector.is_some_and(|s| !s.is_empty() && (id.as_str() == Some(s) || s == name));
        let constituents = if wanted {
            // The same order as by_cap, with every member (not only those with a market cap).
            Value::Array(
                by_cap
                    .iter()
                    .map(|m| {
                        json!({
                            "symbol": g(m, "symbol"),
                            "name": g(m, "name"),
                            "price": g(m, "price"),
                            "change_pct": g(m, "daily_change_pct"),
                            "pe": nv(num(m, "pe_ttm").or(num(m, "pe"))),
                            "dividend_yield_pct": g(m, "dividend_yield"),
                            "market_cap": nv(num(m, "market_cap").map(|c| c * 1_000_000.0)),
                            "inside_kse100": json!(m.get("inside_kse100").and_then(|v| v.as_bool()).unwrap_or(false)),
                        })
                    })
                    .collect(),
            )
        } else {
            Value::Null
        };
        out.push((
            median_change,
            members.len(),
            json!({
                "id": id,
                "name": name,
                "plain_name": explain::plain_sector(Some(&name)),
                "leaders": leaders,
                "company_count": members.len(),
                "median_change_pct": nv(median_change),
                "median_pe": nv(median(&pes).map(round2)),
                "median_dividend_yield_pct": nv(median(&ylds).map(round2)),
                // screener_stats reports market cap in millions of rupees.
                "total_market_cap": jn(total_cap),
                "advancing": members.iter().filter(|m| num(m, "daily_change_pct").unwrap_or(0.0) > 0.0).count(),
                "declining": members.iter().filter(|m| num(m, "daily_change_pct").unwrap_or(0.0) < 0.0).count(),
                "constituents": constituents,
            }),
        ));
    }
    out.sort_by(|a, b| b.0.unwrap_or(-999.0).total_cmp(&a.0.unwrap_or(-999.0)));
    let company_count: usize = out.iter().map(|o| o.1).sum();
    let data: Vec<Value> = out.into_iter().map(|o| o.2).collect();
    Ok(json!({
        "data": data.clone(),
        "sector_count": data.len(),
        "company_count": company_count,
        "note": "medians computed by psx lens across the latest screener snapshot. the exchange publishes sector membership, not sector valuations.",
    }))
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

/// Cache-control classes of convex/lib/httputil.ts.
#[derive(Clone, Copy)]
enum Cache {
    Status,
    Quote,
    Reference,
}

fn request_id(h: &HeaderMap) -> String {
    match h.get("x-request-id").and_then(|v| v.to_str().ok()).filter(|v| !v.trim().is_empty()) {
        Some(v) => v.to_string(),
        None => {
            let mut b = [0u8; 16];
            let _ = getrandom::fill(&mut b);
            format!("req_{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>())
        }
    }
}

fn respond(h: &HeaderMap, cache: Cache, r: Res) -> Response {
    let (status, body, cc) = match r {
        Ok(v) => (
            200,
            v,
            match cache {
                Cache::Status => "public, max-age=15, s-maxage=30, stale-while-revalidate=60",
                Cache::Quote => "public, max-age=30, s-maxage=60, stale-while-revalidate=300",
                Cache::Reference => "public, max-age=120, s-maxage=300, stale-while-revalidate=3600",
            },
        ),
        Err((s, v)) => (s, v, "no-store"),
    };
    let mut resp = (StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), crate::psx::js_numbers(body).to_string()).into_response();
    let hs = resp.headers_mut();
    hs.insert("content-type", HeaderValue::from_static("application/json"));
    hs.insert("cache-control", HeaderValue::from_static(cc));
    if let Ok(v) = HeaderValue::from_str(&request_id(h)) {
        hs.insert("x-request-id", v);
    }
    resp
}

// ---- End of day data for scanners: one call for every stock, one session for every stock, and when the day is final ----

/// The instruments a scanner screens:
/// - `listed` (default): every listed instrument regardless of kind
/// - `equities`: ordinary listed shares only (`eligible == true`)
/// - `scanner` (alias `tradeable`): ordinary shares, ETFs, GEM Board companies, and preference shares
///   (excludes debt/Sukuk/TFCs/T-Bills, rights, placeholder shells, and delisted/suspended listings).
fn scan_symbols(scope: &str) -> Vec<(String, String)> {
    symbols_by_listing(scope, true)
}

/// The scope's symbols that are listed now, or (`listed` false) the ones that are suspended, delisted or renamed now.
fn symbols_by_listing(scope: &str, listed: bool) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = store::all("companies")
        .iter()
        .filter(|c| (text(c, "listing_status") == Some("listed")) == listed)
        .filter(|c| match scope {
            "equities" if listed => c.get("eligible").and_then(|x| x.as_bool()) == Some(true),
            "equities" => text(c, "instrument_kind").unwrap_or("ordinary") == "ordinary",
            "scanner" | "tradeable" => matches!(text(c, "instrument_kind").unwrap_or("ordinary"), "ordinary" | "etf" | "gem" | "preference"),
            _ => true,
        })
        .filter_map(|c| Some((text(c, "symbol")?.to_string(), text(c, "instrument_kind").unwrap_or("ordinary").to_string())))
        .collect();
    v.sort();
    v.dedup_by(|a, b| a.0 == b.0);
    v
}

/// The scanner's shares, and the ones of the same kinds that are suspended now.
pub fn scanner_and_suspended() -> Vec<String> {
    let suspended = symbols_by_listing("scanner", false).into_iter().filter(|(s, _)| store::get("companies", s).is_some_and(|c| text(&c, "listing_status") == Some("suspended")));
    scan_symbols("scanner").into_iter().chain(suspended).map(|(s, _)| s).collect()
}

/// Marks each row of the scanner's day and says why every other share has no usable candle.
fn add_statuses(out: &mut Value, d: &str, is_final: bool) {
    let mut missing: Vec<Value> = Vec::new();
    let mut have = std::collections::HashSet::new();
    for r in out["data"].as_array_mut().into_iter().flatten() {
        let sym = text(r, "symbol").unwrap_or("").to_string();
        if r["complete"] == json!(true) {
            r["status"] = json!("TRADED");
        } else if num(r, "volume") == Some(0.0) {
            r["status"] = json!("UNKNOWN_UNVERIFIED");
            missing.push(json!({"symbol": sym, "date": d, "status": "UNKNOWN_UNVERIFIED", "reason": "An older record without volume: it does not show whether the share traded.", "evidence": {"source": r["source"]}}));
        } else {
            let gone: Vec<&str> = ["open", "high", "low", "close", "volume"].into_iter().filter(|k| num(r, k).is_none()).collect();
            let why = if gone.is_empty() { "The source's prices do not fit together (high and low must hold the open and the close).".to_string() } else { format!("The source has no {} for this session.", gone.join(", ")) };
            r["status"] = json!("INCOMPLETE_DATA");
            missing.push(json!({"symbol": sym, "date": d, "status": "INCOMPLETE_DATA", "reason": why, "evidence": {"source": r["source"]}}));
        }
        have.insert(sym);
    }
    let no_bar: Vec<String> = out["no_bar"].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(String::from)).collect();
    for s in scanner_and_suspended().into_iter().filter(|s| !have.contains(s)) {
        let mut st = eodcheck::status(&s, d, is_final);
        // Suspended shares are outside `expected`, so count + no_bar still adds up.
        st["in_expected"] = json!(no_bar.binary_search(&s).is_ok());
        missing.push(st);
    }
    missing.sort_by(|a, b| text(a, "symbol").cmp(&text(b, "symbol")));
    let mut counts = std::collections::BTreeMap::from([("TRADED", have.len() - missing.iter().filter(|m| m.get("in_expected").is_none()).count())]);
    for k in ["VERIFIED_NO_TRADE", "SUSPENDED_HALTED", "MISSING_SOURCE_DATA", "INCOMPLETE_DATA", "UNKNOWN_UNVERIFIED"] {
        counts.insert(k, missing.iter().filter(|m| text(m, "status") == Some(k)).count());
    }
    out["status_counts"] = json!(counts);
    out["symbol_status"] = json!(missing);
}

/// A candle a scanner can use: every field present, prices above zero, high and low really bounding the open and close
/// (or PSX retained the previous close `ldcp` under Chapter 19, Clause 19.1(a) while `open` is inside `[low, high]`).
/// When a historical row has no stored `ldcp`, falls back to `prev_close` (the prior trading session's close).
fn candle_ok(r: &Value, prev_close: Option<f64>) -> bool {
    let (Some(o), Some(h), Some(l), Some(c), Some(v)) = (num(r, "open"), num(r, "high"), num(r, "low"), num(r, "close"), num(r, "volume")) else { return false };
    let eps = 1e-9;
    let ref_close = num(r, "ldcp").filter(|x| *x > 0.0).or_else(|| prev_close.filter(|x| *x > 0.0));
    let carry_forward = ref_close.is_some_and(|ldcp| (c - ldcp).abs() <= eps);
    let close_in_range = (h + eps >= c && l <= c + eps) || carry_forward;
    o > 0.0 && h > 0.0 && l > 0.0 && c > 0.0 && v > 0.0 && h + eps >= l && h + eps >= o && l <= o + eps && close_in_range
}

/// One symbol's candles as parallel arrays: the compact shape for a download of every stock.
fn columns(rows: &[Arc<Value>]) -> Value {
    let col = |k: &str| rows.iter().map(|r| r.get(k).cloned().unwrap_or(Value::Null)).collect::<Vec<_>>();
    json!({ "date": rows.iter().map(|r| g(r, "trade_date")).collect::<Vec<_>>(), "open": col("open"), "high": col("high"), "low": col("low"), "close": col("close"), "volume": col("volume") })
}

/// The session whose bars a scanner wants now: today once the market has opened, else the last trading day.
fn eod_session() -> String {
    let today = calendar::today();
    let after_open = calendar::pkt_now().format("%H%M").to_string().as_str() >= "0915";
    if is_trading_day(&today) && after_open { today } else { calendar::last_trading_day(&previous_trading_day(&today)) }
}

/// `/v1/eod/status`: is the final data for the latest session in yet. `final` turns true once PSX's end of day file for that
/// session has been loaded completely: that file lists every symbol that traded, so the session is whole (`bars_in_final_file`
/// says how many). A stock that did not trade has no bar on that day.
pub fn eod_status() -> Res {
    let session = eod_session();
    let fresh = store::get("dataset_freshness", "prices_mkt_summary");
    let loaded_through = fresh.as_ref().and_then(|f| text(f, "updated_at").map(String::from)).unwrap_or_default();
    let file = store::get("dataset_freshness", "eod_last_file");
    let status = calendar::status();
    let closed = status["state"] != "open";
    let is_final = !loaded_through.is_empty() && loaded_through.as_str() >= session.as_str() && closed;
    let file_for_session = file.as_ref().filter(|f| text(f, "session") == Some(session.as_str()));
    let symbols = scan_symbols("equities");
    let with_bar = symbols.iter().filter(|(s, _)| store::get("daily_prices", &format!("{s}|{session}")).is_some()).count();
    let scanner_syms = scan_symbols("scanner");
    let scanner_with_bar = scanner_syms.iter().filter(|(s, _)| store::get("daily_prices", &format!("{s}|{session}")).is_some()).count();
    Ok(json!({
        "session": session,
        "final": is_final,
        "final_loaded_at": if is_final { file_for_session.and_then(|f| f.get("loaded_at").cloned()).unwrap_or(Value::Null) } else { Value::Null },
        "bars_in_final_file": if is_final { file_for_session.and_then(|f| f.get("bars").cloned()).unwrap_or(Value::Null) } else { Value::Null },
        "market_state": status["state"],
        "equities_expected": symbols.len(),
        "equities_with_bar": with_bar,
        "scanner_expected": scanner_syms.len(),
        "scanner_with_bar": scanner_with_bar,
        "last_final_session": if loaded_through.is_empty() { Value::Null } else { json!(loaded_through) },
        "expected_final_after": "16:30 Asia/Karachi on trading days (the market closes at 15:30; PSX publishes its end of day file after that)",
        "final_means": "PSX's end of day file for this session was loaded completely. A few shares that trade are not in that file, so their bars come from PSX's company pages soon after. Before final=true any bar for the session is provisional (from the company pages) and must not be used for indicators.",
    }))
}

/// `/v1/eod/day/{date}`: every symbol's bar for one session in one call, with its previous close and change. `expected` counts
/// the symbols of the scope and `no_bar` names the ones without a bar, so count + no_bar always adds up to expected. A share that
/// traded that day but is suspended, delisted or renamed now is included (its `listing_status` says so), so past days stay whole.
pub fn eod_day(date: &str, scope: &str) -> Res {
    static ISO_DATE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{4}-\d{2}-\d{2}$").unwrap());
    let d = date10(date);
    if d.len() != 10 || !ISO_DATE_RE.is_match(&d) {
        return Err(err(ApiErrorCode::InvalidRequest, "date must look like 2026-12-08", None));
    }
    let prev_d = previous_trading_day(&d);
    let mut rows: Vec<Value> = Vec::new();
    let mut no_bar: Vec<String> = Vec::new();
    let mut symbols = scan_symbols(scope);
    // Dead shares carry old filler rows without volume: only real trades bring one back.
    symbols.extend(symbols_by_listing(scope, false).into_iter().filter(|(s, _)| store::get("daily_prices", &format!("{s}|{d}")).is_some_and(|b| num(&b, "volume").is_some_and(|v| v > 0.0))));
    symbols.sort();
    let expected = symbols.len();
    for (sym, kind) in symbols {
        let Some(b) = store::get("daily_prices", &format!("{sym}|{d}")) else {
            no_bar.push(sym);
            continue;
        };
        let company = store::get("companies", &sym);
        let of_company = |k: &str| company.as_ref().map(|c| g(c, k)).unwrap_or(Value::Null);
        // The exchange's own previous close when the file carried it, else the previous session's close.
        let ldcp = num(&b, "ldcp")
            .filter(|l| *l > 0.0)
            .or_else(|| store::get("daily_prices", &format!("{sym}|{prev_d}")).and_then(|p| num(&p, "close")));
        let close = num(&b, "close");
        rows.push(json!({
            "symbol": sym, "kind": kind, "date": d, "open": g(&b, "open"), "high": g(&b, "high"), "low": g(&b, "low"), "close": g(&b, "close"), "volume": g(&b, "volume"),
            "previous_close": ldcp.map(jn).unwrap_or(Value::Null),
            "change_pct": match (close, ldcp) { (Some(c), Some(l)) => jn(js_round((c / l - 1.0) * 10000.0) / 100.0), _ => Value::Null },
            "complete": candle_ok(&b, ldcp), "source": g(&b, "source"), "listing_status": of_company("listing_status"), "market_classification": of_company("market_classification"),
        }));
    }
    let st = eod_status().unwrap_or(Value::Null);
    let is_final = d.as_str() < st["session"].as_str().unwrap_or("") || (st["session"] == json!(d) && st["final"] == json!(true));
    let mut out = json!({ "date": d, "universe": scope, "count": rows.len(), "expected": expected, "no_bar": no_bar, "final": is_final, "data": rows });
    if matches!(scope, "scanner" | "tradeable") {
        add_statuses(&mut out, &d, is_final);
    }
    Ok(out)
}

/// Finished bulk answers, kept as text only: the same answer as a JSON tree takes over ten times the memory (250 MB for a
/// 19 MB answer), and a few of those filled the server on 2026-12-22.
static BULK_BYTES_CACHE: LazyLock<Mutex<HashMap<String, (Instant, bytes::Bytes)>>> = LazyLock::new(Default::default);
const BULK_TTL: Duration = Duration::from_secs(600);
/// The most memory all kept bulk answers may take together.
const BULK_CAP: usize = 48 << 20;

/// Keeps an answer, dropping expired ones and then the oldest until it fits; one too big for the cap is not kept.
fn bulk_keep(c: &mut HashMap<String, (Instant, bytes::Bytes)>, key: String, b: bytes::Bytes, cap: usize) {
    c.retain(|_, (at, _)| at.elapsed() < BULK_TTL);
    c.remove(&key);
    if b.len() > cap {
        return;
    }
    while c.values().map(|(_, b)| b.len()).sum::<usize>() + b.len() > cap {
        let Some(oldest) = c.iter().min_by_key(|(_, (at, _))| *at).map(|(k, _)| k.clone()) else { break };
        c.remove(&oldest);
    }
    c.insert(key, (Instant::now(), b));
}

/// Drops expired bulk answers and sessions (called on a timer, so they go even when nobody asks again).
pub fn bulk_drop_expired() {
    BARS_SLOT.lock().unwrap().take_if(|(_, at, _)| at.elapsed() >= Duration::from_secs(120));
    BULK_BYTES_CACHE.lock().unwrap().retain(|_, (at, _)| at.elapsed() < BULK_TTL);
}

/// For /health.
pub fn bulk_mem_stats() -> Value {
    let c = BULK_BYTES_CACHE.lock().unwrap();
    crate::memreport::line(c.len(), c.iter().map(|(k, (_, b))| k.len() + b.len()).sum())
}

/// Where the symbols go in the answer's text.
const DATA_SLOT: &str = "@@bulk-data@@";

fn respond_bytes(h: &HeaderMap, cache: Cache, body: bytes::Bytes) -> Response {
    let cc = match cache {
        Cache::Status => "public, max-age=15, s-maxage=30, stale-while-revalidate=60",
        Cache::Quote => "public, max-age=30, s-maxage=60, stale-while-revalidate=300",
        Cache::Reference => "public, max-age=120, s-maxage=300, stale-while-revalidate=3600",
    };
    let mut resp = (StatusCode::OK, body).into_response();
    let hs = resp.headers_mut();
    hs.insert("content-type", HeaderValue::from_static("application/json"));
    hs.insert("cache-control", HeaderValue::from_static(cc));
    if let Ok(v) = HeaderValue::from_str(&request_id(h)) {
        hs.insert("x-request-id", v);
    }
    resp
}

fn eod_bulk_http(h: &HeaderMap, symbols: Option<&str>, limit: Option<f64>, from: Option<&str>, to: Option<&str>, scope: &str, complete: bool) -> Response {
    let lim = clamp(limit, 250.0, 1.0, 1500.0);
    let loaded = store::get("dataset_freshness", "prices_mkt_summary").and_then(|f| text(&f, "retrieved_at").map(String::from)).unwrap_or_default();
    let key = format!("{}|{lim}|{}|{}|{scope}|{complete}|{loaded}", symbols.unwrap_or(""), from.unwrap_or(""), to.unwrap_or(""));
    if let Some((at, b)) = BULK_BYTES_CACHE.lock().unwrap().get(&key) && at.elapsed() < BULK_TTL {
        return respond_bytes(h, Cache::Reference, b.clone());
    }
    match eod_bulk(symbols, limit, from, to, scope, complete) {
        Ok(text) => {
            let b = bytes::Bytes::from(text.into_boxed_str().into_boxed_bytes());
            bulk_keep(&mut BULK_BYTES_CACHE.lock().unwrap(), key, b.clone(), BULK_CAP);
            respond_bytes(h, Cache::Reference, b)
        }
        Err(e) => respond(h, Cache::Reference, Err(e)),
    }
}

/// `/v1/eod/bulk`: the last `limit` (default 250) complete candles of every listed instrument, in one call, as parallel arrays
/// per symbol. With `complete=true` (default) a candle with a missing field or an impossible high or low is skipped and an older
/// one takes its place, so each symbol gets `limit` usable candles wherever its history has that many. The answer is written
/// as text one symbol at a time, so the whole market never sits in memory as a JSON tree.
fn eod_bulk(symbols: Option<&str>, limit: Option<f64>, from: Option<&str>, to: Option<&str>, scope: &str, complete: bool) -> Result<String, (u16, Value)> {
    let limit = clamp(limit, 250.0, 1.0, 1500.0);
    let list: Vec<(String, String)> = match symbols.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => raw.split(',').filter_map(render::normalize_symbol).map(|s| (s, String::new())).collect(),
        None => scan_symbols(scope),
    };
    let session = eod_session();
    let mut data = String::from("{");
    let mut done = std::collections::HashSet::new();
    let (mut thin, mut no_bar, mut skipped_total) = (Vec::<String>::new(), Vec::<String>::new(), 0usize);
    for (sym, _) in &list {
        let all = price_rows(sym, from, to, 5000);
        if all.is_empty() {
            continue;
        }
        let good: Vec<Arc<Value>> = if complete {
            let mut prev_close: Option<f64> = None;
            let mut out = Vec::with_capacity(all.len());
            for r in &all {
                if candle_ok(r, prev_close) {
                    out.push(r.clone());
                }
                if let Some(c) = num(r, "close").filter(|c| *c > 0.0) {
                    prev_close = Some(c);
                }
            }
            out
        } else {
            all.clone()
        };
        skipped_total += all.len() - good.len();
        let start = good.len().saturating_sub(limit);
        let take = &good[start..];
        if take.is_empty() {
            continue;
        }
        if take.len() < limit {
            thin.push(sym.clone());
        }
        if !all.iter().any(|r| text(r, "trade_date") == Some(session.as_str())) {
            no_bar.push(sym.clone());
        }
        if done.insert(sym.as_str()) {
            if done.len() > 1 {
                data.push(',');
            }
            data.push_str(&json!(sym).to_string());
            data.push(':');
            data.push_str(&crate::psx::js_numbers(columns(take)).to_string());
        }
    }
    data.push('}');
    let status = eod_status().unwrap_or(Value::Null);
    let out = json!({
        "symbols": done.len(), "universe": if symbols.is_some() { "requested" } else { scope }, "candles_per_symbol": limit as u64, "order": "oldest_first", "adjusted": false, "complete_candles_only": complete,
        "session": status["session"], "final": status["final"],
        "fewer_candles_than_asked": thin, "no_bar_on_session": no_bar, "incomplete_candles_skipped": skipped_total, "data": DATA_SLOT,
        "note": "Raw prices as traded. Columns line up by index. A symbol has a bar only on days it traded. Use /v1/eod/status to know when the day's data is final.",
    });
    let out = crate::psx::js_numbers(out).to_string();
    let slot = format!("\"data\":\"{DATA_SLOT}\"");
    let (head, tail) = out.split_once(&slot).unwrap_or((&out, ""));
    let mut text = String::with_capacity(head.len() + data.len() + tail.len() + 8);
    for part in [head, "\"data\":", &data, tail] {
        text.push_str(part);
    }
    Ok(text)
}

type Q = Query<HashMap<String, String>>;

/// `numParam`: a finite number, else absent.
fn num_param(q: &HashMap<String, String>, key: &str) -> Option<f64> {
    let raw = q.get(key)?.trim();
    if raw.is_empty() {
        return None;
    }
    raw.parse::<f64>().ok().filter(|n| n.is_finite())
}

fn str_param<'a>(q: &'a HashMap<String, String>, key: &str) -> Option<&'a str> {
    q.get(key).map(String::as_str)
}

pub fn routes() -> Router<crate::App> {
    Router::new()
        .route("/v1/market/status", get(|h: HeaderMap| async move { respond(&h, Cache::Status, market_status()) }))
        .route("/v1/eod/status", get(|h: HeaderMap| async move { respond(&h, Cache::Status, eod_status()) }))
        .route("/v1/eod/day/{date}", get(|h: HeaderMap, Path(d): Path<String>, Query(q): Q| async move { respond(&h, Cache::Reference, eod_day(&d, str_param(&q, "scope").unwrap_or("listed"))) }))
        .route("/v1/eod/bulk", get(|h: HeaderMap, Query(q): Q| async move { eod_bulk_http(&h, str_param(&q, "symbols"), num_param(&q, "limit"), str_param(&q, "date_from"), str_param(&q, "date_to"), str_param(&q, "scope").unwrap_or("listed"), str_param(&q, "complete").map(|v| v != "false").unwrap_or(true)) }))
        .route("/v1/market/wrap", get(|h: HeaderMap| async move { respond(&h, Cache::Reference, market_wrap(None)) }))
        .route("/v1/market/wrap/{*date}", get(|h: HeaderMap, Path(d): Path<String>| async move { respond(&h, Cache::Reference, market_wrap(Some(&d))) }))
        .route("/v1/market/wraps", get(|h: HeaderMap, Query(q): Q| async move { respond(&h, Cache::Reference, market_wraps(num_param(&q, "limit"))) }))
        .route("/v1/market/summary", get(|h: HeaderMap| async move { respond(&h, Cache::Reference, market_summary()) }))
        .route("/v1/market/snapshot", get(|h: HeaderMap| async move { respond(&h, Cache::Quote, market_snapshot()) }))
        .route("/v1/quotes", get(|h: HeaderMap| async move { respond(&h, Cache::Quote, list_quotes()) }))
        .route("/v1/quotes/{*symbol}", get(|h: HeaderMap, Path(s): Path<String>| async move { respond(&h, Cache::Quote, get_quote(&s)) }))
        .route(
            "/v1/prices",
            get(|h: HeaderMap, Query(q): Q| async move {
                let r = bulk_symbols(str_param(&q, "symbols").unwrap_or("")).and_then(|symbols| {
                    list_prices_bulk(&symbols, str_param(&q, "date_from"), str_param(&q, "date_to"), num_param(&q, "limit"))
                });
                respond(&h, Cache::Reference, r)
            }),
        )
        .route(
            "/v1/prices/{*symbol}",
            get(|h: HeaderMap, Path(s): Path<String>, Query(q): Q| async move {
                respond(&h, Cache::Reference, get_price_history(&s, str_param(&q, "date_from"), str_param(&q, "date_to"), num_param(&q, "limit"), str_param(&q, "range")))
            }),
        )
        .route("/v1/financials/{*symbol}", get(|h: HeaderMap, Path(s): Path<String>| async move { respond(&h, Cache::Reference, get_financials(&s)) }))
        .route(
            "/v1/calendar/dividends",
            get(|h: HeaderMap, Query(q): Q| async move {
                let kse = q.get("inside_kse100").map(|v| v == "true");
                respond(&h, Cache::Reference, upcoming_dividends(num_param(&q, "days"), num_param(&q, "limit"), num_param(&q, "past_days"), kse))
            }),
        )
        .route("/v1/dividends/{*symbol}", get(|h: HeaderMap, Path(s): Path<String>| async move { respond(&h, Cache::Reference, get_dividends(&s)) }))
        .route("/v1/corporate-actions/{*symbol}", get(|h: HeaderMap, Path(s): Path<String>| async move { respond(&h, Cache::Reference, get_actions(&s)) }))
        .route(
            "/v1/announcements",
            get(|h: HeaderMap, Query(q): Q| async move { respond(&h, Cache::Reference, list_announcements(None, num_param(&q, "limit"), str_param(&q, "cursor"))) }),
        )
        .route(
            "/v1/announcements/{*symbol}",
            get(|h: HeaderMap, Path(s): Path<String>, Query(q): Q| async move {
                respond(&h, Cache::Reference, list_announcements(Some(&s), num_param(&q, "limit"), str_param(&q, "cursor")))
            }),
        )
        .route("/v1/news", get(|h: HeaderMap, Query(q): Q| async move { respond(&h, Cache::Reference, list_news(num_param(&q, "limit"), None)) }))
        .route("/v1/sectors/board", get(|h: HeaderMap, Query(q): Q| async move { respond(&h, Cache::Reference, sector_board(str_param(&q, "sector"))) }))
        .route("/v1/sectors", get(|h: HeaderMap| async move { respond(&h, Cache::Reference, list_sectors()) }))
        .route("/v1/sectors/{*rest}", get(|h: HeaderMap, Path(rest): Path<String>| async move { respond(&h, Cache::Reference, sector_sub(&rest)) }))
}

/// /v1/sectors/{id}, /v1/sectors/{id}/peers, /v1/sectors/{id}/valuation.
fn sector_sub(rest: &str) -> Res {
    let seg: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
    let id = seg.first().copied().unwrap_or("");
    match seg.get(1).copied() {
        None => get_sector(id),
        Some("peers") => get_peers(id),
        Some("valuation") => get_sector_valuation(id),
        Some(sub) => Err(err(ApiErrorCode::DataNotFound, &format!("unknown sector sub-resource '{sub}'"), None)),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn change_is_measured_against_the_real_previous_session() {
        let src = vec![
            json!({"trade_date": "2026-11-06", "close": 100.0}),
            json!({"trade_date": "2026-12-07", "close": 220.0}),
            json!({"trade_date": "2026-12-08", "close": 231.0, "ldcp": 220.0}),
        ];
        let mut data: Vec<Value> = src.iter().map(|_| json!({})).collect();
        let gaps = annotate_changes(&mut data, &src);
        // Dec 7 sits after a hole: no change is claimed against the old Nov 6 bar.
        assert_eq!(data[1]["session_gap"], json!(true));
        assert_eq!(data[1]["change_pct"], Value::Null);
        assert_eq!(gaps.len(), 1);
        assert_eq!(gaps[0]["after"], json!("2026-11-06"));
        assert!(gaps[0]["missing_sessions"].as_u64().unwrap() > 10);
        // Dec 8 follows Dec 7: 5% against the exchange's own previous close.
        assert_eq!(data[2]["session_gap"], json!(false));
        assert_eq!(data[2]["change_pct"].as_f64(), Some(5.0));
        // A bar after a hole still gets a change when the summary file carried its previous close.
        let src2 = vec![json!({"trade_date": "2026-11-06", "close": 100.0}), json!({"trade_date": "2026-12-07", "close": 105.0, "ldcp": 100.0})];
        let mut d2: Vec<Value> = src2.iter().map(|_| json!({})).collect();
        annotate_changes(&mut d2, &src2);
        assert_eq!(d2[1]["change_pct"].as_f64(), Some(5.0));
        assert_eq!(d2[1]["session_gap"], json!(true));
    }

    use super::*;

    #[tokio::test]
    async fn quote_prices_dividends_and_sector() {
        store::put("companies", vec![json!({"symbol": "ZZAM1", "name": "Zed Test", "sector_id": "zz-test", "sector_name": "ZZ TEST", "kse100": true})]).await;
        store::put(
            "quotes",
            vec![json!({"symbol": "ZZAM1", "price": 100.5, "ldcp": 100, "change": 0.5, "change_pct": 0.005, "volume": 1000, "timestamp": calendar::today(), "retrieved_at": chrono::Utc::now().to_rfc3339()})],
        )
        .await;
        store::put(
            "daily_prices",
            vec![
                json!({"symbol": "ZZAM1", "trade_date": "2026-11-02", "open": 98, "high": 101, "low": 97, "close": 100, "volume": 10, "source": "psx"}),
                json!({"symbol": "ZZAM1", "trade_date": "2026-11-03", "open": 100, "high": 111, "low": 99, "close": 110, "volume": 20, "source": "psx"}),
            ],
        )
        .await;
        store::put("dividends", vec![json!({"symbol": "ZZAM1", "ann_key": "a1", "dividend_type": "final", "dps": 5, "announced_date": "2026-11-01", "ex_date": "2026-11-20"})]).await;
        store::put("sectors", vec![json!({"slug": "zz-test", "name": "ZZ TEST"})]).await;
        store::put("sector_stats", vec![json!({"sector_id": "zz-test", "computed_at": "2026-12-01", "stats": {"company_count": 3, "median_pe": 7.5}})]).await;

        let q = get_quote("zzam1").unwrap();
        assert_eq!(q["symbol"], "ZZAM1");
        assert_eq!(q["market"]["exchange"], "psx");
        assert_eq!(get_quote("bad symbol!").unwrap_err().0, 400);
        assert_eq!(get_quote("NOPE").unwrap_err().0, 404);

        let p = get_price_history("ZZAM1", None, None, Some(30.0), None).unwrap();
        assert_eq!(p["count"], 2);
        assert_eq!(p["order"], "oldest_first");
        assert_eq!(p["window"]["change_pct"], json!(10));
        assert_eq!(p["data"][0]["date"], "2026-11-02");
        let b = list_prices_bulk(&["ZZAM1".into(), "QQNONE".into()], None, None, Some(1.0)).unwrap();
        assert_eq!(b["returned"], 1);
        assert_eq!(b["missing"], json!(["QQNONE"]));
        assert_eq!(b["data"]["ZZAM1"]["count"], 1);

        let d = get_dividends("ZZAM1").unwrap();
        assert_eq!(d["history"][0]["type"], "ordinary_cash");
        assert_eq!(d["after_tax"]["filer"]["rate_pct"], json!(15));

        let v = get_sector_valuation("zz-test").unwrap();
        assert_eq!(v["median_pe"], json!(7.5));
        assert_eq!(v["company_count"], json!(3));
        assert_eq!(get_sector("nope-sector").unwrap_err().0, 404);
        let peers = get_peers("zz-test").unwrap();
        assert_eq!(peers["peers"][0]["symbol"], "ZZAM1");
        assert_eq!(peers["peers"][0]["price"], json!(100.5));
        assert!(list_quotes().unwrap()["data"].as_array().unwrap().iter().any(|q| q["symbol"] == "ZZAM1"));
    }

    #[tokio::test]
    async fn wrap_validates_dates() {
        assert_eq!(market_wrap(Some("not-a-date")).unwrap_err().0, 400);
        assert_eq!(market_wrap(Some("2026-12-05")).unwrap_err().0, 404); // a Saturday
        assert!(market_status().unwrap()["data"]["timezone"] == "Asia/Karachi");
        assert_eq!(bulk_symbols("").unwrap_err().0, 400);
        assert_eq!(bulk_symbols("hubc, ogdc,HUBC").unwrap(), vec!["HUBC", "OGDC"]);
    }

    #[test]
    fn median_and_slug() {
        assert_eq!(median(&[3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(&[1.0, 2.0]), Some(1.5));
        assert_eq!(slugify("OIL & GAS  Co."), "oil-gas-co");
    }

    fn bulk_json(symbols: Option<&str>, limit: Option<f64>, from: Option<&str>, to: Option<&str>, scope: &str, complete: bool) -> Value {
        serde_json::from_str(&eod_bulk(symbols, limit, from, to, scope, complete).unwrap()).unwrap()
    }

    #[test]
    fn bulk_answers_stay_under_the_cap() {
        let mut c = HashMap::new();
        for i in 0..5 {
            bulk_keep(&mut c, format!("k{i}"), bytes::Bytes::from(vec![0u8; 40]), 100);
        }
        assert_eq!(c.len(), 2);
        assert!(c.contains_key("k4") && c.contains_key("k3"), "the newest stay");
        bulk_keep(&mut c, "big".into(), bytes::Bytes::from(vec![0u8; 101]), 100);
        assert!(!c.contains_key("big"));
        bulk_keep(&mut c, "k4".into(), bytes::Bytes::from(vec![0u8; 60]), 100);
        assert_eq!(c.values().map(|(_, b)| b.len()).sum::<usize>(), 100, "a repeated key is counted once");
    }

    #[tokio::test]
    async fn scanner_routes_give_every_stock_in_one_call() {
        store::put("companies", vec![json!({"symbol": "ZZE1", "name": "Eod Test", "eligible": true, "listing_status": "listed"})]).await;
        store::put("daily_prices", vec![
            json!({"symbol": "ZZE1", "trade_date": "2026-11-02", "open": 98, "high": 101, "low": 97, "close": 100, "volume": 10, "source": "psx"}),
            json!({"symbol": "ZZE1", "trade_date": "2026-11-03", "open": 100, "high": 111, "low": 99, "close": 110, "volume": 20, "ldcp": 100, "source": "psx"}),
            json!({"symbol": "ZZE1", "trade_date": "2026-11-04", "open": 110, "high": null, "low": null, "close": 105, "volume": 30, "ldcp": 110, "source": "psx"}),
        ]).await;
        let b = bulk_json(Some("ZZE1"), Some(2.0), None, None, "listed", false);
        assert_eq!(b["symbols"], json!(1));
        assert_eq!(b["data"]["ZZE1"]["close"], json!([110, 105]));
        assert_eq!(b["data"]["ZZE1"]["date"], json!(["2026-11-03", "2026-11-04"]));
        assert_eq!(b["data"]["ZZE1"]["high"][1], Value::Null, "a high the feed did not publish stays null");
        let d = eod_day("2026-11-03", "listed").unwrap();
        let row = d["data"].as_array().unwrap().iter().find(|r| r["symbol"] == "ZZE1").unwrap();
        assert_eq!(row["close"], json!(110));
        assert_eq!(row["change_pct"].as_f64(), Some(10.0));
        assert!(eod_day("03-11-2026", "listed").is_err());
        let st = eod_status().unwrap();
        assert!(st["session"].as_str().unwrap().len() == 10 && st["final"].is_boolean() && st["equities_expected"].as_u64().unwrap() >= 1);
    }

    #[tokio::test]
    async fn bulk_returns_complete_valid_candles_and_reaches_back_for_them() {
        store::put("companies", vec![json!({"symbol": "ZZE2", "name": "Eod Two", "eligible": true, "listing_status": "listed"})]).await;
        let bar = |d: &str, o: Value, h: Value, l: Value, c: f64| json!({"symbol": "ZZE2", "trade_date": d, "open": o, "high": h, "low": l, "close": c, "volume": 10, "source": "psx"});
        store::put("daily_prices", vec![
            bar("2026-10-01", json!(10), json!(12), json!(9), 11.0),
            bar("2026-10-02", Value::Null, Value::Null, Value::Null, 11.5),
            bar("2026-10-05", json!(11), json!(10), json!(9), 12.0),
            bar("2026-10-06", json!(12), json!(13), json!(11), 12.5),
            bar("2026-10-07", json!(12.5), json!(14), json!(12), 13.0),
        ]).await;
        assert!(!candle_ok(&json!({"open": 11, "high": 10, "low": 9, "close": 12, "volume": 10}), None), "a high under the close is not a candle");
        assert!(candle_ok(&json!({"open": 30.05, "high": 32.45, "low": 30.05, "close": 32.48, "ldcp": 32.48, "volume": 809}), None), "PSX 19.1(a) carry-forward close == ldcp is valid");
        assert!(candle_ok(&json!({"open": 808.01, "high": 808.1, "low": 808.01, "close": 812.69, "volume": 7}), Some(812.69)), "PSX 19.1(a) carry-forward falls back to prior session close when ldcp absent");
        assert!(!candle_ok(&json!({"open": 30.05, "high": 32.45, "low": 30.05, "close": 32.48, "ldcp": 31.0, "volume": 809}), Some(32.48)), "explicit ldcp takes precedence over prev_close");
        let b = bulk_json(Some("ZZE2"), Some(3.0), None, None, "listed", true);
        assert_eq!(b["data"]["ZZE2"]["date"], json!(["2026-10-01", "2026-10-06", "2026-10-07"]), "two broken candles skipped, an older good one fills in");
        assert_eq!(b["incomplete_candles_skipped"], json!(2));
        let raw = bulk_json(Some("ZZE2"), Some(3.0), None, None, "listed", false);
        assert_eq!(raw["data"]["ZZE2"]["date"], json!(["2026-10-05", "2026-10-06", "2026-10-07"]));

        // scope=scanner includes ordinary, etf, gem, preference and excludes debt, right, other, delisted.
        store::put("companies", vec![
            json!({"symbol": "ZZSCORD", "name": "Ord Co", "listing_status": "listed", "instrument_kind": "ordinary", "eligible": true}),
            json!({"symbol": "ZZSCETF", "name": "Etf Co", "listing_status": "listed", "instrument_kind": "etf", "eligible": false}),
            json!({"symbol": "ZZSCGEM", "name": "Gem Co", "listing_status": "listed", "instrument_kind": "gem", "eligible": false}),
            json!({"symbol": "ZZSCPRF", "name": "Pref Co", "listing_status": "listed", "instrument_kind": "preference", "eligible": false}),
            json!({"symbol": "ZZSCDBT", "name": "Debt Co", "listing_status": "listed", "instrument_kind": "debt", "eligible": false}),
            json!({"symbol": "ZZSCRGT", "name": "Right Co", "listing_status": "listed", "instrument_kind": "right", "eligible": false}),
            json!({"symbol": "ZZSCDEL", "name": "Delisted Co", "listing_status": "delisted", "instrument_kind": "ordinary", "eligible": false}),
        ]).await;
        let scanner_syms: std::collections::HashSet<String> = scan_symbols("scanner").into_iter().map(|(s, _)| s).collect();
        for want in ["ZZSCORD", "ZZSCETF", "ZZSCGEM", "ZZSCPRF"] {
            assert!(scanner_syms.contains(want), "scope=scanner should include {want}");
        }
        for drop in ["ZZSCDBT", "ZZSCRGT", "ZZSCDEL"] {
            assert!(!scanner_syms.contains(drop), "scope=scanner should exclude {drop}");
        }
    }

    /// Non-compliant shares trade like any other: the day's answer must carry them, and name every symbol without a bar.
    #[tokio::test]
    async fn eod_day_has_non_compliant_shares_and_names_the_rest() {
        for (s, name) in [("ZZNC1", "Fuel Co LimitedNON-COMPLIANT"), ("ZZNC2", "Quiet Co Limited")] {
            crate::psx::ingest::upsert_company(&json!({"symbol": s, "name": name, "retrieved_at": "2026-12-04T00:00:00.000Z"})).await;
        }
        store::put("daily_prices", vec![json!({"symbol": "ZZNC1", "trade_date": "2026-09-15", "open": 13.84, "high": 13.93, "low": 13.28, "close": 13.36, "volume": 1750940, "source": "psx-mkt-summary"})]).await;
        for scope in ["scanner", "equities", "listed"] {
            let r = eod_day("2026-09-15", scope).unwrap();
            let row = r["data"].as_array().unwrap().iter().find(|x| x["symbol"] == "ZZNC1").unwrap_or_else(|| panic!("missing from {scope}"));
            assert_eq!((row["market_classification"].as_str(), row["complete"].as_bool()), (Some("non-compliant"), Some(true)));
            assert!(r["no_bar"].as_array().unwrap().contains(&json!("ZZNC2")));
        }
        // Suspended since: still there on a day it traded, not on a day with only a filler row, and never counted as expected then.
        crate::psx::ingest::upsert_company(&json!({"symbol": "ZZNC3", "name": "Gone Co LimitedSUSPENDED", "retrieved_at": "2026-12-04T00:00:00.000Z"})).await;
        let bar = |d: &str, v: u64| json!({"symbol": "ZZNC3", "trade_date": d, "open": 5.0, "high": 5.0, "low": 5.0, "close": 5.0, "volume": v, "source": "psx-mkt-summary"});
        store::put("daily_prices", vec![bar("2026-09-15", 100), bar("2026-09-16", 0)]).await;
        for scope in ["scanner", "equities", "listed"] {
            let r = eod_day("2026-09-15", scope).unwrap();
            assert!(r["data"].as_array().unwrap().iter().any(|x| x["symbol"] == "ZZNC3" && x["listing_status"] == "suspended"), "{scope}");
            let r = eod_day("2026-09-16", scope).unwrap();
            assert!(!r["data"].as_array().unwrap().iter().any(|x| x["symbol"] == "ZZNC3") && !r["no_bar"].as_array().unwrap().contains(&json!("ZZNC3")), "{scope}");
        }
    }

    #[tokio::test]
    async fn the_scanner_day_says_why_a_share_has_no_candle() {
        let co = |s: &str, status: &str| json!({"symbol": s, "name": "Status Co", "listing_status": status, "instrument_kind": "ordinary", "eligible": status == "listed"});
        store::put("companies", vec![co("ZZST1", "listed"), co("ZZST2", "listed"), co("ZZST3", "listed"), co("ZZST4", "listed"), co("ZZST5", "suspended")]).await;
        let bar = |s: &str, h: Value| json!({"symbol": s, "trade_date": "2026-09-10", "open": 5, "high": h, "low": 4, "close": 5, "volume": 1, "source": "psx-mkt-summary"});
        store::put("daily_prices", vec![bar("ZZST1", json!(6)), bar("ZZST2", Value::Null)]).await;
        let page = |status: Option<&str>| crate::psx::parse::ParsedCompany { as_of: Some("2026-09-08T15:00:00+05:00".into()), volume: Some(7.0), listing_status: status.map(String::from), ..Default::default() };
        eodcheck::record("ZZST3", &page(None), "2026-09-10").await;
        eodcheck::record("ZZST5", &page(Some("suspended")), "2026-09-10").await;
        let r = eod_day("2026-09-10", "scanner").unwrap();
        let of = |s: &str| r["symbol_status"].as_array().unwrap().iter().find(|x| x["symbol"] == s).cloned();
        assert!(of("ZZST1").is_none(), "a usable candle needs no reason");
        assert!(r["data"].as_array().unwrap().iter().any(|x| x["symbol"] == "ZZST1" && x["status"] == "TRADED"));
        for (s, want) in [("ZZST2", "INCOMPLETE_DATA"), ("ZZST3", "VERIFIED_NO_TRADE"), ("ZZST4", "UNKNOWN_UNVERIFIED"), ("ZZST5", "SUSPENDED_HALTED")] {
            assert_eq!(of(s).unwrap()["status"], want, "{s}");
        }
        assert_eq!(of("ZZST5").unwrap()["in_expected"], false);
        assert_eq!(r["expected"].as_u64().unwrap(), r["count"].as_u64().unwrap() + r["no_bar"].as_array().unwrap().len() as u64);
        let listed = eod_day("2026-09-10", "listed").unwrap();
        assert!(listed.get("symbol_status").is_none() && listed["data"][0].get("status").is_none(), "the other scopes stay as they were");
    }

    /// cargo test --release bulk_memory -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn bulk_memory() {
        use std::io::BufRead;
        let live = crate::memreport::live_mb;
        let mut rows = vec![];
        for l in std::io::BufReader::new(flate2::read::GzDecoder::new(crate::psx::MARKET_SEED)).lines().map_while(Result::ok) {
            if let Some((t, d)) = crate::psx::store::parse_d1_line(&l) && ["daily_prices", "companies"].contains(&t.as_str()) {
                rows.push((t, d));
            }
            if rows.len() >= 20_000 {
                for (t, d) in rows.drain(..) {
                    store::put(&t, vec![d]).await;
                }
            }
        }
        for (t, d) in rows.drain(..) {
            store::put(&t, vec![d]).await;
        }
        drop(rows);
        println!("listed in the seed: {}", scan_symbols("listed").len());
        // The live store lists every symbol: list each one that has bars.
        let syms: std::collections::BTreeSet<String> = store::session_closes().into_iter().map(|r| r.1).collect();
        for s in &syms {
            if store::get("companies", s).is_none() {
                store::put("companies", vec![json!({"symbol": s, "name": s, "eligible": true, "listing_status": "listed", "instrument_kind": "ordinary"})]).await;
            }
        }
        println!("loaded {} bars, {} symbols, listed {}, live {} MB", store::count("daily_prices"), syms.len(), scan_symbols("listed").len(), live());
        for n in [250.0, 1500.0] {
            let (a, t) = (live(), std::time::Instant::now());
            let r = eod_bulk_http(&HeaderMap::new(), None, Some(n), None, None, "listed", false);
            let took = t.elapsed();
            let held = live() - a;
            let body = axum::body::to_bytes(r.into_body(), usize::MAX).await.unwrap();
            println!("limit {n}: keeps {held} MB for an answer of {} MB, {took:?}, hash {:x}", body.len() / 1_048_576, body.iter().fold(0u64, |h, b| h.wrapping_mul(1099511628211) ^ *b as u64));
        }
    }
}
