//! Mechanical technical evidence from daily bars. Ported from PSX Lens lib/technicals.ts.
//! Labels describe where a reading sits; they are not buy or sell advice.
//! Output is a serde_json::Value with the same field names as the TypeScript TechnicalPack.

use serde_json::{Value, json};
use std::sync::Arc;

pub const METHODOLOGY: &str = "psx-lens-ta/1.0";

#[derive(Clone, Debug)]
pub struct TechnicalsQuote {
    pub price: Option<f64>,
    pub timestamp: Option<String>,
    pub delayed: bool,
}

struct Bar {
    date: String,
    high: f64,
    low: f64,
    close: f64,
    volume: f64,
    value: Option<f64>,
    range_proxied: bool,
}

fn num(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(|x| x.as_f64())
}

fn bars_from(prices: &[Arc<Value>]) -> Vec<Bar> {
    prices
        .iter()
        .map(|p| {
            let close = num(p, "close").unwrap_or(f64::NAN);
            let open = num(p, "open").unwrap_or(close);
            let hi = num(p, "high");
            let lo = num(p, "low");
            let (high, low, proxied) = match (hi, lo) {
                (Some(h), Some(l)) if h >= l => (h, l, false),
                _ => (open.max(close), open.min(close), true),
            };
            Bar {
                date: p.get("trade_date").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                high,
                low,
                close,
                volume: num(p, "volume").unwrap_or(0.0),
                value: num(p, "value_traded"),
                range_proxied: proxied || hi.is_none() || lo.is_none(),
            }
        })
        .collect()
}

/// JavaScript Math.round: halves round toward positive infinity.
fn jsr(x: f64) -> f64 {
    (x + 0.5).floor()
}
fn r2(v: f64) -> f64 {
    jsr(v * 100.0) / 100.0
}
fn r4(v: f64) -> f64 {
    jsr(v * 10000.0) / 10000.0
}
fn o2(v: Option<f64>) -> Value {
    match v {
        Some(x) => json!(r2(x)),
        None => Value::Null,
    }
}
fn o4(v: Option<f64>) -> Value {
    match v {
        Some(x) => json!(r4(x)),
        None => Value::Null,
    }
}
fn oint(v: Option<f64>) -> Value {
    match v {
        Some(x) if x.is_finite() => json!(jsr(x) as i64),
        _ => Value::Null,
    }
}

fn pct(price: f64, level: f64) -> Option<f64> {
    if level.abs() < 1e-12 {
        return None;
    }
    Some(r2((price / level - 1.0) * 100.0))
}

fn last_n<T>(xs: &[T], n: usize) -> &[T] {
    if xs.len() <= n { xs } else { &xs[xs.len() - n..] }
}

fn mean(xs: &[f64]) -> Option<f64> {
    if xs.is_empty() {
        return None;
    }
    Some(xs.iter().sum::<f64>() / xs.len() as f64)
}

fn stdev_sample(xs: &[f64]) -> Option<f64> {
    if xs.len() < 2 {
        return None;
    }
    let m = mean(xs)?;
    let v = xs.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (xs.len() as f64 - 1.0);
    Some(v.sqrt())
}

pub fn sma_at(closes: &[f64], n: usize) -> Option<f64> {
    if closes.len() < n || n == 0 {
        return None;
    }
    mean(last_n(closes, n))
}

pub fn ema_series(closes: &[f64], n: usize) -> Vec<Option<f64>> {
    let mut out = vec![None; closes.len()];
    if closes.len() < n || n == 0 {
        return out;
    }
    let seed = mean(&closes[..n]).unwrap();
    out[n - 1] = Some(seed);
    let k = 2.0 / (n as f64 + 1.0);
    let mut prev = seed;
    for i in n..closes.len() {
        prev = closes[i] * k + prev * (1.0 - k);
        out[i] = Some(prev);
    }
    out
}

pub fn ema_at(closes: &[f64], n: usize) -> Option<f64> {
    ema_series(closes, n).last().copied().flatten()
}

fn vwma_at(bars: &[Bar], n: usize) -> Option<f64> {
    if bars.len() < n {
        return None;
    }
    let (mut pv, mut v) = (0.0, 0.0);
    for b in last_n(bars, n) {
        pv += b.close * b.volume;
        v += b.volume;
    }
    if v <= 0.0 { None } else { Some(pv / v) }
}

fn hh_ll(bars: &[Bar]) -> Option<(f64, f64)> {
    if bars.is_empty() {
        return None;
    }
    let mut high = f64::NEG_INFINITY;
    let mut low = f64::INFINITY;
    for b in bars {
        high = high.max(b.high);
        low = low.min(b.low);
    }
    if high.is_finite() && low.is_finite() { Some((high, low)) } else { None }
}

fn true_range(prev_close: f64, b: &Bar) -> f64 {
    let a = b.high - b.low;
    let c = (b.high - prev_close).abs();
    let d = (b.low - prev_close).abs();
    a.max(c).max(d)
}

