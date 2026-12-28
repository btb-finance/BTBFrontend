//! Perpetual funding: the rates of every exchange now (`funding_rates`), pairs that pay and what they really paid
//! (`funding_arb`), one pair worked out in money (`funding_calc`) and its past day by day (`funding_past`).
//!
//! `venues` reads the exchanges every 5 minutes, `history` keeps what was really paid, `calc` does the arithmetic.
//! Rates are % per 8 hours and a simple yearly rate. What a pair earned is only given for time that was really covered.

mod calc;
pub mod history;
mod listed;
pub mod venues;

use crate::store::Index;
use crate::tools::{bad, opt_str, ToolError};
use history::{Market, Series, Won};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, LazyLock, RwLock};
use std::time::Duration;
use venues::{venue, VENUES};

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FundingRow {
    pub venue: String,
    pub venue_type: String,
    pub symbol: String,
    pub raw_market: String,
    pub rate_per_payment_pct: f64,
    pub interval_hours: f64,
    pub rate_8h_pct: f64,
    pub apr_pct: f64,
    pub next_funding_time: Option<i64>,
    /// For one coin, also where a contract stands for 1,000 of them.
    pub mark_price: Option<f64>,
    pub index_price: Option<f64>,
    pub open_interest_usd: Option<f64>,
    pub volume_24h_usd: Option<f64>,
    pub trade_url: String,
    pub taker_fee_bps: f64,
    pub maker_fee_bps: f64,
    pub maintenance_margin_pct: Option<f64>,
    /// crypto, stock, fund, index, commodity or currency, where the exchange says so.
    pub asset_kind: Option<&'static str>,
    pub history_id: Option<String>,
    /// Where the two sides do not mirror each other (GMX): what each side pays a year, borrowing fee included.
    pub long_cost_apr_pct: Option<f64>,
    pub short_cost_apr_pct: Option<f64>,
    pub units: f64,
}

impl FundingRow {
    fn long_cost(&self) -> f64 { self.long_cost_apr_pct.unwrap_or(self.apr_pct) }
    fn short_gain(&self) -> f64 { self.short_cost_apr_pct.map_or(self.apr_pct, |c| -c) }
    fn past(&self, now: i64) -> Option<Series> { history::series(&self.venue, &self.raw_market, now) }
    fn key(&self) -> (String, String) { (self.venue.clone(), self.raw_market.clone()) }
}

#[derive(Clone, Default)]
pub struct FundingSnapshot {
    pub updated_at: i64,
    pub tracked_venues: usize,
    pub reporting_venues: Vec<String>,
    pub failed_venues: Vec<String>,
    /// Why each of them failed.
    pub failed_why: Vec<(String, String)>,
    pub rows: Vec<FundingRow>,
}

static STATE: LazyLock<RwLock<Arc<FundingSnapshot>>> = LazyLock::new(|| RwLock::new(Arc::new(FundingSnapshot { tracked_venues: VENUES.len(), ..Default::default() })));
/// What a short got at each market over 24 hours, 7 and 30 days, worked out after every round: only for the order of the list.
type Sums = [Option<f64>; 3];
static SUMS: LazyLock<RwLock<HashMap<(String, String), Sums>>> = LazyLock::new(Default::default);
const WINDOWS: [(&str, i64); 3] = [("last24h", 24), ("last7d", 168), ("last30d", 720)];

pub fn snapshot() -> Arc<FundingSnapshot> {
    STATE.read().unwrap().clone()
}

/// The first cause of an error, without the address it was sent to.
fn deepest(e: &dyn std::error::Error) -> String {
    let mut e = e;
    while let Some(s) = e.source() { e = s; }
    e.to_string()
}

fn r4(x: f64) -> f64 { (x * 10_000.0).round() / 10_000.0 }
fn r2(x: f64) -> f64 { (x * 100.0).round() / 100.0 }

/// Collect once across all exchanges, update the rates in memory and our notes, and persist to Postgres.
pub async fn collect_once(http: &reqwest::Client, store: &Index) -> (usize, usize) {
    let results = futures::future::join_all(VENUES.iter().map(|v| async move { (v.name, venues::fetch(v.name, http).await) })).await;
    let (mut reporting, mut why, mut rows) = (Vec::new(), Vec::new(), Vec::new());
    for (name, res) in results {
        match res {
            Ok(mut list) => {
                reporting.push(name.to_string());
                let sane = |x: f64| x.is_finite() && x.abs() <= 5_000.0;
                list.retain(|r| sane(r.apr_pct) && sane(r.long_cost()) && sane(r.short_gain()));
                rows.append(&mut list);
            }
            Err(e) => {
                tracing::info!(venue = name, why = %e, "funding not read");
                why.push((name.to_string(), e.to_string()));
            }
        }
    }
    listed::refresh(http).await;
    name_kinds(&mut rows);
    let now = chrono::Utc::now().timestamp();
    history::note(now, &rows);

    // One row for each exchange and coin: Postgres refuses a batch that names the same key twice.
    let mut seen = HashSet::new();
    let db_rows: Vec<(String, String, f64, f64, Option<f64>, Option<f64>, Option<f64>)> = per_venue(rows.iter())
        .into_iter()
        .filter(|r| seen.insert((r.venue.clone(), r.symbol.clone())))
        .map(|r| (r.venue.clone(), r.symbol.clone(), r.rate_8h_pct, r.apr_pct, r.mark_price, r.open_interest_usd, r.volume_24h_usd))
        .collect();
    store.record_funding(&db_rows).await;

    add_up(&rows, now);
    let rep_count = reporting.len();
    let snap = FundingSnapshot { updated_at: now, tracked_venues: VENUES.len(), reporting_venues: reporting, failed_venues: why.iter().map(|w| w.0.clone()).collect(), failed_why: why, rows };
    history::want(leading(&snap), now);
    *STATE.write().unwrap() = Arc::new(snap);
    (rep_count, VENUES.len())
}

/// Gives each stock or fund the kind the US list says. An exchange that does not tell what a contract is gets the kind
/// the others give for the same letters, but only at the same price: the letters alone can also be a coin's.
fn name_kinds(rows: &mut [FundingRow]) {
    let mut paper: HashMap<String, Vec<f64>> = HashMap::new();
    for r in rows.iter().filter(|r| matches!(r.asset_kind, Some("stock" | "fund"))) { paper.entry(r.symbol.clone()).or_default().extend(r.mark_price); }
    for r in rows.iter_mut() {
        if r.asset_kind.is_none() && let Some((p, l)) = r.mark_price.zip(paper.get(&r.symbol)) && l.iter().any(|x| (x / p - 1.0).abs() <= 0.1) { r.asset_kind = Some("stock"); }
        if matches!(r.asset_kind, Some("stock" | "fund")) && let Some((_, fund)) = listed::of(&r.symbol) { r.asset_kind = Some(if fund { "fund" } else { "stock" }); }
    }
}

/// The full name of a stock or fund, never for a coin with the same letters.
fn full_name(symbol: &str, kind: Option<&str>) -> Option<String> { matches!(kind, Some("stock" | "fund")).then(|| listed::of(symbol)).flatten().map(|x| x.0) }

fn add_up(rows: &[FundingRow], now: i64) {
    let sums = rows.iter().filter_map(|r| r.past(now).map(|s| (r.key(), sums_of(&s)))).collect();
    *SUMS.write().unwrap() = sums;
}

/// Start the background funding collector (runs immediately on startup, then every 5 minutes).
pub fn start(http: reqwest::Client, store: Index) {
    history::load();
    history::start(&http);
    tokio::spawn(async move {
        let mut round = 0u32;
        loop {
            let (rep, tot) = collect_once(&http, &store).await;
            tracing::info!(reporting = rep, tracked = tot, "funding collector round finished");
            round += 1;
            // The first rounds fill the lists; then every half hour.
            if round == 2 || round.is_multiple_of(6) { history::save(); }
            // What the exchanges tell of their past in between counts from the next minute on.
            // The first round runs while the whole server starts and may miss some: the second follows after a minute.
            for _ in 0..if round == 1 { 1 } else { 5 } {
                tokio::time::sleep(Duration::from_secs(60)).await;
                add_up(&snapshot().rows, chrono::Utc::now().timestamp());
            }
        }
    });
}

/// For /health: what the past rates hold in memory.
pub fn mem_stats() -> Value {
    let (markets, a, notes, b) = history::held();
    json!({ "markets": markets, "marketsKb": a / 1024, "notes": notes, "notesKb": b / 1024, "contractFacts": venues::facts_held() })
}

fn sums_of(s: &Series) -> Sums {
    let end = history::end_of(&[s]);
    WINDOWS.map(|(_, h)| { let (x, covered) = s.sum(end - h * history::HOUR, end); (covered as f64 >= 0.95 * (h * history::HOUR) as f64).then_some(x) })
}

// ---- pairs ----

