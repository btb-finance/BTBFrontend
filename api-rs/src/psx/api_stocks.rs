//! PSX Lens stock-side API: stock page figures, market board, search, indices, compare, company, screener,
//! freshness, market answers, the multi/research packets and the /v1/ai and /v1/stocks sub-resources.
//! Ported from PSX Lens convex/api.ts (stockSummary to the end), multi.ts, discover.ts, tools.ts and the matching http.ts routes.
//! Every endpoint is a pure synchronous function over the in-memory store returning `Ok(body)` or `Err((status, body))`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query};
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use regex::Regex;
use serde_json::{Map, Value, json};

use super::metrics::{self, date10, js_round, num, text};
use super::render::{self, ApiErrorCode as C};
use super::{beta, calendar, explain, research, store, technicals};
use crate::pools::num as jnum;

/// An endpoint result: the body, or the HTTP status and error body.
pub type R = Result<Value, (u16, Value)>;
type Doc = Arc<Value>;

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

fn fail(code: C, msg: &str, symbol: Option<&str>) -> (u16, Value) {
    (render::status_for_code(code), render::error_body(code, msg, symbol))
}

fn on(x: Option<f64>) -> Value {
    x.map(jnum).unwrap_or(Value::Null)
}

fn put(m: &mut Map<String, Value>, k: &str, v: Value) {
    m.insert(k.to_string(), v);
}

/// Copies a field when the source has it (JavaScript drops `undefined`, keeps `null`).
fn cp(m: &mut Map<String, Value>, src: &Value, k: &str) {
    if let Some(v) = src.get(k) {
        m.insert(k.to_string(), v.clone());
    }
}

fn cp_as(m: &mut Map<String, Value>, out: &str, src: &Value, k: &str) {
    if let Some(v) = src.get(k) {
        m.insert(out.to_string(), v.clone());
    }
}

/// `src[k] ?? null`.
fn nn(src: &Value, k: &str) -> Value {
    src.get(k).filter(|v| !v.is_null()).cloned().unwrap_or(Value::Null)
}

fn b_of(v: &Value, k: &str) -> Option<bool> {
    v.get(k).and_then(|x| x.as_bool())
}

fn r2o(x: Option<f64>) -> Value {
    on(x.map(|v| js_round(v * 100.0) / 100.0))
}