fn atr_series(bars: &[Bar], n: usize) -> Vec<Option<f64>> {
    let mut out = vec![None; bars.len()];
    if bars.len() <= n {
        return out;
    }
    let trs: Vec<f64> = (1..bars.len()).map(|i| true_range(bars[i - 1].close, &bars[i])).collect();
    if trs.len() < n {
        return out;
    }
    let mut atr = mean(&trs[..n]).unwrap();
    out[n] = Some(atr);
    for i in n..trs.len() {
        atr = (atr * (n as f64 - 1.0) + trs[i]) / n as f64;
        out[i + 1] = Some(atr);
    }
    out
}

fn atr_last(bars: &[Bar], n: usize) -> Option<f64> {
    atr_series(bars, n).last().copied().flatten()
}

pub fn rsi_at(closes: &[f64], n: usize) -> Option<f64> {
    if closes.len() <= n {
        return None;
    }
    let nf = n as f64;
    let (mut gains, mut losses) = (0.0, 0.0);
    for i in 1..=n {
        let d = closes[i] - closes[i - 1];
        if d >= 0.0 { gains += d } else { losses -= d }
    }
    let mut avg_g = gains / nf;
    let mut avg_l = losses / nf;
    for i in n + 1..closes.len() {
        let d = closes[i] - closes[i - 1];
        let g = if d > 0.0 { d } else { 0.0 };
        let l = if d < 0.0 { -d } else { 0.0 };
        avg_g = (avg_g * (nf - 1.0) + g) / nf;
        avg_l = (avg_l * (nf - 1.0) + l) / nf;
    }
    if avg_l < 1e-12 {
        return Some(100.0);
    }
    let rs = avg_g / avg_l;
    Some(100.0 - 100.0 / (1.0 + rs))
}

fn stoch_at(bars: &[Bar], n: usize, d_period: usize) -> Option<(f64, f64)> {
    if bars.len() + 1 < n + d_period {
        return None;
    }
    let mut k_series = vec![];
    for end in n..=bars.len() {
        let (hh, ll) = hh_ll(&bars[end - n..end])?;
        let c = bars[end - 1].close;
        let k = if (hh - ll).abs() < 1e-12 { 50.0 } else { ((c - ll) / (hh - ll)) * 100.0 };
        k_series.push(k);
    }
    let k = *k_series.last()?;
    if k_series.len() < d_period {
        return None;
    }
    let d = mean(last_n(&k_series, d_period))?;
    Some((k, d))
}

fn williams_r(bars: &[Bar], n: usize) -> Option<f64> {
    if bars.len() < n {
        return None;
    }
    let (hh, ll) = hh_ll(last_n(bars, n))?;
    let c = bars.last()?.close;
    if (hh - ll).abs() < 1e-12 {
        return Some(-50.0);
    }
    Some(((hh - c) / (hh - ll)) * -100.0)
}

fn typical(b: &Bar) -> f64 {
    (b.high + b.low + b.close) / 3.0
}

fn cci_at(bars: &[Bar], n: usize) -> Option<f64> {
    if bars.len() < n {
        return None;
    }
    let tps: Vec<f64> = last_n(bars, n).iter().map(typical).collect();
    let sma = mean(&tps)?;
    let devs: Vec<f64> = tps.iter().map(|t| (t - sma).abs()).collect();
    let mad = mean(&devs)?;
    if mad < 1e-12 {
        return Some(0.0);
    }
    Some((tps[tps.len() - 1] - sma) / (0.015 * mad))
}

fn mfi_at(bars: &[Bar], n: usize) -> Option<f64> {
    if bars.len() <= n {
        return None;
    }
    let (mut pos, mut neg) = (0.0, 0.0);
    for i in bars.len() - n..bars.len() {
        let tp = typical(&bars[i]);
        let prev = typical(&bars[i - 1]);
        let mf = tp * bars[i].volume;
        if tp > prev {
            pos += mf
        } else if tp < prev {
            neg += mf
        }
    }
    if neg < 1e-12 {
        return Some(100.0);
    }
    Some(100.0 - 100.0 / (1.0 + pos / neg))
}

fn ultimate_osc(bars: &[Bar], s7: usize, s14: usize, s28: usize) -> Option<f64> {
    if bars.len() <= s28 {
        return None;
    }
    let mut bp = vec![];
    let mut tr = vec![];
    for i in 1..bars.len() {
        let prev = bars[i - 1].close;
        let min_low = bars[i].low.min(prev);
        bp.push(bars[i].close - min_low);
        tr.push(true_range(prev, &bars[i]));
    }
    let avg = |len: usize| -> Option<f64> {
        let a: f64 = last_n(&bp, len).iter().sum();
        let b: f64 = last_n(&tr, len).iter().sum();
        if b.abs() < 1e-12 { None } else { Some(a / b) }
    };
    let (a7, a14, a28) = (avg(s7)?, avg(s14)?, avg(s28)?);
    Some(100.0 * ((4.0 * a7 + 2.0 * a14 + a28) / 7.0))
}

