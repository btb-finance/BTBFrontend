//! Several public RPC nodes per chain instead of one: ranked by this server itself (speed and how far behind the
//! newest block each is). Calls go to the fastest node (warm connection, no batch waiting on a slow node) and move to
//! the next on an error, a timeout or a rate limit; a node that fails rests for a minute, and for five minutes after
//! that the chain spreads its calls over the best three. data/rpcs.json is the starting list (built from
//! chainlist.org/rpcs.json: https, no API key, no tracking, checked for Multicall3 and getLogs); the server then
//! refreshes it from chainlist every day by itself, adding new nodes that prove the right chain id and dropping
//! ones that stopped answering, and re-ranks every 15 minutes.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const SPREAD: usize = 3;
/// Most nodes kept per chain; new ones from chainlist replace those that stopped answering.
const MAX_PER_CHAIN: usize = 8;
const REST: Duration = Duration::from_mins(1);

struct Node {
    url: &'static str,
    ms: u32,
    lag: u64,
    rest_until: Option<Instant>,
    /// Rankings in a row this node did not answer even one plain call; after a day of them (DEAD_AFTER) it leaves the pool.
    fails: u32,
}

/// 96 rankings at 15 minutes: a node silent for a whole day is dropped (a chain always keeps its last node).
const DEAD_AFTER: u32 = 96;

struct Pool {
    chains: Mutex<HashMap<i64, Vec<Node>>>,
    turn: AtomicUsize,
    /// When each chain last hit a rate limit or a failing node: calls spread over several nodes for a while after.
    strained: Mutex<HashMap<i64, Instant>>,
}

/// How long after a rate limit a chain keeps spreading its calls.
const STRAIN: Duration = Duration::from_mins(5);

fn candidates() -> &'static HashMap<i64, Vec<&'static str>> {
    static C: OnceLock<HashMap<i64, Vec<&'static str>>> = OnceLock::new();
    C.get_or_init(|| {
        let raw: HashMap<String, Vec<String>> = serde_json::from_str(include_str!("../data/rpcs.json")).expect("rpcs.json");
        raw.into_iter()
            .filter_map(|(k, v)| Some((k.parse().ok()?, v.into_iter().map(|u| &*Box::leak(u.into_boxed_str())).collect())))
            .collect()
    })
}

fn pool() -> &'static Pool {
    static P: OnceLock<Pool> = OnceLock::new();
    P.get_or_init(|| Pool {
        chains: Mutex::new(candidates().iter().map(|(id, urls)| (*id, urls.iter().map(|u| Node { url: u, ms: 0, lag: 0, rest_until: None, fails: 0 }).collect())).collect()),
        turn: AtomicUsize::new(0),
        strained: Mutex::new(HashMap::new()),
    })
}

/// The nodes to try for one call, in order: the best three (ranked, not resting) rotated so calls spread, then the rest.
/// Tests against a local copy of Base read it instead of the public nodes: AUTOLP_FORK=http://127.0.0.1:...
#[cfg(test)]
pub(crate) fn test_fork(chain: i64) -> Option<&'static str> {
    static FORK: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    FORK.get_or_init(|| std::env::var("AUTOLP_FORK").ok()).as_deref().filter(|_| chain == 8453)
}

fn order(chain: i64) -> Vec<&'static str> {
    #[cfg(test)]
    if let Some(url) = test_fork(chain) {
        return vec![url];
    }
    let now = Instant::now();
    let p = pool();
    let map = p.chains.lock().unwrap();
    let Some(nodes) = map.get(&chain) else { return crate::txstatus::rpc_for(chain).into_iter().collect() };
    let (awake, resting): (Vec<&Node>, Vec<&Node>) = nodes.iter().partition(|n| n.rest_until.is_none_or(|t| t <= now));
    let mut ranked: Vec<&Node> = awake;
    ranked.sort_by_key(|n| (n.lag > 20, if n.ms == 0 { u32::MAX } else { n.ms }));
    // Normally every call goes to the fastest node: its connection stays warm and a batch never waits on a slower
    // one. After a rate limit or a failure, the chain spreads over the best few for STRAIN.
    let strained = p.strained.lock().unwrap().get(&chain).is_some_and(|t| t.elapsed() < STRAIN);
    let k = if strained { ranked.len().min(SPREAD).max(1) } else { 1 };
    let start = p.turn.fetch_add(1, Ordering::Relaxed) % k;
    let mut out: Vec<&'static str> = Vec::new();
    for i in 0..ranked.len() {
        let idx = if i < k { (start + i) % k } else { i };
        out.push(ranked[idx].url);
    }
    out.extend(resting.iter().map(|n| n.url));
    out
}