fn today() -> String {
    calendar::today()
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn iso_now() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

fn clamp_round(x: Option<f64>, default: f64, lo: f64, hi: f64) -> f64 {
    js_round(x.unwrap_or(default)).max(lo).min(hi)
}

/// Whole-number floats become integers in place, as JSON.stringify prints them.
fn jsify(v: Value) -> Value {
    crate::psx::js_numbers(v)
}

/// Number.prototype.toFixed (ties away from zero, no negative zero).
fn fixed(v: f64, dp: usize) -> String {
    let m = 10f64.powi(dp as i32);
    let y = v.abs() * m;
    let s = if (y.fract() - 0.5).abs() == 0.0 {
        format!("{:.*}", dp, (y.floor() + 1.0) / m)
    } else {
        format!("{:.*}", dp, v.abs())
    };
    if v < 0.0 && s.chars().any(|c| c != '0' && c != '.') { format!("-{s}") } else { s }
}

fn group_digits(int_part: &str) -> String {
    let n = int_part.len();
    let mut out = String::new();
    for (i, c) in int_part.chars().enumerate() {
        if i > 0 && (n - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// toLocaleString("en-US") with exactly two fraction digits.
fn fmt_rs(v: f64) -> String {
    let s = fixed(v.abs(), 2);
    let (ip, fp) = s.split_once('.').unwrap_or((&s, "00"));
    format!("{}{}.{}", if v < 0.0 { "-" } else { "" }, group_digits(ip), fp)
}

/// String(number): whole numbers without a decimal point.
fn js_str(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e21 { format!("{}", v as i64) } else { format!("{v}") }
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sept", "Oct", "Nov", "Dec"];
const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

fn parse_day(d: &str) -> Option<chrono::NaiveDate> {
    chrono::NaiveDate::parse_from_str(&date10(d), "%Y-%m-%d").ok()
}

/// "5 Dec 2026" (en-GB, UTC).
fn fmt_date(d: &str) -> String {
    use chrono::Datelike;
    match parse_day(d) {
        Some(x) => format!("{} {} {}", x.day(), MONTHS[x.month0() as usize], x.year()),
        None => "Invalid Date".into(),
    }
}

/// "Fri 4 Dec" (en-GB weekday, day, month).
fn fmt_day(d: &str) -> String {
    use chrono::Datelike;
    match parse_day(d) {
        Some(x) => format!("{} {} {}", WEEKDAYS[x.weekday().num_days_from_monday() as usize], x.day(), MONTHS[x.month0() as usize]),
        None => "Invalid Date".into(),
    }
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

/// Answers repeated within `ttl` seconds come from memory; only successes are kept. The key carries table sizes.
static MEMO: LazyLock<Mutex<HashMap<String, (Instant, Value)>>> = LazyLock::new(Default::default);

fn sig() -> String {
    ["quotes", "screener_stats", "companies", "dataset_freshness", "index_quotes", "daily_prices", "dividends"]
        .iter()
        .map(|t| store::count(t).to_string())
        .collect::<Vec<_>>()
        .join(",")
}

/// Drops the answers too old to be served again (called on a timer; none is kept longer than 30 seconds).
pub fn drop_expired() {
    MEMO.lock().unwrap().retain(|_, (at, _)| at.elapsed() < Duration::from_secs(30));
}

/// For /health.
pub fn mem_stats() -> Value {
    let m = MEMO.lock().unwrap();
    crate::memreport::line(m.len(), m.iter().map(|(k, (_, v))| k.len() + crate::memreport::value_bytes(v)).sum())
}

fn memo(key: &str, ttl_secs: u64, f: impl FnOnce() -> R) -> R {
    let key = format!("{key}|{}", sig());
    if let Some((at, v)) = MEMO.lock().unwrap().get(&key)
        && at.elapsed() < Duration::from_secs(ttl_secs)
    {
        return Ok(v.clone());
    }
    let v = f()?;
    let mut m = MEMO.lock().unwrap();
    if m.len() > 200 {
        m.clear();
    }
    m.insert(key, (Instant::now(), v.clone()));
    Ok(v)
}

static RE_INSTRUMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)R1$|R2$|R3$|CPS$|PRS$").unwrap());
static RE_RIGHT_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\(Right|\(PRS").unwrap());
static RE_MARKED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)DELISTED|NON-COMPLIANT|CHANGED|SUSPENDED$").unwrap());

// ---------------------------------------------------------------------------
// Store readers
// ---------------------------------------------------------------------------

fn company_of(sym: &str) -> Option<Doc> {
    store::get("companies", sym)
}

fn by_symbol(table: &str, sym: &str) -> Vec<Doc> {
    // Price bars read in date (key) order; every other per-symbol list in the order PSX Lens recorded the rows.
    if table == "daily_prices" { store::prefix(table, &format!("{sym}|")) } else { store::prefix_ordered(table, &format!("{sym}|")) }
}

fn bars_of(sym: &str) -> Vec<Doc> {
    by_symbol("daily_prices", sym)
}

/// The newest `n` bars, oldest first.
fn last_bars(sym: &str, n: usize) -> Vec<Doc> {
    let b = bars_of(sym);
    let s = b.len().saturating_sub(n);
    b[s..].to_vec()
}

/// Close on or just after `from`.
fn close_on_or_after(sym: &str, from: &str) -> Option<f64> {
    bars_of(sym).iter().find(|b| text(b, "trade_date").is_some_and(|d| d >= from)).and_then(|b| num(b, "close"))
}

fn quote_with_status(sym: &str) -> Option<Value> {
    let q = store::get("quotes", sym)?;
    let mut v = (*q).clone();
    let status = render::classify_data_status(text(&q, "retrieved_at").unwrap_or(""), now_ms(), true);
    v["data_status"] = json!(status);
    Some(v)
}

/// The session a quote belongs to, and the close of the session before it.
fn live_for(q: &Value) -> render::LiveCtx {
    let session = text(q, "timestamp").filter(|t| !t.is_empty()).map(date10);
    let mut live = render::LiveCtx { session: session.clone(), ldcp: num(q, "ldcp"), prev_close: None, prev_date: None };
    if let (Some(s), true) = (session, text(q, "marker").unwrap_or("").eq_ignore_ascii_case("XD"))
        && let Some(sym) = text(q, "symbol")
        && let Some(b) = bars_of(sym).iter().rev().find(|b| text(b, "trade_date").is_some_and(|d| d < s.as_str()))
    {
        live.prev_close = num(b, "close");
        live.prev_date = text(b, "trade_date").map(String::from);
    }
    live
}

fn ratios_value(company: &Value, quote: Option<&Value>, divs: &[Doc], fins: &[Doc]) -> Value {
    serde_json::to_value(metrics::compute_ratios_json(company, quote, divs, fins)).unwrap_or(Value::Null)
}

static DIV_THROUGH: Mutex<Option<(Instant, usize, Option<String>)>> = Mutex::new(None);
static ANN_LATEST: Mutex<Option<(Instant, usize, Option<String>)>> = Mutex::new(None);

fn max_date_of(table: &str, field: &str, slot: &Mutex<Option<(Instant, usize, Option<String>)>>) -> Option<String> {
    let n = store::count(table);
    if let Some((at, c, v)) = slot.lock().unwrap().as_ref()
        && *c == n
        && at.elapsed() < Duration::from_secs(60)
    {
        return v.clone();
    }
    let mut best: Option<String> = None;
    for d in store::all(table) {
        if let Some(a) = text(&d, field).filter(|a| !a.is_empty())
            && best.as_deref().is_none_or(|b| a > b)
        {
            best = Some(a.to_string());
        }
    }
    *slot.lock().unwrap() = Some((Instant::now(), n, best.clone()));
    best
}

/// The newest dividend announcement we hold: "no dividend" means "none on record up to here".
fn dividend_records_through() -> Option<String> {
    max_date_of("dividends", "announced_date", &DIV_THROUGH)
}

fn latest_announcement_date() -> Option<String> {
    max_date_of("announcements", "announcement_date", &ANN_LATEST)
}

fn sector_stat(sector_id: Option<&str>) -> Option<Doc> {
    store::get("sector_stats", sector_id?)
}

fn sector_median(stats_doc: Option<&Doc>, k: &str) -> Option<f64> {
    stats_doc.and_then(|d| d.get("stats")).and_then(|s| num(s, k))
}

fn latest_index_quote(id: &str) -> Option<Doc> {
    by_symbol("index_quotes", id).pop()
}

fn annuals_of(fins: &[Doc]) -> Vec<Doc> {
    let re = Regex::new(r"^\d{4}$").unwrap();
    let mut a: Vec<Doc> = fins
        .iter()
        .filter(|f| text(f, "period_type") == Some("annual") && re.is_match(text(f, "period_label").unwrap_or("")))
        .cloned()
        .collect();
    a.sort_by(|x, y| text(x, "period_label").unwrap_or("").cmp(text(y, "period_label").unwrap_or("")));
    a
}

fn truthy_num(v: Option<f64>) -> Option<f64> {
    v.filter(|x| *x != 0.0)
}

// ---------------------------------------------------------------------------
// Stock summary and verdict
// ---------------------------------------------------------------------------

pub struct SummaryIn<'a> {
    pub name: &'a str,
    pub symbol: &'a str,
    pub sector: Option<&'a str>,
    pub price: Option<f64>,
    pub session: Option<&'a str>,
    pub trading: &'a metrics::TradingStatus,
    pub change_pct: Option<f64>,
    pub eps: Option<f64>,
    pub sector_pe: Option<f64>,
    pub dps: Option<f64>,
    pub year_ago: Option<f64>,
    pub ref_price: Option<f64>,
}

fn title_case_words(s: &str) -> String {
    let re = Regex::new(r"\b\w").unwrap();
    re.replace_all(&s.to_lowercase(), |c: &regex::Captures| c[0].to_uppercase()).to_string()
}

/// The stock page's opening paragraph, built here so every client says the same thing.
pub fn stock_summary(x: &SummaryIn) -> Option<String> {
    let price = x.price?;
    let sector = x.sector.filter(|s| !s.is_empty()).map(|s| format!(" in {}", title_case_words(s))).unwrap_or_default();
    if x.trading.trading_status == "not_trading"
        && let Some(lt) = x.trading.last_traded.as_deref()
    {
        return Some(format!(
            "{} ({}) has not traded on PSX since {}; it is suspended, defaulted or delisted. Its last price was Rs {}.",
            x.name, x.symbol, fmt_date(lt), fmt_rs(price)
        ));
    }
    let chg = x.change_pct.map(|c| if c.abs() <= 1.0 { c * 100.0 } else { c });
    let mut parts: Vec<String> = Vec::new();
    let when = match x.session {
        Some(s) => format!("closed at Rs {} on {}", fmt_rs(price), fmt_date(s)),
        None => format!("last traded at Rs {}", fmt_rs(price)),
    };
    let day = match chg {
        Some(c) if c > 0.0 => format!(", up {}% on the day", fixed(c.abs(), 2)),
        Some(c) if c < 0.0 => format!(", down {}% on the day", fixed(c.abs(), 2)),
        Some(_) => ", unchanged on the day".to_string(),
        None => String::new(),
    };
    parts.push(format!("{} ({}) {}{}{}.", x.name, x.symbol, when, day, sector));
    let pe_v = x.eps.filter(|e| *e > 0.0).map(|e| price / e);
    let status = metrics::pe_status(pe_v, x.eps);
    if let (Some(pe), Some(eps)) = (pe_v, x.eps) {
        let rel = match x.sector_pe.filter(|s| *s > 0.0) {
            Some(sp) => format!(
                ", {} its sector median of {}\u{d7}",
                if pe < sp * 0.9 { "cheaper than" } else if pe > sp * 1.1 { "pricier than" } else { "in line with" },
                fixed(sp, 1)
            ),
            None => String::new(),
        };
        parts.push(format!("It trades at {} times its last 12 months' earnings (EPS Rs {}){}.", fixed(pe, 1), fixed(eps, 2), rel));
    } else {
        parts.push(if status == "loss" { "It made a loss over the last 12 months, so a P/E does not apply.".into() } else { "We hold no earnings figures for it, so there is no P/E.".into() });
    }
    parts.push(match x.dps {
        Some(d) if d > 0.0 => format!("Its trailing dividend yield is {}%.", fixed(d / price * 100.0, 1)),
        _ => "No cash dividend is in our records for the last 12 months.".into(),
    });
    if let (Some(ya), Some(r)) = (x.year_ago, x.ref_price)
        && ya > 0.0
    {
        let yr = (r / ya - 1.0) * 100.0;
        parts.push(format!("Over the past year the share price is {} {}%.", if yr >= 0.0 { "up" } else { "down" }, fixed(yr.abs(), 0)));
    }
    Some(parts.join(" "))
}

/// Where a stock sits in its year, in words, plus the figures that qualify that.
pub fn stock_verdict(
    trading: &metrics::TradingStatus,
    pos: Option<f64>,
    yr1: Option<f64>,
    yield_pct: Option<f64>,
    sector_yield_pct: Option<f64>,
    pe: Option<f64>,
    sector_pe: Option<f64>,
) -> Value {
    let mut bits: Vec<String> = Vec::new();
    if let Some(y) = yr1 {
        bits.push(format!("{} {}% over a year", if y >= 0.0 { "Up" } else { "Down" }, fixed(y.abs(), 0)));
    }
    if let Some(y) = yield_pct.filter(|y| *y > 0.0) {
        bits.push(format!(
            "yields {}%{}",
            fixed(y, 1),
            sector_yield_pct.map(|s| format!(" against a sector median of {}%", fixed(s, 1))).unwrap_or_default()
        ));
    }
    if let Some(p) = pe {
        bits.push(format!("P/E {}\u{d7}{}", fixed(p, 1), sector_pe.map(|s| format!(" (sector {}\u{d7})", fixed(s, 1))).unwrap_or_default()));
    }
    let detail = if bits.is_empty() { Value::Null } else { json!(bits.join(", ")) };
    if trading.trading_status == "not_trading"
        && let Some(lt) = trading.last_traded.as_deref()
    {
        return json!({"code": "not_trading", "label": "Not trading", "headline": format!("No trade since {}", fmt_date(lt)), "detail": "Suspended, defaulted or delisted"});
    }
    match pos {
        None => json!({"code": "no_history", "label": "Listed", "headline": "Not enough history for a 52-week view", "detail": detail}),
        Some(p) if p >= 85.0 => json!({"code": "near_high", "label": "Near its high", "headline": "Trading near the top of its 52-week range", "detail": detail}),
        Some(p) if p <= 15.0 => json!({"code": "near_low", "label": "Near its low", "headline": "Trading near the bottom of its 52-week range", "detail": detail}),
        Some(p) => json!({"code": "mid_range", "label": "Mid-range", "headline": format!("About {}% of the way up its 52-week range", js_round(p) as i64), "detail": detail}),
    }
}

fn trading_json(t: &metrics::TradingStatus, m: &mut Map<String, Value>) {
    put(m, "trading_status", json!(t.trading_status));
    put(m, "last_traded", json!(t.last_traded));
    put(m, "days_since_trade", json!(t.days_since_trade));
}

// ---------------------------------------------------------------------------
// stockDerived
// ---------------------------------------------------------------------------

/// The figures a stock page shows that are not a stored field anywhere (market cap, 52-week range, circuit breaker, margins, growth).
pub fn stock_derived(symbol: &str) -> R {
    let Some(symbol) = render::normalize_symbol(symbol) else { return Err(fail(C::InvalidSymbol, &format!("invalid symbol {symbol}"), Some(symbol))) };
    let symbol = symbol.as_str();
    let Some(company) = company_of(symbol) else { return Err(fail(C::DataNotFound, &format!("company {symbol} not found"), Some(symbol))) };
    let today = today();
    let back = |days: i64| calendar::add_days(&today, -days);

    let quote = store::get("quotes", symbol);
    let quote = quote.as_deref();
    let year_from = back(366);
    let bars = bars_of(symbol);
    let year_closes: Vec<f64> = bars.iter().filter(|b| text(b, "trade_date").is_some_and(|d| d >= year_from.as_str())).filter_map(|b| num(b, "close")).collect();
    let five_ago = close_on_or_after(symbol, &back(1827));
    let fins = by_symbol("financials", symbol);
    let divs = by_symbol("dividends", symbol);
    let sid = text(&company, "sector_id");
    let sector_stats = sector_stat(sid);
    let screener_row = store::get("screener_stats", symbol);

    let price = quote.and_then(|q| num(q, "price").or(num(q, "ldcp")));
    let shares = num(&company, "shares_outstanding");
    let free_float = num(&company, "free_float");
    let quoted_range = quote.and_then(|q| num(q, "low_52")).is_some();
    let low52 = quote.and_then(|q| num(q, "low_52")).or_else(|| year_closes.iter().copied().reduce(f64::min));
    let high52 = quote.and_then(|q| num(q, "high_52")).or_else(|| year_closes.iter().copied().reduce(f64::max));
    let year_ago = year_closes.first().copied();
    let ref_price = year_closes.last().copied().or(price);

    let annuals = annuals_of(&fins);
    let latest = annuals.last();
    let prior = if annuals.len() >= 2 { annuals.get(annuals.len() - 2) } else { None };
    let ldcp = quote.and_then(|q| num(q, "ldcp").or(num(q, "price")));

    let eps_ttm = metrics::ttm_eps(&fins);
    let trading = metrics::trading_status(quote.and_then(|q| text(q, "timestamp")), &today);
    let pos52 = match (low52, high52, price) {
        (Some(l), Some(h), Some(p)) if h > l => Some((p - l) / (h - l) * 100.0),
        _ => None,
    };
    let yr1 = match (year_ago, ref_price) {
        (Some(ya), Some(r)) if ya > 0.0 => Some((r / ya - 1.0) * 100.0),
        _ => None,
    };
    let dps_ttm = metrics::trailing_dps(&divs, &today);
    let yield_pct = match (dps_ttm, price) {
        (Some(d), Some(p)) if p != 0.0 => Some(d / p * 100.0),
        _ => None,
    };
    let pe_v = match (price, eps_ttm) {
        (Some(p), Some(e)) if e > 0.0 => Some(p / e),
        _ => None,
    };
    let sector_pe = sector_median(sector_stats.as_ref(), "median_pe");
    let sector_yield = sector_median(sector_stats.as_ref(), "median_dividend_yield").map(|y| y * 100.0);
    let verdict = stock_verdict(&trading, pos52, yr1, yield_pct, sector_yield, pe_v, sector_pe);

    let year_start = back(365);
    static BONUS_RIGHT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)bonus|right").unwrap());
    let mut payouts: Vec<explain::Payout> = divs
        .iter()
        .filter(|d| num(d, "dps").is_some_and(|x| x > 0.0) && !BONUS_RIGHT_RE.is_match(text(d, "dividend_type").unwrap_or("")))
        .map(|d| explain::Payout {
            ex_date: text(d, "ex_date").or(text(d, "book_closure_from")).or(text(d, "announced_date")).unwrap_or("").to_string(),
            dps: num(d, "dps").unwrap_or(0.0),
        })
        .filter(|p| p.ex_date > year_start && p.ex_date <= today)
        .collect();
    payouts.sort_by(|a, b| a.ex_date.cmp(&b.ex_date));
    let div_through = dividend_records_through();
    let mut eps_by_year: Vec<explain::EpsYear> = Vec::new();
    for f in &annuals {
        if let Some(e) = num(f, "eps") {
            let label = text(f, "period_label").unwrap_or("").to_string();
            match eps_by_year.iter_mut().find(|y| y.label == label) {
                Some(y) => y.eps = e,
                None => eps_by_year.push(explain::EpsYear { label, eps: e }),
            }
        }
    }
    let name = text(&company, "name").unwrap_or(symbol);
    let sector_name = text(&company, "sector_name");
    let div_through_fmt = div_through.as_deref().map(fmt_date);
    let answers = explain::explain_stock(&explain::StockInput {
        name,
        sector: sector_name,
        price,
        eps: eps_ttm,
        sector_pe,
        dps12m: dps_ttm,
        sector_yield_pct: sector_yield,
        payouts: &payouts,
        dividends_through: div_through_fmt.as_deref(),
        annual_eps: &eps_by_year,
        low: low52,
        high: high52,
        yr1_pct: yr1,
    });
    let summary = stock_summary(&SummaryIn {
        name,
        symbol,
        sector: sector_name,
        price,
        session: trading.last_traded.as_deref(),
        trading: &trading,
        change_pct: quote.and_then(|q| num(q, "change_pct")),
        eps: eps_ttm,
        sector_pe,
        dps: dps_ttm,
        year_ago,
        ref_price,
    });

    let net_margin = |f: &Value| match (truthy_num(num(f, "revenue")), truthy_num(num(f, "net_profit"))) {
        (Some(r), Some(n)) => r2o(Some(n / r * 100.0)),
        _ => Value::Null,
    };
    let mut m = Map::new();
    put(&mut m, "symbol", json!(symbol));
    put(&mut m, "summary", json!(summary));
    put(&mut m, "verdict", verdict);
    put(&mut m, "answers", answers);
    put(&mut m, "flags", json!(explain::value_flags(yield_pct, pe_v)));
    trading_json(&trading, &mut m);
    put(&mut m, "eps_ttm", on(eps_ttm));
    put(&mut m, "pe_status", json!(metrics::pe_status(pe_v, eps_ttm)));
    put(&mut m, "market_cap", on(match (price, shares) {
        (Some(p), Some(s)) => Some(p * s),
        _ => None,
    }));
    put(&mut m, "shares_outstanding", on(shares));
    put(&mut m, "free_float", on(free_float));
    put(&mut m, "free_float_pct", match (free_float, truthy_num(shares)) {
        (Some(f), Some(s)) => r2o(Some(f / s * 100.0)),
        _ => Value::Null,
    });
    put(&mut m, "beta", beta::beta_block(screener_row.as_deref()).unwrap_or(Value::Null));
    put(&mut m, "week_52", json!({
        "low": on(low52),
        "high": on(high52),
        "position_pct": r2o(pos52),
        "basis": if quoted_range { "exchange" } else { "daily_closes" },
        "note": if quoted_range { Value::Null } else { json!("computed from daily closes; the psx end-of-day feed carries no intraday high or low, so a spike within a session is not counted") },
    }));
    put(&mut m, "circuit_breaker", match ldcp {
        None => Value::Null,
        Some(l) => json!({"lower": r2o(Some(l * 0.9)), "upper": r2o(Some(l * 1.1)), "pct": 10, "basis": "ldcp"}),
    });
    put(&mut m, "latest_annual", match latest {
        Some(l) => json!({
            "period": l.get("period_label").cloned(),
            "revenue": nn(l, "revenue"), "net_profit": nn(l, "net_profit"), "eps": nn(l, "eps"),
            "net_margin": net_margin(l),
        }),
        None => Value::Null,
    });
    put(&mut m, "eps_growth_pct", match (latest.and_then(|l| num(l, "eps")), prior.and_then(|p| truthy_num(num(p, "eps")))) {
        (Some(l), Some(p)) => r2o(Some((l - p) / p.abs() * 100.0)),
        _ => Value::Null,
    });
    put(&mut m, "price_change_1y_pct", match (year_ago, ref_price) {
        (Some(ya), Some(r)) if ya > 0.0 => r2o(Some((r - ya) / ya * 100.0)),
        _ => Value::Null,
    });
    put(&mut m, "price_cagr_5y_pct", match (five_ago, ref_price) {
        (Some(f), Some(r)) if f > 0.0 => r2o(Some(((r / f).powf(1.0 / 5.0) - 1.0) * 100.0)),
        _ => Value::Null,
    });
    let skip = annuals.len().saturating_sub(5);
    put(&mut m, "annuals", Value::Array(annuals[skip..].iter().map(|r| json!({
        "period": r.get("period_label").cloned(),
        "revenue": nn(r, "revenue"), "net_profit": nn(r, "net_profit"), "eps": nn(r, "eps"),
        "net_margin": net_margin(r),
    })).collect()));
    put(&mut m, "buyers_winning", match (price, quote.and_then(|q| num(q, "open"))) {
        (Some(p), Some(o)) => json!(p >= o),
        _ => Value::Null,
    });
    Ok(Value::Object(m))
}

// ---------------------------------------------------------------------------
// Market wrap (the board takes its counts, movers and sectors from it)
// ---------------------------------------------------------------------------

fn company_symbols() -> Vec<String> {
    store::all("companies").iter().filter_map(|c| text(c, "symbol").map(String::from)).collect()
}

fn has_bars(date: &str) -> bool {
    company_symbols().iter().any(|s| store::get("daily_prices", &format!("{s}|{date}")).is_some())
}

/// The latest trading day on or before `from` that has bars, looking back up to `days` calendar days.
fn session_on_or_before(from: &str, days: usize) -> Option<String> {
    let mut d = if calendar::is_trading_day(from) { from.to_string() } else { calendar::previous_trading_day(from) };
    for _ in 0..days {
        if has_bars(&d) {
            return Some(d);
        }
        d = calendar::previous_trading_day(&d);
    }
    None
}

fn pkt_date(ts: &str) -> String {
    match render::parse_ms(ts).and_then(|ms| chrono::DateTime::from_timestamp_millis(ms + 5 * 3_600_000)) {
        Some(d) => d.format("%Y-%m-%d").to_string(),
        None => date10(ts),
    }
}

fn wrap_bars(date: &str) -> Vec<explain::WrapBar> {
    company_symbols()
        .into_iter()
        .filter_map(|s| {
            let b = store::get("daily_prices", &format!("{s}|{date}"))?;
            Some(explain::WrapBar { close: num(&b, "close")?, volume: num(&b, "volume"), symbol: s })
        })
        .collect()
}

/// One session told in plain words, built from that day's bars.
fn wrap_for(date: &str) -> R {
    let bars = wrap_bars(date);
    if bars.is_empty() {
        return Err(fail(C::DataNotFound, &format!("no bars on record for {date}"), Some(date)));
    }
    let Some(previous_date) = session_on_or_before(&calendar::previous_trading_day(date), 10) else {
        return Err(fail(C::DataNotFound, &format!("no session before {date} to compare with"), Some(date)));
    };
    let previous_bars = wrap_bars(&previous_date);
    let next_has = has_bars(&calendar::next_trading_day(date));
    let mut meta: HashMap<String, explain::WrapMeta> = HashMap::new();
    for c in store::all("companies") {
        let Some(sym) = text(&c, "symbol") else { continue };
        let st = store::get("screener_stats", sym);
        let stf = |k: &str| st.as_deref().and_then(|s| s.get(k)).filter(|v| !v.is_null());
        meta.insert(
            sym.to_string(),
            explain::WrapMeta {
                name: stf("name").or(c.get("name").filter(|v| !v.is_null())).and_then(|v| v.as_str()).map(String::from),
                sector: stf("sector").or(c.get("sector_name").filter(|v| !v.is_null())).and_then(|v| v.as_str()).map(String::from),
                kse100: stf("inside_kse100").or(c.get("kse100").filter(|v| !v.is_null())).and_then(|v| v.as_bool()).unwrap_or(false),
                equity: explain::is_ordinary_share(sym, text(&c, "instrument_kind")),
            },
        );
    }
    let mut same_day: Vec<Doc> = by_symbol("index_quotes", "KSE100")
        .into_iter()
        .filter(|r| num(r, "value").is_some() && text(r, "ts").is_some_and(|t| pkt_date(t) == date))
        .collect();
    same_day.sort_by(|a, b| text(a, "ts").unwrap_or("").cmp(text(b, "ts").unwrap_or("")));
    let kse = same_day.last().map(|k| explain::WrapIndex { value: num(k, "value").unwrap_or(0.0), change: num(k, "change") });
    let wrap = explain::build_wrap(date, &previous_date, &bars, &previous_bars, &meta, kse.as_ref());
    let mut m = wrap.as_object().cloned().unwrap_or_default();
    put(&mut m, "next_date", if next_has { json!(calendar::next_trading_day(date)) } else { Value::Null });
    put(&mut m, "page_url", json!(format!("https://psxlens.com/market-wrap/{date}")));
    put(&mut m, "source", json!("Daily closing prices from PSX; delayed. Not investment advice."));
    put(&mut m, "attribution", json!("Data: PSX Lens (psxlens.com), CC BY 4.0"));
    Ok(Value::Object(m))
}

// ---------------------------------------------------------------------------
// marketBoard
// ---------------------------------------------------------------------------

fn mover_json(r: &Value) -> Map<String, Value> {
    let mut m = Map::new();
    put(&mut m, "symbol", r.get("symbol").cloned().unwrap_or(Value::Null));
    put(&mut m, "name", nn(r, "name"));
    put(&mut m, "sector", nn(r, "sector"));
    put(&mut m, "price", nn(r, "price"));
    put(&mut m, "change_pct", r2o(num(r, "daily_change_pct")));
    put(&mut m, "avg_value_traded_30d", nn(r, "avg_value_traded_30d"));
    put(&mut m, "inside_kse100", json!(b_of(r, "inside_kse100").unwrap_or(false)));
    m
}

fn freshness_rows() -> Vec<Value> {
    store::all_ordered("dataset_freshness").iter().filter(|r| !text(r, "dataset").unwrap_or("").starts_with("discover")).map(|r| (**r).clone()).collect()
}

/// The whole market board in one call: indices, breadth, movers, sector tone, session and freshness.
pub fn market_board(movers_limit: Option<f64>) -> R {
    let limit = clamp_round(movers_limit, 9.0, 1.0, 50.0) as usize;
    memo(&format!("board:{limit}"), 15, || build_board(limit))
}

fn build_board(limit: usize) -> R {
    // indices
    let mut indices: Vec<Value> = Vec::new();
    for idx in store::all("market_indices") {
        let Some(id) = text(&idx, "index_id") else { continue };
        let Some(latest) = latest_index_quote(id) else { continue };
        let Some(value) = num(&latest, "value") else { continue };
        let change = num(&latest, "change");
        let previous = change.map(|c| value - c);
        let change_pct = num(&latest, "change_pct").or_else(|| match (previous, change) {
            (Some(p), Some(c)) if p != 0.0 => Some(js_round(c / p * 100.0 * 100.0) / 100.0),
            _ => None,
        });
        indices.push(json!({
            "index_id": id,
            "name": text(&idx, "name").unwrap_or(id),
            "value": jnum(value),
            "change": on(change),
            "change_pct": on(change_pct),
            "ts": latest.get("ts").cloned(),
        }));
    }
    const HEADLINE: [&str; 4] = ["KSE100", "KSE30", "KMI30", "ALLSHR"];
    let rank = |i: &Value| HEADLINE.iter().position(|h| Some(*h) == text(i, "index_id")).unwrap_or(99);
    indices.sort_by(|a, b| rank(a).cmp(&rank(b)).then(text(a, "index_id").unwrap_or("").cmp(text(b, "index_id").unwrap_or(""))));

    // breadth
    let quotes = store::all("quotes");
    let session_of = |q: &Value| text(q, "timestamp").filter(|t| !t.is_empty()).map(date10);
    let latest_session: Option<String> = quotes.iter().filter_map(|q| session_of(q)).max();
    let mut traded_today: HashSet<String> = HashSet::new();
    let mut session_value: HashMap<String, f64> = HashMap::new();
    let (mut advancing, mut declining, mut unchanged, mut untraded) = (0i64, 0i64, 0i64, 0i64);
    let (mut volume, mut value, mut value_known, mut volume_known) = (0.0f64, 0.0f64, 0i64, 0i64);
    for q in &quotes {
        let c = num(q, "change").or_else(|| match (num(q, "price"), num(q, "ldcp")) {
            (Some(p), Some(l)) => Some(p - l),
            _ => None,
        });
        let sym = text(q, "symbol").unwrap_or("").to_string();
        let today_q = session_of(q) == latest_session && traded_in_session(num(q, "volume"), c);
        if today_q {
            traded_today.insert(sym.clone());
            let v = num(q, "value_traded").or_else(|| match (num(q, "price"), num(q, "volume")) {
                (Some(p), Some(v)) => Some(p * v),
                _ => None,
            });
            if let Some(v) = v {
                session_value.insert(sym.clone(), v);
            }
        }
        let Some(c) = c.filter(|_| today_q) else {
            untraded += 1;
            continue;
        };
        if c > 0.0 {
            advancing += 1;
        } else if c < 0.0 {
            declining += 1;
        } else {
            unchanged += 1;
        }
        if let Some(v) = num(q, "volume") {
            volume += v;
            volume_known += 1;
        }
        if let Some(v) = num(q, "value_traded") {
            value += v;
            value_known += 1;
        }
    }

    // movers and sector tone
    let rows = store::all("screener_stats");
    let quality = |r: &Value| {
        let sym = text(r, "symbol").unwrap_or("");
        let name = text(r, "name").unwrap_or("");
        num(r, "price").is_some()
            && text(r, "sector").is_some_and(|s| !s.is_empty())
            && !(RE_INSTRUMENT.is_match(sym) || RE_RIGHT_NAME.is_match(name))
            && !(!name.is_empty() && name.split_whitespace().collect::<String>() == sym)
            && !RE_MARKED.is_match(name)
    };
    let liquid = |r: &Value| num(r, "avg_value_traded_30d").or_else(|| session_value.get(text(r, "symbol").unwrap_or("")).copied()).unwrap_or(0.0) >= 1_000_000.0;
    let eligible: Vec<&Doc> = rows.iter().filter(|r| quality(r) && liquid(r)).collect();
    let traded: Vec<&Doc> = eligible.iter().copied().filter(|r| num(r, "daily_change_pct").is_some() && traded_today.contains(text(r, "symbol").unwrap_or(""))).collect();
    let plausible = |r: &Value| num(r, "daily_change_pct").unwrap_or(0.0).abs() <= 10.05;
    let implausible: Vec<String> = traded.iter().filter(|r| !plausible(r)).map(|r| text(r, "symbol").unwrap_or("").to_string()).collect();
    let mut by_move: Vec<&Doc> = traded.iter().copied().filter(|r| plausible(r)).collect();
    by_move.sort_by(|a, b| num(b, "daily_change_pct").unwrap_or(0.0).total_cmp(&num(a, "daily_change_pct").unwrap_or(0.0)));
    let mut by_value: Vec<&Doc> = eligible.iter().copied().filter(|r| num(r, "avg_value_traded_30d").is_some() && traded_today.contains(text(r, "symbol").unwrap_or(""))).collect();
    by_value.sort_by(|a, b| num(b, "avg_value_traded_30d").unwrap_or(0.0).total_cmp(&num(a, "avg_value_traded_30d").unwrap_or(0.0)));

    let mut by_sector: Vec<(String, Vec<f64>)> = Vec::new();
    for r in &traded {
        let Some(s) = text(r, "sector").filter(|s| !s.is_empty()) else { continue };
        let c = num(r, "daily_change_pct").unwrap_or(0.0);
        match by_sector.iter_mut().find(|(n, _)| n == s) {
            Some((_, v)) => v.push(c),
            None => by_sector.push((s.to_string(), vec![c])),
        }
    }
    let mut tone: Vec<(String, Option<f64>, i64)> = by_sector
        .iter()
        .filter(|(_, xs)| xs.len() >= 3)
        .map(|(n, xs)| (n.clone(), median(xs).map(|m| js_round(m * 100.0) / 100.0), xs.len() as i64))
        .collect();
    tone.sort_by(|a, b| b.1.unwrap_or(0.0).total_cmp(&a.1.unwrap_or(0.0)));

    // one story per session: the wrap for the same session wins when it exists
    let wrap = latest_session.as_deref().and_then(|s| wrap_for(s).ok());
    let listed = advancing + declining + unchanged + untraded + (rows.len() as i64 - quotes.len() as i64).max(0);
    let mut gainers: Vec<Value> = by_move.iter().take(limit).map(|r| Value::Object(mover_json(r))).collect();
    let mut losers: Vec<Value> = by_move[by_move.len().saturating_sub(limit)..].iter().rev().map(|r| Value::Object(mover_json(r))).collect();
    let mut excluded: Vec<String> = implausible;
    let mut tone_out: Vec<Value> = tone.iter().map(|(n, m, c)| json!({"sector": n, "median_change_pct": on(*m), "company_count": c})).collect();
    let mut t_adv = advancing;
    let mut t_dec = declining;
    let mut t_unch = unchanged;
    let mut t_untraded = untraded + (rows.len() as i64 - quotes.len() as i64).max(0);
    let mut t_volume = volume;
    let mut t_value: Value = if value_known > 0 { jnum(value) } else { Value::Null };
    if let Some(w) = &wrap {
        let from_wrap = |m: &Value| {
            let sym = text(m, "symbol").unwrap_or("");
            let stat = store::get("screener_stats", sym);
            let mut o = match &stat {
                Some(s) => mover_json(s),
                None => mover_json(&json!({"symbol": sym, "name": m.get("name").cloned()})),
            };
            put(&mut o, "name", m.get("name").filter(|v| !v.is_null()).cloned().or_else(|| stat.as_deref().and_then(|s| s.get("name")).filter(|v| !v.is_null()).cloned()).unwrap_or(Value::Null));
            put(&mut o, "price", m.get("close").cloned().unwrap_or(Value::Null));
            put(&mut o, "change_pct", m.get("change_pct").cloned().unwrap_or(Value::Null));
            Value::Object(o)
        };
        let arr = |k: &str| w.get(k).and_then(|v| v.as_array()).cloned().unwrap_or_default();
        gainers = arr("gainers").iter().take(limit).map(from_wrap).collect();
        losers = arr("losers").iter().take(limit).map(from_wrap).collect();
        excluded = arr("adjusted").iter().filter_map(|a| text(a, "symbol").map(String::from)).collect();
        tone_out = arr("sectors").iter().map(|t| json!({"sector": t.get("name"), "median_change_pct": t.get("median_change_pct"), "company_count": t.get("count")})).collect();
        let br = w.get("breadth").cloned().unwrap_or(Value::Null);
        let bi = |k: &str| num(&br, k).unwrap_or(0.0) as i64;
        t_adv = bi("up");
        t_dec = bi("down");
        t_unch = bi("unchanged");
        t_untraded = (listed - bi("traded")).max(0);
        t_volume = num(w, "volume").unwrap_or(0.0);
        t_value = w.get("value_rs").cloned().unwrap_or(Value::Null);
    }

    let kse = indices.iter().find(|i| text(i, "index_id") == Some("KSE100")).map(|i| explain::KseIn { value: num(i, "value"), change_pct: num(i, "change_pct") });
    let tone_in: Vec<explain::SectorTone> = tone_out
        .iter()
        .map(|t| explain::SectorTone { sector: text(t, "sector").unwrap_or("").to_string(), median_change_pct: num(t, "median_change_pct"), company_count: num(t, "company_count").map(|c| c as i64) })
        .collect();
    let explained = explain::explain_market(&explain::MarketInput { kse, advancing: t_adv, declining: t_dec, unchanged: t_unch, untraded: t_untraded, sector_tone: &tone_in });

    let today_pkt = today();
    let session = {
        let is_today = latest_session.as_deref() == Some(today_pkt.as_str());
        // The board has always shown "Friday, 4 December 2026" (a comma after the weekday), unlike the explainer texts.
        let long = latest_session.as_deref().map(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").map(|x| x.format("%A, %-d %B %Y").to_string()).unwrap_or_else(|_| d.to_string()));
        let short = latest_session.as_deref().map(fmt_day);
        let label = if is_today { "Today".to_string() } else { short.as_ref().map(|s| format!("Last session, {s}")).unwrap_or_else(|| "Last session".into()) };
        json!({"date": latest_session, "is_today": is_today, "label": label, "date_long": long, "date_short": short})
    };
    Ok(json!({
        "as_of": today_pkt,
        "status": calendar::status(),
        "indices": indices,
        "breadth": {
            "advancing": t_adv,
            "declining": t_dec,
            "unchanged": t_unch,
            "untraded": t_untraded,
            "session": latest_session,
            "quoted": quotes.len(),
            "traded": t_adv + t_dec + t_unch,
            "volume": if volume_known > 0 || wrap.is_some() { jnum(t_volume) } else { Value::Null },
            "value": t_value,
            "value_symbols": value_known,
        },
        "movers": {
            "gainers": gainers,
            "losers": losers,
            "by_value": by_value.iter().take(limit).map(|r| Value::Object(mover_json(r))).collect::<Vec<_>>(),
            "excluded_beyond_circuit_breaker": excluded,
        },
        "sector_tone": tone_out,
        "explain": explained,
        "session": session,
        "universe": {"listed": rows.len(), "eligible": eligible.len()},
        "freshness": freshness_rows(),
        "note": "Counts, movers and sector tone are the session's market wrap (/v1/market/wrap), so both pages agree. Movers are ordinary shares that traded at least Rs 1M in the session; moves beyond PSX's daily limit (10%, or Rs 1 for cheap shares) are corporate actions and sit under excluded_beyond_circuit_breaker. Sector tone is a median over at least three companies, computed by PSX Lens, not published by the exchange.",
    }))
}

// ---------------------------------------------------------------------------
// Search, indices
// ---------------------------------------------------------------------------

/// Symbol search by ticker or company name; a well-known name ("HUBCO", "PIA") ranks with an exact ticker.
pub fn search_symbols(q: &str, limit: Option<f64>) -> R {
    let needle = q.trim().to_uppercase();
    let limit = clamp_round(limit, 10.0, 1.0, 50.0) as usize;
    if needle.is_empty() {
        return Ok(json!({"query": q, "count": 0, "data": []}));
    }
    let alias = render::symbol_for_alias(&needle);
    let mut scored: Vec<(u8, Doc)> = store::all("screener_stats")
        .into_iter()
        .filter_map(|r| {
            let sym = text(&r, "symbol").unwrap_or("").to_uppercase();
            let name = text(&r, "name").unwrap_or("").to_uppercase();
            let rank = if sym == needle || Some(sym.as_str()) == alias {
                0
            } else if sym.starts_with(&needle) {
                1
            } else if name.starts_with(&needle) {
                2
            } else if name.contains(&needle) || sym.contains(&needle) {
                3
            } else {
                return None;
            };
            Some((rank, r))
        })
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0).then(text(&a.1, "symbol").unwrap_or("").cmp(text(&b.1, "symbol").unwrap_or(""))));
    scored.truncate(limit);
    let data: Vec<Value> = scored
        .iter()
        .map(|(_, r)| {
            json!({
                "symbol": r.get("symbol").cloned().unwrap_or(Value::Null),
                "name": nn(r, "name"),
                "sector": nn(r, "sector"),
                "price": nn(r, "price"),
                "inside_kse100": b_of(r, "inside_kse100").unwrap_or(false),
                "known_as": render::known_as(text(r, "symbol").unwrap_or("")),
            })
        })
        .collect();
    Ok(json!({"query": q, "count": data.len(), "data": data}))
}

/// Every index with its latest level.
pub fn list_indices() -> R {
    let mut out: Vec<Value> = Vec::new();
    for idx in store::all_ordered("market_indices") {
        let Some(id) = text(&idx, "index_id") else { continue };
        if let Some(latest) = latest_index_quote(id) {
            let mut m = latest.as_object().cloned().unwrap_or_default();
            put(&mut m, "name", json!(text(&idx, "name").unwrap_or(id)));
            out.push(Value::Object(m));
        }
    }
    Ok(json!({"data": out}))
}

fn index_title(id: &str) -> Option<&'static str> {
    Some(match id {
        "KSE100" => "KSE-100 Index",
        "KSE100PR" => "KSE-100 Price Return Index",
        "KSE30" => "KSE-30 Index",
        "KMI30" => "KMI-30 Index",
        "ALLSHR" => "KSE All Share Index",
        "KMIALLSHR" => "KMI All Share Index",
        "BKTI" => "Banks Tradable Index",
        "OGTI" => "Oil & Gas Tradable Index",
        "PSXDIV20" => "PSX Dividend 20 Index",
        _ => return None,
    })
}

fn round2_js(x: f64) -> f64 {
    js_round(x * 100.0) / 100.0
}

/// One index: latest level, daily history, returns, 1y range and constituents with today's move.
pub fn get_index(id: &str) -> R {
    let id = id.trim().to_uppercase();
    let mut rows = by_symbol("index_quotes", &id);
    if rows.is_empty() {
        return Err(fail(C::DataNotFound, &format!("index {id} not found"), None));
    }
    rows.sort_by(|a, b| text(a, "ts").unwrap_or("").cmp(text(b, "ts").unwrap_or("")));
    let latest = rows.last().cloned().unwrap();
    let latest_ts = text(&latest, "ts").unwrap_or("");
    let latest_ms = render::parse_ms(latest_ts).unwrap_or(0);
    let iso_date = |ms: i64| chrono::DateTime::from_timestamp_millis(ms).map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default();
    let mut history: Vec<(String, f64)> = Vec::new();
    for r in &rows {
        if let Some(v) = num(r, "value") {
            let d = pkt_date(text(r, "ts").unwrap_or(""));
            match history.iter_mut().find(|h| h.0 == d) {
                Some(h) => h.1 = v,
                None => history.push((d, v)),
            }
        }
    }
    let value = num(&latest, "value");
    let change = num(&latest, "change");
    let mut change_pct = num(&latest, "change_pct");
    if change_pct.is_none()
        && let (Some(v), Some(c)) = (value, change)
        && v - c != 0.0
    {
        change_pct = Some(c / (v - c) * 100.0);
    }
    let level = |days_back: i64| -> Option<f64> {
        let cutoff = iso_date(latest_ms - days_back * 86_400_000);
        history.iter().filter(|h| h.0 <= cutoff).next_back().map(|h| h.1)
    };
    let pct_from = |base: Option<f64>| match (base.filter(|b| *b != 0.0), value) {
        (Some(b), Some(v)) => on(Some(js_round((v - b) / b * 10000.0) / 100.0)),
        _ => Value::Null,
    };
    let year_cut = iso_date(latest_ms - 365 * 86_400_000);
    let year_values: Vec<f64> = history.iter().filter(|h| h.0 >= year_cut).map(|h| h.1).collect();

    let meta = store::get("market_indices", &id);
    let mut constituents: Vec<Value> = Vec::new();
    for c in store::all("companies") {
        let member = c.get("index_memberships").and_then(|m| m.as_array()).is_some_and(|m| m.iter().any(|x| x.as_str() == Some(id.as_str())));
        if !member {
            continue;
        }
        let sym = text(&c, "symbol").unwrap_or("");
        let st = store::get("screener_stats", sym);
        let stf = |k: &str| st.as_deref().and_then(|s| num(s, k));
        let chg = stf("daily_change_pct").or(stf("change_pct"));
        constituents.push(json!({
            "symbol": c.get("symbol").cloned().unwrap_or(Value::Null),
            "name": c.get("name").filter(|v| !v.is_null()).cloned().or_else(|| st.as_deref().and_then(|s| s.get("name")).filter(|v| !v.is_null()).cloned()).unwrap_or(Value::Null),
            "sector": st.as_deref().and_then(|s| s.get("sector")).filter(|v| !v.is_null()).cloned().or_else(|| c.get("sector_name").filter(|v| !v.is_null()).cloned()).unwrap_or(Value::Null),
            "price": st.as_deref().map(|s| nn(s, "price")).unwrap_or(Value::Null),
            "change_pct": on(chg.map(round2_js)),
            "market_cap_rs": on(stf("market_cap").map(|m| js_round(m * 1_000_000.0))),
        }));
    }
    constituents.sort_by(|a, b| num(b, "market_cap_rs").unwrap_or(0.0).total_cmp(&num(a, "market_cap_rs").unwrap_or(0.0)));
    let up = constituents.iter().filter(|c| num(c, "change_pct").unwrap_or(0.0) > 0.0).count();
    let down = constituents.iter().filter(|c| num(c, "change_pct").unwrap_or(0.0) < 0.0).count();

    let mut m = latest.as_object().cloned().unwrap_or_default();
    let name = meta.as_deref().and_then(|x| text(x, "name")).unwrap_or(&id).to_string();
    put(&mut m, "index_id", json!(id));
    put(&mut m, "name", json!(name));
    put(&mut m, "title", json!(index_title(&id).map(String::from).unwrap_or(name.clone())));
    put(&mut m, "change_pct", on(change_pct.map(round2_js)));
    put(&mut m, "as_of", json!(pkt_date(latest_ts)));
    put(&mut m, "returns", json!({"1w": pct_from(level(7)), "1m": pct_from(level(30)), "3m": pct_from(level(91)), "1y": pct_from(level(365))}));
    put(&mut m, "range_1y", if year_values.is_empty() {
        Value::Null
    } else {
        json!({"low": on(year_values.iter().copied().reduce(f64::min)), "high": on(year_values.iter().copied().reduce(f64::max))})
    });
    put(&mut m, "history", Value::Array(history.iter().map(|(d, v)| json!({"date": d, "value": jnum(*v)})).collect()));
    put(&mut m, "history_start", history.first().map(|h| json!(h.0)).unwrap_or(Value::Null));
    put(&mut m, "constituents", Value::Array(constituents.clone()));
    put(&mut m, "breadth", json!({"up": up, "down": down, "unchanged": constituents.len() - up - down, "count": constituents.len()}));
    put(&mut m, "page_url", json!(format!("https://psxlens.com/indices/{id}")));
    put(&mut m, "attribution", json!("Data: PSX Lens (psxlens.com), CC BY 4.0"));
    Ok(Value::Object(m))
}

// ---------------------------------------------------------------------------
// Compare
// ---------------------------------------------------------------------------

struct MetricSpec {
    key: &'static str,
    group: &'static str,
    label: &'static str,
    explain: &'static str,
    unit: &'static str,
    /// "high" or "low"; None when the metric is informative but has no better direction.
    better: Option<&'static str>,
    /// Gap below which the two are called level.
    tie: Option<f64>,
    bands: &'static [(f64, &'static str)],
    scale: Option<&'static str>,
}

