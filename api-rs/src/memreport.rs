//! What the in-memory caches hold, for /health: entries and an estimate of their heap size, per cache. Estimates walk
//! the data (JSON trees node by node, byte buffers by length), so they are close but not exact; the process total is
//! lastRun.thisRun.rssMb. Worked out at most every 5 minutes, since walking big caches costs a little time.

use serde_json::{json, Map, Value};
use std::alloc::{GlobalAlloc, Layout};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// mimalloc, counting the bytes handed out and not yet freed. Next to the process total this tells data we hold from
/// memory that was freed but not given back to the system.
pub struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { mimalloc::MiMalloc.alloc(l) };
        if !p.is_null() {
            LIVE.fetch_add(l.size(), Relaxed);
        }
        p
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        let p = unsafe { mimalloc::MiMalloc.alloc_zeroed(l) };
        if !p.is_null() {
            LIVE.fetch_add(l.size(), Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        unsafe { mimalloc::MiMalloc.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        let q = unsafe { mimalloc::MiMalloc.realloc(p, l, new) };
        if !q.is_null() {
            LIVE.fetch_add(new, Relaxed);
            LIVE.fetch_sub(l.size(), Relaxed);
        }
        q
    }
}

/// Heap bytes in use right now, in MB.
pub fn live_mb() -> u64 {
    (LIVE.load(Relaxed) / 1_048_576) as u64
}

static STEPS: Mutex<Vec<(&'static str, u64)>> = Mutex::new(Vec::new());

/// Notes the heap in use when a step of the start is done (/health `memory.start`), to see which step holds what.
pub fn step(name: &'static str) {
    if let Ok(mut g) = STEPS.lock() && g.len() < 64 {
        g.push((name, live_mb()));
    }
}

/// Heap bytes a serde_json Value holds beyond its own 32-byte slot (an estimate: allocator overhead left out).
pub fn value_bytes(v: &Value) -> usize {
    const SLOT: usize = std::mem::size_of::<Value>();
    match v {
        Value::String(s) => s.capacity(),
        Value::Array(a) => a.capacity() * SLOT + a.iter().map(value_bytes).sum::<usize>(),
        // Per entry: the key String (24 + its bytes), the Value slot, and about 16 bytes of map bookkeeping.
        Value::Object(m) => map_bytes(m),
        _ => 0,
    }
}

/// The same for a JSON object's map, without wrapping it in a Value.
pub fn map_bytes(m: &Map<String, Value>) -> usize {
    m.iter().map(|(k, x)| 24 + k.capacity() + std::mem::size_of::<Value>() + 16 + value_bytes(x)).sum()
}

pub fn mb(bytes: usize) -> f64 {
    (bytes as f64 / 1_048_576.0 * 10.0).round() / 10.0
}

/// One cache's line in the report.
pub fn line(entries: usize, bytes: usize) -> Value {
    json!({ "entries": entries, "mb": mb(bytes) })
}

static LAST: LazyLock<Mutex<Option<(Instant, Value)>>> = LazyLock::new(Default::default);

/// The report, from the last 5 minutes when there is one. `build` gathers the lines (it reads every cache).
pub fn cached(build: impl FnOnce() -> Map<String, Value>) -> Value {
    if let Some((at, v)) = LAST.lock().ok().and_then(|g| g.clone()) && at.elapsed() < Duration::from_mins(5) {
        return v;
    }
    let started = Instant::now();
    let lines = build();
    let total: f64 = lines.values().filter_map(|l| l["mb"].as_f64()).sum();
    let mut sorted: Vec<(String, Value)> = lines.into_iter().collect();
    sorted.sort_by(|a, b| b.1["mb"].as_f64().unwrap_or(0.0).total_cmp(&a.1["mb"].as_f64().unwrap_or(0.0)));
    let v = json!({
        "at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "countedMb": (total * 10.0).round() / 10.0,
        "caches": Value::Object(sorted.into_iter().collect()),
        "start": STEPS.lock().map(|g| g.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>()).unwrap_or_default(),
        "tookMs": started.elapsed().as_millis() as u64,
        "note": "Estimated heap per cache, largest first. The process total is lastRun.thisRun.rssMb; the gap is the binary, buffers, allocator overhead and anything not listed.",
    });
    if let Ok(mut g) = LAST.lock() {
        *g = Some((Instant::now(), v.clone()));
    }
    v
}

#[cfg(test)]
mod tests {
    #[test]
    fn counts_nested_json() {
        let small = super::value_bytes(&serde_json::json!({ "a": 1 }));
        let big = super::value_bytes(&serde_json::json!({ "a": "x".repeat(1000), "b": [1, 2, 3] }));
        assert!(small > 0 && big > small + 1000);
    }
}
