//! PSX data collectors: the write paths and jobs of PSX Lens (convex/ingest.ts, ingest_jobs.ts, refresh.ts,
//! news_ingest.ts, lib/ingestclient.ts) with their cron schedule (convex/crons.ts), run in-process on the store.
//!
//! The scheduler is off unless PSX_INGEST=1. Jobs that touch PSX run one at a time (a single polite visitor, 1.5 s
//! between company pages); the same job never overlaps itself. Chained Convex continuations are plain loops here.
//!
//! What PSX Lens actually ran (cloudflare/data/src/worker.js): the 5 minute marketRefresh was filtered out of the
//! cron list (PSX answers /market-watch with 404 and blocks its feeds), and the retired dividendsRefresh was never
//! scheduled. Both keep working through run_job but are not scheduled (marketRefresh only with PSX_INGEST_MARKET_WATCH=1).
//! The worker also ran six one-time jobs on the first tick whose freshness row was missing; start() does the same.
//!
//! Not ported: reading filing PDFs.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Datelike, NaiveDateTime, Timelike, Utc};
use regex::Regex;
use serde_json::{Value, json};

use super::beta::{self, BenchmarkDay, BenchmarkMember};
use super::calendar;
use super::metrics::{self, num as fnum, text as fstr};
use super::mktsummary;
use super::parse::{self, PSX_BASE, USER_AGENT};
use super::render::implied_dividend;
use super::research;
use super::store;
use super::validate;

pub const BENCHMARK_KEY: &str = "kse100_rebuilt_returns_v1";
const BATCH: usize = 500;

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn utc_days_ago(n: i64) -> String {
    (Utc::now() - chrono::Duration::days(n)).format("%Y-%m-%d").to_string()
}

fn n(x: Option<f64>) -> Value {
    x.filter(|v| v.is_finite()).map(|v| json!(v)).unwrap_or(Value::Null)
}

fn sv(x: Option<&str>) -> Value {
    x.map(|v| json!(v)).unwrap_or(Value::Null)
}

fn field(v: &Value, k: &str) -> Value {
    v.get(k).cloned().unwrap_or(Value::Null)
}

/// `next ?? prev` (null and missing both count as absent).
fn keep(next: &Value, prev: Option<&Value>) -> Value {
    if next.is_null() { prev.cloned().unwrap_or(Value::Null) } else { next.clone() }
}

fn sym_of(v: &Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").trim().to_uppercase()
}

/// The Pakistan date of a stored date string: a 10 character date stays, a timestamp is shifted to PKT.
fn pkt_date(v: &str) -> String {
    if v.chars().count() == 10 {
        return v.to_string();
    }
    if let Ok(t) = DateTime::parse_from_rfc3339(v) {
        return (t.with_timezone(&Utc) + chrono::Duration::hours(5)).format("%Y-%m-%d").to_string();
    }
    if let Ok(t) = NaiveDateTime::parse_from_str(v, "%Y-%m-%dT%H:%M:%S%.f") {
        return (t + chrono::Duration::hours(5)).format("%Y-%m-%d").to_string();
    }
    v.chars().take(10).collect()
}

fn pkt_date_opt(v: &Value) -> Value {
    v.as_str().map(|s| json!(pkt_date(s))).unwrap_or(Value::Null)
}

/// JavaScript style number text, for keys built from numbers.
fn js_num(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Number(x) => x.as_f64().map(|f| f.to_string()).unwrap_or_default(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

async fn sleep_ms(ms: u64) {
    if ms > 0 {
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }
}

fn arg_u64(args: &Value, k: &str) -> Option<u64> {
    args.get(k).and_then(|x| x.as_f64()).filter(|x| *x > 0.0).map(|x| x.round() as u64)
}

fn arg_str(args: &Value, k: &str) -> Option<String> {
    args.get(k).and_then(|x| x.as_str()).map(String::from)
}

fn arg_bool(args: &Value, k: &str) -> bool {
    args.get(k).and_then(|x| x.as_bool()).unwrap_or(false)
}

fn arg_strs(args: &Value, k: &str) -> Option<Vec<String>> {
    args.get(k).and_then(|x| x.as_array()).map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect())
}

// ---------------------------------------------------------------------------
// PSX client (lib/ingestclient.ts): GET text, POST form, PDF bytes; 3 attempts, 600 ms * attempt backoff
// ---------------------------------------------------------------------------

fn base() -> String {
    std::env::var("PSX_BASE_URL").map(|s| s.trim_end_matches('/').to_string()).unwrap_or_else(|_| PSX_BASE.to_string())
}

async fn fetch_once(http: &reqwest::Client, url: &str, form: Option<&str>) -> Result<String, String> {
    let mut req = match form {
        Some(body) => http.post(url).header("content-type", "application/x-www-form-urlencoded").body(body.to_string()),
        None => http.get(url),
    };
    req = req.header("user-agent", USER_AGENT).timeout(Duration::from_secs(30));
    let r = req.send().await.map_err(|e| e.without_url().to_string())?;
    if !r.status().is_success() {
        return Err(format!("HTTP {}", r.status().as_u16()));
    }
    r.text().await.map_err(|e| e.to_string())
}

/// A 4xx other than 408 and 429 will answer the same way again: not worth asking three times.
fn retryable(err: &str) -> bool {
    match err.strip_prefix("HTTP ").and_then(|c| c.parse::<u16>().ok()) {
        Some(c) => !(400..500).contains(&c) || c == 408 || c == 429,
        None => true,
    }
}

async fn fetch_retry(http: &reqwest::Client, url: &str, form: Option<&str>) -> Result<String, String> {
    let mut last = "unknown".to_string();
    for attempt in 0..3u64 {
        match fetch_once(http, url, form).await {
            Ok(t) => return Ok(t),
            Err(e) => {
                let again = retryable(&e);
                last = e;
                if !again {
                    break;
                }
            }
        }
        if attempt < 2 {
            sleep_ms(600 * (attempt + 1)).await;
        }
    }
    Err(format!("source unavailable for {url}: {last}"))
}

pub async fn get_text(http: &reqwest::Client, path: &str) -> Result<String, String> {
    fetch_retry(http, &format!("{}{path}", base()), None).await
}

pub async fn post_form(http: &reqwest::Client, path: &str, body: &str) -> Result<String, String> {
    fetch_retry(http, &format!("{}{path}", base()), Some(body)).await
}

// ---------------------------------------------------------------------------
// Quotes
// ---------------------------------------------------------------------------

/// The merged quote document for a row, or None when it fails validation. `existing` is the stored quote.
fn quote_doc(row: &Value, existing: Option<&Value>) -> Option<Value> {
    let symbol = sym_of(row, "symbol");
    if !validate::quote_ok(&symbol, fnum(row, "price"), fnum(row, "high"), fnum(row, "low"), fnum(row, "volume")) {
        return None;
    }
    let ex = |k: &str| existing.and_then(|e| e.get(k));
    let k = |name: &str, prev: &str| keep(&field(row, name), ex(prev));
    // Unit invariant: change_pct is always a fraction of ldcp (a daily move over 100% means a writer stored percent).
    let mut pct = fnum(row, "change_pct");
    if let Some(p) = pct
        && p.abs() > 1.0
    {
        pct = Some(p / 100.0);
    }
    let retrieved = field(row, "retrieved_at");
    let timestamp = {
        let t = field(row, "timestamp");
        if !t.is_null() {
            t
        } else if let Some(e) = ex("timestamp").filter(|x| !x.is_null()) {
            e.clone()
        } else {
            retrieved.clone()
        }
    };
    let source = match row.get("source").and_then(|x| x.as_str()) {
        Some(s) => json!(s),
        None => ex("source").filter(|x| !x.is_null()).cloned().unwrap_or(json!("psx")),
    };
    let mut doc = json!({
        "symbol": symbol,
        "price": k("price", "price"),
        "ldcp": k("ldcp", "ldcp"),
        "open": k("open", "open"),
        "high": k("high", "high"),
        "low": k("low", "low"),
        "change": k("change", "change"),
        "change_pct": keep(&n(pct), ex("change_pct")),
        "volume": k("volume", "volume"),
        "value_traded": k("value_traded", "value_traded"),
        "marker": k("marker", "marker"),
        "sector_name": k("sector", "sector_name"),
        "low_52": k("low_52", "low_52"),
        "high_52": k("high_52", "high_52"),
        "pe": k("pe", "pe"),
        "pe_ttm": k("pe_ttm", "pe_ttm"),
        "market_cap_m": k("market_cap_m", "market_cap_m"),
        "free_float_m": k("free_float_m", "free_float_m"),
        "source": source,
        "data_status": "delayed",
        "delayed": true,
        "timestamp": timestamp,
        "retrieved_at": retrieved,
    });
    if let Some(ca) = ex("corporate_action").filter(|x| !x.is_null()) {
        doc["corporate_action"] = ca.clone();
    }
    Some(doc)
}

/// Merge one quote into the store (previous values stand where the new row has none). False when rejected.
pub async fn upsert_quote_row(row: &Value) -> bool {
    let symbol = sym_of(row, "symbol");
    let existing = store::get("quotes", &symbol);
    match quote_doc(row, existing.as_deref()) {
        Some(d) => {
            store::put("quotes", vec![d]).await;
            true
        }
        None => false,
    }
}

pub async fn set_freshness(dataset: &str, status: &str, updated_at: Option<&str>, retrieved_at: Option<&str>) -> Value {
    store::put("dataset_freshness", vec![json!({"dataset": dataset, "status": status, "updated_at": sv(updated_at), "retrieved_at": sv(retrieved_at)})]).await;
    json!({"stored": 1})
}

pub async fn record_ingest_run(kind: &str, started_at: &str, finished_at: &str, stats: Value) -> Value {
    store::put("ingest_runs", vec![json!({"kind": kind, "started_at": started_at, "finished_at": finished_at, "stats": stats})]).await;
    json!({"stored": 1})
}

/// Store quote rows (merge rules in `quote_doc`); marks the quotes dataset delayed.
pub async fn push_quotes(rows: &[Value]) -> Value {
    let mut seen: HashMap<String, Value> = HashMap::new();
    let (mut stored, mut rejected) = (0, 0);
    for row in rows {
        let symbol = sym_of(row, "symbol");
        let existing: Option<Value> = seen.get(&symbol).cloned().or_else(|| store::get("quotes", &symbol).map(|a| (*a).clone()));
        match quote_doc(row, existing.as_ref()) {
            Some(d) => {
                seen.insert(symbol, d);
                stored += 1;
            }
            None => rejected += 1,
        }
    }
    store::put("quotes", seen.into_values().collect()).await;
    let at = rows.first().and_then(|r| r.get("retrieved_at")).and_then(|x| x.as_str());
    set_freshness("quotes", "delayed", at, at).await;
    json!({"stored": stored, "rejected": rejected})
}

/// One symbol's price from its company page: the quote, the day's bar when the session is over, the screener row.
pub async fn apply_company_quote(quote: &Value, bar: Option<&Value>) -> Value {
    let symbol = sym_of(quote, "symbol");
    // A tag that was already up is usually the same event going on (see record_ex_marker).
    let prev_marker = store::get("quotes", &symbol).and_then(|q| fstr(&q, "marker").map(|m| m.to_uppercase())).filter(|m| !m.is_empty());
    let stored = upsert_quote_row(quote).await;
    let mut prices = 0;
    if let Some(b) = bar {
        prices = push_daily_prices(std::slice::from_ref(b)).await["stored"].as_u64().unwrap_or(0);
    }
    let bar_date = bar.and_then(|b| fstr(b, "trade_date"));
    let ex_event = record_ex_marker(quote, bar_date, prev_marker.as_deref()).await;
    recompute_screener_stats(&symbol).await;
    let mut out = json!({"quote": stored, "prices": prices});
    if let Some(e) = ex_event {
        out["ex_event"] = json!(e);
    }
    out
}

fn marker_type(marker: &str) -> &'static str {
    match marker {
        "XD" => "ex_dividend",
        "XB" => "bonus",
        _ => "right",
    }
}

/// Whether a stored corporate action carries the price factor of its ex-day.
fn has_factor(a: &Value) -> bool {
    a.get("details").and_then(|d| fnum(d, "factor")).is_some_and(|f| f > 0.0 && f < 1.0)
}

/// The ex-events PSX's own file proves for `session`: the share is in the file on this session and on the one before, and its
/// reference price is below the last close. Company pages miss some of these (the tag is read at the wrong moment, or a split
/// has no tag). The type comes from the tag or a dividend record near the day, else it is "price_reset". Returns events added.
async fn record_reference_drops(session: &str, symbols: &[String]) -> usize {
    let before = calendar::previous_trading_day(session);
    let recent = metrics::days_between(session, &calendar::today()).is_some_and(|d| d.abs() <= 10);
    let mut found = Vec::new();
    for symbol in symbols {
        let official = |day: &str| store::get("daily_prices", &format!("{symbol}|{day}")).filter(|b| fstr(b, "source") == Some(OFFICIAL));
        let (Some(bar), Some(prev)) = (official(session), official(&before)) else { continue };
        let (Some(ldcp), Some(close)) = (fnum(&bar, "ldcp"), fnum(&prev, "close")) else { continue };
        if ldcp <= 0.0 || close - ldcp < 0.005 {
            continue;
        }
        let prefix = format!("{symbol}|");
        if store::prefix("corporate_actions", &prefix).iter().any(|a| fstr(a, "effective_date") == Some(session) && has_factor(a)) {
            continue;
        }
        // The tag shown now only speaks for an event of the last days.
        let tag = store::get("quotes", symbol)
            .filter(|_| recent)
            .and_then(|q| fstr(&q, "marker").map(|m| m.to_uppercase()))
            .filter(|m| matches!(m.as_str(), "XD" | "XB" | "XR"));
        let near = |d: Option<&str>| d.filter(|x| !x.is_empty()).and_then(|x| metrics::days_between(x, session)).is_some_and(|x| x.abs() <= 5);
        let action_type = match &tag {
            Some(m) => marker_type(m),
            None => store::prefix("dividends", &prefix)
                .iter()
                .find(|d| near(fstr(d, "ex_date")) || near(fstr(d, "book_closure_from")))
                .map_or("price_reset", |d| match fstr(d, "dividend_type").unwrap_or("") {
                    "bonus" => "bonus",
                    "right" => "right",
                    _ => "ex_dividend",
                }),
        };
        found.push(json!({
            "symbol": symbol, "action_type": action_type, "announcement_date": null, "effective_date": session,
            "details": {"marker": tag, "prev_close": close, "reference_price": ldcp, "factor": (ldcp / close * 1e6).round() / 1e6, "ratio": null},
            "source": "psx-reference-price",
        }));
    }
    if !found.is_empty() {
        push_corporate_actions(&found).await;
    }
    found.len()
}

/// One time: the ex-events since `from` that were missed, read from the stored official bars (no request to PSX).
async fn reference_drops_backfill(from: &str) -> Value {
    let symbols = company_symbols();
    let last = settled_session(calendar::pkt_now());
    let mut d = if calendar::is_trading_day(from) { from.to_string() } else { calendar::next_trading_day(from) };
    let mut added = 0;
    while d <= last {
        added += record_reference_drops(&d, &symbols).await;
        d = calendar::next_trading_day(&d);
    }
    set_freshness("reference_drops_v1", "fresh", Some(&last), Some(&now_iso())).await;
    json!({"added": added, "from": from, "to": last})
}

/// PSX's payouts listing is gone, so the one dividend signal left is the session marker: XD, XB or XR on the day a
/// share goes ex. On XD the reference price drops by the dividend, so previous close minus reference is the cash.
/// Each marker is recorded once; rows carry source "psx-ex-marker" so they never pass for an announced payout.
async fn record_ex_marker(quote: &Value, bar_date: Option<&str>, prev_marker: Option<&str>) -> Option<String> {
    let marker = fstr(quote, "marker").unwrap_or("").to_uppercase();
    if !matches!(marker.as_str(), "XD" | "XB" | "XR") {
        return None;
    }
    let symbol = sym_of(quote, "symbol");
    let session = pkt_date(bar_date.or(fstr(quote, "timestamp")).or(fstr(quote, "retrieved_at"))?);
    if symbol.is_empty() || session.is_empty() {
        return None;
    }
    let prefix = format!("{symbol}|");
    let actions = store::prefix("corporate_actions", &prefix);
    let same_day = |a: &Value| fstr(a, "effective_date") == Some(session.as_str()) && has_factor(a);
    if actions.iter().any(|a| fstr(a, "source") == Some("psx-ex-marker") && same_day(a)) {
        return None;
    }
    let prev = store::prefix("daily_prices", &prefix).into_iter().rev().find(|d| fstr(d, "trade_date").is_some_and(|t| t < session.as_str()))?;
    // PSX can put the tag up before it sets the new reference price, so a tag seen earlier may still be waiting for its
    // event. Then only a close from PSX's own file proves the drop: a provisional close can be a little off.
    if prev_marker == Some(marker.as_str()) && fstr(&prev, "source") != Some(OFFICIAL) {
        return None;
    }
    let ldcp = fnum(quote, "ldcp");
    let prev_close = fnum(&prev, "close");
    // Evidence that this session is the ex-day: the bar before is the previous trading day and PSX set the
    // reference price below its close. Without it the date is unknown and nothing is recorded.
    let consecutive = fstr(&prev, "trade_date") == Some(calendar::previous_trading_day(&session).as_str());
    let factor = match (consecutive, prev_close, ldcp) {
        (true, Some(pc), Some(l)) if pc > 0.0 && l > 0.0 && l < pc => Some((l / pc * 1e6).round() / 1e6),
        _ => None,
    }?;
    if !actions.iter().any(|a| same_day(a)) {
        push_corporate_actions(&[json!({
            "symbol": symbol,
            "action_type": marker_type(&marker),
            "announcement_date": null,
            "effective_date": session,
            "details": {"marker": marker, "prev_close": n(prev_close), "reference_price": n(ldcp), "factor": factor, "ratio": null},
            "source": "psx-ex-marker",
        })])
        .await;
    }

    if marker == "XD" {
        let near = |d: Option<&str>| d.filter(|x| !x.is_empty()).and_then(|x| metrics::days_between(x, &session)).is_some_and(|x| x.abs() <= 5);
        let known = store::prefix("dividends", &prefix);
        if known.iter().any(|d| near(fstr(d, "ex_date")) || near(fstr(d, "book_closure_from"))) {
            return None;
        }
        let dps = implied_dividend(prev_close, ldcp);
        let raw = match dps {
            Some(x) => format!("XD {session}: Rs {x} implied from reference price"),
            None => format!("XD {session}: amount unknown"),
        };
        push_dividends(&[json!({
            "symbol": symbol, "announced_date": null, "ex_date": session, "book_closure_from": null, "book_closure_to": null,
            "book_closure_date": null, "dps": n(dps), "percent": null, "period": null, "fiscal_year": null, "dividend_type": "cash",
            "is_special": false, "raw": raw, "payment_date": null, "source": "psx-ex-marker",
        })])
        .await;
        return Some(format!("XD {session}"));
    }
    Some(format!("{marker} {session}"))
}

// ---------------------------------------------------------------------------
// Prices, dividends, announcements, corporate actions
// ---------------------------------------------------------------------------

/// The `source` of a bar from PSX's own end of day file.
const OFFICIAL: &str = "psx-mkt-summary";