const INF: f64 = f64::INFINITY;

const COMPARE_METRICS: &[MetricSpec] = &[
    MetricSpec { key: "pe", group: "valuation", label: "Price to earnings (P/E)", explain: "How many rupees you pay for every Rs 1 of annual profit the company earns.", unit: "ratio", better: Some("low"), tie: Some(0.3), scale: Some("under 15 cheap, 15 to 25 fair, over 25 expensive"), bands: &[(0.0, "loss making"), (15.0, "cheap"), (25.0, "fair"), (INF, "expensive")] },
    MetricSpec { key: "mid_cycle_pe", group: "valuation", label: "Mid-cycle P/E", explain: "The same ratio against average earnings rather than the latest year, which is fairer for a cyclical business.", unit: "ratio", better: Some("low"), tie: Some(0.3), scale: None, bands: &[] },
    MetricSpec { key: "net_margin", group: "profitability", label: "Net profit margin", explain: "Out of every Rs 100 of revenue, how much the company keeps as profit.", unit: "percent", better: Some("high"), tie: Some(0.5), scale: Some("above 15% healthy, 5 to 15% average, below 0% loss making"), bands: &[(0.0, "loss making"), (5.0, "low"), (15.0, "average"), (INF, "healthy")] },
    MetricSpec { key: "eps_growth", group: "profitability", label: "Earnings growth (EPS)", explain: "How fast per-share profit grew against the year before.", unit: "percent", better: Some("high"), tie: Some(0.5), scale: Some("above 10% strong, 0 to 10% stable, below 0% shrinking"), bands: &[(0.0, "shrinking"), (10.0, "stable"), (INF, "strong")] },
    MetricSpec { key: "year_change_pct", group: "performance", label: "One year price change", explain: "How far the share price moved over the past twelve months, dividends excluded.", unit: "percent", better: Some("high"), tie: Some(1.0), scale: Some("above 20% strong, 0 to 20% moderate, below 0% lost value"), bands: &[(0.0, "lost value"), (20.0, "moderate"), (INF, "strong rally")] },
    MetricSpec { key: "cagr_5y", group: "performance", label: "Five year price growth", explain: "Compound annual growth of the share price alone, over five years.", unit: "percent", better: Some("high"), tie: Some(1.0), scale: None, bands: &[(0.0, "negative"), (15.0, "modest"), (INF, "strong")] },
    MetricSpec { key: "dividend_yield_pct", group: "income", label: "Dividend yield", explain: "Cash paid over the last twelve months, against today's price.", unit: "percent", better: Some("high"), tie: Some(0.3), scale: Some("above 8% high, 4 to 8% moderate, below 4% low"), bands: &[(0.01, "pays nothing"), (4.0, "low"), (8.0, "moderate"), (INF, "high")] },
    MetricSpec { key: "payout_ratio_pct", group: "income", label: "Payout ratio", explain: "The share of profit handed back as dividends rather than kept in the business. Not scored: a low payout can mean reinvestment or simply a company that pays little.", unit: "percent", better: None, tie: None, scale: Some("under 60% comfortable, 60 to 100% stretched, above 100% paid out of more than it earned"), bands: &[(60.0, "comfortable"), (100.0, "stretched"), (INF, "above earnings")] },
    MetricSpec { key: "dividend_growth_5y_pct", group: "income", label: "Dividend growth", explain: "How fast the payout itself has grown over five years.", unit: "percent", better: Some("high"), tie: Some(1.0), scale: None, bands: &[(0.0, "shrinking"), (10.0, "growing"), (INF, "growing fast")] },
    MetricSpec { key: "free_float_pct", group: "risk", label: "Free float", explain: "The share of the company actually available to trade rather than held by insiders.", unit: "percent", better: Some("high"), tie: Some(2.0), scale: Some("above 40% very liquid, 20 to 40% moderate, below 20% thin"), bands: &[(20.0, "thin"), (40.0, "moderate"), (INF, "very liquid")] },
    MetricSpec { key: "volatility_20d_pct", group: "risk", label: "Volatility", explain: "How much the price swings, annualised from the last twenty sessions. Calm is not the same as safe.", unit: "percent", better: Some("low"), tie: Some(2.0), scale: Some("under 25% calm, 25 to 45% normal, above 45% jumpy"), bands: &[(25.0, "calm"), (45.0, "normal"), (INF, "jumpy")] },
    MetricSpec { key: "beta_1y", group: "risk", label: "Beta", explain: "How much the share moves when the KSE-100 moves. 1 moves with the market, above 1 swings harder, below 1 is steadier.", unit: "ratio", better: Some("low"), tie: Some(0.1), scale: Some("under 0.8 steadier than the market, 0.8 to 1.2 with the market, above 1.2 swings harder"), bands: &[(0.8, "steadier"), (1.2, "with the market"), (INF, "swings harder")] },
    MetricSpec { key: "dividend_years_paid_5y", group: "risk", label: "Dividend track record", explain: "How many of the last five years the company actually paid, out of the years our dividend record covers (it starts in late 2024).", unit: "count", better: Some("high"), tie: Some(0.5), scale: None, bands: &[(2.0, "unpredictable"), (4.0, "patchy"), (INF, "reliable")] },
];

fn band_for(spec: &MetricSpec, v: Option<f64>, metrics: &Value) -> Value {
    let Some(v) = v else { return Value::Null };
    if spec.bands.is_empty() {
        return Value::Null;
    }
    if spec.key == "dividend_years_paid_5y"
        && let Some(covered) = num(metrics, "dividend_years_covered_5y")
        && covered < 5.0
    {
        return json!(format!("paid {} of {} covered years (short record)", js_str(v), js_str(covered)));
    }
    let b = spec.bands.iter().find(|b| v <= b.0).unwrap_or(&spec.bands[spec.bands.len() - 1]);
    json!(b.1)
}

/// "a", "b", "tie" or None when this metric cannot be scored.
fn winner_for(spec: &MetricSpec, a: Option<f64>, b: Option<f64>) -> Option<&'static str> {
    let better = spec.better?;
    let (a, b) = (a?, b?);
    if spec.key == "pe" || spec.key == "mid_cycle_pe" {
        if a <= 0.0 && b <= 0.0 {
            return Some("tie");
        }
        if a <= 0.0 {
            return Some("b");
        }
        if b <= 0.0 {
            return Some("a");
        }
    }
    if let Some(t) = spec.tie
        && (a - b).abs() < t
    {
        return Some("tie");
    }
    if a == b {
        return Some("tie");
    }
    let a_wins = if better == "high" { a > b } else { a < b };
    Some(if a_wins { "a" } else { "b" })
}

/// Annualised standard deviation of daily returns, in percent.
fn volatility_pct(closes: &[f64]) -> Option<f64> {
    if closes.len() < 10 {
        return None;
    }
    let rets: Vec<f64> = closes.windows(2).filter(|w| w[0] > 0.0).map(|w| (w[1] / w[0]).ln()).collect();
    if rets.len() < 5 {
        return None;
    }
    let mean = rets.iter().sum::<f64>() / rets.len() as f64;
    let var = rets.iter().map(|y| (y - mean).powi(2)).sum::<f64>() / (rets.len() as f64 - 1.0);
    Some(var.sqrt() * 252f64.sqrt() * 100.0)
}

fn frac_pct(v: Option<f64>) -> Option<f64> {
    v.map(|x| js_round(x * 10000.0) / 100.0)
}

fn spec_json(m: &MetricSpec) -> Value {
    json!({"key": m.key, "group": m.group, "label": m.label, "explain": m.explain, "unit": m.unit, "better": m.better, "scale": m.scale})
}

/// Side-by-side comparison of up to any number of symbols; with exactly two, a scored head to head.
pub fn compare(symbols: &[String]) -> R {
    let mut out: Vec<Value> = Vec::new();
    let mut unavailable: Vec<String> = Vec::new();
    let today = today();
    for raw in symbols {
        let Some(symbol) = render::normalize_symbol(raw) else {
            unavailable.push(raw.trim().to_uppercase());
            continue;
        };
        let Some(company) = company_of(&symbol) else {
            unavailable.push(symbol);
            continue;
        };
        let q = quote_with_status(&symbol);
        let divs = by_symbol("dividends", &symbol);
        let fins = by_symbol("financials", &symbol);
        let recent = last_bars(&symbol, 21);
        let year_ago = close_on_or_after(&symbol, &calendar::add_days(&today, -366));
        let five_ago = close_on_or_after(&symbol, &calendar::add_days(&today, -1827));
        let screen_row = store::get("screener_stats", &symbol);
        let ratios_s = metrics::compute_ratios_json(&company, q.as_ref(), &divs, &fins);
        let ratios = serde_json::to_value(&ratios_s).unwrap_or(Value::Null);

        let annuals = annuals_of(&fins);
        let latest = annuals.last();
        let prior = if annuals.len() >= 2 { annuals.get(annuals.len() - 2) } else { None };
        let closes: Vec<f64> = recent.iter().filter_map(|r| num(r, "close")).collect();
        let last_close = closes.last().copied();
        let price = q.as_ref().and_then(|q| num(q, "price").or(num(q, "ldcp")));
        let shares = num(&company, "shares_outstanding");
        let free_float = num(&company, "free_float");
        let ref_price = last_close.or(price);

        let mut mt = Map::new();
        put(&mut mt, "price", on(price));
        put(&mut mt, "change", on(q.as_ref().and_then(|q| num(q, "change"))));
        put(&mut mt, "change_pct", on(q.as_ref().and_then(|q| num(q, "change_pct"))));
        put(&mut mt, "market_cap", on(match (price, shares) {
            (Some(p), Some(s)) => Some(p * s),
            _ => None,
        }));
        put(&mut mt, "free_float_pct", on(match (free_float, truthy_num(shares)) {
            (Some(f), Some(s)) => Some(js_round(f / s * 10000.0) / 100.0),
            _ => None,
        }));
        put(&mut mt, "pe", on(ratios_s.pe));
        put(&mut mt, "mid_cycle_pe", on(ratios_s.mid_cycle_pe));
        put(&mut mt, "price_to_sales", on(ratios_s.ps));
        put(&mut mt, "dividend_yield_pct", on(frac_pct(ratios_s.dividend_yield)));
        put(&mut mt, "trailing_dps", on(ratios_s.trailing_dps));
        put(&mut mt, "payout_ratio_pct", on(ratios_s.payout_ratio.map(|p| js_round(p * 10000.0) / 100.0)));
        put(&mut mt, "dividend_growth_5y_pct", on(frac_pct(ratios_s.dividend_growth_5y)));
        put(&mut mt, "dividend_years_paid_5y", on(ratios_s.dividend_consistency_5y.map(|c| js_round(c * ratios_s.dividend_years_covered_5y as f64))));
        put(&mut mt, "dividend_years_covered_5y", json!(ratios_s.dividend_years_covered_5y));
        put(&mut mt, "revenue", latest.map(|l| nn(l, "revenue")).unwrap_or(Value::Null));
        put(&mut mt, "net_profit", latest.map(|l| nn(l, "net_profit")).unwrap_or(Value::Null));
        put(&mut mt, "eps", latest.map(|l| nn(l, "eps")).unwrap_or(Value::Null));
        put(&mut mt, "net_margin", on(latest.and_then(|l| match (truthy_num(num(l, "revenue")), truthy_num(num(l, "net_profit"))) {
            (Some(r), Some(n)) => Some(n / r * 100.0),
            _ => None,
        })));
        put(&mut mt, "eps_growth", on(match (latest.and_then(|l| num(l, "eps")), prior.and_then(|p| truthy_num(num(p, "eps")))) {
            (Some(l), Some(p)) => Some((l - p) / p.abs() * 100.0),
            _ => None,
        }));
        put(&mut mt, "year_change_pct", on(match (year_ago, ref_price) {
            (Some(y), Some(r)) if y > 0.0 => Some((r - y) / y * 100.0),
            _ => None,
        }));
        put(&mut mt, "cagr_5y", on(match (five_ago, ref_price) {
            (Some(f), Some(r)) if f > 0.0 => Some(((r / f).powf(0.2) - 1.0) * 100.0),
            _ => None,
        }));
        put(&mut mt, "volatility_20d_pct", on(volatility_pct(&closes)));
        put(&mut mt, "beta_1y", on(screen_row.as_deref().and_then(|s| num(s, "beta_1y"))));

        let skip = annuals.len().saturating_sub(4);
        out.push(json!({
            "symbol": company.get("symbol").cloned().unwrap_or(Value::Null),
            "name": company.get("name").cloned().unwrap_or(Value::Null),
            "sector": company.get("sector_id").cloned().unwrap_or(Value::Null),
            "sector_name": nn(&company, "sector_name"),
            "quote": q.as_ref().map(render::quote_json).unwrap_or(Value::Null),
            "ratios": ratios,
            "metrics": Value::Object(mt),
            "fiscal_year": latest.map(|l| nn(l, "period_label")).unwrap_or(Value::Null),
            "annuals": annuals[skip..].iter().map(|r| json!({
                "period": r.get("period_label").cloned(), "revenue": nn(r, "revenue"), "net_profit": nn(r, "net_profit"), "eps": nn(r, "eps"),
            })).collect::<Vec<_>>(),
        }));
    }

    let mut head_to_head = Value::Null;
    if out.len() == 2 {
        let (a_sym, b_sym) = (text(&out[0], "symbol").unwrap_or("").to_string(), text(&out[1], "symbol").unwrap_or("").to_string());
        let (am, bm) = (out[0]["metrics"].clone(), out[1]["metrics"].clone());
        let rounds: Vec<Map<String, Value>> = COMPARE_METRICS
            .iter()
            .map(|spec| {
                let a = num(&am, spec.key);
                let b = num(&bm, spec.key);
                let mut r = Map::new();
                put(&mut r, "key", json!(spec.key));
                put(&mut r, "group", json!(spec.group));
                put(&mut r, "label", json!(spec.label));
                put(&mut r, "explain", json!(spec.explain));
                put(&mut r, "unit", json!(spec.unit));
                put(&mut r, "better", json!(spec.better));
                put(&mut r, "scale", json!(spec.scale));
                put(&mut r, &a_sym, json!({"value": on(a), "band": band_for(spec, a, &am)}));
                put(&mut r, &b_sym, json!({"value": on(b), "band": band_for(spec, b, &bm)}));
                put(&mut r, "winner", match winner_for(spec, a, b) {
                    Some("a") => json!(a_sym),
                    Some("b") => json!(b_sym),
                    Some(t) => json!(t),
                    None => Value::Null,
                });
                r
            })
            .collect();
        let scored: Vec<&Map<String, Value>> = rounds.iter().filter(|r| !r["winner"].is_null()).collect();
        let wins = |s: &str| scored.iter().filter(|r| r["winner"].as_str() == Some(s)).count();
        let (aw, bw) = (wins(&a_sym), wins(&b_sym));
        let ties = wins("tie");
        let mut w = Map::new();
        put(&mut w, &a_sym, json!(aw));
        put(&mut w, &b_sym, json!(bw));
        put(&mut w, "tied", json!(ties));
        head_to_head = json!({
            "symbols": [a_sym, b_sym],
            "rounds_scored": scored.len(),
            "wins": Value::Object(w),
            "leader": if aw > bw { json!(a_sym) } else if bw > aw { json!(b_sym) } else { Value::Null },
            "rounds": rounds.iter().cloned().map(Value::Object).collect::<Vec<_>>(),
            "note": "counting measures is a summary, not a verdict. one metric that matters to the holder outweighs four that do not, and this does not know which is which.",
        });
    }

    let mut best = Map::new();
    if out.len() > 1 {
        for spec in COMPARE_METRICS {
            let Some(better) = spec.better else { continue };
            let mut cands: Vec<(String, f64)> = out
                .iter()
                .filter_map(|r| Some((text(r, "symbol")?.to_string(), num(&r["metrics"], spec.key)?)))
                .filter(|(_, v)| better == "high" || *v > 0.0)
                .collect();
            if cands.len() < 2 {
                best.insert(spec.key.to_string(), Value::Null);
                continue;
            }
            cands.sort_by(|a, b| if better == "high" { b.1.total_cmp(&a.1) } else { a.1.total_cmp(&b.1) });
            best.insert(spec.key.to_string(), if cands[0].1 == cands[1].1 { Value::Null } else { json!(cands[0].0) });
        }
    }
    Ok(json!({
        "data": out,
        "unavailable": unavailable,
        "head_to_head": head_to_head,
        "best": Value::Object(best),
        "metric_definitions": COMPARE_METRICS.iter().map(spec_json).collect::<Vec<_>>(),
        "note": "return on equity, price to book and debt to equity are omitted: they need balance sheet lines PSX publishes only inside filing PDFs, which are not extracted yet.",
    }))
}

