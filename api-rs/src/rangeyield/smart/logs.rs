//! Pool events of a past range of blocks from free public nodes, for the Smart LPs scan.
//!
//! A node that has thrown its old logs away often answers "none" instead of an error, and that once made whole days
//! look like days without positions. Shared nodes do it at random too: Pocket's for Base said "none" to six of eight
//! equal questions about 1,428 logs (2026-12-26). So no empty answer is believed by itself: a node is only used after it
//! showed trades of the busiest pools at the block the scan starts from, nodes are compared with each other there, and
//! an empty range counts only when a second node says the same and both know trades of that time. In every question
//! read in parts, one full part is counted by a second node too.

use alloy_primitives::{Address, B256, U256};
use serde::Deserialize;
use serde_json::{json, Value};
use std::borrow::Cow;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::Duration;

/// Nodes that answer wide ranges far back, tried before the pool's own (checked 2026-12-26).
const WIDE: &[(i64, &str)] = &[(1, "https://eth.api.pocket.network"), (1, "https://rpc.flashbots.net"), (8453, "https://base.api.pocket.network"), (56, "https://bsc.api.pocket.network"), (10, "https://op.api.pocket.network"), (42161, "https://arb-one.api.pocket.network"), (4663, "https://rpc.mainnet.chain.robinhood.com/"), (4663, "https://robinhood.api.pocket.network"), (999, "https://rpc.hyperlend.finance")];
/// Most addresses public nodes take in one question.
pub const TOGETHER: usize = 10;
const LEAST_SPAN: u64 = 50;
const MOST_SPAN: u64 = 20_000;
/// An answer bigger than this is asked again in smaller parts instead of being held in memory.
const MOST_BYTES: usize = 8 << 20;

#[derive(Clone, Debug, PartialEq)]
pub struct Log {
    pub address: Address,
    pub topics: Vec<B256>,
    /// The first two words of its data.
    pub data: [U256; 2],
    pub block: u64,
    pub ix: u64,
    pub tx: B256,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row<'a> {
    #[serde(borrow)]
    address: Cow<'a, str>,
    // Blockscout fills up with nulls.
    #[serde(borrow)]
    topics: Vec<Option<Cow<'a, str>>>,
    #[serde(borrow, default)]
    data: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    block_number: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    log_index: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    transaction_hash: Option<Cow<'a, str>>,
}

fn number(s: &str) -> Option<u64> {
    let h = s.trim_start_matches("0x");
    if h.is_empty() { Some(0) } else { u64::from_str_radix(h, 16).ok() }
}

impl Row<'_> {
    fn log(&self) -> Option<Log> {
        Some(Log {
            address: self.address.parse().ok()?,
            topics: self.topics.iter().flatten().map(|t| t.parse().ok()).collect::<Option<_>>()?,
            data: {
                let d = self.data.as_deref().unwrap_or("").trim_start_matches("0x");
                [0, 64].map(|i| d.get(i..i + 64).and_then(|w| U256::from_str_radix(w, 16).ok()).unwrap_or_default())
            },
            block: number(self.block_number.as_deref()?)?,
            ix: number(self.log_index.as_deref()?)?,
            tx: self.transaction_hash.as_deref()?.parse().ok()?,
        })
    }
}

#[derive(Deserialize)]
struct Answer<T> {
    result: Option<T>,
    error: Option<Value>,
}

#[derive(Debug, PartialEq)]
enum No {
    /// Too many requests: the same question later.
    Slow,
    /// Anything else: a smaller part may work.
    Other(String),
}

/// The whole answer, unless it is bigger than what may be held.
async fn body(http: &reqwest::Client, url: &str, ask: &Value, wait: Duration) -> Result<Vec<u8>, No> {
    let other = |e: reqwest::Error| No::Other(e.without_url().to_string());
    let mut r = http.post(url).json(ask).timeout(wait).send().await.map_err(other)?;
    if r.status().as_u16() == 429 {
        return Err(No::Slow);
    }
    let mut out = Vec::new();
    while let Some(c) = r.chunk().await.map_err(other)? {
        if out.len() + c.len() > MOST_BYTES {
            return Err(No::Other("the answer is too big".into()));
        }
        out.extend_from_slice(&c);
    }
    Ok(out)
}

