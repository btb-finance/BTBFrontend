//! Wallet reads are the expensive calls (dozens of chains and protocols each). Each wallet is read in full at most
//! once an hour; every answer in between comes from that read at once, with its age.
//!
//! - First time a wallet is seen: the full read starts in the background; if it is not done in a few seconds, the
//!   wallet's token balances answer first (with a note that positions are still loading), and the full read is
//!   ready for the next call.
//! - Every look first checks the chain for changes (walletcheck.rs, at most every 10 seconds per wallet); when
//!   something changed, the changed chains are read again before answering.
//! - Older than an hour: the last read answers at once and a new one runs in the background.
//! - Wallets asked about in the last week are kept fresh in the background, hourly; others are not read at all.
//! - Whatever the age of the read, the prices in the answer are the newest ones (reprice.rs).
//! - fresh: true asks for a read sooner than hourly: that is the paid fast refresh.

use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

pub const TOOLS: &[&str] = &["wallet_overview", "wallet_portfolio", "wallet_positions", "wallet_tokens", "wallet_pnl"];
const FREE_EVERY: Duration = Duration::from_secs(3600);
/// A wallet is checked for changes on chain before its saved answer is used, at most this often.
const CHECK_EVERY: Duration = Duration::from_secs(10);
/// How long an answer waits for the new read when the check saw a change.
const CHANGE_WAIT: Duration = Duration::from_secs(12);
/// Full reads running at once on the whole server; more wait their turn.
static READS: LazyLock<tokio::sync::Semaphore> = LazyLock::new(|| tokio::sync::Semaphore::new(20));
const KEEP_WARM_FOR: Duration = Duration::from_secs(7 * 24 * 3600);
const FIRST_WAIT: Duration = Duration::from_secs(8);

struct Checked {
    at: Instant,
    /// Chains that did not answer.
    unread: Vec<i64>,
}

struct Entry {
    at: Instant,
    /// When the read began (ms): a change seen after this is not in it.
    started: i64,
    utc: chrono::DateTime<chrono::Utc>,
    value: Value,
}

#[derive(Default)]
struct State {
    done: HashMap<String, Entry>,
    running: HashSet<String>,
    probing: HashSet<String>,
    /// wallet -> its last check for changes
    checked: HashMap<String, Checked>,
    /// key -> (tool, args, last asked)
    seen: HashMap<String, (String, Map<String, Value>, Instant)>,
}

static S: LazyLock<Mutex<State>> = LazyLock::new(Default::default);
static NOTIFY: LazyLock<tokio::sync::Notify> = LazyLock::new(tokio::sync::Notify::new);