/// Two companies head to head with the better side named (built on `compare`).
pub fn compare_duel(symbols: &[String]) -> R {
    let symbols: Vec<String> = symbols.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    if symbols.len() != 2 {
        return Err(fail(C::InvalidRequest, "pass exactly two symbols, e.g. symbols=UBL,NBP", None));
    }
    let res = compare(&symbols)?;
    let rows = res["data"].as_array().cloned().unwrap_or_default();
    if rows.len() != 2 {
        return Err(fail(C::DataNotFound, "one of those symbols is not on record", None));
    }
    let side = |r: &Value| explain::DuelSide {
        symbol: text(r, "symbol").unwrap_or("").to_string(),
        name: text(r, "name").map(String::from),
        sector_name: text(r, "sector_name").map(String::from),
        metrics: r["metrics"].as_object().map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_f64())).collect()).unwrap_or_default(),
        annuals: r["annuals"]
            .as_array()
            .map(|a| a.iter().map(|x| explain::Annual { period: text(x, "period").map(String::from), label: None, period_label: None, eps: num(x, "eps") }).collect())
            .unwrap_or_default(),
    };
    Ok(explain::duel(&side(&rows[0]), &side(&rows[1])))
}

// ---------------------------------------------------------------------------
// Company
// ---------------------------------------------------------------------------

/// The company view: profile, provenance, latest quote with its corporate-action state, and ratios.
pub fn get_company(symbol: &str) -> R {
    let Some(sym) = render::normalize_symbol(symbol) else { return Err(fail(C::InvalidSymbol, &format!("invalid symbol {symbol}"), Some(symbol))) };
    let sym = sym.as_str();
    let Some(company) = company_of(sym) else { return Err(fail(C::DataNotFound, &format!("company {sym} not found"), Some(sym))) };
    let q = quote_with_status(sym);
    if q.as_ref().and_then(|q| text(q, "data_status")) == Some("unverified") {
        return Err(fail(C::DataUnverified, "latest psx quote could not be verified", Some(sym)));
    }
    let divs = by_symbol("dividends", sym);
    let fins = by_symbol("financials", sym);
    let ratios = ratios_value(&company, q.as_ref(), &divs, &fins);
    let provenanced = |k: &str| -> Value {
        match company.get(k).filter(|v| !v.is_null()) {
            None => Value::Null,
            Some(v) => {
                let mut m = Map::new();
                put(&mut m, "value", v.clone());
                cp(&mut m, &company, "source");
                put(&mut m, "source_url", nn(&company, "source_url"));
                cp(&mut m, &company, "retrieved_at");
                Value::Object(m)
            }
        }
    };
    let mut m = Map::new();
    cp(&mut m, &company, "symbol");
    cp(&mut m, &company, "name");
    put(&mut m, "known_as", json!(render::known_as(&company_sym(&company))));
    let mut sector = Map::new();
    cp_as(&mut sector, "id", &company, "sector_id");
    cp_as(&mut sector, "name", &company, "sector_name");
    put(&mut m, "sector", Value::Object(sector));
    for k in ["listing_status", "listing_date", "delisting_date", "market_classification", "kse100", "index_memberships"] {
        cp(&mut m, &company, k);
    }
    put(&mut m, "shares_outstanding", provenanced("shares_outstanding"));
    put(&mut m, "free_float", provenanced("free_float"));
    put(&mut m, "paid_up_capital", provenanced("paid_up_capital"));
    put(&mut m, "par_value", company.get("par_value").filter(|v| !v.is_null()).cloned().unwrap_or(json!(10)));
    let mut profile = Map::new();
    for k in ["description", "website", "address", "auditor", "registrar", "fiscal_year_end"] {
        cp(&mut profile, &company, k);
    }
    put(&mut profile, "people", nn(&company, "people"));
    put(&mut m, "profile", Value::Object(profile));
    put(&mut m, "quote", match &q {
        Some(q) => {
            let mut qv = q.clone();
            let ca = render::corporate_action_for(text(q, "marker"), &divs, &today(), &live_for(q));
            qv["corporate_action"] = ca;
            render::quote_json(&qv)
        }
        None => Value::Null,
    });
    put(&mut m, "ratios", ratios);
    cp(&mut m, &company, "source");
    put(&mut m, "source_url", nn(&company, "source_url"));
    cp(&mut m, &company, "retrieved_at");
    Ok(Value::Object(m))
}

fn company_sym(c: &Value) -> String {
    text(c, "symbol").unwrap_or("").to_string()
}

/// Companies in symbol order, paged by the last symbol seen.
pub fn list_companies(limit: Option<f64>, cursor: Option<&str>, sector: Option<&str>) -> R {
    let limit = clamp_round(limit, 50.0, 1.0, 500.0) as usize;
    let all = store::all("companies");
    let cur = cursor.unwrap_or("");
    let rows: Vec<&Doc> = all
        .iter()
        .filter(|c| {
            let s = text(c, "symbol").unwrap_or("");
            if cursor.is_some_and(|c| !c.is_empty()) { s > cur } else { s >= cur }
        })
        .take(limit)
        .collect();
    let next = if rows.len() == limit { rows.last().and_then(|r| text(r, "symbol")).map(String::from) } else { None };
    let data: Vec<Value> = rows
        .iter()
        .filter(|c| sector.is_none_or(|s| s.is_empty() || text(c, "sector_id") == Some(s)))
        .map(|c| {
            let mut m = Map::new();
            cp(&mut m, c, "symbol");
            cp(&mut m, c, "name");
            cp_as(&mut m, "sector", c, "sector_name");
            cp(&mut m, c, "sector_id");
            cp_as(&mut m, "inside_kse100", c, "kse100");
            cp(&mut m, c, "kse100");
            cp(&mut m, c, "listing_status");
            Value::Object(m)
        })
        .collect();
    Ok(json!({"data": data, "limit": limit, "total": all.len(), "next_cursor": next}))
}

// ---------------------------------------------------------------------------
// Market answers
// ---------------------------------------------------------------------------

/// Questions people ask, answered in plain words from the data we hold, each saying how old its data is.
pub fn market_answers() -> R {
    memo("answers", 30, build_answers)
}

fn build_answers() -> R {
    let today = today();
    let quotes = store::all("quotes");
    let companies: HashMap<String, Doc> = store::all("companies").into_iter().filter_map(|c| Some((text(&c, "symbol")?.to_string(), c))).collect();
    let rows = store::all("screener_stats");
    let dividends = store::all("dividends");
    let ann_date = latest_announcement_date();
    let ogdc_from = calendar::add_days(&today, -150);
    let ogdc: Vec<Doc> = by_symbol("daily_prices", "OGDC").into_iter().filter(|b| text(b, "trade_date").is_some_and(|d| d >= ogdc_from.as_str())).collect();
    let session = quotes.iter().filter_map(|q| text(q, "timestamp").filter(|t| !t.is_empty()).map(date10)).max();
    let div_through = dividend_records_through();
    let kse = |sym: &str| companies.get(sym).and_then(|c| b_of(c, "kse100")).unwrap_or(false);

    // 1. Is this data live?
    let have: HashSet<&str> = ogdc.iter().filter_map(|b| text(b, "trade_date")).collect();
    let mut missing: Vec<String> = Vec::new();
    if let Some(sess) = &session
        && let Some(start) = ogdc.iter().filter_map(|b| text(b, "trade_date")).min()
    {
        let mut d = start.to_string();
        while d.as_str() <= sess.as_str() {
            if calendar::is_trading_day(&d) && !have.contains(d.as_str()) {
                missing.push(d.clone());
            }
            d = calendar::next_trading_day(&d);
        }
    }
    let age = |d: &Option<String>| d.as_deref().and_then(|d| metrics::days_between(&today, d));
    let history_part = if missing.len() > 2 {
        json!({"name": "Price history", "state": "gap", "note": format!("{} daily sessions between {} and {} are missing.", missing.len(), fmt_day(&missing[0]), fmt_day(&missing[missing.len() - 1]))})
    } else {
        json!({"name": "Price history", "state": "complete", "note": "Every recent session is on record."})
    };
    let div_part = if age(&div_through).unwrap_or(999) > 21 {
        json!({"name": "Dividends", "state": "out_of_date", "note": format!("Records stop at {}. Newer payouts are missing.", div_through.as_deref().map(fmt_day).unwrap_or_else(|| "an unknown date".into()))})
    } else {
        json!({"name": "Dividends", "state": "fresh", "note": format!("Latest announcement {}.", fmt_day(div_through.as_deref().unwrap_or("")))})
    };
    let filings_part = if age(&ann_date).unwrap_or(999) <= 7 {
        json!({"name": "Company filings", "state": "fresh", "note": format!("Latest filing {}.", fmt_day(ann_date.as_deref().unwrap_or("")))})
    } else {
        json!({"name": "Company filings", "state": "out_of_date", "note": match &ann_date { Some(d) => format!("Latest filing {}.", fmt_day(d)), None => "None on record.".into() }})
    };
    let is_live = json!({
        "id": "is_live",
        "question": "Is this data live?",
        "answer": "No. It is delayed: prices are read from PSX after each session, not second by second.",
        "parts": [
            {"name": "Share prices", "state": "delayed", "note": match &session { Some(s) => format!("Read from PSX after each session. Latest: {} close.", fmt_day(s)), None => "No session on record.".into() }},
            history_part,
            div_part,
            filings_part,
        ],
    });

    // 2. Which big companies pay good dividends?
    let big: Vec<&Doc> = rows
        .iter()
        .filter(|r| kse(text(r, "symbol").unwrap_or("")) && num(r, "dividend_yield").is_some_and(|y| y > 0.0) && num(r, "pe").is_some_and(|p| p > 0.0 && p <= 10.0))
        .collect();
    let one_offs: Vec<&&Doc> = big.iter().filter(|r| num(r, "dividend_yield").unwrap_or(0.0) > 25.0).collect();
    let mut payers: Vec<&&Doc> = big.iter().filter(|r| num(r, "dividend_yield").unwrap_or(0.0) <= 25.0).collect();
    payers.sort_by(|a, b| num(b, "dividend_yield").unwrap_or(0.0).total_cmp(&num(a, "dividend_yield").unwrap_or(0.0)));
    payers.truncate(4);
    let one_dp = |x: f64| jnum(js_round(x * 10.0) / 10.0);
    let big_note = [
            Some("Inside the KSE-100, P/E 10 or less.".to_string()),
            div_through.as_deref().map(|d| format!("Dividend records stop at {}, so newer payouts are not counted.", fmt_day(d))),
            if one_offs.is_empty() { None } else { Some(format!("Left out: {}, likely including a one-off payout.", one_offs.iter().map(|r| format!("{} ({}%)", text(r, "symbol").unwrap_or(""), js_round(num(r, "dividend_yield").unwrap_or(0.0)) as i64)).collect::<Vec<_>>().join(", "))) },
            Some("Not advice.".to_string()),
        ].into_iter().flatten().collect::<Vec<_>>().join(" ");
    let big_payers = json!({
        "id": "big_payers",
        "question": "Which big companies pay good dividends?",
        "answer": if payers.is_empty() {
            "None in the KSE-100 pays a dividend at a P/E of 10 or less in our records.".to_string()
        } else {
            format!("Big companies paying the most a year at a low price-to-earnings: {}.", payers.iter().map(|r| format!("{} {}%", text(r, "symbol").unwrap_or(""), fixed(num(r, "dividend_yield").unwrap_or(0.0), 1))).collect::<Vec<_>>().join(", "))
        },
        "items": payers.iter().map(|r| json!({"symbol": r.get("symbol"), "name": nn(r, "name"), "dividend_yield": one_dp(num(r, "dividend_yield").unwrap_or(0.0)), "pe": one_dp(num(r, "pe").unwrap_or(0.0))})).collect::<Vec<_>>(),
        "note": big_note,
    });

    // 3. If I buy X today, do I get its dividend?
    let mut open: Vec<(&Doc, String)> = dividends
        .iter()
        .filter_map(|d| Some((d, text(d, "ex_date").or(text(d, "book_closure_from")).filter(|e| !e.is_empty())?.to_string())))
        .filter(|(d, ex)| ex.as_str() > today.as_str() && kse(text(d, "symbol").unwrap_or("")))
        .collect();
    open.sort_by(|a, b| a.1.cmp(&b.1));
    let mut ex_dividend = Value::Null;
    if let Some((d, ex)) = open.first() {
        let sym = text(d, "symbol").unwrap_or("");
        let c = companies.get(sym);
        let name = c.and_then(|c| text(c, "name")).unwrap_or(sym);
        let last_buy = calendar::previous_trading_day(ex);
        let paying = match num(d, "dps").filter(|x| *x != 0.0) {
            Some(x) => format!(", paying Rs {} per share", js_str(x)),
            None => String::new(),
        };
        ex_dividend = json!({
            "id": "ex_dividend",
            "symbol": sym,
            "question": format!("If I buy {name} today, do I get its dividend?"),
            "answer": format!("Yes, if you buy by {}.", fmt_day(&last_buy)),
            "detail": format!("{name} ({sym}) goes ex-dividend on {}{paying}. Shares bought on or before {} carry it.", fmt_day(ex), fmt_day(&last_buy)),
        });
    } else {
        let mut xd: Vec<&Doc> = quotes.iter().filter(|q| text(q, "marker").unwrap_or("").eq_ignore_ascii_case("XD") && kse(text(q, "symbol").unwrap_or(""))).collect();
        xd.sort_by(|a, b| num(b, "market_cap_m").unwrap_or(0.0).total_cmp(&num(a, "market_cap_m").unwrap_or(0.0)));
        if let Some(q) = xd.first() {
            let sym = text(q, "symbol").unwrap_or("");
            let name = companies.get(sym).and_then(|c| text(c, "name")).unwrap_or(sym);
            let divs: Vec<Doc> = dividends.iter().filter(|d| text(d, "symbol") == Some(sym)).cloned().collect();
            let ca = render::corporate_action_for(text(q, "marker"), &divs, &today, &live_for(q));
            let amount = num(&ca, "cash_dividend").map(|c| format!("Rs {}", js_str(c)));
            let ex_str = text(&ca, "ex_date").map(String::from).or(session.clone()).unwrap_or_default();
            ex_dividend = json!({
                "id": "ex_dividend",
                "symbol": sym,
                "question": format!("If I buy {name} today, do I get its dividend?"),
                "answer": "No, that one has passed.",
                "detail": format!(
                    "{name} ({sym}) went ex-dividend on {}. Anyone buying from that day on does not get {}. That is also why its price dropped{}: it was not bad news.",
                    fmt_day(&ex_str),
                    amount.as_ref().map(|a| format!("the {a} per share")).unwrap_or_else(|| "that dividend".into()),
                    amount.as_ref().map(|a| format!(" by about {a}")).unwrap_or_default()
                ),
                "note": if text(&ca, "cash_dividend_source") == Some("implied_from_reference_price") {
                    json!(format!("{} is worked out from the price drop; PSX has not published the exact amount yet.", amount.clone().unwrap_or_default()))
                } else { Value::Null },
            });
        }
    }
    let questions: Vec<Value> = [ex_dividend, big_payers, is_live].into_iter().filter(|v| !v.is_null()).collect();
    Ok(json!({"as_of": session, "questions": questions}))
}

// ---------------------------------------------------------------------------
// Freshness
// ---------------------------------------------------------------------------

/// Per-dataset age: stored rows plus prices, dividends, announcements and financials measured from the data itself.
pub fn get_freshness() -> R {
    memo("freshness", 30, build_freshness)
}