/// Bars are stored under symbol and trade date; the version counts rewrites. A bar from PSX's end of day file is only ever
/// replaced by that file: a company page read later must not change a session already called final.
pub async fn push_daily_prices(rows: &[Value]) -> Value {
    let (mut stored, mut rejected, mut kept_official) = (0, 0, 0);
    let mut docs: HashMap<String, Value> = HashMap::new();
    for row in rows {
        let symbol = sym_of(row, "symbol");
        let close = fnum(row, "close");
        let date = fstr(row, "trade_date").map(pkt_date).unwrap_or_default();
        if !validate::daily_price_ok(&symbol, close, fnum(row, "volume")) || date.is_empty() {
            rejected += 1;
            continue;
        }
        let key = format!("{symbol}|{date}");
        let existing: Option<Value> = docs.get(&key).cloned().or_else(|| store::get("daily_prices", &key).map(|a| (*a).clone()));
        let ex = existing.as_ref();
        if ex.and_then(|e| fstr(e, "source")) == Some(OFFICIAL) && fstr(row, "source") != Some(OFFICIAL) {
            kept_official += 1;
            continue;
        }
        let doc = json!({
            "symbol": symbol,
            "trade_date": date,
            "open": field(row, "open"),
            "high": field(row, "high"),
            "low": field(row, "low"),
            "close": close,
            "volume": field(row, "volume"),
            "ldcp": keep(&field(row, "ldcp"), ex.and_then(|e| e.get("ldcp"))),
            "value_traded": keep(&Value::Null, ex.and_then(|e| e.get("value_traded"))),
            "adjusted_close": keep(&Value::Null, ex.and_then(|e| e.get("adjusted_close"))),
            "source": row.get("source").and_then(|x| x.as_str()).unwrap_or("psx"),
            "retrieved_at": keep(&Value::Null, ex.and_then(|e| e.get("retrieved_at"))),
            "version": ex.and_then(|e| fnum(e, "version")).unwrap_or(0.0) + 1.0,
        });
        docs.insert(key, doc);
        stored += 1;
    }
    store::put("daily_prices", docs.into_values().collect()).await;
    json!({"stored": stored, "rejected": rejected, "kept_official": kept_official})
}

/// A company's face value per share (Rs 10 when unknown, the usual value).
fn par_value(symbol: &str) -> f64 {
    store::get("companies", symbol).and_then(|c| fnum(&c, "par_value")).filter(|v| *v > 0.0).unwrap_or(10.0)
}

fn dps_from_percent(pct: f64, par: f64) -> f64 {
    (pct * par / 100.0 * 10_000.0).round() / 10_000.0
}

/// Records a face value read from the company page and repairs the company's stored cash dividends: each amount is
/// worked out again from its percent at the real face value, and a row stored without an amount whose text holds a
/// percent PSX wrote without the % sign ("80(ii) (D)") gets one. Rebuilds the screener row (yield) when anything
/// changed. Returns rows changed.
pub async fn apply_face_value(symbol: &str, face: Option<f64>) -> usize {
    let held = store::get("companies", symbol).and_then(|c| fnum(&c, "par_value"));
    if let Some(f) = face.filter(|f| *f > 0.0)
        && held.is_none_or(|h| (h - f).abs() >= 1e-9)
    {
        upsert_company(&json!({"symbol": symbol, "par_value": f, "retrieved_at": now_iso()})).await;
    }
    let par = face.filter(|f| *f > 0.0).or(held).unwrap_or(10.0);
    let mut changed = Vec::new();
    for d in store::all("dividends") {
        if fstr(&d, "symbol").map(|s| s.eq_ignore_ascii_case(symbol)) != Some(true) {
            continue;
        }
        let pct = fnum(&d, "percent");
        let dps = fnum(&d, "dps");
        let mut x = (*d).clone();
        match (dps, pct) {
            (Some(dps), Some(pct)) => {
                let right = dps_from_percent(pct, par);
                if (right - dps).abs() <= 1e-6 {
                    continue;
                }
                x["dps"] = json!(right);
            }
            (None, None) => {
                let Some(raw) = fstr(&d, "raw") else { continue };
                let parts = parse::parse_payout_components(raw);
                let Some(p) = parts.iter().find(|c| c.kind == "dividend").and_then(|c| c.percent) else { continue };
                x["percent"] = json!(p);
                x["dps"] = json!(dps_from_percent(p, par));
            }
            _ => continue,
        }
        changed.push(x);
    }
    let n = changed.len();
    if n > 0 {
        store::put("dividends", changed).await;
        recompute_screener_stats(symbol).await;
        tracing::info!(symbol, par, rows = n, "psx: dividends repaired at the company's face value");
    }
    n
}

pub async fn push_dividends(rows: &[Value]) -> Value {
    let (mut stored, mut rejected) = (0, 0);
    let mut docs = Vec::new();
    for row in rows {
        let symbol = sym_of(row, "symbol");
        let ok = validate::dividend_ok(fnum(row, "dps"), fstr(row, "book_closure_from"), fstr(row, "book_closure_to"));
        if !ok || symbol.is_empty() {
            rejected += 1;
            continue;
        }
        let announced = pkt_date_opt(&field(row, "announced_date"));
        // A cash dividend announced as a percent is a percent of the face value, which is not always Rs 10.
        let dps = match (fnum(row, "dps"), fnum(row, "percent")) {
            (Some(_), Some(pct)) => json!(dps_from_percent(pct, par_value(&symbol))),
            _ => field(row, "dps"),
        };
        let ann_key = format!("{}|{}", announced.as_str().unwrap_or("1970-01-01"), fstr(row, "raw").unwrap_or(""));
        docs.push(json!({
            "symbol": symbol,
            "ann_key": ann_key,
            "announced_date": announced,
            "ex_date": pkt_date_opt(&field(row, "ex_date")),
            "book_closure_from": pkt_date_opt(&field(row, "book_closure_from")),
            "book_closure_to": pkt_date_opt(&field(row, "book_closure_to")),
            "book_closure_date": pkt_date_opt(&field(row, "book_closure_date")),
            "dps": dps,
            "percent": field(row, "percent"),
            "period": field(row, "period"),
            "fiscal_year": field(row, "fiscal_year"),
            "dividend_type": field(row, "dividend_type"),
            "is_special": row.get("is_special").and_then(|x| x.as_bool()).unwrap_or(false),
            "raw": field(row, "raw"),
            "payment_date": field(row, "payment_date"),
            "source": row.get("source").and_then(|x| x.as_str()).unwrap_or("psx"),
        }));
        stored += 1;
    }
    store::put("dividends", docs).await;
    json!({"stored": stored, "rejected": rejected})
}

/// Removes duplicate dividend docs (the same dividend stored under a timestamp date and a plain date): one row per
/// (symbol, date part, dps, percent, period), preferring clean YYYY-MM-DD dates.
pub async fn dedupe_dividends() -> Value {
    let mut seen: HashMap<String, std::sync::Arc<Value>> = HashMap::new();
    let mut drop_keys: Vec<String> = Vec::new();
    for d in store::all("dividends") {
        let date10 = fstr(&d, "announced_date").map(pkt_date).unwrap_or_default();
        let key = format!("{}|{}|{}|{}|{}", fstr(&d, "symbol").unwrap_or(""), date10, js_num(&field(&d, "dps")), js_num(&field(&d, "percent")), js_num(&field(&d, "period")));
        let Some(prev) = seen.get(&key).cloned() else {
            seen.insert(key, d);
            continue;
        };
        let clean = |x: &Value| fstr(x, "announced_date").unwrap_or("").chars().count() == 10;
        let (drop, kept) = if clean(&d) && !clean(&prev) { (prev, d) } else { (d, prev) };
        if let Some(k) = store::key_of("dividends", &drop) {
            drop_keys.push(k);
        }
        seen.insert(key, kept);
    }
    store::delete("dividends", &drop_keys).await;
    json!({"kept": seen.len(), "deleted": drop_keys.len()})
}

/// Announcements, keyed "SYMBOL|date|title|source". A re-read without a link, category or event date keeps the stored one.
pub async fn push_announcements(rows: &[Value]) -> Value {
    let mut stored = 0;
    let mut docs: Vec<Value> = Vec::new();
    // The same announcement can come twice in one read, once with its link and once without.
    let mut at: HashMap<String, usize> = HashMap::new();
    for row in rows {
        let symbol = sym_of(row, "symbol");
        let title = fstr(row, "title").unwrap_or("");
        if symbol.is_empty() || title.is_empty() {
            continue;
        }
        let source = row.get("source").and_then(|x| x.as_str()).unwrap_or("psx");
        let raw_date = fstr(row, "announcement_date").unwrap_or("");
        let date = pkt_date(raw_date);
        let ann_key = format!("{symbol}|{date}|{title}|{source}");
        let existing = store::get("announcements", &ann_key);
        let twin = at.get(&ann_key).copied();
        let ex = twin.map(|i| &docs[i]).or(existing.as_deref());
        let exf = |k: &str| ex.and_then(|e| e.get(k));
        let category = match keep(&field(row, "category"), exf("category")) {
            Value::Null => json!(parse::announcement_category(title)),
            c => c,
        };
        let doc = json!({
            "symbol": symbol,
            "ann_key": ann_key,
            "announcement_date": date,
            "time": field(row, "time"),
            "title": title,
            "company_name": field(row, "company_name"),
            "event_date": keep(&field(row, "event_date"), exf("event_date")),
            "category": category,
            "source": source,
            "source_url": keep(&field(row, "source_url"), exf("source_url")),
            "doc_url": keep(&field(row, "doc_url"), exf("doc_url")),
        });
        match twin {
            Some(i) => docs[i] = doc,
            None => {
                at.insert(ann_key, docs.len());
                docs.push(doc);
            }
        }
        stored += 1;
    }
    dividends_from_announcements(&docs).await;
    store::put("announcements", docs).await;
    json!({"stored": stored})
}

/// Cash dividends from book closure notices ("... ENTITLEMENT OF 80% INTERIM CASH DIVIDEND ..."): PSX's payouts
/// listing is gone (404) and its per-company payouts answer is refused to servers, but every company posts these
/// notices. A notice is skipped when a dividend of the same percent is already held within 45 days of it (the same
/// payout from another source). Notices older than about 15 months are ignored. Returns dividends added.
pub async fn dividends_from_announcements(docs: &[Value]) -> usize {
    let since = utc_days_ago(450);
    let mut rows = Vec::new();
    let mut added: Vec<(String, f64, String)> = Vec::new();
    for a in docs {
        let (Some(symbol), Some(title)) = (fstr(a, "symbol"), fstr(a, "title")) else { continue };
        let date = fstr(a, "announcement_date").map(pkt_date).unwrap_or_default();
        if date.is_empty() || date < since {
            continue;
        }
        let Some((pct, period, special)) = parse::dividend_from_title(title) else { continue };
        let symbol = symbol.to_uppercase();
        let near = |d: Option<&str>| d.filter(|x| !x.is_empty()).and_then(|x| metrics::days_between(&pkt_date(x), &date)).is_some_and(|x| x.abs() <= 45);
        let held = store::prefix("dividends", &format!("{symbol}|")).iter().any(|d| {
            fnum(d, "percent").is_some_and(|p| (p - pct).abs() < 1e-6) && (near(fstr(d, "announced_date")) || near(fstr(d, "ex_date")) || near(fstr(d, "book_closure_from")))
        }) || added.iter().any(|(s, p, d)| *s == symbol && (*p - pct).abs() < 1e-6 && metrics::days_between(d, &date).is_some_and(|x| x.abs() <= 45));
        if held {
            continue;
        }
        added.push((symbol.clone(), pct, date.clone()));
        let label = match period { Some(p) => format!("{pct}% {p} cash dividend"), None => format!("{pct}% cash dividend") };
        rows.push(json!({
            "symbol": symbol, "announced_date": date, "ex_date": null, "book_closure_from": null, "book_closure_to": null,
            "book_closure_date": null, "dps": dps_from_percent(pct, par_value(&symbol)), "percent": pct, "period": period,
            "fiscal_year": null, "dividend_type": "cash", "is_special": special,
            "raw": format!("{label} (book closure notice)"), "payment_date": null, "source": "psx-announcement",
        }));
    }
    let n = rows.len();
    if n > 0 {
        push_dividends(&rows).await;
        let symbols: HashSet<String> = rows.iter().filter_map(|r| fstr(r, "symbol").map(String::from)).collect();
        for s in &symbols {
            recompute_screener_stats(s).await;
        }
        tracing::info!(added = n, companies = symbols.len(), "psx: dividends added from book closure notices");
    }
    n
}

/// Once: the stored announcements read for dividends (notices that arrived before this reader existed).
pub async fn dividends_from_stored_announcements() -> Value {
    let all: Vec<Value> = store::all("announcements").iter().map(|a| (**a).clone()).collect();
    let added = dividends_from_announcements(&all).await;
    let at = now_iso();
    set_freshness("dividends_from_announcements", "fresh", Some(&at), Some(&at)).await;
    json!({"added": added, "announcements": all.len()})
}

pub async fn push_corporate_actions(rows: &[Value]) -> Value {
    let mut stored = 0;
    let mut docs = Vec::new();
    for row in rows {
        let symbol = sym_of(row, "symbol");
        if symbol.is_empty() {
            continue;
        }
        let source = row.get("source").and_then(|x| x.as_str()).unwrap_or("psx");
        let action_type = fstr(row, "action_type").unwrap_or("");
        let ann = fstr(row, "announcement_date");
        let eff = fstr(row, "effective_date");
        let action_key = format!("{symbol}|{action_type}|{}|{}|{source}", ann.unwrap_or("1970-01-01"), eff.unwrap_or("1970-01-01"));
        docs.push(json!({
            "symbol": symbol, "action_key": action_key, "action_type": action_type,
            "announcement_date": sv(ann), "effective_date": sv(eff), "details": field(row, "details"), "source": source,
        }));
        stored += 1;
    }
    store::put("corporate_actions", docs).await;
    json!({"stored": stored})
}

// ---------------------------------------------------------------------------
// Companies
// ---------------------------------------------------------------------------

static STATUS_TAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(DELISTED|NON-COMPLIANT|CHANGED|SUSPENDED)$").expect("re"));
static DEBT_SYMBOL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^PK?\d{2}[A-Z]{2,4}\d{6}$|TFC\d*$|SUKUK\d*$|SC\d+$|[A-Z]{3,}SC$|GB\d+$").expect("re"));
static DEBT_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(SUKUK|TFC|T-BILL|TREASURY\s+BILL|PIB|IJARA|GENDER\s+BOND|TERM\s+FINANCE)\b").expect("re"));
static PREF_SYMBOL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:CPS|PRS|PS)$").expect("re"));
static GEM_SYMBOL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^GEM").expect("re"));
static RIGHT_SYMBOL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)R\d$").expect("re"));
static RIGHT_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bRIGHT\b").expect("re"));

/// PSX glues status markers onto the name ("... LimitedDELISTED"): the marker becomes the status, the name stays clean.
fn split_status(name: Option<String>, status: String) -> (Option<String>, String) {
    if let Some(nm) = name.as_deref().filter(|x| !x.is_empty())
        && let Some(m) = STATUS_TAIL.find(nm)
    {
        return (Some(nm[..m.start()].trim().to_string()), m.as_str().to_lowercase());
    }
    (name, status)
}

/// "Non-compliant" is a PSX market segment, not a listing status: those shares are still listed and trade every day. Older rows
/// (and names with the marker glued on) carry it as the status, which hid 13 traded shares from every end of day scope.
/// Returns (listing_status, market_classification).
fn split_segment(status: String, classification: Value) -> (String, Value) {
    if status != "non-compliant" {
        return (status, classification);
    }
    ("listed".to_string(), if classification.is_null() { json!("non-compliant") } else { classification })
}

/// (instrument_kind, eligible): classifies ETFs, debt/Sukuk/TFCs/T-Bills, rights, GEM board, preference shares,
/// placeholder shells, and ordinary shares. `eligible` is true only for listed ordinary shares.
fn classify(symbol: &str, name: Option<&str>, status: &str) -> (&'static str, bool) {
    let nm = name.unwrap_or("");
    let placeholder = nm.is_empty() || nm.split_whitespace().collect::<String>() == symbol;
    let kind = if symbol.ends_with("ETF") {
        "etf"
    } else if DEBT_SYMBOL.is_match(symbol) || DEBT_NAME.is_match(nm) {
        "debt"
    } else if RIGHT_SYMBOL.is_match(symbol) {
        "right"
    } else if GEM_SYMBOL.is_match(symbol) {
        "gem"
    // Before the name: a preference share sold as a right issue (ASLCPS, "Convt (Pref) Right") is still a share.
    } else if PREF_SYMBOL.is_match(symbol) {
        "preference"
    } else if RIGHT_NAME.is_match(nm) {
        "right"
    } else if placeholder {
        "other"
    } else {
        "ordinary"
    };
    (kind, kind == "ordinary" && status == "listed")
}

/// Create or update a company from the profile fields in `a` (same names as the Convex args).
pub async fn upsert_company(a: &Value) -> Value {
    let symbol = sym_of(a, "symbol");
    if symbol.is_empty() {
        return json!({"stored": 0});
    }
    let existing = store::get("companies", &symbol);
    let ex = existing.as_deref();
    let exf = |k: &str| ex.and_then(|e| e.get(k));
    let name_in = keep(&field(a, "name"), exf("name")).as_str().map(String::from);
    let status_in = match keep(&field(a, "listing_status"), exf("listing_status")) {
        Value::String(s) => s,
        _ => "listed".to_string(),
    };
    let (name, status) = split_status(name_in, status_in);
    let (status, classification) = split_segment(status, keep(&field(a, "market_classification"), exf("market_classification")));
    let (kind, eligible) = classify(&symbol, name.as_deref(), &status);
    let k = |name: &str| keep(&field(a, name), exf(name));
    let mut doc = json!({
        "symbol": symbol,
        "name": sv(name.as_deref()),
        "listing_status": status,
        "sector_id": k("sector_id"), "sector_name": k("sector_name"),
        "listing_date": k("listing_date"), "delisting_date": k("delisting_date"),
        "market_classification": classification,
        "kse100": exf("kse100").and_then(|x| x.as_bool()).unwrap_or(false),
        "index_memberships": exf("index_memberships").cloned().unwrap_or(json!([])),
        "instrument_kind": kind,
        "eligible": eligible,
        "shares_outstanding": k("shares_outstanding"), "free_float": k("free_float"),
        "paid_up_capital": k("paid_up_capital"), "par_value": k("par_value"), "face_value_checked_at": k("face_value_checked_at"),
        "description": k("description"), "website": k("website"), "address": k("address"),
        "auditor": k("auditor"), "registrar": k("registrar"), "fiscal_year_end": k("fiscal_year_end"),
        "source": "psx",
        "source_url": exf("source_url").cloned().unwrap_or(Value::Null),
        "retrieved_at": field(a, "retrieved_at"),
    });
    let people = k("people");
    if !people.is_null() {
        doc["people"] = people;
    }
    store::put("companies", vec![doc]).await;
    json!({"stored": 1})
}

/// Re-derives name markers, listing status, instrument kind and eligibility for every stored company.
pub async fn classify_companies() -> Value {
    let mut fixed = 0;
    let mut docs = Vec::new();
    for c in store::all("companies") {
        let symbol = fstr(&c, "symbol").unwrap_or("").to_string();
        let status0 = fstr(&c, "listing_status").unwrap_or("listed").to_string();
        let (name, status) = split_status(fstr(&c, "name").map(String::from), status0);
        let (status, classification) = split_segment(status, field(&c, "market_classification"));
        let (kind, eligible) = classify(&symbol, name.as_deref(), &status);
        let changed = fstr(&c, "name") != name.as_deref() || fstr(&c, "listing_status") != Some(status.as_str()) || field(&c, "market_classification") != classification || fstr(&c, "instrument_kind") != Some(kind) || c.get("eligible").and_then(|x| x.as_bool()) != Some(eligible);
        if changed {
            let mut d = (*c).clone();
            d["name"] = sv(name.as_deref());
            d["listing_status"] = json!(status);
            d["market_classification"] = classification;
            d["instrument_kind"] = json!(kind);
            d["eligible"] = json!(eligible);
            docs.push(d);
            fixed += 1;
        }
    }
    store::put("companies", docs).await;
    json!({"fixed": fixed, "continuing": false})
}

/// Recompute change_pct from price and ldcp wherever the stored value disagrees with the fraction they imply.
pub async fn normalize_quote_units() -> Value {
    let mut fixed = 0;
    let mut docs = Vec::new();
    for q in store::all("quotes") {
        let (Some(price), Some(ldcp)) = (fnum(&q, "price"), fnum(&q, "ldcp")) else { continue };
        if ldcp == 0.0 {
            continue;
        }
        let frac = price / ldcp - 1.0;
        let bad = match fnum(&q, "change_pct") {
            None => true,
            Some(p) => p.abs() > 1.0 || (p.abs() - frac.abs()).abs() > 0.0005,
        };
        if bad {
            let mut d = (*q).clone();
            d["change_pct"] = json!(frac);
            docs.push(d);
            fixed += 1;
        }
    }
    store::put("quotes", docs).await;
    json!({"fixed": fixed, "continuing": false})
}

