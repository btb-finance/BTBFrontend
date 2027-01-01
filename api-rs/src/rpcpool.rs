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

/// The chain's nodes, best first.
pub(crate) fn nodes(chain: i64) -> Vec<&'static str> {
    order(chain)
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
                    // A node without dry runs is still a good node for everything else.
                    if body["method"] == "eth_simulateV1" {
                        NO_SIM.lock().unwrap().insert(url, Instant::now());
                    } else {
                        rest(chain, url);
                    }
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
///
/// Inside `after`, reads of that chain see the state its steps leave: a bundle builds each action on the one before.
pub async fn post(http: &reqwest::Client, chain: i64, body: &Value, timeout: Duration) -> Result<Value, String> {
    match AHEAD.try_with(Clone::clone) {
        Ok(a) if a.chain == chain => match body {
            Value::Array(l) => Ok(Value::Array(futures::future::try_join_all(l.iter().map(|b| post_after(http, &a, b, timeout))).await?)),
            one => post_after(http, &a, one, timeout).await,
        },
        _ => send(http, chain, body, timeout).await,
    }
}

/// Steps not on chain yet, whose effects reads must see.
pub struct Ahead {
    pub chain: i64,
    /// eth_simulateV1 calls: from, to, data, value.
    pub calls: Vec<Value>,
    /// The block all of it is read at. One block, or a number such as the next position's id would differ between reads.
    pub at: String,
}
tokio::task_local! { static AHEAD: std::sync::Arc<Ahead>; }

/// Runs `f` with every read of `ahead.chain` answered as if its calls had just confirmed.
pub async fn after<F: Future>(ahead: std::sync::Arc<Ahead>, f: F) -> F::Output {
    AHEAD.scope(ahead, f).await
}

/// Whether this task runs inside `after`: what it reads is not the real chain and must not be remembered.
pub fn is_after() -> bool {
    AHEAD.try_with(|_| ()).is_ok()
}

/// The request that asks the same thing on top of the steps, or None for one they cannot change (receipts, gas price).
fn on_top(a: &Ahead, body: &Value) -> Option<Value> {
    let p = &body["params"];
    let sim = |calls: Vec<Value>, over: &Value| {
        let mut block = serde_json::json!({ "calls": a.calls.iter().cloned().chain(calls).collect::<Vec<_>>() });
        if over.is_object() {
            block["stateOverrides"] = over.clone();
        }
        serde_json::json!({ "jsonrpc": "2.0", "id": body["id"], "method": "eth_simulateV1", "params": [{ "blockStateCalls": [block], "validation": false }, a.at] })
    };
    let now = |i: usize| p[i].is_null() || p[i] == "latest" || p[i] == "pending";
    match body["method"].as_str()? {
        "eth_call" if now(1) => Some(sim(vec![p[0].clone()], &p[2])),
        // Multicall3 getEthBalance(address)
        "eth_getBalance" if now(1) => Some(sim(vec![serde_json::json!({ "to": "0xca11bde05977b3631167028862be2a173976ca11", "data": format!("0x4d2301cc{:0>64}", p[0].as_str()?.trim_start_matches("0x").to_lowercase()) })], &Value::Null)),
        "eth_simulateV1" => {
            let mut b = body.clone();
            let list = b["params"][0]["blockStateCalls"][0]["calls"].as_array_mut()?;
            list.splice(0..0, a.calls.iter().cloned());
            b["params"][1] = serde_json::json!(a.at);
            Some(b)
        }
        _ => None,
    }
}

