//! How the previous run of the server ended, kept in BTB_DATA_DIR so it survives a restart (Flux drops the old
//! container's logs). A run that never wrote "clean" was killed hard (out of memory or SIGKILL); a panic is recorded
//! with its message and place; the last heartbeat says when it was last alive and how much memory it used then.

use serde_json::{json, Value};
use std::sync::{Mutex, OnceLock};

fn file() -> std::path::PathBuf {
    crate::persist::data_dir().join("btb-lastrun.json")
}

fn state() -> &'static Mutex<Value> {
    static S: OnceLock<Mutex<Value>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(json!({})))
}

fn previous_slot() -> &'static Mutex<Value> {
    static P: OnceLock<Mutex<Value>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(Value::Null))
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn write(v: &Value) {
    let p = file();
    let tmp = p.with_extension("tmp");
    if std::fs::write(&tmp, v.to_string()).is_ok() {
        let _ = std::fs::rename(tmp, p);
    }
}

/// Resident memory of this process in MB (Linux only; None elsewhere).
fn rss_mb() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    let kb: u64 = s.lines().find(|l| l.starts_with("VmRSS:"))?.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb / 1024)
}

/// Call once at startup: reads how the last run ended, starts this one, installs the panic recorder and heartbeat.
pub fn start() {
    let prev: Value = std::fs::read_to_string(file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
    let verdict = match prev["status"].as_str() {
        None => "no record (first run with this check)",
        Some("clean") => "clean shutdown (stopped by a signal: Flux restart, redeploy or manual restart)",
        Some(_) => "killed without a clean shutdown (out of memory or SIGKILL); see lastSeen and rssMb",
    };
    let mut p = prev.clone();
    if let Some(o) = p.as_object_mut() {
        o.insert("verdict".into(), json!(verdict));
    } else {
        p = json!({ "verdict": verdict });
    }
    tracing::warn!(previous = %p, "previous run");
    *previous_slot().lock().unwrap() = p;

    let cur = json!({ "status": "running", "startedAt": now(), "lastSeen": now(), "rssMb": rss_mb(), "panics": [] });
    write(&cur);
    *state().lock().unwrap() = cur;

    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = info.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| info.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
        let place = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let thread = std::thread::current().name().unwrap_or("?").to_string();
        if let Ok(mut s) = state().lock() {
            if let Some(arr) = s["panics"].as_array_mut() {
                arr.push(json!({ "at": now(), "message": crate::keys::clean(msg.as_str()), "place": place, "thread": thread }));
                if arr.len() > 5 {
                    arr.remove(0);
                }
            }
            write(&s);
        }
        default(info);
    }));

    tokio::spawn(async {
        for beat in 1u64.. {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            crate::psx::api_market::bulk_drop_expired();
            crate::psx::api_stocks::drop_expired();
            crate::psx::web::drop_expired();
            if beat % 20 == 0 {
                give_back();
            }
            let mut s = state().lock().unwrap();
            s["lastSeen"] = json!(now());
            let mb = rss_mb();
            s["rssMb"] = json!(mb);
            if mb.unwrap_or(0) > s["peakRssMb"].as_u64().unwrap_or(0) {
                s["peakRssMb"] = json!(mb);
            }
            write(&s);
        }
    });
}

/// Every 10 minutes: hands freed memory back to the system. What it did last is in /health under thisRun.notes.
fn give_back() {
    let before = rss_mb();
    // SAFETY: takes no pointers; mimalloc allows it from any thread at any time.
    unsafe { libmimalloc_sys::mi_collect(true) };
    note("gaveBack", json!({ "at": now(), "beforeMb": before, "afterMb": rss_mb(), "liveMb": crate::memreport::live_mb() }));
}

/// Note a background job starting or ending with the memory at that moment; the last 30 marks are kept on disk, so
/// after a kill the record shows which job was running and how much it added.
pub fn job(name: &str, phase: &str) {
    let mb = rss_mb();
    tracing::info!(job = name, phase, rss_mb = mb, live_mb = crate::memreport::live_mb(), "job memory");
    crate::watchdog::note(format!("{name}: {phase}"));
    let Ok(mut s) = state().lock() else { return };
    if !s["jobs"].is_array() {
        s["jobs"] = json!([]);
    }
    if let Some(arr) = s["jobs"].as_array_mut() {
        arr.push(json!({ "at": now(), "job": name, "phase": phase, "rssMb": mb, "liveMb": crate::memreport::live_mb() }));
        if arr.len() > 30 {
            arr.remove(0);
        }
    }
    write(&s);
}

/// Keeps a named fact about this run (shown in /health under thisRun.notes).
pub fn note(key: &str, v: Value) {
    let Ok(mut s) = state().lock() else { return };
    if !s["notes"].is_object() {
        s["notes"] = json!({});
    }
    s["notes"][key] = v;
    write(&s);
}

/// Call on a clean exit, with the signal that asked for it.
pub fn clean(signal: &str) {
    let mut s = state().lock().unwrap();
    s["status"] = json!("clean");
    s["endedAt"] = json!(now());
    s["signal"] = json!(signal);
    write(&s);
}

/// How the previous run ended, and this run's memory so far, for /health.
pub fn report() -> Value {
    let s = state().lock().unwrap();
    json!({ "previousRun": previous_slot().lock().unwrap().clone(), "thisRun": { "startedAt": s["startedAt"], "rssMb": rss_mb(), "liveMb": crate::memreport::live_mb(), "peakRssMb": s["peakRssMb"], "panics": s["panics"], "jobs": s["jobs"], "notes": s["notes"] } })
}