fn rows_of(b: &[u8]) -> Result<Vec<Log>, No> {
    let a: Answer<Vec<Row>> = serde_json::from_slice(b).map_err(|_| No::Other("not a list of logs".into()))?;
    let Some(l) = a.result else {
        let e: String = a.error.map_or("no answer".into(), |e| e.to_string()).chars().take(160).collect();
        return Err(if e.to_lowercase().contains("rate limit") { No::Slow } else { No::Other(e) });
    };
    // One log that cannot be read makes the whole answer doubtful.
    l.iter().map(Row::log).collect::<Option<_>>().ok_or_else(|| No::Other("a log without its fields".into()))
}

async fn get_logs(http: &reqwest::Client, url: &str, addresses: &[String], topics: &Value, from: u64, to: u64) -> Result<Vec<Log>, No> {
    let ask = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getLogs", "params": [{ "address": addresses, "topics": topics, "fromBlock": format!("0x{from:x}"), "toBlock": format!("0x{to:x}") }] });
    let t = std::time::Instant::now();
    let r = match body(http, url, &ask, Duration::from_secs(20)).await {
        Ok(b) => rows_of(&b),
        Err(e) => Err(e),
    };
    tracing::trace!(url, from, to, addresses = addresses.len(), secs = t.elapsed().as_secs_f32(), said = ?r.as_ref().map(Vec::len), "logs");
    r
}

struct Source {
    url: String,
    span: u64,
    /// A width it refused: never asked for again.
    refused: u64,
    /// How often another node knew more: the ones that never missed anything are asked first.
    lied: u32,
}

/// The nodes of one chain that proved they know the logs from a block on.
pub struct Sources {
    http: reqwest::Client,
    busy: Vec<String>,
    list: Mutex<Vec<Source>>,
}

/// What a node said about the busiest pool from the first block on: how wide it answered, and the blocks of the logs.
type Shown = (String, u64, Vec<u64>);

/// The nodes to trust: those that showed something, and as much as the others did over the same blocks.
fn trusted(from: u64, shown: Vec<Shown>) -> Vec<(String, u64)> {
    let shown: Vec<Shown> = shown.into_iter().filter(|s| !s.2.is_empty()).collect();
    let Some(same) = shown.iter().map(|s| s.1).min() else { return vec![] };
    let count = |s: &Shown| s.2.iter().filter(|b| **b < from + same).count();
    let most = shown.iter().map(count).max().unwrap_or(0);
    let mut l: Vec<(String, u64)> = shown.iter().filter(|s| count(s) == most).map(|s| (s.0.clone(), s.1)).collect();
    l.sort_by_key(|x| std::cmp::Reverse(x.1));
    l
}

pub fn candidates(chain: i64) -> Vec<&'static str> {
    let mut l: Vec<&'static str> = WIDE.iter().filter(|w| w.0 == chain).map(|w| w.1).collect();
    for u in crate::rpcpool::nodes(chain) {
        if !l.contains(&u) {
            l.push(u);
        }
    }
    l
}

impl Sources {
    /// Asks the chain's nodes for the busiest pools' events from block `from` on. Err when none shows any.
    pub async fn prove(http: &reqwest::Client, nodes: &[&str], busy: &[String], from: u64) -> Result<Sources, String> {
        let mut shown: Vec<Shown> = Vec::new();
        // A quiet chain can go hours without a trade: look further before giving up.
        for start in [from, from + 5_000, from + 10_000, from + 15_000] {
            for url in nodes {
                if shown.iter().filter(|s| s.1 >= 1_000 && !s.2.is_empty()).count() >= 3 {
                    break;
                }
                for span in [5_000, 1_000, 100] {
                    let r = get_logs(http, url, busy, &json!([]), start, start + span - 1).await;
                    if let Ok(l) = r {
                        shown.push((url.to_string(), span, l.iter().map(|x| x.block).collect()));
                        break;
                    }
                }
            }
            let good = trusted(start, std::mem::take(&mut shown));
            if !good.is_empty() {
                let list = good.into_iter().map(|(url, span)| Source { url, span, refused: u64::MAX, lied: 0 }).collect();
                return Ok(Sources { http: http.clone(), busy: busy.to_vec(), list: Mutex::new(list) });
            }
        }
        Err(format!("no node shows events from block {from} on"))
    }

    pub fn names(&self) -> Vec<String> {
        self.list.lock().unwrap().iter().map(|s| s.url.trim_start_matches("https://").split('/').next().unwrap_or("").to_string()).collect()
    }

    fn span(&self, i: usize) -> u64 {
        self.list.lock().unwrap()[i].span
    }

    fn lied(&self, i: usize, at: u64) {
        let mut l = self.list.lock().unwrap();
        l[i].lied += 1;
        tracing::debug!(url = l[i].url, at, times = l[i].lied, "a node left logs out");
    }

