//! Screen metrics, TTM EPS, trailing dividends and computed ratios.
//! Ported from PSX Lens convex/lib/metrics.ts and convex/lib/ratios.ts.
//! Stored documents are `serde_json::Value`s with the PSX Lens field names; price lists are oldest first.

use std::collections::BTreeMap;
use std::sync::Arc;

use regex::Regex;
use serde::Serialize;
use serde_json::Value;

use super::calendar;

// ---------------------------------------------------------------------------
// Small shared helpers (also used by research.rs, beta.rs and render.rs)
// ---------------------------------------------------------------------------

/// A number field; null, missing and non-numbers are None.
pub fn num(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(|x| x.as_f64())
}

/// A string field; null, missing and non-strings are None.
pub fn text<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(|x| x.as_str())
}

/// JavaScript `Math.round` (half rounds toward +infinity).
pub fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

pub fn round2(x: f64) -> f64 {
    js_round(x * 100.0) / 100.0
}

fn round4(x: f64) -> f64 {
    js_round(x * 10000.0) / 10000.0
}

fn lower(s: Option<&str>) -> String {
    s.unwrap_or("").to_lowercase()
}

/// First ten characters, like JS `slice(0, 10)`.
pub fn date10(s: &str) -> String {
    s.chars().take(10).collect()
}

fn parse_day(s: &str) -> Option<chrono::NaiveDate> {
    chrono::NaiveDate::parse_from_str(&date10(s), "%Y-%m-%d").ok()
}

/// Whole days from `from` to `to` (both read from their first ten characters).
pub fn days_between(to: &str, from: &str) -> Option<i64> {
    Some((parse_day(to)? - parse_day(from)?).num_days())
}

// ---------------------------------------------------------------------------
// Cash types, trading status, P/E status
// ---------------------------------------------------------------------------

pub fn is_cash_type(t: Option<&str>) -> bool {
    matches!(lower(t).as_str(), "interim" | "final" | "cash")
}

/// A stock whose last trade is this many calendar days old is not trading.
pub const NOT_TRADING_AFTER_DAYS: i64 = 14;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TradingStatus {
    pub trading_status: &'static str,
    pub last_traded: Option<String>,
    pub days_since_trade: Option<i64>,
}

pub fn trading_status(quote_timestamp: Option<&str>, today: &str) -> TradingStatus {
    let last = quote_timestamp.map(date10).filter(|s| !s.is_empty());
    let Some(last) = last else {
        return TradingStatus { trading_status: "unknown", last_traded: None, days_since_trade: None };
    };
    match days_between(today, &last) {
        Some(days) => TradingStatus {
            trading_status: if days > NOT_TRADING_AFTER_DAYS { "not_trading" } else { "trading" },
            last_traded: Some(last),
            days_since_trade: Some(days.max(0)),
        },
        None => TradingStatus { trading_status: "trading", last_traded: Some(last), days_since_trade: None },
    }
}

/// Why a P/E is or is not there: a loss makes P/E meaningless, which is not missing data.
pub fn pe_status(pe_value: Option<f64>, eps_ttm: Option<f64>) -> &'static str {
    if pe_value.is_some_and(|v| v > 0.0) {
        "ok"
    } else if eps_ttm.is_some_and(|e| e <= 0.0) {
        "loss"
    } else {
        "no_earnings_data"
    }
}

/// Market cap in millions: PSX's own figure, else price times shares. `quote` has market_cap_m, price; `company` has shares_outstanding.
pub fn market_cap(quote: &Value, company: &Value) -> Option<f64> {
    if let Some(m) = num(quote, "market_cap_m")
        && m > 0.0
    {
        return Some(m);
    }
    let px = num(quote, "price")?;
    let sh = num(company, "shares_outstanding")?;
    if px > 0.0 && sh > 0.0 { Some(px * sh / 1_000_000.0) } else { None }
}

// ---------------------------------------------------------------------------
// TTM EPS
// ---------------------------------------------------------------------------