pub async fn push_financials(rows: &[Value]) -> Value {
    let mut stored = 0;
    let mut docs = Vec::new();
    for row in rows {
        let symbol = sym_of(row, "symbol");
        if symbol.is_empty() {
            continue;
        }
        let source = row.get("source").and_then(|x| x.as_str()).unwrap_or("psx");
        let key = format!("{symbol}|{}|{}|{}|{source}", fstr(row, "statement_type").unwrap_or(""), fstr(row, "period_label").unwrap_or(""), fstr(row, "period_type").unwrap_or(""));
        let existing = store::get("financials", &format!("{symbol}|{key}"));
        let ex = existing.as_deref();
        let e = |k: &str| keep(&Value::Null, ex.and_then(|x| x.get(k)));
        docs.push(json!({
            "symbol": symbol, "statement_key": key,
            "statement_type": field(row, "statement_type"), "period_label": field(row, "period_label"), "period_type": field(row, "period_type"),
            "period_start": e("period_start"), "period_end": field(row, "period_end"),
            "revenue": field(row, "revenue"), "gross_profit": field(row, "gross_profit"), "operating_profit": field(row, "operating_profit"),
            "net_profit": field(row, "net_profit"), "eps": field(row, "eps"),
            "operating_cash_flow": e("operating_cash_flow"), "capex": e("capex"), "debt": e("debt"), "cash": e("cash"),
            "equity": e("equity"), "assets": e("assets"), "free_cash_flow": e("free_cash_flow"),
            "source": source, "source_url": e("source_url"), "retrieved_at": e("retrieved_at"),
        }));
        stored += 1;
    }
    store::put("financials", docs).await;
    json!({"stored": stored})
}

// ---------------------------------------------------------------------------
// Indices, sectors
// ---------------------------------------------------------------------------

pub async fn push_index_quotes(rows: &[Value]) -> Value {
    let mut quotes = Vec::new();
    let mut indices = Vec::new();
    for row in rows {
        let id = fstr(row, "index_id").unwrap_or("").to_string();
        let ts = fstr(row, "ts").unwrap_or("").to_string();
        let existing = store::get("market_indices", &id);
        match existing {
            Some(e) => {
                if let Some(name) = fstr(row, "name").filter(|x| !x.is_empty())
                    && fstr(&e, "name") != Some(name)
                {
                    let mut d = (*e).clone();
                    d["name"] = json!(name);
                    d["retrieved_at"] = json!(ts);
                    indices.push(d);
                }
            }
            None => indices.push(json!({"index_id": id, "name": field(row, "name"), "retrieved_at": ts})),
        }
        quotes.push(json!({"index_id": id, "ts": ts, "value": field(row, "value"), "change": field(row, "change"), "change_pct": field(row, "change_pct"), "source": "psx"}));
    }
    store::put("market_indices", indices).await;
    store::put("index_quotes", quotes).await;
    json!({"stored": rows.len()})
}

/// Marks which companies belong to an index (KSE100 also keeps its own boolean).
pub async fn set_index_membership(index_id: &str, symbols: &[String]) -> Value {
    static ID_OK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Z0-9]{2,12}$").expect("re"));
    let id = index_id.trim().to_uppercase();
    if !ID_OK.is_match(&id) {
        return json!({"updated": 0});
    }
    let members: HashSet<String> = symbols.iter().map(|s| s.trim().to_uppercase()).collect();
    let mut docs = Vec::new();
    for c in store::all("companies") {
        let symbol = fstr(&c, "symbol").unwrap_or("");
        let want = members.contains(symbol);
        let current: Vec<String> = c.get("index_memberships").and_then(|x| x.as_array()).map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default();
        let has = current.contains(&id);
        let kse_stale = id == "KSE100" && c.get("kse100").and_then(|x| x.as_bool()) != Some(want);
        if has != want || kse_stale {
            let mut next: Vec<String> = current.into_iter().filter(|m| *m != id).collect();
            if want {
                next.push(id.clone());
            }
            let mut d = (*c).clone();
            d["index_memberships"] = json!(next);
            if id == "KSE100" {
                d["kse100"] = json!(want);
            }
            docs.push(d);
        }
    }
    let updated = docs.len();
    store::put("companies", docs).await;
    json!({"updated": updated})
}

pub async fn upsert_sector(slug: &str, name: &str, retrieved_at: &str) -> Value {
    store::put("sectors", vec![json!({"slug": slug, "name": name, "retrieved_at": retrieved_at})]).await;
    json!({"stored": 1})
}

fn median(xs: &mut [f64]) -> Option<f64> {
    if xs.is_empty() {
        return None;
    }
    xs.sort_by(|a, b| a.total_cmp(b));
    let m = xs.len() / 2;
    Some(if xs.len() % 2 == 1 { xs[m] } else { (xs[m - 1] + xs[m]) / 2.0 })
}

/// Sectors and their valuation medians, built from the companies' sector names and today's screener rows.
pub async fn rebuild_sectors(computed_at: &str) -> Value {
    let today: String = computed_at.chars().take(10).collect();
    let timestamps: HashMap<String, Option<String>> = store::all("quotes").iter().map(|q| (fstr(q, "symbol").unwrap_or("").to_string(), fstr(q, "timestamp").map(String::from))).collect();
    let rows: Vec<_> = store::all("screener_stats").into_iter().filter(|r| metrics::trading_status(timestamps.get(fstr(r, "symbol").unwrap_or("")).and_then(|t| t.as_deref()), &today).trading_status != "not_trading").collect();
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    for c in store::all("companies") {
        let id = fstr(&c, "sector_id").unwrap_or("");
        if id.is_empty() || id == "unknown" {
            continue;
        }
        if let Some(nm) = fstr(&c, "sector_name").filter(|x| !x.is_empty()) {
            names.entry(id.to_string()).or_insert_with(|| nm.to_string());
        }
    }
    let mut sectors = 0;
    for (slug, name) in &names {
        let cur = store::get("sectors", slug);
        if cur.as_deref().is_some_and(|c| fstr(c, "name") == Some(name.as_str())) {
            continue;
        }
        upsert_sector(slug, name, computed_at).await;
        sectors += 1;
    }
    static INSTR_SYM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)R1$|R2$|R3$|CPS$|PRS$").expect("re"));
    static INSTR_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\(Right|\(PRS").expect("re"));
    let mut grouped: BTreeMap<String, Vec<std::sync::Arc<Value>>> = BTreeMap::new();
    for r in rows {
        let sid = fstr(&r, "sector_id").unwrap_or("");
        if sid.is_empty() || sid == "unknown" || fnum(&r, "price").is_none() || INSTR_SYM.is_match(fstr(&r, "symbol").unwrap_or("")) || INSTR_NAME.is_match(fstr(&r, "name").unwrap_or("")) {
            continue;
        }
        grouped.entry(sid.to_string()).or_default().push(r);
    }
    let mut stats = 0;
    for (sector_id, members) in grouped {
        let mut pes: Vec<f64> = members.iter().filter_map(|m| fnum(m, "pe_ttm").or(fnum(m, "pe"))).filter(|x| *x > 0.0).collect();
        // screener rows carry yield in percent; sector_stats has always held a fraction
        let mut ylds: Vec<f64> = members.iter().filter_map(|m| fnum(m, "dividend_yield")).map(|x| x / 100.0).collect();
        let mut caps: Vec<f64> = members.iter().filter_map(|m| fnum(m, "market_cap")).filter(|x| *x > 0.0).collect();
        let doc = json!({
            "sector_id": sector_id,
            "stats": {
                "company_count": members.len(), "median_pe": n(median(&mut pes)), "median_pb": null, "median_roe": null,
                "median_dividend_yield": n(median(&mut ylds)), "median_market_cap": n(median(&mut caps)),
                "valid_pe_company_count": pes.len(), "valid_pb_company_count": 0, "computed_at": computed_at,
            },
            "computed_at": computed_at,
        });
        store::put("sector_stats", vec![doc]).await;
        stats += 1;
    }
    json!({"sectors": sectors, "sector_stats": stats})
}

// ---------------------------------------------------------------------------
// Screener rows and the benchmark
// ---------------------------------------------------------------------------

fn benchmark_days() -> Vec<BenchmarkDay> {
    store::get("benchmark_snapshots", BENCHMARK_KEY)
        .map(|b| {
            b["closes"]["returns"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|r| Some(BenchmarkDay { date: r.get(0)?.as_str()?.to_string(), ret: r.get(1)?.as_f64()?, members: 0 }))
                .collect()
        })
        .unwrap_or_default()
}

/// Recompute the precomputed screener row for one symbol. False when the company is unknown.
pub async fn recompute_screener_stats(symbol: &str) -> bool {
    let bench = benchmark_days();
    recompute_screener_with(symbol, &bench).await
}

async fn recompute_screener_with(symbol: &str, bench: &[BenchmarkDay]) -> bool {
    let symbol = symbol.trim().to_uppercase();
    let Some(company) = store::get("companies", &symbol) else { return false };
    let quote = store::get("quotes", &symbol);
    let all_prices = store::prefix("daily_prices", &format!("{symbol}|"));
    let prices: Vec<_> = all_prices[all_prices.len().saturating_sub(300)..].to_vec();
    // 52 week range from real price history (the quotes feed never carries it).
    let cutoff = utc_days_ago(365);
    let yr: Vec<_> = prices.iter().filter(|p| fstr(p, "trade_date").is_some_and(|d| d >= cutoff.as_str())).cloned().collect();
    let src = if yr.is_empty() { &prices } else { &yr };
    let existing52 = if src.is_empty() {
        None
    } else {
        let low = src.iter().filter_map(|p| fnum(p, "close")).fold(f64::INFINITY, f64::min);
        let high = src.iter().filter_map(|p| fnum(p, "high").or(fnum(p, "close"))).fold(f64::NEG_INFINITY, f64::max);
        Some((low, high))
    };
    let dividends = store::prefix("dividends", &format!("{symbol}|"));
    let financials = store::prefix("financials", &format!("{symbol}|"));
    let sector_pe = fstr(&company, "sector_id").and_then(|sid| store::get("sector_stats", sid)).and_then(|ss| {
        let st = &ss["stats"];
        ["median_pe", "pe_median", "pe", "pe_ttm"].iter().map(|k| &st[*k]).find(|v| !v.is_null()).and_then(|v| v.as_f64())
    });
    let m = metrics::compute_screen_metrics(&company, quote.as_deref(), &prices, &dividends, &financials, sector_pe);
    let beta = if bench.is_empty() { None } else { beta::dimson_beta(&beta::bars_from_docs(&prices), bench, None) };
    let marker = quote.as_deref().and_then(|q| fstr(q, "marker"));
    let q = |k: &str| quote.as_deref().and_then(|x| fnum(x, k));
    let doc = json!({
        "symbol": symbol,
        "name": field(&company, "name"),
        "sector": field(&company, "sector_name"),
        "sector_id": field(&company, "sector_id"),
        "price": n(q("price")),
        "previous_close": n(q("ldcp")),
        "daily_change_pct": n(m.daily_change_pct),
        "dividend_yield": n(m.dividend_yield),
        "drawdown_5d_pct": n(m.drawdown_5d_pct),
        "drawdown_20d_pct": n(m.drawdown_20d_pct),
        "high_5d": n(m.high_5d),
        "high_20d": n(m.high_20d),
        "high_52": n(q("high_52").or(existing52.map(|e| e.1))),
        "low_52": n(q("low_52").or(existing52.map(|e| e.0))),
        "pe": n(m.pe),
        "pe_ttm": n(m.pe),
        "pe_discount_to_sector": n(m.pe_discount_to_sector),
        "avg_volume_30d": n(m.avg_volume_30d),
        "avg_value_traded_30d": n(m.avg_value_traded_30d),
        "market_cap": n(m.market_cap),
        "inside_kse100": company.get("kse100").cloned().unwrap_or(Value::Null),
        "ex_dividend": marker == Some("XD"),
        "computed_at": now_iso(),
        "eps_ttm": n(metrics::ttm_eps(&financials)),
        "trailing_dps": n(m.trailing_dps),
        "shares_outstanding": field(&company, "shares_outstanding"),
        "sector_pe": n(sector_pe),
        "peer_figures": serde_json::to_value(research::peer_figures(&prices)).unwrap_or(Value::Null),
        "eps_growth": n(research::earnings_growth(&financials)),
        "beta_1y": n(beta.as_ref().map(|b| b.beta)),
        "beta_1y_raw": n(beta.as_ref().map(|b| b.beta_raw)),
        "beta_r2": n(beta.as_ref().map(|b| b.r2)),
        "beta_observations": beta.as_ref().map(|b| json!(b.observations)).unwrap_or(Value::Null),
    });
    store::put("screener_stats", vec![doc]).await;
    true
}

/// Intraday: fold fresh quotes into the precomputed screener rows without touching history, dividends or financials.
pub async fn refresh_screener_prices(rows: &[Value]) -> Value {
    let mut docs = Vec::new();
    for q in rows {
        let symbol = sym_of(q, "symbol");
        let Some(row) = store::get("screener_stats", &symbol) else { continue };
        let Some(price) = fnum(q, "price") else { continue };
        let pe_v = metrics::pe(Some(price), fnum(&row, "eps_ttm"), fnum(q, "pe"));
        let sector_pe = fnum(&row, "sector_pe");
        let dd = |high: Option<f64>| high.filter(|h| *h > 0.0).map(|h| metrics::js_round((price / h - 1.0) * 100.0 * 100.0) / 100.0);
        let mut d = (*row).clone();
        d["price"] = json!(price);
        if let Some(c) = fnum(q, "change_pct") {
            d["daily_change_pct"] = json!(c * 100.0);
        }
        let cap = metrics::market_cap(&json!({"market_cap_m": field(q, "market_cap_m"), "price": price}), &json!({"shares_outstanding": field(&row, "shares_outstanding")})).or(fnum(&row, "market_cap"));
        d["market_cap"] = n(cap);
        d["pe"] = n(pe_v.or(fnum(&row, "pe")));
        d["pe_ttm"] = n(pe_v.or(fnum(&row, "pe_ttm")));
        d["pe_discount_to_sector"] = n(match (pe_v, sector_pe) {
            (Some(p), Some(s)) if s > 0.0 => Some((p / s - 1.0) * 100.0),
            _ => fnum(&row, "pe_discount_to_sector"),
        });
        d["dividend_yield"] = n(metrics::dividend_yield(Some(price), fnum(&row, "trailing_dps")).map(|y| y * 100.0).or(fnum(&row, "dividend_yield")));
        d["drawdown_5d_pct"] = n(dd(fnum(&row, "high_5d")).or(fnum(&row, "drawdown_5d_pct")));
        d["drawdown_20d_pct"] = n(dd(fnum(&row, "high_20d")).or(fnum(&row, "drawdown_20d_pct")));
        match fstr(q, "marker") {
            Some("XD") => d["ex_dividend"] = json!(true),
            Some("XB") | Some("XR") => d["ex_dividend"] = json!(false),
            _ => {}
        }
        docs.push(d);
    }
    let patched = docs.len();
    store::put("screener_stats", docs).await;
    json!({"patched": patched})
}

/// The KSE-100's daily returns for the last ~400 days, rebuilt from its members, stored once so each beta reads one document.
pub async fn rebuild_benchmark() -> Value {
    let since = utc_days_ago(400);
    let mut input: Vec<BenchmarkMember> = Vec::new();
    for c in store::all("companies") {
        if c.get("kse100").and_then(|x| x.as_bool()) != Some(true) {
            continue;
        }
        let symbol = fstr(&c, "symbol").unwrap_or("").to_string();
        let float = fnum(&c, "free_float").filter(|f| *f > 0.0).or(fnum(&c, "shares_outstanding")).filter(|f| *f > 0.0);
        let Some(float) = float else { continue };
        let bars: Vec<_> = store::prefix("daily_prices", &format!("{symbol}|")).into_iter().filter(|b| fstr(b, "trade_date").is_some_and(|d| d >= since.as_str())).collect();
        input.push(BenchmarkMember { symbol, float_shares: float, bars: beta::bars_from_docs(&bars) });
    }
    let days = beta::benchmark_returns(&input);
    // The real index: last stored level per Pakistan date, day over day.
    let mut last_by_date: BTreeMap<String, f64> = BTreeMap::new();
    for l in store::prefix("index_quotes", "KSE100|") {
        if let (Some(v), Some(ts)) = (fnum(&l, "value"), fstr(&l, "ts")) {
            last_by_date.insert(pkt_date(ts), v);
        }
    }
    let dates: Vec<&String> = last_by_date.keys().collect();
    let actual: Vec<(String, f64)> = dates.windows(2).map(|w| (w[1].clone(), last_by_date[w[1]] / last_by_date[w[0]] - 1.0)).collect();
    let check = beta::benchmark_check(&days, &actual);
    let doc = json!({
        "key": BENCHMARK_KEY,
        "closes": {"returns": days.iter().map(|d| json!([d.date, metrics::js_round(d.ret * 1e8) / 1e8])).collect::<Vec<_>>(), "check": serde_json::to_value(&check).unwrap_or(Value::Null)},
        "kse100": input.iter().map(|m| m.symbol.clone()).collect::<Vec<_>>(),
        "members": input.len(),
        "computed_at": now_iso(),
    });
    store::put("benchmark_snapshots", vec![doc]).await;
    json!({"sessions": days.len(), "members": input.len(), "check": serde_json::to_value(&check).unwrap_or(Value::Null)})
}

static SCREENER_BATCH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Recompute every company's screener row (the benchmark first, so betas use today's market returns).
pub async fn recompute_screener_batch() -> Value {
    if SCREENER_BATCH.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return json!({"skipped": "a screener recompute is already running"});
    }
    let bench = rebuild_benchmark().await;
    tracing::info!(benchmark = %bench, "psx ingest: benchmark rebuilt");
    let bench_days = benchmark_days();
    let mut symbols: Vec<String> = store::all("companies").iter().filter_map(|c| fstr(c, "symbol").map(String::from)).collect();
    symbols.sort();
    let mut done = 0;
    for (i, s) in symbols.iter().enumerate() {
        if recompute_screener_with(s, &bench_days).await {
            done += 1;
        }
        if i % 25 == 24 {
            tokio::task::yield_now().await;
        }
    }
    let at = now_iso();
    set_freshness("screener_rebuilt", "fresh", Some(&at), Some(&at)).await;
    SCREENER_BATCH.store(false, std::sync::atomic::Ordering::SeqCst);
    json!({"done": done, "continuing": false})
}

// ---------------------------------------------------------------------------
// Jobs (ingest_jobs.ts)
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Entry {
    symbol: String,
    name: Option<String>,
    sector_name: Option<String>,
}

fn company_symbols() -> Vec<String> {
    store::all("companies").iter().filter_map(|c| fstr(c, "symbol").map(|s| s.to_uppercase())).collect()
}

/// symbol -> companies.retrieved_at, for ordering work by staleness.
fn company_freshness() -> HashMap<String, Option<String>> {
    store::all("companies").iter().filter_map(|c| Some((fstr(c, "symbol")?.to_uppercase(), fstr(c, "retrieved_at").map(String::from)))).collect()
}

/// PSX's /symbols feed has answered 404 since November 2026: the companies already held are the same universe.
async fn load_universe(http: &reqwest::Client, symbols: Option<&[String]>, limit: Option<usize>, fallback: bool) -> Result<Vec<Entry>, String> {
    let from_feed = match get_text(http, "/symbols").await {
        Ok(t) => {
            let u: Vec<Entry> = parse::parse_symbols_json(&t).into_iter().filter(|s| !s.is_debt && !s.is_etf).map(|s| Entry { symbol: s.symbol, name: s.name, sector_name: s.sector_name }).collect();
            if u.is_empty() { Err("empty symbols feed".to_string()) } else { Ok(u) }
        }
        Err(e) => Err(e),
    };
    let mut universe = match from_feed {
        Ok(u) => u,
        Err(e) if fallback => {
            tracing::info!(error = %e, "psx ingest: /symbols unavailable, using stored companies");
            company_symbols().into_iter().map(|symbol| Entry { symbol, name: None, sector_name: None }).collect()
        }
        Err(e) => return Err(e),
    };
    if let Some(want) = symbols.filter(|s| !s.is_empty()) {
        // Symbols asked for by name are fetched even when not in the universe yet (a new listing).
        let have: HashMap<String, Entry> = universe.iter().map(|e| (e.symbol.to_uppercase(), e.clone())).collect();
        universe = want.iter().map(|s| s.to_uppercase()).map(|sym| have.get(&sym).cloned().unwrap_or(Entry { symbol: sym, name: None, sector_name: None })).collect();
    }
    if let Some(l) = limit.filter(|l| *l > 0) {
        universe.truncate(l);
    }
    Ok(universe)
}