fn rest(chain: i64, url: &str) {
    pool().strained.lock().unwrap().insert(chain, Instant::now());
    if let Some(nodes) = pool().chains.lock().unwrap().get_mut(&chain) && let Some(n) = nodes.iter_mut().find(|n| n.url == url) {
        n.rest_until = Some(Instant::now() + REST);
    }
}

fn is_rpc_node_error(v: &Value) -> Option<String> {
    let err = v.get("error").filter(|e| !e.is_null())?;
    let msg = err["message"].as_str().unwrap_or("rpc error").to_string();
    let ml = msg.to_lowercase();
    // Genuine EVM execution reverts should be returned to the caller, not retried across nodes.
    let is_revert = ml.contains("revert")
        || ml.contains("insufficient funds")
        || ml.contains("out of gas")
        || ml.contains("invalid opcode")
        || ml.contains("nonce too")
        || ml.contains("always failing");
    if is_revert { None } else { Some(msg) }
}

async fn try_one(http: &reqwest::Client, chain: i64, url: &'static str, body: &Value, timeout: Duration) -> Result<Value, String> {
    match http.post(url).json(body).timeout(timeout).send().await {
        Ok(r) if r.status().as_u16() == 429 || r.status().is_server_error() || r.status().as_u16() == 403 || r.status().as_u16() == 401 => {
            rest(chain, url);
            Err(format!("{url} answered {}", r.status()))
        }
        Ok(r) => match r.json::<Value>().await {
            Ok(v) => {
                if let Some(msg) = is_rpc_node_error(&v) {
                    rest(chain, url);
                    return Err(format!("{url}: {msg}"));
                }
                if let Some(arr) = v.as_array()
                    && let Some(msg) = arr.iter().find_map(is_rpc_node_error)
                {
                    rest(chain, url);
                    return Err(format!("{url}: {msg}"));
                }
                Ok(v)
            }
            Err(e) => {
                rest(chain, url);
                Err(format!("{url}: {e}"))
            }
        },
        Err(e) => {
            rest(chain, url);
            Err(format!("{url}: {e}"))
        }
    }
}

/// One JSON-RPC request (or a batch) to the chain with hedged racing on the top 2 nodes and fallback to node 3.
/// If node 0 does not answer within 450ms, node 1 is fired in parallel and the first valid answer wins.
pub async fn post(http: &reqwest::Client, chain: i64, body: &Value, timeout: Duration) -> Result<Value, String> {
    let nodes: Vec<&'static str> = order(chain).into_iter().take(3).collect();
    if nodes.is_empty() {
        return Err("no RPC for this chain".into());
    }
    let attempt_to = timeout.min(Duration::from_secs(7));
    if nodes.len() == 1 {
        return try_one(http, chain, nodes[0], body, attempt_to).await;
    }
    // Race node 0 with a 450ms hedged start on node 1.
    let f0 = Box::pin(try_one(http, chain, nodes[0], body, attempt_to));
    let mut f0 = f0;
    let first_err = tokio::select! {
        r0 = &mut f0 => match r0 {
            Ok(v) => return Ok(v),
            Err(e) => Some(e),
        },
        _ = tokio::time::sleep(Duration::from_millis(450)) => None,
    };
    let last = if let Some(e0) = first_err {
        match try_one(http, chain, nodes[1], body, attempt_to).await {
            Ok(v) => return Ok(v),
            Err(e1) => format!("{e0}; {e1}"),
        }
    } else {
        let mut f1 = Box::pin(try_one(http, chain, nodes[1], body, attempt_to));
        tokio::select! {
            r0 = &mut f0 => match r0 {
                Ok(v) => return Ok(v),
                Err(_) => match f1.await {
                    Ok(v) => return Ok(v),
                    Err(e1) => e1,
                }
            },
            r1 = &mut f1 => match r1 {
                Ok(v) => return Ok(v),
                Err(_) => match f0.await {
                    Ok(v) => return Ok(v),
                    Err(e0) => e0,
                }
            }
        }
    };
    if let Some(&u2) = nodes.get(2) {
        return try_one(http, chain, u2, body, attempt_to).await;
    }
    Err(last)
}