/// One contract for each exchange and coin: the one most traded.
fn per_venue<'a>(rows: impl Iterator<Item = &'a FundingRow>) -> Vec<&'a FundingRow> {
    let mut m: BTreeMap<(&str, &str), &FundingRow> = BTreeMap::new();
    let size = |r: &FundingRow| r.volume_24h_usd.or(r.open_interest_usd).unwrap_or(0.0);
    for r in rows {
        let at = m.entry((r.symbol.as_str(), r.venue.as_str())).or_insert(r);
        if size(r) > size(at) { *at = r; }
    }
    m.into_values().collect()
}

/// Long at `long` (None: the coin itself is held), short at `short`.
#[derive(Clone, Copy)]
struct Pair<'a> { long: Option<&'a FundingRow>, short: &'a FundingRow }

/// The coin itself is bought and sold on a DEX: about 0.1% each way.
const SPOT_BPS: f64 = 10.0;
const FAR: f64 = 3.0;

impl Pair<'_> {
    fn spread(&self) -> f64 { self.short.short_gain() - self.long.map_or(0.0, FundingRow::long_cost) }
    /// Opening and closing both sides at once, in % of one side.
    fn fees(&self) -> f64 { r4((self.short.taker_fee_bps + self.long.map_or(SPOT_BPS, |l| l.taker_fee_bps)) * 2.0 / 100.0) }
    fn gap(&self) -> Option<f64> {
        let (s, l) = (self.short.mark_price?, self.long?.mark_price?);
        (l > 0.0).then(|| r4((s - l) / l * 100.0))
    }
    /// The same letters can name a coin on one exchange and a stock on another. Where both say what it is, they must agree.
    fn same_thing(&self) -> bool {
        match (self.long.and_then(|l| l.asset_kind), self.short.asset_kind) { (Some(a), Some(b)) => (a == "crypto") == (b == "crypto"), _ => true }
    }
    fn kind(&self) -> Option<&'static str> { self.short.asset_kind.or(self.long.and_then(|l| l.asset_kind)) }
    /// The day's trading of the smaller side; None when one of them does not tell.
    fn volume(&self) -> Option<f64> { let s = self.short.volume_24h_usd?; self.long.map_or(Some(s), |l| l.volume_24h_usd.map(|v| v.min(s))) }
    fn after_fees(&self, sums: &dyn Fn(&FundingRow) -> Sums) -> Sums {
        let s = sums(self.short);
        let l = self.long.map_or([Some(0.0); 3], sums);
        std::array::from_fn(|i| s[i].zip(l[i]).map(|(s, l)| s - l - self.fees()))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Sort { Now, Window(usize), Proven }

/// What puts one pair before another: larger is first.
fn rank(sort: Sort, p: &Pair, sums: &dyn Fn(&FundingRow) -> Sums) -> (i8, f64) {
    let now = p.spread();
    match sort {
        Sort::Now => (0, now),
        Sort::Window(i) => p.after_fees(sums)[i].map_or((0, now), |x| (1, x)),
        Sort::Proven => {
            if p.gap().is_some_and(|g| g.abs() > FAR) { return (-2, now); }
            let [d, w, _] = p.after_fees(sums);
            match (w, d) { (Some(w), _) if w > 0.0 => (3, w), (None, Some(d)) if d > 0.0 => (2, d), (None, None) => (1, now), (Some(w), _) => (0, w), (None, Some(d)) => (0, d) }
        }
    }
}
fn before(a: &(i8, f64), b: &(i8, f64)) -> std::cmp::Ordering { b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)) }

/// Every pair of two exchanges for one coin, the paying way round. Two equal rates go the way that paid in the past.
fn pairs_of<'a>(rows: &[&'a FundingRow], sums: &dyn Fn(&FundingRow) -> Sums) -> Vec<Pair<'a>> {
    let mut out = Vec::new();
    for (i, a) in rows.iter().copied().enumerate() {
        for b in rows[i + 1..].iter().copied().filter(|b| b.venue != a.venue) {
            let (p, q) = (Pair { long: Some(a), short: b }, Pair { long: Some(b), short: a });
            let turned = if (p.spread() - q.spread()).abs() > 1e-9 { q.spread() > p.spread() } else { let s = |x: &Pair| x.after_fees(sums).into_iter().rev().flatten().next(); s(&q) > s(&p) };
            let p = if turned { q } else { p };
            if p.same_thing() { out.push(p); }
        }
    }
    out
}

/// The markets whose past is worth reading: the pairs that pay most now and whose prices agree, then the best known ones,
/// then the other exchanges of the first coins. At most 400.
fn leading(snap: &FundingSnapshot) -> Vec<Market> {
    let sums = known_sums;
    let mut by: HashMap<&str, Vec<&FundingRow>> = HashMap::new();
    for r in per_venue(snap.rows.iter()) { by.entry(&r.symbol).or_default().push(r); }
    let mut best: Vec<Pair> = Vec::new();
    for rows in by.values() {
        let l: Vec<Pair> = pairs_of(rows, &sums).into_iter().filter(|p| p.gap().is_some_and(|g| g.abs() <= FAR) && p.volume().is_none_or(|v| v >= 100_000.0) && p.spread() >= 5.0).collect();
        for sort in [Sort::Now, Sort::Proven] { best.extend(l.iter().min_by(|a, b| before(&rank(sort, a, &sums), &rank(sort, b, &sums)))); }
    }
    let mut proven = best.clone();
    best.sort_by(|a, b| b.spread().total_cmp(&a.spread()));
    proven.sort_by(|a, b| before(&rank(Sort::Proven, a, &sums), &rank(Sort::Proven, b, &sums)));
    let (mut out, mut seen) = (Vec::new(), HashSet::new());
    let first: Vec<&str> = ["BTC", "ETH", "SOL"].into_iter().chain(best.iter().take(60).map(|p| p.short.symbol.as_str())).collect();
    let rest = first.iter().flat_map(|s| by.get(s).into_iter().flatten().copied());
    for r in proven.iter().take(80).chain(best.iter().take(240)).flat_map(|p| p.long.into_iter().chain([p.short])).chain(rest) {
        if let Some(m) = Market::of(r) && out.len() < 400 && seen.insert(r.key()) { out.push(m); }
    }
    out
}

fn known_sums(r: &FundingRow) -> Sums { SUMS.read().unwrap().get(&r.key()).copied().unwrap_or_default() }

const RISKS: &[&str] = &[
    "The rate can turn at any payment, and then you pay instead of being paid.",
    "Each side can be liquidated alone when the price moves far, also while the other side is in profit.",
    "Your money sits on two exchanges. Moving it from one to the other takes time.",
    "The two prices can drift apart, so closing can cost more than the funding paid.",
    "Very high rates usually last only hours, most of all on small or new markets.",
];

/// What one side of a pair gets or pays now, for a person: "you get 5.2% a day".
fn in_words(side_gain_apr: f64) -> String {
    let day = side_gain_apr / 365.0;
    match day.abs() {
        d if d < 0.00005 => "no payment now".into(),
        d => format!("you {} {} a day", if day > 0.0 { "get" } else { "pay" }, if d < 0.01 { "under 0.01%".to_string() } else if d < 1.0 { format!("{d:.2}%") } else { format!("{d:.1}%") }),
    }
}

/// For a pair, steady means steadily earning: losing every hour is not what anyone asks for.
fn pays(w: &Won) -> bool { w.steady && w.pct > 0.0 }

fn days_text(h: i64) -> &'static str { match h { 24 => "24 hours", 168 => "7 days", _ => "30 days" } }

fn window_json(w: &Won, fees: f64, side: f64) -> Value {
    json!({
        "hours": w.hours, "hoursCovered": r2(w.covered),
        "beforeFeesPct": r4(w.pct), "afterFeesPct": r4(w.pct - fees), "beforeFeesUsd": r2(w.pct / 100.0 * side), "afterFeesUsd": r2((w.pct - fees) / 100.0 * side),
        "aprPct": r2(w.pct * 8760.0 / w.hours as f64), "signChanges": w.changes, "lowestAprPct": r2(w.low), "highestAprPct": r2(w.high),
        "hoursInFavorPct": r2(w.same_way * 100.0), "steady": pays(w),
    })
}

/// The past of a pair: a number for each time that is covered, null for the others, and how far back we know.
struct Past { won: [Option<Won>; 3], known: f64, until: Option<i64>, long: Option<&'static str>, short: Option<&'static str> }
fn past_of(p: &Pair, now: i64) -> Past {
    let (l, s) = (p.long.map(|l| l.past(now)), p.short.past(now));
    let mut out = Past { won: [None, None, None], known: 0.0, until: None, long: l.as_ref().and_then(|l| l.as_ref()).map(|l| l.source), short: s.as_ref().map(|s| s.source) };
    let Some(s) = s else { return out };
    let l = match l { Some(None) => return out, Some(Some(l)) => Some(l), None => None };
    let all: Vec<&Series> = l.iter().chain([&s]).collect();
    let end = history::end_of(&all);
    out.won = WINDOWS.map(|(_, h)| history::won(l.as_ref(), Some(&s), h, end));
    out.known = all.iter().map(|x| x.unbroken()).min().unwrap_or(0) as f64 / 86400.0;
    out.until = Some(end);
    out
}