pub async fn sectors_refresh() -> Value {
    let started = now_iso();
    let res = rebuild_sectors(&started).await;
    set_freshness("sectors", "fresh", Some(&started), Some(&now_iso())).await;
    record_ingest_run("sectors", &started, &now_iso(), res.clone()).await;
    res
}

/// The quote as a company page shows it (stamped with the page's own "As of"), plus the day's bar once the
/// session is over (after the 15:30 PKT close, or any earlier day): an intraday read is a quote, not a close.
pub fn quote_from_company_page(symbol: &str, p: &parse::ParsedCompany, sector_name: Option<&str>) -> (Value, Option<Value>) {
    let change_pct = p.change_pct.or(match (p.price, p.ldcp) {
        (Some(px), Some(l)) if l != 0.0 => Some(px / l - 1.0),
        _ => None,
    });
    let quote = json!({
        "symbol": symbol, "price": n(p.price), "ldcp": n(p.ldcp), "open": n(p.open), "high": n(p.high), "low": n(p.low),
        "change": n(p.change), "change_pct": n(change_pct), "volume": n(p.volume), "value_traded": null,
        "marker": sv(p.marker.as_deref()), "sector": sv(sector_name), "low_52": n(p.low52), "high_52": n(p.high52),
        "pe": n(p.pe), "pe_ttm": n(p.pe), "market_cap_m": n(p.market_cap), "free_float_m": n(p.free_float),
        "source": "psx", "retrieved_at": now_iso(), "timestamp": sv(p.as_of.as_deref()),
    });
    let mut bar = None;
    if let (Some(price), Some(as_of)) = (p.price, p.as_of.as_deref()) {
        let day: String = as_of.chars().take(10).collect();
        let hhmm: String = as_of.chars().skip(11).take(5).collect();
        let closed = day < calendar::today() || hhmm.as_str() >= "15:30";
        if closed && validate::daily_price_ok(symbol, Some(price), p.volume) {
            bar = Some(json!({"symbol": symbol, "trade_date": day, "open": n(p.open), "high": n(p.high), "low": n(p.low), "close": price, "volume": n(p.volume), "ldcp": n(p.ldcp), "source": "psx-company-page"}));
        }
    }
    (quote, bar)
}

/// Announcement category from the page tab ("Financial Results", "Board Meetings") or else the title.
fn page_category(kind: &str, title: &str) -> &'static str {
    match parse::announcement_category(kind) {
        "material_information" => parse::announcement_category(title),
        c => c,
    }
}

/// Every listed company's price from its company page (run daily after the close).
/// The session whose closing prices should be on record now: today once the market has closed (16:30 PKT covers
/// Friday's later close), otherwise the last trading day before.
fn settled_session(now: chrono::DateTime<chrono::FixedOffset>) -> String {
    let today = now.format("%Y-%m-%d").to_string();
    if !calendar::is_trading_day(&today) {
        return calendar::last_trading_day(&today);
    }
    if (now.hour(), now.minute()) >= (16, 30) { today } else { calendar::previous_trading_day(&today) }
}

/// Shares whose stored quote is older than `session` (or missing): the oldest quotes first, never quoted last.
/// Shares that trade come first: never quoted symbols are mostly bonds, rights and instruments with no price, and
/// putting them first (about 280 of them) held real shares on a week old price for over an hour after each restart.
fn quotes_behind(session: &str, companies: &[std::sync::Arc<Value>], quote_day: &HashMap<String, String>) -> Vec<String> {
    let mut out: Vec<(bool, Option<String>, String)> = companies
        .iter()
        .filter(|c| c.get("eligible").and_then(|e| e.as_bool()).unwrap_or(true) && fstr(c, "listing_status").unwrap_or("listed") == "listed")
        .filter_map(|c| fstr(c, "symbol").map(|s| s.to_uppercase()))
        .filter_map(|sym| {
            let day = quote_day.get(&sym).cloned();
            match &day {
                Some(d) if d.as_str() >= session => None,
                _ => Some((day.is_none(), day, sym)),
            }
        })
        .collect();
    out.sort();
    out.into_iter().map(|(_, _, s)| s).collect()
}

/// Face values checked against each company's PSX page. PSX states cash dividends as a percent of face value, and most
/// shares are Rs 10, but not all (UBL Rs 5, LUCK Rs 2, HUMNL Rs 1): the seed data held 10 for all of them, so their
/// dividends read 2 to 10 times too high. Reads a batch of company pages (dividend payers first), stores each face value,
/// recomputes that company's dividends and marks it checked. Does nothing once every company is checked, so after that it
/// only picks up new listings.
pub async fn face_value_sweep(http: &reqwest::Client, limit: Option<usize>) -> Value {
    let payers: HashSet<String> = store::all("dividends").iter().filter_map(|d| fstr(d, "symbol").map(|s| s.to_uppercase())).collect();
    let mut missing: Vec<String> = store::all("companies").iter().filter(|c| fstr(c, "face_value_checked_at").is_none()).filter_map(|c| fstr(c, "symbol").map(String::from)).collect();
    missing.sort_by_key(|s| (!payers.contains(&s.to_uppercase()), s.clone()));
    let total = missing.len();
    let (mut read, mut repaired, mut failed) = (0usize, 0usize, 0usize);
    for (i, sym) in missing.iter().take(limit.unwrap_or(120).clamp(1, 500)).enumerate() {
        if i > 0 {
            sleep_ms(1000).await;
        }
        crate::watchdog::note(format!("faceValueSweep {sym}"));
        match get_text(http, &format!("/company/{sym}")).await {
            Ok(html) => {
                let parsed = parse::parse_company(sym, &html);
                read += 1;
                if parsed.face_value.is_some() {
                    repaired += apply_face_value(sym, parsed.face_value).await;
                    upsert_company(&json!({"symbol": sym, "face_value_checked_at": now_iso(), "retrieved_at": now_iso()})).await;
                } else {
                    failed += 1;
                }
            }
            Err(_) => failed += 1,
        }
    }
    json!({"missing": total, "read": read, "dividend_rows_repaired": repaired, "failed": failed})
}

/// Symbols tried by the catch-up recently: a suspended share never gets a newer price, and must not hold the queue.
static QUOTE_TRIED: LazyLock<Mutex<HashMap<String, Instant>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Prices from company pages, a batch at a time, for shares still behind the last session.
///
/// The full refresh runs once at 11:00 UTC and takes about 20 minutes; a redeploy in that window (Flux restarts the
/// server on every push) lost the day, and quotes sat at 8 December for a week. This runs every 15 minutes in small
/// batches that are stored as they go, so a restart costs one batch at most.
pub async fn company_quotes_catch_up(http: &reqwest::Client, limit: Option<usize>) -> Value {
    let session = settled_session(calendar::pkt_now());
    let quote_day: HashMap<String, String> = store::all("quotes").iter().filter_map(|q| Some((fstr(q, "symbol")?.to_uppercase(), pkt_date(fstr(q, "timestamp")?)))).collect();
    let behind = quotes_behind(&session, &store::all("companies"), &quote_day);
    let pick: Vec<String> = {
        let mut tried = QUOTE_TRIED.lock().unwrap();
        tried.retain(|_, t| t.elapsed() < Duration::from_secs(12 * 3600));
        let pick: Vec<String> = behind.iter().filter(|s| !tried.contains_key(*s)).take(limit.unwrap_or(60).clamp(1, 200)).cloned().collect();
        for s in &pick {
            tried.insert(s.clone(), Instant::now());
        }
        pick
    };
    if pick.is_empty() {
        return json!({"session": session, "behind": behind.len(), "fetched": 0});
    }
    let res = company_quotes_refresh(http, Some(pick.clone()), Some(pick.len()), Some(1000)).await;
    json!({"session": session, "behind": behind.len(), "fetched": pick.len(), "result": res})
}

/// Prices for every share every 10 minutes while the market is open, from one page: PSX's /screener lists each
/// share's current price and the day's change (the old /market-watch feed answers 404). Price, change, the previous
/// close (from the change) and the day's high and low as we have seen them are updated; volume, open and the exact
/// high and low come from the company pages after the close. Skipped outside market hours unless forced.
pub async fn screener_quotes_refresh(http: &reqwest::Client, force: bool) -> Value {
    let now = calendar::pkt_now();
    let today = now.format("%Y-%m-%d").to_string();
    // Only while a session is on (Friday has two), plus one reading up to 15 minutes after each close: no PSX calls at
    // night, at weekends, on holidays or in Friday's prayer break.
    if !force && !calendar::in_session(now, 15) {
        return json!({"skipped": "market closed"});
    }
    let html = match get_text(http, "/screener").await {
        Ok(h) => h,
        Err(e) => return json!({"skipped": "screener unavailable", "error": e}),
    };
    let rows = parse::parse_psx_screener(&html);
    if rows.len() < 100 {
        // A changed or partial page: keep the prices we have rather than half a market.
        return json!({"skipped": "screener page not recognised", "rows": rows.len()});
    }
    let stamp = calendar::pkt_stamp();
    let mut docs: Vec<Value> = Vec::with_capacity(rows.len());
    let mut light: Vec<Value> = Vec::with_capacity(rows.len());
    let mut rejected = 0u64;
    for r in &rows {
        if !validate::quote_ok(&r.symbol, Some(r.price), None, None, None) {
            rejected += 1;
            continue;
        }
        let existing = store::get("quotes", &r.symbol);
        let ex = existing.as_deref();
        let same_day = ex.and_then(|q| fstr(q, "timestamp")).map(pkt_date).as_deref() == Some(today.as_str());
        let frac = r.change_pct.map(|p| p / 100.0).filter(|f| f.abs() < 0.5);
        let ldcp = frac.map(|f| metrics::js_round(r.price / (1.0 + f) * 100.0) / 100.0).or_else(|| ex.and_then(|q| fnum(q, "ldcp")));
        let (high, low) = if same_day {
            (ex.and_then(|q| fnum(q, "high")).map_or(r.price, |h| h.max(r.price)), ex.and_then(|q| fnum(q, "low")).map_or(r.price, |l| l.min(r.price)))
        } else {
            (r.price, r.price)
        };
        let mut d = ex.cloned().unwrap_or_else(|| json!({"symbol": r.symbol}));
        d["price"] = json!(r.price);
        d["ldcp"] = n(ldcp);
        d["change"] = n(ldcp.map(|l| metrics::js_round((r.price - l) * 100.0) / 100.0));
        d["change_pct"] = n(frac);
        d["high"] = json!(high);
        d["low"] = json!(low);
        if !same_day {
            // Yesterday's open and volume must not stand beside today's price.
            d["open"] = Value::Null;
            d["volume"] = Value::Null;
            d["value_traded"] = Value::Null;
        }
        d["source"] = json!("psx-screener");
        d["data_status"] = json!("delayed");
        d["delayed"] = json!(true);
        d["timestamp"] = json!(stamp);
        d["retrieved_at"] = json!(stamp);
        light.push(json!({"symbol": r.symbol, "price": r.price, "change_pct": n(frac), "market_cap_m": n(r.market_cap.map(|m| m / 1e6)), "pe": null, "marker": d.get("marker").cloned().unwrap_or(Value::Null)}));
        docs.push(d);
    }
    let stored = docs.len();
    for chunk in docs.chunks(BATCH) {
        store::put("quotes", chunk.to_vec()).await;
    }
    for chunk in light.chunks(200) {
        refresh_screener_prices(chunk).await;
    }
    set_freshness("quotes", "delayed", Some(&stamp), Some(&stamp)).await;
    // Index levels during the session: the old /market-watch job read them after its feed, and that feed answers 404 now,
    // so KSE-100 stood at the last close all day. PSX's home page still carries the index bar.
    let mut indices = 0;
    if let Ok(h) = get_text(http, "/").await {
        let ts = now_iso();
        let rows: Vec<Value> = parse::parse_indices(&h).into_iter().filter(|ix| ix.value.is_some()).map(|ix| json!({"index_id": ix.id, "name": ix.id, "ts": ts, "value": n(ix.value), "change": n(ix.change), "change_pct": n(ix.change_pct)})).collect();
        indices = rows.len();
        if !rows.is_empty() {
            push_index_quotes(&rows).await;
        }
    }
    json!({"stored": stored, "rejected": rejected, "rows": rows.len(), "indices": indices, "at": stamp})
}

/// Reads the page of every scanner share that has no candle for the last session, once PSX's file is in: a share that traded
/// gets its candle, the others get dated proof that they did not (see eodcheck).
pub async fn eod_gaps_check(http: &reqwest::Client, limit: Option<usize>) -> Value {
    let session = settled_session(calendar::pkt_now());
    let mut gaps = super::eodcheck::to_read(&session);
    let total = gaps.len();
    gaps.truncate(limit.unwrap_or(150).clamp(1, 200));
    if gaps.is_empty() {
        return json!({"session": session, "gaps": 0});
    }
    let res = company_quotes_refresh(http, Some(gaps.clone()), Some(gaps.len()), Some(1000)).await;
    json!({"session": session, "gaps": total, "read": gaps.len(), "result": res})
}

pub async fn company_quotes_refresh(http: &reqwest::Client, symbols: Option<Vec<String>>, chunk: Option<usize>, delay_ms: Option<u64>) -> Value {
    let started = now_iso();
    let chunk = chunk.unwrap_or(50).clamp(1, 200);
    let delay = delay_ms.unwrap_or(1500).min(10_000);
    let symbols = symbols.unwrap_or_else(|| {
        let mut s = company_symbols();
        s.sort();
        s
    });
    let (mut quotes, mut prices, mut failed) = (0u64, 0u64, 0u64);
    let mut failed_symbols: Vec<String> = Vec::new();
    for (idx, symbol) in symbols.iter().enumerate() {
        let symbol = symbol.to_uppercase();
        if idx > 0 {
            sleep_ms(delay).await;
        }
        crate::watchdog::note(format!("companyQuotesRefresh {symbol}: fetch"));
        // Taken before the request: the page can only prove sessions that were over by then.
        let read_at = calendar::pkt_now();
        let html = match get_text(http, &format!("/company/{symbol}")).await {
            Ok(h) => h,
            Err(e) => {
                failed += 1;
                if failed_symbols.len() < 100 {
                    failed_symbols.push(format!("{symbol}: {}", e.chars().take(80).collect::<String>()));
                }
                continue;
            }
        };
        // Every company page carries PSX's index bar (KSE100, KMI30, ...); take the levels from the first page of each chunk.
        // Not before the open: PSX then shows the last close with a zero change, which would read as "closed unchanged".
        if idx % chunk == 0 && calendar::in_session(calendar::pkt_now(), 90) {
            let ts = now_iso();
            let rows: Vec<Value> = parse::parse_indices(&html).into_iter().filter(|ix| ix.value.is_some()).map(|ix| json!({"index_id": ix.id, "name": ix.id, "ts": ts, "value": n(ix.value), "change": n(ix.change), "change_pct": n(ix.change_pct)})).collect();
            if !rows.is_empty() {
                push_index_quotes(&rows).await;
            }
        }
        crate::watchdog::note(format!("companyQuotesRefresh {symbol}: parse"));
        let parsed = parse::parse_company(&symbol, &html);
        crate::watchdog::note(format!("companyQuotesRefresh {symbol}: company row"));
        if parsed.listing_status.is_some() || parsed.market_classification.is_some() {
            let cur = store::get("companies", &symbol);
            let status_diff = parsed.listing_status.is_some() && cur.as_deref().and_then(|c| fstr(c, "listing_status")) != parsed.listing_status.as_deref();
            let cls_diff = parsed.market_classification.is_some() && cur.as_deref().and_then(|c| fstr(c, "market_classification")) != parsed.market_classification.as_deref();
            if status_diff || cls_diff {
                upsert_company(&json!({"symbol": symbol, "listing_status": sv(parsed.listing_status.as_deref()), "market_classification": sv(parsed.market_classification.as_deref()), "retrieved_at": now_iso()})).await;
            }
        }
        crate::watchdog::note(format!("companyQuotesRefresh {symbol}: face value"));
        apply_face_value(&symbol, parsed.face_value).await;
        crate::watchdog::note(format!("companyQuotesRefresh {symbol}: quote"));
        let (quote, bar) = quote_from_company_page(&symbol, &parsed, parsed.sector.as_deref());
        let through = settled_session(read_at);
        let r = apply_company_quote(&quote, bar.as_ref()).await;
        super::eodcheck::record(&symbol, &parsed, &through).await;
        crate::watchdog::note(format!("companyQuotesRefresh {symbol}: announcements"));
        if r["quote"].as_bool() == Some(true) {
            quotes += 1;
        }
        prices += r["prices"].as_u64().unwrap_or(0);
        // The page's filings from the last two weeks, with their PDF links: how new filings arrive daily.
        let since = utc_days_ago(14);
        let recent: Vec<Value> = parsed
            .announcements
            .iter()
            .filter(|x| x.date >= since)
            .map(|x| json!({"symbol": symbol, "announcement_date": x.date, "time": null, "title": x.title, "company_name": sv(parsed.name.as_deref()), "category": page_category(&x.kind, &x.title), "doc_url": sv(x.doc_url.as_deref()), "source": "psx"}))
            .collect();
        if !recent.is_empty() {
            push_announcements(&recent).await;
        }
    }
    set_freshness("quotes", "delayed", Some(&started), Some(&now_iso())).await;
    let stats = json!({"quotes": quotes, "prices": prices, "failed": failed, "failed_symbols": failed_symbols});
    record_ingest_run("company_quotes", &started, &now_iso(), stats.clone()).await;
    let mut out = stats;
    out["remaining"] = json!(0);
    out
}

fn income_rows(symbol: &str, p: &parse::ParsedCompany) -> Vec<Value> {
    let row = |r: &parse::ParsedFinancialPeriod, ty: &str| json!({"symbol": symbol, "statement_type": "income", "period_label": r.period, "period_type": ty, "period_end": null, "revenue": n(r.revenue), "gross_profit": null, "operating_profit": null, "net_profit": n(r.net_profit), "eps": n(r.eps), "source": "psx"});
    p.annuals.iter().map(|r| row(r, "annual")).chain(p.quarters.iter().map(|r| row(r, parse::period_type_from_label(&r.period)))).collect()
}

async fn push_in_batches(rows: &[Value], f: impl AsyncFn(&[Value]) -> Value) -> u64 {
    let mut total = 0;
    for chunk in rows.chunks(BATCH) {
        total += f(chunk).await["stored"].as_u64().unwrap_or(0);
    }
    total
}