/// (macd, signal, histogram)
pub fn macd_at(closes: &[f64]) -> Option<(f64, f64, f64)> {
    let fast = ema_series(closes, 12);
    let slow = ema_series(closes, 26);
    let mut line = vec![];
    for i in 0..fast.len() {
        if let (Some(f), Some(s)) = (fast[i], slow[i]) {
            line.push(f - s);
        }
    }
    if line.len() < 9 {
        return None;
    }
    let sig = ema_series(&line, 9);
    let macd = *line.last()?;
    let signal = sig.last().copied().flatten()?;
    Some((macd, signal, macd - signal))
}

fn awesome_osc(bars: &[Bar]) -> Option<f64> {
    if bars.len() < 34 {
        return None;
    }
    let mid: Vec<f64> = bars.iter().map(|b| (b.high + b.low) / 2.0).collect();
    Some(sma_at(&mid, 5)? - sma_at(&mid, 34)?)
}

fn roc_at(closes: &[f64], n: usize) -> Option<f64> {
    if closes.len() <= n {
        return None;
    }
    let prev = closes[closes.len() - 1 - n];
    if prev.abs() < 1e-12 {
        return None;
    }
    Some((closes[closes.len() - 1] / prev - 1.0) * 100.0)
}

/// (adx, plus_di, minus_di)
fn adx_di(bars: &[Bar], n: usize) -> Option<(f64, f64, f64)> {
    if bars.len() <= n + 1 {
        return None;
    }
    let (mut plus, mut minus, mut tr) = (vec![], vec![], vec![]);
    for i in 1..bars.len() {
        let up = bars[i].high - bars[i - 1].high;
        let down = bars[i - 1].low - bars[i].low;
        plus.push(if up > down && up > 0.0 { up } else { 0.0 });
        minus.push(if down > up && down > 0.0 { down } else { 0.0 });
        tr.push(true_range(bars[i - 1].close, &bars[i]));
    }
    if plus.len() < n {
        return None;
    }
    let nf = n as f64;
    let smooth = |xs: &[f64]| -> Vec<f64> {
        let mut s = mean(&xs[..n]).unwrap();
        let mut out = vec![s];
        for x in &xs[n..] {
            s = s - s / nf + x;
            out.push(s);
        }
        out
    };
    let (str_s, p_s, m_s) = (smooth(&tr), smooth(&plus), smooth(&minus));
    let mut dx: Vec<(f64, f64, f64)> = vec![];
    for i in 0..str_s.len() {
        if str_s[i] < 1e-12 {
            continue;
        }
        let pdi = 100.0 * p_s[i] / str_s[i];
        let mdi = 100.0 * m_s[i] / str_s[i];
        let den = pdi + mdi;
        let dxi = if den < 1e-12 { 0.0 } else { 100.0 * (pdi - mdi).abs() / den };
        dx.push((pdi, mdi, dxi));
    }
    if dx.len() < n {
        return None;
    }
    let first: Vec<f64> = dx[..n].iter().map(|d| d.2).collect();
    let mut adx = mean(&first).unwrap();
    for d in &dx[n..] {
        adx = (adx * (nf - 1.0) + d.2) / nf;
    }
    let last = dx[dx.len() - 1];
    Some((adx, last.0, last.1))
}

fn obv_at(bars: &[Bar]) -> Option<f64> {
    if bars.len() < 2 {
        return None;
    }
    let mut obv = 0.0;
    for i in 1..bars.len() {
        if bars[i].close > bars[i - 1].close {
            obv += bars[i].volume
        } else if bars[i].close < bars[i - 1].close {
            obv -= bars[i].volume
        }
    }
    Some(obv)
}

fn log_returns(closes: &[f64]) -> Vec<f64> {
    let mut out = vec![];
    for i in 1..closes.len() {
        if closes[i - 1] > 0.0 && closes[i] > 0.0 {
            out.push((closes[i] / closes[i - 1]).ln());
        }
    }
    out
}

fn hv_annual(closes: &[f64], n: usize) -> Option<f64> {
    if closes.len() < n + 1 {
        return None;
    }
    let rets = log_returns(last_n(closes, n + 1));
    let sd = stdev_sample(&rets)?;
    Some(sd * 252.0f64.sqrt() * 100.0)
}

