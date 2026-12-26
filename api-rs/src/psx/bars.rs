//! Daily price bars, packed. A symbol's name is kept once and each day is 48 bytes: prices as whole hundredths, volume
//! as a whole number, the date as a day count, the fetch time as seconds and milliseconds. What comes out is exactly
//! what went in: a bar with any figure that would not come back bit for bit is kept as it is, beside the packed ones.

use serde_json::Value;
use std::collections::BTreeMap;

/// One daily bar; NaN stands for null.
#[derive(Clone)]
pub struct Bar {
    pub o: f64,
    pub h: f64,
    pub l: f64,
    pub c: f64,
    pub v: f64,
    pub vt: f64,
    pub adj: f64,
    pub source: u16,
    pub version: u32,
    pub retrieved_at: Option<Box<str>>,
    /// The exchange's own previous close: a number or null as it was given, None when the bar has no such field.
    pub ldcp: Option<Value>,
    /// Any field a bar carries beyond the known ones (kept so nothing is lost).
    pub extra: Option<Box<serde_json::Map<String, Value>>>,
}

const NONE: u32 = u32::MAX;
/// `source` of a day whose bar did not fit and is kept whole.
const WHOLE: u8 = u8::MAX;

#[derive(Clone, Copy)]
struct Day {
    /// Open, high, low, close, adjusted close, previous close in hundredths.
    px: [u32; 6],
    volume: u32,
    value: [u32; 2],
    /// Fetch time: seconds since 1970 (NONE: no time).
    at: u32,
    at_ms: u16,
    /// Days since 1970-01-01.
    day: u16,
    version: u16,
    source: u8,
    /// How the previous close was given: one of the four below.
    ldcp: u8,
}

const NO_FIELD: u8 = 0;
const NULL: u8 = 1;
const WHOLE_NUMBER: u8 = 2;
const DECIMAL: u8 = 3;

#[derive(Default)]
struct Series {
    days: Vec<Day>,
    whole: BTreeMap<u16, Bar>,
}

/// Bars by "SYMBOL|YYYY-MM-DD", in that order.
#[derive(Default)]
pub struct Bars {
    /// By "SYMBOL|", bar included, so symbols sort as their full keys do.
    symbols: BTreeMap<Box<str>, Series>,
    /// Keys without a plain date.
    odd: BTreeMap<String, Bar>,
    len: usize,
}

fn scaled(x: f64, by: f64) -> Option<u32> {
    if x.is_nan() {
        return Some(NONE);
    }
    let k = (x * by).round();
    ((0.0..NONE as f64).contains(&k) && (k / by).to_bits() == x.to_bits()).then_some(k as u32)
}

fn unscaled(k: u32, by: f64) -> f64 {
    if k == NONE { f64::NAN } else { k as f64 / by }
}

/// Writes `n` as `digits` digits. By hand, like the dates below: chrono's formatter took longer than all the rest of a read.
fn digits(out: &mut String, n: u32, digits: u32) {
    for i in (0..digits).rev() {
        out.push((b'0' + (n / 10u32.pow(i) % 10) as u8) as char);
    }
}

/// Appends YYYY-MM-DD for a day since 1970 (Howard Hinnant's civil_from_days).
fn push_date(out: &mut String, day: u32) {
    let z = day + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    digits(out, yoe + era * 400 + (m <= 2) as u32, 4);
    out.push('-');
    digits(out, m, 2);
    out.push('-');
    digits(out, doy - (153 * mp + 2) / 5 + 1, 2);
}

fn date_text(day: u16) -> String {
    let mut s = String::with_capacity(10);
    push_date(&mut s, day as u32);
    s
}

fn day_of(date: &str) -> Option<u16> {
    let d = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    let n = u16::try_from(d.signed_duration_since(chrono::NaiveDate::default()).num_days()).ok()?;
    (date_text(n) == date).then_some(n)
}

/// 2026-12-10T09:00:00.123Z
fn time_text(at: u32, ms: u16) -> String {
    let mut s = String::with_capacity(24);
    push_date(&mut s, at / 86_400);
    for (before, n, len) in [('T', at / 3_600 % 24, 2), (':', at / 60 % 60, 2), (':', at % 60, 2), ('.', ms as u32, 3)] {
        s.push(before);
        digits(&mut s, n, len);
    }
    s.push('Z');
    s
}