fn key(tool: &str, args: &Map<String, Value>) -> String {
    let mut a: Vec<(String, String)> = args.iter().filter(|(k, _)| k.as_str() != "fresh").map(|(k, v)| (k.clone(), v.to_string().to_lowercase())).collect();
    a.sort();
    format!("{tool}|{}", a.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&"))
}

/// An answer with a read missing is made again this soon after, when it is asked for, not an hour later.
const RETRY_EVERY: Duration = Duration::from_secs(120);

fn incomplete(v: &Value) -> bool {
    // A token index that has been down for a while does not make every read run again every two minutes (extra.rs).
    let soon = |x: &Value| x.as_str().is_none_or(|s| !crate::extra::index_down_long(s));
    let some = |x: &Value| x.as_array().is_some_and(|a| a.iter().any(soon));
    let failed = |c: &Value| c["notRead"].as_array().is_none_or(|a| a.iter().any(soon));
    v["coverage"]["chainsFailed"].as_array().is_some_and(|a| a.iter().any(failed)) || some(&v["notRead"]) || v["chainsRead"].as_array().is_some_and(|a| a.iter().any(|c| !c["partial"].is_null() && soon(&c["partial"])))
}

fn keep_for(v: &Value) -> Duration {
    if incomplete(v) { RETRY_EVERY } else { FREE_EVERY }
}

fn mins(d: Duration) -> u64 {
    d.as_secs() / 60
}

fn annotate(http: &reqwest::Client, mut v: Value, e_at: Instant, utc: chrono::DateTime<chrono::Utc>, refreshing: bool, fresh_asked: bool, wallet: Option<&str>) -> Value {
    let prices = crate::reprice::refresh(http, &mut v, e_at).report();
    let age = e_at.elapsed();
    let next = keep_for(&v).saturating_sub(age);
    let mut note = format!("Read {} minute(s) ago. Wallets are read in full once an hour for free", mins(age));
    if refreshing {
        note.push_str("; a new read is running now, ask again in a minute for it");
    } else if incomplete(&v) {
        note.push_str("; part of this one got no answer, so it is read again when asked for in a couple of minutes");
    } else {
        note.push_str(&format!("; the next free read is in {} minute(s)", mins(next).max(1)));
    }
    note.push('.');
    if fresh_asked && !refreshing {
        note.push_str(" A refresh sooner than hourly is the paid fast refresh, which is not switched on yet; this is the latest free read.");
    }
    let check = wallet.and_then(|w| S.lock().unwrap().checked.get(w).map(|c| (c.at.elapsed().as_secs(), c.unread.clone())));
    if let Some(m) = v.as_object_mut() {
        m.insert("dataAge".into(), json!({ "asOf": utc.to_rfc3339(), "ageMinutes": mins(age), "nextFreeRefreshMinutes": if refreshing { 0 } else { mins(next).max(1) }, "note": note }));
        if let Some(p) = prices {
            m["dataAge"]["prices"] = p;
        }
        if let Some((secs, unread)) = check {
            m["dataAge"]["changeCheck"] = json!({ "secondsAgo": secs, "notChecked": unread.iter().map(|c| crate::portfolio::chain_label(*c)).collect::<Vec<_>>() });
        }
    }
    v
}

/// Runs the read now and stores it (one at a time per key).
fn start(app: crate::App, tool: String, args: Map<String, Value>, k: String) {
    {
        let mut s = S.lock().unwrap();
        if !s.running.insert(k.clone()) {
            return;
        }
    }
    tokio::spawn(async move {
        let _turn = if tool == "wallet_tokens" { None } else { READS.acquire().await.ok() };
        let started = crate::walletcheck::now_ms();
        let wallet = wallet_of(&args);
        let last = S.lock().unwrap().done.get(&k).map(|e| e.value.clone());
        // The first check is what later ones are compared with, so it is made along with the read.
        let (r, ()) = futures::join!(crate::run_tool_now(&app, &tool, &args), async {
            if let Some(w) = &wallet {
                look(&app, w, last.as_ref(), &args).await;
            }
        });
        if let (Some(w), Ok(v)) = (&wallet, &r) {
            crate::walletcheck::seed(w, v);
        }
        {
            let mut s = S.lock().unwrap();
            s.running.remove(&k);
            if let Ok(v) = r {
                if s.done.len() > 20_000 {
                    s.done.retain(|_, e| e.at.elapsed() < FREE_EVERY * 2);
                }
                let now = Instant::now();
                s.done.insert(k, Entry { at: now, started, utc: chrono::Utc::now(), value: v });
            }
        }
        NOTIFY.notify_waiters();
    });
}

fn wallet_of(args: &Map<String, Value>) -> Option<String> {
    args.get("wallet")
        .or_else(|| args.get("address"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_lowercase())
        .filter(|s| s.len() == 42 && s.starts_with("0x"))
}

/// Checks a wallet with a saved answer for changes on chain, at most every CHECK_EVERY however often it is asked
/// about; requests arriving during a check wait for it instead of starting another.
async fn look(app: &crate::App, wallet: &str, saved: Option<&Value>, args: &Map<String, Value>) {
    let mine = {
        let mut s = S.lock().unwrap();
        if s.checked.get(wallet).is_some_and(|c| c.at.elapsed() < CHECK_EVERY) {
            return;
        }
        s.probing.insert(wallet.to_string())
    };
    if !mine {
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until && S.lock().unwrap().probing.contains(wallet) {
            let _ = tokio::time::timeout(Duration::from_millis(250), NOTIFY.notified()).await;
        }
        return;
    }
    let mut watch = saved.map(crate::walletcheck::watch_list).unwrap_or_default();
    for c in ["chain", "chains"].iter().filter_map(|k| args.get(*k)).flat_map(|v| v.as_str().unwrap_or("").split(',')).filter_map(|c| crate::lite::token_chain_id(c.trim())) {
        watch.entry(c).or_default();
    }
    // On its own task: a caller that hangs up must not leave the wallet marked as being checked.
    let (http, w) = (app.http.clone(), wallet.to_string());
    let _ = tokio::spawn(async move {
        let unread = crate::walletcheck::check(&http, &w, &watch).await;
        {
            let mut s = S.lock().unwrap();
            s.probing.remove(&w);
            if s.checked.len() > 50_000 {
                s.checked.retain(|_, c| c.at.elapsed() < CHECK_EVERY);
            }
            s.checked.insert(w, Checked { at: Instant::now(), unread });
        }
        NOTIFY.notify_waiters();
    })
    .await;
}

/// For pages, before `peek`: checks the wallet now if it has a saved overview.
pub async fn look_first(app: &crate::App, wallet: &str) {
    let args = Map::from_iter([("wallet".to_string(), json!(wallet))]);
    let Some(w) = wallet_of(&args) else { return };
    let saved = S.lock().unwrap().done.get(&key("wallet_overview", &args)).map(|e| e.value.clone());
    if let Some(v) = saved {
        look(app, &w, Some(&v), &args).await;
    }
}

/// True while the saved overview is older than a change seen on chain.
pub fn updating(wallet: &str) -> bool {
    let k = key("wallet_overview", &Map::from_iter([("wallet".to_string(), json!(wallet))]));
    let started = S.lock().unwrap().done.get(&k).map(|e| e.started);
    started.is_some_and(|t| crate::walletcheck::changed_since(wallet, t))
}

pub async fn get(app: &crate::App, tool: &str, args: &Map<String, Value>) -> Result<Value, crate::tools::ToolError> {
    let k = key(tool, args);
    let fresh = args.get("fresh").and_then(|v| v.as_bool()).unwrap_or(false);
    let mut clean = args.clone();
    clean.remove("fresh");
    if let Some(w) = wallet_of(&clean) {
        crate::retention::asked(&w);
    }
    let saved = |s: &State| s.done.get(&k).map(|e| (e.at, e.started, e.utc, e.value.clone()));
    let cached = {
        let mut s = S.lock().unwrap();
        s.seen.insert(k.clone(), (tool.to_string(), clean.clone(), Instant::now()));
        saved(&s)
    };
    if let Some((at, started, utc, v)) = cached {
        let w = wallet_of(&clean);
        if let Some(w) = &w {
            look(app, w, Some(&v), &clean).await;
        }
        // Something changed on chain: read it again before answering (only the changed chains are read in full).
        if let Some(w) = w.as_deref().filter(|w| crate::walletcheck::changed_since(w, started)) {
            start(app.clone(), tool.to_string(), clean.clone(), k.clone());
            let until = Instant::now() + CHANGE_WAIT;
            loop {
                let notified = NOTIFY.notified();
                let (new, running) = {
                    let s = S.lock().unwrap();
                    (saved(&s).filter(|x| x.1 > started), s.running.contains(&k))
                };
                if let Some((at, started, utc, v)) = new {
                    return Ok(annotate(&app.http, v, at, utc, crate::walletcheck::changed_since(w, started), fresh, Some(w)));
                }
                if !running || Instant::now() >= until {
                    return Ok(annotate(&app.http, v, at, utc, true, fresh, Some(w)));
                }
                let _ = tokio::time::timeout(until.saturating_duration_since(Instant::now()).min(Duration::from_secs(1)), notified).await;
            }
        }
        let old = at.elapsed() >= keep_for(&v) || w.as_ref().is_some_and(|w| !crate::walletcheck::stale_chains(w, started).is_empty());
        if old {
            start(app.clone(), tool.to_string(), clean, k.clone());
        }
        return Ok(annotate(&app.http, v, at, utc, old, fresh, w.as_deref()));
    }
    // Never read: start the full read and wait a little for it.
    start(app.clone(), tool.to_string(), clean.clone(), k.clone());
    let deadline = Instant::now() + if tool == "wallet_tokens" { Duration::from_secs(40) } else { FIRST_WAIT };
    // The quick read is not kept warm on its own: only what was asked for is.
    // Balances first, in parallel, for a quick first answer (EVM wallets).
    let wallet = clean.get("wallet").and_then(|w| w.as_str()).unwrap_or("").to_string();
    let quick_key = if tool != "wallet_tokens" && wallet.starts_with("0x") {
        let mut qa = Map::new();
        qa.insert("wallet".into(), json!(wallet));
        qa.insert("_mainChains".into(), json!(true));
        let qk = key("wallet_tokens", &qa);
        start(app.clone(), "wallet_tokens".into(), qa, qk.clone());
        Some(qk)
    } else {
        None
    };
    loop {
        let notified = NOTIFY.notified();
        let (ready, running) = {
            let s = S.lock().unwrap();
            (s.done.get(&k).map(|e| (e.value.clone(), e.at, e.utc)), s.running.contains(&k))
        };
        if let Some((v, at, utc)) = ready {
            return Ok(annotate(&app.http, v, at, utc, false, false, None));
        }
        if !running {
            break; // it failed: run it here to return its error
        }
        let now = Instant::now();
        if now >= deadline {
            // Still reading positions: answer with balances if they are in.
            let quick = {
                let s = S.lock().unwrap();
                quick_key.as_ref().and_then(|q| s.done.get(q)).map(|e| (e.value.clone(), e.at))
            };
            if let Some((mut v, at)) = quick {
                crate::reprice::refresh(&app.http, &mut v, at);
                v["loading"] = json!(format!("This wallet is being read in full for the first time (all chains and protocols). These are its token balances; ask again in about 30 seconds for {tool} with positions, lending and fees."));
                return Ok(v);
            }
            let hard = deadline + Duration::from_secs(30);
            if tool != "wallet_tokens" && now < hard {
                let _ = tokio::time::timeout(hard.saturating_duration_since(now).min(Duration::from_secs(2)), notified).await;
                continue;
            }
            return Ok(json!({ "wallet": wallet, "loading": format!("This wallet is being read for the first time across every chain. Ask again in about 30 seconds for {tool}.") }));
        }
        let _ = tokio::time::timeout(deadline.saturating_duration_since(now), notified).await;
    }
    crate::run_tool_now(app, tool, &clean).await
}

/// After a wallet transacts: its cached reads count as old, so the next look answers at once and starts a fresh read.
pub fn mark_stale(wallet: &str) {
    let w = wallet.to_lowercase();
    let mut s = S.lock().unwrap();
    // An EVM wallet is checked again on the next look, which reads what changed.
    if s.checked.remove(&w).is_some() {
        return;
    }
    for (k, e) in s.done.iter_mut() {
        if k.contains(&w) {
            if let Some(old) = Instant::now().checked_sub(FREE_EVERY + Duration::from_secs(1)) {
                e.at = old;
            }
        }
    }
}

/// What the cache has for a read right now.
pub enum Peek {
    /// The full read (possibly an hour old; a newer one is started in the background when it is).
    Ready(Value),
    /// Only the token balances are in so far (the full read is running).
    Partial(Value),
    /// Nothing yet; the reads have been started.
    Loading,
}

/// Like `get` but never waits: for pages that answer at once and fill in as the reads finish.
pub fn peek(app: &crate::App, tool: &str, args: &Map<String, Value>) -> Peek {
    let k = key(tool, args);
    let mut clean = args.clone();
    clean.remove("fresh");
    if let Some(w) = wallet_of(&clean) {
        crate::retention::asked(&w);
    }
    let cached = {
        let mut s = S.lock().unwrap();
        s.seen.insert(k.clone(), (tool.to_string(), clean.clone(), Instant::now()));
        s.done.get(&k).map(|e| (e.at, e.started, e.utc, e.value.clone()))
    };
    if let Some((at, started, utc, v)) = cached {
        let w = wallet_of(&clean);
        let old = at.elapsed() >= keep_for(&v) || w.as_ref().is_some_and(|w| !crate::walletcheck::stale_chains(w, started).is_empty());
        if old {
            start(app.clone(), tool.to_string(), clean, k);
        }
        return Peek::Ready(annotate(&app.http, v, at, utc, old, false, w.as_deref()));
    }
    start(app.clone(), tool.to_string(), clean.clone(), k);
    let wallet = clean.get("wallet").and_then(|w| w.as_str()).unwrap_or("").to_string();
    if tool != "wallet_tokens" && wallet.starts_with("0x") {
        let mut qa = Map::new();
        qa.insert("wallet".into(), json!(wallet));
        qa.insert("_mainChains".into(), json!(true));
        let qk = key("wallet_tokens", &qa);
        let quick = S.lock().unwrap().done.get(&qk).map(|e| (e.value.clone(), e.at));
        match quick {
            Some((mut v, at)) => {
                crate::reprice::refresh(&app.http, &mut v, at);
                return Peek::Partial(v);
            }
            None => start(app.clone(), "wallet_tokens".into(), qa, qk),
        }
    }
    Peek::Loading
}

/// Keeps wallets asked about in the last week fresh, hourly, in the background.
pub fn keep_warm(app: crate::App) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(300)).await;
            let due: Vec<(String, String, Map<String, Value>)> = {
                let mut s = S.lock().unwrap();
                s.seen.retain(|_, (_, _, at)| at.elapsed() < KEEP_WARM_FOR);
                s.seen
                    .iter()
                    .filter(|(k, _)| s.done.get(*k).is_none_or(|e| e.at.elapsed() >= FREE_EVERY) && !s.running.contains(*k))
                    .map(|(k, (t, a, _))| (k.clone(), t.clone(), a.clone()))
                    .take(20)
                    .collect()
            };
            for (k, t, a) in due {
                start(app.clone(), t, a, k);
                tokio::time::sleep(Duration::from_secs(3)).await; // spread the reads out
            }
        }
    });
}

