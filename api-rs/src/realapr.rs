//! What fixed ranges of the biggest pools really earned over the last 30 days: opened at the start, never moved.
//! Read once a day from the pools' own fee counters at many past blocks (lphistory.rs), many pools in one request, so
//! a new pool on the list has its 30 days at once. On chains whose free nodes forget old state the same looks are
//! collected from now on, every three hours, and `days` says how much is covered so far.
//!
//! On a pool row: `measured`, a list of ranges {range, lowPct, highPct, aprPct, netPct, inRangePct, days, measured}.
//! `stakedMeasured` beside it has the same shape for positions staked in a gauge; it is filled elsewhere.
//!
//! Kept: four small ranges and up to 61 prices (about 250 bytes) for at most 200 pools a chain, and on the few forgetting chains up to 240 looks for each
//! of 40 pools (about 1 MB a chain).

use crate::lphistory::{around, closer, leapt, now, series, Look, Run, MOST_LOOKS};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

const DAYS: f64 = 30.0;
const PER_CHAIN: usize = 200;
const PER_CHAIN_FORGETTING: usize = 40;
/// Pools in one reading: 361 looks at 50 pools are 37 requests.
const GROUP: usize = 50;
/// Measured again after this long.
const FRESH: i64 = 22 * 3600;
/// Not shown any more when it could not be measured again for this long.
const OLD: i64 = 4 * 86_400;
/// Less than this says nothing yet.
const LEAST_DAYS: f64 = 1.0;
/// How often a forgetting chain's pools are looked at, and the rest between two readings of any chain.
pub const EVERY: Duration = Duration::from_hours(3);
/// Goes up when the way of counting changes. 1: leaps of the counters are left out (lphistory::leapt). 2: a step that
/// carries much is looked at closer, and a pool that earned while it stood nearly empty has no figure.
const RULE: u8 = 3;
/// A step with more than this share of the fees is looked at closer, at so many moments, so many steps in one reading.
const HEAVY: f64 = 0.1;
const CLOSER: i64 = 59;
const MOST_HEAVY: usize = 6;
const REST: Duration = Duration::from_secs(20);

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    at: i64,
    ranges: Vec<OneRange>,
    /// The price over the same days, in % away from the price the ranges were opened at.
    #[serde(default)]
    prices: Vec<f32>,
    /// Days between the first and the last of them.
    #[serde(default)]
    days: f32,
    /// The range that stands for the pool, over the last 7 days only. From the same looks.
    #[serde(default)]
    week: Option<OneRange>,
    /// RULE when it was measured; under another rule it is measured again at once.
    #[serde(default)]
    rule: u8,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct OneRange {
    /// Each way, in %; 100 is the full range.
    pct: f64,
    apr: f64,
    net: f64,
    inside: f64,
    days: f64,
}

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    pools: HashMap<i64, HashMap<String, Entry>>,
    /// Only for chains whose nodes forget.
    looks: HashMap<i64, HashMap<String, Vec<Look>>>,
}

static KEPT: LazyLock<Mutex<Kept>> = LazyLock::new(|| Mutex::new(crate::persist::load("realapr").unwrap_or_default()));

fn save() {
    let k = KEPT.lock().unwrap();
    crate::persist::save("realapr", &*k);
}

/// The ranges measured, each way in %.
fn widths(stable: bool) -> [f64; 4] {
    if stable { [0.2, 1.0, 5.0, 100.0] } else { [5.0, 10.0, 30.0, 100.0] }
}

/// Counted for a position of half a percent of the pool's usual liquidity on top of what was there. Beside a normal
/// pool that changes nothing, but in moments when a pool stood almost empty the counters jump, and such a yield was
/// there only for the very first dollars.
///
/// The moment a position was opened decides where its range lies, so the average of up to eight openings, at least six
/// hours apart in the first two days, is given. From three days on: in its first hours the price of a new pool can halve,
/// and one opening there says nothing (RLHF-ANTc on Base: 38% or 727%).
fn measure(looks: &[Look], stable: bool) -> Vec<OneRange> {
    if unsure(looks) {
        return vec![];
    }
    let mut all = opened(looks, stable);
    let Some(first) = looks.first().filter(|f| looks[looks.len() - 1].at - f.at >= 3 * 86_400) else { return all };
    let (mut last, mut n) = (first.at, 1);
    for (i, l) in looks.iter().enumerate() {
        if n >= 8 || l.at - first.at > 2 * 86_400 {
            break;
        }
        if l.at - last < 6 * 3600 {
            continue;
        }
        let more = opened(&looks[i..], stable);
        // A range without a figure from this moment: the moment is left out for all.
        if more.len() != all.len() || more.iter().zip(&all).any(|(a, b)| a.pct != b.pct) {
            continue;
        }
        (last, n) = (l.at, n + 1);
        for (a, b) in all.iter_mut().zip(more) {
            a.apr += b.apr;
            a.net += b.net;
            a.inside += b.inside;
        }
    }
    let r = |x: f64, d: i32| (x / f64::from(n) * 10f64.powi(d)).round() / 10f64.powi(d);
    all.iter_mut().for_each(|x| (x.apr, x.net, x.inside) = (r(x.apr, 2), r(x.net, 2), r(x.inside, 1)));
    all
}

/// Prices kept of one pool: one every twelve hours over 30 days.
const PRICES: usize = 61;