fn time_of(t: Option<&str>) -> Option<(u32, u16)> {
    let Some(t) = t else { return Some((NONE, 0)) };
    let d = chrono::DateTime::parse_from_rfc3339(t).ok()?;
    let (at, ms) = (u32::try_from(d.timestamp()).ok()?, d.timestamp_subsec_millis() as u16);
    (at != NONE && ms < 1_000 && time_text(at, ms) == t).then_some((at, ms))
}

fn pack_ldcp(v: Option<&Value>) -> Option<(u8, u32)> {
    match v {
        None => Some((NO_FIELD, 0)),
        Some(Value::Null) => Some((NULL, 0)),
        Some(Value::Number(n)) => {
            let k = scaled(n.as_f64()?, 100.0)?;
            Some((if n.is_f64() { DECIMAL } else { WHOLE_NUMBER }, k))
        }
        _ => None,
    }
}

fn unpack_ldcp(kind: u8, k: u32) -> Option<Value> {
    match kind {
        NO_FIELD => None,
        NULL => Some(Value::Null),
        WHOLE_NUMBER => Some(Value::from(k / 100)),
        _ => Some(Value::from(k as f64 / 100.0)),
    }
}

fn pack(day: u16, b: &Bar) -> Option<Day> {
    if b.extra.is_some() {
        return None;
    }
    let (at, at_ms) = time_of(b.retrieved_at.as_deref())?;
    let vt = b.vt.to_bits();
    let (ldcp, before) = pack_ldcp(b.ldcp.as_ref())?;
    Some(Day {
        px: [scaled(b.o, 100.0)?, scaled(b.h, 100.0)?, scaled(b.l, 100.0)?, scaled(b.c, 100.0)?, scaled(b.adj, 100.0)?, before],
        volume: scaled(b.v, 1.0)?,
        value: [(vt >> 32) as u32, vt as u32],
        at,
        at_ms,
        day,
        source: u8::try_from(b.source).ok().filter(|s| *s != WHOLE)?,
        version: u16::try_from(b.version).ok()?,
        ldcp,
    })
}

impl Series {
    fn bar(&self, d: &Day) -> Bar {
        if d.source == WHOLE && let Some(b) = self.whole.get(&d.day) {
            return b.clone();
        }
        let p = |i: usize| unscaled(d.px[i], 100.0);
        Bar {
            o: p(0), h: p(1), l: p(2), c: p(3), adj: p(4), v: unscaled(d.volume, 1.0),
            vt: f64::from_bits((d.value[0] as u64) << 32 | d.value[1] as u64),
            source: d.source as u16, version: d.version as u32,
            retrieved_at: (d.at != NONE).then(|| time_text(d.at, d.at_ms).into()),
            ldcp: unpack_ldcp(d.ldcp, d.px[5]),
            extra: None,
        }
    }
}

fn split(key: &str) -> Option<(&str, u16)> {
    let i = key.find('|')? + 1;
    Some((&key[..i], day_of(&key[i..])?))
}

impl Bars {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn insert(&mut self, key: String, b: Bar) {
        let Some((sym, day)) = split(&key) else {
            self.len += self.odd.insert(key, b).is_none() as usize;
            return;
        };
        if !self.symbols.contains_key(sym) {
            self.symbols.insert(sym.into(), Series::default());
        }
        let Some(s) = self.symbols.get_mut(sym) else { return };
        s.whole.remove(&day);
        let d = pack(day, &b).unwrap_or_else(|| {
            s.whole.insert(day, b);
            Day { px: [NONE; 6], volume: NONE, value: [0; 2], at: NONE, at_ms: 0, day, version: 0, source: WHOLE, ldcp: NO_FIELD }
        });
        match s.days.binary_search_by_key(&day, |x| x.day) {
            Ok(i) => s.days[i] = d,
            Err(i) => {
                // Room for a few more, not twice as many: a symbol gets one row a day.
                if s.days.len() == s.days.capacity() {
                    s.days.reserve_exact(s.days.len() / 16 + 8);
                }
                s.days.insert(i, d);
                self.len += 1;
            }
        }
    }

    pub fn get(&self, key: &str) -> Option<Bar> {
        let Some((sym, day)) = split(key) else { return self.odd.get(key).cloned() };
        let s = self.symbols.get(sym)?;
        s.days.binary_search_by_key(&day, |x| x.day).ok().map(|i| s.bar(&s.days[i]))
    }

    pub fn remove(&mut self, key: &str) {
        let gone = match split(key) {
            None => self.odd.remove(key).is_some(),
            Some((sym, day)) => self.symbols.get_mut(sym).is_some_and(|s| {
                s.whole.remove(&day);
                s.days.binary_search_by_key(&day, |x| x.day).map(|i| s.days.remove(i)).is_ok()
            }),
        };
        self.len -= gone as usize;
    }

