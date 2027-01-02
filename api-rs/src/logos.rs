//! Token and chain logos as an API.
//!
//! A token's upstream logo URL is looked up once (the pool sync's GeckoTerminal cache, the LI.FI list,
//! then DEX Screener) and remembered on disk. When `/logo/token/{chain}/{address}` or `/logo/chain/{chain}`
//! is requested, the image is fetched once, resized to <=64x64, compressed to a few KB (WebP / JPEG / SVG),
//! cached in memory and on disk, and served directly with immutable cache headers.
//!
//!   GET /api/v1/logos/token?chain=base&address=0xa,0xb   JSON: { chain, logos: { "0xa": "/logo/token/..." | null } }
//!   GET /logo/token/{chain}/{address}                    compressed image bytes (few KB), 404 if none
//!   GET /logo/chain/{chain}                              compressed chain icon bytes (few KB), 404 if none
//!   GET /logo/protocol/{slug}                            the same for a protocol BTB reads

use super::*;
use axum::extract::{Path, Query, State};
use bytes::Bytes;
use image::imageops::FilterType;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const BTB_LOGO_PNG: &[u8] = include_bytes!("../assets/logo-192.png");
const MAX_UPSTREAM_BYTES: usize = 5 * 1024 * 1024;
const MAX_SVG_BYTES: usize = 32 * 1024;
const MAX_MEM_ENTRIES: usize = 4096;
const TARGET_SIZE: u32 = 64;

/// DEX Screener's chain slug for a chain id.
fn ds_slug(chain: i64) -> Option<&'static str> {
    Some(match chain {
        1 => "ethereum", 8453 => "base", 56 => "bsc", 137 => "polygon", 42161 => "arbitrum", 10 => "optimism", 43114 => "avalanche",
        4663 => "robinhood", 5042 => "arc", 59144 => "linea", 130 => "unichain", 57073 => "ink", 146 => "sonic", 999 => "hyperevm",
        80094 => "berachain", 143 => "monad", 9745 => "plasma", 2020 => "ronin", 4326 => "megaeth",
        _ => return None,
    })
}

fn is_addr(a: &str) -> bool {
    a.len() == 42 && a.starts_with("0x") && a[2..].chars().all(|c| c.is_ascii_hexdigit())
}

/// Relative API path for a compressed token logo.
pub fn token_logo_path(chain: i64, address: &str) -> String {
    format!("/logo/token/{chain}/{}", address.to_lowercase())
}

/// Relative API path for a compressed chain logo.
pub fn chain_logo_path(chain: &str) -> String {
    let k: String = chain.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    format!("/logo/chain/{k}")
}

/// The upstream logo URL of each address on a chain, `None` where nobody has one. Unknown ones are asked
/// from DEX Screener (30 per call) and remembered, found or not (a miss is asked again after a week).
pub async fn token_logos(http: &reqwest::Client, chain: i64, addrs: &[String]) -> HashMap<String, Option<String>> {
    let now = chrono::Utc::now().timestamp();
    let mut out: HashMap<String, Option<String>> = HashMap::new();
    let mut ask: Vec<String> = Vec::new();
    for a in addrs.iter().map(|a| a.to_lowercase()).filter(|a| is_addr(a)) {
        if let Some(l) = crate::tokens::logo(chain, &a).or_else(|| crate::rwa::issuer_logo(chain, &a)) {
            out.insert(a, Some(l));
        } else {
            match crate::poolsync::logo_lookup(chain, &a) {
                Some((Some(l), _)) => { out.insert(a, Some(l)); }
                Some((None, at)) if now - at < 7 * 86_400 => { out.insert(a, None); }
                _ => ask.push(a),
            }
        }
    }
    let Some(slug) = ds_slug(chain) else {
        for a in ask { out.insert(a, None); }
        return out;
    };
    ask.dedup();
    let pages = futures::future::join_all(ask.chunks(30).map(|c| {
        let url = format!("https://api.dexscreener.com/tokens/v1/{slug}/{}", c.join(","));
        async move { http.get(url).header("user-agent", "curl/8.4.0").timeout(Duration::from_secs(8)).send().await.ok()?.json::<Value>().await.ok() }
    }))
    .await;
    let mut found: HashMap<String, String> = HashMap::new();
    let mut answered = false;
    for p in pages.into_iter().flatten() {
        answered = true;
        for pair in p.as_array().into_iter().flatten() {
            // The pair's image belongs to its base token.
            if let (Some(a), Some(u)) = (pair["baseToken"]["address"].as_str(), pair["info"]["imageUrl"].as_str()) {
                if u.starts_with("https://") { found.entry(a.to_lowercase()).or_insert_with(|| u.to_string()); }
            }
        }
    }
    if answered {
        for a in ask {
            let l = found.get(&a).cloned();
            crate::poolsync::logo_store(chain, &a, l.clone(), now);
            out.insert(a, l);
        }
        crate::poolsync::logo_save();
    }
    out
}