fn build_freshness() -> R {
    let rows = freshness_rows();
    let today = today();
    let last_session = if calendar::is_trading_day(&today) { calendar::previous_trading_day(&today) } else { calendar::previous_trading_day(&calendar::next_trading_day(&today)) };
    let age_days = |d: Option<&str>| d.and_then(|d| metrics::days_between(&today, d));
    let status = |d: Option<&str>, ok_days: i64| match age_days(d) {
        None => "unknown",
        Some(a) if a <= ok_days => "fresh",
        Some(_) => "stale",
    };
    let divs = store::all("dividends");
    let fins = store::all("financials");
    let latest_ann = latest_announcement_date();
    let mut last_bars_v: Vec<String> = Vec::new();
    for c in store::all("companies") {
        if b_of(&c, "kse100") != Some(true) {
            continue;
        }
        if let Some(b) = by_symbol("daily_prices", text(&c, "symbol").unwrap_or("")).last()
            && let Some(d) = text(b, "trade_date")
        {
            last_bars_v.push(d.to_string());
        }
    }
    last_bars_v.sort();
    let newest_bar = last_bars_v.last().cloned();
    let median_bar = if last_bars_v.is_empty() { None } else { Some(last_bars_v[last_bars_v.len() / 2].clone()) };
    let with_latest = last_bars_v.iter().filter(|d| d.as_str() >= last_session.as_str()).count();
    let max_of = |xs: &[Doc], k: &str| xs.iter().filter_map(|x| text(x, k).filter(|v| !v.is_empty())).max().map(String::from);
    let latest_div = max_of(&divs, "announced_date");
    let in60 = calendar::add_days(&today, 60);
    let upcoming = divs
        .iter()
        .filter(|d| text(d, "ex_date").or(text(d, "book_closure_from")).is_some_and(|e| !e.is_empty() && e > today.as_str() && e <= in60.as_str()))
        .count();
    let latest_fin = max_of(&fins, "retrieved_at");
    let computed: Vec<Value> = vec![
        json!({
            "dataset": "prices",
            "status": if median_bar.as_deref().is_some_and(|m| m >= last_session.as_str()) { "fresh" } else { "stale" },
            "latest_session": newest_bar,
            "median_latest_session": median_bar,
            "expected_session": last_session,
            "kse100_with_latest_bar": with_latest,
            "kse100_checked": last_bars_v.len(),
            "note": "daily bars came from PSX's EOD feed until 2026-08-28; the sessions from then to 2026-11-06 were filled from PSX's daily market summary files, and new sessions come from those files and company pages after each close. A session missing for one symbol is listed in its history_gap.",
        }),
        json!({
            "dataset": "dividends",
            "status": status(latest_div.as_deref(), 21),
            "latest_announcement": latest_div,
            "rows": divs.len(),
            "coverage_start": metrics::DIVIDEND_COVERAGE_START,
            "note": "PSX's payouts listing has been unreachable (404) since late August 2026. Since November 2026 each payout is recorded on its ex-date from PSX's XD marker, with the cash amount implied from the reference price (source psx-ex-marker); announcement and book-closure dates for those are not available. Payouts that went ex between late August and the start of that recording are missing, so trailing yields can understate.",
        }),
        json!({"dataset": "dividend_calendar", "status": status(latest_div.as_deref(), 21), "upcoming_ex_dates_60d": upcoming, "source": "dividends"}),
        json!({"dataset": "announcements", "status": status(latest_ann.as_deref(), 7), "latest_announcement": latest_ann}),
        json!({"dataset": "financials", "status": status(latest_fin.as_deref().map(|d| &d[..d.len().min(10)]), 14), "latest_retrieved_at": latest_fin, "rows": fins.len()}),
    ];
    // One row per dataset: a computed row adds to the stored row of the same name; "unknown" never hides a known status.
    let mut merged: Vec<(String, Map<String, Value>)> = Vec::new();
    for r in rows.into_iter().chain(computed) {
        let Some(obj) = r.as_object() else { continue };
        let ds = obj.get("dataset").and_then(|d| d.as_str()).unwrap_or("").to_string();
        match merged.iter_mut().find(|(n, _)| *n == ds) {
            None => merged.push((ds, obj.clone())),
            Some((_, prev)) => {
                let prev_status = prev.get("status").cloned();
                let prev_retrieved = prev.get("retrieved_at").filter(|v| !v.is_null()).cloned();
                for (k, v) in obj {
                    prev.insert(k.clone(), v.clone());
                }
                let st = if obj.get("status").and_then(|s| s.as_str()) == Some("unknown") { prev_status } else { obj.get("status").cloned() };
                if let Some(st) = st {
                    prev.insert("status".into(), st);
                }
                if let Some(rv) = prev_retrieved.or_else(|| obj.get("retrieved_at").cloned()) {
                    prev.insert("retrieved_at".into(), rv);
                }
            }
        }
    }
    Ok(json!({"data": merged.into_iter().map(|(_, m)| Value::Object(m)).collect::<Vec<_>>()}))
}

// ---------------------------------------------------------------------------
// Screener
// ---------------------------------------------------------------------------

/// Every filter and paging option of the screener (GET query string or POST body).
#[derive(Default, Debug, Clone)]
pub struct ScreenArgs {
    pub shariah: Option<bool>,
    pub dividend_yield_min: Option<f64>,
    pub daily_change_max: Option<f64>,
    pub daily_change_min: Option<f64>,
    pub drawdown_5d_min: Option<f64>,
    pub drawdown_20d_min: Option<f64>,
    pub drawdown_mode: Option<String>,
    pub pe_max: Option<f64>,
    pub pe_min: Option<f64>,
    pub market_cap_min: Option<f64>,
    pub sectors: Option<Vec<String>>,
    pub inside_kse100: Option<bool>,
    pub symbols: Option<Vec<String>>,
    pub min_value_traded: Option<f64>,
    pub exclude_ex_dividend: Option<bool>,
    pub security_type: Option<String>,
    pub limit: Option<f64>,
    pub cursor: Option<f64>,
    pub include_ineligible: Option<bool>,
    pub include_not_trading: Option<bool>,
    pub pos_52w_max: Option<f64>,
    pub beta_min: Option<f64>,
    pub beta_max: Option<f64>,
    pub sort: Option<String>,
    pub summary: Option<bool>,
    /// GET requests default drawdown_mode to "any"; POST defaults to "all".
    pub default_drawdown_mode: Option<String>,
}

fn q_num(q: &HashMap<String, String>, k: &str) -> Option<f64> {
    let raw = q.get(k)?;
    if raw.is_empty() {
        return None;
    }
    raw.trim().parse::<f64>().ok().filter(|n| n.is_finite())
}

fn q_bool(q: &HashMap<String, String>, k: &str) -> Option<bool> {
    q.get(k).map(|r| r == "true")
}

fn q_list(q: &HashMap<String, String>, k: &str) -> Option<Vec<String>> {
    let raw = q.get(k).filter(|r| !r.is_empty())?;
    Some(raw.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
}

impl ScreenArgs {
    /// From the GET query string.
    pub fn from_query(q: &HashMap<String, String>) -> ScreenArgs {
        ScreenArgs {
            shariah: q_bool(q, "shariah"),
            dividend_yield_min: q_num(q, "dividend_yield_min"),
            daily_change_max: q_num(q, "daily_change_max"),
            daily_change_min: q_num(q, "daily_change_min"),
            drawdown_5d_min: q_num(q, "drawdown_5d_min"),
            drawdown_20d_min: q_num(q, "drawdown_20d_min"),
            drawdown_mode: q.get("drawdown_mode").cloned(),
            pe_max: q_num(q, "pe_max"),
            pe_min: q_num(q, "pe_min"),
            market_cap_min: q_num(q, "market_cap_min"),
            sectors: q_list(q, "sectors"),
            inside_kse100: q_bool(q, "inside_kse100"),
            symbols: q_list(q, "symbols"),
            min_value_traded: q_num(q, "min_value_traded"),
            exclude_ex_dividend: q_bool(q, "exclude_ex_dividend"),
            security_type: q.get("security_type").cloned(),
            limit: q_num(q, "limit"),
            cursor: q_num(q, "cursor"),
            include_ineligible: q_bool(q, "include_ineligible"),
            include_not_trading: q_bool(q, "include_not_trading"),
            pos_52w_max: q_num(q, "pos_52w_max"),
            beta_min: q_num(q, "beta_min"),
            beta_max: q_num(q, "beta_max"),
            sort: q.get("sort").cloned(),
            summary: q_bool(q, "summary"),
            default_drawdown_mode: Some("any".into()),
        }
    }

    /// From a POST body (a ScreenRequest).
    pub fn from_json(b: &Value) -> ScreenArgs {
        let n = |k: &str| b.get(k).and_then(|v| v.as_f64());
        let t = |k: &str| b.get(k).and_then(|v| v.as_bool());
        let s = |k: &str| b.get(k).and_then(|v| v.as_str()).map(String::from);
        let l = |k: &str| b.get(k).and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect::<Vec<_>>());
        ScreenArgs {
            shariah: t("shariah"),
            dividend_yield_min: n("dividend_yield_min"),
            daily_change_max: n("daily_change_max"),
            daily_change_min: n("daily_change_min"),
            drawdown_5d_min: n("drawdown_5d_min"),
            drawdown_20d_min: n("drawdown_20d_min"),
            drawdown_mode: s("drawdown_mode"),
            pe_max: n("pe_max"),
            pe_min: n("pe_min"),
            market_cap_min: n("market_cap_min"),
            sectors: l("sectors"),
            inside_kse100: t("inside_kse100"),
            symbols: l("symbols"),
            min_value_traded: n("min_value_traded"),
            exclude_ex_dividend: t("exclude_ex_dividend"),
            security_type: s("security_type"),
            limit: n("limit"),
            cursor: n("cursor"),
            include_ineligible: t("include_ineligible"),
            include_not_trading: t("include_not_trading"),
            pos_52w_max: n("pos_52w_max"),
            beta_min: n("beta_min"),
            beta_max: n("beta_max"),
            sort: s("sort"),
            summary: t("summary"),
            default_drawdown_mode: None,
        }
    }
}

/// (id, field, default direction, only positive values rank)
fn parse_sort(raw: Option<&str>) -> Option<(String, &'static str, f64, bool)> {
    let lower = raw.unwrap_or("").to_lowercase();
    let mut it = lower.split(':');
    let field = it.next().unwrap_or("");
    let dir_raw = it.next();
    let (key, dir, positive): (&'static str, f64, bool) = match field {
        "value" => ("avg_value_traded_30d", -1.0, false),
        "cap" => ("market_cap", -1.0, false),
        "gain" => ("change_pct", -1.0, false),
        "loss" => ("change_pct", 1.0, false),
        "yield" => ("dividend_yield", -1.0, false),
        "pe" => ("pe", 1.0, true),
        "drawdown" => ("drawdown_20d_pct", -1.0, false),
        "price" => ("price", -1.0, false),
        _ => return None,
    };
    let dir = match dir_raw {
        Some("asc") => 1.0,
        Some("desc") => -1.0,
        _ => dir,
    };
    let id = match dir_raw {
        Some(d @ ("asc" | "desc")) => format!("{field}:{d}"),
        _ => field.to_string(),
    };
    Some((id, key, dir, positive))
}

fn sort_matches(rows: &mut [Value], key: &str, dir: f64, positive: bool) {
    let val = |r: &Value| num(r, key).filter(|v| !(positive && *v <= 0.0));
    rows.sort_by(|a, b| match (val(a), val(b)) {
        (None, None) => text(a, "symbol").unwrap_or("").cmp(text(b, "symbol").unwrap_or("")),
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (Some(_), None) => std::cmp::Ordering::Less,
        (Some(x), Some(y)) => {
            let o = x.total_cmp(&y);
            if dir < 0.0 { o.reverse() } else { o }
        }
    });
}

const PE_BANDS: [f64; 7] = [0.0, 5.0, 10.0, 15.0, 20.0, 25.0, 30.0];
const YIELD_BANDS: [f64; 7] = [0.0, 2.0, 4.0, 6.0, 8.0, 10.0, 15.0];

fn bands_of(xs: &[f64], edges: &[f64], med: Option<f64>) -> Value {
    Value::Array(
        edges
            .iter()
            .enumerate()
            .map(|(i, from)| {
                let to = edges.get(i + 1).copied();
                let inside = |x: f64| x >= *from && to.is_none_or(|t| x < t);
                json!({"from": jnum(*from), "to": on(to), "count": xs.iter().filter(|x| inside(**x)).count(), "has_median": med.is_some_and(inside)})
            })
            .collect(),
    )
}

/// Figures about the whole matched set, so no client aggregates rows itself.
fn screener_summary(rows: &[Value], sector: Option<&str>) -> Value {
    let cap_of = |r: &Value| num(r, "market_cap").map(|c| c * 1_000_000.0);
    let mut by_cap: Vec<&Value> = rows.iter().filter(|r| cap_of(r).is_some()).collect();
    by_cap.sort_by(|a, b| cap_of(b).unwrap_or(0.0).total_cmp(&cap_of(a).unwrap_or(0.0)));
    let total_cap: f64 = by_cap.iter().map(|r| cap_of(r).unwrap_or(0.0)).sum();
    let top3: Vec<&&Value> = by_cap.iter().take(3).collect();
    let sym = |r: &Value| r.get("symbol").cloned().unwrap_or(Value::Null);

    let moved: Vec<f64> = rows.iter().filter_map(|r| num(r, "change_pct")).collect();
    let up = moved.iter().filter(|c| **c > 0.0).count();
    let down = moved.iter().filter(|c| **c < 0.0).count();
    let pes: Vec<f64> = rows.iter().filter_map(|r| num(r, "pe")).filter(|x| *x > 0.0).collect();
    let ylds: Vec<f64> = rows.iter().filter_map(|r| num(r, "dividend_yield")).filter(|x| *x > 0.0).collect();
    let mut vals: Vec<f64> = rows.iter().map(|r| num(r, "avg_value_traded_30d").unwrap_or(0.0)).collect();
    vals.sort_by(|a, b| b.total_cmp(a));
    let total_val: f64 = vals.iter().sum();

    // Each sector present, with its largest names.
    let mut sectors: Vec<(String, Option<Value>, usize, Vec<Value>)> = Vec::new();
    let ordered: Vec<&Value> = by_cap.iter().copied().chain(rows.iter().filter(|r| cap_of(r).is_none())).collect();
    for r in ordered {
        let Some(s) = text(r, "sector").filter(|s| !s.is_empty()) else { continue };
        let pos = match sectors.iter().position(|x| x.0 == s) {
            Some(p) => p,
            None => {
                sectors.push((s.to_string(), r.get("sector_id").cloned(), 0, Vec::new()));
                sectors.len() - 1
            }
        };
        sectors[pos].2 += 1;
        if cap_of(r).is_some() && sectors[pos].3.len() < 8 {
            sectors[pos].3.push(sym(r));
        }
    }
    sectors.sort_by(|a, b| a.0.cmp(&b.0));
    let pe_median = median(&pes);
    let yield_median = median(&ylds);
    let by_sector_yield = {
        let mut m: Vec<(String, Vec<f64>)> = Vec::new();
        for r in rows {
            if let (Some(s), Some(y)) = (text(r, "sector").filter(|s| !s.is_empty()), num(r, "dividend_yield").filter(|y| *y > 0.0)) {
                match m.iter_mut().find(|(n, _)| n == s) {
                    Some((_, v)) => v.push(y),
                    None => m.push((s.to_string(), vec![y])),
                }
            }
        }
        let mut v: Vec<(String, f64, usize)> = m.into_iter().filter(|(_, v)| v.len() >= 3).map(|(s, v)| (s, round2_js(median(&v).unwrap_or(0.0)), v.len())).collect();
        v.sort_by(|a, b| b.1.total_cmp(&a.1));
        v.truncate(14);
        v.into_iter().map(|(s, m, p)| json!({"sector": s, "median": jnum(m), "payers": p})).collect::<Vec<_>>()
    };
    let liquid = |r: &&Value| num(r, "avg_value_traded_30d").unwrap_or(0.0) >= 1_000_000.0;
    let mut highest: Vec<&Value> = rows.iter().filter(|r| num(r, "dividend_yield").is_some_and(|y| y > 0.0)).filter(liquid).collect();
    highest.sort_by(|a, b| num(b, "dividend_yield").unwrap_or(0.0).total_cmp(&num(a, "dividend_yield").unwrap_or(0.0)));
    let mut cheapest: Vec<&Value> = rows.iter().filter(|r| num(r, "pe").is_some_and(|p| p > 0.0)).filter(liquid).collect();
    cheapest.sort_by(|a, b| num(a, "pe").unwrap_or(0.0).total_cmp(&num(b, "pe").unwrap_or(0.0)));
    let top_n: Vec<Value> = [30usize, 80]
        .iter()
        .map(|n| {
            let in_top: f64 = by_cap.iter().take(*n).map(|r| cap_of(r).unwrap_or(0.0)).sum();
            json!({
                "n": n,
                "shown": (*n).min(by_cap.len()),
                "share_pct": if total_cap != 0.0 { r2o(Some(in_top / total_cap * 100.0)) } else { Value::Null },
                "rest_count": by_cap.len().saturating_sub(*n),
                "rest_total": jnum(total_cap - in_top),
            })
        })
        .collect();
    json!({
        "count": rows.len(),
        "market_cap": {
            "total": jnum(total_cap),
            "shares_with_cap": by_cap.len(),
            "top3": top3.iter().map(|r| sym(r)).collect::<Vec<_>>(),
            "top3_share_pct": if total_cap != 0.0 { r2o(Some(top3.iter().map(|r| cap_of(r).unwrap_or(0.0)).sum::<f64>() / total_cap * 100.0)) } else { Value::Null },
            "top_n": top_n,
        },
        "breadth": {"up": up, "down": down, "unchanged": moved.len() - up - down, "with_change": moved.len()},
        "pe": {
            "median": r2o(pe_median),
            "with_positive_earnings": pes.len(),
            "under_10": pes.iter().filter(|x| **x < 10.0).count(),
            "bands": bands_of(&pes, &PE_BANDS, pe_median),
        },
        "dividend_yield": {
            "median": r2o(yield_median),
            "payers": ylds.len(),
            "paying_pct": if rows.is_empty() { 0 } else { js_round(ylds.len() as f64 / rows.len() as f64 * 100.0) as i64 },
            "bands": bands_of(&ylds, &YIELD_BANDS, yield_median),
            "by_sector": by_sector_yield,
            "highest_liquid": highest.iter().take(15).map(|r| json!({
                "symbol": sym(r), "name": nn(r, "name"), "sector": nn(r, "sector"), "dividend_yield": r.get("dividend_yield"),
                "price": nn(r, "price"), "trailing_12m_dps": nn(r, "trailing_12m_dps"),
            })).collect::<Vec<_>>(),
        },
        "value_traded": {
            "total_per_day": jnum(total_val),
            "top10_share_pct": if total_val != 0.0 { r2o(Some(vals.iter().take(10).sum::<f64>() / total_val * 100.0)) } else { Value::Null },
        },
        "cheapest_pe": cheapest.iter().take(15).map(|r| json!({"symbol": sym(r), "sector": nn(r, "sector"), "pe": r.get("pe")})).collect::<Vec<_>>(),
        "largest": by_cap.iter().take(12).map(|r| sym(r)).collect::<Vec<_>>(),
        "sectors": sectors.iter().map(|(n, id, c, l)| json!({"name": n, "id": id.clone().unwrap_or(Value::Null), "count": c, "largest": l})).collect::<Vec<_>>(),
        "compare_symbols": if sector.is_some() { Value::Array(by_cap.iter().take(8).map(|r| sym(r)).collect()) } else { Value::Null },
    })
}