/// Drops answers read longer ago than `older` (see retention.rs).
pub fn forget(older: Duration) {
    let mut s = S.lock().unwrap();
    s.done.retain(|_, e| e.at.elapsed() < older);
    let State { done, checked, .. } = &mut *s;
    let kept: HashSet<String> = done.keys().filter_map(|k| k.find("0x").and_then(|i| k.get(i..i + 42)).map(String::from)).collect();
    checked.retain(|w, _| kept.contains(w));
    drop(s);
    crate::walletcheck::forget(&|w| kept.contains(w));
    crate::tokens::forget(&|w| kept.contains(w));
}

/// For /health: the stored wallet answers (full JSON trees), and the wallets kept warm.
pub fn mem_stats() -> Vec<(&'static str, Value)> {
    let (checks, kept, px) = (crate::walletcheck::mem_stats(), crate::tokens::mem_stats(), crate::reprice::mem_stats());
    let s = S.lock().unwrap();
    let done: usize = s.done.iter().map(|(k, e)| k.capacity() + std::mem::size_of::<Entry>() + crate::memreport::value_bytes(&e.value)).sum();
    let seen: usize = s.seen.iter().map(|(k, (t, a, _))| k.capacity() + t.capacity() + crate::memreport::map_bytes(a) + 64).sum();
    vec![
        ("walletAnswers", crate::memreport::line(s.done.len(), done)),
        ("walletsKeptWarm", crate::memreport::line(s.seen.len(), seen)),
        ("walletChecks", crate::memreport::line(checks.0, checks.1)),
        ("walletChainTokens", crate::memreport::line(kept.0, kept.1)),
        ("tokenPrices", crate::memreport::line(px.0, px.1)),
    ]
}