fn psar_at(bars: &[Bar]) -> Option<f64> {
    if bars.len() < 3 {
        return None;
    }
    let mut up = bars[1].close >= bars[0].close;
    let mut af = 0.02;
    let mut ep = if up { bars[0].high } else { bars[0].low };
    let mut sar = if up { bars[0].low } else { bars[0].high };
    for i in 1..bars.len() {
        sar += af * (ep - sar);
        if up {
            sar = sar.min(bars[i - 1].low);
            if i >= 2 {
                sar = sar.min(bars[i - 2].low);
            }
            if bars[i].low < sar {
                up = false;
                sar = ep;
                ep = bars[i].low;
                af = 0.02;
            } else if bars[i].high > ep {
                ep = bars[i].high;
                af = (af + 0.02f64).min(0.2);
            }
        } else {
            sar = sar.max(bars[i - 1].high);
            if i >= 2 {
                sar = sar.max(bars[i - 2].high);
            }
            if bars[i].high > sar {
                up = true;
                sar = ep;
                ep = bars[i].high;
                af = 0.02;
            } else if bars[i].low < ep {
                ep = bars[i].low;
                af = (af + 0.02f64).min(0.2);
            }
        }
    }
    Some(sar)
}

fn supertrend_at(bars: &[Bar], period: usize, mult: f64) -> Option<(f64, &'static str)> {
    let atrs = atr_series(bars, period);
    let mut trend_up = true;
    let mut final_upper = 0.0;
    let mut final_lower = 0.0;
    let mut last = None;
    for i in 1..bars.len() {
        let Some(atr) = atrs[i] else { continue };
        let mid = (bars[i].high + bars[i].low) / 2.0;
        let mut upper = mid + mult * atr;
        let mut lower = mid - mult * atr;
        if i > 1 {
            if upper > final_upper && bars[i - 1].close <= final_upper {
            } else if bars[i - 1].close > final_upper {
            } else {
                upper = upper.min(final_upper);
            }
            if lower < final_lower && bars[i - 1].close >= final_lower {
            } else if bars[i - 1].close < final_lower {
            } else {
                lower = lower.max(final_lower);
            }
        }
        if bars[i].close > final_upper {
            trend_up = true;
        } else if bars[i].close < final_lower {
            trend_up = false;
        }
        final_upper = upper;
        final_lower = lower;
        last = Some(if trend_up { (lower, "below_price") } else { (upper, "above_price") });
    }
    last
}

fn donchian(bars: &[Bar], n: usize) -> Option<(f64, f64)> {
    hh_ll(last_n(bars, n))
}

fn position(price: f64, level: Option<f64>) -> Option<&'static str> {
    let level = level?;
    let d = price - level;
    if d.abs() / level.max(1e-9) < 0.001 {
        return Some("at");
    }
    Some(if price > level { "above" } else { "below" })
}

fn osc_side(zone: &str) -> &'static str {
    match zone {
        "overbought" | "bearish" => "bearish",
        "oversold" | "bullish" => "bullish",
        _ => "neutral",
    }
}

fn ma_item(kind: &str, period: usize, value: Option<f64>, price: f64) -> (Value, Option<&'static str>) {
    let pos = position(price, value);
    (
        json!({
            "type": kind,
            "period": period,
            "value": o2(value),
            "distance_pct": value.and_then(|v| pct(price, v)),
            "position": pos,
        }),
        pos,
    )
}

fn osc_item(name: &str, period: Option<u32>, value: Option<f64>, zone: &str) -> Value {
    json!({
        "name": name,
        "period": period,
        "value": o2(value),
        "zone": zone,
        "alignment": if value.is_some() { osc_side(zone) } else { "unknown" },
    })
}

fn osc_zone(v: Option<f64>, hi: f64, lo: f64) -> &'static str {
    match v {
        None => "insufficient",
        Some(v) if v >= hi => "overbought",
        Some(v) if v <= lo => "oversold",
        _ => "neutral",
    }
}

fn sign_zone(v: Option<f64>) -> &'static str {
    match v {
        Some(v) if v > 0.0 => "bullish",
        Some(v) if v < 0.0 => "bearish",
        _ => "insufficient",
    }
}