/// Company pages: profile, quote extras, income statements, page announcements and (optionally) the EOD series,
/// for the `limit` stalest companies.
pub async fn companies_refresh(http: &reqwest::Client, limit: Option<usize>, symbols: Option<Vec<String>>, eod: bool, delay_ms: Option<u64>) -> Value {
    let started = now_iso();
    let delay = delay_ms.unwrap_or(1500).min(10_000);
    let mut universe = match load_universe(http, symbols.as_deref(), None, true).await {
        Ok(u) => u,
        Err(e) => return json!({"error": e}),
    };
    // Sectors first (ingest::run upserts every entry's sector before company pages).
    let mut seen_sector = HashSet::new();
    for e in &universe {
        if let Some(sn) = e.sector_name.as_deref().filter(|s| !s.is_empty())
            && seen_sector.insert(sn.to_string())
        {
            upsert_sector(&parse::slugify(sn), sn, &started).await;
        }
    }
    // Order by staleness: never-seen first, then longest since refreshed.
    let seen_at = company_freshness();
    universe.sort_by(|a, b| {
        let (ax, bx) = (seen_at.get(&a.symbol.to_uppercase()).and_then(|x| x.as_ref()), seen_at.get(&b.symbol.to_uppercase()).and_then(|x| x.as_ref()));
        match (ax, bx) {
            (None, None) => std::cmp::Ordering::Equal,
            (None, _) => std::cmp::Ordering::Less,
            (_, None) => std::cmp::Ordering::Greater,
            (Some(x), Some(y)) => x.cmp(y),
        }
    });
    universe.truncate(limit.filter(|l| *l > 0).unwrap_or(40));

    let (mut companies, mut prices, mut announcements, mut financials, mut failed) = (0u64, 0u64, 0u64, 0u64, 0u64);
    for (i, entry) in universe.iter().enumerate() {
        let symbol = entry.symbol.to_uppercase();
        if i > 0 {
            sleep_ms(delay).await;
        }
        let Ok(html) = get_text(http, &format!("/company/{symbol}")).await else {
            failed += 1;
            continue;
        };
        let parsed = parse::parse_company(&symbol, &html);
        apply_face_value(&symbol, parsed.face_value).await;
        let sector_name = entry.sector_name.clone().or(parsed.sector.clone());
        let sector_id = sector_name.as_deref().map(parse::slugify);
        upsert_company(&json!({
            "symbol": symbol,
            "name": parsed.name.clone().or(entry.name.clone()).unwrap_or(symbol.clone()),
            "sector_id": sv(sector_id.as_deref()), "sector_name": sv(sector_name.as_deref()),
            "listing_status": sv(parsed.listing_status.as_deref()), "listing_date": null, "delisting_date": null, "market_classification": sv(parsed.market_classification.as_deref()),
            "shares_outstanding": n(parsed.shares), "free_float": n(parsed.free_float), "paid_up_capital": null, "par_value": n(parsed.face_value),
            "description": sv(parsed.profile.description.as_deref()), "website": sv(parsed.profile.website.as_deref()),
            "address": sv(parsed.profile.address.as_deref()), "auditor": sv(parsed.profile.auditor.as_deref()),
            "registrar": sv(parsed.profile.registrar.as_deref()), "fiscal_year_end": sv(parsed.profile.fiscal_year_end.as_deref()),
            "people": parsed.profile.people.iter().map(|(name, title)| json!({"name": name, "title": title})).collect::<Vec<_>>(),
            "retrieved_at": now_iso(),
        }))
        .await;
        companies += 1;

        let (quote, bar) = quote_from_company_page(&symbol, &parsed, sector_name.as_deref());
        push_quotes(std::slice::from_ref(&quote)).await;
        if let Some(b) = &bar {
            prices += push_daily_prices(std::slice::from_ref(b)).await["stored"].as_u64().unwrap_or(0);
        }
        // Rebuild the screener row now so every page that reads it shows the price just fetched.
        recompute_screener_stats(&symbol).await;

        let ann: Vec<Value> = parsed.announcements.iter().map(|a| json!({"symbol": symbol, "announcement_date": a.date, "time": null, "title": a.title, "company_name": sv(parsed.name.as_deref()), "category": page_category(&a.kind, &a.title), "doc_url": sv(a.doc_url.as_deref()), "source": "psx"})).collect();
        announcements += push_in_batches(&ann, async |c| push_announcements(c).await).await;
        financials += push_in_batches(&income_rows(&symbol, &parsed), async |c| push_financials(c).await).await;

        if eod && let Ok(raw) = get_text(http, &format!("/timeseries/eod/{symbol}")).await {
            let rows = eod_rows(&symbol, &raw);
            prices += push_in_batches(&rows, async |c| push_daily_prices(c).await).await;
        }
    }
    set_freshness("companies", "fresh", Some(&started), Some(&now_iso())).await;
    let stats = json!({"companies": companies, "prices": prices, "announcements": announcements, "financials": financials, "failed": failed});
    record_ingest_run("companies", &started, &now_iso(), stats.clone()).await;
    stats
}

fn eod_rows(symbol: &str, raw: &str) -> Vec<Value> {
    parse::parse_eod_json(raw)
        .into_iter()
        .filter(|b| validate::daily_price_ok(symbol, Some(b.close), b.volume))
        .map(|b| json!({"symbol": symbol, "trade_date": b.date, "open": n(b.open), "high": null, "low": null, "close": b.close, "volume": n(b.volume), "source": "psx"}))
        .collect()
}

async fn ingest_eod_for(http: &reqwest::Client, symbols: &[String]) -> Value {
    let (mut prices, mut failed, mut done) = (0u64, 0u64, 0u64);
    for (i, s) in symbols.iter().enumerate() {
        if i > 0 {
            sleep_ms(1500).await;
        }
        let symbol = s.to_uppercase();
        match get_text(http, &format!("/timeseries/eod/{symbol}")).await {
            Ok(raw) => {
                prices += push_in_batches(&eod_rows(&symbol, &raw), async |c| push_daily_prices(c).await).await;
                done += 1;
            }
            Err(_) => failed += 1,
        }
    }
    json!({"symbols": done, "prices": prices, "failed": failed})
}

/// The EOD series for the `limit` stalest companies (PSX answers it with 404 now; every symbol then counts as failed).
pub async fn daily_prices_refresh(http: &reqwest::Client, limit: Option<usize>) -> Value {
    let started = now_iso();
    let mut ordered: Vec<(String, String)> = company_freshness().into_iter().map(|(s, t)| (s, t.unwrap_or_default())).collect();
    ordered.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
    let symbols: Vec<String> = ordered.into_iter().map(|x| x.0).take(limit.filter(|l| *l > 0).unwrap_or(100)).collect();
    let res = ingest_eod_for(http, &symbols).await;
    set_freshness("daily_prices", "fresh", Some(&started), Some(&now_iso())).await;
    record_ingest_run("daily_prices", &started, &now_iso(), res.clone()).await;
    res
}

pub async fn daily_prices_backfill(http: &reqwest::Client, symbols: Option<Vec<String>>, limit: Option<usize>) -> Value {
    let started = now_iso();
    let mut symbols = symbols.unwrap_or_default();
    if symbols.is_empty() {
        match load_universe(http, None, limit, false).await {
            Ok(u) => symbols = u.into_iter().map(|e| e.symbol).collect(),
            Err(e) => return json!({"error": e}),
        }
    } else if let Some(l) = limit.filter(|l| *l > 0) {
        symbols.truncate(l);
    }
    let res = ingest_eod_for(http, &symbols).await;
    record_ingest_run("daily_prices_backfill", &started, &now_iso(), res.clone()).await;
    res
}

async fn fetch_all_payouts(http: &reqwest::Client) -> Result<Vec<parse::ParsedPayout>, String> {
    const PAGE: i64 = 100;
    let first = post_form(http, "/payouts", &format!("count={PAGE}&offset=0")).await?;
    let total = parse::parse_total(&first).unwrap_or(0);
    let mut rows = parse::parse_payouts(&first);
    let mut offset = PAGE;
    while offset < total {
        sleep_ms(200).await;
        let html = post_form(http, "/payouts", &format!("count={PAGE}&offset={offset}")).await?;
        let page = parse::parse_payouts(&html);
        if page.is_empty() {
            break;
        }
        rows.extend(page);
        offset += PAGE;
    }
    Ok(rows)
}

fn corporate_action_row(p: &parse::ParsedPayout) -> Value {
    let d = parse::payout_to_dividend_row(p);
    json!({"symbol": d["symbol"], "action_type": d["dividend_type"], "announcement_date": d["announced_date"], "effective_date": d["book_closure_from"], "details": {"raw": p.raw, "percent_of_par": n(p.percent)}, "source": "psx"})
}

/// Payouts to dividends and corporate actions (retired in cron: PSX's /payouts listing is 404; rerun by hand if restored).
pub async fn dividends_refresh(http: &reqwest::Client) -> Value {
    let started = now_iso();
    let payouts = match fetch_all_payouts(http).await {
        Ok(p) => p,
        Err(e) => return json!({"error": e}),
    };
    let (mut div_rows, mut ca_rows) = (Vec::new(), Vec::new());
    for p in &payouts {
        let row = parse::payout_to_dividend_row(p);
        if !validate::dividend_ok(fnum(&row, "dps"), fstr(&row, "book_closure_from"), fstr(&row, "book_closure_to")) {
            continue;
        }
        div_rows.push(row);
        ca_rows.push(corporate_action_row(p));
    }
    let dividends = push_in_batches(&div_rows, async |c| push_dividends(c).await).await;
    let corporate_actions = push_in_batches(&ca_rows, async |c| push_corporate_actions(c).await).await;
    set_freshness("dividends", "fresh", Some(&started), Some(&now_iso())).await;
    record_ingest_run("dividends", &started, &now_iso(), json!({"dividends": dividends, "corporate_actions": corporate_actions, "payouts": payouts.len()})).await;
    json!({"dividends": dividends, "corporateActions": corporate_actions, "payouts": payouts.len()})
}

/// Corporate actions on their own, from the same payouts source.
pub async fn corporate_actions_refresh(http: &reqwest::Client) -> Value {
    let started = now_iso();
    let payouts = match fetch_all_payouts(http).await {
        Ok(p) => p,
        Err(e) => return json!({"error": e}),
    };
    let rows: Vec<Value> = payouts.iter().filter(|p| validate::dividend_ok(fnum(&parse::payout_to_dividend_row(p), "dps"), p.closure_from.as_deref(), p.closure_to.as_deref())).map(corporate_action_row).collect();
    let stored = push_in_batches(&rows, async |c| push_corporate_actions(c).await).await;
    set_freshness("corporate_actions", "fresh", Some(&started), Some(&now_iso())).await;
    record_ingest_run("corporate_actions", &started, &now_iso(), json!({"corporate_actions": stored})).await;
    json!({"corporateActions": stored})
}

/// The market-wide announcement listing (with filing links) plus the KSE100 constituents.
pub async fn announcements_refresh(http: &reqwest::Client, pages: Option<usize>) -> Value {
    const PAGE: usize = 100;
    let started = now_iso();
    let pages = pages.filter(|p| *p > 0).unwrap_or(6);
    let b = base();
    let mut rows = Vec::new();
    for page in 0..pages {
        let body = format!("type=C&symbol=&query=&count={PAGE}&offset={}&date_from=&date_to=&page=annc", page * PAGE);
        let Ok(html) = post_form(http, "/announcements", &body).await else { break };
        let parsed = parse::parse_announcement_rows(&html, &b);
        let len = parsed.len();
        rows.extend(parsed);
        if len < PAGE {
            break;
        }
        sleep_ms(200).await;
    }
    let push: Vec<Value> = rows.iter().map(|r| json!({"symbol": r.symbol, "announcement_date": r.date, "time": sv(r.time.as_deref()), "title": r.title, "company_name": r.company, "doc_url": sv(r.document_url.as_deref()), "source": "psx"})).collect();
    let announcements = push_in_batches(&push, async |c| push_announcements(c).await).await;

    // KSE100 constituents; an unavailable page leaves membership as it was.
    let mut membership = 0;
    if let Ok(html) = get_text(http, "/indices/KSE100").await {
        let members: Vec<String> = parse::parse_index_members(&html).into_iter().map(|m| m.symbol).collect();
        if !members.is_empty() {
            membership = set_index_membership("KSE100", &members).await["updated"].as_u64().unwrap_or(0);
        }
    }
    set_freshness("announcements", "fresh", Some(&started), Some(&now_iso())).await;
    record_ingest_run("announcements", &started, &now_iso(), json!({"announcements": announcements, "membership_updated": membership})).await;
    json!({"announcements": announcements, "membership": membership})
}

/// Income statements from company pages for a set of symbols, plus an optional scan of filing PDFs.
pub async fn financials_refresh(http: &reqwest::Client, symbols: Option<Vec<String>>, limit: Option<usize>) -> Value {
    let started = now_iso();
    let mut symbols = symbols.unwrap_or_default();
    if symbols.is_empty() {
        let mut f: Vec<(String, String)> = company_freshness().into_iter().map(|(s, t)| (s, t.unwrap_or_default())).collect();
        f.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
        symbols = f.into_iter().map(|x| x.0).collect();
    }
    symbols.truncate(limit.filter(|l| *l > 0).unwrap_or(40));
    let (mut financials, mut failed) = (0u64, 0u64);
    for (i, s) in symbols.iter().enumerate() {
        if i > 0 {
            sleep_ms(1500).await;
        }
        let symbol = s.to_uppercase();
        match get_text(http, &format!("/company/{symbol}")).await {
            Ok(html) => {
                let parsed = parse::parse_company(&symbol, &html);
                financials += push_in_batches(&income_rows(&symbol, &parsed), async |c| push_financials(c).await).await;
            }
            Err(_) => failed += 1,
        }
    }
    set_freshness("financials", "fresh", Some(&started), Some(&now_iso())).await;
    let stats = json!({"financials": financials, "failed": failed});
    record_ingest_run("financials", &started, &now_iso(), stats.clone()).await;
    stats
}

/// Companies the daily summary file lists that the store does not know yet: nothing else discovers new symbols, so a company
/// missing from the first import would stay missing (its price history refused as "not found"). The sector comes from the
/// companies already known on the same PSX sector code; the company page jobs fill in the rest of the profile later.
pub async fn add_unknown_companies(bars: &[mktsummary::SummaryBar]) -> usize {
    let mut by_code: HashMap<String, HashMap<(String, String), usize>> = HashMap::new();
    for b in bars {
        if let Some(c) = store::get("companies", &b.symbol) {
            let (id, name) = (fstr(&c, "sector_id").unwrap_or("").to_string(), fstr(&c, "sector_name").unwrap_or("").to_string());
            if !id.is_empty() && id != "unknown" && !b.sector_code.is_empty() {
                *by_code.entry(b.sector_code.clone()).or_default().entry((id, name)).or_default() += 1;
            }
        }
    }
    let mut added = 0;
    let mut seen: HashSet<String> = HashSet::new();
    for b in bars {
        if b.symbol.is_empty() || !seen.insert(b.symbol.clone()) || store::get("companies", &b.symbol).is_some() {
            continue;
        }
        let sector = by_code.get(&b.sector_code).and_then(|m| m.iter().max_by_key(|(_, n)| **n).map(|(k, _)| k.clone()));
        let mut a = json!({"symbol": b.symbol, "name": if b.name.is_empty() { Value::Null } else { json!(b.name) }, "listing_status": "listed", "retrieved_at": now_iso()});
        if let Some((id, name)) = sector {
            a["sector_id"] = json!(id);
            a["sector_name"] = json!(name);
        }
        upsert_company(&a).await;
        added += 1;
    }
    added
}

/// Every symbol's full session from PSX's daily market summary download.
pub async fn market_summary_day(http: &reqwest::Client, date: Option<String>, recompute: bool) -> Value {
    let date = date.unwrap_or_else(calendar::today);
    let url = format!("{}/download/mkt_summary/{date}.Z", base());
    let r = match http.get(&url).header("user-agent", USER_AGENT).timeout(Duration::from_secs(60)).send().await {
        Ok(r) => r,
        Err(e) => return json!({"error": e.to_string()}),
    };
    if r.status().as_u16() == 404 {
        return json!({"date": date, "missing": true});
    }
    if !r.status().is_success() {
        return json!({"error": format!("market summary {date} returned HTTP {}", r.status().as_u16())});
    }
    let bytes = match r.bytes().await {
        Ok(b) => b,
        Err(e) => return json!({"error": e.to_string()}),
    };
    let text = match mktsummary::unzip_first(&bytes) {
        Ok(t) => t,
        Err(e) => return json!({"error": e}),
    };
    let bars = mktsummary::parse(&text);
    let companies_added = add_unknown_companies(&bars).await;
    let rows: Vec<Value> = bars.iter().map(|r| json!({"symbol": r.symbol, "trade_date": r.trade_date, "open": n(r.open), "high": n(r.high), "low": n(r.low), "close": r.close, "volume": n(r.volume), "ldcp": n(r.ldcp), "source": "psx-mkt-summary"})).collect();
    push_in_batches(&rows, async |c| push_daily_prices(c).await).await;
    // The next session is looked at too: when an older file arrives late, its close is what that session was waiting for.
    let symbols: Vec<String> = bars.iter().map(|b| b.symbol.clone()).collect();
    let ex_events = record_reference_drops(&date, &symbols).await + record_reference_drops(&calendar::next_trading_day(&date), &symbols).await;
    let mut out = json!({"date": date, "ex_events": ex_events, "bars": rows.len(), "chunks": rows.len().div_ceil(150), "companies_added": companies_added});
    // Liquidity, drawdowns and 52 week ranges read these bars: refresh the screener now that they landed.
    if recompute {
        out["recomputed"] = recompute_screener_batch().await;
    }
    // "Loaded through" only ever moves forward: filling an older session (the history rebuild) must not make the data look old.
    let newest = store::get("dataset_freshness", "prices_mkt_summary").and_then(|f| fstr(&f, "updated_at").map(String::from)).unwrap_or_default();
    if date.as_str() >= newest.as_str() {
        // Reading the same session again (every restart does) keeps the time it first became final.
        let first = store::get("dataset_freshness", "eod_last_file").filter(|f| fstr(f, "session") == Some(date.as_str())).and_then(|f| fstr(&f, "loaded_at").map(String::from));
        set_freshness("prices_mkt_summary", "fresh", Some(&date), Some(&now_iso())).await;
        store::put("dataset_freshness", vec![json!({"dataset": "eod_last_file", "status": "fresh", "session": date, "bars": rows.len(), "loaded_at": first.unwrap_or_else(now_iso), "updated_at": date, "retrieved_at": now_iso()})]).await;
    }
    out
}

/// A few liquid symbols that trade every session: a trading day where none of them has a bar is a day nothing was recorded.
const PROBE_SYMBOLS: &[&str] = &["OGDC", "HBL", "LUCK", "ENGRO", "PPL", "UBL"];

/// Trading sessions in the last `days` days (today excluded until its file is due) with no final bars stored, oldest first.
pub fn missing_sessions(days: i64) -> Vec<String> {
    missing_sessions_at(days, calendar::pkt_now())
}

fn missing_sessions_at(days: i64, now: chrono::DateTime<chrono::FixedOffset>) -> Vec<String> {
    let last = settled_session(now);
    let mut d = calendar::add_days(&now.format("%Y-%m-%d").to_string(), -days);
    let mut out = Vec::new();
    while d <= last {
        // A session is settled once PSX's end of day file has been loaded for it (its bars say so in `source`); a day with no bars,
        // or only provisional ones from the company pages, is fetched.
        let settled = PROBE_SYMBOLS.iter().any(|s| store::get("daily_prices", &format!("{s}|{d}")).is_some_and(|b| b["source"].as_str() == Some("psx-mkt-summary")));
        if calendar::is_trading_day(&d) && !settled {
            out.push(d.clone());
        }
        d = calendar::add_days(&d, 1);
    }
    out
}

/// Fills every missed session of the last `days` days from PSX's daily market summary files, then refreshes the screener.
/// A day PSX has not published (404) is rechecked after a week (see absent_days). Runs daily and once at start, so a missed close heals itself.
/// Days PSX answered 404 for (no market summary file), with when that was seen: kept on disk so the 20 minute catch-up
/// does not fetch the same unpublished days again. A day is retried after a week, and days of the last week always.
fn absent_days() -> &'static std::sync::Mutex<std::collections::HashMap<String, i64>> {
    static A: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, i64>>> = std::sync::OnceLock::new();
    A.get_or_init(|| std::sync::Mutex::new(crate::persist::load("psx-absent-days").unwrap_or_default()))
}

