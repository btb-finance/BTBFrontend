//! Comparative and historical context for the research packet: peers, sector, dividend sustainability, liquidity, percentiles, corporate actions, event flags.
//! Ported from PSX Lens convex/lib/research.ts (itself from backend/src/context.rs). Evidence only, never a signal; fields are null when inputs are absent.
//! Inputs are stored docs (`Value`) with PSX Lens field names; price lists are oldest first. Loose result objects are returned as `Value`.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::calendar;
use super::metrics::{days_between, num, round2, text};

const EPS: f64 = f64::EPSILON;

fn norm(s: Option<&str>) -> String {
    s.unwrap_or("").to_lowercase()
}

/// Sector statistics (median_pe etc.); company_count is the number of peers.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SectorStats {
    pub median_pe: Option<f64>,
    pub median_pb: Option<f64>,
    pub median_roe: Option<f64>,
    pub median_dividend_yield: Option<f64>,
    pub company_count: Option<i64>,
}

impl SectorStats {
    pub fn from_value(v: &Value) -> SectorStats {
        SectorStats {
            median_pe: num(v, "median_pe"),
            median_pb: num(v, "median_pb"),
            median_roe: num(v, "median_roe"),
            median_dividend_yield: num(v, "median_dividend_yield"),
            company_count: num(v, "company_count").map(|c| c as i64),
        }
    }
}

fn pct_change(from: f64, to: f64) -> Option<f64> {
    if from.abs() < EPS { None } else { Some(round2((to / from - 1.0) * 100.0)) }
}

fn window_return(closes: &[f64], n: usize) -> Option<f64> {
    if closes.len() <= n {
        return None;
    }
    pct_change(closes[closes.len() - 1 - n], closes[closes.len() - 1])
}

fn percentile_of(sample: &[f64], value: f64) -> Option<f64> {
    let usable: Vec<f64> = sample.iter().copied().filter(|v| v.is_finite()).collect();
    if usable.len() < 20 {
        return None;
    }
    let below = usable.iter().filter(|v| **v < value).count();
    Some(round2(below as f64 / usable.len() as f64 * 100.0))
}

fn median(values: &[f64]) -> Option<f64> {
    let mut v: Vec<f64> = values.iter().copied().filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let mid = v.len() / 2;
    Some(if v.len() % 2 == 0 { (v[mid - 1] + v[mid]) / 2.0 } else { v[mid] })
}

fn premium(value: Option<f64>, benchmark: Option<f64>) -> Option<f64> {
    match (value, benchmark) {
        (Some(v), Some(b)) if b.abs() > EPS => Some(round2((v / b - 1.0) * 100.0)),
        _ => None,
    }
}

fn closes_of(prices: &[Arc<Value>]) -> Vec<f64> {
    prices.iter().map(|p| num(p, "close").unwrap_or(f64::NAN)).collect()
}

// ---------------------------------------------------------------------------
// 1. Peer-relative performance
// ---------------------------------------------------------------------------

const WINDOWS: [(&str, usize); 5] = [("1d", 1), ("5d", 5), ("20d", 20), ("50d", 50), ("1y", 250)];

fn volume_ratio(prices: &[Arc<Value>]) -> Option<f64> {
    if prices.len() < 21 {
        return None;
    }
    let last = num(&prices[prices.len() - 1], "volume")?;
    let vols: Vec<f64> = prices[prices.len() - 21..prices.len() - 1].iter().filter_map(|p| num(p, "volume")).collect();
    if vols.is_empty() {
        return None;
    }
    let avg = vols.iter().sum::<f64>() / vols.len() as f64;
    if avg <= 0.0 { None } else { Some(round2(last / avg)) }
}

/// One share's own figures for comparing it with peers: window returns, the day's volume over its 20-day average, and the median rupee turnover of its last 20 sessions.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PeerFigures {
    pub returns: BTreeMap<String, Option<f64>>,
    pub volume_ratio: Option<f64>,
    pub median_value_20: Option<f64>,
}