/// How the price moved, evenly over the time, in % away from where the ranges were opened (the average of the same
/// openings `measure` takes), and the days covered. Empty under a week: too little to draw.
fn moves(looks: &[Look]) -> (Vec<f32>, f32) {
    let (Some(first), Some(last)) = (looks.first(), looks.last()) else { return (vec![], 0.0) };
    let long = (last.at - first.at) as f64;
    if long < 7.0 * 86_400.0 || looks.iter().any(|l| !(l.sqrt.is_finite() && l.sqrt > 0.0)) {
        return (vec![], 0.0);
    }
    let price = |l: &Look| l.sqrt * l.sqrt;
    let (mut open, mut n, mut at) = (price(first), 1.0, first.at);
    if long >= 8.0 * 86_400.0 {
        for l in looks.iter().take_while(|l| l.at - first.at <= 2 * 86_400) {
            if n < 8.0 && l.at - at >= 6 * 3600 {
                (open, n, at) = (open + price(l), n + 1.0, l.at);
            }
        }
    }
    open /= n;
    let mut i = 0;
    let list = (0..PRICES)
        .map(|k| {
            let t = first.at + (long * k as f64 / (PRICES - 1) as f64) as i64;
            while i + 1 < looks.len() && looks[i + 1].at <= t {
                i += 1;
            }
            (((price(&looks[i]) / open - 1.0) * 10_000.0).round() / 100.0) as f32
        })
        .collect();
    (list, (long / 86_400.0) as f32)
}

/// The price of a pool over the days its ranges were measured. None when it is not measured, or too old.
pub fn price_history(chain: i64, pool: &str) -> Option<Value> {
    let k = KEPT.lock().unwrap();
    let e = k.pools.get(&chain)?.get(&pool.to_lowercase())?;
    let now = chrono::Utc::now().timestamp();
    (now - e.at < OLD && !e.prices.is_empty()).then(|| history_json(e))
}

fn history_json(e: &Entry) -> Value {
    let day = |t: f64| chrono::DateTime::from_timestamp(t as i64, 0).map(|d| d.format("%Y-%m-%dT%H:%M:%SZ").to_string());
    // Through text, so 1.23 stays 1.23 and not 1.2300000190734863.
    let list: Vec<Value> = e.prices.iter().map(|x| json!(x.to_string().parse::<f64>().unwrap_or(0.0))).collect();
    json!({ "days": (f64::from(e.days) * 10.0).round() / 10.0, "from": day(e.at as f64 - f64::from(e.days) * 86_400.0), "to": day(e.at as f64), "changePct": list, "priceIs": "token1 per token0, in % away from the price at which the measured ranges were opened, evenly spaced, oldest first" })
}

/// Whether the counters leapt in more than one step of fifty. A few leaps are left out one by one; a pool that is
/// swept again and again has no figure, because what is left cannot be told from smaller sweeps.
fn swept(looks: &[&Look]) -> bool {
    looks.windows(2).filter(|w| leapt(w[0], w[1])).count() * 50 > looks.len().max(150)
}

/// The looks without the closer ones between them: at least an hour apart.
fn spaced(looks: &[Look]) -> Vec<&Look> {
    let mut out: Vec<&Look> = Vec::with_capacity(looks.len());
    for l in looks {
        if out.last().is_none_or(|x| l.at - x.at >= 3600) {
            out.push(l);
        }
    }
    out
}

/// The liquidity in the middle of all looks.
fn usual(looks: &[&Look]) -> f64 {
    let mut l: Vec<f64> = looks.iter().map(|l| l.liquidity).collect();
    l.sort_by(f64::total_cmp);
    l.get(l.len() / 2).copied().unwrap_or(0.0)
}

/// Whether more than half of what the counters grew came while the pool stood nearly empty, under a twentieth of its
/// usual liquidity. In a new pool with a few dollars every trade sweeps the price and the counters race, and how much
/// of that a range would have had depends on the minute one looks (IQQc-USDC on Base, 2026-12-27: 12% or 1232%).
fn mostly_empty(looks: &[Look]) -> bool {
    let little = usual(&spaced(looks)) * 0.05;
    let grown = |w: &[Look]| Run::of(w, -887_272, 887_272, 1.0, false).map_or(0.0, |r| r.fees / w[1].sqrt);
    let (mut all, mut empty) = (0.0, 0.0);
    for w in looks.windows(2) {
        let g = grown(w);
        all += g;
        if w[0].liquidity.min(w[1].liquidity) < little {
            empty += g;
        }
    }
    empty > all / 2.0
}

/// No figure for this pool: what is left cannot be told from what is wrong.
fn unsure(looks: &[Look]) -> bool {
    swept(&spaced(looks)) || mostly_empty(looks)
}

/// The steps that carry more than HEAVY of the fees of the range that stands for the pool, heaviest first: (share, from,
/// to). Two looks say only whether the price was inside at both ends. On a day that matters this much that is not
/// enough, also not to say whether the pool stood nearly empty: NVDAc-WETH on 2026-12-04 had 0.69% credited where its 3,166 trades paid 0.18% inside the range.
fn heavy(looks: &[Look], stable: bool) -> Vec<(f64, i64, i64)> {
    let Some(first) = looks.first() else { return vec![] };
    let mine = usual(&spaced(looks)) * 0.005;
    if mine <= 0.0 || swept(&spaced(looks)) {
        return vec![];
    }
    let (mut last, mut ranges) = (i64::MIN / 2, vec![]);
    for l in looks.iter().take_while(|l| l.at - first.at <= 2 * 86_400) {
        if l.at - last >= 6 * 3600 && ranges.len() < 8 {
            last = l.at;
            ranges.push(around(l.sqrt, if stable { 1.0 } else { 5.0 }));
        }
    }
    let part = |w: &[Look]| ranges.iter().filter_map(|(lo, hi)| Run::of(w, *lo, *hi, mine, true)).map(|r| (r.fees / w[1].sqrt, r.hold / w[1].sqrt)).fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
    let steps: Vec<((f64, f64), i64, i64)> = looks.windows(2).map(|w| (part(w), w[0].at, w[1].at)).collect();
    let all: f64 = steps.iter().map(|s| s.0 .0).sum();
    // Under half a percent of the money it does not matter how exact it is.
    let mut out: Vec<(f64, i64, i64)> = steps.iter().filter(|((f, hold), a, b)| *f > all * HEAVY && *f > hold * 0.005 && b - a > 600).map(|((f, _), a, b)| (f / all, *a, *b)).collect();
    out.sort_by(|a, b| b.0.total_cmp(&a.0));
    out
}