/// The screener: filter the latest snapshot, sort, page, and optionally summarise the whole matched set.
pub fn screener(args: &ScreenArgs) -> R {
    let mut stats = store::all("screener_stats");
    stats.sort_by(|a, b| text(a, "symbol").unwrap_or("").cmp(text(b, "symbol").unwrap_or("")));
    let mut sector_pe: HashMap<String, f64> = HashMap::new();
    for s in store::all("sector_stats") {
        if let (Some(id), Some(v)) = (text(&s, "sector_id"), s.get("stats").and_then(|st| num(st, "median_pe"))) {
            sector_pe.insert(id.to_string(), v);
        }
    }
    let companies = store::all("companies");
    let kmi_loaded = companies.iter().any(|c| c.get("index_memberships").and_then(|m| m.as_array()).is_some_and(|m| m.iter().any(|x| x.as_str() == Some("KMIALLSHR"))));
    struct Meta {
        listing_status: Value,
        instrument_kind: Value,
        eligible: Option<bool>,
        kse100: Option<bool>,
        shariah: Option<bool>,
    }
    let mut meta: HashMap<String, Meta> = HashMap::new();
    for c in &companies {
        let Some(sym) = text(c, "symbol") else { continue };
        let kmi = c.get("index_memberships").and_then(|m| m.as_array()).is_some_and(|m| m.iter().any(|x| x.as_str() == Some("KMIALLSHR")));
        meta.insert(sym.to_string(), Meta {
            listing_status: nn(c, "listing_status"),
            instrument_kind: nn(c, "instrument_kind"),
            eligible: b_of(c, "eligible"),
            kse100: b_of(c, "kse100"),
            shariah: if kmi_loaded { Some(kmi) } else { None },
        });
    }
    let today = today();
    let through = dividend_records_through();
    let mut hidden_not_trading = 0usize;
    let mode = args.drawdown_mode.clone().or(args.default_drawdown_mode.clone()).unwrap_or_else(|| "all".into()).to_lowercase();
    let wanted: Option<HashSet<String>> = args.symbols.as_ref().filter(|s| !s.is_empty()).map(|s| s.iter().map(|x| x.trim().to_uppercase()).filter(|x| !x.is_empty()).collect());
    let want_type = args.security_type.as_deref().map(|t| t.trim().to_lowercase());
    let want_sectors: Option<Vec<String>> = args.sectors.as_ref().filter(|s| !s.is_empty()).map(|s| s.iter().map(|x| x.trim().to_lowercase()).collect());
    let mut matches: Vec<Value> = Vec::new();
    for s in &stats {
        let sym = text(s, "symbol").unwrap_or("");
        if let Some(w) = &wanted
            && !w.contains(&sym.to_uppercase())
        {
            continue;
        }
        let m = meta.get(sym);
        if args.include_ineligible != Some(true) && m.and_then(|m| m.eligible) == Some(false) {
            continue;
        }
        let q_ts = store::get("quotes", sym).and_then(|q| text(&q, "timestamp").map(String::from));
        let ts = metrics::trading_status(q_ts.as_deref(), &today);
        let not_trading = ts.trading_status == "not_trading";
        if not_trading && wanted.is_none() && args.include_not_trading != Some(true) {
            hidden_not_trading += 1;
            continue;
        }
        let day_change = if not_trading { None } else { num(s, "daily_change_pct") };
        if let Some(want) = args.inside_kse100 {
            let k = m.and_then(|m| m.kse100).or(b_of(s, "inside_kse100"));
            if k != Some(want) {
                continue;
            }
        }
        if args.shariah == Some(true) && m.and_then(|m| m.shariah) != Some(true) {
            continue;
        }
        if let Some(want) = &want_sectors {
            let sid = text(s, "sector_id").unwrap_or("").to_lowercase();
            let sname = text(s, "sector").unwrap_or("").to_lowercase();
            if sid.is_empty() || !want.iter().any(|w| *w == sid || *w == sname) {
                continue;
            }
        }
        if let Some(min) = args.dividend_yield_min
            && num(s, "dividend_yield").unwrap_or(f64::NEG_INFINITY) < min
        {
            continue;
        }
        if let Some(max) = args.daily_change_max
            && day_change.unwrap_or(f64::INFINITY) > max
        {
            continue;
        }
        if let Some(min) = args.daily_change_min
            && day_change.unwrap_or(f64::NEG_INFINITY) < min
        {
            continue;
        }
        let hit5 = args.drawdown_5d_min.is_some_and(|d| num(s, "drawdown_5d_pct").is_some_and(|x| x <= -d));
        let hit20 = args.drawdown_20d_min.is_some_and(|d| num(s, "drawdown_20d_pct").is_some_and(|x| x <= -d));
        match (args.drawdown_5d_min.is_some(), args.drawdown_20d_min.is_some()) {
            (true, true) => {
                if !(if mode == "any" { hit5 || hit20 } else { hit5 && hit20 }) {
                    continue;
                }
            }
            (true, false) => {
                if !hit5 {
                    continue;
                }
            }
            (false, true) => {
                if !hit20 {
                    continue;
                }
            }
            _ => {}
        }
        if let Some(min) = args.pe_min
            && num(s, "pe").unwrap_or(f64::NEG_INFINITY) < min
        {
            continue;
        }
        if let Some(max) = args.pe_max
            && num(s, "pe").unwrap_or(f64::INFINITY) > max
        {
            continue;
        }
        if let Some(min) = args.market_cap_min {
            let min_rs = if min < 1_000_000.0 { min * 1_000_000.0 } else { min };
            if num(s, "market_cap").unwrap_or(f64::NEG_INFINITY) * 1_000_000.0 < min_rs {
                continue;
            }
        }
        if let Some(min) = args.min_value_traded
            && num(s, "avg_value_traded_30d").unwrap_or(f64::NEG_INFINITY) < min
        {
            continue;
        }
        if args.exclude_ex_dividend == Some(true) && b_of(s, "ex_dividend") == Some(true) {
            continue;
        }
        if let Some(t) = want_type.as_deref().filter(|t| !t.is_empty() && *t != "any")
            && let Some(kind) = m.map(|m| &m.instrument_kind).filter(|k| !k.is_null())
            && kind.as_str().map(|k| k.to_lowercase()).unwrap_or_else(|| kind.to_string().to_lowercase()) != t
        {
            continue;
        }
        let pos52 = match (num(s, "price"), num(s, "high_52"), num(s, "low_52")) {
            (Some(p), Some(h), Some(l)) if h > l => Some(js_round((p - l) / (h - l) * 1000.0) / 10.0),
            _ => None,
        };
        if let Some(max) = args.pos_52w_max
            && pos52.is_none_or(|p| p > max)
        {
            continue;
        }
        let beta = num(s, "beta_1y");
        if let Some(min) = args.beta_min
            && beta.is_none_or(|b| b < min)
        {
            continue;
        }
        if let Some(max) = args.beta_max
            && beta.is_none_or(|b| b > max)
        {
            continue;
        }
        let dy = num(s, "dividend_yield");
        let pe = num(s, "pe");
        let flags: Vec<String> = explain::value_flags(dy, pe).iter().map(|f| f.to_string()).collect();
        let pe_st = metrics::pe_status(pe, num(s, "eps_ttm"));
        let mut o = Map::new();
        cp(&mut o, s, "symbol");
        cp(&mut o, s, "name");
        put(&mut o, "sector", text(s, "sector").filter(|x| !x.is_empty()).map(|x| json!(x)).unwrap_or(Value::Null));
        put(&mut o, "sector_id", match text(s, "sector_id") {
            Some(id) if !id.is_empty() && id != "unknown" => json!(id),
            _ => Value::Null,
        });
        cp(&mut o, s, "inside_kse100");
        put(&mut o, "shariah_compliant", m.and_then(|m| m.shariah).map(|b| json!(b)).unwrap_or(Value::Null));
        put(&mut o, "listing_status", m.map(|m| m.listing_status.clone()).unwrap_or(Value::Null));
        put(&mut o, "instrument_kind", m.map(|m| m.instrument_kind.clone()).unwrap_or(Value::Null));
        put(&mut o, "pos_52w_pct", on(pos52));
        cp(&mut o, s, "high_52");
        cp(&mut o, s, "low_52");
        cp(&mut o, s, "price");
        put(&mut o, "previous_close", nn(s, "previous_close"));
        put(&mut o, "change_pct", on(day_change));
        put(&mut o, "daily_change_pct", on(day_change));
        put(&mut o, "trading_status", json!(ts.trading_status));
        put(&mut o, "last_traded", json!(ts.last_traded));
        put(&mut o, "days_since_trade", json!(ts.days_since_trade));
        for k in ["high_5d", "drawdown_5d_pct", "high_20d", "drawdown_20d_pct", "dividend_yield"] {
            cp(&mut o, s, k);
        }
        put(&mut o, "trailing_12m_dps", on(num(s, "trailing_dps")));
        put(&mut o, "dividend_status", json!(if num(s, "trailing_dps").is_some_and(|d| d > 0.0) { "paid_last_12m" } else { "none_on_record" }));
        cp(&mut o, s, "pe_ttm");
        cp(&mut o, s, "pe");
        put(&mut o, "pe_status", json!(pe_st));
        put(&mut o, "why", json!(explain::why_row(dy, pe, Some(pe_st), pos52, &flags)));
        put(&mut o, "flags", json!(flags));
        put(&mut o, "eps_ttm", nn(s, "eps_ttm"));
        cp(&mut o, s, "market_cap");
        put(&mut o, "market_cap_rs", on(num(s, "market_cap").map(|c| c * 1_000_000.0)));
        cp(&mut o, s, "avg_volume_30d");
        cp(&mut o, s, "avg_value_traded_30d");
        put(&mut o, "beta_1y", nn(s, "beta_1y"));
        put(&mut o, "beta_r2", nn(s, "beta_r2"));
        cp(&mut o, s, "ex_dividend");
        let disc = num(s, "pe_discount_to_sector").or_else(|| {
            let med = text(s, "sector_id").and_then(|id| sector_pe.get(id)).copied();
            match (pe, med) {
                (Some(p), Some(md)) if p > 0.0 && md > 0.0 => Some(js_round((p / md - 1.0) * 1000.0) / 10.0),
                _ => None,
            }
        });
        put(&mut o, "pe_discount_to_sector", on(disc));
        put(&mut o, "pe_vs_sector_pct", on(disc.map(|v| js_round(v * 10.0) / 10.0)));
        put(&mut o, "pe_vs_sector", match disc {
            None => Value::Null,
            Some(v) if v > 0.0 => json!(format!("{}% more expensive than its sector", js_round(v) as i64)),
            Some(v) if v < 0.0 => json!(format!("{}% cheaper than its sector", js_round(-v) as i64)),
            Some(_) => json!("in line with its sector"),
        });
        matches.push(Value::Object(o));
    }
    let sort_key = parse_sort(args.sort.as_deref());
    if let Some((_, key, dir, pos)) = &sort_key {
        sort_matches(&mut matches, key, *dir, *pos);
    }
    let total = matches.len();
    let cursor = js_round(args.cursor.unwrap_or(0.0)).max(0.0) as usize;
    let limit = clamp_round(args.limit, 100.0, 1.0, 500.0) as usize;
    let next = if cursor + limit < total { Value::String((cursor + limit).to_string()) } else { Value::Null };
    let page: Vec<Value> = matches.iter().skip(cursor).take(limit).cloned().collect();
    let mut m = Map::new();
    put(&mut m, "match_count", json!(page.len()));
    put(&mut m, "total", json!(total));
    put(&mut m, "next_cursor", next);
    put(&mut m, "matches", Value::Array(page));
    put(&mut m, "universe_size", json!(stats.len()));
    put(&mut m, "not_trading_hidden", json!(hidden_not_trading));
    put(&mut m, "dividend_records_through", json!(through));
    put(&mut m, "sort", sort_key.as_ref().map(|k| json!(k.0)).unwrap_or(Value::Null));
    if args.summary == Some(true) {
        let one = args.sectors.as_ref().filter(|s| s.len() == 1).map(|s| s[0].as_str());
        put(&mut m, "summary", screener_summary(&matches, one));
    }
    put(&mut m, "notes", json!([
        format!("Stocks with no trade in the last {} days (suspended, defaulted, delisted) are left out; include_not_trading=true returns them with trading_status \"not_trading\" and last_traded.", metrics::NOT_TRADING_AFTER_DAYS),
        format!("dividend_status \"none_on_record\" means no cash dividend in our records for the last 12 months; the records end {} (PSX's payouts listing has been unreachable since).", through.as_deref().unwrap_or("unknown")),
        "pe_status \"loss\" means trailing earnings are negative, so a P/E does not apply.",
    ]));
    Ok(Value::Object(m))
}

/// The ready-made screens, each with the query string that finds it.
pub fn screener_presets() -> R {
    Ok(json!({"data": render::PRESETS}))
}

// ---------------------------------------------------------------------------
// multi.ts: research packets for one symbol or many
// ---------------------------------------------------------------------------

const SECTIONS: [&str; 7] = ["company", "quote", "ratios", "screener", "dividends", "financials", "announcements"];

fn dividend_kind(t: Option<&str>) -> &'static str {
    match t.unwrap_or("").to_lowercase().as_str() {
        "special" => "special_cash",
        "bonus" => "bonus",
        "right" => "right",
        _ => "ordinary_cash",
    }
}

fn packet_for(symbol: &str, sections: &[String], ann_limit: usize) -> Option<Value> {
    let company = company_of(symbol)?;
    let has = |s: &str| sections.iter().any(|x| x == s);
    let mut p = Map::new();
    put(&mut p, "symbol", json!(symbol));
    put(&mut p, "generated_at", json!(iso_now()));
    let quote_doc = store::get("quotes", symbol);
    let qd = quote_doc.as_deref();

    if has("company") {
        let mut c = Map::new();
        cp(&mut c, &company, "symbol");
        cp(&mut c, &company, "name");
        cp_as(&mut c, "sector", &company, "sector_name");
        cp(&mut c, &company, "sector_id");
        cp_as(&mut c, "inside_kse100", &company, "kse100");
        cp(&mut c, &company, "kse100");
        put(&mut c, "index_memberships", company.get("index_memberships").filter(|v| !v.is_null()).cloned().unwrap_or(json!([])));
        for k in ["listing_status", "listing_date", "market_classification", "shares_outstanding", "free_float", "paid_up_capital"] {
            cp(&mut c, &company, k);
        }
        put(&mut c, "par_value", company.get("par_value").filter(|v| !v.is_null()).cloned().unwrap_or(json!(10)));
        for k in ["website", "description", "fiscal_year_end", "retrieved_at"] {
            cp(&mut c, &company, k);
        }
        put(&mut p, "company", Value::Object(c));
    }

    let mut w_low = qd.and_then(|q| num(q, "low_52"));
    let mut w_high = qd.and_then(|q| num(q, "high_52"));
    let mut recent: Vec<Doc> = Vec::new();
    if has("quote") || has("screener") {
        recent = last_bars(symbol, 260);
        if !recent.is_empty() {
            let cutoff = (chrono::Utc::now() - chrono::Duration::days(365)).format("%Y-%m-%d").to_string();
            let yr: Vec<&Doc> = recent.iter().filter(|b| text(b, "trade_date").is_some_and(|d| d >= cutoff.as_str())).collect();
            let src: Vec<&Doc> = if yr.is_empty() { recent.iter().collect() } else { yr };
            let lo = src.iter().filter_map(|b| num(b, "close")).fold(f64::INFINITY, f64::min);
            let hi = src.iter().filter_map(|b| num(b, "high").or(num(b, "close"))).fold(f64::NEG_INFINITY, f64::max);
            if w_low.is_none_or(|l| l > hi * 1.5) {
                w_low = Some(lo);
            }
            if w_high.is_none_or(|h| h < lo * 0.5) {
                w_high = Some(hi);
            }
        }
    }
    if has("quote") {
        put(&mut p, "quote", match qd {
            None => Value::Null,
            Some(q) => {
                let mut v = q.clone();
                v["low_52"] = on(w_low);
                v["high_52"] = on(w_high);
                let mut j = render::quote_json(&v);
                j["price_history_days"] = json!(recent.len());
                j
            }
        });
    }
    if has("screener") {
        put(&mut p, "screener", match store::get("screener_stats", symbol) {
            None => Value::Null,
            Some(s) => {
                let mut o = Map::new();
                put(&mut o, "symbol", json!(symbol));
                for k in ["name", "sector", "sector_id", "price", "daily_change_pct", "dividend_yield", "drawdown_5d_pct", "drawdown_20d_pct", "high_5d", "high_20d", "high_52", "low_52", "pe", "pe_discount_to_sector", "avg_volume_30d", "avg_value_traded_30d", "market_cap", "inside_kse100", "ex_dividend", "computed_at"] {
                    cp(&mut o, &s, k);
                }
                Value::Object(o)
            }
        });
    }
    let divs = by_symbol("dividends", symbol);
    let fins = by_symbol("financials", symbol);
    if has("ratios") {
        let mini = qd.map(|q| json!({"price": q.get("price"), "pe": q.get("pe"), "timestamp": q.get("timestamp")}));
        put(&mut p, "ratios", ratios_value(&company, mini.as_ref(), &divs, &fins));
    }
    if has("dividends") {
        let as_of = qd.and_then(|q| text(q, "timestamp")).filter(|t| !t.is_empty()).map(date10).unwrap_or_else(|| chrono::Utc::now().format("%Y-%m-%d").to_string());
        let trailing = metrics::trailing_dps(&divs, &as_of);
        let y_raw = metrics::dividend_yield(qd.and_then(|q| num(q, "price")), trailing);
        let (avg, growth, consistency, covered) = metrics::five_year_dps_stats(&divs, &as_of);
        let mut sorted: Vec<&Doc> = divs.iter().collect();
        sorted.sort_by(|a, b| text(b, "announced_date").unwrap_or("").cmp(text(a, "announced_date").unwrap_or("")));
        let history: Vec<Value> = sorted
            .iter()
            .map(|d| {
                let mut o = Map::new();
                put(&mut o, "fiscal_year", nn(d, "fiscal_year"));
                put(&mut o, "period", nn(d, "period"));
                put(&mut o, "type", json!(dividend_kind(text(d, "dividend_type"))));
                cp(&mut o, d, "dps");
                cp(&mut o, d, "percent");
                cp(&mut o, d, "announced_date");
                put(&mut o, "ex_date", d.get("ex_date").filter(|v| !v.is_null()).or(d.get("book_closure_from")).cloned().unwrap_or(Value::Null));
                put(&mut o, "book_closure_from", nn(d, "book_closure_from"));
                put(&mut o, "book_closure_to", nn(d, "book_closure_to"));
                put(&mut o, "is_special", json!(text(d, "dividend_type").unwrap_or("").eq_ignore_ascii_case("special")));
                put(&mut o, "raw", nn(d, "raw"));
                Value::Object(o)
            })
            .collect();
        let fy = metrics::five_year_history(&divs);
        put(&mut p, "dividends", json!({
            "trailing_dps": on(trailing),
            "trailing_yield_pct": on(y_raw.map(|y| js_round(y * 10000.0) / 100.0)),
            "five_year_average_dps": on(avg),
            "five_year_dividend_growth": on(growth),
            "five_year_dividend_consistency": on(consistency),
            "five_year": {
                "years_paid": fy.iter().filter(|y| y.total_dps > 0.0).count(),
                "years_covered": covered,
                "cagr_pct": on(growth.map(|g| js_round(g * 10000.0) / 100.0)),
                "years_paid_in_window": on(consistency.map(|c| js_round(c * covered as f64))),
                "data_coverage_start": metrics::DIVIDEND_COVERAGE_START,
            },
            "five_year_history": serde_json::to_value(&fy).unwrap_or(Value::Null),
            "history_count": history.len(),
            "history": history.iter().take(24).cloned().collect::<Vec<_>>(),
        }));
    }
    if has("financials") {
        let mut sorted: Vec<&Doc> = fins.iter().collect();
        sorted.sort_by(|a, b| text(b, "period_label").unwrap_or("").cmp(text(a, "period_label").unwrap_or("")));
        let rows: Vec<Value> = sorted
            .iter()
            .take(8)
            .map(|f| {
                let mut o = Map::new();
                for k in ["statement_type", "period_label", "period_type"] {
                    cp(&mut o, f, k);
                }
                put(&mut o, "period_end", nn(f, "period_end"));
                for k in ["revenue", "net_profit", "eps"] {
                    cp(&mut o, f, k);
                }
                for k in ["equity", "debt", "cash", "assets", "operating_cash_flow", "capex", "free_cash_flow"] {
                    put(&mut o, k, nn(f, k));
                }
                Value::Object(o)
            })
            .collect();
        put(&mut p, "financials", json!({"count": fins.len(), "recent": rows}));
    }
    if has("announcements") {
        put(&mut p, "announcements", Value::Array(recent_announcements(symbol, ann_limit).iter().map(|a| json!({
            "date": a.get("announcement_date"), "title": a.get("title"), "category": nn(a, "category"),
            "document_url": nn(a, "doc_url"), "source_url": nn(a, "source_url"),
        })).collect()));
    }
    Some(Value::Object(p))
}

/// Newest first.
fn recent_announcements(symbol: &str, n: usize) -> Vec<Doc> {
    let mut a: Vec<Doc> = store::prefix_ordered("announcements", &format!("{symbol}|")).into_iter().filter(|x| text(x, "symbol") == Some(symbol)).collect();
    a.sort_by(|x, y| text(x, "announcement_date").unwrap_or("").cmp(text(y, "announcement_date").unwrap_or("")));
    a.reverse();
    a.truncate(n);
    a
}

fn sections_of(s: Option<&[String]>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    match s.filter(|s| !s.is_empty()) {
        Some(s) => {
            for x in s {
                if !out.contains(x) {
                    out.push(x.clone());
                }
            }
        }
        None => out = SECTIONS.iter().map(|s| s.to_string()).collect(),
    }
    out
}

fn ann_limit_of(l: Option<f64>) -> usize {
    l.unwrap_or(20.0).min(100.0).max(0.0) as usize
}

/// GET /v1/research/{symbol}: the full packet for one symbol.
pub fn multi_research(symbol: &str, sections: Option<&[String]>, announcements_limit: Option<f64>) -> R {
    let Some(sym) = render::normalize_symbol(symbol) else { return Err(fail(C::InvalidSymbol, &format!("invalid symbol {symbol}"), Some(symbol))) };
    packet_for(&sym, &sections_of(sections), ann_limit_of(announcements_limit)).ok_or_else(|| fail(C::DataNotFound, &format!("company {sym} not found"), Some(&sym)))
}

/// POST /v1/multi: packets for up to 25 symbols.
pub fn multi(symbols: &[String], sections: Option<&[String]>, announcements_limit: Option<f64>) -> R {
    if symbols.is_empty() {
        return Err(fail(C::InvalidRequest, "pass symbols=[...", None));
    }
    if symbols.len() > 25 {
        return Err(fail(C::InvalidRequest, "at most 25 symbols per multi request", None));
    }
    let secs = sections_of(sections);
    let lim = ann_limit_of(announcements_limit);
    let mut data = Map::new();
    let mut missing: Vec<String> = Vec::new();
    for raw in symbols {
        let Some(sym) = render::normalize_symbol(raw) else {
            missing.push(raw.clone());
            continue;
        };
        match packet_for(&sym, &secs, lim) {
            Some(p) => {
                data.insert(sym, p);
            }
            None => missing.push(sym),
        }
    }
    Ok(json!({"requested": symbols.len(), "returned": data.len(), "missing": missing, "sections": secs, "data": Value::Object(data)}))
}

// ---------------------------------------------------------------------------
// tools.ts: catalog, technicals, sources, analytics, freshness, research
// ---------------------------------------------------------------------------

/// GET /v1/ai/tools.
pub fn tools_catalog() -> R {
    let t = |name: &str, method: &str, path: &str, perm: &str| json!({"name": name, "method": method, "path": path, "permissions": [perm]});
    let mut v = vec![
        t("get_market_status", "GET", "/v1/market/status", "market:read"),
        t("get_market_snapshot", "GET", "/v1/market/snapshot", "market:read"),
        t("get_quote", "GET", "/v1/quotes/{symbol}", "market:read"),
        t("get_price_history", "GET", "/v1/prices/{symbol}", "market:read"),
        t("get_bulk_prices", "GET", "/v1/prices?symbols=", "market:read"),
        t("get_company", "GET", "/v1/companies/{symbol}", "company:read"),
        t("get_company_financials", "GET", "/v1/financials/{symbol}", "company:read"),
        t("get_company_dividends", "GET", "/v1/dividends/{symbol}", "company:read"),
        t("estimate_dividend_income", "GET", "/v1/calc/dividend-income?symbol=&amount=", "company:read"),
        t("get_company_announcements", "GET", "/v1/announcements/{symbol}", "company:read"),
        t("get_sector", "GET", "/v1/sectors/{id}", "market:read"),
        t("get_sector_peers", "GET", "/v1/sectors/{id}/peers", "market:read"),
        t("get_sector_valuation", "GET", "/v1/sectors/{id}/valuation", "market:read"),
        t("screen_stocks", "GET", "/v1/screener", "market:read"),
        json!({"name": "compare_stocks", "method": "GET", "path": "/v1/compare?symbols=ABL,MEBL", "permissions": ["company:read"],
            "description": "Compare companies on valuation, profitability, performance, income and risk. Returns per-symbol `metrics` and four years of annuals. With exactly two symbols it also returns `head_to_head`: every measure scored with a band label and a winner, plus the totals. `metric_definitions` explains each measure and which direction is better."}),
        t("get_stock_analytics", "GET", "/v1/stocks/{symbol}/analytics", "company:read"),
        t("get_stock_technicals", "GET", "/v1/stocks/{symbol}/technicals", "company:read"),
        t("research_stock", "GET", "/v1/stocks/{symbol}/research", "company:read"),
        t("get_stock_freshness", "GET", "/v1/stocks/{symbol}/freshness", "company:read"),
        t("get_data_sources", "GET", "/v1/ai/sources/{symbol}", "company:read"),
        t("research_stock_alias", "GET", "/v1/ai/research/{symbol}", "company:read"),
        t("get_my_portfolio", "GET", "/v1/me/portfolio", "portfolio:read"),
        t("get_my_holdings", "GET", "/v1/me/holdings", "portfolio:read"),
        t("get_my_dividends", "GET", "/v1/me/dividends", "portfolio:read"),
        t("get_my_allocation", "GET", "/v1/me/allocation", "portfolio:read"),
        t("analyze_my_portfolio", "GET", "/v1/me/analyze", "portfolio:read"),
        t("list_my_portfolios", "GET", "/v1/me/portfolios", "portfolio:read"),
        t("create_my_portfolio", "POST", "/v1/me/portfolios", "portfolio:write"),
        t("rename_my_portfolio", "PATCH", "/v1/me/portfolios/{id}", "portfolio:write"),
        t("delete_my_portfolio", "DELETE", "/v1/me/portfolios/{id}", "portfolio:write"),
        t("add_my_transaction", "POST", "/v1/me/transactions", "portfolio:write"),
        t("edit_my_transaction", "PATCH", "/v1/me/transactions/{id}", "portfolio:write"),
        t("add_my_transactions_bulk", "POST", "/v1/me/transactions/bulk", "portfolio:write"),
        t("delete_my_transaction", "DELETE", "/v1/me/transactions/{id}", "portfolio:write"),
    ];
    v.shrink_to_fit();
    Ok(json!({"tools": v}))
}

