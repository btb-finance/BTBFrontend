//! What funding really paid. Two sources, never mixed in one series:
//!  * the exchange's own list of past payments, read for the markets of the leading pairs and for the ones a person opens
//!    (at most 600 markets, 31 days each, about 6 KB a market, so about 4 MB);
//!  * our own notes, one number an hour, for exchanges that publish no list (31 days for GMX and Paradex) and as a
//!    stand-in for every other market (8 days). At most 9,000 series, about 8 MB in all.
//! Both are written to BTB_DATA_DIR every half hour and read back at the start, so a restart loses at most half an hour of
//! notes. A number is only given when the time it speaks of was really covered: nothing is stretched or guessed.

use super::venues::{get, num, send, venue, Fail};
use super::FundingRow;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex, RwLock};
use std::time::{Duration, Instant};

pub const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
const KEEP: i64 = 31 * DAY;
const MAX_MARKETS: usize = 600;
const MAX_NOTES: usize = 9000;
/// Payments are booked some seconds or minutes after the hour: a window begins and ends at ten past.
const LATE: i64 = 600;

/// Payments of one market, oldest first: when, and how many % of the position a long paid (minus: got).
#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub paid: Vec<(i64, f64)>,
    /// The longest time one payment may stand for. A longer silence is a gap in what we know.
    pub longest: i64,
    /// Everything up to here is in the list.
    pub known_to: i64,
    pub source: &'static str,
}
pub const EXCHANGE: &str = "payments published by the exchange";
pub const NOTES: &str = "our own hourly notes";

impl Series {
    /// The time each payment stands for, in seconds.
    fn span(&self, i: usize) -> i64 {
        let gap = |a: usize, b: usize| self.paid[b].0 - self.paid[a].0;
        let d = if i > 0 { gap(i - 1, i) } else if self.paid.len() > 1 { gap(0, 1) } else { HOUR };
        // Rounded, since one is booked a little sooner or later than the next.
        (((d as f64 / HOUR as f64).round() as i64).max(1) * HOUR).min(self.longest)
    }

    /// The sum of the payments after `from` up to `to`, and the seconds they stand for.
    pub fn sum(&self, from: i64, to: i64) -> (f64, i64) {
        let a = self.paid.partition_point(|p| p.0 <= from);
        let b = self.paid.partition_point(|p| p.0 <= to);
        (a..b).fold((0.0, 0), |(s, c), i| (s + self.paid[i].1, c + self.span(i)))
    }

    /// Each hour that ends in (from, to]: the part of a payment that belongs to it, or None when we do not know.
    pub fn hourly(&self, from: i64, to: i64) -> Vec<Option<f64>> {
        let n = ((to - from) / HOUR).max(0);
        let mut out = vec![None; n as usize];
        for i in self.paid.partition_point(|p| p.0 <= from)..self.paid.len() {
            let hours = self.span(i) / HOUR;
            // The hour a payment falls in is the last one it stands for.
            let last = (self.paid[i].0 - from - 1).div_euclid(HOUR);
            for h in (last + 1 - hours).max(0)..=last.min(n - 1) { out[h as usize] = Some(self.paid[i].1 / hours as f64); }
        }
        out
    }

    /// How long the list goes back from its end without a gap, in seconds.
    pub fn unbroken(&self) -> i64 {
        let mut i = self.paid.len();
        let mut from = self.known_to;
        while i > 0 && from - self.paid[i - 1].0 <= self.longest + 2 * LATE {
            i -= 1;
            from = self.paid[i].0;
        }
        if i == self.paid.len() { 0 } else { self.known_to - from + self.span(i) }
    }
}

/// The end of the windows of two lists: the last full hour both know, at ten past.
pub fn end_of(series: &[&Series]) -> i64 {
    let k = series.iter().map(|s| s.known_to).min().unwrap_or(0);
    (k - LATE).div_euclid(HOUR) * HOUR + LATE
}

/// What a pair, or one leg, earned over a time that both lists cover.
#[derive(Clone, Debug, PartialEq)]
pub struct Won {
    pub hours: i64,
    pub covered: f64,
    /// % of the position on one side, before fees.
    pub pct: f64,
    /// Times the hourly result changed between plus and minus.
    pub changes: usize,
    /// Lowest and highest hour, as a yearly rate.
    pub low: f64,
    pub high: f64,
    /// Share of the hours that paid in the direction of the whole result.
    pub same_way: f64,
    pub steady: bool,
}