/// Puts closer looks into the spans they are for. False when a span got less than half of what was asked: then nothing
/// is known about it.
fn look_closer(looks: &mut Vec<Look>, spans: &[(f64, i64, i64)], more: &[Look]) -> bool {
    for (_, a, b) in spans {
        let new: Vec<Look> = more.iter().filter(|l| l.at > *a && l.at < *b).cloned().collect();
        if (new.len() as i64) < CLOSER / 2 {
            return false;
        }
        looks.extend(new);
    }
    looks.sort_by_key(|l| l.at);
    looks.dedup_by_key(|l| l.at);
    true
}

fn opened(looks: &[Look], stable: bool) -> Vec<OneRange> {
    let Some(first) = looks.first() else { return vec![] };
    let mine = usual(&spaced(looks)) * 0.005;
    if mine <= 0.0 {
        return vec![];
    }
    let r = |x: f64, d: i32| (x * 10f64.powi(d)).round() / 10f64.powi(d);
    widths(stable)
        .into_iter()
        .filter_map(|pct| {
            let (lo, hi) = around(first.sqrt, pct);
            let run = Run::of(looks, lo, hi, mine, true).filter(|x| x.days >= LEAST_DAYS)?;
            (run.apr().is_finite() && run.net().is_finite() && run.apr() < 100_000.0).then(|| OneRange { pct, apr: r(run.apr(), 2), net: r(run.net(), 2), inside: run.in_range(), days: r(run.days, 1) })
        })
        .collect()
}

/// Whether a single step brought over a third of the range's fees, and over half a percent of its money. A trade that
/// swept the price through empty ticks and back does that, too small for the guard in `lphistory`: those fees went to
/// nobody in the range (USDC-USDT0 on Arbitrum, 2026-12-27: 10298% a year). A week is too short to carry one.
fn one_burst(looks: &[Look], pct: f64) -> bool {
    let Some(first) = looks.first() else { return false };
    let (lo, hi) = around(first.sqrt, pct);
    // The same liquidity for every step; how much does not matter, only that it is small beside the pool.
    let steps: Vec<(f64, f64)> = looks.windows(2).filter_map(|w| Run::of(w, lo, hi, 1.0, false)).map(|r| (r.fees, r.hold)).collect();
    let all: f64 = steps.iter().map(|s| s.0).sum();
    steps.iter().any(|(fees, hold)| *fees > all / 3.0 && *fees > hold * 0.005)
}

/// The headline range opened a week ago: the average of up to five openings, six hours apart, in the first day of it.
/// None when the looks do not reach back that far, when one of
/// the openings has no figure, or when a single step made the week.
fn last_week(looks: &[Look], stable: bool) -> Option<OneRange> {
    let (first, end) = (looks.first()?.at, looks.last()?.at);
    // The looks are two to three hours apart, so the one nearest to a week ago can be a little younger.
    let start = end - 7 * 86_400;
    if first > start + 3 * 3600 {
        return None;
    }
    let from = looks.iter().position(|l| l.at >= start - 3600)?;
    let want = if stable { 1.0 } else { 5.0 };
    if unsure(looks) || one_burst(&looks[from..], want) {
        return None;
    }
    let (mut last, mut got) = (i64::MIN / 2, Vec::new());
    for (i, l) in looks.iter().enumerate().skip(from).take_while(|(_, l)| l.at <= start + 86_400) {
        if l.at - last < 6 * 3600 {
            continue;
        }
        last = l.at;
        got.push(opened(&looks[i..], stable).into_iter().find(|r| r.pct == want)?);
    }
    let r = |f: fn(&OneRange) -> f64, d: i32| (got.iter().map(f).sum::<f64>() / got.len() as f64 * 10f64.powi(d)).round() / 10f64.powi(d);
    let days = got.first()?.days;
    Some(OneRange { pct: want, apr: r(|x| x.apr, 2), net: r(|x| x.net, 2), inside: r(|x| x.inside, 1), days: if (6.8..7.2).contains(&days) { 7.0 } else { return None } })
}

fn as_json(e: &Entry) -> Value {
    let rows: Vec<Value> = e
        .ranges
        .iter()
        .map(|r| {
            let full = r.pct >= 100.0;
            let mut v = json!({
                "range": if full { "full range".to_string() } else { format!("±{}%", r.pct) },
                "lowPct": if full { Value::Null } else { json!(-r.pct) }, "highPct": if full { Value::Null } else { json!(r.pct) },
                "aprPct": r.apr, "netPct": r.net, "inRangePct": r.inside, "days": r.days, "measured": true,
            });
            if let Some(w) = e.week.as_ref().filter(|w| w.pct == r.pct) {
                v["last7d"] = json!({ "aprPct": w.apr, "netPct": w.net, "inRangePct": w.inside, "days": w.days });
            }
            v
        })
        .collect();
    json!(rows)
}

/// The measured ranges of every pool, by chain and pool id in small letters. An empty list is an answer too: measured,
/// and no figure can be given, so a number from before must go.
pub fn results() -> HashMap<i64, HashMap<String, Value>> {
    let now = chrono::Utc::now().timestamp();
    let k = KEPT.lock().unwrap();
    k.pools.iter().map(|(c, m)| (*c, m.iter().filter(|(_, e)| now - e.at < OLD).map(|(id, e)| (id.clone(), as_json(e))).collect())).collect()
}

/// The range of a list as above that stands for the pool: 5% each way, 1% for a stable pair, once a week is covered.
pub fn headline(measured: &Value, stable: bool) -> Option<Value> {
    // By name: the edges of a staked range are the pool's own ticks, so 5% can be 5.32% there.
    let want = if stable { "±1%" } else { "±5%" };
    let r = measured.as_array()?.iter().find(|r| r["range"] == want)?;
    r["days"].as_f64().filter(|d| *d >= 7.0)?;
    r["aprPct"].as_f64()?;
    Some(json!({ "aprPct": r["aprPct"], "range": r["range"], "inRangePct": r["inRangePct"], "vsHoldPct": r["netPct"], "days": r["days"] }))
}