/// Re-ranks every chain's nodes: eth_blockNumber on each, timing the answer and comparing heights. Run at startup
/// and every 15 minutes; a node that does not answer goes to the back.
pub async fn rank(http: &reqwest::Client) {
    // Every node the pool holds now (the seed list plus what chainlist added).
    let jobs: Vec<(i64, &'static str)> = pool().chains.lock().unwrap().iter().flat_map(|(id, nodes)| nodes.iter().map(move |n| (*id, n.url))).collect();
    let results = futures::future::join_all(jobs.into_iter().map(|(id, url)| async move {
        let t = Instant::now();
        // A small batch, the way BTB reads: a node that refuses batches (some answer one object, a 400, or "too many
        // calls in batch") is only a last resort, since a refused batch falls back to one call at a time.
        let batch = json!([
            { "jsonrpc": "2.0", "id": 1, "method": "eth_blockNumber", "params": [] },
            { "jsonrpc": "2.0", "id": 2, "method": "eth_chainId", "params": [] },
            { "jsonrpc": "2.0", "id": 3, "method": "eth_getBalance", "params": ["0x0000000000000000000000000000000000000000", "latest"] },
            { "jsonrpc": "2.0", "id": 4, "method": "eth_call", "params": [{ "to": "0x0000000000000000000000000000000000000001", "data": "0x" }, "latest"] }
        ]);
        let r = http.post(url).json(&batch).timeout(Duration::from_secs(6)).send().await;
        let block = match r {
            Ok(r) if r.status().is_success() => r.json::<Value>().await.ok().and_then(|v| {
                let arr = v.as_array().filter(|a| a.len() == 4 && a.iter().all(|x| x.get("result").is_some()))?;
                let b = arr.iter().find(|x| x["id"] == 1)?;
                u64::from_str_radix(b["result"].as_str()?.trim_prefix("0x"), 16).ok()
            }),
            _ => None,
        };
        let ms = t.elapsed().as_millis() as u32;
        // A node that refuses the batch may still answer one call: it ranks last but is alive, so it is not dropped.
        let alive = block.is_some()
            || match http.post(url).json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_blockNumber", "params": [] })).timeout(Duration::from_secs(6)).send().await {
                Ok(r) => r.json::<Value>().await.ok().is_some_and(|v| v["result"].is_string()),
                Err(_) => false,
            };
        (id, url, block, ms, alive)
    }))
    .await;
    let mut top: HashMap<i64, u64> = HashMap::new();
    for (id, _, b, _, _) in &results {
        if let Some(b) = b {
            let e = top.entry(*id).or_insert(0);
            *e = (*e).max(*b);
        }
    }
    let mut map = pool().chains.lock().unwrap();
    for (id, url, block, ms, alive) in results {
        if let Some(n) = map.get_mut(&id).and_then(|v| v.iter_mut().find(|n| n.url == url)) {
            match block {
                Some(b) => {
                    n.fails = 0;
                    n.ms = ms.max(1);
                    n.lag = top.get(&id).copied().unwrap_or(b).saturating_sub(b);
                }
                None => {
                    n.fails = if alive { 0 } else { n.fails + 1 };
                    n.ms = u32::MAX;
                    n.lag = u64::MAX;
                }
            }
        }
    }
    // Drop nodes dead for a day; chainlist's daily refresh brings replacements.
    let mut dropped = 0;
    for nodes in map.values_mut() {
        let before = nodes.len();
        if nodes.iter().any(|n| n.fails < DEAD_AFTER) {
            nodes.retain(|n| n.fails < DEAD_AFTER);
        }
        dropped += before - nodes.len();
    }
    if dropped > 0 {
        tracing::info!("rpc pool: dropped {dropped} nodes silent for a day");
    }
}