#[cfg(test)]
mod incomplete_tests {
    use super::*;

    #[test]
    fn a_partial_answer_is_read_again_soon() {
        for v in [
            json!({ "coverage": { "chainsFailed": [{ "chainId": 1 }] } }),
            json!({ "notRead": ["Base Uniswap V4"] }),
            json!({ "coverage": { "chainsFailed": [{ "chainId": 1, "notRead": ["Aave V3", "unlisted pairs and vaults: token index down for a while"] }] } }),
            json!({ "chainsRead": [{ "chain": "base", "partial": "not read: tokens on no list: token index did not answer" }] }),
            json!({ "chainsRead": [{ "chainId": 1 }, { "chainId": 137, "partial": "chain timed out" }] }),
        ] {
            assert_eq!(keep_for(&v), RETRY_EVERY, "{v}");
        }
        for v in [
            // Only the token index, down for a while: kept for the hour. With another gap next to it, read again soon.
            json!({ "coverage": { "chainsFailed": [{ "chainId": 1, "notRead": ["unlisted pairs and vaults: token index down for a while"] }] } }),
            json!({ "notRead": ["Ethereum wallet tokens (not read: tokens on no list: token index down for a while)"] }),
            json!({ "chainsRead": [{ "chain": "base", "partial": "not read: tokens on no list: token index down for a while" }] }),
            json!({ "coverage": { "chainsFailed": [], "chainsNotCovered": [{ "chainId": 1135 }] } }),
            json!({ "notRead": [], "skippedChains": ["Arc"] }),
            json!({ "chainsRead": [{ "chainId": 1, "skipped": "never used" }] }),
        ] {
            assert_eq!(keep_for(&v), FREE_EVERY, "{v}");
        }
    }
}
