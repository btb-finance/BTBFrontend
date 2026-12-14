//! A shared answer cache for public PSX traffic (psxlens.com pages and the /v1 market and stock data), so bot floods
//! cost one render per page per freshness window instead of one per request.
//!
//! Built on foyer (a hybrid cache: a small RAM tier, the overflow on disk). Each answer is stored gzipped with its
//! status and headers, and kept as long as its own `cache-control` says (s-maxage, else max-age; capped at 10 minutes).
//! Many requests for the same URL at the same moment share one render (foyer's get_or_fetch). Nothing personal is ever
//! stored: only GET, never a response that sets a cookie, never `private` or `no-store`, never a 5xx, and the routes
//! that read a session (portfolio, oauth, /api) are left out. Rate limits stay in front of this layer.

use axum::{
    body::Body,
    extract::Request,
    http::{header, HeaderName, HeaderValue, Method, StatusCode},
    middleware::Next,
    response::Response,
};
use bytes::{BufMut, Bytes, BytesMut};
use foyer::{BlockEngineConfig, DeviceBuilder, FsDeviceBuilder, HybridCache, HybridCacheBuilder, RecoverMode};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

type Cache = HybridCache<String, Bytes>;

static CACHE: OnceLock<Cache> = OnceLock::new();
static DISK: AtomicBool = AtomicBool::new(false);
static HITS: AtomicU64 = AtomicU64::new(0);
static RENDERS: AtomicU64 = AtomicU64::new(0);
static SHARED: AtomicU64 = AtomicU64::new(0);
static PASSED: AtomicU64 = AtomicU64::new(0);

const MEMORY_BYTES: usize = 48 * 1024 * 1024;
const DISK_BYTES: usize = 512 * 1024 * 1024;
const MAX_TTL_SECS: u64 = 600;
const MAX_BODY: usize = 32 * 1024 * 1024;

fn builder() -> foyer::HybridCacheBuilderPhaseStorage<String, Bytes, foyer::DefaultHasher> {
    HybridCacheBuilder::new()
        .with_name("psx-answers")
        .memory(MEMORY_BYTES)
        .with_weighter(|k: &String, v: &Bytes| k.len() + v.len() + 96)
        .storage()
        // Entries are replaced as they go stale: never bring old disk contents back after a restart.
        .with_recover_mode(RecoverMode::None)
}

/// Opens the cache: RAM plus a disk tier under BTB_DATA_DIR, or RAM only when the disk tier cannot be opened.
pub async fn init() {
    let dir = crate::persist::data_dir().join("psx-answer-cache");
    let disk = async {
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let device = FsDeviceBuilder::new(&dir).with_capacity(DISK_BYTES).build().map_err(|e| e.to_string())?;
        builder()
            .with_engine_config(BlockEngineConfig::new(device).with_block_size(4 * 1024 * 1024).with_buffer_pool_size(8 * 1024 * 1024))
            .build()
            .await
            .map_err(|e| e.to_string())
    }
    .await;
    let cache = match disk {
        Ok(c) => {
            DISK.store(true, Relaxed);
            c
        }
        Err(e) => {
            tracing::warn!(error = %e, "psx answer cache: disk tier unavailable, RAM only");
            match builder().build().await {
                Ok(c) => c,
                Err(e) => {
                    tracing::warn!(error = %e, "psx answer cache: could not open; serving without it");
                    return;
                }
            }
        }
    };
    let _ = CACHE.set(cache);
}

/// For /health: what the cache holds and how often it answered.
pub fn mem_stats() -> serde_json::Value {
    let Some(c) = CACHE.get() else { return serde_json::json!({ "on": false }) };
    let mem = c.memory();
    serde_json::json!({
        "on": true,
        "mb": crate::memreport::mb(mem.usage()),
        "capMb": crate::memreport::mb(mem.capacity()),
        "diskTier": DISK.load(Relaxed),
        "diskCapMb": if DISK.load(Relaxed) { Some(crate::memreport::mb(DISK_BYTES)) } else { None },
        "answeredFromCache": HITS.load(Relaxed),
        "rendered": RENDERS.load(Relaxed),
        "sharedOneRender": SHARED.load(Relaxed),
        "notCacheable": PASSED.load(Relaxed),
    })
}

/// Routes that read a session or change state: never cached.
fn personal(path: &str) -> bool {
    path.starts_with("/portfolio") || path.starts_with("/oauth") || path.starts_with("/api/") || path.starts_with("/v1/me") || path.starts_with("/v1/auth") || path.starts_with("/v1/portfolio") || path.starts_with("/v1/account")
}

