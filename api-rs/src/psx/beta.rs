//! Beta against the KSE-100 rebuilt from its members: trade-to-trade returns, Dimson lag/lead regression, Blume adjustment.
//! Ported from PSX Lens convex/lib/beta.ts. Prices are not corporate-action adjusted, so moves beyond the exchange's price limits are skipped.

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::calendar;
use super::metrics::{js_round, num, text};

pub const BETA_METHOD: &str = "Dimson (lag, same, lead), trade-to-trade daily returns, 1 year, Blume adjusted (0.67 raw + 0.33), vs KSE-100 rebuilt from members";
pub const BETA_WINDOW_DAYS: i64 = 365;
pub const MIN_OBSERVATIONS: usize = 120;
/// A trade-to-trade gap longer than this many sessions says little about co-movement.
const MAX_GAP_SESSIONS: usize = 10;
/// Fewer members than this priced on a session and the rebuilt index skips it.
const MIN_MEMBERS: usize = 30;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bar {
    pub trade_date: String,
    pub close: Option<f64>,
    pub volume: Option<f64>,
}

impl Bar {
    pub fn from_value(v: &Value) -> Bar {
        Bar { trade_date: text(v, "trade_date").unwrap_or("").to_string(), close: num(v, "close"), volume: num(v, "volume") }
    }
}

/// Bars from stored price docs.
pub fn bars_from_docs(docs: &[Arc<Value>]) -> Vec<Bar> {
    docs.iter().map(|d| Bar::from_value(d)).collect()
}