/// How long we have known both sides, when that is too short for a result.
fn known_text(days: f64) -> String {
    match days {
        d if d <= 0.0 => "No past rates known yet".into(),
        d if d < 1.0 => format!("Known for {} so far", many((d * 24.0).floor().max(1.0) as i64, "hour")),
        d => format!("Known for {} so far", many(d.floor() as i64, "day")),
    }
}
fn many(n: i64, what: &str) -> String { format!("{n} {what}{}", if n == 1 { "" } else { "s" }) }

/// The rate now against the longest result known.
fn now_against_past(now: f64, won: &[Option<Won>; 3]) -> Option<String> {
    if now.abs() < 1.0 { return Some("There is no difference between the two now.".into()); }
    let w = won.iter().rev().flatten().next()?;
    let (past, long) = (w.pct * 8760.0 / w.hours as f64, days_text(w.hours));
    if past <= 0.0 { return Some(format!("It pays now, but over the last {long} it lost money.")); }
    (now >= 20.0 && now > 3.0 * past).then(|| format!("Much higher now than over the last {long}: {now:.0}% a year now, {past:.0}% a year then."))
}

fn is_listed(kind: Option<&str>) -> bool { matches!(kind, Some("stock" | "fund" | "index")) }

fn warnings(p: &Pair, words: Option<&String>, won: &[Option<Won>; 3]) -> Vec<String> {
    let mut w = Vec::new();
    match (p.long, p.gap()) {
        (Some(_), Some(g)) if g.abs() > FAR => w.push(format!("The two prices are {:.1}% apart. This can be two different coins with one name, or an exchange in trouble. Closing can cost more than the funding pays.", g.abs())),
        (Some(_), None) => w.push("One exchange does not tell its price. Check that both are the same coin before you trust this.".into()),
        _ => {}
    }
    if let Some(t) = words && p.spread() >= 1.0 { w.push(t.clone()); }
    if won[1].as_ref().is_some_and(|x| !x.steady && x.changes >= 4) { w.push(format!("The payments changed direction {} times in the last 7 days.", won[1].as_ref().map_or(0, |x| x.changes))); }
    if p.volume().is_some_and(|v| v < 100_000.0) { w.push("Little is traded on the smaller side, so opening and closing can move the price.".into()); }
    if let Some(n) = full_name(&p.short.symbol, p.kind()).filter(|n| listed::geared(n)) { w.insert(0, format!("This is {n}: a fund that moves by a multiple of another price, or against it. It is not that company's own share.")); }
    if is_listed(p.kind()) { w.push(STOCK_NOTE.into()); }
    w
}
const STOCK_NOTE: &str = "This follows a stock, fund or index. While its market is closed (nights, weekends, holidays) each exchange prices it in its own way, so the two prices can drift apart.";

fn leg(r: &FundingRow, gain: f64) -> Value {
    let v = venue(&r.venue);
    json!({
        "venue": r.venue, "market": r.raw_market, "logo": v.map(|v| format!("/logo/exchange/{}", v.icon)), "aprPct": r.apr_pct, "gainAprPct": r2(gain), "gainPerDayPct": r4(gain / 365.0), "nowInWords": in_words(gain),
        "everyHours": r.interval_hours, "markPrice": r.mark_price, "openInterestUsd": r.open_interest_usd, "volume24hUsd": r.volume_24h_usd,
        "takerFeePct": r.taker_fee_bps / 100.0, "makerFeePct": r.maker_fee_bps / 100.0, "tradeUrl": r.trade_url,
    })
}

/// A coin's picture only when it is surely this coin: a token with the same letters AND the same price, or the picture an
/// exchange shows for this very contract. Otherwise none, and a page shows the first letter.
fn logo(symbol: &str, price: Option<f64>, kind: Option<&str>, snap: &FundingSnapshot) -> Option<String> {
    let price = price.filter(|p| *p > 0.0)?;
    // The exchanges show Nvidia's picture for a fund that bets against Nvidia.
    if full_name(symbol, kind).is_some_and(|n| listed::geared(&n)) { return None; }
    let near = |x: f64| (x / price - 1.0).abs() <= 0.03;
    // The same contract on two exchanges in a wild hour can be some percent apart.
    let alike = |x: f64| (x / price - 1.0).abs() <= 0.1;
    if !kind.is_some_and(|k| k != "crypto")
        && let Some((c, a, _)) = crate::prices::by_symbol(symbol).into_iter().find(|(_, _, t)| t.live && t.pool_tvl >= 100_000.0 && near(t.usd)) {
        return Some(crate::logos::token_logo_path(c, &a));
    }
    snap.rows.iter().find(|r| r.venue == "MEXC" && r.symbol == symbol && r.mark_price.is_some_and(alike) && venues::icon_of("MEXC", &r.raw_market).is_some()).map(|r| format!("/logo/coin/{}", r.raw_market))
}

fn spot_price(symbol: &str) -> Option<f64> {
    crate::prices::by_symbol(symbol).into_iter().filter(|(_, _, t)| t.live).max_by(|a, b| a.2.pool_tvl.total_cmp(&b.2.pool_tvl)).map(|(_, _, p)| p.usd).filter(|p| p.is_finite() && *p > 0.0)
}

fn pair_json(p: &Pair, side: f64, now: i64, snap: &FundingSnapshot) -> Value {
    let (s, spread, fees) = (p.short, p.spread(), p.fees());
    let past = past_of(p, now);
    let words = now_against_past(spread, &past.won);
    let mut warn = warnings(p, words.as_ref(), &past.won);
    let mut v = json!({
        "kind": if p.long.is_some() { "perp_vs_perp" } else { "spot_vs_perp" }, "symbol": s.symbol,
        "shortVenue": s.venue, "shortAprPct": s.apr_pct, "shortMarkPrice": s.mark_price, "shortTradeUrl": s.trade_url,
        "spreadAprPct": r2(spread), "spreadPerDayPct": r4(spread / 365.0), "estRoundTripFeesPct": fees,
        // Null when the pair pays nothing now: the fees then never come back.
        "breakEvenDays": (spread > 0.0).then(|| r2(fees / (spread / 365.0))),
        "steady": past.won[1].as_ref().map(pays), "steadyOver": "7 days",
        "earned": WINDOWS.iter().zip(&past.won).map(|((k, _), w)| (k.to_string(), w.as_ref().map_or(Value::Null, |w| window_json(w, fees, side)))).collect::<Map<_, _>>(),
        "perSideUsd": side, "knownDays": r2(past.known), "knownInWords": known_text(past.known),
        "measuredUntil": past.until.and_then(|t| chrono::DateTime::from_timestamp(t, 0)).map(|d| d.to_rfc3339()),
        "pastFrom": { "long": past.long, "short": past.short },
        "nowInWords": words, "assetKind": p.kind(), "assetName": full_name(&s.symbol, p.kind()), "smallerSideVolume24hUsd": p.volume(),
        "short": leg(s, s.short_gain()),
        "logo": logo(&s.symbol, s.mark_price.or(p.long.and_then(|l| l.mark_price)), p.kind(), snap),
    });
    if is_listed(p.kind()) { v["usStockMarketClosedNow"] = json!(crate::stocktracker::is_outside_us_market_hours().0); }
    match p.long {
        Some(l) => {
            v["longVenue"] = json!(l.venue);
            v["longAprPct"] = json!(l.apr_pct);
            v["longMarkPrice"] = json!(l.mark_price);
            v["longTradeUrl"] = json!(l.trade_url);
            v["priceGapPct"] = json!(p.gap());
            v["minOpenInterestUsd"] = json!(match (s.open_interest_usd, l.open_interest_usd) { (Some(a), Some(b)) => Some(a.min(b)), (a, b) => a.or(b) });
            v["long"] = leg(l, -l.long_cost());
        }
        None => {
            let spot = spot_price(&s.symbol);
            let basis = s.mark_price.zip(spot).map(|(m, x)| r4((m - x) / x * 100.0));
            v["spotPriceUsd"] = json!(spot);
            v["basisPct"] = json!(basis);
            v["openInterestUsd"] = json!(s.open_interest_usd);
            v["long"] = json!({ "venue": null, "nowInWords": "no payment now", "gainAprPct": 0.0, "gainPerDayPct": 0.0 });
            match basis {
                Some(b) if b.abs() > FAR => warn.insert(0, format!("The contract is {:.1}% away from the coin's own price. This can be two different coins with one name.", b.abs())),
                None => warn.insert(0, "We have no price of the coin itself. Check that it is the same coin as the contract.".into()),
                _ => {}
            }
        }
    }
    v["warnings"] = json!(warn);
    v
}

// ---- arguments ----