    /// The nodes in the order to ask them, the best first.
    fn order(&self) -> Vec<(usize, String)> {
        let l = self.list.lock().unwrap();
        let mut o: Vec<usize> = (0..l.len()).collect();
        o.sort_by_key(|i| (l[*i].lied, std::cmp::Reverse(l[*i].span)));
        o.into_iter().map(|i| (i, l[i].url.clone())).collect()
    }

    /// A range of this width worked, or did not.
    fn learned(&self, i: usize, width: u64, worked: bool) {
        let mut l = self.list.lock().unwrap();
        let s = &mut l[i];
        if !worked {
            s.refused = width;
            s.span = (width / 2).max(LEAST_SPAN);
        } else if width >= s.span && s.span * 2 < s.refused {
            s.span = (s.span * 2).min(MOST_SPAN);
        }
    }

    /// Every such log in the range, or an error: never a part of them.
    /// Handed on a part at a time, so a busy day is never in memory whole.
    pub async fn logs(&self, addresses: &[String], topics: &Value, from: u64, to: u64, each: &mut impl FnMut(Vec<Log>) -> Result<(), String>) -> Result<(), String> {
        let mut at = from;
        let mut counted = false;
        while at <= to {
            let (l, end, by) = self.part(addresses, topics, at, to).await?;
            if !counted && !l.is_empty() {
                if !self.counts_same(addresses, topics, at, end, by, &l).await {
                    continue;
                }
                counted = true;
            }
            each(l)?;
            at = end + 1;
        }
        Ok(())
    }

    /// Whether a second node has no more logs there than the first one gave. Yes when no other one answers.
    async fn counts_same(&self, addresses: &[String], topics: &Value, at: u64, end: u64, by: usize, l: &[Log]) -> bool {
        let Some((j, url)) = self.order().into_iter().find(|x| x.0 != by) else { return true };
        let end = end.min(at + self.span(j) - 1);
        let Ok(other) = get_logs(&self.http, &url, addresses, topics, at, end).await else { return true };
        let mine = l.iter().filter(|x| x.block <= end).count();
        if other.len() < mine {
            self.lied(j, at);
        } else if other.len() > mine {
            self.lied(by, at);
        }
        other.len() <= mine
    }

    /// The first part of a range: its logs, where it ends and which node said so.
    async fn part(&self, addresses: &[String], topics: &Value, at: u64, to: u64) -> Result<(Vec<Log>, u64, usize), String> {
        let mut why = String::from("only one node says there are none");
        let mut none: Option<(usize, u64)> = None;
        for (i, url) in self.order() {
            let mut failed = 0;
            loop {
                let end = to.min(at + self.span(i).max(1) - 1);
                match get_logs(&self.http, &url, addresses, topics, at, end).await {
                    Ok(l) if !l.is_empty() => {
                        self.learned(i, end - at + 1, true);
                        if let Some((j, e)) = none && l[0].block <= e {
                            self.lied(j, at);
                        }
                        return Ok((l, end, i));
                    }
                    Ok(_) => {
                        if !self.knows(&url, self.span(i), at, end).await {
                            why = "a node that shows no trades at all there".into();
                        } else if let Some((_, e)) = none {
                            return Ok((vec![], end.min(e), i));
                        } else {
                            none = Some((i, end));
                        }
                        break;
                    }
                    Err(No::Slow) if failed < 4 => {
                        failed += 1;
                        tokio::time::sleep(Duration::from_millis(1_500 * failed)).await;
                    }
                    Err(No::Slow) => {
                        why = "too many requests".into();
                        break;
                    }
                    Err(No::Other(e)) => {
                        why = e;
                        // Mostly the range is too wide for it; one that keeps failing has another reason.
                        failed += 1;
                        if failed > 5 || end - at < LEAST_SPAN {
                            break;
                        }
                        self.learned(i, end - at + 1, false);
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                }
            }
        }
        Err(format!("logs from block {at}: {why}"))
    }

    /// Whether a node that said "none" for a range has the logs of that time: it shows trades of the busiest pools in the
    /// range, or before it (nodes throw away the oldest first).
    async fn knows(&self, url: &str, span: u64, at: u64, end: u64) -> bool {
        let mut parts = vec![(at, end.min(at + 999))];
        parts.extend((1..=6).map(|k| (at.saturating_sub(span * k), at.saturating_sub(span * (k - 1) + 1))));
        for (a, b) in parts {
            if get_logs(&self.http, url, &self.busy, &json!([]), a, b).await.is_ok_and(|l| !l.is_empty()) {
                return true;
            }
        }
        false
    }
}

/// The logs of one transaction. None when no node has its receipt.
pub async fn receipt(http: &reqwest::Client, nodes: &[(&str, AtomicUsize)], tx: B256) -> Option<Vec<Log>> {
    #[derive(Deserialize)]
    struct Receipt<'a> {
        #[serde(borrow)]
        logs: Vec<Row<'a>>,
    }
    let ask = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_getTransactionReceipt", "params": [tx] });
    let first = tx.0[31] as usize;
    for round in 0..2u64 {
        // Those that often did not have one go last; the others share the work.
        let mut order: Vec<usize> = (0..nodes.len()).collect();
        order.sort_by_key(|i| (nodes[*i].1.load(Relaxed) / 4, (first + i) % nodes.len()));
        for i in order {
            if let Ok(b) = body(http, nodes[i].0, &ask, Duration::from_secs(8)).await
                && let Ok(Answer { result: Some(r), .. }) = serde_json::from_slice::<Answer<Receipt>>(&b)
                && let Some(l) = r.logs.iter().map(Row::log).collect()
            {
                return Some(l);
            }
            nodes[i].1.fetch_add(1, Relaxed);
        }
        tokio::time::sleep(Duration::from_millis(800 * (round + 1))).await;
    }
    None
}