fn iso_ms(now_ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(now_ms)
        .map(|d| d.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
        .unwrap_or_default()
}

/// Computes the full technical pack. `prices` is oldest first; returns the TechnicalPack JSON.
pub fn compute(prices: &[Arc<Value>], quote: Option<&TechnicalsQuote>, data_status: &str, now_ms: i64) -> Value {
    let bars = bars_from(prices);
    let proxied = bars.iter().filter(|b| b.range_proxied).count();
    let calculated_at = iso_ms(now_ms);
    let price = quote
        .and_then(|q| q.price)
        .or_else(|| bars.last().map(|b| b.close))
        .unwrap_or(0.0);
    let closes: Vec<f64> = bars.iter().map(|b| b.close).collect();
    let vols: Vec<f64> = bars.iter().map(|b| b.volume).collect();
    let last_bar = bars.last();
    let prev_bar = if bars.len() >= 2 { Some(&bars[bars.len() - 2]) } else { None };

    let sma = |n: usize| ma_item("sma", n, sma_at(&closes, n), price);
    let ema = |n: usize| ma_item("ema", n, ema_at(&closes, n), price);
    let smas: Vec<_> = [5, 10, 15, 20, 30, 50, 100, 150, 200].iter().map(|&n| sma(n)).collect();
    let emas: Vec<_> = [9, 12, 20, 26, 50, 200].iter().map(|&n| ema(n)).collect();
    let vwma20 = ma_item("vwma", 20, vwma_at(&bars, 20), price);

    let tenkan_v = donchian(&bars, 9).map(|(h, l)| (h + l) / 2.0);
    let kijun_v = donchian(&bars, 26).map(|(h, l)| (h + l) / 2.0);
    let psar = psar_at(&bars);
    let st = supertrend_at(&bars, 10, 3.0);

    let (mut ma_above, mut ma_below, mut ma_at, mut ma_known) = (0u32, 0u32, 0u32, 0u32);
    for m in smas.iter().chain(emas.iter()).chain(std::iter::once(&vwma20)) {
        match m.1 {
            Some("above") => {
                ma_above += 1;
                ma_known += 1
            }
            Some("below") => {
                ma_below += 1;
                ma_known += 1
            }
            Some("at") => {
                ma_at += 1;
                ma_known += 1
            }
            _ => {}
        }
    }
    let trend = if ma_known == 0 {
        "unknown"
    } else if ma_above as f64 / ma_known as f64 >= 0.65 {
        "bullish"
    } else if ma_below as f64 / ma_known as f64 >= 0.65 {
        "bearish"
    } else {
        "mixed"
    };

    let rsi7 = rsi_at(&closes, 7);
    let rsi14 = rsi_at(&closes, 14);
    let rsi21 = rsi_at(&closes, 21);
    let stoch = stoch_at(&bars, 14, 3);

    // O(N) Wilder RSI series (exact match to calling rsi_at(&closes[..end], 14) for every end in 15..=len).
    let mut rsi_series = Vec::new();
    if closes.len() > 28 {
        let n = 14usize;
        let nf = n as f64;
        let (mut gains, mut losses) = (0.0, 0.0);
        for i in 1..=n {
            let d = closes[i] - closes[i - 1];
            if d >= 0.0 { gains += d } else { losses -= d }
        }
        let mut avg_g = gains / nf;
        let mut avg_l = losses / nf;
        let push_rsi = |ag: f64, al: f64, out: &mut Vec<f64>| {
            out.push(if al < 1e-12 { 100.0 } else { 100.0 - 100.0 / (1.0 + ag / al) });
        };
        push_rsi(avg_g, avg_l, &mut rsi_series);
        for i in n + 1..closes.len() {
            let d = closes[i] - closes[i - 1];
            let g = if d > 0.0 { d } else { 0.0 };
            let l = if d < 0.0 { -d } else { 0.0 };
            avg_g = (avg_g * (nf - 1.0) + g) / nf;
            avg_l = (avg_l * (nf - 1.0) + l) / nf;
            push_rsi(avg_g, avg_l, &mut rsi_series);
        }
    }
    let mut stoch_rsi = None;
    if rsi_series.len() >= 14 {
        let slice = last_n(&rsi_series, 14);
        let mn = slice.iter().cloned().fold(f64::INFINITY, f64::min);
        let mx = slice.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        let last = slice[slice.len() - 1];
        stoch_rsi = Some(if (mx - mn).abs() < 1e-12 { 50.0 } else { ((last - mn) / (mx - mn)) * 100.0 });
    }
    let willr = williams_r(&bars, 14);
    let mfi = mfi_at(&bars, 14);
    let cci = cci_at(&bars, 20);
    let ult = ultimate_osc(&bars, 7, 14, 28);
    let macd = macd_at(&closes);
    let ao = awesome_osc(&bars);
    let roc9 = roc_at(&closes, 9);
    let roc21 = roc_at(&closes, 21);
    let adx = adx_di(&bars, 14);

    let (mut osc_bull, mut osc_bear, mut osc_neut) = (0u32, 0u32, 0u32);
    let mut bump = |z: &str| match osc_side(z) {
        "bullish" => osc_bull += 1,
        "bearish" => osc_bear += 1,
        _ => osc_neut += 1,
    };
    let z_rsi = osc_zone(rsi14, 70.0, 30.0);
    bump(z_rsi);
    let z_stoch = match stoch {
        None => "insufficient",
        Some((k, _)) if k >= 80.0 => "overbought",
        Some((k, _)) if k <= 20.0 => "oversold",
        _ => "neutral",
    };
    if stoch.is_some() {
        bump(z_stoch);
    }
    let z_will = osc_zone(willr, -20.0, -80.0);
    if willr.is_some() {
        bump(z_will);
    }
    let z_mfi = osc_zone(mfi, 80.0, 20.0);
    if mfi.is_some() {
        bump(z_mfi);
    }
    let z_cci = match cci {
        None => "insufficient",
        Some(c) if c >= 100.0 => "overbought",
        Some(c) if c <= -100.0 => "oversold",
        _ => "neutral",
    };
    if cci.is_some() {
        bump(z_cci);
    }
    let macd_state = match macd {
        None => "insufficient",
        Some((_, _, h)) if h > 0.0 => "bullish",
        Some((_, _, h)) if h < 0.0 => "bearish",
        _ => "neutral",
    };
    if macd.is_some() {
        bump(macd_state);
    }
    let osc_total = osc_bull + osc_bear + osc_neut;
    let momentum = if osc_total == 0 {
        "unknown"
    } else if osc_bull > 0 && osc_bear > 0 {
        "mixed"
    } else if osc_bull as f64 / osc_total as f64 >= 0.6 {
        "bullish"
    } else if osc_bear as f64 / osc_total as f64 >= 0.6 {
        "bearish"
    } else {
        "neutral"
    };

    let bb_n = 20;
    let bb_mid = sma_at(&closes, bb_n);
    let mut bb: Option<(f64, f64, f64)> = None;
    if closes.len() >= bb_n
        && let (Some(sd), Some(mid)) = (stdev_sample(last_n(&closes, bb_n)), bb_mid)
    {
        bb = Some((mid + 2.0 * sd, mid, mid - 2.0 * sd));
    }
    let mut bb_pctb = None;
    let mut bb_width = None;
    let mut bb_pos = "insufficient";
    if let Some((u, m, l)) = bb
        && (u - l).abs() > 1e-12
    {
        let pb = (price - l) / (u - l);
        bb_pctb = Some(pb);
        bb_width = Some((u - l) / m.abs().max(1e-9));
        bb_pos = if price > u {
            "above_upper"
        } else if price < l {
            "below_lower"
        } else if pb >= 0.5 {
            "upper_half"
        } else {
            "lower_half"
        };
    }
    let atr7 = atr_last(&bars, 7);
    let atr14 = atr_last(&bars, 14);
    let atr21 = atr_last(&bars, 21);
    let hv20 = hv_annual(&closes, 20);
    let hv50 = hv_annual(&closes, 50);
    let volatility_label = match hv20 {
        None => "unknown",
        Some(h) if h >= 40.0 => "high",
        Some(h) if h >= 18.0 => "moderate",
        _ => "low",
    };

    let vol_sma10 = sma_at(&vols, 10);
    let vol_sma20 = sma_at(&vols, 20);
    let vol_sma50 = sma_at(&vols, 50);
    let latest_vol = last_bar.map(|b| b.volume);
    let rel20 = match (latest_vol, vol_sma20) {
        (Some(l), Some(s)) if s > 0.0 => Some(l / s),
        _ => None,
    };
    let rel50 = match (latest_vol, vol_sma50) {
        (Some(l), Some(s)) if s > 0.0 => Some(l / s),
        _ => None,
    };
    let mut vol_trend: Option<(f64, &str)> = None;
    if let (Some(s10), Some(s50)) = (vol_sma10, vol_sma50)
        && s50 > 0.0
    {
        let ratio = s10 / s50;
        let label = if ratio >= 1.05 {
            "rising"
        } else if ratio <= 0.95 {
            "falling"
        } else {
            "flat"
        };
        vol_trend = Some((ratio, label));
    }
    let vol_trend_label = vol_trend.map(|v| v.1);
    let volume_confirmation = if rel20.is_some() && vol_trend_label == Some("rising") && trend == "bullish" && rel20.unwrap() >= 1.0 {
        "confirming"
    } else if rel20.is_some() && vol_trend_label == Some("rising") && trend == "bearish" && rel20.unwrap() >= 1.0 {
        "confirming"
    } else if rel20.is_some_and(|r| r < 0.8) {
        "weak"
    } else if rel20.is_none() && vol_trend.is_none() {
        "unknown"
    } else {
        "mixed"
    };

    let w52 = donchian(&bars, 252.min(bars.len().max(1)));
    let w30 = donchian(&bars, 30);
    let w20 = donchian(&bars, 20);
    let pivot = prev_bar.map(|b| {
        let pp = (b.high + b.low + b.close) / 3.0;
        (pp, 2.0 * pp - b.high, pp - (b.high - b.low), 2.0 * pp - b.low, pp + (b.high - b.low))
    });

    let total_indicators = ma_known + osc_total;
    let insufficient = bars.len() < 30;

    let window = |w: Option<(f64, f64)>| {
        json!({
            "high": o2(w.map(|x| x.0)),
            "low": o2(w.map(|x| x.1)),
            "distance_from_high_pct": w.and_then(|x| pct(price, x.0)),
            "distance_from_low_pct": w.and_then(|x| pct(price, x.1)),
        })
    };

    let sma_vals: Vec<&Value> = smas.iter().map(|m| &m.0).collect();
    let ema_vals: Vec<&Value> = emas.iter().map(|m| &m.0).collect();
    let obv = obv_at(&bars);

    json!({
        "methodology": METHODOLOGY,
        "calculated_at": calculated_at,
        "bars_used": bars.len(),
        "high_low_proxied_bars": proxied,
        "insufficient_history": insufficient,
        "summary": {
            "trend": trend,
            "momentum": momentum,
            "volatility": volatility_label,
            "volume_confirmation": volume_confirmation,
            "note": "labels describe indicator position (price vs averages, oscillator zones). they are not buy or sell advice.",
            "moving_averages": {
                "price_above": ma_above, "price_below": ma_below, "at": ma_at,
                "known": ma_known, "label": trend,
            },
            "oscillators": {
                "bullish_zone": osc_bull, "neutral_zone": osc_neut, "bearish_zone": osc_bear,
                "known": osc_total, "label": momentum,
            },
            "rating_counts": {
                "moving_averages": { "bullish": ma_above, "neutral": ma_at, "bearish": ma_below },
                "oscillators": { "bullish": osc_bull, "neutral": osc_neut, "bearish": osc_bear },
                "total_indicators": total_indicators,
            },
        },
        "price_levels": {
            "current": r2(price),
            "week_52": window(w52),
            "day_30": window(w30),
            "day_20": window(w20),
            "pivots": {
                "method": "classic_previous_session",
                "pivot": o2(pivot.map(|p| p.0)),
                "s1": o2(pivot.map(|p| p.1)),
                "s2": o2(pivot.map(|p| p.2)),
                "r1": o2(pivot.map(|p| p.3)),
                "r2": o2(pivot.map(|p| p.4)),
            },
        },
        "moving_averages": {
            "sma": sma_vals,
            "ema": ema_vals,
            "vwma": [vwma20.0],
            "ichimoku": {
                "tenkan_9": o2(tenkan_v),
                "kijun_26": o2(kijun_v),
                "tenkan_distance_pct": tenkan_v.and_then(|v| pct(price, v)),
                "kijun_distance_pct": kijun_v.and_then(|v| pct(price, v)),
                "tenkan_position": position(price, tenkan_v),
                "kijun_position": position(price, kijun_v),
            },
            "psar": {
                "value": o2(psar),
                "distance_pct": psar.and_then(|v| pct(price, v)),
                "position": position(price, psar),
            },
            "supertrend": {
                "period": 10,
                "multiplier": 3.0,
                "value": o2(st.map(|s| s.0)),
                "band": st.map(|s| s.1),
                "distance_pct": st.and_then(|s| pct(price, s.0)),
            },
        },
        "oscillators": {
            "rsi": [
                osc_item("rsi", Some(7), rsi7, osc_zone(rsi7, 70.0, 30.0)),
                osc_item("rsi", Some(14), rsi14, z_rsi),
                osc_item("rsi", Some(21), rsi21, osc_zone(rsi21, 70.0, 30.0)),
            ],
            "stochastic": {
                "k": o2(stoch.map(|s| s.0)),
                "d": o2(stoch.map(|s| s.1)),
                "zone": z_stoch,
            },
            "stochastic_rsi": osc_item("stochastic_rsi", Some(14), stoch_rsi, osc_zone(stoch_rsi, 80.0, 20.0)),
            "williams_r": osc_item("williams_r", Some(14), willr, z_will),
            "mfi": osc_item("mfi", Some(14), mfi, z_mfi),
            "cci": osc_item("cci", Some(20), cci, z_cci),
            "ultimate_oscillator": osc_item("ultimate_oscillator", None, ult, osc_zone(ult, 70.0, 30.0)),
            "macd": {
                "macd": o4(macd.map(|m| m.0)),
                "signal": o4(macd.map(|m| m.1)),
                "histogram": o4(macd.map(|m| m.2)),
                "histogram_state": macd_state,
            },
            "awesome_oscillator": osc_item("awesome_oscillator", None, ao, sign_zone(ao)),
            "roc": [
                osc_item("roc", Some(9), roc9, sign_zone(roc9)),
                osc_item("roc", Some(21), roc21, sign_zone(roc21)),
            ],
            "adx": {
                "adx": o2(adx.map(|a| a.0)),
                "plus_di": o2(adx.map(|a| a.1)),
                "minus_di": o2(adx.map(|a| a.2)),
                "trend_strength": adx.map(|a| if a.0 >= 25.0 { "present" } else { "weak" }),
            },
        },
        "volume": {
            "latest": oint(latest_vol),
            "turnover": last_bar.map(|b| b.value.unwrap_or(b.close * b.volume)),
            "relative_volume_20d": o2(rel20),
            "relative_volume_50d": o2(rel50),
            "sma": [
                { "period": 10, "value": oint(vol_sma10) },
                { "period": 20, "value": oint(vol_sma20) },
                { "period": 50, "value": oint(vol_sma50) },
            ],
            "trend_10_50": {
                "ratio": o2(vol_trend.map(|v| v.0)),
                "label": vol_trend.map(|v| v.1),
            },
            "obv": oint(obv),
        },
        "volatility": {
            "bollinger": {
                "period": 20,
                "std_dev": 2.0,
                "upper": o2(bb.map(|b| b.0)),
                "middle": o2(bb.map(|b| b.1)),
                "lower": o2(bb.map(|b| b.2)),
                "percent_b": o4(bb_pctb),
                "band_width": o4(bb_width),
                "position": bb_pos,
            },
            "atr": [
                { "period": 7, "value": o2(atr7) },
                { "period": 14, "value": o2(atr14) },
                { "period": 21, "value": o2(atr21) },
            ],
            "historical_volatility": {
                "day_20": o2(hv20),
                "day_50": o2(hv50),
                "unit": "annualized_percent",
            },
        },
        "freshness": {
            "calculated_at": calculated_at,
            "price_timestamp": quote.and_then(|q| q.timestamp.clone()),
            "price_session": last_bar.map(|b| b.date.clone()),
            "data_status": data_status,
            "delayed": quote.map(|q| q.delayed).unwrap_or(true),
            "methodology": METHODOLOGY,
            "bars_used": bars.len(),
            "high_low_proxied_bars": proxied,
            "note": "computed from delayed daily bars. never live.",
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn docs(closes: &[f64]) -> Vec<Arc<Value>> {
        closes
            .iter()
            .enumerate()
            .map(|(i, c)| Arc::new(json!({"trade_date": format!("2026-01-{:02}", i + 1), "close": c, "volume": 1000})))
            .collect()
    }

    #[test]
    fn sma_and_ema() {
        let c = [1.0, 2.0, 3.0, 4.0, 5.0];
        assert_eq!(sma_at(&c, 3), Some(4.0));
        assert_eq!(sma_at(&c, 6), None);
        // seed 2.0 (mean of 1,2,3), k = 0.5: 4*.5+2*.5=3, 5*.5+3*.5=4
        assert_eq!(ema_at(&c, 3), Some(4.0));
        let s = ema_series(&c, 3);
        assert_eq!(s[1], None);
        assert_eq!(s[2], Some(2.0));
        assert_eq!(s[3], Some(3.0));
    }

    #[test]
    fn rsi_values() {
        let up: Vec<f64> = (1..=20).map(|x| x as f64).collect();
        assert_eq!(rsi_at(&up, 14), Some(100.0));
        assert_eq!(rsi_at(&up[..14], 14), None);
        // 14 changes alternating +1/-1 -> gains 7, losses 7 -> RSI 50
        let mut z = vec![10.0];
        for i in 0..14 {
            let last = *z.last().unwrap();
            z.push(if i % 2 == 0 { last + 1.0 } else { last - 1.0 });
        }
        assert!((rsi_at(&z, 14).unwrap() - 50.0).abs() < 1e-9);
    }

    #[test]
    fn macd_flat_and_trend() {
        assert_eq!(macd_at(&vec![5.0; 30]), None);
        let flat = vec![5.0; 40];
        let (m, s, h) = macd_at(&flat).unwrap();
        assert!(m.abs() < 1e-12 && s.abs() < 1e-12 && h.abs() < 1e-12);
        let up: Vec<f64> = (1..=60).map(|x| x as f64).collect();
        let (m, _, _) = macd_at(&up).unwrap();
        assert!(m > 0.0);
    }

    #[test]
    fn js_rounding() {
        assert_eq!(jsr(-2.5), -2.0);
        assert_eq!(jsr(2.5), 3.0);
        assert_eq!(r2(1.005 * 1000.0 / 1000.0), 1.0);
    }

    #[test]
    fn compute_shape() {
        let closes: Vec<f64> = (1..=60).map(|x| 100.0 + x as f64).collect();
        let v = compute(&docs(&closes), None, "ok", 0);
        assert_eq!(v["bars_used"], 60);
        assert_eq!(v["high_low_proxied_bars"], 60);
        assert_eq!(v["calculated_at"], "1970-01-01T00:00:00.000Z");
        assert_eq!(v["summary"]["trend"], "bullish");
        assert_eq!(v["price_levels"]["current"], 160.0);
        assert_eq!(v["oscillators"]["rsi"][1]["value"], 100.0);
        assert_eq!(v["moving_averages"]["sma"][0]["value"], 158.0);
        assert!(v["moving_averages"]["sma"][8]["value"].is_null());
        assert_eq!(v["freshness"]["price_session"], "2026-01-60");
        let e = compute(&[], None, "empty", 0);
        assert_eq!(e["summary"]["trend"], "unknown");
        assert_eq!(e["insufficient_history"], true);
    }
}