/// A number given as a number (JSON, MCP) or as text (a REST query string).
fn f_arg(a: &Map<String, Value>, k: &str) -> Option<f64> {
    a.get(k).and_then(|v| v.as_f64().or_else(|| v.as_str()?.trim().parse().ok())).filter(|x: &f64| x.is_finite())
}
fn yes(a: &Map<String, Value>, k: &str) -> bool { a.get(k).is_some_and(|v| v == true || v == "true" || v == "1") }
fn count(a: &Map<String, Value>, usual: usize, most: usize) -> usize { f_arg(a, "limit").map_or(usual, |x| x.clamp(1.0, most as f64) as usize) }
fn coin_arg(a: &Map<String, Value>) -> Result<Option<String>, ToolError> { Ok(opt_str(a, "symbol")?.map(|s| venues::coin(&s.trim().to_uppercase()).0).filter(|s| !s.is_empty())) }
/// "Gate, KuCoin" into names; a name nobody knows is an error, not an empty list.
fn venues_arg(a: &Map<String, Value>) -> Result<Vec<&'static str>, ToolError> {
    let list: Vec<String> = match a.get("venues") {
        Some(Value::Array(l)) => l.iter().filter_map(|x| x.as_str()).map(String::from).collect(),
        Some(Value::String(s)) => s.split(',').map(String::from).collect(),
        _ => vec![],
    };
    list.iter().map(|x| x.trim()).filter(|x| !x.is_empty()).map(one_venue).collect()
}
fn one_venue(name: &str) -> Result<&'static str, ToolError> {
    venues::find(name).map(|v| v.name).ok_or_else(|| bad(format!("Unknown exchange \"{name}\". Known: {}.", VENUES.iter().map(|v| v.name).collect::<Vec<_>>().join(", "))))
}

fn coverage(snap: &FundingSnapshot) -> Map<String, Value> {
    let why: HashMap<&str, &str> = snap.failed_why.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    let v = json!({
        "updatedAt": chrono::DateTime::from_timestamp(snap.updated_at, 0).map(|d| d.to_rfc3339()),
        "reporting": snap.reporting_venues.len(), "tracked": snap.tracked_venues,
        "coverage": format!("{} of {} venues reporting", snap.reporting_venues.len(), snap.tracked_venues),
        "reportingVenues": snap.reporting_venues, "failedVenues": snap.failed_venues,
        "venues": VENUES.iter().map(|v| json!({ "name": v.name, "type": v.kind, "logo": format!("/logo/exchange/{}", v.icon), "reporting": snap.reporting_venues.iter().any(|x| x == v.name), "notAvailable": why.get(v.name), "publishesPastRates": v.past })).collect::<Vec<_>>(),
        "risks": RISKS,
    });
    match v { Value::Object(m) => m, _ => Map::new() }
}

/// Asks the exchanges for the past of one coin's markets when a person looks at it, and waits a little.
async fn read_coin(symbol: &str, only: &[&str], wait: u64) {
    let snap = snapshot();
    let l = per_venue(snap.rows.iter().filter(|r| r.symbol == symbol && (only.is_empty() || only.contains(&r.venue.as_str())))).into_iter().filter_map(Market::of).collect();
    history::read_now(l, Duration::from_secs(wait)).await;
}

/// `funding_rates`: normalized perp funding rates across all reporting venues (list or matrix view).
pub fn funding_rates(a: &Map<String, Value>) -> Result<Value, ToolError> {
    let snap = snapshot();
    let view = opt_str(a, "view")?.unwrap_or_else(|| "list".into()).to_lowercase();
    let sym_filter = coin_arg(a)?;
    let venue_filter = opt_str(a, "venue")?.map(|s| s.trim().to_lowercase());
    let min_oi = f_arg(a, "minOpenInterestUsd").unwrap_or(0.0);
    let steady_only = yes(a, "steadyOnly");
    let limit = count(a, 100, 500);

    let now = chrono::Utc::now().timestamp();
    // The middle price of a coin over the exchanges: a row far from it may be another coin.
    let mut prices: HashMap<&str, Vec<f64>> = HashMap::new();
    for r in per_venue(snap.rows.iter()) { if let Some(p) = r.mark_price { prices.entry(&r.symbol).or_default().push(p); } }
    let middle: HashMap<&str, f64> = prices.into_iter().filter(|(_, l)| l.len() >= 3).map(|(s, mut l)| { l.sort_by(f64::total_cmp); (s, l[l.len() / 2]) }).collect();

    let mut picked: Vec<&FundingRow> = snap
        .rows
        .iter()
        .filter(|r| sym_filter.as_ref().is_none_or(|s| r.symbol == *s))
        .filter(|r| venue_filter.as_ref().is_none_or(|v| r.venue.to_lowercase().contains(v.as_str())))
        .filter(|r| min_oi <= 0.0 || r.open_interest_usd.unwrap_or(0.0) >= min_oi)
        .collect();
    picked.sort_by(|a, b| b.apr_pct.abs().total_cmp(&a.apr_pct.abs()));
    let mut matched = picked.len();
    // The past is only worked out for rows that are shown, unless it decides which ones are.
    if view != "matrix" && !steady_only { picked.truncate(limit); }

    let mut filtered: Vec<Value> = picked
        .into_iter()
        .filter_map(|r| {
            let past = past_of(&Pair { long: None, short: r }, now);
            let [d, w, m] = &past.won;
            if steady_only && !w.as_ref().is_some_and(|w| w.steady) {
                return None;
            }
            let pct = |w: &Option<Won>| w.as_ref().map(|w| r4(w.pct));
            let off = r.mark_price.zip(middle.get(r.symbol.as_str())).map(|(p, m)| r2((p / m - 1.0) * 100.0));
            Some(json!({
                "venue": r.venue,
                "venueType": r.venue_type,
                "symbol": r.symbol,
                "market": r.raw_market,
                "ratePerPaymentPct": r.rate_per_payment_pct,
                "intervalHours": r.interval_hours,
                "rate8hPct": r.rate_8h_pct,
                "aprPct": r.apr_pct,
                "earned24hPct": pct(d),
                "earned7dPct": pct(w),
                "earned30dPct": pct(m),
                "steady": w.as_ref().map(|w| w.steady),
                "steadyOver": "7 days",
                "past": WINDOWS.iter().zip(&past.won).map(|((k, _), w)| (k.to_string(), w.as_ref().map_or(Value::Null, |w| json!({ "hoursCovered": r2(w.covered), "sumPct": r4(w.pct), "aprPct": r2(w.pct * 8760.0 / w.hours as f64), "signChanges": w.changes, "lowestAprPct": r2(w.low), "highestAprPct": r2(w.high), "steady": w.steady })))).collect::<Map<_, _>>(),
                "knownDays": r2(past.known),
                "pastFrom": past.short,
                "nextFundingTime": r.next_funding_time,
                "markPrice": r.mark_price,
                "openInterestUsd": r.open_interest_usd,
                "volume24hUsd": r.volume_24h_usd,
                "assetKind": r.asset_kind,
                "assetName": full_name(&r.symbol, r.asset_kind),
                "logo": venue(&r.venue).map(|v| format!("/logo/exchange/{}", v.icon)),
                "tradeUrl": r.trade_url,
                "warning": off.filter(|o| o.abs() > FAR).map(|o| format!("Its price is {:.1}% {} the middle of the other exchanges. It may be another coin with the same name, or an exchange in trouble.", o.abs(), if o > 0.0 { "above" } else { "below" })),
            }))
        })
        .collect();
    if steady_only { matched = filtered.len(); }

    let mut head = coverage(&snap);
    if view == "matrix" {
        let mut by_sym: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
        for row in &filtered {
            let sym = row["symbol"].as_str().unwrap_or("").to_string();
            let venue = row["venue"].as_str().unwrap_or("").to_string();
            by_sym.entry(sym).or_default().insert(venue, json!({
                "aprPct": row["aprPct"],
                "rate8hPct": row["rate8hPct"],
                "openInterestUsd": row["openInterestUsd"],
            }));
        }
        let mut matrix: Vec<Value> = by_sym
            .into_iter()
            .filter(|(_, m)| m.len() >= 2 || sym_filter.is_some())
            .map(|(sym, venues)| json!({ "symbol": sym, "venueCount": venues.len(), "venues": venues }))
            .collect();
        matrix.sort_by(|a, b| b["venueCount"].as_u64().cmp(&a["venueCount"].as_u64()));
        matrix.truncate(limit);
        head.insert("view".into(), json!("matrix"));
        head.insert("matrix".into(), json!(matrix));
        return Ok(Value::Object(head));
    }

    filtered.truncate(limit);
    head.insert("view".into(), json!("list"));
    head.insert("matched".into(), json!(matched));
    head.insert("returned".into(), json!(filtered.len()));
    head.insert("rates".into(), json!(filtered));
    head.insert("note".into(), json!("earned24hPct, earned7dPct and earned30dPct are the sum of the payments really made in that time: a short got it, a long paid it (minus: the other way round). Null where less than 95% of the time is known. steady looks at the last 7 days: nine hours of ten on the same side, few changes of direction and no wild swings."));
    Ok(Value::Object(head))
}