/// A long at one place and a short at another; no long means the coin itself is held, which pays nothing.
/// None unless at least 95% of the time is covered on both sides.
pub fn won(long: Option<&Series>, short: Option<&Series>, hours: i64, end: i64) -> Option<Won> {
    let from = end - hours * HOUR;
    let legs: Vec<(&Series, f64)> = long.map(|s| (s, -1.0)).into_iter().chain(short.map(|s| (s, 1.0))).collect();
    if legs.is_empty() { return None; }
    let (mut pct, mut least) = (0.0, i64::MAX);
    for (s, sign) in &legs {
        let (sum, covered) = s.sum(from, end);
        pct += sign * sum;
        least = least.min(covered);
    }
    if (least as f64) < 0.95 * (hours * HOUR) as f64 { return None; }
    let lines: Vec<(Vec<Option<f64>>, f64)> = legs.iter().map(|(s, sign)| (s.hourly(from, end), *sign)).collect();
    let net: Vec<(usize, f64)> = (0..hours as usize).filter_map(|h| lines.iter().map(|(l, sign)| l[h].map(|x| x * sign)).sum::<Option<f64>>().map(|x| (h, x))).collect();
    if net.is_empty() { return None; }
    // Under a ten thousandth of a percent an hour (1% a year) is nothing, not a change of direction.
    let signs: Vec<f64> = net.iter().filter(|x| x.1.abs() > 1e-4).map(|x| x.1.signum()).collect();
    let year = |x: f64| x * 8760.0;
    let same_way = net.iter().filter(|x| x.1 * pct > 0.0).count() as f64 / net.len() as f64;
    // Steady: nine hours of ten pay the same way, and no single part of the time made more than half of the result.
    // The parts are 6 hours of a day, a day of a week, 3 days of a month.
    let part = match hours { ..=24 => 6, ..=168 => 24, _ => 72 };
    let mut parts: HashMap<usize, f64> = HashMap::new();
    for (h, x) in &net { *parts.entry(h / part).or_default() += x; }
    let lumpy = parts.values().any(|p| p * pct.signum() > 0.5 * pct.abs());
    // And calm: it turned at most once in 42 hours (4 times a week), no hour cost more than an average hour pays, and no
    // hour paid more than five times the average.
    let changes = signs.windows(2).filter(|w| w[0] != w[1]).count();
    let mean = pct.abs() / net.len() as f64;
    let calm = changes as i64 * 42 <= hours && net.iter().map(|x| x.1 * pct.signum()).all(|x| (-mean..=5.0 * mean).contains(&x));
    Some(Won {
        hours, covered: (least as f64 / HOUR as f64).min(hours as f64), pct,
        changes,
        low: year(net.iter().map(|x| x.1).fold(f64::MAX, f64::min)), high: year(net.iter().map(|x| x.1).fold(f64::MIN, f64::max)),
        same_way, steady: pct.abs() > 1e-6 && same_way >= 0.9 && !lumpy && calm,
    })
}

// ---- our own notes ----

/// One series of notes: the mean yearly rate of each hour in hundredths of a percent, MISSING where we did not look.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct Note { first: i64, hours: Vec<i32>, hour: i64, sum: f64, n: u32 }
const MISSING: i32 = i32::MIN;
static NOTED: LazyLock<RwLock<HashMap<String, Note>>> = LazyLock::new(Default::default);

fn key(venue: &str, market: &str) -> String { format!("{venue}|{market}") }

impl Note {
    fn add(&mut self, now: i64, apr: f64, keep: usize) {
        let h = now.div_euclid(HOUR);
        if h != self.hour { self.close(); self.hour = h; }
        self.sum += apr;
        self.n += 1;
        // Room goes away in one step a day, not an hour at a time.
        if self.hours.len() > keep + 24 { let cut = self.hours.len() - keep; self.hours.drain(..cut); self.first += cut as i64; self.hours.shrink_to_fit(); }
    }
    /// An hour counts when it was looked at three times or more.
    fn close(&mut self) {
        if self.n >= 3 {
            if self.hours.is_empty() { self.first = self.hour; }
            let at = (self.hour - self.first).max(0) as usize;
            if at > 40 * 24 { self.hours.clear(); self.first = self.hour; }
            let at = (self.hour - self.first).max(0) as usize;
            while self.hours.len() < at { self.hours.push(MISSING); }
            if self.hours.len() == at { self.hours.push((self.sum / f64::from(self.n) * 100.0).round().clamp(-2e9, 2e9) as i32); }
        }
        (self.sum, self.n) = (0.0, 0);
    }
    fn series(&self) -> Option<Series> {
        let paid: Vec<(i64, f64)> = self.hours.iter().enumerate().filter(|(_, x)| **x != MISSING).map(|(i, x)| ((self.first + i as i64 + 1) * HOUR, f64::from(*x) / 100.0 / 8760.0)).collect();
        // Known to ten past the end of the last hour written down.
        let known_to = paid.last()?.0 + LATE;
        Some(Series { paid, longest: HOUR, known_to, source: NOTES })
    }
}