fn reply(v: Value) -> Response {
    (StatusCode::OK, [("content-type", "application/json"), ("cache-control", "public, max-age=3600"), ("access-control-allow-origin", "*")], v.to_string()).into_response()
}

fn chain_id(name: &str) -> Option<i64> {
    crate::lite::token_chain_id(name).or_else(|| name.trim().parse::<i64>().ok().filter(|n| *n > 0))
}

#[derive(Clone)]
struct CachedImg {
    mime: &'static str,
    bytes: Bytes,
}

fn mem_cache() -> &'static Mutex<HashMap<String, CachedImg>> {
    static C: OnceLock<Mutex<HashMap<String, CachedImg>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_dir() -> std::path::PathBuf {
    crate::persist::data_dir().join("btb-logos")
}

fn ext_for_mime(mime: &str) -> &'static str {
    match mime {
        "image/webp" => "webp",
        "image/jpeg" => "jpg",
        "image/svg+xml" => "svg",
        _ => "bin",
    }
}

fn load_cached(key: &str) -> Option<CachedImg> {
    if let Some(hit) = mem_cache().lock().unwrap().get(key).cloned() {
        return Some(hit);
    }
    let dir = cache_dir();
    for (ext, mime) in [("webp", "image/webp"), ("jpg", "image/jpeg"), ("svg", "image/svg+xml")] {
        let p = dir.join(format!("{key}.{ext}"));
        if let Ok(raw) = std::fs::read(&p) && !raw.is_empty() {
            let img = CachedImg { mime, bytes: Bytes::from(raw) };
            store_mem(key, img.clone());
            return Some(img);
        }
    }
    None
}

fn store_mem(key: &str, img: CachedImg) {
    let mut c = mem_cache().lock().unwrap();
    if c.len() >= MAX_MEM_ENTRIES {
        c.clear();
    }
    c.insert(key.to_string(), img);
}

fn store_cached(key: &str, img: &CachedImg) {
    store_mem(key, img.clone());
    let dir = cache_dir();
    if std::fs::create_dir_all(&dir).is_ok() {
        let ext = ext_for_mime(img.mime);
        let p = dir.join(format!("{key}.{ext}"));
        let tmp = dir.join(format!("{key}.{ext}.tmp"));
        if std::fs::write(&tmp, &img.bytes).is_ok() {
            let _ = std::fs::rename(tmp, p);
        }
    }
}

fn encode_webp(rgba: &image::RgbaImage) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    image::codecs::webp::WebPEncoder::new_lossless(&mut out)
        .encode(rgba.as_raw(), rgba.width(), rgba.height(), image::ExtendedColorType::Rgba8)
        .ok()?;
    Some(out)
}

fn encode_jpeg(rgba: &image::RgbaImage, quality: u8) -> Option<Vec<u8>> {
    let rgb = image::DynamicImage::ImageRgba8(rgba.clone()).to_rgb8();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality)
        .encode_image(&rgb)
        .ok()?;
    Some(out)
}

fn posterize_rgb(rgba: &mut image::RgbaImage, mask: u8) {
    for p in rgba.pixels_mut() {
        if p[3] < 8 {
            p[0] = 0;
            p[1] = 0;
            p[2] = 0;
            p[3] = 0;
        } else {
            p[0] &= mask;
            p[1] &= mask;
            p[2] &= mask;
            if p[3] > 248 {
                p[3] = 255;
            }
        }
    }
}

