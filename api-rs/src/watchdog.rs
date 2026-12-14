//! Restarts a server that stopped answering. Docker only marks a hung container "unhealthy" and leaves it running, so one
//! stuck runtime meant hours of 503s. This runs on its own OS thread (a blocked tokio runtime cannot stop it): once a
//! minute it asks the server for /livez over plain TCP, and after five misses in a row it exits so Flux starts a fresh
//! container. Startup gets a long grace period because the port opens only after the stores are loaded.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const GRACE: Duration = Duration::from_secs(15 * 60);
const EVERY: Duration = Duration::from_secs(60);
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
        std::thread::sleep(GRACE);
        let mut misses = 0;
        loop {
            if alive(port) {
                misses = 0;
            } else {
                misses += 1;
                eprintln!("watchdog: no answer on port {port} ({misses} of {MISSES}); last step: {}", last_step());
                if misses >= MISSES {
                    eprintln!("watchdog: the server stopped answering; exiting so the container restarts");
                    std::process::exit(70);
                }
            }
            std::thread::sleep(EVERY);
        }
    });
}