pub fn note(now: i64, rows: &[FundingRow]) {
    let mut g = NOTED.write().unwrap();
    let full = g.len() >= MAX_NOTES;
    for r in rows {
        let k = key(&r.venue, &r.raw_market);
        if full && !g.contains_key(&k) { continue; }
        let keep = if venue(&r.venue).is_some_and(|v| v.past) { 8 * 24 } else { 31 * 24 };
        g.entry(k).or_default().add(now, r.apr_pct, keep);
    }
    // A market that went away leaves after three days.
    let old = now.div_euclid(HOUR) - 72;
    g.retain(|_, n| n.hour > old);
}

// ---- payments published by the exchange ----

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct Paid { at: i64, seen: i64, paid: Vec<(u32, f32)> }
static PAID: LazyLock<RwLock<HashMap<String, Paid>>> = LazyLock::new(Default::default);

impl Paid {
    /// The usual time between payments lately.
    fn step(&self) -> i64 {
        let n = self.paid.len();
        if n < 2 { return HOUR; }
        (((f64::from(self.paid[n - 1].0 - self.paid[n - 2].0) / HOUR as f64).round() as i64).max(1) * HOUR).min(DAY)
    }
    /// Until its next payment falls due, a list read once is still the whole list.
    fn known_to(&self, now: i64) -> i64 {
        let due = self.paid.last().map_or(0, |p| i64::from(p.0)) + self.step() + LATE;
        if now < due { now } else { self.at.max(due.min(now)) }
    }
    fn stale(&self, now: i64) -> bool {
        now - self.at > 5 * HOUR || (now - self.at > 50 * 60 && now >= self.paid.last().map_or(0, |p| i64::from(p.0)) + self.step() + LATE / 2)
    }
    fn series(&self, longest: i64, now: i64) -> Option<Series> {
        if self.paid.is_empty() { return None; }
        Some(Series { paid: self.paid.iter().map(|p| (i64::from(p.0), f64::from(p.1))).collect(), longest, known_to: self.known_to(now), source: EXCHANGE })
    }
}

/// The best list we hold for a market, none older than nine hours at its end.
pub fn series(venue_name: &str, market: &str, now: i64) -> Option<Series> {
    let v = venue(venue_name)?;
    let k = key(venue_name, market);
    let longest = if v.hourly { HOUR } else if venue_name == "MEXC" { DAY } else { 8 * HOUR };
    let paid = PAID.read().unwrap().get(&k).and_then(|p| p.series(longest, now));
    paid.or_else(|| NOTED.read().unwrap().get(&k).and_then(Note::series)).filter(|s| now - s.known_to < 9 * HOUR)
}

// ---- asking for them, gently: one market at a time for each exchange, a second apart ----

/// A market to read: its exchange, its name there, and the number Lighter knows it by.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Market { pub venue: &'static str, pub name: String, pub id: Option<String> }
#[derive(Default)]
struct Queue { first: Vec<Market>, later: Vec<Market>, rest: HashMap<String, i64> }
static QUEUE: LazyLock<Mutex<Queue>> = LazyLock::new(Default::default);

impl Market {
    pub fn of(r: &FundingRow) -> Option<Market> {
        let v = venue(&r.venue).filter(|v| v.past)?;
        Some(Market { venue: v.name, name: r.raw_market.clone(), id: r.history_id.clone() })
    }
    fn key(&self) -> String { key(self.venue, &self.name) }
}

/// The markets of the leading pairs, best first. Replaces the last wish.
pub fn want(list: Vec<Market>, now: i64) {
    {
        let mut p = PAID.write().unwrap();
        for m in &list { if let Some(x) = p.get_mut(&m.key()) { x.seen = now; } }
    }
    QUEUE.lock().unwrap().later = list;
}

fn needs(m: &Market, now: i64, q: &Queue) -> bool {
    q.rest.get(&m.key()).is_none_or(|t| *t <= now) && PAID.read().unwrap().get(&m.key()).is_none_or(|p| p.stale(now))
}