// ---- Blockscout ----

/// Chains the Blockscout key reads: any range at once, but its credits are few and wallets need them too.
pub const BLOCKSCOUT: &[i64] = &[1, 10, 42161, 4663, 5042, 57073];

pub struct Blockscout {
    http: reqwest::Client,
    base: String,
    key: String,
}

impl Blockscout {
    pub fn of(http: &reqwest::Client, chain: i64) -> Option<Blockscout> {
        let key = crate::keys::get("BLOCKSCOUT_API_KEY").filter(|_| BLOCKSCOUT.contains(&chain))?;
        Some(Blockscout { http: http.clone(), base: format!("https://api.blockscout.com/{chain}/api"), key })
    }

    #[cfg(test)]
    pub fn at(base: &str) -> Blockscout {
        Blockscout { http: reqwest::Client::new(), base: base.into(), key: "local-test".into() }
    }

    async fn get(&self, q: &str) -> Option<Value> {
        crate::positions::blockscout_get(&self.http, &format!("{}?{q}&apikey={}", self.base, self.key)).await
    }

    /// The newest block it has read: later ones would look empty.
    pub async fn head(&self) -> Option<u64> {
        number(self.get("module=block&action=eth_block_number").await?["result"].as_str()?)
    }

    /// Every log of one contract in the range. What is not a list (no credits, an error) is an error, not "none".
    pub async fn logs(&self, address: &str, topic0: Option<&str>, from: u64, to: u64) -> Result<Vec<Log>, String> {
        const PAGE: usize = 1_000;
        let mut out: Vec<Log> = Vec::new();
        let (mut at, mut end) = (from, to);
        while at <= to {
            let topic = topic0.map(|t| format!("&topic0={t}")).unwrap_or_default();
            let v = self.get(&format!("module=logs&action=getLogs&fromBlock={at}&toBlock={end}&address={address}{topic}")).await;
            let Some(l) = v.as_ref().and_then(|v| v["result"].as_array()) else {
                // A wide range can take longer than one request may.
                if v.is_none() && end - at > 5_000 {
                    end = at + (end - at) / 4;
                    continue;
                }
                return Err(format!("Blockscout did not answer from block {at}"));
            };
            let page: Vec<Log> = l.iter().map(|r| Row::deserialize(r).ok()?.log()).collect::<Option<_>>().ok_or("a Blockscout log without its fields")?;
            let last = page.last().map(|x| x.block);
            let full = page.len() >= PAGE;
            for x in page {
                // Pages overlap by one block.
                if !out.iter().rev().take_while(|o| o.block >= x.block).any(|o| o.tx == x.tx && o.ix == x.ix) {
                    out.push(x);
                }
            }
            if topic0.is_none() {
                return Ok(out);
            }
            match last {
                // A block with more logs than a page holds: the rest cannot be reached, so nothing is claimed.
                Some(b) if full && b == at => return Err(format!("block {at} has more logs than Blockscout gives")),
                Some(b) if full => at = b,
                _ => {
                    at = end + 1;
                    end = to;
                }
            }
        }
        Ok(out)
    }
}