pub fn peer_figures(prices: &[Arc<Value>]) -> PeerFigures {
    let closes = closes_of(prices);
    let mut returns = BTreeMap::new();
    for (label, n) in WINDOWS {
        returns.insert(label.to_string(), window_return(&closes, n));
    }
    let mut vals: Vec<f64> = Vec::new();
    for p in prices.iter().rev() {
        if vals.len() >= 20 {
            break;
        }
        let val = num(p, "value_traded").or_else(|| num(p, "volume").map(|v| v * num(p, "close").unwrap_or(f64::NAN)));
        if let Some(v) = val {
            vals.push(v);
        }
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    PeerFigures { returns, volume_ratio: volume_ratio(prices), median_value_20: if vals.is_empty() { None } else { Some(vals[vals.len() / 2]) } }
}

/// Peer-relative performance from the peers' stored figures.
pub fn peer_relative_from(prices: &[Arc<Value>], peers: &[PeerFigures]) -> Value {
    let closes = closes_of(prices);
    let ret_of = |p: &PeerFigures, label: &str| p.returns.get(label).copied().flatten();
    let mut windows = Vec::new();
    for (label, n) in WINDOWS {
        let mine = window_return(&closes, n);
        let peer_returns: Vec<f64> = peers.iter().filter_map(|p| ret_of(p, label)).collect();
        let med = median(&peer_returns);
        windows.push(json!({
            "window": label,
            "symbol_return_pct": mine,
            "peer_median_return_pct": med,
            "excess_pct": match (mine, med) { (Some(a), Some(b)) => Some(round2(a - b)), _ => None },
            "peers_compared": peer_returns.len(),
        }));
    }
    let my_ratio = volume_ratio(prices);
    let peer_ratios: Vec<f64> = peers.iter().filter_map(|p| p.volume_ratio).collect();
    let peer_med = median(&peer_ratios);
    let mine50 = window_return(&closes, 50);
    let sample50: Vec<f64> = peers.iter().filter_map(|p| ret_of(p, "50d")).collect();
    let rs = match mine50 {
        Some(m) if sample50.len() >= 20 => percentile_of(&sample50, m),
        _ => None,
    };
    json!({
        "peer_count": peers.len(),
        "windows": windows,
        "relative_volume_vs_peers": match (my_ratio, peer_med) { (Some(a), Some(b)) if b > 0.0 => Some(round2(a / b)), _ => None },
        "relative_strength_percentile": rs,
        "note": "returns are price-only and unadjusted for corporate actions; see corporate_action_integrity",
    })
}

/// Peer-relative performance from the peers' raw price lists.
pub fn peer_relative(prices: &[Arc<Value>], peers: &[Vec<Arc<Value>>]) -> Value {
    let figs: Vec<PeerFigures> = peers.iter().map(|p| peer_figures(p)).collect();
    peer_relative_from(prices, &figs)
}

// ---------------------------------------------------------------------------
// 2. Sector-relative valuation
// ---------------------------------------------------------------------------

/// Year-on-year change in annual EPS (previous year must be positive).
pub fn earnings_growth(financials: &[Arc<Value>]) -> Option<f64> {
    let mut annuals: Vec<(&str, f64)> = financials
        .iter()
        .filter(|f| norm(text(f, "period_type")) == "annual")
        .filter_map(|f| Some((text(f, "period_label").unwrap_or(""), num(f, "eps")?)))
        .collect();
    annuals.sort_by(|a, b| a.0.cmp(b.0));
    if annuals.len() < 2 {
        return None;
    }
    let prev = annuals[annuals.len() - 2].1;
    let last = annuals[annuals.len() - 1].1;
    if prev <= 0.0 { None } else { pct_change(prev, last) }
}

pub fn sector_relative(
    pe: Option<f64>,
    dividend_yield: Option<f64>,
    pb: Option<f64>,
    roe: Option<f64>,
    eps_growth: Option<f64>,
    stats: Option<&SectorStats>,
    peer_eps_growth: &[f64],
) -> Value {
    let med_pe = stats.and_then(|s| s.median_pe);
    let med_yield = stats.and_then(|s| s.median_dividend_yield);
    let med_pb = stats.and_then(|s| s.median_pb);
    let med_roe = stats.and_then(|s| s.median_roe);
    let med_growth = median(peer_eps_growth);
    let gap = |a: Option<f64>, b: Option<f64>| match (a, b) {
        (Some(a), Some(b)) => Some(round2(a - b)),
        _ => None,
    };
    json!({
        "pe": pe,
        "sector_median_pe": med_pe,
        "pe_premium_pct": premium(pe, med_pe),
        "dividend_yield": dividend_yield,
        "sector_median_dividend_yield": med_yield,
        "dividend_yield_premium_pct": premium(dividend_yield, med_yield),
        "pb": pb,
        "sector_median_pb": med_pb,
        "pb_premium_pct": premium(pb, med_pb),
        "roe": roe,
        "sector_median_roe": med_roe,
        "roe_gap_pp": gap(roe, med_roe),
        "earnings_growth_pct": eps_growth,
        "sector_median_earnings_growth_pct": med_growth,
        "earnings_growth_gap_pp": gap(eps_growth, med_growth),
        "peers_in_median": stats.and_then(|s| s.company_count),
    })
}

// ---------------------------------------------------------------------------
// 3. Dividend sustainability
// ---------------------------------------------------------------------------

fn is_cash(d: &Value) -> bool {
    let t = norm(text(d, "dividend_type"));
    t != "bonus" && t != "right"
}

/// JS `Number.parseInt(s, 10)`.
fn parse_int(s: &str) -> Option<i64> {
    let t = s.trim_start();
    let (neg, rest) = match t.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let n: i64 = digits.parse().ok()?;
    Some(if neg { -n } else { n })
}

fn dividend_year(d: &Value) -> Option<i64> {
    if let Some(fy) = text(d, "fiscal_year").filter(|s| !s.is_empty())
        && let Some(n) = parse_int(fy)
    {
        return Some(n);
    }
    text(d, "announced_date").and_then(|a| a.get(..4)).and_then(|s| s.parse().ok())
}

fn dps_by_year(dividends: &[Arc<Value>], special: bool) -> Vec<(i64, f64)> {
    let mut acc: BTreeMap<i64, f64> = BTreeMap::new();
    for d in dividends {
        if !is_cash(d) {
            continue;
        }
        if (norm(text(d, "dividend_type")) == "special") != special {
            continue;
        }
        if let (Some(y), Some(v)) = (dividend_year(d), num(d, "dps")) {
            *acc.entry(y).or_insert(0.0) += v;
        }
    }
    acc.into_iter().collect()
}

fn growth_over(series: &[(i64, f64)], years: usize) -> Option<f64> {
    if series.len() <= years {
        return None;
    }
    let start = series[series.len() - 1 - years].1;
    let end = series[series.len() - 1].1;
    if start <= 0.0 {
        return None;
    }
    Some(round2(((end / start).powf(1.0 / years as f64) - 1.0) * 100.0))
}

fn latest_annual(financials: &[Arc<Value>]) -> Option<&Value> {
    let mut annuals: Vec<&Arc<Value>> = financials.iter().filter(|f| norm(text(f, "period_type")) == "annual").collect();
    annuals.sort_by(|a, b| text(a, "period_label").unwrap_or("").cmp(text(b, "period_label").unwrap_or("")));
    annuals.last().map(|a| &***a)
}

pub fn dividend_sustainability(dividends: &[Arc<Value>], financials: &[Arc<Value>], as_of: &str) -> Value {
    let ordinary = dps_by_year(dividends, false);
    let years: Vec<i64> = ordinary.iter().map(|(y, _)| *y).collect();

    let mut consecutive = 0;
    if let Some(&last) = years.last() {
        let mut y = last;
        while years.contains(&y) {
            consecutive += 1;
            y -= 1;
        }
    }

    let as_of_year: i64 = as_of.get(..4).and_then(|s| s.parse().ok()).unwrap_or(0);
    let mut cuts = Vec::new();
    for w in ordinary.windows(2) {
        let (py, pv) = w[0];
        let (cy, cv) = w[1];
        if cy == py + 1 && cv < pv && pv > 0.0 {
            cuts.push(json!({
                "fiscal_year": cy,
                "fiscal_year_complete": cy < as_of_year,
                "from_dps": pv,
                "to_dps": cv,
                "change_pct": round2((cv / pv - 1.0) * 100.0),
            }));
        }
    }
    let mut omissions: Vec<i64> = Vec::new();
    if let (Some(&lo), Some(&hi)) = (years.first(), years.last()) {
        for y in lo..=hi {
            if !years.contains(&y) {
                omissions.push(y);
            }
        }
    }

    let cutoff = calendar::add_days(as_of, -365);
    let ttm = |special: bool| -> Option<f64> {
        let mut total = 0.0;
        for d in dividends {
            if !is_cash(d) || (norm(text(d, "dividend_type")) == "special") != special {
                continue;
            }
            let Some(ann) = text(d, "announced_date").filter(|a| !a.is_empty()) else { continue };
            if !(ann >= cutoff.as_str() && ann <= as_of) {
                continue;
            }
            if let Some(v) = num(d, "dps") {
                total += v;
            }
        }
        if total > 0.0 { Some(round2(total)) } else { None }
    };
    let ord_ttm = ttm(false);
    let spec_ttm = ttm(true);
    let o = ord_ttm.unwrap_or(0.0);
    let s = spec_ttm.unwrap_or(0.0);
    let dependency = if o + s > 0.0 { Some(round2(s / (o + s) * 100.0)) } else { None };

    let total_ttm = o + s;
    let annual = latest_annual(financials);
    let per_share = |total: Option<f64>| -> Option<f64> {
        let a = annual?;
        let (eps, pat) = (num(a, "eps")?, num(a, "net_profit")?);
        if pat.abs() < EPS || eps.abs() < EPS {
            return None;
        }
        let shares = pat / eps;
        if shares.abs() < EPS {
            return None;
        }
        Some(total? / shares)
    };
    let cover = |v: Option<f64>| match v {
        Some(v) if total_ttm > 0.0 => Some(round2(v / total_ttm)),
        _ => None,
    };
    let an = |k: &str| annual.and_then(|a| num(a, k));

    json!({
        "fiscal_years_observed": years,
        "consecutive_years_paid": consecutive,
        "years_paid": ordinary.len(),
        "dps_growth_3y_pct": growth_over(&ordinary, 3),
        "dps_growth_5y_pct": growth_over(&ordinary, 5),
        "cuts": cuts,
        "omissions": omissions,
        "ordinary_dps_ttm": ord_ttm,
        "special_dps_ttm": spec_ttm,
        "special_dependency_pct": dependency,
        "earnings_coverage": cover(an("eps")),
        "operating_cash_flow_coverage": cover(per_share(an("operating_cash_flow"))),
        "free_cash_flow_coverage": cover(per_share(an("free_cash_flow"))),
        "coverage_note": "null coverage means the cash-flow statement has not been ingested for this company, not that the dividend is uncovered",
        "note": "fiscal years come from the filing period, not the announcement date",
    })
}

// ---------------------------------------------------------------------------
// 4. Liquidity quality
// ---------------------------------------------------------------------------

fn values_of(prices: &[Arc<Value>], n: usize) -> Vec<f64> {
    let mut out = Vec::new();
    for p in prices.iter().rev() {
        if out.len() >= n {
            break;
        }
        if let Some(v) = num(p, "value_traded") {
            out.push(v);
        } else if let Some(v) = num(p, "volume") {
            out.push(v * num(p, "close").unwrap_or(f64::NAN));
        }
    }
    out
}

fn mean_r2(v: &[f64]) -> Option<f64> {
    if v.is_empty() { None } else { Some(round2(v.iter().sum::<f64>() / v.len() as f64)) }
}

pub fn liquidity_quality(prices: &[Arc<Value>], shares_outstanding: Option<f64>, peer_median_values: &[f64]) -> Value {
    let v20 = values_of(prices, 20);
    let v50 = values_of(prices, 50);
    let window20 = &prices[prices.len().saturating_sub(20)..];
    let zero = |w: &[Arc<Value>]| w.iter().filter(|p| num(p, "volume").unwrap_or(0.0) <= 0.0).count();
    let zero20 = zero(window20);
    let zero50 = zero(&prices[prices.len().saturating_sub(50)..]);

    let mut turnover = None;
    if let Some(sh) = shares_outstanding
        && sh > 0.0
        && !window20.is_empty()
    {
        let vols: Vec<f64> = window20.iter().filter_map(|p| num(p, "volume")).collect();
        turnover = mean_r2(&vols).map(|avg| round2(avg / sh * 100.0));
    }
    let my_median = median(&v20);
    let percentile = my_median.and_then(|m| percentile_of(peer_median_values, m));

    json!({
        "sessions_examined": prices.len().min(50),
        "median_value_traded_20d": my_median,
        "median_value_traded_50d": median(&v50),
        "avg_value_traded_20d": mean_r2(&v20),
        "avg_value_traded_50d": mean_r2(&v50),
        "turnover_pct_20d": turnover,
        "trading_days_pct_20d": if window20.is_empty() { None } else { Some(round2((window20.len() - zero20) as f64 / window20.len() as f64 * 100.0)) },
        "zero_volume_days_20d": zero20,
        "zero_volume_days_50d": zero50,
        "liquidity_percentile_in_sector": percentile,
        "currency": "PKR",
    })
}

// ---------------------------------------------------------------------------
// 5 and 6. Historical percentiles
// ---------------------------------------------------------------------------

fn rsi_series(closes: &[f64], period: usize) -> Vec<f64> {
    if closes.len() <= period + 1 {
        return Vec::new();
    }
    let deltas: Vec<f64> = closes.windows(2).map(|w| w[1] - w[0]).collect();
    let p = period as f64;
    let mut gain = deltas[..period].iter().map(|d| d.max(0.0)).sum::<f64>() / p;
    let mut loss = deltas[..period].iter().map(|d| (-d).max(0.0)).sum::<f64>() / p;
    let mut out = Vec::new();
    for d in &deltas[period..] {
        gain = (gain * (p - 1.0) + d.max(0.0)) / p;
        loss = (loss * (p - 1.0) + (-d).max(0.0)) / p;
        out.push(if loss <= EPS { 100.0 } else { 100.0 - 100.0 / (1.0 + gain / loss) });
    }
    out
}

fn volatility_series(closes: &[f64]) -> Vec<f64> {
    let n = 20;
    if closes.len() <= n + 1 {
        return Vec::new();
    }
    let rets: Vec<f64> = closes.windows(2).map(|w| if w[0] > 0.0 { (w[1] / w[0]).ln() } else { 0.0 }).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + n <= rets.len() {
        let w = &rets[i..i + n];
        let m = w.iter().sum::<f64>() / n as f64;
        let var = w.iter().map(|r| (r - m).powi(2)).sum::<f64>() / n as f64;
        out.push(var.sqrt() * 252f64.sqrt() * 100.0);
        i += 1;
    }
    out
}

fn extremes(prices: &[Arc<Value>], n: usize) -> (Option<f64>, Option<f64>) {
    let slice = &closes_of(&prices[prices.len().saturating_sub(n)..]);
    if slice.is_empty() {
        return (None, None);
    }
    (Some(slice.iter().copied().fold(f64::NEG_INFINITY, f64::max)), Some(slice.iter().copied().fold(f64::INFINITY, f64::min)))
}

fn take_last(xs: &[f64], n: usize) -> &[f64] {
    &xs[xs.len().saturating_sub(n)..]
}

pub fn historical_context(prices: &[Arc<Value>]) -> Value {
    let closes = closes_of(prices);
    let last = closes.last().copied();
    let year = take_last(&closes, 250);
    let vols: Vec<f64> = prices[prices.len().saturating_sub(250)..].iter().filter_map(|p| num(p, "volume")).collect();
    let rsi = rsi_series(&closes, 14);
    let vol = volatility_series(&closes);

    let (h20, l20) = extremes(prices, 20);
    let (h52, l52) = extremes(prices, 250);
    let dist = |target: Option<f64>| match (last, target) {
        (Some(l), Some(t)) if t.abs() > EPS => Some(round2((l / t - 1.0) * 100.0)),
        _ => None,
    };
    let last_vol = prices.last().and_then(|p| num(p, "volume"));
    json!({
        "lookback_sessions": year.len(),
        "price_percentile_1y": last.and_then(|l| percentile_of(year, l)),
        "volume_percentile_1y": last_vol.and_then(|v| percentile_of(&vols, v)),
        "rsi_percentile_1y": rsi.last().and_then(|r| percentile_of(take_last(&rsi, 250), *r)),
        "volatility_percentile_1y": vol.last().and_then(|v| percentile_of(take_last(&vol, 250), *v)),
        "distance_from_20d_high_pct": dist(h20),
        "distance_from_20d_low_pct": dist(l20),
        "distance_from_52w_high_pct": dist(h52),
        "distance_from_52w_low_pct": dist(l52),
        "note": "percentiles are against this stock's own trailing year, so they say whether a reading is unusual for it - not whether it is cheap",
    })
}

// ---------------------------------------------------------------------------
// 7. Corporate-action integrity
// ---------------------------------------------------------------------------

fn factor_for(kind: &str, pct: Option<f64>) -> Option<f64> {
    let pct = pct?;
    if (kind == "bonus" || kind == "split") && pct > 0.0 { Some(round2(1.0 / (1.0 + pct / 100.0))) } else { None }
}

const DILUTIVE: [&str; 7] = ["bonus", "split", "right", "subdivision", "consolidation", "merger", "demerger"];

#[derive(Debug, Clone, Serialize)]
struct Found {
    kind: String,
    ex_date: Option<String>,
    ratio_or_percent: Option<f64>,
    implied_price_factor: Option<f64>,
    sessions_ago: Option<i64>,
}

/// `dividends` are stored dividend docs, `actions` stored corporate-action docs (action_type, effective_date, event_date, details).
pub fn action_integrity(dividends: &[Arc<Value>], actions: &[Arc<Value>], as_of: &str) -> Value {
    let mut found: Vec<Found> = Vec::new();
    let recent = |ex: Option<&str>| -> Option<i64> {
        let days = days_between(as_of, ex?)?;
        if days > 400 || days < 0 { None } else { Some(days) }
    };

    for d in dividends {
        let t = norm(text(d, "dividend_type"));
        if t != "bonus" && t != "right" {
            continue;
        }
        let ex = text(d, "ex_date").or(text(d, "book_closure_from"));
        let Some(days) = recent(ex) else { continue };
        let kind = if t == "bonus" { "bonus" } else { "rights" };
        let pct = num(d, "percent");
        found.push(Found { kind: kind.into(), ex_date: ex.map(String::from), ratio_or_percent: pct, implied_price_factor: factor_for(kind, pct), sessions_ago: Some(days) });
    }

    for a in actions {
        let ex = text(a, "effective_date").or(text(a, "event_date"));
        let Some(days) = recent(ex) else { continue };
        let kind = norm(text(a, "action_type"));
        if !DILUTIVE.iter().any(|d| kind.contains(d)) {
            continue;
        }
        let ratio = ["ratio", "percent", "percent_of_par", "pct"].iter().find_map(|k| a.get("details").and_then(|d| num(d, k)).filter(|v| v.is_finite()));
        let factor = factor_for(&kind, ratio);
        found.push(Found { kind, ex_date: ex.map(String::from), ratio_or_percent: ratio, implied_price_factor: factor, sessions_ago: Some(days) });
    }
    found.sort_by_key(|f| f.sessions_ago.unwrap_or(i64::MAX));
    let mut deduped: Vec<Found> = Vec::new();
    for a in found {
        if let Some(p) = deduped.last()
            && p.kind == a.kind
            && p.ex_date == a.ex_date
            && p.ratio_or_percent == a.ratio_or_percent
        {
            continue;
        }
        deduped.push(a);
    }
    let within = |d: i64| deduped.iter().any(|a| a.sessions_ago.is_some_and(|s| s <= d));
    let a20 = within(30);
    let a50 = within(72);
    json!({
        "prices_adjusted": false,
        "affects_20d_window": a20,
        "affects_50d_window": a50,
        "affects_1y_window": !deduped.is_empty(),
        "actions_in_1y": deduped,
        "warning": if a20 || a50 { Some("a bonus, split or rights issue falls inside a technical window; drawdowns and moving-average distances across it are mechanical, not price action") } else { None },
        "note": "PSX end-of-day prices are stored as printed and are NOT corporate-action adjusted",
    })
}

// ---------------------------------------------------------------------------
// 8. Machine-readable event flags
// ---------------------------------------------------------------------------

fn flag(event: &str, date: Option<&str>, as_of: &str, window: i64, detail: Option<String>) -> Value {
    let days = date.and_then(|d| days_between(as_of, d));
    let occurred = days.is_some_and(|d| d >= 0 && d <= window);
    json!({
        "event": event,
        "occurred": occurred,
        "date": if occurred { date } else { None },
        "days_ago": if occurred { days } else { None },
        "detail": if occurred { detail } else { None },
    })
}

fn latest_matching(anns: &[Arc<Value>], needles: &[&str]) -> Option<(String, String)> {
    let mut best: Option<&Value> = None;
    for a in anns {
        let hay = format!("{} {}", text(a, "title").unwrap_or(""), text(a, "category").unwrap_or("")).to_lowercase().replace(['_', '-'], " ");
        if !needles.iter().any(|n| hay.contains(n)) {
            continue;
        }
        let date = text(a, "announcement_date").unwrap_or("");
        if best.is_none_or(|b| date > text(b, "announcement_date").unwrap_or("")) {
            best = Some(a);
        }
    }
    best.map(|b| (text(b, "announcement_date").unwrap_or("").to_string(), text(b, "title").unwrap_or("").to_string()))
}

/// The item with the greatest key (first wins ties); items without a key are skipped.
fn max_by_date<'a, T>(items: &'a [T], key: impl Fn(&'a T) -> Option<&'a str>) -> Option<&'a T> {
    let mut best: Option<(&T, &str)> = None;
    for it in items {
        let Some(k) = key(it) else { continue };
        if best.is_none_or(|(_, bk)| k > bk) {
            best = Some((it, k));
        }
    }
    best.map(|b| b.0)
}