fn sym_and_company(symbol: &str) -> Result<(String, Doc), (u16, Value)> {
    let Some(sym) = render::normalize_symbol(symbol) else { return Err(fail(C::InvalidSymbol, &format!("invalid symbol {symbol}"), Some(symbol))) };
    match company_of(&sym) {
        Some(c) => Ok((sym, c)),
        None => Err(fail(C::DataNotFound, &format!("company {sym} not found"), Some(&sym))),
    }
}

fn tech_quote(q: &Value) -> technicals::TechnicalsQuote {
    technicals::TechnicalsQuote { price: num(q, "price"), timestamp: text(q, "timestamp").map(String::from), delayed: true }
}

/// Marks a stale history in a technical pack, as the research and technicals endpoints both do.
fn apply_gap(pack: &mut Value, gap: &metrics::HistoryGap) {
    pack["history_gap"] = serde_json::to_value(gap).unwrap_or(Value::Null);
    if gap.stale {
        pack["insufficient_history"] = json!(true);
        let mut s = pack.get("summary").and_then(|s| s.as_object()).cloned().unwrap_or_default();
        s.insert("trend".into(), json!("unknown"));
        s.insert("momentum".into(), json!("unknown"));
        s.insert("warning".into(), json!(gap.note));
        pack["summary"] = Value::Object(s);
    }
}

/// GET /v1/stocks/{symbol}/technicals.
pub fn technicals_query(symbol: &str) -> R {
    let (sym, _c) = sym_and_company(symbol)?;
    let quote = quote_with_status(&sym);
    let prices = last_bars(&sym, 320);
    let status = quote.as_ref().and_then(|q| text(q, "data_status")).unwrap_or("unverified").to_string();
    let tq = quote.as_ref().map(tech_quote);
    let mut pack = technicals::compute(&prices, tq.as_ref(), &status, now_ms());
    let gap = metrics::history_gap(&prices, quote.as_ref().and_then(|q| text(q, "timestamp")));
    apply_gap(&mut pack, &gap);
    if let Some(q) = &quote
        && let (Some(hi), Some(lo)) = (num(q, "high_52"), num(q, "low_52"))
        && pack.pointer("/price_levels/week_52").is_some_and(|w| !w.is_null())
    {
        let px = pack.pointer("/price_levels/current").and_then(|v| v.as_f64());
        let dist = |base: f64| match px {
            Some(p) if base > 0.0 => on(Some(js_round((p / base - 1.0) * 10000.0) / 100.0)),
            _ => Value::Null,
        };
        pack["price_levels"]["week_52"] = json!({"high": jnum(hi), "low": jnum(lo), "distance_from_high_pct": dist(hi), "distance_from_low_pct": dist(lo), "source": "psx_quote"});
    }
    Ok(json!({
        "data": pack,
        "metadata": {"symbol": sym, "source": "computed", "timezone": "Asia/Karachi", "status": status, "methodology": technicals::METHODOLOGY},
    }))
}

/// GET /v1/ai/sources/{symbol}.
pub fn sources(symbol: &str) -> R {
    let (sym, company) = sym_and_company(symbol)?;
    let quote = store::get("quotes", &sym);
    let fins = by_symbol("financials", &sym);
    let mut out: Vec<Value> = vec![json!({"type": "company_profile", "source": company.get("source"), "source_url": nn(&company, "source_url"), "retrieved_at": company.get("retrieved_at")})];
    if let Some(q) = &quote {
        out.push(json!({
            "type": "market_data", "source": q.get("source"), "retrieved_at": q.get("retrieved_at"), "source_timestamp": q.get("timestamp"),
            "status": render::classify_data_status(text(q, "retrieved_at").unwrap_or(""), now_ms(), true),
        }));
    }
    for f in fins.iter().take(4) {
        out.push(json!({"type": "financial_statement", "period": f.get("period_label"), "period_end": nn(f, "period_end"), "source": f.get("source"), "source_url": nn(f, "source_url"), "retrieved_at": nn(f, "retrieved_at")}));
    }
    Ok(json!({"data": {"symbol": sym, "sources": out}, "metadata": {"retrieved_at": iso_now()}}))
}

/// GET /v1/stocks/{symbol}/analytics.
pub fn analytics(symbol: &str) -> R {
    let (sym, company) = sym_and_company(symbol)?;
    let quote = store::get("quotes", &sym);
    let prices = last_bars(&sym, 260);
    let divs = by_symbol("dividends", &sym);
    let fins = by_symbol("financials", &sym);
    let sector_pe = sector_median(sector_stat(text(&company, "sector_id")).as_ref(), "median_pe");
    let m = metrics::compute_screen_metrics(&company, quote.as_deref(), &prices, &divs, &fins, sector_pe);
    let gap = metrics::history_gap(&prices, quote.as_deref().and_then(|q| text(q, "timestamp")));
    Ok(json!({
        "data": {
            "symbol": sym,
            "daily_change_pct": on(m.daily_change_pct),
            "high_5d": on(m.high_5d),
            "drawdown_5d_pct": on(m.drawdown_5d_pct),
            "high_20d": on(m.high_20d),
            "drawdown_20d_pct": on(m.drawdown_20d_pct),
            "avg_volume_30d": on(m.avg_volume_30d),
            "avg_value_30d": on(m.avg_value_traded_30d),
            "market_cap": on(m.market_cap),
            "market_cap_rs": on(m.market_cap.map(|c| c * 1_000_000.0)),
            "market_cap_unit": "PKR millions",
            "dividend_yield": on(m.dividend_yield),
            "pe": on(m.pe),
            "pe_discount_to_sector": on(m.pe_discount_to_sector),
            "pe_vs_sector_pct": on(m.pe_discount_to_sector),
            "trailing_dps": on(m.trailing_dps),
            "history_gap": serde_json::to_value(&gap).unwrap_or(Value::Null),
        },
        "metadata": {"source": "computed", "retrieved_at": iso_now(), "timezone": "Asia/Karachi"},
    }))
}

/// GET /v1/stocks/{symbol}/freshness.
pub fn stock_freshness(symbol: &str) -> R {
    let Some(sym) = render::normalize_symbol(symbol) else { return Err(fail(C::InvalidSymbol, &format!("invalid symbol {symbol}"), Some(symbol))) };
    let quote = quote_with_status(&sym);
    let company = company_of(&sym);
    Ok(json!({"data": {
        "symbol": sym,
        "quote_status": quote.as_ref().map(|q| nn(q, "data_status")).unwrap_or(Value::Null),
        "quote_retrieved_at": quote.as_ref().map(|q| nn(q, "retrieved_at")).unwrap_or(Value::Null),
        "profile_retrieved_at": company.as_deref().map(|c| nn(c, "retrieved_at")).unwrap_or(Value::Null),
        "datasets": freshness_rows(),
    }}))
}