#[derive(Debug, Clone)]
pub struct BenchmarkMember {
    pub symbol: String,
    /// Free-float shares (shares outstanding when free float is unknown).
    pub float_shares: f64,
    pub bars: Vec<Bar>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BenchmarkDay {
    pub date: String,
    pub ret: f64,
    pub members: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BetaResult {
    pub beta: f64,
    pub beta_raw: f64,
    pub r2: f64,
    pub observations: usize,
    pub from: String,
    pub to: String,
}

fn traded(b: &Bar) -> Option<f64> {
    match b.close {
        Some(c) if c > 0.0 && b.volume.is_none_or(|v| v > 0.0) => Some(c),
        _ => None,
    }
}

/// A move the exchange's price limits could not produce over `sessions` sessions.
pub fn implausible_move(prev: f64, next: f64, sessions: usize) -> bool {
    if !(prev > 0.0) || !(next > 0.0) {
        return true;
    }
    let k = sessions.max(1) as f64;
    let pct_limit = 1.105_f64.powf(k);
    let rupees = 1.01 * k;
    let up = (prev * pct_limit).max(prev + rupees);
    let down = (prev / pct_limit).min(prev - rupees);
    next > up || next < down
}

/// The KSE-100's daily returns, rebuilt from its members' closes (free-float value weighted).
pub fn benchmark_returns(members: &[BenchmarkMember]) -> Vec<BenchmarkDay> {
    let mut closes: HashMap<&str, HashMap<&str, f64>> = HashMap::new();
    let mut count: HashMap<&str, usize> = HashMap::new();
    for m in members {
        let mut by_date: HashMap<&str, f64> = HashMap::new();
        for b in &m.bars {
            if let Some(c) = traded(b) {
                by_date.insert(b.trade_date.as_str(), c);
            }
        }
        for d in by_date.keys() {
            *count.entry(d).or_insert(0) += 1;
        }
        closes.insert(m.symbol.as_str(), by_date);
    }
    let mut sessions: Vec<&str> = count.iter().filter(|(_, n)| **n >= MIN_MEMBERS).map(|(d, _)| *d).collect();
    sessions.sort();
    let mut out = Vec::new();
    for i in 1..sessions.len() {
        let (prev, day) = (sessions[i - 1], sessions[i]);
        let (mut w_sum, mut r_sum, mut n) = (0.0, 0.0, 0usize);
        for m in members {
            let c = &closes[m.symbol.as_str()];
            let (Some(&p), Some(&x)) = (c.get(prev), c.get(day)) else { continue };
            if !(m.float_shares > 0.0) || implausible_move(p, x, 1) {
                continue;
            }
            let w = m.float_shares * p;
            w_sum += w;
            r_sum += w * (x / p - 1.0);
            n += 1;
        }
        if n >= MIN_MEMBERS && w_sum > 0.0 {
            out.push(BenchmarkDay { date: day.to_string(), ret: r_sum / w_sum, members: n });
        }
    }
    out
}

/// Solve the normal equations of an OLS fit; None when the regressors are collinear.
pub fn ols(x: &[Vec<f64>], y: &[f64]) -> Option<(Vec<f64>, f64)> {
    let k = x.first()?.len();
    let mut a = vec![vec![0.0_f64; k + 1]; k];
    for (row, yr) in x.iter().zip(y) {
        for i in 0..k {
            for j in 0..k {
                a[i][j] += row[i] * row[j];
            }
            a[i][k] += row[i] * yr;
        }
    }
    for c in 0..k {
        let mut piv = c;
        for r in c + 1..k {
            if a[r][c].abs() > a[piv][c].abs() {
                piv = r;
            }
        }
        if a[piv][c].abs() < 1e-14 {
            return None;
        }
        a.swap(c, piv);
        for r in 0..k {
            if r == c {
                continue;
            }
            let f = a[r][c] / a[c][c];
            for j in c..=k {
                let v = a[c][j];
                a[r][j] -= f * v;
            }
        }
    }
    let coef: Vec<f64> = (0..k).map(|i| a[i][k] / a[i][i]).collect();
    let mean = y.iter().sum::<f64>() / y.len() as f64;
    let (mut ssr, mut sst) = (0.0, 0.0);
    for (row, yr) in x.iter().zip(y) {
        let fit: f64 = row.iter().zip(&coef).map(|(v, c)| v * c).sum();
        ssr += (yr - fit).powi(2);
        sst += (yr - mean).powi(2);
    }
    if !(sst > 0.0) {
        return None;
    }
    Some((coef, 1.0 - ssr / sst))
}

fn round(v: f64, dp: i32) -> f64 {
    let m = 10f64.powi(dp);
    js_round(v * m) / m
}

/// One share's beta against the rebuilt KSE-100, or None when the record is too thin.
pub fn dimson_beta(bars: &[Bar], benchmark: &[BenchmarkDay], as_of: Option<&str>) -> Option<BetaResult> {
    if benchmark.len() < MIN_OBSERVATIONS {
        return None;
    }
    let end: String = as_of.map(String::from).unwrap_or_else(|| benchmark[benchmark.len() - 1].date.clone());
    let start = calendar::add_days(&end, -BETA_WINDOW_DAYS);
    let index: HashMap<&str, usize> = benchmark.iter().enumerate().map(|(i, b)| (b.date.as_str(), i)).collect();
    let mut own: Vec<(&str, f64)> = bars
        .iter()
        .filter_map(|b| traded(b).map(|c| (b.trade_date.as_str(), c)))
        .filter(|(d, _)| *d >= start.as_str() && *d <= end.as_str() && index.contains_key(d))
        .collect();
    own.sort_by(|a, b| a.0.cmp(b.0));

    let mut x: Vec<Vec<f64>> = Vec::new();
    let mut y: Vec<f64> = Vec::new();
    for t in 1..own.len() {
        let i0 = index[own[t - 1].0];
        let i1 = index[own[t].0];
        if i1 < i0 + 1 || i1 - i0 > MAX_GAP_SESSIONS {
            continue;
        }
        let gap = i1 - i0;
        if i0 < 1 || i1 + 1 >= benchmark.len() {
            continue;
        }
        let (p, c) = (own[t - 1].1, own[t].1);
        if implausible_move(p, c, gap) {
            continue;
        }
        let mut same = 1.0;
        for b in &benchmark[i0 + 1..=i1] {
            same *= 1.0 + b.ret;
        }
        x.push(vec![1.0, benchmark[i0].ret, same - 1.0, benchmark[i1 + 1].ret]);
        y.push(c / p - 1.0);
    }
    if y.len() < MIN_OBSERVATIONS {
        return None;
    }
    let (coef, r2) = ols(&x, &y)?;
    let raw = coef[1] + coef[2] + coef[3];
    if !raw.is_finite() {
        return None;
    }
    Some(BetaResult {
        beta: round(0.67 * raw + 0.33, 2),
        beta_raw: round(raw, 2),
        r2: round(r2.max(0.0), 2),
        observations: y.len(),
        from: own[0].0.to_string(),
        to: own[own.len() - 1].0.to_string(),
    })
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BenchmarkCheck {
    pub sessions: usize,
    pub correlation: Option<f64>,
    pub mean_abs_gap_pct: Option<f64>,
}

/// How closely the rebuilt index follows the real one, on the sessions both have. `actual` is (date, daily return).
pub fn benchmark_check(rebuilt: &[BenchmarkDay], actual: &[(String, f64)]) -> BenchmarkCheck {
    let by_date: HashMap<&str, f64> = rebuilt.iter().map(|b| (b.date.as_str(), b.ret)).collect();
    let pairs: Vec<(f64, f64)> = actual.iter().filter_map(|(d, r)| by_date.get(d.as_str()).map(|x| (*x, *r))).collect();
    let n = pairs.len();
    if n < 3 {
        return BenchmarkCheck { sessions: n, correlation: None, mean_abs_gap_pct: None };
    }
    let mx = pairs.iter().map(|p| p.0).sum::<f64>() / n as f64;
    let my = pairs.iter().map(|p| p.1).sum::<f64>() / n as f64;
    let (mut sxy, mut sxx, mut syy, mut gap) = (0.0, 0.0, 0.0, 0.0);
    for (x, yv) in &pairs {
        sxy += (x - mx) * (yv - my);
        sxx += (x - mx).powi(2);
        syy += (yv - my).powi(2);
        gap += (x - yv).abs();
    }
    BenchmarkCheck {
        sessions: n,
        correlation: if sxx > 0.0 && syy > 0.0 { Some(round(sxy / (sxx * syy).sqrt(), 3)) } else { None },
        mean_abs_gap_pct: Some(round(gap / n as f64 * 100.0, 3)),
    }
}

/// The API's beta block for one share, from its screener row (beta_1y, beta_1y_raw, beta_r2, beta_observations); None when there is no beta.
pub fn beta_block(row: Option<&Value>) -> Option<Value> {
    let row = row?;
    let b = num(row, "beta_1y")?;
    let r2 = num(row, "beta_r2");
    Some(json!({
        "value": b,
        "raw": num(row, "beta_1y_raw"),
        "r2": r2,
        "observations": row.get("beta_observations").filter(|v| !v.is_null()),
        "label": if b < 0.8 { "moves less than the market" } else if b <= 1.2 { "moves with the market" } else { "moves more than the market" },
        "reliability": r2.map(|r| if r >= 0.3 { "good" } else if r >= 0.1 { "fair" } else { "weak" }),
        "reliability_note": if r2.is_some_and(|r| r < 0.1) { Some("The market explains little of this share's day to day moves, so read the beta loosely.") } else { None },
        "benchmark": "KSE-100 (daily returns rebuilt from its members, free-float weighted)",
        "window": "1 year",
        "method": BETA_METHOD,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(i: usize) -> String {
        calendar::add_days("2025-01-01", i as i64)
    }

    /// Deterministic pseudo-random returns in about [-0.02, 0.02].
    fn rets(n: usize, seed: u64) -> Vec<f64> {
        let mut s = seed;
        (0..n)
            .map(|_| {
                s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                ((s >> 33) as f64 / (1u64 << 31) as f64 - 0.5) * 0.04
            })
            .collect()
    }

    #[test]
    fn implausible_cases() {
        assert!(!implausible_move(100.0, 109.0, 1));
        assert!(implausible_move(100.0, 120.0, 1));
        assert!(!implausible_move(5.0, 5.9, 1)); // Rs 1 rule on cheap shares
        assert!(implausible_move(100.0, 80.0, 1));
        assert!(implausible_move(0.0, 5.0, 1));
        assert!(!implausible_move(100.0, 120.0, 3));
    }

    #[test]
    fn benchmark_from_members() {
        let n = 5;
        let members: Vec<BenchmarkMember> = (0..35)
            .map(|m| BenchmarkMember {
                symbol: format!("S{m}"),
                float_shares: 1000.0,
                bars: (0..n)
                    .map(|i| Bar { trade_date: date(i), close: Some(100.0 * 1.01f64.powi(i as i32)), volume: Some(10.0) })
                    .collect(),
            })
            .collect();
        let b = benchmark_returns(&members);
        assert_eq!(b.len(), n - 1);
        assert!((b[0].ret - 0.01).abs() < 1e-9);
        assert_eq!(b[0].members, 35);
        // too few members: no sessions
        assert!(benchmark_returns(&members[..10]).is_empty());
    }

    #[test]
    fn dimson_recovers_beta() {
        let n = 300;
        let mkt = rets(n, 7);
        let noise = rets(n, 99);
        let bench: Vec<BenchmarkDay> = (0..n).map(|i| BenchmarkDay { date: date(i), ret: mkt[i], members: 100 }).collect();
        let mut px = 100.0;
        let bars: Vec<Bar> = (0..n)
            .map(|i| {
                if i > 0 {
                    px *= 1.0 + 1.5 * mkt[i] + 0.1 * noise[i];
                }
                Bar { trade_date: date(i), close: Some(px), volume: Some(100.0) }
            })
            .collect();
        let r = dimson_beta(&bars, &bench, None).expect("beta");
        assert!((r.beta_raw - 1.5).abs() < 0.15, "raw {}", r.beta_raw);
        assert!(r.r2 > 0.8);
        assert!(dimson_beta(&bars, &bench[..50], None).is_none());
    }

    #[test]
    fn check_and_block() {
        let rebuilt: Vec<BenchmarkDay> = (0..5).map(|i| BenchmarkDay { date: date(i), ret: i as f64 / 100.0, members: 40 }).collect();
        let actual: Vec<(String, f64)> = (0..5).map(|i| (date(i), i as f64 / 100.0)).collect();
        let c = benchmark_check(&rebuilt, &actual);
        assert_eq!(c.sessions, 5);
        assert_eq!(c.correlation, Some(1.0));
        assert_eq!(c.mean_abs_gap_pct, Some(0.0));
        let blk = beta_block(Some(&json!({"beta_1y": 1.3, "beta_r2": 0.05}))).expect("block");
        assert_eq!(blk["label"], "moves more than the market");
        assert_eq!(blk["reliability"], "weak");
        assert!(beta_block(Some(&json!({}))).is_none());
    }
}