    /// Every bar whose key starts with `p` ("" for all), in key order, as `f` makes it.
    pub fn map<T>(&self, p: &str, mut f: impl FnMut(&str, &Bar) -> T) -> Vec<T> {
        let mut out = Vec::with_capacity(if p.is_empty() { self.len } else { 0 });
        let mut odd = self.odd.range(p.to_string()..).take_while(|(k, _)| k.starts_with(p)).peekable();
        // A prefix that reaches into the date names one symbol; a shorter one names all that begin with it.
        let from = p.find('|').map_or(p, |i| &p[..=i]);
        for (sym, s) in self.symbols.range::<str, _>((std::ops::Bound::Included(from), std::ops::Bound::Unbounded)).take_while(|(k, _)| k.starts_with(from)) {
            // One key text for the whole symbol; only its date is written again.
            let mut key = String::with_capacity(sym.len() + 10);
            key.push_str(sym);
            if p.is_empty() || p == &**sym {
                out.reserve(s.days.len());
            }
            for d in &s.days {
                key.truncate(sym.len());
                push_date(&mut key, d.day as u32);
                if !key.starts_with(p) {
                    continue;
                }
                while let Some((k, b)) = odd.next_if(|(k, _)| k.as_str() < key.as_str()) {
                    out.push(f(k, b));
                }
                out.push(f(&key, &s.bar(d)));
            }
        }
        out.extend(odd.map(|(k, b)| f(k, b)));
        out
    }

    /// The bars of one date in symbol order, as `f` makes them from the symbol and the bar.
    pub fn on<T>(&self, date: &str, mut f: impl FnMut(&str, &Bar) -> T) -> Vec<T> {
        let mut out = Vec::new();
        let Some(day) = day_of(date) else {
            out.extend(self.odd.iter().filter_map(|(k, b)| k.split_once('|').filter(|x| x.1 == date).map(|x| f(x.0, b))));
            return out;
        };
        for (sym, s) in &self.symbols {
            let Ok(i) = s.days.binary_search_by_key(&day, |x| x.day) else { continue };
            out.push(f(&sym[..sym.len() - 1], &s.bar(&s.days[i])));
        }
        out
    }

    /// Whether any symbol has a bar on this date.
    pub fn any_on(&self, date: &str) -> bool {
        match day_of(date) {
            Some(day) => self.symbols.values().any(|s| s.days.binary_search_by_key(&day, |x| x.day).is_ok()),
            None => self.odd.keys().any(|k| k.split_once('|').is_some_and(|x| x.1 == date)),
        }
    }