/// Resize any raster logo to <=64x64 and compress aggressively so it is only a few KB.
fn compress_image(raw: &[u8], content_type: Option<&str>) -> Option<CachedImg> {
    let ct = content_type.unwrap_or("").to_lowercase();
    let head = std::str::from_utf8(&raw[..raw.len().min(512)]).unwrap_or("").trim_start();
    if (ct.contains("svg") || head.starts_with("<svg") || (head.starts_with("<?xml") && head.contains("<svg"))) && raw.len() <= MAX_SVG_BYTES {
        return Some(CachedImg { mime: "image/svg+xml", bytes: Bytes::copy_from_slice(raw) });
    }
    let img = image::load_from_memory(raw).ok()?;
    let small = if img.width() > TARGET_SIZE || img.height() > TARGET_SIZE {
        img.resize(TARGET_SIZE, TARGET_SIZE, FilterType::Lanczos3)
    } else {
        img
    };
    let mut rgba = small.to_rgba8();
    let opaque = rgba.pixels().all(|p| p[3] >= 250);
    if opaque {
        let webp = encode_webp(&rgba);
        let jpg = encode_jpeg(&rgba, 72);
        return match (webp, jpg) {
            (Some(w), Some(j)) if w.len() <= j.len() => Some(CachedImg { mime: "image/webp", bytes: Bytes::from(w) }),
            (_, Some(j)) => Some(CachedImg { mime: "image/jpeg", bytes: Bytes::from(j) }),
            (Some(w), None) => Some(CachedImg { mime: "image/webp", bytes: Bytes::from(w) }),
            (None, None) => None,
        };
    }
    // Transparent logo: lossless WebP first; if > 5 KB, quantize RGB (5-bit) and if still > 6 KB shrink to 48px.
    let mut best = encode_webp(&rgba)?;
    if best.len() > 5_000 {
        posterize_rgb(&mut rgba, 0xF8);
        if let Some(q) = encode_webp(&rgba) && q.len() < best.len() {
            best = q;
        }
    }
    if best.len() > 6_000 && (rgba.width() > 48 || rgba.height() > 48) {
        let mut tiny = image::DynamicImage::ImageRgba8(rgba).resize(48, 48, FilterType::Lanczos3).to_rgba8();
        posterize_rgb(&mut tiny, 0xF0);
        if let Some(q) = encode_webp(&tiny) && q.len() < best.len() {
            best = q;
        }
    }
    Some(CachedImg { mime: "image/webp", bytes: Bytes::from(best) })
}

async fn fetch_and_compress(http: &reqwest::Client, key: &str, url: &str) -> Option<CachedImg> {
    if let Some(hit) = load_cached(key) {
        return Some(hit);
    }
    let resp = http
        .get(url)
        .header("user-agent", "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .header("accept", "image/webp,image/png,image/jpeg,image/svg+xml,image/*,*/*;q=0.8")
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let ct = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).map(str::to_string);
    if let Some(len) = resp.content_length() && len as usize > MAX_UPSTREAM_BYTES {
        return None;
    }
    let raw = resp.bytes().await.ok()?;
    if raw.is_empty() || raw.len() > MAX_UPSTREAM_BYTES {
        return None;
    }
    let compressed = tokio::task::spawn_blocking(move || compress_image(&raw, ct.as_deref())).await.ok()??;
    store_cached(key, &compressed);
    Some(compressed)
}

fn img_response(img: CachedImg) -> Response {
    (
        StatusCode::OK,
        [
            ("content-type", img.mime),
            ("cache-control", "public, max-age=31536000, immutable"),
            ("access-control-allow-origin", "*"),
        ],
        img.bytes,
    )
        .into_response()
}

/// `GET /api/v1/logos/token?chain=base&address=0xa,0xb`: up to 100 addresses.
/// Returns compressed API logo paths (`/logo/token/{chainId}/{address}`) where a logo exists, or `null`.
pub async fn api_token_logos(State(app): State<App>, Query(q): Query<HashMap<String, String>>) -> Response {
    let chain = q.get("chain").map(|s| s.as_str()).unwrap_or("");
    let Some(id) = chain_id(chain) else { return (StatusCode::BAD_REQUEST, "Unknown chain.").into_response() };
    let addrs: Vec<String> = q.get("address").or_else(|| q.get("addresses")).map(|s| s.split(',').map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).take(100).collect()).unwrap_or_default();
    let got = token_logos(&app.http, id, &addrs).await;
    let logos: Map<String, Value> = got
        .into_iter()
        .map(|(a, l)| {
            let v = l.map(|_| Value::from(token_logo_path(id, &a))).unwrap_or(Value::Null);
            (a, v)
        })
        .collect();
    reply(json!({ "chain": chain, "chainId": id, "logos": logos }))
}

