//! Wallet reads are the expensive calls (dozens of chains and protocols each). Each wallet is read in full at most
//! once an hour; every answer in between comes from that read at once, with its age.
//!
//! - First time a wallet is seen: the full read starts in the background; if it is not done in a few seconds, the
//!   wallet's token balances answer first (with a note that positions are still loading), and the full read is
//!   ready for the next call.
//! - Older than an hour: the last read answers at once and a new one runs in the background.
//! - Wallets asked about in the last week are kept fresh in the background, hourly; others are not read at all.
//! - fresh: true asks for a read sooner than hourly: that is the paid fast refresh.

use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

pub const TOOLS: &[&str] = &["wallet_overview", "wallet_portfolio", "wallet_positions", "wallet_tokens"];
const FREE_EVERY: Duration = Duration::from_secs(3600);
const KEEP_WARM_FOR: Duration = Duration::from_secs(7 * 24 * 3600);
const FIRST_WAIT: Duration = Duration::from_secs(8);

struct Entry {
    at: Instant,
    utc: chrono::DateTime<chrono::Utc>,
    value: Value,
}

#[derive(Default)]
struct State {
    done: HashMap<String, Entry>,
    running: HashSet<String>,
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

fn mins(d: Duration) -> u64 {
    d.as_secs() / 60
}

fn annotate(mut v: Value, e_at: Instant, utc: chrono::DateTime<chrono::Utc>, refreshing: bool, fresh_asked: bool) -> Value {
    let age = e_at.elapsed();
    let next = FREE_EVERY.saturating_sub(age);
    let mut note = format!("Read {} minute(s) ago. Wallets are read in full once an hour for free", mins(age));
    if refreshing {
        note.push_str("; a new read is running now, ask again in a minute for it");
    } else {
        note.push_str(&format!("; the next free read is in {} minute(s)", mins(next).max(1)));
    }
    note.push('.');
    if fresh_asked && !refreshing {
        note.push_str(" A refresh sooner than hourly is the paid fast refresh, which is not switched on yet; this is the latest free read.");
    }
    if let Some(m) = v.as_object_mut() {
        m.insert("dataAge".into(), json!({ "asOf": utc.to_rfc3339(), "ageMinutes": mins(age), "nextFreeRefreshMinutes": if refreshing { 0 } else { mins(next).max(1) }, "note": note }));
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
        let r = crate::run_tool_now(&app, &tool, &args).await;
        {
            let mut s = S.lock().unwrap();
            s.running.remove(&k);
            if let Ok(v) = r {
                if s.done.len() > 20_000 {
                    s.done.retain(|_, e| e.at.elapsed() < FREE_EVERY * 2);
                }
                s.done.insert(k, Entry { at: Instant::now(), utc: chrono::Utc::now(), value: v });
            }
        }
        NOTIFY.notify_waiters();
    });
}

pub async fn get(app: &crate::App, tool: &str, args: &Map<String, Value>) -> Result<Value, crate::tools::ToolError> {
    let k = key(tool, args);
    let fresh = args.get("fresh").and_then(|v| v.as_bool()).unwrap_or(false);
    let mut clean = args.clone();
    clean.remove("fresh");
    let cached = {
        let mut s = S.lock().unwrap();
        s.seen.insert(k.clone(), (tool.to_string(), clean.clone(), Instant::now()));
        s.done.get(&k).map(|e| (e.at, e.utc, e.value.clone()))
    };
    if let Some((at, utc, v)) = cached {
        let stale = at.elapsed() >= FREE_EVERY;
        if stale {
            start(app.clone(), tool.to_string(), clean, k.clone());
        }
        return Ok(annotate(v, at, utc, stale, fresh));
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
            return Ok(annotate(v, at, utc, false, false));
        }
        if !running {
            break; // it failed: run it here to return its error
        }
        let now = Instant::now();
        if now >= deadline {
            // Still reading positions: answer with balances if they are in.
            let quick = {
                let s = S.lock().unwrap();
                quick_key.as_ref().and_then(|q| s.done.get(q)).map(|e| e.value.clone())
            };
            if let Some(mut v) = quick {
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
    let cached = {
        let mut s = S.lock().unwrap();
        s.seen.insert(k.clone(), (tool.to_string(), clean.clone(), Instant::now()));
        s.done.get(&k).map(|e| (e.at, e.utc, e.value.clone()))
    };
    if let Some((at, utc, v)) = cached {
        let stale = at.elapsed() >= FREE_EVERY;
        if stale {
            start(app.clone(), tool.to_string(), clean, k);
        }
        return Peek::Ready(annotate(v, at, utc, stale, false));
    }
    start(app.clone(), tool.to_string(), clean.clone(), k);
    let wallet = clean.get("wallet").and_then(|w| w.as_str()).unwrap_or("").to_string();
    if tool != "wallet_tokens" && wallet.starts_with("0x") {
        let mut qa = Map::new();
        qa.insert("wallet".into(), json!(wallet));
        qa.insert("_mainChains".into(), json!(true));
        let qk = key("wallet_tokens", &qa);
        let quick = S.lock().unwrap().done.get(&qk).map(|e| e.value.clone());
        match quick {
            Some(v) => return Peek::Partial(v),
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