/// The simulated answer in the shape the original request expects.
fn as_asked(a: &Ahead, body: &Value, mut v: Value) -> Result<Value, String> {
    let n = a.calls.len();
    let Some(calls) = v.pointer_mut("/result/0/calls").and_then(Value::as_array_mut).filter(|c| c.len() > n) else {
        return Err(v.pointer("/error/message").and_then(Value::as_str).unwrap_or("this node cannot dry run steps in sequence").to_string());
    };
    if calls[..n].iter().any(|c| c["status"] != "0x1") {
        return Err("an earlier step no longer passes".into());
    }
    if body["method"] == "eth_simulateV1" {
        calls.drain(..n);
        return Ok(v);
    }
    let c = &calls[n];
    Ok(if c["status"] == "0x1" {
        serde_json::json!({ "jsonrpc": "2.0", "id": body["id"], "result": c["returnData"] })
    } else {
        serde_json::json!({ "jsonrpc": "2.0", "id": body["id"], "error": { "code": 3, "message": c["error"]["message"].as_str().unwrap_or("execution reverted"), "data": c["error"]["data"].as_str().or(c["returnData"].as_str()).unwrap_or("0x") } })
    })
}

/// The same request at the block of the bundle, while no step comes before it.
fn at_block(a: &Ahead, body: &Value) -> Value {
    let mut b = body.clone();
    if matches!(body["method"].as_str(), Some("eth_call" | "eth_getBalance" | "eth_simulateV1")) && matches!(body["params"][1].as_str(), Some("latest" | "pending")) {
        b["params"][1] = serde_json::json!(a.at);
    }
    b
}