/// Tokens DEX Screener has no image for, asked from LI.FI once each. LI.FI's free limit is shared with swap quotes, so
/// only this many an hour.
const LIFI_LOGOS_AN_HOUR: u32 = 20;
#[derive(Default)]
struct LifiAsked {
    hour: i64,
    count: u32,
    seen: std::collections::HashSet<String>,
}
static LIFI_ASKED: std::sync::LazyLock<Mutex<LifiAsked>> = std::sync::LazyLock::new(Default::default);

fn may_ask_lifi(s: &mut LifiAsked, hour: i64, key: &str) -> bool {
    if s.hour != hour {
        (s.hour, s.count) = (hour, 0);
    }
    if s.count >= LIFI_LOGOS_AN_HOUR || s.seen.contains(key) {
        return false;
    }
    s.count += 1;
    s.seen.insert(key.into())
}

async fn lifi_logo(http: &reqwest::Client, chain: i64, addr: &str) -> Option<String> {
    let r = http.get(format!("https://li.quest/v1/token?chain={chain}&token={addr}")).timeout(Duration::from_secs(5)).send().await.ok()?;
    let t: Value = r.error_for_status().ok()?.json().await.ok()?;
    t["logoURI"].as_str().filter(|u| u.starts_with("https://")).map(String::from)
}

/// `GET /logo/token/{chain}/{address}`: resized & compressed token logo (few KB).
pub async fn token_logo_redirect(State(app): State<App>, Path((chain, address)): Path<(String, String)>) -> Response {
    if chain.eq_ignore_ascii_case("sui") {
        // Only coins of the markets and pools BTB shows: anyone can make a coin with any picture address in it.
        let Some((key, url)) = crate::sui::tools::picture(&app.http, &address).await else {
            return (StatusCode::NOT_FOUND, [("cache-control", "public, max-age=3600")], "No logo.").into_response();
        };
        return match load_cached(&key) { Some(hit) => img_response(hit), None => icon(&app.http, &key, &url).await };
    }
    if chain.eq_ignore_ascii_case("solana") {
        // Solana mints are case sensitive; "SOL" is native SOL. Icons come from Jupiter's token list.
        let mint = if address.eq_ignore_ascii_case("SOL") { crate::solana::SOL_MINT.to_string() } else { address.clone() };
        if !crate::solana::is_address(&mint) {
            return StatusCode::NOT_FOUND.into_response();
        }
        let key = format!("t_sol_{mint}");
        if let Some(hit) = load_cached(&key) {
            return img_response(hit);
        }
        let Some(upstream) = crate::jup::icon(&app.http, &mint).await else {
            return (StatusCode::NOT_FOUND, [("cache-control", "public, max-age=3600")], "No logo.").into_response();
        };
        return match fetch_and_compress(&app.http, &key, &upstream).await {
            Some(img) => img_response(img),
            None => (StatusCode::NOT_FOUND, [("cache-control", "public, max-age=300")], "Logo unavailable.").into_response(),
        };
    }
    let Some(id) = chain_id(&chain) else { return StatusCode::NOT_FOUND.into_response() };
    let addr = address.to_lowercase();
    if !is_addr(&addr) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let key = format!("t_{id}_{addr}");
    if let Some(hit) = load_cached(&key) {
        return img_response(hit);
    }
    if crate::btb::is_btb_family(&addr) {
        let compressed = tokio::task::spawn_blocking(|| compress_image(BTB_LOGO_PNG, Some("image/png"))).await.ok().flatten();
        if let Some(img) = compressed {
            store_cached(&key, &img);
            return img_response(img);
        }
    }
    let mut upstream = token_logos(&app.http, id, std::slice::from_ref(&addr)).await.remove(&addr).flatten();
    if upstream.is_none() && may_ask_lifi(&mut LIFI_ASKED.lock().unwrap(), chrono::Utc::now().timestamp() / 3600, &key) {
        upstream = lifi_logo(&app.http, id, &addr).await;
        if upstream.is_some() {
            crate::poolsync::logo_store(id, &addr, upstream.clone(), chrono::Utc::now().timestamp());
            crate::poolsync::logo_save();
        }
    }
    let Some(upstream) = upstream else {
        return (StatusCode::NOT_FOUND, [("cache-control", "public, max-age=3600")], "No logo.").into_response();
    };
    match fetch_and_compress(&app.http, &key, &upstream).await {
        Some(img) => img_response(img),
        None => (StatusCode::NOT_FOUND, [("cache-control", "public, max-age=300")], "Logo unavailable.").into_response(),
    }
}