/// The tool: for one coin the past of its markets is read first.
pub async fn funding_rates_tool(a: &Map<String, Value>) -> Result<Value, ToolError> {
    if let Some(s) = coin_arg(a)? { read_coin(&s, &[], 5).await; }
    funding_rates(a)
}

/// The caller's limits on one opportunity: how far apart the two prices may be, and whether the rate must have held.
/// A row whose price gap is not known does not pass a price limit.
fn keep_arb(o: &Value, max_gap: Option<f64>, steady_only: bool) -> bool {
    let gap = o["priceGapPct"].as_f64().or_else(|| o["basisPct"].as_f64());
    max_gap.is_none_or(|m| gap.is_some_and(|g| g.abs() <= m)) && (!steady_only || o["steady"] == true)
}

/// Both the day's trading and the open positions reach `min`. Several exchanges tell only one of them: that one decides.
fn big_enough(r: &FundingRow, min: f64) -> bool {
    let l = [r.volume_24h_usd, r.open_interest_usd];
    min <= 0.0 || l.iter().any(Option::is_some) && l.into_iter().flatten().all(|x| x >= min)
}

/// `funding_arb`: pairs that pay, with what they really earned, price gap, fees and warnings.
pub fn funding_arb(a: &Map<String, Value>) -> Result<Value, ToolError> {
    arb_on(&snapshot(), a, chrono::Utc::now().timestamp())
}

/// The tool: for one coin the past of its markets is read first.
pub async fn funding_arb_tool(a: &Map<String, Value>) -> Result<Value, ToolError> {
    if let Some(s) = coin_arg(a)? { read_coin(&s, &venues_arg(a)?, 6).await; }
    funding_arb(a)
}

fn arb_on(snap: &FundingSnapshot, a: &Map<String, Value>, now: i64) -> Result<Value, ToolError> {
    let mode = opt_str(a, "mode")?.unwrap_or_else(|| "all".into()).to_lowercase();
    let only = coin_arg(a)?;
    let all = yes(a, "allPairs");
    if all && only.is_none() { return Err(bad("allPairs needs a symbol, for example symbol=BTC.")); }
    // Every pair of one coin also means the ones that pay nothing now.
    let min_apr = f_arg(a, "minAprPct").unwrap_or(if all { 0.0 } else { 5.0 });
    let limit = count(a, 40, 200);
    let min_oi = f_arg(a, "minOpenInterestUsd").unwrap_or(0.0);
    let min_vol = f_arg(a, "minVolume24hUsd").unwrap_or(0.0);
    let min_size = f_arg(a, "minMarketUsd").unwrap_or(0.0);
    let max_gap = f_arg(a, "maxPriceGapPct");
    let steady_only = yes(a, "steadyOnly");
    let side = f_arg(a, "perSideUsd").unwrap_or(1000.0);
    if !(1.0..=1e9).contains(&side) { return Err(bad("perSideUsd must be from 1 to 1000000000.")); }
    let chosen = venues_arg(a)?;
    let sort = match opt_str(a, "sort")?.unwrap_or_default().as_str() {
        "" | "now" => Sort::Now, "earned24h" => Sort::Window(0), "earned7d" => Sort::Window(1), "earned30d" => Sort::Window(2), "proven" => Sort::Proven,
        x => return Err(bad(format!("Unknown sort \"{x}\". Use now, proven, earned24h, earned7d or earned30d."))),
    };
    // A venue too small to trade on is left out before the pair is chosen, so the next best venue takes its place.
    let usable = |r: &&FundingRow| !r.symbol.is_empty() && only.as_ref().is_none_or(|s| *s == r.symbol) && (min_oi <= 0.0 || r.open_interest_usd.is_some_and(|o| o >= min_oi))
        && r.volume_24h_usd.is_none_or(|v| v >= min_vol) && big_enough(r, min_size) && (chosen.is_empty() || chosen.contains(&r.venue.as_str()));
    let fresh = |r: &FundingRow| r.past(now).map(|s| sums_of(&s)).unwrap_or_default();
    let sums: &dyn Fn(&FundingRow) -> Sums = if only.is_some() { &fresh } else { &known_sums };
    let rows = per_venue(snap.rows.iter().filter(usable));

    let mut list: Vec<((i8, f64), Pair)> = Vec::new();
    if matches!(mode.as_str(), "all" | "perp_vs_perp" | "perp") {
        let mut by_sym: HashMap<&str, Vec<&FundingRow>> = HashMap::new();
        for r in &rows { by_sym.entry(&r.symbol).or_default().push(r); }
        for rows in by_sym.values() {
            let mut l: Vec<_> = pairs_of(rows, sums).into_iter().filter(|p| p.spread() >= min_apr && max_gap.is_none_or(|m| p.gap().is_some_and(|g| g.abs() <= m))).map(|p| (rank(sort, &p, sums), p)).collect();
            l.sort_by(|a, b| before(&a.0, &b.0));
            if !all { l.truncate(1); }
            list.extend(l);
        }
    }
    if matches!(mode.as_str(), "all" | "spot_vs_perp" | "spot") {
        for r in &rows {
            let p = Pair { long: None, short: r };
            if p.spread() >= min_apr && r.asset_kind.is_none_or(|k| k == "crypto") { list.push((rank(sort, &p, sums), p)); }
        }
    }
    // Proven: the pairs that earned and were steady come before those that earned in wild swings.
    if sort == Sort::Proven && !all {
        for (k, p) in list.iter_mut().filter(|x| x.0.0 == 3) { if past_of(p, now).won[1].as_ref().is_some_and(pays) { k.0 = 4; } }
    }
    list.sort_by(|a, b| before(&a.0, &b.0));
    // The price of the coin itself and the steadiness are only known once a row is written out.
    let late = steady_only || max_gap.is_some();
    let mut matched = if late { 0 } else { list.len() };
    let mut opps = Vec::new();
    for (_, p) in &list {
        if late {
            let basis = if p.long.is_some() { p.gap() } else { p.short.mark_price.zip(spot_price(&p.short.symbol)).map(|(m, x)| (m - x) / x * 100.0) };
            let steady = !steady_only || past_of(p, now).won[1].as_ref().is_some_and(pays);
            if !keep_arb(&json!({ "priceGapPct": basis, "steady": steady }), max_gap, steady_only) { continue; }
            matched += 1;
        }
        if opps.len() < limit { opps.push(pair_json(p, side, now, snap)); }
    }
    let mut out = coverage(snap);
    out.insert("matched".into(), json!(matched));
    out.insert("returned".into(), json!(opps.len()));
    if let Some(s) = &only {
        let known = snap.rows.iter().any(|r| r.symbol == *s);
        out.insert("symbol".into(), json!(s));
        let top = list.iter().map(|(_, p)| p).max_by(|a, b| a.spread().total_cmp(&b.spread())).filter(|p| p.spread() >= 1.0);
        out.insert("nowInWords".into(), json!(match top {
            _ if !known => format!("No exchange we read lists {s}."),
            None => format!("There is no difference for {s} between the exchanges now."),
            Some(p) => format!("The largest difference for {s} now is {:.0}% a year, long {} and short on {}.", p.spread(), p.long.map_or("the coin itself".to_string(), |l| format!("on {}", l.venue)), p.short.venue),
        }));
    }
    out.insert("opportunities".into(), json!(opps));
    out.insert("how".into(), json!("Buy (long) on one exchange and sell the same amount (short) on the other. The two price moves cancel out and you collect the difference in funding."));
    out.insert("note".into(), json!("earned is funding only (a change in the gap between the two prices is not counted): the sum of the payments really made in the last 24 hours, 7 and 30 days, in % of one side and in USD for perSideUsd on each side, before and after estimated fees for opening and closing once. Null where less than 95% of that time is known for both sides; knownDays says how far back we know. spreadAprPct is only the rate of this moment as a yearly rate."));
    Ok(Value::Object(out))
}

/// The two rows a person means: the exchange names and the coin, or a plain sentence why not.
fn pick<'a>(snap: &'a FundingSnapshot, a: &Map<String, Value>) -> Result<Pair<'a>, ToolError> {
    let sym = coin_arg(a)?.ok_or_else(|| bad("symbol is required, for example BTC."))?;
    let find = |k: &str| -> Result<Option<&'a FundingRow>, ToolError> {
        let Some(name) = opt_str(a, k)?.filter(|s| !s.trim().is_empty() && !matches!(s.trim().to_lowercase().as_str(), "spot" | "coin")) else { return Ok(None) };
        let v = one_venue(&name)?;
        per_venue(snap.rows.iter().filter(|r| r.symbol == sym && r.venue == v)).first().copied().map(Some).ok_or_else(|| ToolError(match snap.failed_why.iter().find(|f| f.0 == v) {
            Some((_, why)) => format!("{v} is not available: it {why}."),
            None => format!("{v} has no {sym} contract that we know."),
        }))
    };
    let (long, short) = (find("longVenue")?, find("shortVenue")?.ok_or_else(|| bad("shortVenue is required, for example KuCoin. Leave longVenue out, or say spot, to hold the coin itself."))?);
    if long.is_some_and(|l| l.venue == short.venue) { return Err(bad("longVenue and shortVenue must be two different exchanges.")); }
    Ok(Pair { long, short })
}

