//! What fixed ranges of the biggest pools really earned over the last 30 days: opened at the start, never moved.
//! Read once a day from the pools' own fee counters at many past blocks (lphistory.rs), many pools in one request, so
//! a new pool on the list has its 30 days at once. On chains whose free nodes forget old state the same looks are
//! collected from now on, every three hours, and `days` says how much is covered so far.
//!
//! On a pool row: `measured`, a list of ranges {range, lowPct, highPct, aprPct, netPct, inRangePct, days, measured}.
//! `stakedMeasured` beside it has the same shape for positions staked in a gauge; it is filled elsewhere.
//!
//! Kept: four small ranges for at most 200 pools a chain, and on the few forgetting chains up to 240 looks for each
//! of 40 pools (about 1 MB a chain).

use crate::lphistory::{around, now, series, Look, Run, MOST_LOOKS};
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
const REST: Duration = Duration::from_secs(20);

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    at: i64,
    ranges: Vec<OneRange>,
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
/// hours apart in the first two days, is given.
fn measure(looks: &[Look], stable: bool) -> Vec<OneRange> {
    let mut all = opened(looks, stable);
    let Some(first) = looks.first().filter(|f| looks[looks.len() - 1].at - f.at >= 8 * 86_400) else { return all };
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

fn opened(looks: &[Look], stable: bool) -> Vec<OneRange> {
    let Some(first) = looks.first() else { return vec![] };
    let mut usual: Vec<f64> = looks.iter().map(|l| l.liquidity).collect();
    usual.sort_by(f64::total_cmp);
    let mine = usual[usual.len() / 2] * 0.005;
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

fn as_json(e: &Entry) -> Value {
    let rows: Vec<Value> = e
        .ranges
        .iter()
        .map(|r| {
            let full = r.pct >= 100.0;
            json!({
                "range": if full { "full range".to_string() } else { format!("±{}%", r.pct) },
                "lowPct": if full { Value::Null } else { json!(-r.pct) }, "highPct": if full { Value::Null } else { json!(r.pct) },
                "aprPct": r.apr, "netPct": r.net, "inRangePct": r.inside, "days": r.days, "measured": true,
            })
        })
        .collect();
    json!(rows)
}

/// The measured ranges of every pool, by chain and pool id in small letters.
pub fn results() -> HashMap<i64, HashMap<String, Value>> {
    let now = chrono::Utc::now().timestamp();
    let k = KEPT.lock().unwrap();
    k.pools.iter().map(|(c, m)| (*c, m.iter().filter(|(_, e)| now - e.at < OLD && !e.ranges.is_empty()).map(|(id, e)| (id.clone(), as_json(e))).collect())).collect()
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

/// One group from the chain's past. None when no node knows it.
async fn from_past(http: &reqwest::Client, chain: i64, group: &[&Todo], view: Option<&str>) -> Option<usize> {
    let ids: Vec<String> = group.iter().map(|t| t.id.clone()).collect();
    let all = match series(http, chain, &ids, view, DAYS, MOST_LOOKS).await {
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
    let at = chrono::Utc::now().timestamp();
    let mut k = KEPT.lock().unwrap();
    let m = k.pools.entry(chain).or_default();
    for (t, looks) in group.iter().zip(&all) {
        m.insert(t.id.clone(), Entry { at, ranges: measure(looks, t.stable) });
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
        let ranges = measure(l, t.stable);
        if !ranges.is_empty() {
            k.pools.entry(chain).or_default().insert(t.id.clone(), Entry { at, ranges });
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
            list.iter().filter(|t| forgets || k.pools.get(chain).and_then(|m| m.get(&t.id)).is_none_or(|e| at - e.at > FRESH)).collect()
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
    fn the_headline_needs_a_week() {
        let e = |days: f64| as_json(&Entry { at: 0, ranges: vec![OneRange { pct: 5.0, apr: 21.0, net: 1.0, inside: 90.0, days }, OneRange { pct: 100.0, apr: 2.0, net: 1.0, inside: 100.0, days }] });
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