/// `GET /logo/chain/{chain}`: resized & compressed chain icon (few KB).
pub async fn chain_logo_redirect(State(app): State<App>, Path(chain): Path<String>) -> Response {
    let k: String = chain.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    if k.is_empty() || k.len() > 32 {
        return StatusCode::NOT_FOUND.into_response();
    }
    let k = match k.as_str() {
        "bsc" | "bnb" | "bnbchain" => "binance".to_string(),
        "robinhoodchain" => "robinhood".to_string(),
        _ => k,
    };
    let key = format!("c_{k}");
    if let Some(hit) = load_cached(&key) {
        return img_response(hit);
    }
    icon(&app.http, &key, &format!("https://icons.llamao.fi/icons/chains/rsz_{k}?w=64&h=64")).await
}

/// A protocol whose picture is served: the lending ones borrow_options names, and every one a wallet can hold (the registry).
fn has_picture(slug: &str) -> bool {
    const KNOWN: [&str; 15] = ["aave-v3", "aave-v4", "compound-v3", "sparklend", "fluid", "moonwell", "venus", "kamino", "jupiter-lend", "hyperlend", "hypurrfi", "felix", "morpho", "suilend", "navi-lending"];
    let plain = !slug.is_empty() && slug.len() <= 60 && !slug.contains("..") && slug.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_'));
    plain && (KNOWN.contains(&slug) || crate::registry::protocols().iter().any(|p| p["slug"] == slug))
}

pub fn protocol_logo_path(slug: &str) -> Option<String> {
    has_picture(slug).then(|| format!("/logo/protocol/{slug}"))
}

/// `GET /logo/protocol/{slug}`: the logo of a protocol, only for those BTB reads.
pub async fn protocol_logo_redirect(State(app): State<App>, Path(slug): Path<String>) -> Response {
    if !has_picture(&slug) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let key = format!("p_{slug}");
    if let Some(hit) = load_cached(&key) {
        return img_response(hit);
    }
    icon(&app.http, &key, &format!("https://icons.llamao.fi/icons/protocols/{slug}?w=64&h=64")).await
}

async fn icon(http: &reqwest::Client, key: &str, url: &str) -> Response {
    match fetch_and_compress(http, key, url).await {
        Some(img) => img_response(img),
        None => (StatusCode::NOT_FOUND, [("cache-control", "public, max-age=300")], "Logo unavailable.").into_response(),
    }
}

/// `GET /logo/exchange/{name}` and `GET /logo/coin/{contract}`: pictures for the funding page, only for names the
/// funding collector knows.
pub async fn funding_logo(State(app): State<App>, Path((kind, name)): Path<(String, String)>) -> Response {
    let ok = name.len() <= 40 && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    let key = format!("f_{kind}_{name}");
    let url = if ok { crate::funding::picture(&kind, &name) } else { None };
    let Some(url) = url else { return (StatusCode::NOT_FOUND, [("cache-control", "public, max-age=300")], "No logo.").into_response() };
    match fetch_and_compress(&app.http, &key, &url).await {
        Some(img) => img_response(img),
        None => (StatusCode::NOT_FOUND, [("cache-control", "public, max-age=300")], "Logo unavailable.").into_response(),
    }
}

/// For /health: logo images held in memory.
pub fn mem_stats() -> serde_json::Value {
    let c = mem_cache().lock().unwrap();
    crate::memreport::line(c.len(), c.iter().map(|(k, v)| k.capacity() + v.bytes.len() + 48).sum())
}

#[cfg(test)]
mod lifi_tests {
    use super::*;

    #[test]
    fn asks_once_per_token_and_stops_at_the_hourly_limit() {
        let mut s = LifiAsked::default();
        assert!(may_ask_lifi(&mut s, 1, "a") && !may_ask_lifi(&mut s, 1, "a"));
        assert_eq!((0..50).filter(|i| may_ask_lifi(&mut s, 1, &i.to_string())).count(), 19);
        assert!(may_ask_lifi(&mut s, 2, "b") && !may_ask_lifi(&mut s, 2, "a"));
    }
}

#[cfg(test)]
mod picture_tests {
    #[test]
    fn protocol_pictures_are_only_for_known_names() {
        assert_eq!(super::protocol_logo_path("lido").as_deref(), Some("/logo/protocol/lido"));
        assert!(super::has_picture("aave-v3") && super::has_picture("ether.fi-stake"));
        for bad in ["", "no-such-protocol", "../x", "a/b", "x?w=1"] {
            assert!(!super::has_picture(bad), "{bad}");
        }
    }
}