/// `funding_calc`: one pair in money. It calculates only; nothing is signed, sent or traded.
pub async fn funding_calc(a: &Map<String, Value>) -> Result<Value, ToolError> {
    let ask = calc::Ask::from(a)?;
    let snap = snapshot();
    let p = pick(&snap, a)?;
    history::read_now(p.long.into_iter().chain([p.short]).filter_map(Market::of).collect(), Duration::from_secs(6)).await;
    let now = chrono::Utc::now().timestamp();
    let mut v = calc::work_out(&ask, &p, &past_of(&p, now))?;
    v["pair"] = pair_json(&p, ask.per_side(p.long.is_none()), now, &snap);
    v["risks"] = json!(RISKS);
    Ok(v)
}

/// `funding_past`: what a pair, or one market, paid day by day.
pub async fn funding_past(a: &Map<String, Value>) -> Result<Value, ToolError> {
    let days = f_arg(a, "days").unwrap_or(30.0);
    if a.get("days").is_some_and(|d| !d.is_null()) && f_arg(a, "days").is_none() || !(1.0..=30.0).contains(&days) { return Err(bad("days must be from 1 to 30.")); }
    let snap = snapshot();
    let p = pick(&snap, a)?;
    let left = history::read_now(p.long.into_iter().chain([p.short]).filter_map(Market::of).collect(), Duration::from_secs(8)).await;
    let now = chrono::Utc::now().timestamp();
    let long = p.long.map(|l| l.past(now));
    let mut v = past_json(long.as_ref().map(|l| l.as_ref()), p.short.past(now).as_ref(), days.round() as i64);
    v["symbol"] = json!(p.short.symbol);
    v["longVenue"] = json!(p.long.map(|l| &l.venue));
    v["shortVenue"] = json!(p.short.venue);
    v["stillReading"] = json!(left > 0);
    Ok(v)
}

/// Bars of 1 hour for a day, 8 hours for a week, a day for longer; each only when 95% of its hours are known.
fn past_json(long: Option<Option<&Series>>, short: Option<&Series>, days: i64) -> Value {
    let step = match days { ..=2 => 1, 3..=8 => 8, _ => 24 };
    let mut v = json!({ "days": days, "barHours": step, "bars": [], "daysCovered": 0.0, "from": null, "to": null, "sumPct": null,
        "sources": { "long": long.flatten().map(|l| l.source), "short": short.map(|s| s.source) },
        "note": "pct is what the pair paid in that bar, in % of one side, before fees: what the short got less what the long paid. A bar we do not fully know is null." });
    let Some(short) = short else { return v };
    let long = match long { Some(None) => return v, Some(Some(l)) => Some(l), None => None };
    let all: Vec<&Series> = long.into_iter().chain([short]).collect();
    // A payment stands for the hours before it, so the hours since the last one are not known yet: the bars end there.
    let last = all.iter().filter_map(|s| s.paid.last()).map(|p| p.0 + 600).min().unwrap_or(0);
    let end = history::end_of(&all).min(last.div_euclid(history::HOUR) * history::HOUR + 600);
    let from = end - days * 86400;
    let (s, l) = (short.hourly(from, end), long.map(|l| l.hourly(from, end)));
    let net: Vec<Option<f64>> = (0..s.len()).map(|i| Some(s[i]? - match &l { Some(l) => l[i]?, None => 0.0 })).collect();
    let known = net.iter().flatten().count();
    let time = |t: i64| chrono::DateTime::from_timestamp(t - 600, 0).map(|d| d.to_rfc3339());
    v["bars"] = net.chunks(step as usize).enumerate().map(|(i, c)| {
        let have: Vec<f64> = c.iter().flatten().copied().collect();
        json!({ "from": time(from + i as i64 * step * history::HOUR), "pct": (have.len() as f64 >= 0.95 * c.len() as f64).then(|| r4(have.iter().sum())) })
    }).collect();
    v["daysCovered"] = json!(r2(known as f64 / 24.0));
    if let (Some(a), Some(b)) = (net.iter().position(|x| x.is_some()), net.iter().rposition(|x| x.is_some())) {
        v["from"] = json!(time(from + a as i64 * history::HOUR));
        v["to"] = json!(time(from + (b as i64 + 1) * history::HOUR));
        v["sumPct"] = json!(r4(net.iter().flatten().sum()));
    }
    v
}

/// The address of the picture behind /logo/coin/{market} and /logo/exchange/{name}; only names we know.
pub fn picture(kind: &str, name: &str) -> Option<String> {
    match kind {
        "exchange" => VENUES.iter().find(|v| v.icon == name).map(|v| format!("https://icons.llamao.fi/icons/protocols/{}?w=64&h=64", v.icon)),
        "coin" => venues::icon_of("MEXC", name).filter(|u| u.strip_prefix("https://").and_then(|u| u.split('/').next()).is_some_and(|h| h.ends_with(".mocortech.com") || h.ends_with(".mexc.com"))),
        _ => None,
    }
}