/// "Q3 2026" -> (2026, 3); labels are fiscal years, as PSX prints them.
fn quarter_key(label: &str) -> Option<(i64, i64)> {
    static Q_A: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| Regex::new(r"(?i)Q([1-4])\D*(\d{4})").expect("re"));
    static Q_B: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| Regex::new(r"(?i)(\d{4})\D*Q([1-4])").expect("re"));
    if let Some(c) = Q_A.captures(label) {
        return Some((c[2].parse().ok()?, c[1].parse().ok()?));
    }
    let c = Q_B.captures(label)?;
    Some((c[1].parse().ok()?, c[2].parse().ok()?))
}

fn annual_year(label: &str) -> Option<i64> {
    static YEAR_RE: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| Regex::new(r"\d{4}").expect("re"));
    YEAR_RE.find(label).and_then(|m| m.as_str().parse().ok())
}

/// Trailing-twelve-month EPS: four consecutive quarters; else latest annual plus this year's quarters minus the same quarters a year earlier; else the latest annual.
pub fn ttm_eps(financials: &[Arc<Value>]) -> Option<f64> {
    let mut quarters: BTreeMap<(i64, i64), f64> = BTreeMap::new();
    for f in financials {
        if lower(text(f, "period_type")) != "quarter" {
            continue;
        }
        let Some(eps) = num(f, "eps") else { continue };
        if let Some(k) = quarter_key(text(f, "period_label").unwrap_or("")) {
            quarters.insert(k, eps);
        }
    }
    let mut annuals: Vec<(i64, f64)> = financials
        .iter()
        .filter(|f| lower(text(f, "period_type")) == "annual")
        .filter_map(|f| Some((annual_year(text(f, "period_label").unwrap_or(""))?, num(f, "eps")?)))
        .collect();
    annuals.sort_by(|a, b| b.0.cmp(&a.0));
    let latest_annual = annuals.first().copied();
    let annual_fy = latest_annual.map(|a| a.0);

    let latest_q = quarters.keys().copied().max_by_key(|(fy, q)| fy * 4 + q);
    if let Some((lfy, lq)) = latest_q
        && annual_fy.is_none_or(|a| lfy > a)
    {
        let mut ord = lfy * 4 + lq;
        let mut run: Vec<f64> = Vec::new();
        for _ in 0..4 {
            let fy = (ord - 1).div_euclid(4);
            let q = (ord - 1).rem_euclid(4) + 1;
            match quarters.get(&(fy, q)) {
                Some(e) => run.push(*e),
                None => break,
            }
            ord -= 1;
        }
        if run.len() == 4 {
            return Some(round4(run.iter().sum()));
        }
        if let Some((afy, aeps)) = latest_annual
            && afy == lfy - 1
        {
            let (mut ytd, mut prior, mut ok) = (0.0, 0.0, true);
            for q in 1..=lq {
                match (quarters.get(&(lfy, q)), quarters.get(&(afy, q))) {
                    (Some(n), Some(t)) => {
                        ytd += n;
                        prior += t;
                    }
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                return Some(round4(aeps + ytd - prior));
            }
        }
    }
    latest_annual.map(|a| a.1)
}

pub fn pe(price: Option<f64>, eps: Option<f64>, reported: Option<f64>) -> Option<f64> {
    if let (Some(p), Some(e)) = (price, eps)
        && p > 0.0
        && e > 0.0
    {
        return Some(js_round(p / e * 100.0) / 100.0);
    }
    reported.filter(|r| *r > 0.0)
}

// ---------------------------------------------------------------------------
// Dividends
// ---------------------------------------------------------------------------

/// Cash paid per share over the 12 months to `as_of`, by ex date (book closure, then announcement date, when there is none).
pub fn trailing_dps(dividends: &[Arc<Value>], as_of: &str) -> Option<f64> {
    let start = calendar::add_days(as_of, -365);
    let mut sum = 0.0;
    for d in dividends {
        if !is_cash_type(text(d, "dividend_type")) {
            continue;
        }
        let when = text(d, "ex_date").or(text(d, "book_closure_from")).or(text(d, "announced_date"));
        let Some(when) = when.filter(|w| !w.is_empty()) else { continue };
        if when > start.as_str()
            && when <= as_of
            && let Some(dps) = num(d, "dps")
        {
            sum += dps;
        }
    }
    if sum > 0.0 { Some(sum) } else { None }
}

pub fn dividend_yield(price: Option<f64>, ttm_dps: Option<f64>) -> Option<f64> {
    match (price, ttm_dps) {
        (Some(p), Some(d)) if p > 0.0 && d >= 0.0 => Some(d / p),
        _ => None,
    }
}

/// Our dividend history starts here; years before it are unknown, not zero.
pub const DIVIDEND_COVERAGE_START: &str = "2024-11-04";
pub const DIVIDEND_FIRST_FULL_YEAR: i64 = 2025;

/// (average yearly DPS, CAGR, share of years paid, years covered) over the five calendar years ending at `as_of`, counting only years our data covers.
pub fn five_year_dps_stats(dividends: &[Arc<Value>], as_of: &str) -> (Option<f64>, Option<f64>, Option<f64>, usize) {
    let year: i64 = as_of.get(..4).and_then(|s| s.parse().ok()).unwrap_or(0);
    let mut yearly: Vec<f64> = Vec::new();
    let mut y = (year - 4).max(DIVIDEND_FIRST_FULL_YEAR);
    while y <= year {
        let start = format!("{y}-01-01");
        let end = format!("{y}-12-31");
        let mut sum = 0.0;
        for d in dividends {
            if !is_cash_type(text(d, "dividend_type")) {
                continue;
            }
            if let (Some(a), Some(dps)) = (text(d, "announced_date"), num(d, "dps"))
                && a >= start.as_str()
                && a <= end.as_str()
            {
                sum += dps;
            }
        }
        yearly.push(sum);
        y += 1;
    }
    let covered = yearly.len();
    if covered == 0 {
        return (None, None, None, 0);
    }
    let avg = if yearly.iter().any(|v| *v > 0.0) { Some(round2(yearly.iter().sum::<f64>() / covered as f64)) } else { None };
    let paid = yearly.iter().filter(|v| **v > 0.0).count();
    let consistency = round2(paid as f64 / covered as f64);
    let (first, last) = (yearly[0], yearly[covered - 1]);
    let growth = if covered >= 3 && first > 0.0 && last >= 0.0 { Some((last / first).powf(1.0 / (covered as f64 - 1.0)) - 1.0) } else { None };
    (avg, growth, Some(consistency), covered)
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FiveYearRow {
    pub fiscal_year: i64,
    pub ordinary_dps: f64,
    pub special_dps: f64,
    pub total_dps: f64,
    pub payout_ratio: Option<f64>,
}

/// Cash dividends by fiscal year, newest first.
pub fn five_year_history(dividends: &[Arc<Value>]) -> Vec<FiveYearRow> {
    let mut by_year: BTreeMap<i64, (f64, f64)> = BTreeMap::new();
    for d in dividends {
        let digits: String = text(d, "fiscal_year").unwrap_or("").chars().filter(|c| c.is_ascii_digit()).collect();
        let year: Option<i64> = if !digits.is_empty() {
            digits.parse().ok()
        } else {
            text(d, "announced_date").and_then(|a| a.get(..4)).and_then(|s| s.parse().ok())
        };
        let Some(year) = year else { continue };
        let dps = num(d, "dps").unwrap_or(0.0);
        let e = by_year.entry(year).or_insert((0.0, 0.0));
        let t = lower(text(d, "dividend_type"));
        if t == "special" {
            e.1 += dps;
        } else if is_cash_type(Some(&t)) {
            e.0 += dps;
        }
    }
    by_year
        .into_iter()
        .rev()
        .map(|(fiscal_year, (o, s))| FiveYearRow {
            fiscal_year,
            ordinary_dps: round2(o),
            special_dps: round2(s),
            total_dps: round2(o + s),
            payout_ratio: None,
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Price windows
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DailyBar {
    pub trade_date: String,
    pub open: Option<f64>,
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub close: f64,
    pub volume: Option<f64>,
    pub value_traded: Option<f64>,
}

impl DailyBar {
    pub fn from_value(v: &Value) -> DailyBar {
        DailyBar {
            trade_date: text(v, "trade_date").unwrap_or("").to_string(),
            open: num(v, "open"),
            high: num(v, "high"),
            low: num(v, "low"),
            close: num(v, "close").unwrap_or(f64::NAN),
            volume: num(v, "volume"),
            value_traded: num(v, "value_traded"),
        }
    }
}

/// The bars of the last `n` sessions as of `session`, plus the quote itself when newer than the stored bars. Bars older than the window's calendar span are dropped; fewer than half the sessions gives None.
pub fn recent_window(prices: &[Arc<Value>], n: usize, session: Option<&str>, quote: Option<&Value>) -> Option<Vec<DailyBar>> {
    let as_of: String = match session {
        Some(s) => s.to_string(),
        None => text(prices.last()?, "trade_date")?.to_string(),
    };
    let cutoff = calendar::add_days(&as_of, -(((n * 7 + 4) / 5 + 4) as i64));
    let mut bars: Vec<DailyBar> = prices
        .iter()
        .filter(|p| text(p, "trade_date").is_some_and(|d| d > cutoff.as_str() && d <= as_of.as_str()))
        .map(|p| DailyBar::from_value(p))
        .collect();
    if let (Some(q), Some(sess)) = (quote, session)
        && let Some(px) = num(q, "price")
        && px > 0.0
        && bars.last().is_none_or(|l| l.trade_date.as_str() < sess)
    {
        bars.push(DailyBar { trade_date: sess.to_string(), open: None, high: None, low: None, close: px, volume: num(q, "volume"), value_traded: None });
    }
    let start = bars.len().saturating_sub(n);
    let slice = bars.split_off(start);
    if slice.len() >= n.div_ceil(2) { Some(slice) } else { None }
}

fn window_high_drawdown(slice: Option<&[DailyBar]>) -> (Option<f64>, Option<f64>) {
    let Some(s) = slice.filter(|s| !s.is_empty()) else { return (None, None) };
    let high = s.iter().map(|p| p.high.unwrap_or(p.close)).fold(f64::NEG_INFINITY, f64::max);
    if !high.is_finite() || high <= 0.0 {
        return (None, None);
    }
    let last = s[s.len() - 1].close;
    (Some(high), Some(round2((last / high - 1.0) * 100.0)))
}

fn avg_volume_value(slice: Option<&[DailyBar]>) -> (Option<f64>, Option<f64>) {
    let Some(s) = slice.filter(|s| !s.is_empty()) else { return (None, None) };
    let mut vols = Vec::new();
    let mut vals = Vec::new();
    for p in s {
        if let Some(v) = p.volume {
            vols.push(v);
            vals.push(p.value_traded.unwrap_or(v * p.close));
        }
    }
    let avg = |x: &[f64]| if x.is_empty() { None } else { Some(x.iter().sum::<f64>() / x.len() as f64) };
    (avg(&vols), avg(&vals))
}

#[derive(Debug, Clone, Serialize)]
pub struct ScreenMetrics {
    pub daily_change_pct: Option<f64>,
    pub high_5d: Option<f64>,
    pub drawdown_5d_pct: Option<f64>,
    pub high_20d: Option<f64>,
    pub drawdown_20d_pct: Option<f64>,
    pub avg_volume_30d: Option<f64>,
    pub avg_value_traded_30d: Option<f64>,
    pub market_cap: Option<f64>,
    pub dividend_yield: Option<f64>,
    pub pe: Option<f64>,
    pub pe_discount_to_sector: Option<f64>,
    pub trailing_dps: Option<f64>,
    pub avg_dps_5y: Option<f64>,
    pub dividend_growth_5y: Option<f64>,
    pub dividend_consistency_5y: Option<f64>,
}

/// `company` has shares_outstanding; `quote` has price, change_pct, market_cap_m, pe, timestamp, volume.
pub fn compute_screen_metrics(
    company: &Value,
    quote: Option<&Value>,
    prices: &[Arc<Value>],
    dividends: &[Arc<Value>],
    financials: &[Arc<Value>],
    sector_median_pe: Option<f64>,
) -> ScreenMetrics {
    let today = calendar::today();
    let ttm = ttm_eps(financials);
    let dps = trailing_dps(dividends, &today);
    let price = quote.and_then(|q| num(q, "price"));
    let pe_v = pe(price, ttm, quote.and_then(|q| num(q, "pe")));
    let session = quote.and_then(|q| text(q, "timestamp")).map(date10);
    let session = session.as_deref();
    let w5 = recent_window(prices, 5, session, quote);
    let (high5, dd5) = window_high_drawdown(w5.as_deref());
    let w20 = recent_window(prices, 20, session, quote);
    let (high20, dd20) = window_high_drawdown(w20.as_deref());
    let w30 = recent_window(prices, 30, session, None);
    let (avg_vol, avg_val) = avg_volume_value(w30.as_deref());
    let (avg_dps_5y, growth_5y, consistency_5y, _) = five_year_dps_stats(dividends, &today);
    let discount = match (pe_v, sector_median_pe) {
        (Some(p), Some(m)) if m > 0.0 => Some((p / m - 1.0) * 100.0),
        _ => None,
    };
    ScreenMetrics {
        daily_change_pct: quote.and_then(|q| num(q, "change_pct")).map(|c| c * 100.0),
        high_5d: high5,
        drawdown_5d_pct: dd5,
        high_20d: high20,
        drawdown_20d_pct: dd20,
        avg_volume_30d: avg_vol,
        avg_value_traded_30d: avg_val,
        market_cap: quote.and_then(|q| market_cap(q, company)),
        dividend_yield: dividend_yield(price, dps).map(|y| y * 100.0),
        pe: pe_v,
        pe_discount_to_sector: discount,
        trailing_dps: dps,
        avg_dps_5y,
        dividend_growth_5y: growth_5y,
        dividend_consistency_5y: consistency_5y,
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct HistoryGap {
    pub last_bar: Option<String>,
    pub quote_session: Option<String>,
    pub calendar_days: Option<i64>,
    pub stale: bool,
    pub note: Option<String>,
}

/// How far the stored daily bars lag the quote; callers flag or withhold bar-derived numbers when `stale`.
pub fn history_gap(prices: &[Arc<Value>], quote_timestamp: Option<&str>) -> HistoryGap {
    let last = prices.last().and_then(|p| text(p, "trade_date")).map(String::from);
    let session = quote_timestamp.map(date10).filter(|s| !s.is_empty());
    let (Some(l), Some(s)) = (last.clone(), session.clone()) else {
        return HistoryGap {
            stale: last.is_none(),
            note: if last.is_some() { None } else { Some("no daily bars stored".into()) },
            last_bar: last,
            quote_session: session,
            calendar_days: None,
        };
    };
    let days = days_between(&s, &l);
    let stale = days.is_some_and(|d| d > 6);
    HistoryGap {
        note: stale.then(|| format!("daily bars end {l} but the quote is from {s}; indicators built on daily bars describe {l}, not today")),
        last_bar: Some(l),
        quote_session: Some(s),
        calendar_days: days,
        stale,
    }
}

// ---------------------------------------------------------------------------
// Ratios (ratios.ts)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct RatiosJson {
    pub symbol: String,
    pub as_of: Option<String>,
    pub pe: Option<f64>,
    pub pb: Option<f64>,
    pub ps: Option<f64>,
    pub ev_ebitda: Option<f64>,
    pub roe: Option<f64>,
    pub roa: Option<f64>,
    pub debt_equity: Option<f64>,
    pub net_debt_ebitda: Option<f64>,
    pub dividend_yield: Option<f64>,
    pub payout_ratio: Option<f64>,
    pub fcf_yield: Option<f64>,
    pub trailing_dps: Option<f64>,
    pub avg_dps_5y: Option<f64>,
    pub dividend_growth_5y: Option<f64>,
    pub dividend_consistency_5y: Option<f64>,
    pub dividend_years_covered_5y: usize,
    pub normalized_eps: Option<f64>,
    pub normalized_eps_years: Option<usize>,
    pub mid_cycle_pe: Option<f64>,
    pub book_value_per_share: Option<f64>,
    pub source: &'static str,
    pub retrieved_at: String,
}

fn ratio(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(a), Some(b)) if b.abs() > f64::EPSILON => Some(a / b),
        _ => None,
    }
}

/// `company` has symbol; `quote` has price, pe, timestamp.
pub fn compute_ratios_json(company: &Value, quote: Option<&Value>, dividends: &[Arc<Value>], financials: &[Arc<Value>]) -> RatiosJson {
    let as_of = match quote.and_then(|q| text(q, "timestamp")) {
        Some(t) => date10(t),
        None => chrono::Utc::now().format("%Y-%m-%d").to_string(),
    };
    let ttm = ttm_eps(financials);
    let dps = trailing_dps(dividends, &as_of);
    let price = quote.and_then(|q| num(q, "price"));

    let mut annuals: Vec<&Arc<Value>> = financials.iter().filter(|f| lower(text(f, "period_type")) == "annual").collect();
    annuals.sort_by(|a, b| text(a, "period_label").unwrap_or("").cmp(text(b, "period_label").unwrap_or("")));
    let annual: Option<&Value> = annuals.last().map(|a| &***a);
    let an = |k: &str| annual.and_then(|a| num(a, k));

    let mut eps_list: Vec<f64> = annuals.iter().filter_map(|f| num(f, "eps")).collect();
    eps_list.sort_by(|a, b| a.total_cmp(b));
    let normalized_eps = if eps_list.len() < 3 { None } else { Some(round2(eps_list.iter().sum::<f64>() / eps_list.len() as f64)) };
    let normalized_years = if eps_list.len() < 3 { Some(eps_list.len()) } else { None };

    let shares = match (an("net_profit"), an("eps")) {
        (Some(np), Some(e)) if e.abs() > f64::EPSILON => Some(np / e),
        _ => None,
    };
    let per_share = |v: Option<f64>| match (v, shares) {
        (Some(v), Some(s)) if s.abs() > f64::EPSILON => Some(v / s),
        _ => None,
    };
    let bvps = per_share(an("equity"));
    let payout = match (dps, ttm) {
        (Some(d), Some(e)) if e > 0.0 => Some(d / e),
        _ => None,
    };
    let (avg, growth, consistency, covered) = five_year_dps_stats(dividends, &as_of);
    RatiosJson {
        symbol: text(company, "symbol").unwrap_or("").to_string(),
        pe: pe(price, ttm, quote.and_then(|q| num(q, "pe"))),
        pb: ratio(price, bvps),
        ps: ratio(price, per_share(an("revenue"))),
        ev_ebitda: None,
        roe: ratio(an("net_profit"), an("equity")).map(|r| r * 100.0),
        roa: ratio(an("net_profit"), an("assets")).map(|r| r * 100.0),
        debt_equity: ratio(an("debt"), an("equity")),
        net_debt_ebitda: None,
        dividend_yield: dividend_yield(price, dps),
        payout_ratio: payout,
        fcf_yield: ratio(per_share(an("free_cash_flow")), price),
        normalized_eps,
        normalized_eps_years: normalized_years,
        mid_cycle_pe: match (price, normalized_eps) {
            (Some(p), Some(n)) if n > 0.0 => Some(js_round(p / n * 100.0) / 100.0),
            _ => None,
        },
        book_value_per_share: bvps,
        trailing_dps: dps,
        avg_dps_5y: avg,
        dividend_growth_5y: growth,
        dividend_consistency_5y: consistency,
        dividend_years_covered_5y: covered,
        source: "computed",
        retrieved_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        as_of: Some(as_of),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn arcs(v: Vec<Value>) -> Vec<Arc<Value>> {
        v.into_iter().map(Arc::new).collect()
    }
    fn q(label: &str, eps: f64) -> Value {
        json!({"period_type": "quarter", "period_label": label, "eps": eps})
    }
    fn a(label: &str, eps: f64) -> Value {
        json!({"period_type": "annual", "period_label": label, "eps": eps})
    }

    #[test]
    fn ttm_four_consecutive_quarters() {
        let f = arcs(vec![q("Q3 2026", 3.0), q("Q2 2026", 2.0), q("Q1 2026", 1.0), q("Q4 2025", 4.0)]);
        assert_eq!(ttm_eps(&f), Some(10.0));
    }

    #[test]
    fn ttm_annual_plus_ytd_minus_prior() {
        let f = arcs(vec![a("2025", 10.0), q("Q2 2026", 3.0), q("Q1 2026", 2.0), q("Q2 2025", 2.0), q("Q1 2025", 1.0)]);
        assert_eq!(ttm_eps(&f), Some(12.0));
    }

    #[test]
    fn ttm_annual_only_and_none() {
        assert_eq!(ttm_eps(&arcs(vec![a("2024", 5.0), a("2025", 7.0)])), Some(7.0));
        assert_eq!(ttm_eps(&[]), None);
        // quarters older than the latest annual are ignored
        let f = arcs(vec![a("2025", 7.0), q("Q3 2024", 1.0)]);
        assert_eq!(ttm_eps(&f), Some(7.0));
    }

    #[test]
    fn trailing_dps_by_ex_date() {
        let d = arcs(vec![
            json!({"dividend_type": "interim", "dps": 3.5, "ex_date": "2025-11-11", "announced_date": "2025-10-29"}),
            json!({"dividend_type": "final", "dps": 1.0, "announced_date": "2024-01-01"}),
            json!({"dividend_type": "bonus", "dps": 9.0, "ex_date": "2026-01-01"}),
        ]);
        assert_eq!(trailing_dps(&d, "2026-11-01"), Some(3.5));
        assert_eq!(trailing_dps(&d, "2026-11-12"), None);
    }

    #[test]
    fn pe_and_status() {
        assert_eq!(pe(Some(100.0), Some(8.0), None), Some(12.5));
        assert_eq!(pe(Some(100.0), Some(-1.0), Some(9.0)), Some(9.0));
        assert_eq!(pe_status(None, Some(-2.0)), "loss");
        assert_eq!(pe_status(Some(5.0), None), "ok");
    }

    #[test]
    fn trading_status_cases() {
        let t = trading_status(Some("2026-11-01T10:00:00+05:00"), "2026-12-05");
        assert_eq!(t.trading_status, "not_trading");
        assert_eq!(t.days_since_trade, Some(34));
        assert_eq!(trading_status(None, "2026-12-05").trading_status, "unknown");
    }

    #[test]
    fn five_year_stats_two_years() {
        let d = arcs(vec![
            json!({"dividend_type": "final", "dps": 2.0, "announced_date": "2025-03-01"}),
            json!({"dividend_type": "final", "dps": 3.0, "announced_date": "2026-03-01"}),
        ]);
        let (avg, growth, cons, covered) = five_year_dps_stats(&d, "2026-12-05");
        assert_eq!((avg, growth, cons, covered), (Some(2.5), None, Some(1.0), 2));
    }

    #[test]
    fn recent_window_appends_quote() {
        let p = arcs((1..=5).map(|i| json!({"trade_date": format!("2026-12-0{i}"), "close": 10.0 + i as f64})).collect());
        let quote = json!({"price": 20.0, "volume": 5.0});
        let w = recent_window(&p, 5, Some("2026-12-07"), Some(&quote)).expect("window");
        assert_eq!(w.len(), 5);
        assert_eq!(w.last().map(|b| b.close), Some(20.0));
    }
}