/// Puts these markets first and waits up to `wait` for them. Says how many are still not read.
pub async fn read_now(list: Vec<Market>, wait: Duration) -> usize {
    let now = chrono::Utc::now().timestamp();
    let list: Vec<Market> = { let q = QUEUE.lock().unwrap(); list.into_iter().filter(|m| needs(m, now, &q)).take(60).collect() };
    if list.is_empty() { return 0; }
    { let mut q = QUEUE.lock().unwrap(); for m in &list { if q.first.len() < 300 && !q.first.contains(m) { q.first.push(m.clone()); } } }
    let t = Instant::now();
    loop {
        let left = { let q = QUEUE.lock().unwrap(); list.iter().filter(|m| needs(m, now, &q)).count() };
        if left == 0 || t.elapsed() >= wait { return left; }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn next_of(v: &'static str, now: i64) -> Option<Market> {
    let mut q = QUEUE.lock().unwrap();
    q.rest.retain(|_, t| *t > now);
    if let Some(i) = q.first.iter().position(|m| m.venue == v) {
        let m = q.first.remove(i);
        if needs(&m, now, &q) { return Some(m); }
    }
    q.later.iter().find(|m| m.venue == v && needs(m, now, &q)).cloned()
}

/// One quiet worker for each exchange that publishes its past.
pub fn start(http: &reqwest::Client) {
    for v in super::venues::VENUES.iter().filter(|v| v.past) {
        let http = http.clone();
        tokio::spawn(async move {
            loop {
                let now = chrono::Utc::now().timestamp();
                let Some(m) = next_of(v.name, now) else { tokio::time::sleep(Duration::from_millis(400)).await; continue };
                let last = PAID.read().unwrap().get(&m.key()).and_then(|p| p.paid.last().map(|x| i64::from(x.0)));
                // Everything new since the last one we hold, or the whole month.
                let since = last.filter(|t| now - t < 20 * DAY).unwrap_or(now - KEEP);
                match ask(&http, &m, since, now).await {
                    Ok(list) => keep(&m, list, now),
                    Err(e) => {
                        tracing::info!(venue = m.venue, market = m.name, why = %e, "past funding not read");
                        QUEUE.lock().unwrap().rest.insert(m.key(), now + 15 * 60);
                        // A refusal is meant for all of our requests, not only for this market.
                        if !matches!(e, Fail::Format | Fail::Status(400 | 404)) { tokio::time::sleep(Duration::from_secs(120)).await; }
                    }
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
    }
}

fn keep(m: &Market, mut list: Vec<(i64, f64)>, now: i64) {
    list.retain(|p| p.1.is_finite() && p.0 > now - KEEP && p.0 <= now + 60);
    let mut g = PAID.write().unwrap();
    let k = m.key();
    if !g.contains_key(&k) && g.len() >= MAX_MARKETS && let Some(old) = g.iter().min_by_key(|(_, p)| p.seen).map(|(k, _)| k.clone()) { g.remove(&old); }
    let p = g.entry(k).or_default();
    merge(&mut p.paid, list);
    p.paid.retain(|x| i64::from(x.0) > now - KEEP);
    p.paid.shrink_to_fit();
    (p.at, p.seen) = (now, now);
}

/// Adds what is new. The same payment told twice, a second apart, is one payment.
fn merge(have: &mut Vec<(u32, f32)>, list: Vec<(i64, f64)>) {
    have.extend(list.into_iter().map(|(t, x)| (t as u32, x as f32)));
    have.sort_by_key(|p| p.0);
    have.dedup_by(|b, a| b.0 - a.0 < 20 * 60);
}

fn ms(v: &Value) -> Option<i64> { num(v).map(|t| (t / 1000.0) as i64) }
fn iso(v: &Value) -> Option<i64> {
    let s = v.as_str()?;
    chrono::DateTime::parse_from_rfc3339(s).map(|d| d.timestamp()).ok().or_else(|| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f").ok().map(|d| d.and_utc().timestamp()))
}
fn rows(v: &Value) -> &[Value] { v.as_array().map_or(&[], |a| a) }

/// One entry of an exchange's list: when, and the % of the position a long paid.
pub fn entry(venue: &str, r: &Value) -> Option<(i64, f64)> {
    let (t, x) = match venue {
        "Hyperliquid" => (ms(&r["time"]), num(&r["fundingRate"])),
        "Binance" | "Aster" | "BingX" | "Bitget" | "OKX" => (ms(&r["fundingTime"]), if venue == "OKX" { num(&r["realizedRate"]).or_else(|| num(&r["fundingRate"])) } else { num(&r["fundingRate"]) }),
        "Bybit" => (ms(&r["fundingRateTimestamp"]), num(&r["fundingRate"])),
        "Gate" => (r["t"].as_i64(), num(&r["r"])),
        "KuCoin" => (ms(&r["timepoint"]), num(&r["fundingRate"])),
        "dYdX" => (iso(&r["effectiveAt"]), num(&r["rate"])),
        // Already in percent; the side named is the one that pays.
        "Lighter" => (r["timestamp"].as_i64(), num(&r["rate"]).map(|x| x / 100.0 * if r["direction"] == "short" { -1.0 } else { 1.0 })),
        "Kraken Futures" => (iso(&r["timestamp"]), num(&r["relativeFundingRate"])),
        "Deribit" => (ms(&r["timestamp"]), num(&r["interest_1h"])),
        "MEXC" => (ms(&r["settleTime"]), num(&r["fundingRate"])),
        "Aevo" => (num(&r[1]).map(|t| (t / 1e9) as i64), num(&r[2])),
        "Extended" => (ms(&r["T"]), num(&r["f"])),
        "Orderly" => (ms(&r["funding_rate_timestamp"]), num(&r["funding_rate"])),
        "Pacifica" => (ms(&r["created_at"]), num(&r["funding_rate"])),
        "Backpack" => (iso(&r["intervalEndTimestamp"]), num(&r["fundingRate"])),
        _ => return None,
    };
    Some((t?, x? * 100.0))
}

/// The payments after `since`. Lists that come in pages are followed back until `since`, a quarter second apart.
async fn ask(http: &reqwest::Client, m: &Market, since: i64, now: i64) -> Result<Vec<(i64, f64)>, Fail> {
    let (s, name) = (m.name.as_str(), m.venue);
    let hours = (now - since) / HOUR + 2;
    let mut out: Vec<(i64, f64)> = Vec::new();
    let mut to = now;
    let mut from = since;
    for page in 1..=16 {
        let (since_ms, to_ms) = (from * 1000, to * 1000 + 999);
        let v = match name {
            "Hyperliquid" => serde_json::from_slice(&send(http.post("https://api.hyperliquid.xyz/info").json(&json!({ "type": "fundingHistory", "coin": s, "startTime": since_ms }))).await?).map_err(|_| Fail::Format)?,
            "Binance" => get(http, &format!("https://fapi.binance.com/fapi/v1/fundingRate?symbol={s}&startTime={since_ms}&limit=1000")).await?,
            "Aster" => get(http, &format!("https://fapi.asterdex.com/fapi/v1/fundingRate?symbol={s}&startTime={since_ms}&limit=1000")).await?,
            "Bybit" => get(http, &format!("https://api.bybit.com/v5/market/funding/history?category=linear&symbol={s}&startTime={since_ms}&endTime={to_ms}&limit=200")).await?,
            "OKX" => get(http, &format!("https://www.okx.com/api/v5/public/funding-rate-history?instId={s}&after={to_ms}&limit=100")).await?,
            "Bitget" => get(http, &format!("https://api.bitget.com/api/v2/mix/market/history-fund-rate?symbol={s}&productType=USDT-FUTURES&pageSize=100&pageNo={page}")).await?,
            "Gate" => get(http, &format!("https://api.gateio.ws/api/v4/futures/usdt/funding_rate?contract={s}&from={since}&to={now}&limit=1000")).await?,
            "KuCoin" => get(http, &format!("https://api-futures.kucoin.com/api/v1/contract/funding-rates?symbol={s}&from={since_ms}&to={to_ms}")).await?,
            "dYdX" => get(http, &format!("https://indexer.dydx.trade/v4/historicalFunding/{s}?limit={}", hours.min(1000))).await?,
            "Lighter" => get(http, &format!("https://mainnet.zklighter.elliot.ai/api/v1/fundings?market_id={}&resolution=1h&start_timestamp={since}&end_timestamp={now}&count_back={}", m.id.as_deref().ok_or(Fail::Format)?, hours.min(750))).await?,
            "Kraken Futures" => get(http, &format!("https://futures.kraken.com/derivatives/api/v3/historical-funding-rates?symbol={s}")).await?,
            "Deribit" => get(http, &format!("https://www.deribit.com/api/v2/public/get_funding_rate_history?instrument_name={s}&start_timestamp={since_ms}&end_timestamp={to_ms}")).await?,
            "MEXC" => get(http, &format!("https://contract.mexc.com/api/v1/contract/funding_rate/history?symbol={s}&page_num={page}&page_size=200")).await?,
            "BingX" => get(http, &format!("https://open-api.bingx.com/openApi/swap/v2/quote/fundingRate?symbol={s}&limit={}", hours.min(750))).await?,
            "Aevo" => get(http, &format!("https://api.aevo.xyz/funding-history?instrument_name={s}&limit=50&start_time={since}000000000&end_time={to}999000000")).await?,
            "Extended" => get(http, &format!("https://api.starknet.extended.exchange/api/v1/info/{s}/funding?startTime={since_ms}&endTime={to_ms}&limit=1000")).await?,
            "Orderly" => get(http, &format!("https://api-evm.orderly.org/v1/public/funding_rate_history?symbol={s}&start_t={since_ms}&end_t={to_ms}&page={page}&size=100")).await?,
            "Pacifica" => get(http, &format!("https://api.pacifica.fi/api/v1/funding_rate/history?symbol={s}&limit={}", hours.min(750))).await?,
            "Backpack" => get(http, &format!("https://api.backpack.exchange/api/v1/fundingRates?symbol={s}&limit={}", hours.min(1000))).await?,
            _ => return Err(Fail::Format),
        };
        let l = list_in(name, &v).ok_or(Fail::Format)?;
        let got: Vec<(i64, f64)> = l.iter().filter_map(|r| entry(name, r)).collect();
        if !l.is_empty() && got.is_empty() { return Err(Fail::Format); }
        let (Some(first), Some(last)) = (got.iter().map(|p| p.0).min(), got.iter().map(|p| p.0).max()) else { break };
        out.extend(&got);
        let full = match name { "Hyperliquid" => 500, "Bybit" | "MEXC" => 200, "OKX" | "Bitget" | "KuCoin" | "Orderly" => 100, "Aevo" => 50, _ => usize::MAX };
        // Hyperliquid tells the oldest first, all others the newest.
        if l.len() < full || first <= since && name != "Hyperliquid" { break; }
        to = first - 1;
        if name == "Hyperliquid" { from = last + 1; }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    Ok(out)
}

/// Where the list sits in the answer. None when the answer is an error in a friendly dress (HTTP 200 with a code).
pub fn list_in<'a>(venue: &str, v: &'a Value) -> Option<&'a [Value]> {
    let l = match venue {
        "Hyperliquid" | "Binance" | "Aster" | "Gate" | "Backpack" => v,
        "Bybit" => &v["result"]["list"],
        "dYdX" => &v["historicalFunding"],
        "Lighter" => &v["fundings"],
        "Kraken Futures" => &v["rates"],
        "Deribit" => &v["result"],
        "MEXC" => &v["data"]["resultList"],
        "Aevo" => &v["funding_history"],
        "Orderly" => &v["data"]["rows"],
        _ => &v["data"],
    };
    l.is_array().then(|| rows(l))
}

// ---- kept across restarts ----

#[derive(serde::Serialize, serde::Deserialize)]
struct Saved<N, P> { notes: N, paid: P }

pub fn save() {
    let s = Saved { notes: NOTED.read().unwrap().clone(), paid: PAID.read().unwrap().clone() };
    crate::persist::save("funding-past", &s);
}

pub fn load() {
    if let Some(s) = crate::persist::load_stream::<Saved<HashMap<String, Note>, HashMap<String, Paid>>>("funding-past") {
        let known: HashSet<&str> = super::venues::VENUES.iter().map(|v| v.name).collect();
        let ours = |k: &String| k.split('|').next().is_some_and(|v| known.contains(v));
        *NOTED.write().unwrap() = s.notes.into_iter().filter(|(k, _)| ours(k)).collect();
        *PAID.write().unwrap() = s.paid.into_iter().filter(|(k, _)| ours(k)).collect();
    }
}

/// (markets with payments, their bytes, series of notes, their bytes)
pub fn held() -> (usize, usize, usize, usize) {
    let (p, n) = (PAID.read().unwrap(), NOTED.read().unwrap());
    (p.len(), p.iter().map(|(k, x)| k.capacity() + 64 + x.paid.capacity() * 8).sum(), n.len(), n.iter().map(|(k, x)| k.capacity() + 80 + x.hours.capacity() * 4).sum())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn past(v: &str) -> Vec<(i64, f64)> {
        let f: Value = serde_json::from_str(include_str!("fixtures.json")).unwrap();
        let mut l: Vec<(i64, f64)> = rows(&f["past"][v]).iter().map(|r| entry(v, r).unwrap_or_else(|| panic!("{v}: {r}"))).collect();
        l.sort_by_key(|p| p.0);
        l
    }
    pub fn of(paid: Vec<(i64, f64)>, longest: i64, known_to: i64) -> Series { Series { paid, longest, known_to, source: EXCHANGE } }
    fn near(a: f64, b: f64) { assert!((a - b).abs() < 1e-9, "{a} is not {b}"); }
    const T: i64 = 1_800_000_000; // a full hour
    /// `n` payments of `x`, `step` hours apart, the last one at T.
    pub fn flat(n: i64, step: i64, x: f64) -> Series { of((0..n).rev().map(|i| (T - i * step * HOUR, x)).collect(), step * HOUR, T + 1000) }

    #[test]
    fn every_exchange_tells_its_past() {
        for v in super::super::venues::VENUES.iter().filter(|v| v.past && !matches!(v.name, "OKX" | "Kraken Futures")) {
            let l = past(v.name);
            assert!(l.len() >= 20, "{} {}", v.name, l.len());
            for p in &l { assert!((1_795_600_000..1_798_400_000).contains(&p.0) && p.1.abs() < 5.0, "{} {p:?}", v.name); }
        }
        // From the documentation of the two that cannot be reached from here.
        assert_eq!(entry("OKX", &json!({ "fundingRate": "0.0001", "realizedRate": "0.0002", "fundingTime": "1798372800000" })), Some((1_798_372_800, 0.02)));
        assert_eq!(entry("Kraken Futures", &json!({ "timestamp": "2026-12-27T12:00:00Z", "fundingRate": -4.0e-10, "relativeFundingRate": -0.0001 })), Some((1_798_372_800, -0.01)));
        // Lighter's short payment is a minus.
        assert_eq!(entry("Lighter", &json!({ "timestamp": 5, "rate": "0.0012", "direction": "short" })).map(|p| (p.1 * 1e6).round()), Some(-1200.0));
        assert!(list_in("KuCoin", &json!({ "code": "400100", "msg": "no" })).is_none());
    }

    #[test]
    fn a_result_is_the_sum_of_what_was_paid() {
        // 0.01% every 8 hours: 3 payments a day.
        let s = flat(100, 8, 0.01);
        let end = end_of(&[&s]);
        let (d, w, m) = (won(None, Some(&s), 24, end).unwrap(), won(None, Some(&s), 168, end).unwrap(), won(None, Some(&s), 720, end).unwrap());
        near(d.pct, 0.03); near(w.pct, 0.21); near(m.pct, 0.9);
        assert_eq!((d.covered, w.covered, m.covered), (24.0, 168.0, 720.0));
        assert!(w.steady && w.changes == 0);
        near(w.low, 10.95); near(w.high, 10.95);
        // A long at the same place loses what the short got; a pair of the two is nothing.
        near(won(Some(&s), None, 24, end).unwrap().pct, -0.03);
        near(won(Some(&s), Some(&s), 24, end).unwrap().pct, 0.0);
        assert!(!won(Some(&s), Some(&s), 24, end).unwrap().steady);
        assert!(won(None, None, 24, end).is_none());
    }

    /// The fault of 2026-12-27: some minutes of samples were shown as the result of a day and, times seven, of a week.
    #[test]
    fn a_short_past_is_never_stretched() {
        let s = flat(5, 1, 0.5);
        let end = end_of(&[&s]);
        for h in [24, 168, 720] { assert!(won(None, Some(&s), h, end).is_none()); }
        // Two days known: the day has its own sum, the week has none.
        let mut two = flat(48, 1, 0.5);
        two.paid[10].1 = 9.0; // outside the last day
        assert_eq!(won(None, Some(&two), 24, end).map(|w| w.pct), Some(12.0));
        assert!(won(None, Some(&two), 168, end).is_none());
        assert_eq!(two.unbroken() / HOUR, 48);
        // The other leg is new: no result for the pair, though one leg has one.
        assert!(won(Some(&two), Some(&s), 24, end).is_none());
        // A hole of three hours in a day is more than 5%.
        let mut hole = flat(48, 1, 0.5);
        hole.paid.drain(40..43);
        assert!(won(None, Some(&hole), 24, end).is_none());
        assert_eq!(hole.unbroken() / HOUR, 5);
    }

    /// INIT, real payments of December 2026. Hyperliquid took from shorts almost every hour of the week; the others turned.
    #[test]
    fn init_is_told_as_it_was() {
        let end = 1_798_384_200 - HOUR; // ten past two
        for v in ["Hyperliquid", "Gate", "KuCoin", "Bitget", "Aster"] {
            let s = of(past(v), if v == "Hyperliquid" { HOUR } else { 8 * HOUR }, end + 100);
            let (d, w) = (won(None, Some(&s), 24, end).unwrap(), won(None, Some(&s), 168, end));
            // The saved page of Bitget ends after 140 hours: it has no week.
            let Some(w) = w else { assert_eq!((v, s.unbroken() / HOUR), ("Bitget", 141)); continue };
            // Hyperliquid paid one way in 97% of the hours, but with hours from -4,380% to +2,269% a year: not steady.
            assert_eq!(w.same_way >= 0.9, v == "Hyperliquid", "{v} {w:?}");
            assert!(!w.steady, "{v} {w:?}");
            assert!(w.changes >= 2 && w.low < 0.0, "{v} {w:?}");
            let (sum, _) = s.sum(end - 168 * HOUR, end);
            near(w.pct, sum);
            assert!((w.pct - 7.0 * d.pct).abs() > 0.2, "{v}: seven days are not one day times seven");
        }
    }

    /// Nothing for weeks and then a jump is a spike, not a steady rate.
    #[test]
    fn one_good_day_does_not_make_it_steady() {
        let mut s = flat(200, 1, 0.0001);
        for p in s.paid.iter_mut().rev().take(24) { p.1 = 0.2; }
        let w = won(None, Some(&s), 168, end_of(&[&s])).unwrap();
        assert!(w.same_way == 1.0 && w.changes == 0 && !w.steady);
    }

    /// MOVR and O, 2026-12-28: called steady with 22 and 18 turns in a week, and hours from -1,182% to +3,795% a year.
    #[test]
    fn a_wild_week_is_not_steady() {
        let week = |f: &dyn Fn(usize) -> f64| { let mut s = flat(200, 1, 0.02); for (i, p) in s.paid.iter_mut().enumerate() { p.1 = f(i); } won(None, Some(&s), 168, end_of(&[&s])).unwrap() };
        assert!(week(&|_| 0.02).steady);
        // One small hour the other way every 20 hours: 95% on one side, but it turns some 16 times.
        let w = week(&|i| if i % 20 == 10 { -0.005 } else { 0.02 });
        assert!(w.same_way >= 0.9 && w.changes > 4 && !w.steady, "{w:?}");
        // One hour that takes more than an average hour pays, and one that pays far more.
        for x in [-0.1, 0.4] { let w = week(&|i| if i == 100 { x } else { 0.02 }); assert!(w.changes <= 2 && !w.steady, "{w:?}"); }
        // A single small turn is still steady.
        assert!(week(&|i| if i == 100 { -0.005 } else { 0.02 }).steady);
    }

    #[test]
    fn two_rhythms_meet_hour_by_hour() {
        // Long pays 0.08 every 8 hours, short gets 0.02 every hour: 0.01 a year of hours apart.
        let (long, short) = (flat(30, 8, 0.08), flat(200, 1, 0.02));
        let w = won(Some(&long), Some(&short), 24, end_of(&[&long, &short])).unwrap();
        near(w.pct, 0.24);
        assert!((w.low - 0.01 * 8760.0).abs() < 1e-6 && (w.high - w.low).abs() < 1e-6 && w.steady);
        // Payments booked some seconds late count once, in their own hour.
        let late = of(short.paid.iter().map(|p| (p.0 + 26, p.1)).collect(), HOUR, T + 1000);
        assert_eq!(won(None, Some(&late), 24, end_of(&[&late])).unwrap().covered, 24.0);
        near(won(None, Some(&late), 24, end_of(&[&late])).unwrap().pct, 0.48);
    }

    #[test]
    fn notes_count_only_hours_we_looked_at() {
        let mut n = Note::default();
        for h in 0..30 {
            if h == 5 { continue; }
            for i in 0..12 { n.add(T + h * HOUR + i * 300, 87.6, 24 * 8); }
        }
        let s = n.series().unwrap();
        assert_eq!((s.paid.len(), s.source), (28, NOTES), "the open hour and the missed one are left out");
        assert_eq!(s.known_to, T + 29 * HOUR + LATE);
        assert!((s.paid[0].1 - 0.01).abs() < 1e-9);
        assert!((won(None, Some(&s), 23, end_of(&[&s])).unwrap().pct - 0.23).abs() < 1e-9);
        assert!(won(None, Some(&s), 28, end_of(&[&s])).is_some() && won(None, Some(&s), 72, end_of(&[&s])).is_none());
        // Two looks are not an hour.
        let mut few = Note::default();
        for h in 0..4 { for i in 0..2 { few.add(T + h * HOUR + i, 5.0, 100); } }
        assert!(few.series().is_none());
        // It stays within its room.
        let mut long = Note::default();
        for h in 0..900 { for i in 0..3 { long.add(T + h * HOUR + i, 5.0, 192); } }
        assert!(long.hours.len() <= 192 + 25);
        assert_eq!(long.series().unwrap().paid.last().unwrap().0, T + 899 * HOUR);
    }

    #[test]
    fn saved_and_read_back_the_same() {
        let mut n = Note::default();
        for h in 0..30 { for i in 0..3 { n.add(T + h * HOUR + i, 5.0, 192); } }
        let p = Paid { at: 5, seen: 6, paid: vec![(1, 0.5), (4000, -0.25)] };
        let s = Saved { notes: HashMap::from([("GMX|BTC".to_string(), n.clone())]), paid: HashMap::from([("Gate|X".to_string(), p.clone())]) };
        let b: Saved<HashMap<String, Note>, HashMap<String, Paid>> = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(b.notes["GMX|BTC"].series(), n.series());
        assert_eq!((b.notes["GMX|BTC"].n, b.paid["Gate|X"].at, &b.paid["Gate|X"].paid), (3, 5, &p.paid));
    }

    #[test]
    fn a_list_stays_whole_until_the_next_payment() {
        let p = Paid { at: T + 60, seen: 0, paid: vec![((T - 8 * HOUR) as u32, 0.1), (T as u32, 0.1)] };
        assert_eq!(p.known_to(T + 7 * HOUR), T + 7 * HOUR);
        assert!(!p.stale(T + 4 * HOUR) && p.stale(T + 8 * HOUR + 400) && p.stale(T + 6 * HOUR));
        // Then it is known up to the moment that payment fell due, not further.
        assert_eq!(p.known_to(T + 12 * HOUR), T + 8 * HOUR + LATE);
        let mut have = vec![(100u32, 0.5f32)];
        merge(&mut have, vec![(7300, 0.2), (100, 0.5), (3700, 0.1), (3701, 0.1)]);
        assert_eq!(have, vec![(100, 0.5), (3700, 0.1), (7300, 0.2)]);
    }
}
