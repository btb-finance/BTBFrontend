//! The rules ingest enforces before storing (port of PSX Lens lib/validate.ts).

const PRICE_MAX: f64 = 1_000_000.0;
const VOLUME_MAX: f64 = 1e15;

fn ok(v: Option<f64>) -> Option<f64> {
    v.filter(|x| x.is_finite())
}

pub fn quote_ok(symbol: &str, price: Option<f64>, high: Option<f64>, low: Option<f64>, volume: Option<f64>) -> bool {
    let (price, high, low, volume) = (ok(price), ok(high), ok(low), ok(volume));
    if let (Some(h), Some(l)) = (high, low)
        && h < l
    {
        return false;
    }
    if let Some(p) = price {
        if p <= 0.0 || p > PRICE_MAX {
            return false;
        }
        if let (Some(h), Some(l)) = (high, low)
            && (p > h * 1.05 || p < l * 0.95)
        {
            return false;
        }
    }
    if volume.is_some_and(|v| !(0.0..=VOLUME_MAX).contains(&v)) {
        return false;
    }
    !symbol.is_empty()
}

pub fn daily_price_ok(symbol: &str, close: Option<f64>, volume: Option<f64>) -> bool {
    let Some(c) = ok(close) else { return false };
    c > 0.0 && c <= PRICE_MAX && !ok(volume).is_some_and(|v| !(0.0..=VOLUME_MAX).contains(&v)) && !symbol.is_empty()
}

pub fn dividend_ok(dps: Option<f64>, closure_from: Option<&str>, closure_to: Option<&str>) -> bool {
    if ok(dps).is_some_and(|x| x < 0.0) {
        return false;
    }
    !matches!((closure_from, closure_to), (Some(f), Some(t)) if f > t)
}