pub async fn market_summary_catch_up(http: &reqwest::Client, days: i64, max: usize) -> Value {
    let now = chrono::Utc::now().timestamp();
    let recent = calendar::add_days(&calendar::today(), -7);
    let mut missing = missing_sessions(days.clamp(1, 2200));
    let skipped_absent = {
        let a = absent_days().lock().unwrap();
        let before = missing.len();
        missing.retain(|d| d.as_str() >= recent.as_str() || a.get(d).is_none_or(|seen| now - seen >= 7 * 86_400));
        before - missing.len()
    };
    // Newest first, at most `max` per run: the sessions a scanner reads most come first, and a long rebuild of the history
    // (the old price feed left most bars without open, high, low) is spread over many runs instead of holding the line for hours.
    missing.reverse();
    let total_missing = missing.len();
    missing.truncate(max.max(1));
    let mut filled = Vec::new();
    let mut absent = Vec::new();
    for (i, date) in missing.iter().enumerate() {
        if i > 0 {
            sleep_ms(1000).await;
        }
        let r = market_summary_day(http, Some(date.clone()), i == missing.len() - 1).await;
        if r.get("bars").is_some() {
            filled.push(date.clone());
        } else {
            if r.get("missing").is_some() {
                absent_days().lock().unwrap().insert(date.clone(), now);
            }
            absent.push(date.clone());
        }
    }
    if !absent.is_empty() {
        let snapshot = absent_days().lock().unwrap().clone();
        crate::persist::save("psx-absent-days", &snapshot);
    }
    if !filled.is_empty() {
        tracing::info!(filled = filled.len(), still_missing = total_missing.saturating_sub(filled.len()), "psx ingest: market summary catch-up filled sessions");
    }
    json!({"checked_days": days, "missing": total_missing, "skippedNotPublished": skipped_absent, "filled": filled, "not_published": absent, "left": total_missing.saturating_sub(filled.len() + absent.len())})
}

/// Every session from `from` to `to`, one day at a time (a second apart); the last one refreshes the screener.
pub async fn market_summary_backfill(http: &reqwest::Client, from: &str, to: &str) -> Value {
    let mut days = Vec::new();
    let mut d = if calendar::is_trading_day(from) { from.to_string() } else { calendar::next_trading_day(from) };
    while d.as_str() <= to && days.len() < 400 {
        days.push(d.clone());
        d = calendar::next_trading_day(&d);
    }
    for (i, date) in days.iter().enumerate() {
        if i > 0 {
            sleep_ms(1000).await;
        }
        let r = market_summary_day(http, Some(date.clone()), i == days.len() - 1).await;
        if let Some(e) = r.get("error") {
            tracing::warn!(date = %date, error = %e, "psx ingest: market summary backfill day failed");
        }
    }
    set_freshness("mkt_summary_backfill", "fresh", Some(to), Some(&now_iso())).await;
    json!({"days": days.len(), "from": days.first(), "to": days.last()})
}

/// One time: loads the official files again for every session since `from`, because company pages could replace their bars
/// until 2026-12-30. Marked done only when no file failed, else the next start tries again.
async fn official_bars_restore(http: &reqwest::Client, from: &str) -> Value {
    let today = calendar::today();
    let mut d = if calendar::is_trading_day(from) { from.to_string() } else { calendar::next_trading_day(from) };
    let (mut loaded, mut failed) = (0, Vec::new());
    while d < today {
        let r = market_summary_day(http, Some(d.clone()), false).await;
        if r.get("bars").is_some() {
            loaded += 1;
        } else if r.get("missing").is_none() {
            failed.push(d.clone());
        }
        sleep_ms(1000).await;
        d = calendar::next_trading_day(&d);
    }
    recompute_screener_batch().await;
    if failed.is_empty() {
        set_freshness("official_bars_restored", "fresh", Some(&today), Some(&now_iso())).await;
    }
    json!({"loaded": loaded, "failed": failed})
}

async fn members_job(http: &reqwest::Client, page: &str, index_id: &str, min: usize, dataset: &str) -> Value {
    let html = match get_text(http, page).await {
        Ok(h) => h,
        Err(e) => return json!({"error": e}),
    };
    let members: Vec<String> = parse::parse_index_members(&html).into_iter().map(|m| m.symbol).collect();
    // A short page means a bad read: ignored rather than clearing every flag.
    if members.len() < min {
        return json!({"members": members.len(), "updated": 0, "skipped": format!("fewer than {min} members parsed")});
    }
    let res = set_index_membership(index_id, &members).await;
    let at = now_iso();
    set_freshness(dataset, "fresh", Some(&at), Some(&at)).await;
    json!({"members": members.len(), "updated": res["updated"]})
}

/// KMI All Share constituents (PSX's Shariah-compliant universe).
pub async fn kmi_refresh(http: &reqwest::Client) -> Value {
    members_job(http, "/indices/KMIALLSHR", "KMIALLSHR", 150, "kmi_members").await
}

/// KSE-100 constituents.
pub async fn kse100_refresh(http: &reqwest::Client) -> Value {
    members_job(http, "/indices/KSE100", "KSE100", 90, "kse100_members").await
}

/// KSE30, KMI30 and PSXDIV20 members (fixed size baskets: under 15 names is a bad page).
pub async fn small_index_members_refresh(http: &reqwest::Client) -> Value {
    let mut out = serde_json::Map::new();
    for (i, id) in ["KSE30", "KMI30", "PSXDIV20"].iter().enumerate() {
        if i > 0 {
            sleep_ms(1500).await;
        }
        let r = match get_text(http, &format!("/indices/{id}")).await {
            Ok(html) => {
                let members: Vec<String> = parse::parse_index_members(&html).into_iter().map(|m| m.symbol).collect();
                if members.len() < 15 {
                    json!({"members": members.len(), "skipped": "fewer than 15 members parsed"})
                } else {
                    json!({"members": members.len(), "updated": set_index_membership(id, &members).await["updated"]})
                }
            }
            Err(e) => json!({"error": e}),
        };
        out.insert(id.to_string(), r);
    }
    let at = now_iso();
    set_freshness("small_index_members", "fresh", Some(&at), Some(&at)).await;
    Value::Object(out)
}

// ---------------------------------------------------------------------------
// marketRefresh (refresh.ts): intraday quotes from /market-watch. PSX answers it with 404 now, so every failure here
// returns a soft result instead of an error.
// ---------------------------------------------------------------------------

pub async fn market_refresh(http: &reqwest::Client, force: bool) -> Value {
    let today = calendar::today();
    if !force && !calendar::is_trading_day(&today) {
        return json!({"skipped": "not a trading day"});
    }
    // Authoritative trading-day signal: did the KSE100 print today?
    if !force
        && let Ok(raw) = get_text(http, "/timeseries/int/KSE100").await
        && let Some((ts, _)) = parse::parse_intraday(&raw).last().copied()
        && let Some(t) = DateTime::from_timestamp(ts, 0)
        && (t + chrono::Duration::hours(5)).format("%Y-%m-%d").to_string() != today
    {
        return json!({"skipped": "psx has no prints today"});
    }
    let retrieved = calendar::pkt_stamp();
    let html = match get_text(http, "/market-watch").await {
        Ok(h) => h,
        Err(e) => return json!({"skipped": "market-watch unavailable", "error": e}),
    };
    let parsed = parse::parse_market_watch(&html);
    let mut rejected = 0u64;
    let mut rows: Vec<Value> = Vec::new();
    for q in &parsed {
        if !validate::quote_ok(&q.symbol, q.price, q.high, q.low, q.volume) {
            rejected += 1;
            continue;
        }
        let pct = q.change_pct.or(match (q.price, q.ldcp) {
            (Some(p), Some(l)) if l != 0.0 => Some(p / l - 1.0),
            _ => None,
        });
        let change = q.change.or(match (q.price, q.ldcp) {
            (Some(p), Some(l)) => Some(p - l),
            _ => None,
        });
        rows.push(json!({
            "symbol": q.symbol, "price": n(q.price), "ldcp": n(q.ldcp), "open": n(q.open), "high": n(q.high), "low": n(q.low),
            "change": n(change), "change_pct": n(pct), "volume": n(q.volume), "value_traded": null, "marker": sv(q.marker.as_deref()),
            "sector": sv(q.sector.as_deref()), "low_52": null, "high_52": null, "pe": null, "pe_ttm": null, "market_cap_m": null,
            "free_float_m": null, "source": "psx", "retrieved_at": retrieved, "timestamp": retrieved,
        }));
    }
    let mut stored = 0u64;
    for chunk in rows.chunks(BATCH) {
        let r = push_quotes(chunk).await;
        stored += r["stored"].as_u64().unwrap_or(0);
        rejected += r["rejected"].as_u64().unwrap_or(0);
    }
    // Screener rows follow the quote by arithmetic; the full recompute runs once after the close.
    let light: Vec<Value> = rows.iter().map(|r| json!({"symbol": r["symbol"], "price": r["price"], "change_pct": r["change_pct"], "market_cap_m": r["market_cap_m"], "pe": r["pe"], "marker": r["marker"]})).collect();
    for chunk in light.chunks(200) {
        refresh_screener_prices(chunk).await;
    }
    if stored < 300 {
        set_freshness("quotes", "degraded", Some(&retrieved), Some(&retrieved)).await;
    }

    // End-of-close window (15:30-15:59 PKT): append today's EOD bar for every symbol from the snapshot.
    let now = calendar::pkt_now();
    let minutes = now.hour() * 60 + now.minute();
    let in_close_window = force || (15 * 60 + 30..16 * 60).contains(&minutes);
    if in_close_window {
        let bars: Vec<Value> = parsed
            .iter()
            .filter(|q| q.price.is_some() && validate::quote_ok(&q.symbol, q.price, q.high, q.low, q.volume))
            .map(|q| json!({"symbol": q.symbol, "trade_date": today, "open": n(q.open), "high": n(q.high), "low": n(q.low), "close": q.price, "volume": n(q.volume), "source": "psx"}))
            .collect();
        push_in_batches(&bars, async |c| push_daily_prices(c).await).await;
        // Re-sync KSE-100 membership daily so the flag can never silently rot.
        if let Ok(h) = get_text(http, "/indices/KSE100").await {
            let members: Vec<String> = parse::parse_index_members(&h).into_iter().map(|m| m.symbol).collect();
            if members.len() >= 90 {
                set_index_membership("KSE100", &members).await;
            }
        }
    }
    let mut indices = 0;
    if let Ok(h) = get_text(http, "/").await {
        let rows: Vec<Value> = parse::parse_indices(&h).into_iter().map(|ix| json!({"index_id": ix.id, "name": ix.id, "ts": retrieved, "value": n(ix.value), "change": n(ix.change), "change_pct": n(ix.change_pct)})).collect();
        indices = rows.len();
        push_index_quotes(&rows).await;
    }
    let mut out = json!({"stored": stored, "rejected": rejected, "indices": indices, "retrieved_at": retrieved});
    if !in_close_window {
        return out;
    }
    // Once per trading day, after the EOD bars are in: the full screener recompute, throttled to one per 6 hours.
    let last = store::get("dataset_freshness", "screener_batch").and_then(|f| fstr(&f, "retrieved_at").and_then(super::render::parse_ms)).unwrap_or(0);
    if Utc::now().timestamp_millis() - last < 6 * 3_600_000 {
        out["skipped"] = json!("screener batch already ran today");
        return out;
    }
    let at = calendar::pkt_stamp();
    set_freshness("screener_batch", "running", Some(&at), Some(&at)).await;
    tokio::spawn(async {
        recompute_screener_batch().await;
    });
    out["screener_batch"] = json!("scheduled");
    out
}

// ---------------------------------------------------------------------------
// News (news_ingest.ts)
// ---------------------------------------------------------------------------

const FEEDS: &[(&str, &str)] = &[
    ("https://news.google.com/rss/search?q=%22Pakistan+Stock+Exchange%22+OR+%22PSX%22+when:2d&hl=en-PK&gl=PK&ceid=PK:en", "Google News"),
    ("https://www.dawn.com/feeds/home", "Dawn"),
    ("https://www.brecorder.com/feeds/latest-news", "Business Recorder"),
];

fn decode_xml(s: &str) -> String {
    static CDATA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<!\[CDATA\[(.*?)\]\]>").expect("re"));
    static TAGS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").expect("re"));
    static WS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").expect("re"));
    let t = CDATA.replace_all(s, "$1");
    let t = TAGS.replace_all(&t, "");
    let t = t.replace("&nbsp;", " ").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'");
    WS.replace_all(&t, " ").trim().to_string()
}

/// Symbols whose company name or ticker a headline mentions (at most 4, comma separated).
pub fn tag_symbols(title: &str, companies: &[(String, String)]) -> Option<String> {
    static NON_ALNUM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^A-Z0-9 ]").expect("re"));
    static WS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").expect("re"));
    static PARENS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\(.*?\)").expect("re"));
    let norm = |s: &str| WS.replace_all(&NON_ALNUM.replace_all(s, " "), " ").to_string();
    let t = format!(" {} ", norm(&title.to_uppercase()));
    let mut hits: Vec<String> = Vec::new();
    for (symbol, name) in companies {
        if name.is_empty() {
            continue;
        }
        let nm = norm(&PARENS.replace_all(&name.to_uppercase(), "")).trim().to_string();
        let words: Vec<&str> = nm.split(' ').collect();
        // Long distinctive names only, to avoid false hits from short generic words.
        if nm.chars().count() >= 6 && t.contains(&format!(" {} ", words[0])) && t.contains(words[words.len() - 1]) {
            hits.push(symbol.clone());
            continue;
        }
        if symbol.chars().count() >= 3 && t.contains(&format!(" {symbol} ")) {
            hits.push(symbol.clone());
        }
    }
    let mut uniq: Vec<String> = Vec::new();
    for h in hits {
        if !uniq.contains(&h) {
            uniq.push(h);
        }
    }
    if uniq.is_empty() { None } else { Some(uniq.into_iter().take(4).collect::<Vec<_>>().join(",")) }
}

/// (title, link, pubDate) of each RSS item.
fn parse_feed(xml: &str) -> Vec<(String, String, String)> {
    static TITLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<title>(.*?)</title>").expect("re"));
    static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<link>(.*?)</link>").expect("re"));
    static PUB: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<pubDate>(.*?)</pubDate>").expect("re"));
    let get = |re: &Regex, item: &str| re.captures(item).map(|c| decode_xml(&c[1])).unwrap_or_default();
    xml.split("<item>").skip(1).map(|b| b.split("</item>").next().unwrap_or("")).map(|item| (get(&TITLE, item), get(&LINK, item), get(&PUB, item))).collect()
}

/// Stores a headline unless already known (key: first 120 characters of the title, lowercased, plus the link).
pub async fn insert_news(title: &str, url: &str, published: &str, source: &str, symbols: Option<&str>) -> u64 {
    let key = format!("{}|{url}", title.chars().take(120).collect::<String>().to_lowercase());
    if store::get("news", &key).is_some() {
        return 0;
    }
    store::put("news", vec![json!({"news_key": key, "symbol": sv(symbols), "title": title, "url": url, "published": published, "source": source})]).await;
    1
}

/// Pakistani market RSS feeds into the news table, tagged with company symbols. A failing feed is skipped.
pub async fn news_refresh(http: &reqwest::Client) -> Value {
    let companies: Vec<(String, String)> = store::all("companies").iter().map(|c| (fstr(c, "symbol").unwrap_or("").to_string(), fstr(c, "name").unwrap_or("").to_string())).collect();
    let now = now_iso();
    let (mut inserted, skipped) = (0u64, 0u64);
    let mut feeds: Vec<Value> = Vec::new();
    for (url, source) in FEEDS {
        let res = http.get(*url).header("user-agent", "Mozilla/5.0 (compatible; psx-lens/0.1)").timeout(Duration::from_secs(30)).send().await;
        let xml = match res {
            Ok(r) if r.status().is_success() => match r.text().await {
                Ok(t) => t,
                Err(e) => {
                    feeds.push(json!({"source": source, "items": 0, "error": e.to_string().chars().take(120).collect::<String>()}));
                    continue;
                }
            },
            Ok(r) => {
                feeds.push(json!({"source": source, "items": 0, "error": format!("HTTP {}", r.status().as_u16())}));
                continue;
            }
            Err(e) => {
                feeds.push(json!({"source": source, "items": 0, "error": e.to_string().chars().take(120).collect::<String>()}));
                continue;
            }
        };
        for (title, link, pubd) in parse_feed(&xml) {
            if title.is_empty() {
                continue;
            }
            let published = DateTime::parse_from_rfc2822(&pubd).map(|d| d.with_timezone(&Utc).to_rfc3339_opts(chrono::SecondsFormat::Millis, true)).unwrap_or_else(|_| now.clone());
            let tags = tag_symbols(&title, &companies);
            let stored = insert_news(&title, &link, &published, source, tags.as_deref()).await;
            inserted += stored;
            if stored > 0 {
                feeds.push(json!({"source": source, "items": 1}));
            }
        }
    }
    json!({"inserted": inserted, "skipped": skipped, "ran_at": now, "feeds": feeds})
}

// ---------------------------------------------------------------------------
// Manual trigger and scheduler (crons.ts)
// ---------------------------------------------------------------------------

/// Runs a job by its Convex function name (args as JSON, same names as the Convex args). Err when the job
/// reported an error or the name is unknown.
pub async fn run_job(http: &reqwest::Client, name: &str, args: &Value) -> Result<Value, String> {
    let usize_arg = |k: &str| arg_u64(args, k).map(|x| x as usize);
    let out = match name {
        "faceValueSweep" => face_value_sweep(http, usize_arg("limit")).await,
        "companyQuotesCatchUp" => company_quotes_catch_up(http, usize_arg("limit")).await,
        "screenerQuotes" => screener_quotes_refresh(http, arg_bool(args, "force")).await,
        "dividendsFromAnnouncements" => dividends_from_stored_announcements().await,
        "companyQuotesRefresh" => company_quotes_refresh(http, arg_strs(args, "symbols"), usize_arg("chunk"), arg_u64(args, "delay_ms")).await,
        "companiesRefresh" => companies_refresh(http, usize_arg("limit"), arg_strs(args, "symbols"), arg_bool(args, "eod"), arg_u64(args, "delay_ms")).await,
        "dailyPricesRefresh" => daily_prices_refresh(http, usize_arg("limit")).await,
        "dailyPricesBackfill" => daily_prices_backfill(http, arg_strs(args, "symbols"), usize_arg("limit")).await,
        "dividendsRefresh" => dividends_refresh(http).await,
        "corporateActionsRefresh" => corporate_actions_refresh(http).await,
        "announcementsRefresh" => announcements_refresh(http, usize_arg("pages")).await,
        "financialsRefresh" => financials_refresh(http, arg_strs(args, "symbols"), usize_arg("limit")).await,
        "marketSummaryDay" => market_summary_day(http, arg_str(args, "date"), arg_bool(args, "recompute")).await,
        "marketSummaryCatchUp" => market_summary_catch_up(http, arg_u64(args, "days").map(|d| d as i64).unwrap_or(45), arg_u64(args, "max").map(|m| m as usize).unwrap_or(120)).await,
        "officialBarsRestore" => official_bars_restore(http, &arg_str(args, "from").unwrap_or_else(|| calendar::add_days(&calendar::today(), -60))).await,
        "referenceDropsBackfill" => reference_drops_backfill(&arg_str(args, "from").unwrap_or_else(|| "2026-11-09".into())).await,
        "marketSummaryBackfill" => {
            let (Some(from), Some(to)) = (arg_str(args, "from"), arg_str(args, "to")) else { return Err("marketSummaryBackfill needs from and to".into()) };
            market_summary_backfill(http, &from, &to).await
        }
        "kmiRefresh" => kmi_refresh(http).await,
        "kse100Refresh" => kse100_refresh(http).await,
        "smallIndexMembersRefresh" => small_index_members_refresh(http).await,
        "sectorsRefresh" => sectors_refresh().await,
        "marketRefresh" => market_refresh(http, arg_bool(args, "force")).await,
        "newsRefresh" => news_refresh(http).await,
        "dedupeDividends" => dedupe_dividends().await,
        "eodGapsCheck" => eod_gaps_check(http, arg_u64(args, "limit").map(|x| x as usize)).await,
        "classifyCompanies" => classify_companies().await,
        "normalizeQuoteUnits" => normalize_quote_units().await,
        "recomputeScreenerBatch" => recompute_screener_batch().await,
        "rebuildBenchmark" => rebuild_benchmark().await,
        "rebuildSectors" => rebuild_sectors(&arg_str(args, "computed_at").unwrap_or_else(now_iso)).await,
        "recomputeScreenerStats" => {
            let Some(s) = arg_str(args, "symbol") else { return Err("recomputeScreenerStats needs symbol".into()) };
            json!({"stored": recompute_screener_stats(&s).await as u8})
        }
        other => return Err(format!("unknown job {other}")),
    };
    match out.get("error").and_then(|e| e.as_str()) {
        Some(e) => Err(e.to_string()),
        None => Ok(out),
    }
}