/// Pulls chainlist.org's list and adds new public nodes for the chains BTB serves: https only, no API key in the
/// URL, not marked as tracking, and only after the node answers eth_chainId with the right id. Nodes that did not
/// answer the last ranking make room first. Returns how many were added.
pub async fn refresh(http: &reqwest::Client) -> usize {
    let Ok(r) = http.get("https://chainlist.org/rpcs.json").timeout(Duration::from_secs(30)).send().await else { return 0 };
    let Ok(list) = r.json::<Vec<Value>>().await else { return 0 };
    let served: Vec<i64> = pool().chains.lock().unwrap().keys().copied().collect();
    let key_like = |u: &str| u.contains("${") || u.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w.len() >= 24 && w.chars().all(|c| c.is_ascii_hexdigit()));
    let mut fresh: Vec<(i64, String)> = Vec::new();
    for c in &list {
        let Some(id) = c["chainId"].as_i64().filter(|id| served.contains(id)) else { continue };
        let have: Vec<String> = pool().chains.lock().unwrap().get(&id).map(|v| v.iter().map(|n| n.url.trim_end_matches('/').to_string()).collect()).unwrap_or_default();
        for e in c["rpc"].as_array().into_iter().flatten() {
            let (url, tracking) = match e { Value::String(u) => (u.as_str(), ""), _ => (e["url"].as_str().unwrap_or(""), e["tracking"].as_str().unwrap_or("")) };
            let u = url.trim_end_matches('/');
            if u.starts_with("https://") && !key_like(u) && tracking != "yes" && !have.iter().any(|h| h == u) {
                fresh.push((id, u.to_string()));
            }
        }
    }
    let checked = futures::future::join_all(fresh.into_iter().map(|(id, url)| async move {
        let ok = match http.post(&url).json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_chainId", "params": [] })).timeout(Duration::from_secs(6)).send().await {
            Ok(r) => r.json::<Value>().await.ok().and_then(|v| i64::from_str_radix(v["result"].as_str()?.trim_prefix("0x"), 16).ok()) == Some(id),
            Err(_) => false,
        };
        (id, url, ok)
    }))
    .await;
    let mut added = 0;
    let mut map = pool().chains.lock().unwrap();
    for (id, url, ok) in checked {
        let Some(nodes) = map.get_mut(&id) else { continue };
        if !ok {
            continue;
        }
        if nodes.len() >= MAX_PER_CHAIN {
            // Make room only by dropping a node that did not answer the last ranking.
            let Some(i) = nodes.iter().position(|n| n.ms == u32::MAX) else { continue };
            nodes.remove(i);
        }
        nodes.push(Node { url: Box::leak(url.into_boxed_str()), ms: 0, lag: 0, rest_until: None, fails: 0 });
        added += 1;
    }
    added
}

/// Starts the background upkeep (call once at startup): rank now and every 15 minutes, refresh from chainlist
/// every day (then rank the newcomers straight away).
pub fn start(http: reqwest::Client) {
    tokio::spawn(async move {
        let mut last_refresh: Option<Instant> = None;
        loop {
            if last_refresh.is_none_or(|t| t.elapsed() >= Duration::from_hours(24)) {
                // First rank the seed list so known-dead nodes are marked before chainlist adds replacements.
                rank(&http).await;
                let n = refresh(&http).await;
                tracing::info!("rpc pool: {n} new nodes from chainlist");
                last_refresh = Some(Instant::now());
            }
            rank(&http).await;
            crate::solana::sol_rank(&http).await;
            tokio::time::sleep(Duration::from_mins(15)).await;
        }
    });
}