/// GET /v1/stocks/{symbol}/research and /v1/ai/research/{symbol}: everything about one share, dated and source-aware.
pub fn research(symbol: &str) -> R {
    let (sym, company) = sym_and_company(symbol)?;
    let quote = quote_with_status(&sym);
    let prices = last_bars(&sym, 320);
    let divs = by_symbol("dividends", &sym);
    let fins = by_symbol("financials", &sym);
    let announcements = recent_announcements(&sym, 20);
    let actions = by_symbol("corporate_actions", &sym);
    let sid = text(&company, "sector_id").map(String::from);
    let sector = sid.as_deref().and_then(|s| store::get("sectors", s));
    let stats_doc = sector_stat(sid.as_deref());
    let sector_rows: Vec<Doc> = match &sid {
        Some(id) => store::all("screener_stats").into_iter().filter(|r| text(r, "sector_id") == Some(id.as_str())).collect(),
        None => Vec::new(),
    };
    let ctx_actions: Vec<Doc> = actions
        .iter()
        .map(|a| Arc::new(json!({"action_type": a.get("action_type"), "effective_date": nn(a, "effective_date"), "event_date": nn(a, "announcement_date"), "details": nn(a, "details")})))
        .collect();
    let sector_stats = stats_doc.as_ref().and_then(|d| d.get("stats")).map(research::SectorStats::from_value);
    let sector_pe = sector_median(stats_doc.as_ref(), "median_pe");

    let mut peer_figs: Vec<research::PeerFigures> = Vec::new();
    let mut peer_eps: Vec<f64> = Vec::new();
    let mut peer_median_values: Vec<f64> = Vec::new();
    let mut peers: Vec<Value> = Vec::new();
    if sid.is_some() {
        static RIGHT_NAME_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\(Right|\(PRS|Right\b").unwrap());
        let is_line = |c: &Value| {
            RE_INSTRUMENT.is_match(text(c, "symbol").unwrap_or("")) || RIGHT_NAME_RE.is_match(text(c, "name").unwrap_or(""))
        };
        let mut picked: Vec<&Doc> = sector_rows.iter().filter(|c| text(c, "symbol") != Some(sym.as_str()) && !is_line(c) && num(c, "price").is_some()).collect();
        picked.sort_by(|a, b| num(b, "market_cap").unwrap_or(0.0).total_cmp(&num(a, "market_cap").unwrap_or(0.0)));
        picked.truncate(20);
        for c in picked {
            if let Some(pf) = c.get("peer_figures").and_then(|p| serde_json::from_value::<research::PeerFigures>(p.clone()).ok()) {
                if let Some(m) = pf.median_value_20 {
                    peer_median_values.push(m);
                }
                peer_figs.push(pf);
            }
            if let Some(g) = num(c, "eps_growth") {
                peer_eps.push(g);
            }
            peers.push(json!({"symbol": c.get("symbol"), "name": c.get("name"), "price": nn(c, "price"), "pe_ttm": c.get("pe_ttm").filter(|v| !v.is_null()).or(c.get("pe")).cloned().unwrap_or(Value::Null), "inside_kse100": c.get("inside_kse100")}));
        }
    }
    let mini = quote.as_ref().map(|q| json!({"price": q.get("price"), "pe": q.get("pe"), "timestamp": q.get("timestamp")}));
    let ratios_s = metrics::compute_ratios_json(&company, mini.as_ref(), &divs, &fins);
    let ratios = serde_json::to_value(&ratios_s).unwrap_or(Value::Null);
    let screen_q = quote.as_ref().map(|q| json!({"price": q.get("price"), "change_pct": q.get("change_pct"), "market_cap_m": q.get("market_cap_m"), "pe": q.get("pe"), "timestamp": q.get("timestamp")}));
    let am = metrics::compute_screen_metrics(&company, screen_q.as_ref(), &prices, &divs, &fins, sector_pe);

    let mut quote_out = quote.clone();
    if let Some(q) = quote_out.as_mut()
        && (num(q, "high_52").is_none() || num(q, "low_52").is_none())
    {
        let year: Vec<f64> = prices[prices.len().saturating_sub(250)..].iter().filter_map(|p| num(p, "close")).collect();
        if !year.is_empty() {
            let hi = year.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let lo = year.iter().copied().fold(f64::INFINITY, f64::min);
            if num(q, "high_52").is_none() {
                q["high_52"] = jnum(round2_js(hi));
            }
            if num(q, "low_52").is_none() {
                q["low_52"] = jnum(round2_js(lo));
            }
        }
    }
    let status = quote_out.as_ref().and_then(|q| text(q, "data_status")).unwrap_or("unverified").to_string();
    let tq = quote_out.as_ref().map(tech_quote);
    let mut pack = technicals::compute(&prices, tq.as_ref(), &status, now_ms());
    let as_of = quote_out.as_ref().and_then(|q| text(q, "timestamp")).filter(|t| !t.is_empty()).map(date10).unwrap_or_else(today);
    let gap = metrics::history_gap(&prices, quote_out.as_ref().and_then(|q| text(q, "timestamp")));
    if gap.stale {
        apply_gap(&mut pack, &gap);
        pack.as_object_mut().map(|m| m.remove("history_gap"));
    }
    let price_tail: Vec<Value> = prices[prices.len().saturating_sub(30)..].iter().map(|p| (**p).clone()).collect();
    let now_iso = iso_now();
    let freshness = pack.get("freshness").cloned().unwrap_or(Value::Null);
    let mut sup = render::support();
    sup["amount"] = json!(10);
    let tail = |v: &[Doc], n: usize| Value::Array(v.iter().take(n).map(|x| (**x).clone()).collect());

    Ok(json!({
        "data": {
            "company": {
                "symbol": company.get("symbol"), "name": company.get("name"), "sector": company.get("sector_id"),
                "sector_name": company.get("sector_name"), "description": company.get("description"), "inside_kse100": company.get("kse100"),
            },
            "quote": quote_out.as_ref().map(render::quote_json).unwrap_or(Value::Null),
            "prices": price_tail,
            "ratios": ratios,
            "analytics": {
                "daily_change_pct": on(am.daily_change_pct),
                "drawdown_5d_pct": on(am.drawdown_5d_pct),
                "drawdown_20d_pct": on(am.drawdown_20d_pct),
                "high_5d": on(am.high_5d),
                "high_20d": on(am.high_20d),
                "dividend_yield": on(am.dividend_yield),
                "pe": on(am.pe),
                "market_cap": on(am.market_cap),
                "market_cap_rs": on(am.market_cap.map(|c| c * 1_000_000.0)),
                "market_cap_unit": "PKR millions",
                "pe_discount_to_sector": on(am.pe_discount_to_sector),
                "pe_vs_sector_pct": on(am.pe_discount_to_sector),
            },
            "financials": tail(&fins, 8),
            "dividends": tail(&divs, 12),
            "valuation": ratios_value(&company, mini.as_ref(), &divs, &fins),
            "announcements": tail(&announcements, 12),
            "corporate_actions": Value::Array(actions.iter().map(|a| (**a).clone()).collect()),
            "sector": sector.as_ref().map(|s| json!({"id": s.get("slug"), "name": s.get("name")})).unwrap_or(Value::Null),
            "sector_valuation": match &stats_doc {
                Some(d) => {
                    let mut m = Map::new();
                    put(&mut m, "sector_id", d.get("sector_id").cloned().unwrap_or(Value::Null));
                    if let Some(s) = d.get("stats").and_then(|s| s.as_object()) {
                        for (k, v) in s {
                            m.insert(k.clone(), v.clone());
                        }
                    }
                    Value::Object(m)
                }
                None => Value::Null,
            },
            "peers": peers,
            "liquidity": {
                "volume": quote_out.as_ref().map(|q| nn(q, "volume")).unwrap_or(Value::Null),
                "value_traded": quote_out.as_ref().map(|q| nn(q, "value_traded")).unwrap_or(Value::Null),
                "avg_volume_30d": on(am.avg_volume_30d),
                "avg_value_traded_30d": on(am.avg_value_traded_30d),
            },
            "technicals": pack,
            "peer_relative": research::peer_relative_from(&prices, &peer_figs),
            "sector_relative": research::sector_relative(ratios_s.pe, ratios_s.dividend_yield, ratios_s.pb, ratios_s.roe, research::earnings_growth(&fins), sector_stats.as_ref(), &peer_eps),
            "dividend_sustainability": research::dividend_sustainability(&divs, &fins, &as_of),
            "liquidity_quality": research::liquidity_quality(&prices, num(&company, "shares_outstanding"), &peer_median_values),
            "historical_context": research::historical_context(&prices),
            "corporate_action_integrity": research::action_integrity(&divs, &ctx_actions, &as_of),
            "event_flags": research::event_flags(&announcements, &divs, &as_of, 30),
            "freshness": freshness,
            "history_gap": serde_json::to_value(&gap).unwrap_or(Value::Null),
        },
        "metadata": {"source": "psx", "as_of": quote_out.as_ref().and_then(|q| q.get("timestamp")).filter(|v| !v.is_null()).cloned().unwrap_or(json!(now_iso)), "retrieved_at": now_iso, "timezone": "Asia/Karachi", "status": status, "methodology": technicals::METHODOLOGY},
        "support": sup,
    }))
}

// ---------------------------------------------------------------------------
// discover.ts and the /v1/stocks/{symbol} page
// ---------------------------------------------------------------------------

const MAX_DISCOVER_PER_DAY: u64 = 100;
static DISCOVER_HOOK: OnceLock<fn(&str)> = OnceLock::new();

/// Registers what runs when a new symbol is queued for discovery (fetch its PSX company page into the store).
pub fn set_discover_hook(f: fn(&str)) {
    let _ = DISCOVER_HOOK.set(f);
}

async fn upsert_marker(dataset: &str, extra: Value, now: &str) {
    store::put("dataset_freshness", vec![json!({"dataset": dataset, "status": "discover", "updated_at": now, "retrieved_at": now, "extra": extra})]).await;
}

/// Queues one background fetch of an unknown ticker: valid-looking tickers only, one try per symbol per day, at most 100 a day.
pub async fn maybe_discover(symbol: &str) -> Value {
    let symbol = symbol.trim().to_uppercase();
    if !Regex::new(r"^[A-Z][A-Z0-9]{1,9}$").unwrap().is_match(&symbol) {
        return json!({"queued": false, "reason": "not a ticker"});
    }
    if company_of(&symbol).is_some_and(|c| text(&c, "name").is_some_and(|n| !n.is_empty())) {
        return json!({"queued": false, "reason": "already known"});
    }
    let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    let key = format!("discover:{symbol}");
    if let Some(prev) = store::get("dataset_freshness", &key)
        && let Some(t) = text(&prev, "updated_at").and_then(render::parse_ms)
        && now_ms() - t < 86_400_000
    {
        return json!({"queued": false, "reason": "tried in the last day"});
    }
    let day_key = format!("discover-count:{}", &now[..10]);
    let used = store::get("dataset_freshness", &day_key).and_then(|c| c.get("extra").and_then(|e| num(e, "n"))).unwrap_or(0.0) as u64;
    if used >= MAX_DISCOVER_PER_DAY {
        return json!({"queued": false, "reason": "daily discovery limit reached"});
    }
    upsert_marker(&key, json!({"symbol": symbol}), &now).await;
    upsert_marker(&day_key, json!({"n": used + 1}), &now).await;
    if let Some(h) = DISCOVER_HOOK.get() {
        h(&symbol);
    }
    json!({"queued": true})
}

fn mkt<T>(r: Result<T, (u16, Value)>) -> Result<T, (u16, Value)> {
    r
}

/// The figures a stock's overview reads, from the packet already built and the screener row.
fn overview_input(symbol: &str, packet: &Map<String, Value>, company: &Value) -> explain::OverviewIn {
    let sym = symbol.to_uppercase();
    let row = store::get("screener_stats", &sym);
    let r = row.as_deref();
    let f = |v: Option<&Value>, k: &str| v.and_then(|x| x.get(k)).and_then(|x| x.as_f64());
    let sr = packet.get("sector_relative");
    // sector_relative carries yields as fractions (0.043 = 4.3%); the screener row carries percent.
    let pct = |v: Option<f64>| v.map(|y| y * 100.0);
    let sector = r.and_then(|x| text(x, "sector")).map(str::to_string).or_else(|| company.get("sector").and_then(|s| s.get("name")).and_then(|n| n.as_str()).map(str::to_string));
    let cap = r.and_then(|x| num(x, "market_cap"));
    let sector_rank = sector.as_ref().zip(cap).map(|(sec, cap)| {
        let caps: Vec<f64> = store::all("screener_stats").iter().filter(|x| text(x, "sector") == Some(sec.as_str())).filter_map(|x| num(x, "market_cap")).collect();
        (caps.iter().filter(|c| **c > cap).count() + 1, caps.len())
    });
    explain::OverviewIn {
        symbol: sym.clone(),
        name: company.get("name").and_then(|n| n.as_str()).map(str::to_string).or_else(|| r.and_then(|x| text(x, "name")).map(str::to_string)),
        sector,
        kse100: r.and_then(|x| x.get("inside_kse100")).and_then(|v| v.as_bool()).unwrap_or(false),
        shariah: r.and_then(|x| x.get("shariah_compliant")).and_then(|v| v.as_bool()).unwrap_or(false),
        market_cap_rs: cap.map(|c| c * 1_000_000.0),
        sector_rank,
        pe: f(sr, "pe").or_else(|| r.and_then(|x| num(x, "pe_ttm").or(num(x, "pe")))),
        sector_pe: f(sr, "sector_median_pe"),
        yield_pct: pct(f(sr, "dividend_yield")).or_else(|| r.and_then(|x| num(x, "dividend_yield"))),
        sector_yield_pct: pct(f(sr, "sector_median_dividend_yield")),
        years_paid: packet.get("dividend_sustainability").and_then(|d| d.get("years_paid")).and_then(|v| v.as_u64()).map(|v| v as u32),
        from_high_pct: f(packet.get("historical_context"), "distance_from_52w_high_pct"),
        from_low_pct: f(packet.get("historical_context"), "distance_from_52w_low_pct"),
        value_traded_20d: f(packet.get("liquidity_quality"), "median_value_traded_20d"),
    }
}

/// GET /v1/stocks/{symbol}: the research packet plus the computed figures, the full company view and the dividend summary.
pub fn stock_page(symbol: &str, compact: bool) -> R {
    let derived = stock_derived(symbol)?;
    let packet = research(symbol).unwrap_or(json!({}));
    let full = get_company(symbol);
    let payouts = mkt(super::api_market::get_dividends(symbol));
    let body = packet.get("data").cloned().unwrap_or(packet);
    let mut out = body.as_object().cloned().unwrap_or_default();
    let company = match &full {
        Err(_) => body.get("company").cloned().unwrap_or(Value::Null),
        Ok(f) => {
            let mut c = body.get("company").and_then(|c| c.as_object()).cloned().unwrap_or_default();
            for (k, v) in f.as_object().into_iter().flatten() {
                c.insert(k.clone(), v.clone());
            }
            Value::Object(c)
        }
    };
    let dividends = match payouts {
        Err(_) => body.get("dividends").cloned().unwrap_or(Value::Null),
        Ok(p) => p,
    };
    let quote = company.get("quote").filter(|v| !v.is_null()).or(body.get("quote")).cloned().unwrap_or(Value::Null);
    let overview = explain::stock_overview(&overview_input(symbol, &out, &company));
    put(&mut out, "company", company);
    put(&mut out, "dividends", dividends);
    put(&mut out, "derived", derived);
    put(&mut out, "overview", json!(overview));
    put(&mut out, "quote", quote);
    let sym_up = symbol.to_uppercase();
    let enc: String = sym_up.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    put(&mut out, "page_url", json!(format!("https://psxlens.com/stocks/{enc}")));
    put(&mut out, "attribution", json!("Data: PSX Lens (psxlens.com), CC BY 4.0"));
    if compact {
        if let Some(c) = out.get_mut("company").and_then(|c| c.as_object_mut()) {
            c.remove("quote");
            c.remove("ratios");
        }
        if let Some(p) = out.get_mut("prices").and_then(|p| p.as_array_mut()) {
            let skip = p.len().saturating_sub(5);
            p.drain(..skip);
        }
        if let Some(d) = out.get_mut("dividends").and_then(|d| d.as_object_mut()) {
            d.remove("data");
        }
    }
    Ok(Value::Object(out))
}

// ---------------------------------------------------------------------------
// HTTP routes
// ---------------------------------------------------------------------------

/// Cache-Control by path, as PSX Lens set it.
fn cache_control(path: &str, status: u16, get: bool) -> &'static str {
    if status >= 400 || !get {
        return "no-store";
    }
    if path == "/v1/market/status" || path == "/v1/freshness" {
        return "public, max-age=15, s-maxage=30, stale-while-revalidate=60";
    }
    if path == "/v1/market/snapshot" || path == "/v1/screener" || path == "/v1/quotes" || path.starts_with("/v1/quotes/") || path == "/v1/compare" || path == "/v1/indices" || path.starts_with("/v1/indices/") {
        return "public, max-age=30, s-maxage=60, stale-while-revalidate=300";
    }
    "public, max-age=120, s-maxage=300, stale-while-revalidate=3600"
}

fn reply(uri: &Uri, get: bool, r: R) -> Response {
    let (status, body) = match r {
        Ok(v) => (200u16, v),
        Err((s, b)) => (s, b),
    };
    (
        StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
        [("content-type", "application/json"), ("cache-control", cache_control(uri.path(), status, get))],
        jsify(body).to_string(),
    )
        .into_response()
}

fn err_resp(uri: &Uri, code: C, msg: &str) -> Response {
    reply(uri, true, Err(fail(code, msg, None)))
}

type Q = Query<HashMap<String, String>>;

fn split_symbols(q: &HashMap<String, String>, trim: bool) -> Vec<String> {
    q.get("symbols").map(|r| r.split(',').map(|s| if trim { s.trim().to_string() } else { s.to_string() }).filter(|s| !s.trim().is_empty()).collect()).unwrap_or_default()
}

async fn h_board(uri: Uri, Query(q): Q) -> Response {
    reply(&uri, true, market_board(q_num(&q, "movers")))
}
async fn h_companies(uri: Uri, Query(q): Q) -> Response {
    reply(&uri, true, list_companies(q_num(&q, "limit"), q.get("cursor").map(String::as_str), q.get("sector").map(String::as_str)))
}
async fn h_company(uri: Uri, Path(symbol): Path<String>) -> Response {
    reply(&uri, true, get_company(&symbol))
}
async fn h_stocks(uri: Uri, Path(rest): Path<String>, Query(q): Q) -> Response {
    let mut it = rest.split('/');
    let symbol = it.next().unwrap_or("").to_string();
    match it.next().filter(|s| !s.is_empty()) {
        None => {
            let r = stock_page(&symbol, q.get("compact").is_some_and(|c| c == "1"));
            if r.as_ref().is_err_and(|e| e.0 == 404 || e.0 == 400) && stock_derived(&symbol).is_err() {
                maybe_discover(&symbol).await;
            } else if let Ok(v) = &r
                && v.pointer("/company/name").is_none_or(|n| n.is_null())
            {
                maybe_discover(&symbol).await;
            }
            reply(&uri, true, r)
        }
        Some("quote") => reply(&uri, true, mkt(super::api_market::get_quote(&symbol))),
        Some("analytics") => reply(&uri, true, analytics(&symbol)),
        Some("technicals") => reply(&uri, true, technicals_query(&symbol)),
        Some("research") => reply(&uri, true, research(&symbol)),
        Some("freshness") => reply(&uri, true, stock_freshness(&symbol)),
        Some(sub) => err_resp(&uri, C::DataNotFound, &format!("unknown stock sub-resource '{sub}'")),
    }
}
async fn h_search(uri: Uri, Query(q): Q) -> Response {
    reply(&uri, true, search_symbols(q.get("q").map(String::as_str).unwrap_or(""), q_num(&q, "limit")))
}
async fn h_indices(uri: Uri) -> Response {
    reply(&uri, true, list_indices())
}
async fn h_index(uri: Uri, Path(id): Path<String>) -> Response {
    reply(&uri, true, get_index(&id))
}
async fn h_compare(uri: Uri, Query(q): Q) -> Response {
    reply(&uri, true, compare(&split_symbols(&q, false)))
}
async fn h_duel(uri: Uri, Query(q): Q) -> Response {
    reply(&uri, true, compare_duel(&split_symbols(&q, true)))
}
async fn h_presets(uri: Uri) -> Response {
    reply(&uri, true, screener_presets())
}
async fn h_screener_get(uri: Uri, Query(q): Q) -> Response {
    reply(&uri, true, screener(&ScreenArgs::from_query(&q)))
}
async fn h_screener_post(uri: Uri, body: Bytes) -> Response {
    let b: Value = serde_json::from_slice(&body).ok().filter(|v: &Value| v.is_object()).unwrap_or(json!({}));
    reply(&uri, false, screener(&ScreenArgs::from_json(&b)))
}
async fn h_freshness(uri: Uri) -> Response {
    reply(&uri, true, get_freshness())
}
async fn h_answers(uri: Uri) -> Response {
    reply(&uri, true, market_answers())
}
async fn h_ai(uri: Uri, Path(rest): Path<String>) -> Response {
    let mut it = rest.split('/');
    let kind = it.next().unwrap_or("");
    let symbol = it.next().unwrap_or("");
    match kind {
        "tools" => reply(&uri, true, tools_catalog()),
        "research" => reply(&uri, true, research(symbol)),
        "sources" => reply(&uri, true, sources(symbol)),
        k => err_resp(&uri, C::DataNotFound, &format!("unknown /v1/ai resource '{k}'")),
    }
}
async fn h_research(uri: Uri, Path(symbol): Path<String>, Query(q): Q) -> Response {
    let secs = q_list(&q, "sections");
    let lim = q.get("announcements_limit").filter(|s| !s.is_empty()).and_then(|s| s.trim().parse::<f64>().ok());
    reply(&uri, true, multi_research(&symbol, secs.as_deref(), lim))
}
async fn h_multi(uri: Uri, body: Bytes) -> Response {
    let b: Option<Value> = serde_json::from_slice(&body).ok();
    let syms = b.as_ref().and_then(|b| b.get("symbols")).and_then(|s| s.as_array()).map(|a| a.iter().map(|x| x.as_str().map(String::from)).collect::<Option<Vec<String>>>());
    let Some(Some(syms)) = syms else {
        return err_resp(&uri, C::InvalidRequest, "pass {\"symbols\":[\"FFC\",\"MCB\"], \"sections\":[...]?}");
    };
    let b = b.unwrap();
    let secs = b.get("sections").and_then(|s| s.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect::<Vec<_>>());
    reply(&uri, false, multi(&syms, secs.as_deref(), b.get("announcements_limit").and_then(|v| v.as_f64())))
}

/// The routes of this slice, on their original paths.
pub fn routes() -> Router<crate::App> {
    Router::new()
        .route("/v1/market/board", get(h_board))
        .route("/v1/market/answers", get(h_answers))
        .route("/v1/companies", get(h_companies))
        .route("/v1/companies/{symbol}", get(h_company))
        .route("/v1/stocks/{*rest}", get(h_stocks))
        .route("/v1/calc/dividend-income", get(h_dividend_income))
        .route("/v1/search", get(h_search))
        .route("/v1/indices", get(h_indices))
        .route("/v1/indices/{id}", get(h_index))
        .route("/v1/compare", get(h_compare))
        .route("/v1/compare/duel", get(h_duel))
        .route("/v1/screener/presets", get(h_presets))
        .route("/v1/screener", get(h_screener_get).post(h_screener_post))
        .route("/v1/freshness", get(h_freshness))
        .route("/v1/ai/{*rest}", get(h_ai))
        .route("/v1/research/{symbol}", get(h_research))
        .route("/v1/multi", post(h_multi))
}

/// Whether a quote from the latest session counts as traded. During the session prices come from PSX's screener page,
/// which has no volume (that arrives after the close): a price that moved today traded today; an unmoved one with no
/// volume stays unknown.
fn traded_in_session(volume: Option<f64>, change: Option<f64>) -> bool {
    match volume {
        Some(v) => v > 0.0,
        None => change.is_some_and(|c| c != 0.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn seed() {
        store::put("companies", vec![
            json!({"symbol": "TSTA", "name": "Test Alpha Limited", "sector_id": "tst", "sector_name": "TEST SECTOR", "kse100": true, "shares_outstanding": 1000000, "eligible": true, "retrieved_at": "2026-12-04T10:00:00Z", "source": "t"}),
            json!({"symbol": "TSTB", "name": "Test Beta Limited", "sector_id": "tst", "sector_name": "TEST SECTOR", "kse100": false, "shares_outstanding": 2000000, "eligible": true}),
        ]).await;
        let today = calendar::today();
        store::put("quotes", vec![
            json!({"symbol": "TSTA", "price": 100.0, "ldcp": 99.0, "change": 1.0, "change_pct": 0.0101, "timestamp": format!("{today}T10:00:00+05:00"), "retrieved_at": "2026-12-04T10:00:00Z", "volume": 1000, "source": "psx"}),
            json!({"symbol": "TSTB", "price": 50.0, "ldcp": 50.0, "timestamp": format!("{today}T10:00:00+05:00"), "retrieved_at": "2026-12-04T10:00:00Z", "volume": 10, "source": "psx"}),
        ]).await;
        store::put("screener_stats", vec![
            json!({"symbol": "TSTA", "name": "Test Alpha Limited", "sector": "TEST SECTOR", "sector_id": "tst", "price": 100.0, "pe": 8.0, "dividend_yield": 7.5, "market_cap": 100.0, "daily_change_pct": 1.01, "avg_value_traded_30d": 5000000.0, "inside_kse100": true}),
            json!({"symbol": "TSTB", "name": "Test Beta Limited", "sector": "TEST SECTOR", "sector_id": "tst", "price": 50.0, "pe": 20.0, "dividend_yield": 1.0, "market_cap": 50.0, "daily_change_pct": -0.5, "avg_value_traded_30d": 100.0, "inside_kse100": false}),
        ]).await;
    }

    #[test]
    fn moved_prices_count_as_traded_before_volume_arrives() {
        assert!(traded_in_session(Some(1000.0), Some(0.0)));
        assert!(!traded_in_session(Some(0.0), Some(1.5)));
        assert!(traded_in_session(None, Some(1.77)));
        assert!(traded_in_session(None, Some(-0.4)));
        assert!(!traded_in_session(None, Some(0.0)));
        assert!(!traded_in_session(None, None));
    }

    #[test]
    fn face_value_from_saved_company_page() {
        // PSX_COMPANY_HTML: a saved https://dps.psx.com.pk/company/SYMBOL page.
        let Ok(path) = std::env::var("PSX_COMPANY_HTML") else { return };
        let html = std::fs::read_to_string(path).unwrap();
        let c = super::super::parse::parse_company("HUMNL", &html);
        eprintln!("face {:?} shares {:?}", c.face_value, c.shares);
    }

    #[test]
    fn index_bar_from_saved_psx_home() {
        // Run with PSX_HOME_HTML pointing at a saved copy of https://dps.psx.com.pk/ to check the live page still parses.
        let Ok(path) = std::env::var("PSX_HOME_HTML") else { return };
        let html = std::fs::read_to_string(path).unwrap();
        let ix = super::super::parse::parse_indices(&html);
        let kse = ix.iter().find(|i| i.id == "KSE100").expect("KSE100 in the index bar");
        assert!(kse.value.is_some_and(|v| v > 1000.0), "{:?}", kse.value);
        assert!(kse.change_pct.is_some_and(|p| p.abs() < 20.0 && (p == 0.0 || p.abs() > 0.01)), "percent, not a fraction: {:?}", kse.change_pct);
        eprintln!("parsed {} indices; KSE100 {:?} {:?}", ix.len(), kse.value, kse.change_pct);
    }

    #[tokio::test]
    async fn search_shapes() {
        seed().await;
        let r = search_symbols("test alp", Some(5.0)).unwrap();
        assert_eq!(r["count"], 1);
        assert_eq!(r["data"][0]["symbol"], "TSTA");
        assert_eq!(r["data"][0]["inside_kse100"], true);
        assert_eq!(search_symbols("", None).unwrap()["count"], 0);
        assert_eq!(search_symbols("tstb", None).unwrap()["data"][0]["symbol"], "TSTB");
    }

    #[tokio::test]
    async fn screener_filters_sorts_and_summary() {
        seed().await;
        let args = ScreenArgs { symbols: Some(vec!["TSTA".into(), "TSTB".into()]), sort: Some("yield".into()), summary: Some(true), ..Default::default() };
        let r = screener(&args).unwrap();
        assert_eq!(r["total"], 2);
        assert_eq!(r["matches"][0]["symbol"], "TSTA");
        assert_eq!(r["sort"], "yield");
        assert!(r["summary"]["pe"]["median"].is_number());
        let r = screener(&ScreenArgs { symbols: Some(vec!["TSTA".into(), "TSTB".into()]), pe_max: Some(10.0), ..Default::default() }).unwrap();
        assert_eq!(r["total"], 1);
        assert_eq!(r["matches"][0]["pe_status"], "ok");
    }

    #[tokio::test]
    async fn compare_and_company() {
        seed().await;
        let r = compare(&["tsta".into(), "TSTB".into(), "NOPE1".into()]).unwrap();
        assert_eq!(r["data"].as_array().unwrap().len(), 2);
        assert_eq!(r["unavailable"][0], "NOPE1");
        assert!(r["head_to_head"]["rounds"].is_array());
        assert!(r["metric_definitions"].as_array().unwrap().len() >= 13);
        let c = get_company("TSTA").unwrap();
        assert_eq!(c["symbol"], "TSTA");
        assert_eq!(c["par_value"], 10);
        assert_eq!(get_company("ZZZZ9").unwrap_err().0, 404);
        assert!(stock_derived("TSTA").unwrap()["week_52"].is_object());
        let m = multi(&["TSTA".into(), "ZZZZ9".into()], None, None).unwrap();
        assert_eq!(m["returned"], 1);
        assert_eq!(multi(&[], None, None).unwrap_err().0, 400);
    }

    #[test]
    fn text_helpers() {
        assert_eq!(fixed(12.5, 0), "13");
        assert_eq!(fmt_rs(1234.5), "1,234.50");
        assert_eq!(fmt_date("2026-12-05"), "5 Dec 2026");
        assert_eq!(jsify(json!({"a": 1.0})), json!({"a": 1}));
    }
}

async fn h_dividend_income(uri: Uri, Query(q): Q) -> Response {
    let symbol = q.get("symbol").map(|s| s.trim().to_uppercase()).unwrap_or_default();
    let num = |k: &str| q.get(k).and_then(|v| v.replace([',', ' '], "").parse::<f64>().ok()).filter(|v| v.is_finite() && *v > 0.0);
    reply(&uri, true, dividend_income(&symbol, num("amount"), num("shares")))
}

/// What an amount of money (or a number of shares) in one company would pay in a year if it pays what it paid over the
/// last 12 months: whole shares bought at today's price, cash dividends before and after withholding tax.
pub fn dividend_income(symbol: &str, amount: Option<f64>, shares: Option<f64>) -> R {
    if symbol.is_empty() {
        return Err(fail(C::InvalidRequest, "symbol is required, for example symbol=MEBL", None));
    }
    if amount.is_none() && shares.is_none() {
        return Err(fail(C::InvalidRequest, "give amount (rupees to invest) or shares", Some(symbol)));
    }
    let st = stock_page(symbol, true)?;
    dividend_income_from(&st, symbol, amount, shares)
}

/// The calculation behind `dividend_income`, from a compact stock record (`/v1/stocks/{symbol}?compact=1`).
pub fn dividend_income_from(st: &Value, symbol: &str, amount: Option<f64>, shares: Option<f64>) -> R {
    if amount.is_none() && shares.is_none() {
        return Err(fail(C::InvalidRequest, "give amount (rupees to invest) or shares", Some(symbol)));
    }
    let price = st.pointer("/quote/price").and_then(|v| v.as_f64()).filter(|p| *p > 0.0);
    let Some(price) = price else {
        return Err(fail(C::DataNotFound, "no current price for this symbol", Some(symbol)));
    };
    let d = st.get("dividends").cloned().unwrap_or(Value::Null);
    let f = |p: &str| d.pointer(p).and_then(|v| v.as_f64());
    let dps = f("/trailing_12m_dps").or_else(|| f("/trailing_dps")).unwrap_or(0.0);
    let n_shares = match shares {
        Some(s) => s.floor(),
        None => (amount.unwrap_or(0.0) / price).floor(),
    };
    let cost = n_shares * price;
    let r2 = |v: f64| (v * 100.0).round() / 100.0;
    let after = |who: &str| {
        let rate = f(&format!("/after_tax/{who}/rate_pct")).unwrap_or(if who == "filer" { 15.0 } else { 30.0 });
        let yearly = n_shares * dps * (1.0 - rate / 100.0);
        json!({"tax_rate_pct": rate, "yearly": r2(yearly), "monthly_average": r2(yearly / 12.0), "yield_pct": if cost > 0.0 { r2(yearly / cost * 100.0) } else { 0.0 }})
    };
    let yearly = n_shares * dps;
    let avg5 = f("/five_year_average_dps");
    let note = if dps <= 0.0 {
        "This company paid no cash dividend in the last 12 months, so the estimate is zero."
    } else {
        "An estimate, not a promise: it assumes the company pays the same cash dividends as in the last 12 months. Companies can raise, cut or skip dividends, and the share price can rise or fall."
    };
    Ok(json!({
        "symbol": symbol,
        "name": st.pointer("/company/name").cloned().unwrap_or(Value::Null),
        "price": price,
        "amount": amount,
        "shares": n_shares,
        "cost": r2(cost),
        "left_over": amount.map(|a| r2((a - cost).max(0.0))),
        "dps_last_12m": dps,
        "dps_5y_average": avg5,
        "paid_years_of_last_5": d.get("five_year_dividend_consistency").cloned().unwrap_or(Value::Null),
        "yearly_before_tax": r2(yearly),
        "monthly_average_before_tax": r2(yearly / 12.0),
        "yield_pct": if cost > 0.0 { r2(yearly / cost * 100.0) } else { 0.0 },
        "yearly_at_5y_average": avg5.map(|a| r2(a * n_shares)),
        "after_tax": {"filer": after("filer"), "non_filer": after("non_filer")},
        "based_on": "Cash dividends per share paid over the last 12 months, and the latest delayed price.",
        "note": note,
        "page": format!("https://psxlens.com/stocks/{symbol}/dividends"),
    }))
}