/// The URL as a cache key: path plus the query with its parameters sorted, so ?a=1&b=2 and ?b=2&a=1 share an entry.
fn key_of(prefix: &str, req: &Request) -> String {
    let uri = req.uri();
    let mut q: Vec<&str> = uri.query().unwrap_or("").split('&').filter(|s| !s.is_empty()).collect();
    q.sort_unstable();
    format!("{prefix}|{}?{}", uri.path(), q.join("&"))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// How long an answer may be reused, from its own cache-control. 0 = not at all.
fn ttl_of(status: StatusCode, headers: &axum::http::HeaderMap) -> u64 {
    if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS || headers.contains_key(header::SET_COOKIE) {
        return 0;
    }
    let cc = headers.get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    if cc.is_empty() || cc.contains("no-store") || cc.contains("private") || cc.contains("no-cache") {
        return 0;
    }
    let num = |name: &str| cc.split(',').map(str::trim).find_map(|d| d.strip_prefix(name)?.strip_prefix('=')?.parse::<u64>().ok());
    let ttl = num("s-maxage").or_else(|| num("max-age")).unwrap_or(0).min(MAX_TTL_SECS);
    // A "not found" can be a moment's gap (data still loading): reuse it only briefly.
    if status.is_client_error() { ttl.min(15) } else { ttl }
}

/// Headers kept with a stored answer (the rest are per request or set again on the way out).
fn keep(name: &HeaderName) -> bool {
    !matches!(name.as_str(), "content-length" | "date" | "x-request-id" | "transfer-encoding" | "connection" | "server-timing" | "x-ratelimit-limit" | "x-ratelimit-remaining" | "x-ratelimit-reset")
}

// Stored layout: at_ms u64 | ttl u32 | status u16 | gzipped u8 | header count u16 | (len u16, name, len u16, value)* | body.

async fn encode(resp: Response) -> Bytes {
    let (parts, body) = resp.into_parts();
    let body = axum::body::to_bytes(body, MAX_BODY).await.unwrap_or_default();
    let ttl = ttl_of(parts.status, &parts.headers);
    let already = parts.headers.contains_key(header::CONTENT_ENCODING);
    let gz = !already && body.len() >= 1024;
    let body = if gz {
        let mut e = flate2::write::GzEncoder::new(Vec::with_capacity(body.len() / 4), flate2::Compression::fast());
        let _ = e.write_all(&body);
        Bytes::from(e.finish().unwrap_or_default())
    } else {
        body
    };
    let headers: Vec<(&HeaderName, &HeaderValue)> = parts.headers.iter().filter(|(n, _)| keep(n)).collect();
    let mut b = BytesMut::with_capacity(body.len() + 256);
    b.put_u64(now_ms());
    b.put_u32(ttl as u32);
    b.put_u16(parts.status.as_u16());
    b.put_u8(gz as u8);
    b.put_u16(headers.len() as u16);
    for (n, v) in headers {
        b.put_u16(n.as_str().len() as u16);
        b.put_slice(n.as_str().as_bytes());
        b.put_u16(v.as_bytes().len() as u16);
        b.put_slice(v.as_bytes());
    }
    b.put_slice(&body);
    b.freeze()
}

struct Stored {
    at_ms: u64,
    ttl: u64,
    status: u16,
    gz: bool,
    headers: Vec<(HeaderName, HeaderValue)>,
    body: Bytes,
}

fn decode(raw: &Bytes) -> Option<Stored> {
    let mut i = 0usize;
    let take = |i: &mut usize, n: usize| -> Option<Bytes> {
        let s = raw.get(*i..*i + n)?;
        *i += n;
        Some(raw.slice_ref(s))
    };
    let u = |b: Bytes| b.iter().fold(0u64, |a, x| (a << 8) | *x as u64);
    let at_ms = u(take(&mut i, 8)?);
    let ttl = u(take(&mut i, 4)?);
    let status = u(take(&mut i, 2)?) as u16;
    let gz = take(&mut i, 1)?[0] == 1;
    let n = u(take(&mut i, 2)?) as usize;
    let mut headers = Vec::with_capacity(n);
    for _ in 0..n {
        let ln = u(take(&mut i, 2)?) as usize;
        let name = HeaderName::from_bytes(&take(&mut i, ln)?).ok()?;
        let lv = u(take(&mut i, 2)?) as usize;
        let value = HeaderValue::from_bytes(&take(&mut i, lv)?).ok()?;
        headers.push((name, value));
    }
    Some(Stored { at_ms, ttl, status, gz, headers, body: raw.slice(i..) })
}

impl Stored {
    fn fresh(&self) -> bool {
        self.ttl > 0 && now_ms().saturating_sub(self.at_ms) < self.ttl * 1000
    }

    fn response(self, gzip_ok: bool, how: &'static str) -> Response {
        let age = now_ms().saturating_sub(self.at_ms) / 1000;
        let (body, gz_out) = match (self.gz, gzip_ok) {
            (true, false) => {
                let mut out = Vec::new();
                let _ = flate2::read::GzDecoder::new(&self.body[..]).read_to_end(&mut out);
                (Bytes::from(out), false)
            }
            (gz, _) => (self.body, gz),
        };
        let mut r = Response::new(Body::from(body));
        *r.status_mut() = StatusCode::from_u16(self.status).unwrap_or(StatusCode::OK);
        let h = r.headers_mut();
        for (n, v) in self.headers {
            h.append(n, v);
        }
        if gz_out {
            h.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        }
        if self.gz {
            h.insert(header::VARY, HeaderValue::from_static("accept-encoding"));
        }
        h.insert("x-cache", HeaderValue::from_static(how));
        if let Ok(v) = HeaderValue::from_str(&age.to_string()) {
            h.insert(header::AGE, v);
        }
        r
    }
}

async fn serve(prefix: &'static str, req: Request, next: Next) -> Response {
    let Some(cache) = CACHE.get() else { return next.run(req).await };
    if req.method() != Method::GET || personal(req.uri().path()) {
        return next.run(req).await;
    }
    let key = key_of(prefix, &req);
    let gzip_ok = req.headers().get(header::ACCEPT_ENCODING).and_then(|v| v.to_str().ok()).is_some_and(|v| v.contains("gzip"));
    if let Ok(Some(e)) = cache.get(&key).await {
        match decode(e.value()) {
            Some(s) if s.fresh() => {
                HITS.fetch_add(1, Relaxed);
                return s.response(gzip_ok, "HIT");
            }
            _ => cache.remove(&key),
        }
    }
    // One render for everyone asking now: the first request runs the page, the rest wait for its answer.
    let ran = Arc::new(AtomicBool::new(false));
    let flag = ran.clone();
    let got = cache
        .get_or_fetch(&key, move || async move {
            flag.store(true, Relaxed);
            Ok::<Bytes, std::convert::Infallible>(encode(next.run(req).await).await)
        })
        .await;
    let Ok(entry) = got else {
        return Response::builder().status(StatusCode::SERVICE_UNAVAILABLE).body(Body::from("busy, retry")).unwrap();
    };
    let Some(s) = decode(entry.value()) else {
        cache.remove(&key);
        return Response::builder().status(StatusCode::INTERNAL_SERVER_ERROR).body(Body::empty()).unwrap();
    };
    let mine = ran.load(Relaxed);
    if mine {
        RENDERS.fetch_add(1, Relaxed);
    } else {
        SHARED.fetch_add(1, Relaxed);
    }
    if s.ttl == 0 {
        // Not reusable (an error, a cookie, no-store): it served whoever shared this render, now it goes.
        PASSED.fetch_add(1, Relaxed);
        cache.remove(&key);
    }
    s.response(gzip_ok, if mine { "MISS" } else { "SHARED" })
}

/// psxlens.com pages.
pub async fn web(req: Request, next: Next) -> Response {
    serve("web", req, next).await
}

/// PSX /v1 market and stock data (same answer on every host).
pub async fn api(req: Request, next: Next) -> Response {
    serve("v1", req, next).await
}

#[cfg(test)]
mod tests {
    use axum::http::{HeaderMap, HeaderValue, StatusCode};

    fn cc(v: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("cache-control", HeaderValue::from_str(v).unwrap());
        h
    }

    #[test]
    fn ttl_follows_cache_control() {
        assert_eq!(super::ttl_of(StatusCode::OK, &cc("public, max-age=0, s-maxage=60, stale-while-revalidate=300")), 60);
        assert_eq!(super::ttl_of(StatusCode::OK, &cc("public, max-age=30")), 30);
        assert_eq!(super::ttl_of(StatusCode::OK, &cc("no-store")), 0);
        assert_eq!(super::ttl_of(StatusCode::OK, &cc("private, max-age=60")), 0);
        assert_eq!(super::ttl_of(StatusCode::INTERNAL_SERVER_ERROR, &cc("public, max-age=60")), 0);
        assert_eq!(super::ttl_of(StatusCode::OK, &cc("public, max-age=86400")), 600);
        assert_eq!(super::ttl_of(StatusCode::NOT_FOUND, &cc("public, max-age=0, s-maxage=60")), 15);
        let mut h = cc("public, max-age=60");
        h.insert("set-cookie", HeaderValue::from_static("a=b"));
        assert_eq!(super::ttl_of(StatusCode::OK, &h), 0);
    }

    #[test]
    fn personal_routes_are_skipped() {
        assert!(super::personal("/portfolio"));
        assert!(super::personal("/api/me/app/x"));
        assert!(!super::personal("/stocks/OGDC"));
        assert!(!super::personal("/v1/quotes/OGDC"));
    }

    #[tokio::test]
    async fn round_trips_a_response() {
        let mut r = axum::response::Response::new(axum::body::Body::from("x".repeat(5000)));
        r.headers_mut().insert("cache-control", HeaderValue::from_static("public, max-age=30"));
        r.headers_mut().insert("content-type", HeaderValue::from_static("text/html"));
        r.headers_mut().insert("x-request-id", HeaderValue::from_static("req_1"));
        let raw = super::encode(r).await;
        assert!(raw.len() < 1000, "gzipped");
        let s = super::decode(&raw).unwrap();
        assert!(s.fresh() && s.gz && s.ttl == 30 && s.status == 200);
        assert!(s.headers.iter().any(|(n, _)| n == "content-type"));
        assert!(!s.headers.iter().any(|(n, _)| n == "x-request-id"));
        let out = s.response(false, "HIT");
        let body = axum::body::to_bytes(out.into_body(), 1 << 20).await.unwrap();
        assert_eq!(body.len(), 5000);
    }
}