#[derive(Clone, Copy)]
enum Sched {
    /// Every N minutes, first run at start.
    Every(u64),
    /// At hour:minute UTC on these weekdays (0 = Sunday).
    At { hour: u32, minute: u32, days: &'static [u32] },
}

struct Job {
    name: &'static str,
    func: &'static str,
    sched: Sched,
    args: &'static str,
    /// Talks to PSX: runs under the single visitor lock.
    psx: bool,
}

const WEEKDAYS: &[u32] = &[1, 2, 3, 4, 5];
const SUNDAY: &[u32] = &[0];
const MONDAY: &[u32] = &[1];

/// convex/crons.ts, UTC. marketRefresh (every 5 minutes) and dividendsRefresh are left out as the worker left them out.
const JOBS: &[Job] = &[
    Job { name: "prices from company pages (after close)", func: "companyQuotesRefresh", sched: Sched::At { hour: 11, minute: 0, days: WEEKDAYS }, args: "{}", psx: true },
    Job { name: "prices every 10 minutes (screener)", func: "screenerQuotes", sched: Sched::Every(10), args: "{}", psx: true },
    Job { name: "face values (dividends at the right face value)", func: "faceValueSweep", sched: Sched::Every(30), args: r#"{"limit":120}"#, psx: true },
    Job { name: "prices from company pages (catch-up)", func: "companyQuotesCatchUp", sched: Sched::Every(15), args: r#"{"limit":60}"#, psx: true },
    Job { name: "market summary bars (after close)", func: "marketSummaryDay", sched: Sched::At { hour: 11, minute: 30, days: WEEKDAYS }, args: r#"{"recompute":true}"#, psx: true },
    Job { name: "shares without a candle (their PSX pages)", func: "eodGapsCheck", sched: Sched::Every(10), args: "{}", psx: true },
    Job { name: "market summary history rebuild", func: "marketSummaryCatchUp", sched: Sched::Every(20), args: r#"{"days":2200,"max":150}"#, psx: true },
    Job { name: "market summary catch-up", func: "marketSummaryCatchUp", sched: Sched::At { hour: 12, minute: 0, days: WEEKDAYS }, args: r#"{"days":45}"#, psx: true },
    Job { name: "sector list", func: "sectorsRefresh", sched: Sched::At { hour: 12, minute: 15, days: WEEKDAYS }, args: "{}", psx: false },
    Job { name: "company pages (staleness frontier)", func: "companiesRefresh", sched: Sched::At { hour: 12, minute: 30, days: WEEKDAYS }, args: r#"{"limit":60}"#, psx: true },
    Job { name: "announcements listing", func: "announcementsRefresh", sched: Sched::At { hour: 13, minute: 0, days: WEEKDAYS }, args: r#"{"pages":6}"#, psx: true },
    Job { name: "financial statements", func: "financialsRefresh", sched: Sched::At { hour: 3, minute: 0, days: SUNDAY }, args: r#"{"limit":120}"#, psx: true },
    Job { name: "dividend dedupe", func: "dedupeDividends", sched: Sched::At { hour: 22, minute: 0, days: SUNDAY }, args: "{}", psx: false },
    Job { name: "KSE-100 members", func: "kse100Refresh", sched: Sched::At { hour: 4, minute: 0, days: MONDAY }, args: "{}", psx: true },
    Job { name: "KMI All Share (Shariah) members", func: "kmiRefresh", sched: Sched::At { hour: 4, minute: 15, days: MONDAY }, args: "{}", psx: true },
    Job { name: "KSE-30, KMI-30 and Dividend 20 members", func: "smallIndexMembersRefresh", sched: Sched::At { hour: 4, minute: 30, days: MONDAY }, args: "{}", psx: true },
    Job { name: "news refresh", func: "newsRefresh", sched: Sched::Every(60), args: "{}", psx: false },
];

/// One-time jobs the worker ran on the first tick whose freshness row was missing.
const ONCE: &[(&str, &str, &str)] = &[
    ("sectors", "sectorsRefresh", "{}"),
    ("dividends_from_announcements", "dividendsFromAnnouncements", "{}"),
    ("kse100_members", "kse100Refresh", "{}"),
    ("kmi_members", "kmiRefresh", "{}"),
    ("small_index_members", "smallIndexMembersRefresh", "{}"),
    ("screener_rebuilt", "recomputeScreenerBatch", "{}"),
    ("mkt_summary_backfill", "marketSummaryBackfill", r#"{"from":"2026-08-28","to":"2026-11-06"}"#),
    ("official_bars_restored", "officialBarsRestore", r#"{"from":"2026-11-09"}"#),
    ("reference_drops_v1", "referenceDropsBackfill", r#"{"from":"2026-11-09"}"#),
];

/// Whether an At schedule fires in the minute of `t` (UTC).
fn at_matches(s: Sched, t: DateTime<Utc>) -> bool {
    match s {
        Sched::At { hour, minute, days } => t.hour() == hour && t.minute() == minute && days.contains(&t.weekday().num_days_from_sunday()),
        Sched::Every(_) => false,
    }
}

static RUNNING: LazyLock<Mutex<HashSet<&'static str>>> = LazyLock::new(Default::default);
static PSX_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct RunGuard(&'static str);

impl RunGuard {
    fn acquire(name: &'static str) -> Option<RunGuard> {
        // The guard is made only when the name was free. then_some would make it either way, and dropping the unused one
        // asks for the lock this line still holds: that deadlock froze the server (2026-12-23).
        RUNNING.lock().unwrap().insert(name).then(|| RunGuard(name))
    }
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        RUNNING.lock().unwrap().remove(self.0);
    }
}

async fn run_scheduled(http: reqwest::Client, name: &'static str, func: &'static str, args: &'static str, psx: bool) {
    // The guard comes before the lock: a job waiting for its turn is not queued a second time.
    let Some(_guard) = RunGuard::acquire(name) else {
        tracing::warn!(job = name, "psx ingest: still running, tick skipped");
        return;
    };
    let _turn = if psx { Some(PSX_LOCK.lock().await) } else { None };
    let started = Instant::now();
    tracing::info!(job = name, "psx ingest: start");
    crate::lastrun::job(name, "start");
    let args: Value = serde_json::from_str(args).unwrap_or(Value::Null);
    let res = run_job(&http, func, &args).await;
    crate::lastrun::job(name, "done");
    match res {
        Ok(v) => tracing::info!(job = name, ms = started.elapsed().as_millis() as u64, result = %v, "psx ingest: done"),
        Err(e) => tracing::warn!(job = name, ms = started.elapsed().as_millis() as u64, error = %e, "psx ingest: failed"),
    }
}

/// Starts the collectors' scheduler (one background task) when PSX_INGEST=1.
fn once_http_catch_up_due() -> bool {
    store::count("daily_prices") > 0
}

pub fn start(http: reqwest::Client) {
    if std::env::var("PSX_INGEST").as_deref() != Ok("1") {
        tracing::info!("psx ingest: scheduler off (set PSX_INGEST=1 to run the collectors)");
        return;
    }
    tokio::spawn(async move {
        tracing::info!(jobs = JOBS.len(), "psx ingest: scheduler on");
        // One-time jobs, after the store had a moment to load; only when there is data to build on.
        let once_http = http.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(60)).await;
            // Wait for the bundled data: the end of day file below creates bare companies for symbols not held yet, and
            // if it runs first the bundled rows for those symbols are skipped (how most sectors were lost, 2026-12).
            for _ in 0..60 {
                if store::get("dataset_freshness", "seed_market_v1").is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
            if store::count("companies") == 0 {
                return;
            }
            // Every symbol in the latest end of day file becomes a company if it is not one yet (the file lists all that traded).
            let last = calendar::last_trading_day(&calendar::today());
            let _ = run_job(&once_http, "marketSummaryDay", &json!({"date": last, "recompute": false})).await;
            // Heal any session missed while the collectors were off.
            if once_http_catch_up_due() {
                run_scheduled(once_http.clone(), "market summary catch-up (start)", "marketSummaryCatchUp", r#"{"days":120}"#, true).await;
            }
            for (dataset, func, args) in ONCE {
                if store::get("dataset_freshness", dataset).is_none() {
                    run_scheduled(once_http.clone(), dataset, func, args, true).await;
                }
            }
        });
        let market_watch = std::env::var("PSX_INGEST_MARKET_WATCH").as_deref() == Ok("1");
        let mut last_run: HashMap<&'static str, Instant> = HashMap::new();
        let mut last_minute: HashMap<&'static str, i64> = HashMap::new();
        let mut last_quotes = Instant::now() - Duration::from_secs(3600);
        loop {
            let now = Utc::now();
            let minute_key = now.timestamp() / 60;
            for job in JOBS {
                let due = match job.sched {
                    Sched::Every(m) => last_run.get(job.name).is_none_or(|t| t.elapsed() >= Duration::from_secs(m * 60)),
                    s => at_matches(s, now) && last_minute.get(job.name) != Some(&minute_key),
                };
                if due {
                    last_run.insert(job.name, Instant::now());
                    last_minute.insert(job.name, minute_key);
                    tokio::spawn(run_scheduled(http.clone(), job.name, job.func, job.args, job.psx));
                }
            }
            if market_watch && last_quotes.elapsed() >= Duration::from_secs(300) {
                last_quotes = Instant::now();
                tokio::spawn(run_scheduled(http.clone(), "quotes refresh", "marketRefresh", r#"{"force":false}"#, true));
            }
            tokio::time::sleep(Duration::from_secs(15)).await;
        }
    });
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn quote(symbol: &str, price: Value, change_pct: Value, volume: Value) -> Value {
        json!({"symbol": symbol, "price": price, "ldcp": 98.0, "open": null, "high": null, "low": null, "change": null, "change_pct": change_pct,
               "volume": volume, "value_traded": null, "marker": null, "sector": null, "low_52": null, "high_52": null, "pe": null, "pe_ttm": null,
               "market_cap_m": null, "free_float_m": null, "source": "psx", "retrieved_at": "2026-12-04T12:00:00.000Z", "timestamp": null})
    }

    #[tokio::test]
    async fn quote_keeps_previous_and_normalizes_percent() {
        assert!(upsert_quote_row(&quote("ZZQ1", json!(100.0), json!(2.04), json!(10))).await);
        let a = store::get("quotes", "ZZQ1").unwrap();
        assert!((a["change_pct"].as_f64().unwrap() - 0.0204).abs() < 1e-12, "percent became a fraction");
        // A row without price, change and volume leaves what is stored.
        assert!(upsert_quote_row(&quote("ZZQ1", Value::Null, Value::Null, json!(55))).await);
        let b = store::get("quotes", "ZZQ1").unwrap();
        assert_eq!(b["price"], json!(100.0));
        assert_eq!(b["volume"].as_f64(), Some(55.0));
        assert!((b["change_pct"].as_f64().unwrap() - 0.0204).abs() < 1e-12);
        assert_eq!(b["timestamp"], json!("2026-12-04T12:00:00.000Z"));
        // A fraction stays a fraction; an impossible quote is rejected.
        assert!(upsert_quote_row(&quote("ZZQ1", json!(101.0), json!(0.03), Value::Null)).await);
        assert_eq!(store::get("quotes", "ZZQ1").unwrap()["change_pct"], json!(0.03));
        assert!(!upsert_quote_row(&quote("ZZQ1", json!(-1.0), Value::Null, Value::Null)).await);
        assert_eq!(store::get("quotes", "ZZQ1").unwrap()["price"], json!(101.0));
    }

    #[tokio::test]
    async fn unknown_symbols_in_the_summary_become_companies() {
        let bar = |sym: &str, name: &str, code: &str| mktsummary::SummaryBar { symbol: sym.into(), trade_date: "2026-12-08".into(), open: None, high: None, low: None, close: 10.0, volume: Some(100.0), ldcp: Some(9.5), name: name.into(), sector_code: code.into() };
        upsert_company(&json!({"symbol": "ZZK1", "name": "Known Cement Limited", "retrieved_at": "2026-12-04T00:00:00.000Z", "sector_id": "cement", "sector_name": "Cement"})).await;
        let bars = vec![bar("ZZK1", "Known Cement Limited", "0804"), bar("ZZK2", "New Cement Limited", "0804"), bar("ZZK2", "New Cement Limited", "0804"), bar("ZZK3", "Other Co", "9999")];
        assert_eq!(add_unknown_companies(&bars).await, 2, "known symbols and repeats are not added again");
        let c = store::get("companies", "ZZK2").unwrap();
        assert_eq!(c["name"], "New Cement Limited");
        assert_eq!(c["listing_status"], "listed");
        assert_eq!(c["sector_id"], "cement", "the sector follows the sector code of a known company");
        assert!(store::get("companies", "ZZK3").is_some());
        assert_eq!(add_unknown_companies(&bars).await, 0);
    }

    #[tokio::test]
    async fn company_status_split_and_kind() {
        let base = |sym: &str, name: &str| json!({"symbol": sym, "name": name, "retrieved_at": "2026-12-04T00:00:00.000Z", "sector_id": "cement", "sector_name": "Cement"});
        upsert_company(&base("ZZC1", "Foo Pakistan LimitedDELISTED")).await;
        let c = store::get("companies", "ZZC1").unwrap();
        assert_eq!(c["name"], "Foo Pakistan Limited");
        assert_eq!(c["listing_status"], "delisted");
        assert_eq!(c["instrument_kind"], "ordinary");
        assert_eq!(c["eligible"], false);
        upsert_company(&base("ZZC2", "Bar Industries Limited")).await;
        let c = store::get("companies", "ZZC2").unwrap();
        assert_eq!((c["instrument_kind"].as_str(), c["eligible"].as_bool()), (Some("ordinary"), Some(true)));
        upsert_company(&base("ZZC3R1", "Baz Limited")).await;
        assert_eq!(store::get("companies", "ZZC3R1").unwrap()["instrument_kind"], "right");
        upsert_company(&base("ZZETF", "Some ETF")).await;
        assert_eq!(store::get("companies", "ZZETF").unwrap()["instrument_kind"], "etf");
        upsert_company(&base("ZZC4", "ZZC4")).await;
        assert_eq!(store::get("companies", "ZZC4").unwrap()["instrument_kind"], "other");
        upsert_company(&base("P01GHS150427", "1 Year GHS")).await;
        assert_eq!((store::get("companies", "P01GHS150427").unwrap()["instrument_kind"].as_str(), store::get("companies", "P01GHS150427").unwrap()["eligible"].as_bool()), (Some("debt"), Some(false)));
        upsert_company(&base("P01GIS210127", "1 Year GIS")).await;
        assert_eq!(store::get("companies", "P01GIS210127").unwrap()["instrument_kind"], "debt");
        upsert_company(&base("PK03TB010623", "3M T-Bill")).await;
        assert_eq!(store::get("companies", "PK03TB010623").unwrap()["instrument_kind"], "debt");
        upsert_company(&base("SNBLTFC3", "Soneri Bank TFC")).await;
        assert_eq!((store::get("companies", "SNBLTFC3").unwrap()["instrument_kind"].as_str(), store::get("companies", "SNBLTFC3").unwrap()["eligible"].as_bool()), (Some("debt"), Some(false)));
        upsert_company(&base("KELSC5", "K-Electric Sukuk 5")).await;
        assert_eq!(store::get("companies", "KELSC5").unwrap()["instrument_kind"], "debt");
        upsert_company(&base("PNSC", "Pakistan National Shipping Corp")).await;
        assert_eq!((store::get("companies", "PNSC").unwrap()["instrument_kind"].as_str(), store::get("companies", "PNSC").unwrap()["eligible"].as_bool()), (Some("ordinary"), Some(true)));
        upsert_company(&base("GEMMEL", "Mughal Energy Limited")).await;
        assert_eq!((store::get("companies", "GEMMEL").unwrap()["instrument_kind"].as_str(), store::get("companies", "GEMMEL").unwrap()["eligible"].as_bool()), (Some("gem"), Some(false)));
        upsert_company(&base("GCWLPRS", "Ghani Chemical Preference")).await;
        assert_eq!((store::get("companies", "GCWLPRS").unwrap()["instrument_kind"].as_str(), store::get("companies", "GCWLPRS").unwrap()["eligible"].as_bool()), (Some("preference"), Some(false)));
        upsert_company(&base("CLCPS", "Chenab Limited Preference")).await;
        assert_eq!(store::get("companies", "CLCPS").unwrap()["instrument_kind"], "preference");
        upsert_company(&base("ASLCPS", "Aisha Steel Convt (Pref) Right")).await;
        assert_eq!(store::get("companies", "ASLCPS").unwrap()["instrument_kind"], "preference");
        upsert_company(&base("ZZC8", "Some Co Right")).await;
        assert_eq!(store::get("companies", "ZZC8").unwrap()["instrument_kind"], "right");
        upsert_company(&base("AMBLR4", "Apna Microfinance Right 4")).await;
        assert_eq!(store::get("companies", "AMBLR4").unwrap()["instrument_kind"], "right");
        // A later write without a name keeps the stored one and the kse100 flag.
        upsert_company(&json!({"symbol": "ZZC2", "name": null, "retrieved_at": "2026-12-05T00:00:00.000Z"})).await;
        assert_eq!(store::get("companies", "ZZC2").unwrap()["name"], "Bar Industries Limited");
        // classifyCompanies repairs a stored name that still carries a marker.
        store::put("companies", vec![json!({"symbol": "ZZC5", "name": "Old Mills LimitedSUSPENDED", "listing_status": "listed", "kse100": false})]).await;
        classify_companies().await;
        let c = store::get("companies", "ZZC5").unwrap();
        assert_eq!((c["name"].as_str(), c["listing_status"].as_str(), c["eligible"].as_bool()), (Some("Old Mills Limited"), Some("suspended"), Some(false)));
        // A non-compliant share is still listed: the marker becomes its classification, on stored rows and on new writes.
        store::put("companies", vec![json!({"symbol": "ZZC6", "name": "Fuel Co Limited", "listing_status": "non-compliant", "eligible": false})]).await;
        classify_companies().await;
        upsert_company(&base("ZZC7", "Meat Co LimitedNON-COMPLIANT")).await;
        for s in ["ZZC6", "ZZC7"] {
            let c = store::get("companies", s).unwrap();
            assert_eq!((c["listing_status"].as_str(), c["market_classification"].as_str(), c["eligible"].as_bool()), (Some("listed"), Some("non-compliant"), Some(true)), "{s}");
        }
    }

    /// Today's real file and real pages: cargo test eod_gaps_live -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn eod_gaps_live() {
        let session = settled_session(calendar::pkt_now());
        let http = reqwest::Client::new();
        for s in ["SUHJ", "CJPL", "ACPL", "ARM", "CHWC", "SML", "GEMNETS", "ASRL", "LUCK", "TPLI"] {
            upsert_company(&json!({"symbol": s, "name": format!("{s} Limited"), "retrieved_at": now_iso()})).await;
        }
        println!("file {}", market_summary_day(&http, Some(session.clone()), false).await);
        println!("check {}", eod_gaps_check(&http, None).await);
        println!("again {}", eod_gaps_check(&http, None).await);
        let r = super::super::api_market::eod_day(&session, "scanner").unwrap();
        println!("count {} expected {} {}", r["count"], r["expected"], r["status_counts"]);
        for x in r["data"].as_array().unwrap().iter().filter(|x| x["source"] != OFFICIAL || x["symbol"] == "LUCK") {
            println!("bar {x}");
        }
        for x in r["symbol_status"].as_array().unwrap() {
            println!("{x}");
        }
    }

    #[tokio::test]
    async fn dividend_keys_and_dedupe() {
        let row = |ann: &str| json!({"symbol": "zzd1", "announced_date": ann, "ex_date": "2026-12-10", "book_closure_from": "2026-12-10", "book_closure_to": "2026-12-12", "book_closure_date": "2026-12-12",
                                     "dps": 2.5, "percent": 25.0, "period": "interim", "fiscal_year": "2026", "dividend_type": "interim", "is_special": false, "raw": "25% (i) (D)", "payment_date": null});
        let r = push_dividends(&[row("2026-12-01T10:00:00+05:00")]).await;
        assert_eq!(r["stored"], 1);
        let d = store::get("dividends", "ZZD1|2026-12-01|25% (i) (D)").expect("ann_key built from the PKT date and raw");
        assert_eq!(d["source"], "psx");
        // The same dividend under a plain date is a second doc until the dedupe removes the timestamp one.
        push_dividends(&[row("2026-12-01")]).await;
        assert_eq!(store::prefix("dividends", "ZZD1|").len(), 1, "pktDate makes both keys equal");
        let bad = json!({"symbol": "ZZD1", "dps": -1.0, "book_closure_from": null, "book_closure_to": null, "raw": "x"});
        assert_eq!(push_dividends(&[bad]).await["rejected"], 1);
        store::put("dividends", vec![json!({"symbol": "ZZD2", "ann_key": "a", "announced_date": "2026-11-01T00:00:00Z", "dps": 1.0, "percent": 10.0, "period": "final"}), json!({"symbol": "ZZD2", "ann_key": "b", "announced_date": "2026-11-01", "dps": 1.0, "percent": 10.0, "period": "final"})]).await;
        dedupe_dividends().await;
        let left = store::prefix("dividends", "ZZD2|");
        assert_eq!(left.len(), 1);
        assert_eq!(left[0]["ann_key"], "b", "the clean date wins");
    }

    #[tokio::test]
    async fn announcements_keep_links_and_get_a_category() {
        let row = |doc: Value| json!({"symbol": "zza1", "announcement_date": "2026-12-03", "time": null, "title": "Financial Results for the year", "company_name": "A", "doc_url": doc, "source": "psx"});
        push_announcements(&[row(json!("https://x/doc.pdf"))]).await;
        push_announcements(&[row(Value::Null)]).await;
        let a = store::get("announcements", "ZZA1|2026-12-03|Financial Results for the year|psx").unwrap();
        assert_eq!(a["doc_url"], "https://x/doc.pdf");
        assert_eq!(a["category"], "financial_results");
        // Both copies in one read: the link stays too.
        let twin = |doc: Value| json!({"symbol": "zza2", "announcement_date": "2026-12-03", "title": "Board Meeting", "doc_url": doc, "source": "psx"});
        push_announcements(&[twin(json!("https://x/b.pdf")), twin(Value::Null)]).await;
        assert_eq!(store::get("announcements", "ZZA2|2026-12-03|Board Meeting|psx").unwrap()["doc_url"], "https://x/b.pdf");
    }

    #[tokio::test]
    async fn daily_price_version_counts_rewrites() {
        let bar = |c: f64| json!({"symbol": "ZZP1", "trade_date": "2026-12-01", "open": null, "high": null, "low": null, "close": c, "volume": 100, "source": "psx"});
        push_daily_prices(&[bar(10.0)]).await;
        push_daily_prices(&[bar(11.0)]).await;
        let d = store::get("daily_prices", "ZZP1|2026-12-01").unwrap();
        assert_eq!((d["close"].as_f64(), d["version"].as_f64()), (Some(11.0), Some(2.0)));
        assert_eq!(push_daily_prices(&[bar(-1.0)]).await["rejected"], 1);
    }

    #[tokio::test]
    async fn official_bars_are_replaced_only_by_the_official_file() {
        let bar = |c: f64, source: &str| json!({"symbol": "ZZP2", "trade_date": "2026-12-01", "open": c, "high": c, "low": c, "close": c, "volume": 100, "source": source});
        let close = || store::get("daily_prices", "ZZP2|2026-12-01").unwrap()["close"].as_f64();
        push_daily_prices(&[bar(10.0, "psx-company-page")]).await;
        push_daily_prices(&[bar(11.0, OFFICIAL)]).await;
        assert_eq!(close(), Some(11.0), "the file replaces a provisional bar");
        assert_eq!(push_daily_prices(&[bar(12.0, "psx-company-page")]).await["kept_official"], 1);
        assert_eq!(close(), Some(11.0), "a company page never replaces the file");
        push_daily_prices(&[bar(13.0, OFFICIAL)]).await;
        assert_eq!(close(), Some(13.0), "a corrected file does");
    }

    #[tokio::test]
    async fn ex_marker_records_implied_dividend_once() {
        // 2026-12-07 is a Monday; the session before is Friday the 4th.
        store::put("daily_prices", vec![json!({"symbol": "ZZX1", "trade_date": "2026-12-04", "close": 100.0, "volume": 10, "version": 1})]).await;
        upsert_company(&json!({"symbol": "ZZX1", "name": "Xd Limited", "retrieved_at": "2026-12-04T00:00:00.000Z"})).await;
        let mut q = quote("ZZX1", json!(97.0), json!(-0.025), json!(500));
        q["ldcp"] = json!(97.5);
        q["marker"] = json!("XD");
        q["timestamp"] = json!("2026-12-07T15:40:00+05:00");
        let bar = json!({"symbol": "ZZX1", "trade_date": "2026-12-07", "open": null, "high": null, "low": null, "close": 97.0, "volume": 500, "source": "psx-company-page"});
        let r = apply_company_quote(&q, Some(&bar)).await;
        assert_eq!(r["ex_event"], "XD 2026-12-07");
        let ca = store::prefix("corporate_actions", "ZZX1|");
        assert_eq!(ca.len(), 1);
        assert_eq!(ca[0]["action_type"], "ex_dividend");
        assert_eq!(ca[0]["details"]["factor"], json!(0.975));
        let divs = store::prefix("dividends", "ZZX1|");
        assert_eq!(divs.len(), 1);
        assert_eq!((divs[0]["dps"].as_f64(), divs[0]["source"].as_str(), divs[0]["ex_date"].as_str()), (Some(2.5), Some("psx-ex-marker"), Some("2026-12-07")));
        assert_eq!(divs[0]["raw"], "XD 2026-12-07: Rs 2.5 implied from reference price");
        assert!(store::get("screener_stats", "ZZX1").is_some(), "screener row rebuilt");
        // The tag staying up the next day is the same event: nothing new.
        let again = apply_company_quote(&q, Some(&bar)).await;
        assert!(again.get("ex_event").is_none());
        assert_eq!(store::prefix("dividends", "ZZX1|").len(), 1);
        // No bar on the previous trading day: nothing is recorded rather than a guess.
        let mut q2 = q.clone();
        q2["symbol"] = json!("ZZX2");
        let r2 = apply_company_quote(&q2, None).await;
        assert!(r2.get("ex_event").is_none());
    }

    #[tokio::test]
    async fn an_early_tag_does_not_hide_the_event() {
        store::put("daily_prices", vec![json!({"symbol": "ZZX3", "trade_date": "2026-12-04", "close": 10.5, "volume": 10, "version": 1, "source": OFFICIAL})]).await;
        let mut q = quote("ZZX3", json!(10.5), json!(0.0), json!(500));
        q["marker"] = json!("XB");
        q["ldcp"] = json!(10.5);
        q["timestamp"] = json!("2026-12-07T09:20:00+05:00");
        assert!(apply_company_quote(&q, None).await.get("ex_event").is_none(), "tag up, reference price not set yet");
        q["ldcp"] = json!(7.39);
        q["timestamp"] = json!("2026-12-07T15:40:00+05:00");
        assert_eq!(apply_company_quote(&q, None).await["ex_event"], "XB 2026-12-07");
        assert!(apply_company_quote(&q, None).await.get("ex_event").is_none(), "recorded once");
        assert_eq!(store::prefix("corporate_actions", "ZZX3|").len(), 1);
    }

    #[tokio::test]
    async fn the_file_itself_proves_an_ex_event_once() {
        upsert_company(&json!({"symbol": "ZZX4", "name": "Split Limited", "retrieved_at": "2026-12-04T00:00:00.000Z"})).await;
        let bar = |sym: &str, d: &str, close: f64, ldcp: f64, source: &str| json!({"symbol": sym, "trade_date": d, "close": close, "volume": 10, "ldcp": ldcp, "source": source});
        push_daily_prices(&[
            bar("ZZX4", "2026-12-04", 344.12, 340.04, OFFICIAL),
            bar("ZZX4", "2026-12-07", 68.44, 68.82, OFFICIAL),
            bar("ZZX5", "2026-12-04", 50.0, 49.0, OFFICIAL),
            bar("ZZX5", "2026-12-07", 48.0, 50.0, OFFICIAL),
            bar("ZZX6", "2026-12-04", 13.5, 13.0, "psx-company-page"),
            bar("ZZX6", "2026-12-07", 13.0, 13.47, OFFICIAL),
            bar("ZZX7", "2026-12-03", 51.0, 51.0, OFFICIAL),
            bar("ZZX7", "2026-12-07", 50.0, 40.0, OFFICIAL),
        ])
        .await;
        let symbols: Vec<String> = ["ZZX4", "ZZX5", "ZZX6", "ZZX7"].iter().map(|s| s.to_string()).collect();
        assert_eq!(record_reference_drops("2026-12-07", &symbols).await, 1, "only the drop between two official sessions in a row");
        assert_eq!(record_reference_drops("2026-12-07", &symbols).await, 0, "recorded once");
        let ca = store::prefix("corporate_actions", "ZZX4|");
        assert_eq!((ca.len(), ca[0]["action_type"].as_str(), ca[0]["details"]["factor"].as_f64()), (1, Some("price_reset"), Some(0.199988)));
        let h = crate::psx::api_market::get_price_history("ZZX4", None, None, None, None).unwrap();
        assert_eq!(h["data"][0]["adjusted_close"], json!(68.82));
        // The tag read later is the same event: nothing is counted twice.
        let mut q = quote("ZZX4", json!(68.44), json!(-0.0055), json!(500));
        q["ldcp"] = json!(68.82);
        q["marker"] = json!("XB");
        q["timestamp"] = json!("2026-12-07T15:40:00+05:00");
        apply_company_quote(&q, None).await;
        assert_eq!(store::prefix("corporate_actions", "ZZX4|").len(), 1);
    }

    /// Reads four of PSX's files: cargo test real_files_show_the_missed_events -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn real_files_show_the_missed_events() {
        let http = reqwest::Client::new();
        for d in ["2026-12-11", "2026-12-14", "2026-12-21", "2026-12-22"] {
            println!("{}", market_summary_day(&http, Some(d.into()), false).await);
        }
        for (sym, day, factor) in [("NATF", "2026-12-14", 0.2), ("LSEVL", "2026-12-14", 0.2), ("PINL", "2026-12-22", 0.7038)] {
            let ca = store::prefix("corporate_actions", &format!("{sym}|"));
            let e = ca.iter().find(|a| fstr(a, "effective_date") == Some(day)).unwrap_or_else(|| panic!("{sym} has no event"));
            println!("{e}");
            assert!((fnum(&e["details"], "factor").unwrap() - factor).abs() < 0.001);
        }
    }

    #[test]
    fn a_late_file_is_asked_for_again_the_same_day() {
        let missing = |h, m| missing_sessions_at(3, chrono::FixedOffset::east_opt(5 * 3600).unwrap().with_ymd_and_hms(2025, 3, 5, h, m, 0).unwrap());
        assert!(!missing(16, 0).contains(&"2025-03-05".to_string()), "not before the file is due");
        assert!(missing(17, 20).contains(&"2025-03-05".to_string()));
    }

    #[tokio::test]
    async fn membership_and_sectors() {
        upsert_company(&json!({"symbol": "ZZM1", "name": "Mem One Limited", "sector_id": "zz-sector", "sector_name": "ZZ Sector", "retrieved_at": "2026-12-04T00:00:00.000Z"})).await;
        let r = set_index_membership("KSE100", &["zzm1".to_string()]).await;
        assert!(r["updated"].as_u64().unwrap() >= 1);
        let c = store::get("companies", "ZZM1").unwrap();
        assert_eq!(c["kse100"], true);
        assert_eq!(c["index_memberships"], json!(["KSE100"]));
        assert_eq!(set_index_membership("bad id", &[]).await["updated"], 0);
        rebuild_sectors("2026-12-04T12:00:00.000Z").await;
        assert_eq!(store::get("sectors", "zz-sector").unwrap()["name"], "ZZ Sector");
    }

    #[test]
    fn cron_matching() {
        let jobs = |t: DateTime<Utc>| JOBS.iter().filter(|j| at_matches(j.sched, t)).map(|j| j.func).collect::<Vec<_>>();
        let fri = Utc.with_ymd_and_hms(2026, 12, 4, 11, 0, 0).unwrap();
        assert_eq!(jobs(fri), vec!["companyQuotesRefresh"]);
        assert_eq!(jobs(Utc.with_ymd_and_hms(2026, 12, 5, 11, 0, 0).unwrap()), Vec::<&str>::new(), "Saturday is skipped");
        assert_eq!(jobs(Utc.with_ymd_and_hms(2026, 12, 6, 3, 0, 0).unwrap()), vec!["financialsRefresh"]);
        assert_eq!(jobs(Utc.with_ymd_and_hms(2026, 12, 7, 4, 15, 0).unwrap()), vec!["kmiRefresh"]);
        assert_eq!(jobs(Utc.with_ymd_and_hms(2026, 12, 7, 12, 30, 0).unwrap()), vec!["companiesRefresh"]);
    }

    #[test]
    fn news_parsing_and_tagging() {
        let xml = "<rss><item><title><![CDATA[Lucky Cement posts profit &amp; growth]]></title><link>https://n/1</link><pubDate>Fri, 04 Dec 2026 10:00:00 GMT</pubDate></item><item><title>x</title></item></rss>";
        let items = parse_feed(xml);
        assert_eq!(items[0], ("Lucky Cement posts profit & growth".to_string(), "https://n/1".to_string(), "Fri, 04 Dec 2026 10:00:00 GMT".to_string()));
        let companies = vec![("LUCK".to_string(), "Lucky Cement Limited".to_string()), ("MEBL".to_string(), "Meezan Bank Limited".to_string())];
        assert_eq!(tag_symbols("Lucky Cement posts profit", &companies).as_deref(), None, "needs the last word of the name too");
        assert_eq!(tag_symbols("Lucky Cement Limited posts profit", &companies).as_deref(), Some("LUCK"));
        assert_eq!(tag_symbols("MEBL rallies", &companies).as_deref(), Some("MEBL"));
    }

    #[tokio::test]
    async fn news_is_stored_once() {
        assert_eq!(insert_news("ZZ headline", "https://n/zz", "2026-12-04T00:00:00.000Z", "Dawn", None).await, 1);
        assert_eq!(insert_news("ZZ headline", "https://n/zz", "2026-12-04T00:00:00.000Z", "Dawn", None).await, 0);
    }

    #[test]
    fn page_date_helpers() {
        assert_eq!(pkt_date("2026-12-04"), "2026-12-04");
        assert_eq!(pkt_date("2026-12-04T20:30:00Z"), "2026-12-05");
        assert_eq!(pkt_date("2026-12-04T15:30:00+05:00"), "2026-12-04");
        assert!(!retryable("HTTP 404") && retryable("HTTP 503") && retryable("HTTP 429") && retryable("connection reset"));
    }

    /// Network: one real company page through the whole path (cargo test -- --ignored psx::ingest).
    #[tokio::test]
    #[ignore]
    async fn live_company_page_applies() {
        let http = reqwest::Client::new();
        let html = get_text(&http, "/company/ENGRO").await.expect("company page");
        let parsed = parse::parse_company("ENGRO", &html);
        assert!(parsed.price.is_some(), "page has a price");
        let (quote, bar) = quote_from_company_page("ENGRO", &parsed, parsed.sector.as_deref());
        let r = apply_company_quote(&quote, bar.as_ref()).await;
        assert_eq!(r["quote"], true);
        assert!(store::get("quotes", "ENGRO").is_some());
    }
}

#[cfg(test)]
mod catch_up_tests {
    use super::*;
    use chrono::TimeZone;

    fn pkt(y: i32, m: u32, d: u32, h: u32, mi: u32) -> chrono::DateTime<chrono::FixedOffset> {
        chrono::FixedOffset::east_opt(5 * 3600).unwrap().with_ymd_and_hms(y, m, d, h, mi, 0).unwrap()
    }

    #[test]
    fn settled_session_follows_the_close() {
        assert_eq!(settled_session(pkt(2026, 12, 14, 11, 0)), "2026-12-11"); // Monday morning: Friday's close
        assert_eq!(settled_session(pkt(2026, 12, 14, 17, 0)), "2026-12-14"); // Monday after the close
        assert_eq!(settled_session(pkt(2026, 12, 13, 12, 0)), "2026-12-11"); // Sunday
    }

    #[test]
    fn a_job_still_running_is_skipped_without_freezing() {
        // On its own thread: the old code waited for its own lock here for ever, which froze the whole server.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let first = RunGuard::acquire("test job");
            let second = RunGuard::acquire("test job").is_none();
            let still_marked = RunGuard::acquire("test job").is_none();
            drop(first);
            let _ = tx.send(second && still_marked && RunGuard::acquire("test job").is_some());
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(true), "the second start of a running job must be refused at once");
    }

    #[test]
    fn behind_lists_oldest_then_missing_and_skips_current_and_ineligible() {
        let c = |s: &str, eligible: bool| std::sync::Arc::new(json!({"symbol": s, "eligible": eligible, "listing_status": "listed"}));
        let companies = vec![c("NEW", true), c("OLD", true), c("OLDER", true), c("NOW", true), c("RGHT", false)];
        let days: HashMap<String, String> = [("OLD", "2026-12-10"), ("OLDER", "2026-12-08"), ("NOW", "2026-12-11")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        assert_eq!(quotes_behind("2026-12-11", &companies, &days), vec!["OLDER", "OLD", "NEW"]);
    }
}

#[cfg(test)]
mod face_value_tests {
    use super::*;

    #[tokio::test]
    async fn checked_mark_survives_upsert() {
        upsert_company(&json!({"symbol": "ZZFC", "name": "Test", "par_value": 10.0})).await;
        upsert_company(&json!({"symbol": "ZZFC", "face_value_checked_at": "2026-12-15T00:00:00Z"})).await;
        upsert_company(&json!({"symbol": "ZZFC", "name": "Test again"})).await;
        let c = store::get("companies", "ZZFC").unwrap();
        assert_eq!(fstr(&c, "face_value_checked_at"), Some("2026-12-15T00:00:00Z"));
        assert_eq!(fnum(&c, "par_value"), Some(10.0));
    }

    #[tokio::test]
    async fn dividends_follow_the_face_value() {
        assert_eq!(dps_from_percent(262.5, 2.0), 5.25);
        assert_eq!(dps_from_percent(262.5, 10.0), 26.25);
        store::put("companies", vec![json!({"symbol": "ZZFV", "name": "Test", "par_value": 10.0})]).await;
        push_dividends(&[json!({"symbol": "ZZFV", "announced_date": "2026-08-04", "dps": 26.25, "percent": 262.5, "raw": "262.5% (F) (D)", "dividend_type": "cash"})]).await;
        let dps = |s: &str| store::all("dividends").iter().find(|d| fstr(d, "symbol") == Some(s)).and_then(|d| fnum(d, "dps"));
        assert_eq!(dps("ZZFV"), Some(26.25));
        assert_eq!(apply_face_value("ZZFV", Some(2.0)).await, 1);
        assert_eq!(dps("ZZFV"), Some(5.25));
        assert_eq!(par_value("ZZFV"), 2.0);
        // A new announcement for the same company is stored at its real face value.
        push_dividends(&[json!({"symbol": "ZZFV", "announced_date": "2026-09-01", "dps": 10.0, "percent": 100.0, "raw": "100% (i) (D)", "dividend_type": "cash"})]).await;
        assert!(store::all("dividends").iter().any(|d| fstr(d, "symbol") == Some("ZZFV") && fnum(d, "dps") == Some(2.0)));
        assert_eq!(apply_face_value("ZZFV", Some(2.0)).await, 0, "nothing left to change");
        // A row stored without an amount because PSX left out the % sign is repaired.
        store::put("dividends", vec![json!({"symbol": "ZZFV", "ann_key": "x|80(ii) (D)", "announced_date": "2026-08-06", "dps": null, "percent": null, "raw": "80(ii) (D)"})]).await;
        assert_eq!(apply_face_value("ZZFV", None).await, 1);
        assert!(store::all("dividends").iter().any(|d| fstr(d, "raw") == Some("80(ii) (D)") && fnum(d, "dps") == Some(1.6)));
    }
}