/// `announcements` have title, category, announcement_date; `dividends` are stored dividend docs.
pub fn event_flags(announcements: &[Arc<Value>], dividends: &[Arc<Value>], as_of: &str, window: i64) -> Value {
    let earnings = latest_matching(announcements, &["financial result", "quarterly report", "annual report", "half year", "period ended", "accounts"]);
    let material = latest_matching(announcements, &["material information", "price sensitive", "clarification"]);
    let mgmt = latest_matching(announcements, &["appointment", "resignation", "chief executive", "director", "management change", "board of directors"]);

    let cash_divs: Vec<&Value> = dividends.iter().map(|d| &**d).filter(|d| is_cash(d)).collect();
    let latest_cash = max_by_date(&cash_divs, |d| text(d, "announced_date"));
    let ex_cands: Vec<(&str, &Value)> = cash_divs.iter().filter_map(|d| Some((text(d, "ex_date").or(text(d, "book_closure_from"))?, *d))).collect();
    let latest_ex = max_by_date(&ex_cands, |x| Some(x.0));
    let typed = |t: &str| -> Vec<&Value> { dividends.iter().map(|d| &**d).filter(|d| norm(text(d, "dividend_type")) == t).collect() };
    let bonus_all = typed("bonus");
    let rights_all = typed("right");
    let bonus = max_by_date(&bonus_all, |d| text(d, "announced_date"));
    let rights = max_by_date(&rights_all, |d| text(d, "announced_date"));

    let rs = |d: Option<&&Value>| d.and_then(|d| num(d, "dps")).map(|v| format!("Rs {v} per share"));
    let pc = |d: Option<&&Value>| d.and_then(|d| num(d, "percent")).map(|v| format!("{v}%"));
    let flags = vec![
        flag("earnings_release", earnings.as_ref().map(|e| e.0.as_str()), as_of, window, earnings.as_ref().map(|e| e.1.clone())),
        flag("dividend_declaration", latest_cash.and_then(|d| text(d, "announced_date")), as_of, window, rs(latest_cash)),
        flag("ex_dividend", latest_ex.map(|x| x.0), as_of, window, rs(latest_ex.map(|x| &x.1))),
        flag("bonus_issue", bonus.and_then(|d| text(d, "announced_date")), as_of, window, pc(bonus)),
        flag("rights_issue", rights.and_then(|d| text(d, "announced_date")), as_of, window, pc(rights)),
        flag("material_announcement", material.as_ref().map(|e| e.0.as_str()), as_of, window, material.as_ref().map(|e| e.1.clone())),
        flag("management_change", mgmt.as_ref().map(|e| e.0.as_str()), as_of, window, mgmt.as_ref().map(|e| e.1.clone())),
    ];
    json!({
        "window_days": window,
        "flags": flags,
        "note": "occurred:false means no such event was found in the window, which is not the same as confirming none happened - see freshness for announcement coverage",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bars(closes: &[f64]) -> Vec<Arc<Value>> {
        closes
            .iter()
            .enumerate()
            .map(|(i, c)| Arc::new(json!({"trade_date": calendar::add_days("2026-01-01", i as i64), "close": c, "volume": 100.0 + i as f64})))
            .collect()
    }

    #[test]
    fn peer_figures_returns() {
        let closes: Vec<f64> = (0..30).map(|i| 100.0 + i as f64).collect();
        let f = peer_figures(&bars(&closes));
        assert_eq!(f.returns["1d"], Some(round2((129.0 / 128.0 - 1.0) * 100.0)));
        assert_eq!(f.returns["5d"], Some(round2((129.0 / 124.0 - 1.0) * 100.0)));
        assert_eq!(f.returns["50d"], None);
        assert!(f.volume_ratio.is_some());
        assert!(f.median_value_20.is_some());
    }

    #[test]
    fn peer_relative_excess() {
        let mine = bars(&(0..30).map(|i| 100.0 + i as f64).collect::<Vec<_>>());
        let mut peer = PeerFigures::default();
        peer.returns.insert("1d".into(), Some(0.5));
        let v = peer_relative_from(&mine, &[peer]);
        assert_eq!(v["windows"][0]["peers_compared"], 1);
        assert_eq!(v["windows"][0]["excess_pct"], json!(round2(round2((129.0 / 128.0 - 1.0) * 100.0) - 0.5)));
        assert_eq!(v["peer_count"], 1);
    }

    #[test]
    fn growth_and_sector() {
        let f: Vec<Arc<Value>> = vec![
            Arc::new(json!({"period_type": "annual", "period_label": "2024", "eps": 10.0})),
            Arc::new(json!({"period_type": "annual", "period_label": "2025", "eps": 12.0})),
        ];
        assert_eq!(earnings_growth(&f), Some(20.0));
        let stats = SectorStats { median_pe: Some(10.0), ..Default::default() };
        let v = sector_relative(Some(12.0), None, None, None, Some(20.0), Some(&stats), &[10.0, 20.0]);
        assert_eq!(v["pe_premium_pct"], json!(20.0));
        assert_eq!(v["sector_median_earnings_growth_pct"], json!(15.0));
    }

    #[test]
    fn sustainability_basics() {
        let d: Vec<Arc<Value>> = vec![
            Arc::new(json!({"dividend_type": "final", "dps": 4.0, "fiscal_year": "2023", "announced_date": "2024-03-01"})),
            Arc::new(json!({"dividend_type": "final", "dps": 2.0, "fiscal_year": "2024", "announced_date": "2025-03-01"})),
        ];
        let v = dividend_sustainability(&d, &[], "2026-12-05");
        assert_eq!(v["consecutive_years_paid"], 2);
        assert_eq!(v["cuts"][0]["change_pct"], json!(-50.0));
    }

    #[test]
    fn flags_and_integrity() {
        let d: Vec<Arc<Value>> = vec![Arc::new(json!({"dividend_type": "bonus", "percent": 25.0, "ex_date": "2026-11-20", "announced_date": "2026-11-01"}))];
        let v = action_integrity(&d, &[], "2026-12-05");
        assert_eq!(v["affects_20d_window"], true);
        assert_eq!(v["actions_in_1y"][0]["implied_price_factor"], json!(0.8));
        let e = event_flags(&[], &d, "2026-12-05", 60);
        assert_eq!(e["flags"][3]["occurred"], true);
        assert_eq!(e["flags"][3]["detail"], "25%");
    }
}