    /// Bytes held, and how many bars had to be kept whole.
    pub fn bytes(&self) -> (usize, usize) {
        let one = |b: &Bar| std::mem::size_of::<Bar>() + 24 + b.retrieved_at.as_ref().map_or(0, |s| s.len()) + b.extra.as_ref().map_or(0, |x| crate::memreport::map_bytes(x));
        let whole = self.symbols.values().map(|s| s.whole.len()).sum::<usize>() + self.odd.len();
        let packed: usize = self.symbols.iter().map(|(k, s)| k.len() + 72 + s.days.capacity() * std::mem::size_of::<Day>() + s.whole.values().map(one).sum::<usize>()).sum();
        (packed + self.odd.iter().map(|(k, b)| k.capacity() + one(b)).sum::<usize>(), whole)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(c: f64, at: Option<&str>) -> Bar {
        Bar { o: 1.1, h: 0.07, l: f64::NAN, c, v: 1_234_567.0, vt: 98_765_432.123_456, adj: f64::NAN, source: 1, version: 2, retrieved_at: at.map(Into::into), ldcp: None, extra: None }
    }
    fn same(a: &Bar, b: &Bar) -> bool {
        let bits = |x: &Bar| [x.o, x.h, x.l, x.c, x.v, x.vt, x.adj].map(|f| if f.is_nan() { 1 } else { f.to_bits() });
        bits(a) == bits(b) && a.source == b.source && a.version == b.version && a.retrieved_at == b.retrieved_at && a.ldcp == b.ldcp && a.extra == b.extra
    }

    /// Every day a bar can have, and times across them, against chrono.
    #[test]
    fn dates_as_chrono_writes_them() {
        for day in 0..=u16::MAX {
            assert_eq!(date_text(day), chrono::DateTime::from_timestamp(day as i64 * 86_400, 0).unwrap().format("%Y-%m-%d").to_string());
        }
        for i in 0..50_000u32 {
            let (at, ms) = (i.wrapping_mul(85_899) % NONE, (i % 1000) as u16);
            assert_eq!(time_text(at, ms), chrono::DateTime::from_timestamp(at as i64, ms as u32 * 1_000_000).unwrap().to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
        }
    }

    /// Against a plain map with the same bars: same values bit for bit, same order, same prefixes, same removals.
    #[test]
    fn same_as_a_plain_map() {
        assert_eq!(std::mem::size_of::<Day>(), 48);
        let before = [None, Some(Value::Null), Some(Value::from(231)), Some(Value::from(231.0)), Some(Value::from(445.28)), Some(Value::from(-1)), Some(Value::from(1.234)), Some(Value::from("x"))];
        let closes = [2.25, 0.0, -0.0, -3.5, 1.005, 123.456, 1e12, f64::NAN, 42_949_672.95, 4_000_000.01];
        let times = [None, Some("2026-12-10T09:00:00.123Z"), Some("2026-12-10T09:00:00Z"), Some("2026-12-10T14:00:00.123+05:00"), Some("x")];
        let (mut plain, mut packed) = (BTreeMap::new(), Bars::default());
        let mut n = 0;
        for sym in ["AB", "ABC", "AB-R", "A", "Ü"] {
            for date in ["2026-12-10", "1999-01-04", "2026-12-09", "1960-01-01", "2026-1-5", "", "2200-01-01", "2026-12-11"] {
                let mut b = bar(closes[n % closes.len()], times[n % times.len()]);
                b.ldcp = before[n % before.len()].clone();
                if n % 7 == 0 {
                    b.version = 70_000;
                }
                if n % 11 == 0 {
                    b.extra = Some(Box::new(serde_json::json!({ "note": "x" }).as_object().unwrap().clone()));
                }
                if n % 13 == 0 {
                    b.source = 255;
                }
                plain.insert(format!("{sym}|{date}"), b.clone());
                packed.insert(format!("{sym}|{date}"), b);
                n += 1;
            }
        }
        plain.insert("nobar".into(), bar(1.0, None));
        packed.insert("nobar".into(), bar(1.0, None));
        let check = |plain: &BTreeMap<String, Bar>, packed: &Bars| {
            assert_eq!(plain.len(), packed.len());
            for p in ["", "A", "AB", "AB|", "AB|2026", "AB|2026-12-1", "AB-R|", "ZZ", "n"] {
                let want: Vec<_> = plain.iter().filter(|(k, _)| k.starts_with(p)).collect();
                let got = packed.map(p, |k, b| (k.to_string(), b.clone()));
                assert_eq!(want.iter().map(|x| x.0).collect::<Vec<_>>(), got.iter().map(|x| &x.0).collect::<Vec<_>>(), "{p}");
                assert!(want.iter().zip(&got).all(|(a, b)| same(a.1, &b.1)), "{p}");
            }
            assert!(plain.iter().all(|(k, b)| packed.get(k).is_some_and(|x| same(b, &x))));
            for date in ["2026-12-10", "2026-12-09", "2026-1-5", "", "2200-01-01", "2020-01-01"] {
                let want: Vec<_> = plain.iter().filter_map(|(k, b)| k.split_once('|').filter(|x| x.1 == date).map(|x| (x.0.to_string(), b.clone()))).collect();
                let got = packed.on(date, |s, b| (s.to_string(), b.clone()));
                assert_eq!(want.iter().map(|x| &x.0).collect::<Vec<_>>(), got.iter().map(|x| &x.0).collect::<Vec<_>>(), "{date}");
                assert!(want.iter().zip(&got).all(|(a, b)| same(&a.1, &b.1)));
                assert_eq!(packed.any_on(date), !want.is_empty());
            }
        };
        check(&plain, &packed);
        // Replaced: a whole bar by a packed one and the other way round.
        for (i, k) in plain.keys().cloned().collect::<Vec<_>>().into_iter().enumerate() {
            let b = bar(if i % 2 == 0 { 9.5 } else { 9.123_456 }, None);
            plain.insert(k.clone(), b.clone());
            packed.insert(k, b);
        }
        check(&plain, &packed);
        for k in ["AB|2026-12-10", "AB|2026-1-5", "nobar", "AB|2001-01-01", "gone"] {
            plain.remove(k);
            packed.remove(k);
        }
        check(&plain, &packed);
    }
}