async fn post_after(http: &reqwest::Client, a: &Ahead, body: &Value, timeout: Duration) -> Result<Value, String> {
    if a.calls.is_empty() {
        return send(http, a.chain, &at_block(a, body), timeout).await;
    }
    let Some(ask) = on_top(a, body) else { return send(http, a.chain, body, timeout).await };
    let mut last = String::new();
    // Not every node offers eth_simulateV1: the pool may pick another one next time.
    for wait in [0u64, 200, 600] {
        tokio::time::sleep(Duration::from_millis(wait)).await;
        match send(http, a.chain, &ask, timeout).await.and_then(|v| as_asked(a, body, v)) {
            Ok(v) => return Ok(v),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Nodes that refused a dry run (eth_simulateV1), and when: they are asked last for a while.
static NO_SIM: std::sync::LazyLock<Mutex<HashMap<&'static str, Instant>>> = std::sync::LazyLock::new(Default::default);

/// The first good answer of up to four nodes, each started a little after the one before (or at once when that one failed).
async fn race(http: &reqwest::Client, chain: i64, nodes: &[&'static str], body: &Value, timeout: Duration) -> Result<Value, String> {
    let end = tokio::time::Instant::now() + timeout;
    let mut running = futures::stream::FuturesUnordered::new();
    let mut waiting = nodes.iter().take(4);
    let mut last = String::from("no RPC for this chain");
    loop {
        if let Some(url) = waiting.next() {
            running.push(try_one(http, chain, url, body, timeout));
        } else if running.is_empty() {
            return Err(last);
        }
        let step = if waiting.len() > 0 { tokio::time::Instant::now() + Duration::from_millis(600) } else { end };
        match tokio::time::timeout_at(step.min(end), futures::StreamExt::next(&mut running)).await {
            Ok(Some(Ok(v))) => return Ok(v),
            Ok(Some(Err(e))) => last = e,
            Ok(None) => {}
            Err(_) if tokio::time::Instant::now() >= end => return Err(format!("no node answered in {} seconds", timeout.as_secs())),
            Err(_) => {}
        }
    }
}

async fn send(http: &reqwest::Client, chain: i64, body: &Value, timeout: Duration) -> Result<Value, String> {
    // A dry run has a person waiting for it, and nodes that hang are common there: more of them are asked at once.
    if body["method"] == "eth_simulateV1" {
        let mut nodes = order(chain);
        let no = NO_SIM.lock().unwrap().clone();
        nodes.sort_by_key(|u| no.get(u).is_some_and(|t| t.elapsed() < Duration::from_mins(10)));
        return race(http, chain, &nodes, body, timeout.min(Duration::from_secs(9))).await;
    }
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

/// Something old, such as a transaction: many public nodes keep only the last days and answer null for the rest, as if it
/// never was. Eight nodes are asked at once and the first that has it wins. `Ok(None)`: nodes answered, none has it.
pub async fn seek(http: &reqwest::Client, chain: i64, method: &str, params: Value) -> Result<Option<Value>, String> {
    let body = serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let mut asked: futures::stream::FuturesUnordered<_> = order(chain).into_iter().take(8).map(|u| try_one(http, chain, u, &body, Duration::from_secs(6))).collect();
    let mut out = Err("no RPC for this chain".to_string());
    while let Some(r) = futures::StreamExt::next(&mut asked).await {
        match r {
            Ok(v) if !v["result"].is_null() => return Ok(Some(v["result"].clone())),
            Ok(_) => out = Ok(None),
            Err(e) => if out.is_err() { out = Err(e) },
        }
    }
    out
}

/// Nodes that did not run a program sent with a call (onecall.rs), and when: they get only plain calls for a while.
static NO_PROGRAM: std::sync::LazyLock<Mutex<HashMap<&'static str, Instant>>> = std::sync::LazyLock::new(Default::default);

/// An eth_call that brings its own code. Not every node allows that, and one that refuses is a good node for all other
/// calls, so it is not put to rest. Out of gas and reverts come back as an answer with `error`; Err means nobody ran it.
pub async fn post_program(http: &reqwest::Client, chain: i64, body: &Value, timeout: Duration) -> Result<Value, String> {
    let latest = body["params"][1] == "latest";
    let nodes: Vec<&'static str> = {
        let no = NO_PROGRAM.lock().unwrap();
        order(chain).into_iter().filter(|u| no.get(u).is_none_or(|t| t.elapsed() > Duration::from_mins(30))).take(4).collect()
    };
    let one = |url: &'static str| async move {
        let r = http.post(url).json(body).timeout(timeout.min(Duration::from_secs(10))).send().await.map_err(|e| {
            rest(chain, url);
            format!("{url}: {}", e.without_url())
        })?;
        let code = r.status().as_u16();
        if code == 429 || code >= 500 {
            rest(chain, url);
            return Err(format!("{url} answered {code}"));
        }
        let v = r.json::<Value>().await.unwrap_or(Value::Null);
        let refused = if v["error"].is_null() { v["result"].as_str().is_none_or(|h| h.len() <= 2).then(|| "empty answer".to_string()) } else { is_rpc_node_error(&v) };
        let Some(why) = refused else { return Ok(v) };
        let l = why.to_lowercase();
        if l.contains("limit") || l.contains("too many") && l.contains("request") {
            rest(chain, url);
        } else if latest {
            NO_PROGRAM.lock().unwrap().insert(url, Instant::now());
        }
        Err(format!("{url}: {why}"))
    };
    // The next node starts when the one before failed or is slow; the first answer wins.
    let mut why = String::from("no node runs programs");
    let mut left = nodes.into_iter();
    let mut running = futures::stream::FuturesUnordered::new();
    running.extend(left.next().map(&one));
    loop {
        use futures::StreamExt;
        tokio::select! {
            r = running.next() => match r {
                Some(Ok(v)) => return Ok(v),
                Some(Err(e)) => { why = e; running.extend(left.next().map(&one)); }
                None => return Err(why),
            },
            _ = tokio::time::sleep(Duration::from_millis(900)), if left.len() > 0 && running.len() < 2 => running.extend(left.next().map(&one)),
        }
    }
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

#[cfg(test)]
mod after_tests {
    use super::*;
    use serde_json::json;

    fn ahead() -> Ahead {
        Ahead { chain: 8453, calls: vec![json!({ "to": "0xa" }), json!({ "to": "0xb" })], at: "0x64".into() }
    }

    #[test]
    fn reads_go_on_top_of_the_steps() {
        let a = ahead();
        let r = on_top(&a, &json!({ "id": 4, "method": "eth_call", "params": [{ "to": "0xc" }, "latest"] })).unwrap();
        let calls = r["params"][0]["blockStateCalls"][0]["calls"].as_array().unwrap();
        assert_eq!((calls.len(), &calls[2]["to"], &r["id"], &r["params"][1]), (3, &json!("0xc"), &json!(4), &json!("0x64")));
        let r = on_top(&a, &json!({ "method": "eth_getBalance", "params": ["0xAb", "latest"] })).unwrap();
        assert!(r["params"][0]["blockStateCalls"][0]["calls"][2]["data"].as_str().unwrap().ends_with("00ab"));
        let r = on_top(&a, &json!({ "method": "eth_simulateV1", "params": [{ "blockStateCalls": [{ "calls": [{ "to": "0xd" }] }] }, "latest"] })).unwrap();
        assert_eq!((&r["params"][0]["blockStateCalls"][0]["calls"][2]["to"], &r["params"][1]), (&json!("0xd"), &json!("0x64")));
        // History and receipts are the real chain's.
        assert!(on_top(&a, &json!({ "method": "eth_call", "params": [{}, "0x10"] })).is_none());
        assert!(on_top(&a, &json!({ "method": "eth_getTransactionReceipt", "params": ["0x1"] })).is_none());
    }

    #[test]
    fn answers_come_back_in_the_asked_shape() {
        let a = ahead();
        let ok = json!({ "status": "0x1", "returnData": "0x" });
        let run = |last: Value| json!({ "result": [{ "calls": [ok, ok, last] }] });
        let call = json!({ "id": 1, "method": "eth_call" });
        assert_eq!(as_asked(&a, &call, run(json!({ "status": "0x1", "returnData": "0x07" }))).unwrap()["result"], "0x07");
        let r = as_asked(&a, &call, run(json!({ "status": "0x0", "error": { "message": "execution reverted", "data": "0x08c3" } }))).unwrap();
        assert_eq!(r["error"]["data"], "0x08c3");
        let r = as_asked(&a, &json!({ "method": "eth_simulateV1" }), run(json!({ "status": "0x1", "gasUsed": "0x5" }))).unwrap();
        assert_eq!(r["result"][0]["calls"].as_array().unwrap().len(), 1);
        assert!(as_asked(&a, &call, json!({ "error": { "message": "method not found" } })).is_err());
        assert!(as_asked(&a, &call, json!({ "result": [{ "calls": [ok, { "status": "0x0" }, ok] }] })).is_err());
    }
}

#[cfg(test)]
mod race_tests {
    use super::*;

    /// A small node: waits, then answers.
    async fn node(ms: u64, answer: Value) -> &'static str {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", l.local_addr().unwrap());
        let app = axum::Router::new().fallback(move || { let a = answer.clone(); async move { tokio::time::sleep(Duration::from_millis(ms)).await; axum::Json(a) } });
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        Box::leak(url.into_boxed_str())
    }

    #[tokio::test]
    async fn a_dry_run_does_not_wait_for_nodes_that_hang() {
        let http = reqwest::Client::new();
        let body = serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_simulateV1", "params": [] });
        let good = serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": "fine" });
        let refuses = serde_json::json!({ "jsonrpc": "2.0", "id": 1, "error": { "code": -32601, "message": "method not found" } });
        let (hang, hang2) = (node(60_000, good.clone()).await, node(60_000, good.clone()).await);
        let (no, ok) = (node(0, refuses).await, node(20, good).await);

        let t = Instant::now();
        let v = race(&http, 1, &[hang, hang2, ok], &body, Duration::from_secs(8)).await.unwrap();
        assert!(v["result"] == "fine" && t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());

        // One that refuses hands over at once, without the pause.
        let t = Instant::now();
        assert!(race(&http, 1, &[no, ok], &body, Duration::from_secs(8)).await.is_ok() && t.elapsed() < Duration::from_millis(550), "{:?}", t.elapsed());

        // Nobody answers: it ends when it said it would.
        let t = Instant::now();
        assert!(race(&http, 1, &[hang, hang2], &body, Duration::from_secs(2)).await.is_err() && t.elapsed() < Duration::from_millis(2500), "{:?}", t.elapsed());
        assert!(race(&http, 1, &[], &body, Duration::from_secs(2)).await.is_err());
    }
}