pub fn definitions(read: &Value) -> Vec<Value> {
    let pair = |more: Value| {
        let mut p = json!({
            "symbol": { "type": "string", "description": "The coin, for example BTC." },
            "longVenue": { "type": "string", "description": "The exchange of the long side. Leave it out, or say spot, to hold the coin itself." },
            "shortVenue": { "type": "string", "description": "The exchange of the short side." }
        });
        for (k, v) in more.as_object().into_iter().flatten() { p[k] = v.clone(); }
        p
    };
    vec![
        json!({
            "name": "funding_rates",
            "title": "Normalized perpetual funding rates across venues",
            "description": "Live perpetual funding rates of centralized and decentralized exchanges as % per 8 hours and simple APR (no compounding), with what was really paid over the last 24 hours, 7 and 30 days (null where that time is not fully known), sign changes, lowest and highest rate, and a warning when a price is far from the other exchanges. List or cross-venue matrix. Says which exchanges report and why others do not. Read only.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "view": { "type": "string", "enum": ["list", "matrix"], "description": "list (default) or cross-venue matrix." },
                    "symbol": { "type": "string", "description": "Optional underlying symbol filter (e.g. BTC, ETH, SOL, NVDA)." },
                    "venue": { "type": "string", "description": "Optional venue filter (e.g. Hyperliquid, Binance, Bybit)." },
                    "minOpenInterestUsd": { "type": "number", "minimum": 0, "description": "Minimum open interest in USD." },
                    "steadyOnly": { "type": "boolean", "description": "Only rates that were steady over the last 7 days, really measured: nine hours of ten on the same side, few changes of direction, no day that made most of it and no wild swings." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500, "description": "Rows to return. Default 100." }
                }
            },
            "annotations": read
        }),
        json!({
            "name": "funding_arb",
            "title": "Funding rate arbitrage scanner (perp vs perp and spot vs perp)",
            "description": "Pairs that pay a funding difference: perp against perp (long where funding is low, short where it is high) and spot against perp (hold the coin, short a perp that pays). For each pair: what it really earned over the last 24 hours, 7 and 30 days before and after estimated fees (null where that time is not fully known), how steady it was, the rate now, price gap, fees, the day's volume of the smaller side and plain warnings. One best pair for each coin, or every pair of one coin with allPairs. Read only.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["all", "perp_vs_perp", "spot_vs_perp"], "description": "Arbitrage type. Default all." },
                    "minAprPct": { "type": "number", "description": "Minimum spread now as a yearly %. Default 5, or 0 with allPairs." },
                    "symbol": { "type": "string", "description": "Only this coin (e.g. BTC)." },
                    "allPairs": { "type": "boolean", "description": "With symbol: every pair of exchanges for this coin, not only the best one." },
                    "venues": { "type": "string", "description": "Only these exchanges, separated by commas, for example Gate,KuCoin." },
                    "sort": { "type": "string", "enum": ["now", "proven", "earned24h", "earned7d", "earned30d"], "description": "now (default): largest spread now. proven: pairs that really earned after fees over 7 days first, the steady ones before the others. earned...: result after fees over that time." },
                    "perSideUsd": { "type": "number", "minimum": 1, "description": "USD on each side for the results in dollars. Default 1000." },
                    "minOpenInterestUsd": { "type": "number", "minimum": 0, "description": "Leave out venues with less open interest than this for the coin. 1000000 removes thin markets." },
                    "minVolume24hUsd": { "type": "number", "minimum": 0, "description": "Leave out venues that traded less than this in 24 hours." },
                    "minMarketUsd": { "type": "number", "minimum": 0, "description": "Leave out markets where the day's volume or the open interest is under this. 1000000 hides small markets. An exchange that tells only one of the two is judged by that one." },
                    "maxPriceGapPct": { "type": "number", "minimum": 0, "description": "Leave out rows where the two prices are further apart than this %. 1 removes coins in trouble." },
                    "steadyOnly": { "type": "boolean", "description": "Only pairs that were steady over the last 7 days, really measured: nine hours of ten on the same side, few changes of direction, no day that made most of it and no wild swings." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200, "description": "Opportunities to return. Default 40." }
                }
            },
            "annotations": read
        }),
        json!({
            "name": "funding_calc",
            "title": "Funding pair calculator",
            "description": "One funding pair in dollars: position and margin on each side, fees, the result at the rates really paid over 24 hours, 7 and 30 days and, told apart, at the rate now, days until the fees are back, and an approximate liquidation price for each side with the margin assumption written out. Calculates only: nothing is signed, sent or traded.",
            "inputSchema": { "type": "object", "required": ["symbol", "shortVenue", "amountUsd"], "properties": pair(json!({
                "amountUsd": { "type": "number", "minimum": 1, "description": "All of your money for both sides, in USD." },
                "leverage": { "type": "number", "minimum": 1, "maximum": 100, "description": "Position size for each dollar of margin. Default 1." },
                "days": { "type": "number", "minimum": 1, "maximum": 365, "description": "How long it stays open. Default 30." },
                "orderType": { "type": "string", "enum": ["taker", "maker"], "description": "taker (at once, default) or maker (waiting orders) fees." }
            })) },
            "annotations": read
        }),
        json!({
            "name": "funding_past",
            "title": "Past funding of a pair",
            "description": "What a funding pair, or one market alone, really paid over up to 30 days, as bars for a chart, with how far back it is known and the source: the exchange's own published payments or our hourly notes. Unknown parts are null. Read only.",
            "inputSchema": { "type": "object", "required": ["symbol", "shortVenue"], "properties": pair(json!({ "days": { "type": "integer", "minimum": 1, "maximum": 30, "description": "Days back. Default 30." } })) },
            "annotations": read
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use history::tests::{flat, of};
    use venues::row;

    fn at(v: &str, market: &str, rate: f64, mark: f64) -> FundingRow { let mut r = row(v, market, rate, 8.0, Some(mark), "https://x".into()).unwrap(); r.volume_24h_usd = Some(1e6); r }
    fn snap(rows: Vec<FundingRow>) -> FundingSnapshot { FundingSnapshot { updated_at: 1, tracked_venues: VENUES.len(), reporting_venues: vec!["Gate".into()], failed_venues: vec!["Binance".into()], failed_why: vec![("Binance".into(), "refuses".into())], rows } }
    fn args(v: Value) -> Map<String, Value> { v.as_object().unwrap().clone() }
    fn arb(s: &FundingSnapshot, v: Value) -> Value { arb_on(s, &args(v), 1_800_000_000).unwrap_or_else(|e| panic!("{}", e.0)) }

    #[test]
    fn arb_limits_drop_spikes() {
        let spike = json!({ "priceGapPct": -13.5, "steady": true });
        let calm = json!({ "priceGapPct": 0.2, "steady": true });
        let spot = json!({ "basisPct": 0.4, "steady": false });
        let unknown = json!({ "priceGapPct": null, "steady": true });
        for o in [&spike, &calm, &spot, &unknown] {
            assert!(keep_arb(o, None, false));
        }
        assert!(!keep_arb(&spike, Some(1.0), false));
        assert!(keep_arb(&calm, Some(1.0), true));
        assert!(keep_arb(&spot, Some(1.0), false) && !keep_arb(&spot, Some(1.0), true));
        assert!(!keep_arb(&unknown, Some(1.0), false));
        // Not known to be steady is not steady.
        assert!(!keep_arb(&json!({ "steady": null }), None, true));
    }

    #[test]
    fn normalizes_symbols_and_apr() {
        assert_eq!(venues::coin("BTCUSDT").0, "BTC");
        assert_eq!(venues::coin("PF_XBTUSD").0, "BTC");
        assert_eq!(venues::coin("ETH-USD-PERP").0, "ETH");
        let row = row("Hyperliquid", "BTC", 0.0001, 1.0, Some(100_000.0), String::new()).unwrap();
        assert_eq!((row.rate_8h_pct, row.apr_pct), (0.08, 87.6));
    }

    /// Plus: longs pay. The words must have the right sign on both sides.
    #[test]
    fn legs_in_words_for_all_four_signs() {
        // 0.1% every 8 hours is 0.30% a day.
        let words = |long: f64, short: f64| {
            let (l, s) = (at("Gate", "XYZUSDT", long, 1.0), at("KuCoin", "XYZUSDTM", short, 1.0));
            let v = pair_json(&Pair { long: Some(&l), short: &s }, 1000.0, 0, &snap(vec![]));
            (v["long"]["nowInWords"].as_str().unwrap().to_string(), v["short"]["nowInWords"].as_str().unwrap().to_string())
        };
        let (get, pay) = ("you get 0.30% a day".to_string(), "you pay 0.30% a day".to_string());
        assert_eq!(words(0.001, 0.001), (pay.clone(), get.clone()));
        assert_eq!(words(-0.001, 0.001), (get.clone(), get.clone()));
        assert_eq!(words(0.001, -0.001), (pay.clone(), pay.clone()));
        assert_eq!(words(-0.001, -0.001), (get, pay));
        assert_eq!(words(0.0, 0.0).0, "no payment now");
        assert_eq!(in_words(365.0 * 5.23), "you get 5.2% a day");
        assert_eq!(in_words(-1.0), "you pay under 0.01% a day");
    }

    #[test]
    fn a_large_price_gap_is_said_in_the_answer() {
        let s = snap(vec![at("Gate", "XYZUSDT", -0.01, 1.0), at("KuCoin", "XYZUSDTM", 0.01, 0.75)]);
        let v = arb(&s, json!({ "mode": "perp_vs_perp" }));
        let o = &v["opportunities"][0];
        assert_eq!(o["priceGapPct"], -25.0);
        assert!(o["warnings"][0].as_str().unwrap().starts_with("The two prices are 25.0% apart"), "{o}");
        assert_eq!(arb(&s, json!({ "maxPriceGapPct": 1, "mode": "perp_vs_perp" }))["matched"], 0);
        // An unknown price is said too.
        let mut r = at("KuCoin", "XYZUSDTM", 0.01, 1.0);
        r.mark_price = None;
        let v = arb(&snap(vec![at("Gate", "XYZUSDT", -0.01, 1.0), r]), json!({ "mode": "perp_vs_perp" }));
        assert!(v["opportunities"][0]["warnings"][0].as_str().unwrap().contains("does not tell its price"));
        // Prices that agree have no such warning.
        let v = arb(&snap(vec![at("Gate", "XYZUSDT", -0.01, 1.0), at("KuCoin", "XYZUSDTM", 0.01, 1.01)]), json!({ "mode": "perp_vs_perp" }));
        assert!(!v["opportunities"][0]["warnings"].to_string().contains("apart"));
        // With a limit, the next pair whose prices agree takes the place.
        let s = snap(vec![at("Gate", "XYZUSDT", -0.01, 1.0), at("KuCoin", "XYZUSDTM", 0.01, 0.75), at("Bitget", "XYZUSDT", 0.005, 1.001)]);
        assert_eq!(arb(&s, json!({ "maxPriceGapPct": 1, "mode": "perp_vs_perp" }))["opportunities"][0]["shortVenue"], "Bitget");
    }

    #[test]
    fn without_a_past_nothing_is_claimed() {
        let s = snap(vec![at("Gate", "XYZUSDT", -0.01, 1.0), at("KuCoin", "XYZUSDTM", 0.01, 1.0)]);
        let o = &arb(&s, json!({ "mode": "perp_vs_perp" }))["opportunities"][0];
        assert!(o["steady"].is_null() && ["last24h", "last7d", "last30d"].iter().all(|k| o["earned"][k].is_null()));
        assert_eq!(o["knownInWords"], "No past rates known yet");
        assert_eq!(arb(&s, json!({ "steadyOnly": true }))["matched"], 0);
    }

    #[test]
    fn all_pairs_of_one_coin() {
        let rows = vec![at("Gate", "XYZUSDT", -0.001, 1.0), at("KuCoin", "XYZUSDTM", 0.001, 1.0), at("Bitget", "XYZUSDT", 0.0, 1.0), at("Gate", "ABCUSDT", 0.001, 1.0), at("Bitget", "ABCUSDT", 0.0, 1.0)];
        let s = snap(rows);
        assert_eq!(arb(&s, json!({ "mode": "perp_vs_perp", "minAprPct": 0 }))["matched"], 2, "one best pair for each coin");
        let v = arb(&s, json!({ "mode": "perp_vs_perp", "symbol": "xyz", "allPairs": true }));
        assert_eq!((v["matched"].as_u64(), v["opportunities"][0]["longVenue"].as_str(), v["opportunities"][0]["shortVenue"].as_str()), (Some(3), Some("Gate"), Some("KuCoin")));
        assert_eq!(arb(&s, json!({ "mode": "perp_vs_perp", "symbol": "XYZ", "allPairs": "true", "limit": "2" }))["returned"], 2);
        assert_eq!(arb(&s, json!({ "mode": "perp_vs_perp", "symbol": "XYZ", "allPairs": true, "venues": "gate, bitget" }))["matched"], 1);
        let bad = |v: Value| arb_on(&s, &args(v), 0).is_err();
        assert!(bad(json!({ "allPairs": true })) && bad(json!({ "venues": "nowhere" })) && bad(json!({ "sort": "best" })) && bad(json!({ "perSideUsd": -1 })));
    }

    /// SQQQ on 2026-12-27: 0% on every exchange that lists it.
    #[test]
    fn a_coin_without_a_difference_reads_well() {
        let l = ["Gate", "KuCoin", "Bitget", "Aster"].map(|v| { let mut r = at(v, "SQQQUSDT", 0.0, 38.0); r.asset_kind = Some("fund"); r });
        let v = arb(&snap(l.to_vec()), json!({ "mode": "perp_vs_perp", "symbol": "SQQQ", "allPairs": true }));
        assert_eq!((v["matched"].as_u64(), v["nowInWords"].as_str()), (Some(6), Some("There is no difference for SQQQ between the exchanges now.")));
        let o = &v["opportunities"][0];
        assert!(o["breakEvenDays"].is_null() && o["nowInWords"] == "There is no difference between the two now.");
        assert!(o["warnings"].to_string().contains("its market is closed") && o["usStockMarketClosedNow"].is_boolean());
        assert!(arb(&snap(vec![]), json!({ "symbol": "NOPE" }))["nowInWords"].as_str().unwrap().contains("No exchange"));
    }

    #[test]
    fn a_stock_is_not_paired_with_a_coin() {
        let (mut a, mut b) = (at("Gate", "XYZUSDT", -0.01, 1.0), at("KuCoin", "XYZUSDTM", 0.01, 1.0));
        (a.asset_kind, b.asset_kind) = (Some("stock"), Some("crypto"));
        assert_eq!(arb(&snap(vec![a.clone(), b.clone()]), json!({ "mode": "perp_vs_perp" }))["matched"], 0);
        b.asset_kind = Some("fund");
        assert_eq!(arb(&snap(vec![a, b]), json!({ "mode": "perp_vs_perp" }))["matched"], 1);
    }

    /// Found by a reader on 2026-12-28: NVD, a fund that bets against Nvidia, was shown as a stock with Nvidia's picture.
    #[test]
    fn a_fund_is_not_shown_as_the_company() {
        listed::put(&[("NVD", "GraniteShares 2x Short NVDA Daily ETF", true), ("NVDA", "NVIDIA Corporation", false), ("O", "Realty Income Corporation", false)]);
        let kind = |v: &str, m: &str, price: f64, k: Option<&'static str>| { let mut r = at(v, m, 0.1, price); r.asset_kind = k; r };
        let mut l = vec![kind("Gate", "NVDUSDT", 4.85, Some("stock")), kind("Binance", "NVDUSDT", 4.9, None), kind("Aster", "NVDUSDT", 900.0, None), kind("Gate", "NVDAUSDT", 138.0, Some("fund")), kind("Aster", "OUSDT", 0.2, Some("crypto"))];
        name_kinds(&mut l);
        // Without a kind it is only the same thing at the same price; a coin keeps being a coin.
        assert_eq!(l.iter().map(|r| r.asset_kind).collect::<Vec<_>>(), [Some("fund"), Some("fund"), None, Some("stock"), Some("crypto")]);
        let p = Pair { long: Some(&l[1]), short: &l[0] };
        assert!(warnings(&p, None, &[None, None, None])[0].starts_with("This is GraniteShares 2x Short NVDA Daily ETF: a fund"));
        assert!(logo("NVD", Some(4.85), Some("fund"), &FundingSnapshot::default()).is_none());
        assert_eq!((full_name("NVDA", Some("stock")).as_deref(), full_name("O", Some("crypto"))), (Some("NVIDIA Corporation"), None));
    }

    #[test]
    fn a_small_market_is_left_out_by_what_is_told() {
        let size = |v: Option<f64>, o: Option<f64>| { let mut r = at("Gate", "XYZUSDT", 0.1, 1.0); (r.volume_24h_usd, r.open_interest_usd) = (v, o); big_enough(&r, 1e6) };
        assert!(size(Some(2e6), Some(1e6)) && size(Some(2e6), None) && size(None, Some(2e6)));
        assert!(!size(Some(2e6), Some(9e5)) && !size(Some(9e5), Some(2e6)) && !size(None, None) && !size(Some(1.0), None));
    }

    #[test]
    fn the_volume_is_of_the_smaller_side() {
        let (mut a, mut b) = (at("Gate", "XYZUSDT", 0.0, 1.0), at("KuCoin", "XYZUSDTM", 0.0, 1.0));
        (a.volume_24h_usd, b.volume_24h_usd) = (Some(5.0), Some(3.0));
        assert_eq!(Pair { long: Some(&a), short: &b }.volume(), Some(3.0));
        b.volume_24h_usd = None;
        assert_eq!(Pair { long: Some(&a), short: &b }.volume(), None);
    }

    #[test]
    fn the_rate_now_is_held_against_the_longest_result() {
        let s = flat(200, 8, 0.01); // 10.95% a year
        let end = history::end_of(&[&s]);
        let w = |h| history::won(None, Some(&s), h, end);
        assert_eq!(now_against_past(400.0, &[w(24), w(168), w(720)]).unwrap(), "Much higher now than over the last 30 days: 400% a year now, 11% a year then.");
        assert!(now_against_past(400.0, &[w(24), None, None]).unwrap().contains("last 24 hours"));
        assert_eq!(now_against_past(12.0, &[w(24), w(168), w(720)]), None);
        assert_eq!(now_against_past(400.0, &[None, None, None]), None);
        let loss = history::won(Some(&s), None, 720, end);
        assert!(now_against_past(50.0, &[None, None, loss]).unwrap().contains("it lost money"));
    }

    #[test]
    fn proven_pairs_come_first() {
        let r: Vec<FundingRow> = ["Gate", "KuCoin", "Bitget", "Aster"].iter().map(|v| at(v, "XYZUSDT", 0.0, 1.0)).collect();
        let mut far = at("Bybit", "XYZUSDT", 0.03, 2.0);
        far.volume_24h_usd = Some(1.0);
        let sums = |x: &FundingRow| match x.venue.as_str() { "KuCoin" => [Some(0.5), Some(3.0), None], "Bitget" => [Some(0.5), Some(-1.0), None], "Aster" | "Bybit" => [None; 3], _ => [Some(0.0); 3] };
        let k = |short: &FundingRow| rank(Sort::Proven, &Pair { long: Some(&r[0]), short }, &sums).0;
        assert_eq!((k(&r[1]), k(&r[3]), k(&r[2]), k(&far)), (3, 1, 0, -2));
        assert_eq!(rank(Sort::Window(1), &Pair { long: Some(&r[0]), short: &r[1] }, &sums).1, 3.0 - 0.22);
    }

    #[test]
    fn bars_leave_gaps_open() {
        let mut s = flat(24 * 9, 1, 0.01);
        s.paid.drain(150..153);
        let v = past_json(None, Some(&s), 7);
        let bars = v["bars"].as_array().unwrap();
        assert_eq!((bars.len(), v["barHours"].as_i64()), (21, Some(8)));
        assert!((1..=2).contains(&bars.iter().filter(|b| b["pct"].is_null()).count()));
        assert_eq!(bars[20]["pct"], 0.08);
        assert_eq!(past_json(None, Some(&s), 30)["bars"].as_array().unwrap().len(), 30);
        assert!(past_json(None, Some(&s), 30)["daysCovered"].as_f64().unwrap() < 9.1);
        assert_eq!(past_json(Some(None), Some(&s), 7)["bars"], json!([]));
        assert_eq!(past_json(Some(Some(&s)), Some(&s), 1)["sumPct"], 0.0);
        let empty = of(vec![], 3600, 1_800_000_000);
        assert_eq!(past_json(None, Some(&empty), 1)["sumPct"], Value::Null);
    }

    #[test]
    fn pictures_only_for_names_we_know() {
        assert!(picture("exchange", "hyperliquid").unwrap().starts_with("https://icons.llamao.fi/"));
        assert!(picture("exchange", "../x").is_none() && picture("coin", "nope").is_none() && picture("other", "gate").is_none());
    }
}
