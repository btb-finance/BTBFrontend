//! Restarts a server that stopped answering. Docker only marks a hung container "unhealthy" and leaves it running, so one
//! stuck runtime meant hours of 503s. This runs on its own OS thread (a blocked tokio runtime cannot stop it): once a
//! minute it asks the server for /livez over plain TCP, and after five misses in a row (asked faster once one is missed)
//! it exits so Flux starts a fresh container. Startup gets a long grace period because the port opens only after the
//! stores are loaded; the first answer ends it.
//!
//! Before it exits it writes where every thread stands to btb-hang.txt in BTB_DATA_DIR, which outlives the container.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const GRACE: Duration = Duration::from_secs(15 * 60);
const EVERY: Duration = Duration::from_secs(60);
/// Between checks after a miss, and while waiting for the first answer.
const AGAIN: Duration = Duration::from_secs(15);
const TIMEOUT: Duration = Duration::from_secs(20);
const MISSES: u32 = 5;

static STEP: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// Marks what the server is doing now (a job and the item it is on). When the watchdog restarts a hung server it prints the
/// last mark, which names where it stopped.
pub fn note(step: impl Into<String>) {
    if let Ok(mut g) = STEP.try_lock() {
        *g = step.into();
    }
}

fn last_step() -> String {
    STEP.try_lock().map(|g| g.clone()).unwrap_or_else(|_| "(busy)".into())
}

/// True when the server answers /livez with any HTTP status line within the timeout.
fn alive(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut s) = TcpStream::connect_timeout(&addr, TIMEOUT) else { return false };
    let _ = s.set_read_timeout(Some(TIMEOUT));
    let _ = s.set_write_timeout(Some(TIMEOUT));
    if s.write_all(format!("GET /livez HTTP/1.0\r\nHost: localhost:{port}\r\n\r\n").as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 12];
    matches!(s.read(&mut buf), Ok(n) if n >= 5 && buf.starts_with(b"HTTP/"))
}

pub fn start(port: u16) {
    if std::env::var("WATCHDOG").is_ok_and(|v| v == "off") {
        return;
    }
    let _ = std::thread::Builder::new().name("watchdog".into()).spawn(move || {
        let started = std::time::Instant::now();
        while started.elapsed() < GRACE && !alive(port) {
            std::thread::sleep(AGAIN);
        }
        let mut misses = 0;
        loop {
            if alive(port) {
                misses = 0;
            } else {
                misses += 1;
                eprintln!("watchdog: no answer on port {port} ({misses} of {MISSES}); last step: {}", last_step());
                // Twice, to tell a thread that is stuck from one that is only busy.
                if misses == 2 || misses == MISSES {
                    record_threads(misses);
                }
                if misses >= MISSES {
                    eprintln!("watchdog: the server stopped answering; exiting so the container restarts");
                    std::process::exit(70);
                }
            }
            std::thread::sleep(if misses == 0 { EVERY } else { AGAIN });
        }
    });
}

/// Where the program's own code is mapped: (start, end, offset in the file).
fn code_maps(maps: &str, exe: &str) -> Vec<(u64, u64, u64)> {
    maps.lines()
        .filter(|l| l.ends_with(exe) && l.split_whitespace().nth(1).is_some_and(|p| p.contains('x')))
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let (a, b) = w.next()?.split_once('-')?;
            let off = w.nth(1)?;
            Some((u64::from_str_radix(a, 16).ok()?, u64::from_str_radix(b, 16).ok()?, u64::from_str_radix(off, 16).ok()?))
        })
        .collect()
}

/// The stack pointer from /proc/.../syscall: number, six arguments, stack pointer, program counter.
fn stack_pointer(syscall: &str) -> Option<u64> {
    u64::from_str_radix(syscall.split_whitespace().nth(7)?.trim_prefix("0x"), 16).ok()
}

/// Words on a stack that point into the program's code, as file offsets: the callers, innermost first, with some stale
/// ones among them.
fn callers(stack: &[u8], maps: &[(u64, u64, u64)]) -> Vec<u64> {
    let mut out: Vec<u64> = stack
        .chunks_exact(8)
        .map(|w| u64::from_le_bytes(w.try_into().unwrap()))
        .filter_map(|p| maps.iter().find(|m| (m.0..m.1).contains(&p)).map(|m| p - m.0 + m.2))
        .collect();
    out.dedup();
    out.truncate(150);
    out
}

/// Writes every thread's state, the system call it waits in (for a lock: the lock's address is the first argument) and
/// its callers. Linux only; elsewhere there is no /proc and nothing is written.
fn record_threads(miss: u32) {
    use std::fmt::Write as _;
    use std::os::unix::fs::FileExt;
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_else(|e| format!("({e})")).trim().to_string();
    let Ok(tasks) = std::fs::read_dir("/proc/self/task") else { return };
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    let maps = code_maps(&read("/proc/self/maps"), &exe);
    let mem = std::fs::File::open("/proc/self/mem");
    let mut out = format!("{} no answer, miss {miss}; last step: {}\ncode at {maps:x?}\n", chrono::Utc::now().to_rfc3339(), last_step());
    for t in tasks.flatten() {
        let dir = t.path().display().to_string();
        let call = read(&format!("{dir}/syscall"));
        let _ = writeln!(out, "{} {} | {} | {call}", t.file_name().display(), read(&format!("{dir}/comm")), read(&format!("{dir}/wchan")));
        let (Ok(mem), Some(sp)) = (&mem, stack_pointer(&call)) else { continue };
        // Page by page: the read stops at the top of the stack.
        let mut stack = Vec::new();
        let mut page = [0u8; 4096];
        for _ in 0..16 {
            match mem.read_at(&mut page[..4096 - (sp as usize + stack.len()) % 4096], sp + stack.len() as u64) {
                Ok(n) if n > 0 => stack.extend_from_slice(&page[..n]),
                _ => break,
            }
        }
        let _ = writeln!(out, "  {:x?}", callers(&stack, &maps));
    }
    let file = crate::persist::data_dir().join("btb-hang.txt");
    // The first record of a hang replaces the previous hang's.
    let whole = if miss == MISSES { std::fs::read_to_string(&file).unwrap_or_default() + &out } else { out };
    if let Err(e) = std::fs::write(&file, whole) {
        eprintln!("watchdog: could not write {}: {e}", file.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_callers_on_a_stack() {
        let maps = "63b2f1797000-63b2f487f000 r--p 00000000 00:39 41 /usr/local/bin/btb-api\n63b2f487f000-63b2f9b56000 r-xp 030e7000 00:39 41 /usr/local/bin/btb-api\n7f0000000000-7f0000001000 r-xp 00000000 00:39 9 /lib/libc.so.6";
        let m = code_maps(maps, "/usr/local/bin/btb-api");
        assert_eq!(m, [(0x63b2f487f000, 0x63b2f9b56000, 0x30e7000)]);
        let stack: Vec<u8> = [1u64, 0x63b2f487f010, 0x7f0000000010, 0x63b2f487f010, 0x63b2f9b56000].iter().flat_map(|w| w.to_le_bytes()).collect();
        assert_eq!(callers(&stack, &m), [0x30e7010], "repeats in a row count once");
    }

    #[test]
    fn reads_the_stack_pointer() {
        assert_eq!(stack_pointer("202 0x7f1 0x89 0x2 0x0 0x0 0xffffffff 0x7ffd10 0x7f22"), Some(0x7ffd10));
        assert_eq!(stack_pointer("running"), None);
    }
}