/// Every chain the pool has nodes for.
pub fn chains() -> Vec<i64> {
    let mut v: Vec<i64> = candidates().keys().copied().collect();
    v.sort();
    v
}

/// Whether the pool has configured RPC nodes for `chain`.
pub fn has_chain(chain: i64) -> bool {
    candidates().contains_key(&chain)
}

/// The pool's current view for debugging (the live ranking test prints it): per chain, nodes in ranked order.
#[cfg(test)]
pub fn status() -> Value {
    let map = pool().chains.lock().unwrap();
    let mut out = serde_json::Map::new();
    for (id, nodes) in map.iter() {
        let mut v: Vec<&Node> = nodes.iter().collect();
        v.sort_by_key(|n| (n.lag > 20, if n.ms == 0 { u32::MAX } else { n.ms }));
        out.insert(id.to_string(), json!(v.iter().map(|n| json!({ "url": n.url, "ms": n.ms, "lag": n.lag, "resting": n.rest_until.is_some_and(|t| t > Instant::now()) })).collect::<Vec<_>>()));
    }
    Value::Object(out)
}

/// For /health: node counts, and per chain the working nodes (batches answered, current), singleOnly (answer one
/// call but refuse batches), fastest node and its speed. Chains with fewer than
/// two working nodes are listed under "weak" so a thin chain shows before it breaks.
pub fn summary() -> Value {
    let map = pool().chains.lock().unwrap();
    let mut ids: Vec<&i64> = map.keys().collect();
    ids.sort();
    let (mut total, mut working) = (0, 0);
    let mut chains = serde_json::Map::new();
    let mut weak = Vec::new();
    for id in ids {
        let nodes = &map[id];
        let good: Vec<&Node> = {
            let mut g: Vec<&Node> = nodes.iter().filter(|n| n.ms != 0 && n.ms != u32::MAX && n.lag <= 20).collect();
            g.sort_by_key(|n| n.ms);
            g
        };
        total += nodes.len();
        working += good.len();
        if good.len() < 2 {
            weak.push(json!(id));
        }
        let host = |u: &str| u.trim_start_matches("https://").split('/').next().unwrap_or(u).to_string();
        // Answer single calls but refuse batches: used last, still a working fallback.
        let single = nodes.iter().filter(|n| n.ms == u32::MAX && n.fails == 0).count();
        chains.insert(id.to_string(), json!({ "nodes": nodes.len(), "working": good.len(), "singleOnly": single, "fastest": good.first().map(|n| host(n.url)), "ms": good.first().map(|n| n.ms) }));
    }
    json!({ "nodes": total, "working": working, "weak": weak, "chains": chains })
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    #[ignore]
    async fn rank_live() {
        let http = reqwest::Client::new();
        super::rank(&http).await;
        let t = std::time::Instant::now();
        let added = super::refresh(&http).await;
        println!("refresh from chainlist: {added} new nodes in {:?}", t.elapsed());
        super::rank(&http).await;
        let s = super::status();
        for id in ["1", "8453", "4663", "56"] {
            println!("{id}: {}", s[id].as_array().unwrap().iter().take(3).map(|n| format!("{} {}ms lag {}", n["url"].as_str().unwrap(), n["ms"], n["lag"])).collect::<Vec<_>>().join(" | "));
        }
        let t = std::time::Instant::now();
        let mut ok = 0;
        for _ in 0..30 {
            if super::post(&http, 1, &serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_blockNumber", "params": [] }), std::time::Duration::from_secs(8)).await.is_ok() { ok += 1; }
        }
        println!("30 calls: {ok} ok in {:?}", t.elapsed());
    }
}