/// The same range over the last 7 days, where it was read.
pub fn headline_7d(measured: &Value, stable: bool) -> Option<Value> {
    let want = if stable { "±1%" } else { "±5%" };
    let (range, w) = measured.as_array()?.iter().find(|r| r["range"] == want).map(|r| (&r["range"], &r["last7d"]))?;
    w["aprPct"].as_f64()?;
    Some(json!({ "aprPct": w["aprPct"], "range": range, "inRangePct": w["inRangePct"], "vsHoldPct": w["netPct"], "days": w["days"] }))
}

struct Todo {
    id: String,
    stable: bool,
    weight: f64,
}

/// The biggest concentrated pools of each chain that this can read.
fn biggest(rows: &[Value]) -> HashMap<i64, Vec<Todo>> {
    let mut out: HashMap<i64, Vec<Todo>> = HashMap::new();
    for p in rows {
        let Some(chain) = p["chainId"].as_i64().or_else(|| p["chainId"].as_f64().map(|x| x as i64)) else { continue };
        let id = p["id"].as_str().unwrap_or("").to_lowercase();
        let v4 = id.len() == 66 && crate::positions::v4_of(chain).is_some() && p["project"].as_str().is_some_and(|x| x.to_lowercase().contains("uniswap"));
        if p["liquidityModel"] != "CLMM" || p["project"] == "metric" || !id.starts_with("0x") || !(id.len() == 42 || v4) || !crate::rpcpool::has_chain(chain) {
            continue;
        }
        let syms: Vec<&str> = p["pair"].as_str().unwrap_or("").split('-').collect();
        let stable = syms.len() == 2 && syms.iter().all(|s| crate::pools::is_usd_stable(s));
        // Money and trading both count.
        let n = |k: &str| p[k].as_f64().unwrap_or(0.0).max(0.0);
        out.entry(chain).or_default().push(Todo { id, stable, weight: n("tvlUsd") + n("volume24hUsd") });
    }
    for l in out.values_mut() {
        l.sort_by(|a, b| b.weight.total_cmp(&a.weight));
        let mut seen = HashSet::new();
        l.retain(|t| seen.insert(t.id.clone()));
        l.truncate(PER_CHAIN);
    }
    out
}

/// Reads the heavy steps of every pool closer, a few steps at a time and only the pools they matter for. Says for each
/// pool whether its looks are good to count with.
async fn add_closer(http: &reqwest::Client, chain: i64, group: &[&Todo], view: Option<&str>, all: &mut [Vec<Look>]) -> Vec<bool> {
    let spans: Vec<Vec<(f64, i64, i64)>> = group.iter().zip(all.iter()).map(|(t, l)| heavy(l, t.stable)).collect();
    let mut steps: Vec<(i64, i64)> = spans.iter().flatten().map(|s| (s.1, s.2)).collect();
    steps.sort_unstable();
    steps.dedup();
    let mut more: Vec<Vec<Look>> = vec![vec![]; all.len()];
    for some in steps.chunks(MOST_HEAVY) {
        let who: Vec<usize> = (0..group.len()).filter(|i| spans[*i].iter().any(|s| some.contains(&(s.1, s.2)))).collect();
        let ids: Vec<String> = who.iter().map(|i| group[*i].id.clone()).collect();
        match closer(http, chain, &ids, view, some, CLOSER).await {
            Ok(got) => who.iter().zip(got).for_each(|(i, l)| more[*i].extend(l)),
            Err(e) => tracing::info!(chain, "real APR, closer: {e}"),
        }
    }
    all.iter_mut().zip(&spans).zip(&more).map(|((l, s), m)| look_closer(l, s, m)).collect()
}

/// One group from the chain's past. None when no node knows it.
async fn from_past(http: &reqwest::Client, chain: i64, group: &[&Todo], view: Option<&str>) -> Option<usize> {
    let ids: Vec<String> = group.iter().map(|t| t.id.clone()).collect();
    let mut all = match series(http, chain, &ids, view, DAYS, MOST_LOOKS).await {
        Ok(a) => a,
        Err(e) => {
            tracing::info!(chain, "real APR: {e}");
            return None;
        }
    };
    // Too few moments: tried again next time, what was known stays.
    if all.iter().map(Vec::len).max().unwrap_or(0) < MOST_LOOKS / 2 {
        return None;
    }
    let sure = add_closer(http, chain, group, view, &mut all).await;
    let at = chrono::Utc::now().timestamp();
    let mut k = KEPT.lock().unwrap();
    let m = k.pools.entry(chain).or_default();
    for ((t, looks), sure) in group.iter().zip(&all).zip(sure) {
        if !sure {
            // Tried again next round. Until then what was counted by this rule stays, and nothing else.
            if m.get(&t.id).is_none_or(|e| e.rule != RULE) {
                m.insert(t.id.clone(), Entry { at, ranges: vec![], week: None, rule: 0, prices: vec![], days: 0.0 });
            }
            continue;
        }
        let (prices, days) = moves(looks);
        m.insert(t.id.clone(), Entry { at, ranges: measure(looks, t.stable), week: last_week(looks, t.stable), rule: RULE, prices, days });
    }
    Some(group.len())
}

/// One more look at a forgetting chain's pools, and what is covered so far.
async fn from_now_on(http: &reqwest::Client, chain: i64, group: &[&Todo], view: Option<&str>) -> usize {
    let ids: Vec<String> = group.iter().map(|t| t.id.clone()).collect();
    let Some(seen) = now(http, chain, &ids, view).await else { return 0 };
    let at = chrono::Utc::now().timestamp();
    let mut k = KEPT.lock().unwrap();
    let mut done = 0;
    for (t, look) in group.iter().zip(seen) {
        let Some(look) = look else { continue };
        let l = k.looks.entry(chain).or_default().entry(t.id.clone()).or_default();
        if l.last().is_none_or(|x| x.at < look.at) {
            l.push(look);
        }
        l.retain(|x| at - x.at <= (DAYS * 86_400.0) as i64);
        let (prices, days) = moves(l);
        let (ranges, week) = (measure(l, t.stable), last_week(l, t.stable));
        if !ranges.is_empty() || unsure(l) {
            k.pools.entry(chain).or_default().insert(t.id.clone(), Entry { at, ranges, week, rule: RULE, prices, days });
            done += 1;
        }
    }
    done
}

/// Measures what is due, one group of pools after another with a rest between them. Returns how many pools were done.
pub async fn refresh(http: &reqwest::Client, rows: &[Value]) -> usize {
    let mut todo: Vec<(i64, Vec<Todo>)> = biggest(rows).into_iter().collect();
    todo.sort_by(|a, b| b.1.iter().map(|t| t.weight).sum::<f64>().total_cmp(&a.1.iter().map(|t| t.weight).sum()));
    let mut done = 0;
    for (chain, list) in &todo {
        let at = chrono::Utc::now().timestamp();
        let due: Vec<&Todo> = {
            let mut k = KEPT.lock().unwrap();
            let listed: HashSet<&String> = list.iter().map(|t| &t.id).collect();
            if let Some(m) = k.pools.get_mut(chain) {
                m.retain(|id, e| listed.contains(id) && at - e.at < OLD);
            }
            if let Some(m) = k.looks.get_mut(chain) {
                m.retain(|id, _| listed.contains(id));
            }
            let forgets = k.looks.contains_key(chain);
            list.iter().filter(|t| forgets || k.pools.get(chain).and_then(|m| m.get(&t.id)).is_none_or(|e| at - e.at > FRESH || e.rule != RULE || e.days == 0.0 && !e.ranges.is_empty() && e.ranges[0].days >= 7.0)).collect()
        };
        let before = done;
        let view = crate::positions::v4_of(*chain).map(|v| v.1);
        let mut forgets = false;
        'kinds: for v4 in [false, true] {
            let kind: Vec<&Todo> = due.iter().filter(|t| (t.id.len() == 66) == v4).copied().collect();
            for group in kind.chunks(GROUP) {
                match from_past(http, *chain, group, view.filter(|_| v4)).await {
                    Some(n) => done += n,
                    None => {
                        forgets = true;
                        break 'kinds;
                    }
                }
                tokio::time::sleep(REST).await;
            }
        }
        // Nothing at all from the past: collect from now on. After one bad moment only, the next round tries again.
        let known = KEPT.lock().unwrap().pools.get(chain).is_some_and(|m| !m.is_empty());
        if forgets && before == done && (!known || KEPT.lock().unwrap().looks.contains_key(chain)) {
            for v4 in [false, true] {
                let kind: Vec<&Todo> = due.iter().take(PER_CHAIN_FORGETTING).filter(|t| (t.id.len() == 66) == v4).copied().collect();
                if !kind.is_empty() {
                    done += from_now_on(http, *chain, &kind, view.filter(|_| v4)).await;
                }
            }
        } else if before != done {
            KEPT.lock().unwrap().looks.remove(chain);
        }
        if before != done {
            tracing::info!(chain, pools = done - before, "real APR over 30 days");
            save();
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy_primitives::U256;

    fn at(days: f64, tick: i32, g: u64) -> Look {
        Look { at: (days * 86_400.0) as i64, sqrt: 1.0001f64.powf(f64::from(tick) / 2.0), tick, liquidity: 1e18, g0: U256::from(g) << 100, g1: U256::from(g) << 100 }
    }

    #[test]
    fn narrow_earns_more_while_it_lasts() {
        // Ten quiet days, then the price goes up 8% and stays.
        let l = [at(0.0, 0, 0), at(10.0, 0, 1000), at(10.1, 770, 1000), at(30.0, 770, 3000)];
        let m = measure(&l, false);
        assert_eq!(m.iter().map(|r| r.pct).collect::<Vec<_>>(), [5.0, 10.0, 30.0, 100.0]);
        assert!(m[0].inside < 40.0 && m[1].inside == 100.0 && m[1].apr > m[2].apr && m[2].apr > m[3].apr, "{m:?}");
        assert!(m[0].net < m[1].net && m.iter().all(|r| r.days == 30.0));
        // A moment without liquidity in which the counter leaps gives next to nothing.
        let mut hole = l.to_vec();
        hole.insert(1, Look { liquidity: 1.0, ..at(5.0, 0, 0) });
        hole.insert(2, Look { liquidity: 1.0, ..at(5.1, 0, 900_000_000) });
        hole.iter_mut().skip(3).for_each(|x| (x.g0, x.g1) = (x.g0 + (U256::from(900_000_000u64) << 100), x.g1 + (U256::from(900_000_000u64) << 100)));
        assert!((measure(&hole, false)[3].apr / m[3].apr - 1.0).abs() < 0.2, "{:?} {m:?}", measure(&hole, false));
        // Opened at 0, 7 and 14 hours, each at another price: the average of the three.
        let l = [at(0.0, 0, 0), at(0.3, 300, 100), at(0.6, 600, 200), at(10.0, 600, 2000), at(20.0, 0, 3000), at(30.0, 300, 4000)];
        let (one, m) = ([0, 1, 2].map(|i| opened(&l[i..], false)[0].apr), measure(&l, false));
        assert!((m[0].apr - one.iter().sum::<f64>() / 3.0).abs() < 0.02 && one[0] != one[2], "{one:?} {m:?}");
        // Half a day says nothing yet.
        assert!(measure(&[at(0.0, 0, 0), at(0.5, 0, 9)], true).is_empty() && measure(&[], true).is_empty());
    }

    #[test]
    fn the_price_is_drawn_from_where_the_ranges_opened() {
        // Thirty days, a look every two hours: flat for 15 days, then 10% up.
        let l: Vec<Look> = (0..=360).map(|i| at(f64::from(i) / 12.0, if i < 180 { 0 } else { 953 }, 0)).collect();
        let (p, days) = moves(&l);
        assert_eq!((p.len(), p[0], p[29], p[60], days), (PRICES, 0.0, 0.0, 10.0, 30.0));
        // Opened at two prices: measured from between them.
        let l = [at(0.0, 0, 0), at(1.0, 953, 0), at(10.0, 953, 0)];
        assert!((moves(&l).0[0] + 4.76).abs() < 0.02 && (moves(&l).0[60] - 4.76).abs() < 0.02, "{:?}", moves(&l));
        // Too short, nothing, or a price that is no number: no picture.
        assert!(moves(&l[..2]).0.is_empty() && moves(&[]).0.is_empty());
        assert!(moves(&[at(0.0, 0, 0), Look { sqrt: 0.0, ..at(9.0, 0, 0) }]).0.is_empty());
        let old: Entry = serde_json::from_str(r#"{"at":5,"ranges":[]}"#).unwrap();
        assert!(old.prices.is_empty() && price_history(1, "0xnone").is_none());
        let v = history_json(&Entry { at: 86_400 * 40, ranges: vec![], prices: vec![1.23, -4.5], days: 30.0, week: None, rule: RULE });
        assert_eq!((&v["changePct"], &v["from"]), (&json!([1.23, -4.5]), &json!("1970-01-11T00:00:00Z")));
    }

    #[test]
    fn the_last_week_is_read_from_the_same_looks() {
        // A look every two hours for 30 days: quiet, then four times the fees in the last week.
        let looks = |days: i32| -> Vec<Look> { (0..=days * 12).map(|i| { let d = f64::from(i) / 12.0; let g = if d < 23.0 { d * 100.0 } else { 2300.0 + (d - 23.0) * 400.0 }; at(d, 0, g as u64) }).collect() };
        let l = looks(30);
        let (month, week) = (measure(&l, false)[0].clone(), last_week(&l, false).unwrap());
        assert!(week.days == 7.0 && week.pct == 5.0 && week.inside == 100.0 && week.apr > 2.0 * month.apr, "{week:?} {month:?}");
        assert_eq!(last_week(&l, true).unwrap().pct, 1.0);
        // Exactly a week is enough, six days are not, and a hole where the week began gives nothing.
        assert!(last_week(&looks(7), false).is_some() && last_week(&looks(6), false).is_none() && last_week(&[], false).is_none());
        let hole: Vec<Look> = l.iter().filter(|x| !(22.5 * 86_400.0..25.0 * 86_400.0).contains(&(x.at as f64))).cloned().collect();
        assert!(last_week(&hole, false).is_none());
        // A leap in one coin is left out of the week; as much in both coins cannot be told apart in so short a time.
        let (mut leap, mut burst) = (l.clone(), l.clone());
        for (x, y) in leap.iter_mut().zip(&mut burst).filter(|(x, _)| x.at as f64 > 27.0 * 86_400.0) {
            x.g1 += at(0.0, 0, 100_000).g1;
            (y.g0, y.g1) = (y.g0 + at(0.0, 0, 100_000).g1, y.g1 + at(0.0, 0, 100_000).g1);
        }
        assert!((last_week(&leap, false).unwrap().apr / week.apr - 1.0).abs() < 0.02);
        assert!(last_week(&burst, false).is_none() && !measure(&burst, false).is_empty());
        // Kept beside its range, and a file from before has none.
        let e = Entry { at: 0, ranges: measure(&l, false), week: Some(week.clone()), rule: RULE, prices: vec![], days: 0.0 };
        assert_eq!(headline_7d(&as_json(&e), false).unwrap()["aprPct"], json!(week.apr));
        let old: Entry = serde_json::from_value(json!({ "at": 0, "ranges": e.ranges })).unwrap();
        assert!(old.week.is_none() && headline_7d(&as_json(&old), false).is_none() && headline(&as_json(&old), false).is_some());
    }

    #[test]
    fn a_leap_is_left_out_and_a_busy_day_stays() {
        // Thirty days, a look every two hours, the price at 1; `extra` is what one step adds to the two counters, in
        // thousandths of what a coin is worth.
        let looks = |extra: &[(usize, f64, f64)]| -> Vec<Look> {
            let x = |v: f64| U256::from((v * 1e6) as u64) * (U256::from(1u8) << 128) / U256::from(1_000_000_000u64);
            (0..=360usize).map(|i| {
                let sum = |f: fn(&(usize, f64, f64)) -> f64| extra.iter().filter(|e| i > e.0).map(f).sum::<f64>() + i as f64 * 0.02;
                Look { at: i as i64 * 7200, sqrt: 1.0, tick: 0, liquidity: 1e12, g0: x(sum(|e| e.1)), g1: x(sum(|e| e.2)) }
            }).collect()
        };
        let quiet = measure(&looks(&[]), false);
        assert_eq!(quiet.len(), 4);
        // Fees of 20 in one coin and next to none in the other: a sweep far away and back. In the first step, one in
        // the middle and the last, in either coin, every range loses that one step and nothing else.
        for step in [0, 180, 359] {
            for leap in [(step, 0.02, 20.0), (step, 20.0, 0.02)] {
                let m = measure(&looks(&[leap]), false);
                for (a, b) in m.iter().zip(&quiet) {
                    assert!(a.apr <= b.apr && a.apr > b.apr * 0.99, "step {step}: {a:?} {b:?}");
                }
            }
        }
        // The same fees in both coins at the pool's price: a true busy day, counted in full in every range.
        let busy = measure(&looks(&[(180, 10.0, 10.0)]), false);
        assert!(busy.iter().zip(&quiet).all(|(a, b)| a.apr > 2.0 * b.apr), "{busy:?} {quiet:?}");
        // Also while the price falls by 8% and most of the fees come in the coin being sold.
        let mut crash = looks(&[(180, 11.0, 9.0)]);
        crash.iter_mut().skip(181).for_each(|l| (l.sqrt, l.tick) = (0.96, -816));
        assert!(!leapt(&crash[180], &crash[181]) && measure(&crash, false)[1].apr > 2.0 * quiet[1].apr);
        // A plain move up pays in one coin only.
        let (a, mut b) = (looks(&[])[0].clone(), looks(&[])[0].clone());
        (b.sqrt, b.g1) = (1.05, a.g1 + (U256::from(1u8) << 128) * U256::from(3u8) / U256::from(20_000u32));
        assert!(!leapt(&a, &b));
        // Nearly empty at one look and full at the next: nobody knows who shared those fees.
        let mut empty = looks(&[(180, 10.0, 10.0)]);
        empty[180].liquidity = 1e9;
        assert!(measure(&empty, false).iter().zip(&quiet).all(|(a, b)| a.apr <= b.apr && a.apr > b.apr * 0.98));
        // Empty for a moment without big fees changes nothing.
        let mut calm = looks(&[]);
        calm[180].liquidity = 1e9;
        assert!(!leapt(&calm[179], &calm[180]) && !leapt(&calm[180], &calm[181]));
        // Swept again and again: no figure at all, not for the month and not for the week.
        let often: Vec<(usize, f64, f64)> = (0..10).map(|i| (i * 30, 0.02, 20.0)).collect();
        assert!(measure(&looks(&often), false).is_empty() && last_week(&looks(&often), false).is_none());
        assert!(!measure(&looks(&often[..7]), false).is_empty());
        // A figure counted the old way is measured again.
        assert_ne!(serde_json::from_value::<Entry>(json!({ "at": 0, "ranges": [] })).unwrap().rule, RULE);
    }

    #[test]
    fn what_was_earned_while_nearly_empty_gives_no_figure() {
        let x = |v: f64| U256::from((v * 1e6) as u64) * (U256::from(1u8) << 128) / U256::from(1_000_000_000u64);
        // A new pool with a hundredth of its later liquidity for its first two days, swept both ways: the average price
        // is the pool's own and no two looks differ much, so nothing leaps. `race` is what such a step adds.
        let new = |race: f64| -> Vec<Look> {
            (0..=150usize).map(|i| {
                let sum = i.min(24) as f64 * race + i as f64 * 0.02;
                Look { at: i as i64 * 7200, sqrt: 1.0, tick: 0, liquidity: if i < 25 { 1e10 } else { 1e12 }, g0: x(sum), g1: x(sum) }
            }).collect()
        };
        let l = new(5.0);
        assert!(!swept(&spaced(&l)) && mostly_empty(&l));
        assert!(measure(&l, false).is_empty() && last_week(&l, false).is_none() && heavy(&l, false).is_empty());
        // Whatever moment the looks begin at.
        assert!((1..12).all(|i| measure(&l[i..], false).is_empty()));
        // As empty, but nothing special was earned then: the figure stays.
        assert_eq!(measure(&new(0.0), false).len(), 4);
        // One heavy step with nearly nothing at both ends: closer looks say whether that was so all the time.
        let mut one = new(0.0);
        one.iter_mut().skip(101).for_each(|l| (l.g0, l.g1) = (l.g0 + x(20.0), l.g1 + x(20.0)));
        (one[100].liquidity, one[101].liquidity) = (1e10, 1e10);
        let h = heavy(&one, false);
        assert!(h.len() == 1 && measure(&one, false).is_empty(), "{h:?}");
        let inner = |liquidity: f64| -> Vec<Look> { (1..=CLOSER).map(|i| Look { at: h[0].1 + i * 120, liquidity, g0: one[100].g0 + x(20.0 * i as f64 / 60.0), g1: one[100].g1 + x(20.0 * i as f64 / 60.0), ..one[100].clone() }).collect() };
        for (liquidity, known) in [(1e12, true), (1e10, false)] {
            let mut l = one.clone();
            assert!(look_closer(&mut l, &h, &inner(liquidity)) && measure(&l, false).is_empty() != known);
        }
        assert!(!mostly_empty(&[]) && !mostly_empty(&l[..1]));
    }

    #[test]
    fn a_heavy_step_is_read_closer() {
        let x = |v: f64| U256::from((v * 1e6) as u64) * (U256::from(1u8) << 128) / U256::from(1_000_000_000u64);
        let look = |at: i64, sqrt: f64, sum: f64| Look { at, sqrt, tick: (sqrt.ln() * 20_001.0) as i32, liquidity: 1e12, g0: x(sum), g1: x(sum) };
        let busy = |i: i64| i as f64 * 0.02 + if i > 180 { 10.0 } else { 0.0 };
        let l: Vec<Look> = (0..=360).map(|i| look(i * 7200, 1.0, busy(i))).collect();
        let (a, b) = (180 * 7200, 181 * 7200);
        let h = heavy(&l, false);
        assert!(h.len() == 1 && (h[0].1, h[0].2) == (a, b) && h[0].0 > 0.5, "{h:?}");
        let quiet: Vec<Look> = (0..=360).map(|i| look(i * 7200, 1.0, i as f64 * 0.02)).collect();
        assert!(heavy(&quiet, false).is_empty() && heavy(&[], false).is_empty());
        // In between the price was at the same place all the time: a true busy day, and the figure stays.
        let inner = |price: fn(i64) -> f64| -> Vec<Look> { (1..=CLOSER).map(|i| look(a + i * 120, price(i), busy(180) + 10.02 * i as f64 / 60.0)).collect() };
        let (mut same, mut away) = (l.clone(), l.clone());
        assert!(look_closer(&mut same, &h, &inner(|_| 1.0)) && same.len() == l.len() + CLOSER as usize);
        let (one, two) = (measure(&l, false), measure(&same, false));
        assert!((two[0].apr / one[0].apr - 1.0).abs() < 0.01, "{one:?} {two:?}");
        // It was 17% away most of the time: the narrow range loses that, the full range does not.
        assert!(look_closer(&mut away, &h, &inner(|i| if (3..58).contains(&i) { 1.08 } else { 1.0 })));
        let three = measure(&away, false);
        assert!(three[0].apr < one[0].apr * 0.6 && three[3].apr > one[3].apr * 0.9, "{one:?} {three:?}");
        // The closer looks do not count as usual looks, and what is short already is not asked for again.
        assert!(spaced(&away).len() <= l.len() + 1 && heavy(&same, false).is_empty());
        // Too few answers: not known.
        assert!(!look_closer(&mut l.clone(), &h, &inner(|_| 1.0)[..20]) && !look_closer(&mut l.clone(), &h, &[]));
        assert!(look_closer(&mut l.clone(), &[], &[]));
    }

    #[test]
    fn the_headline_needs_a_week() {
        let e = |days: f64| as_json(&Entry { at: 0, ranges: vec![OneRange { pct: 5.0, apr: 21.0, net: 1.0, inside: 90.0, days }, OneRange { pct: 100.0, apr: 2.0, net: 1.0, inside: 100.0, days }], week: None, rule: RULE, prices: vec![], days: 0.0 });
        assert_eq!(headline(&json!([{ "range": "±5%", "highPct": 5.32, "aprPct": 27.98, "days": 30.0 }]), false).unwrap()["aprPct"], 27.98);
        assert_eq!(headline(&e(30.0), false), Some(json!({ "aprPct": 21.0, "range": "±5%", "inRangePct": 90.0, "vsHoldPct": 1.0, "days": 30.0 })));
        assert_eq!((headline(&e(6.0), false), headline(&e(30.0), true), headline(&Value::Null, false)), (None, None, None));
        assert_eq!((&e(30.0)[1]["lowPct"], &e(30.0)[0]["lowPct"]), (&Value::Null, &json!(-5.0)));
    }

    #[test]
    fn only_pools_this_can_read() {
        let v3 = format!("0x{}", "1".repeat(40));
        let row = |id: &str, model: &str, tvl: f64| json!({ "id": id, "chainId": 1, "project": "uniswap", "liquidityModel": model, "pair": "USDC-USDT", "tvlUsd": tvl });
        let l = biggest(&[row(&v3, "CLMM", 1.0), row(&v3.to_uppercase().replace("0X", "0x"), "CLMM", 1.0), row(&format!("0x{}", "2".repeat(64)), "CLMM", 9.0), row(&format!("0x{}", "3".repeat(40)), "AMM", 5.0), row("So1ana", "CLMM", 5.0)]);
        assert_eq!(l[&1].iter().map(|t| (t.id.len(), t.stable)).collect::<Vec<_>>(), [(66, true), (42, true)]);
    }

    /// Thirty days of the biggest pools at once. POOLS_FILE as in prices.rs.
    #[tokio::test]
    #[ignore = "asks public nodes"]
    async fn thirty_days_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        let file: HashMap<String, Vec<String>> = serde_json::from_str(&std::fs::read_to_string(std::env::var("POOLS_FILE").unwrap()).unwrap()).unwrap();
        for chain in [8453i64, 1, 56, 42161] {
            for v4 in [false, true] {
                let ids: Vec<String> = file[&chain.to_string()].iter().map(|x| x.to_lowercase()).filter(|x| (x.len() == 66) == v4).take(GROUP).collect();
                let view = crate::positions::v4_of(chain).map(|v| v.1);
                if ids.is_empty() || v4 && view.is_none() {
                    continue;
                }
                let t = std::time::Instant::now();
                match series(&http, chain, &ids, view.filter(|_| v4), DAYS, MOST_LOOKS).await {
                    Ok(all) => {
                        println!("{chain} v4 {v4}: {} pools, up to {} looks, {:.1?}", all.len(), all.iter().map(Vec::len).max().unwrap(), t.elapsed());
                        for (id, l) in ids.iter().zip(&all).take(4) {
                            println!("  {id}: {}", measure(l, false).iter().map(|r| format!("±{}% apr {} net {} in {}% ({} d)", r.pct, r.apr, r.net, r.inside, r.days)).collect::<Vec<_>>().join(" | "));
                        }
                    }
                    Err(e) => println!("{chain} v4 {v4}: {e} {:.1?}", t.elapsed()),
                }
            }
        }
    }

    /// The whole round for a chain that remembers (Base) and one that forgets (Avalanche), and the fee shares.
    #[tokio::test]
    #[ignore = "asks public nodes, writes to BTB_DATA_DIR"]
    async fn a_round_live() {
        let http = reqwest::Client::builder().user_agent("check/1.0").build().unwrap();
        let row = |chain: i64, id: &str| json!({ "id": id, "chainId": chain, "project": "uniswap", "liquidityModel": "CLMM", "pair": "WETH-USDC", "tvlUsd": 1e6 });
        let (base, avax) = ("0xd0b53d9277642d899df5c87a3966a349a798f224", "0xfae3f424a0a47706811521e3ee268f00cfb5c45e");
        let rows = [row(8453, base), row(43114, avax)];
        println!("done {}", refresh(&http, &rows).await);
        let r = results();
        println!("Base {:#}", r[&8453][base]);
        assert_eq!(r[&8453][base].as_array().unwrap().len(), 4);
        let looks = KEPT.lock().unwrap().looks.get(&43114).and_then(|m| m.get(avax)).map(Vec::len);
        println!("Avalanche looks kept {looks:?}, shown {:?}", r.get(&43114).and_then(|m| m.get(avax)));
        println!("second round, nothing due on Base: {}", refresh(&http, &rows).await);
        println!("shares read {}", crate::rangeyield::fill_shares(&http, &rows).await);
    }
}
