//! PSX Lens API edge, ported from the Cloudflare Worker: MCP server, rate limits, docs pages and the
//! non-data routes. Data routes live elsewhere; `limit` is layered over them by the integrator:
//! `.layer(axum::middleware::from_fn_with_state(app.clone(), psx::edge::limit))`.

use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;
use axum::routing::{any, get, post};
use axum::Router;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Reads per minute for a caller with no valid key, counted per address.
pub const ANON_PER_MINUTE: u32 = 120;
/// Reads per minute for a caller with a valid key or sign-in token.
pub const KEY_PER_MINUTE: u32 = 600;
/// Calls that create accounts, sessions or clients: 20 per address per hour.
pub const CREATE_LIMIT: u32 = 20;
const CREATE_WINDOW_MS: u64 = 3_600_000;
const MINUTE_MS: u64 = 60_000;
/// How long a verified key stays trusted; a rejected one is rechecked after a minute.
const KEY_OK_TTL_MS: u64 = 300_000;
const KEY_BAD_TTL_MS: u64 = 60_000;

static TOOLS_JSON: &str = include_str!("edge/tools.json");
static AI_TOOLS_JSON: &str = include_str!("edge/ai_tools.json");
static OPENAPI_JSON: &str = include_str!("edge/openapi.json");
static LLMS_TXT: &str = include_str!("edge/llms.txt");
static DOCS_HTML: &str = include_str!("edge/docs.html");
static HOME_HTML: &str = include_str!("edge/home.html");

// ------------------------------------------------------------------ time and ids

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Today's date in Asia/Karachi (UTC+5, no daylight saving).
fn pkt_date() -> String {
    (chrono::Utc::now() + chrono::TimeDelta::hours(5)).format("%Y-%m-%d").to_string()
}

// ------------------------------------------------------------------ limiter

/// Outcome of one counted hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub ok: bool,
    pub used: u32,
    pub remaining: u32,
    /// Seconds until the window resets.
    pub reset_secs: u64,
}

/// Fixed-window counters kept in memory: key to (window start ms, window length ms, count).
#[derive(Default)]
pub struct Limiter {
    map: Mutex<HashMap<String, (u64, u64, u32)>>,
    last_clean: Mutex<u64>,
}

impl Limiter {
    /// Counts one hit for `key`. A hit over `limit` is still counted, like the worker's counter.
    pub fn hit(&self, key: &str, limit: u32, window_ms: u64, now: u64) -> Hit {
        let mut m = self.map.lock().unwrap_or_else(|e| e.into_inner());
        let e = m.entry(key.to_string()).or_insert((now, window_ms, 0));
        if now.saturating_sub(e.0) >= window_ms {
            *e = (now, window_ms, 0);
        }
        e.2 = e.2.saturating_add(1);
        let hit = Hit {
            ok: e.2 <= limit,
            used: e.2,
            remaining: limit.saturating_sub(e.2),
            reset_secs: (e.0 + window_ms).saturating_sub(now).div_ceil(1000),
        };
        let len = m.len();
        drop(m);
        self.clean_if_due(now, len);
        hit
    }

    /// Drops expired windows every five minutes, or at once when the map grows large.
    fn clean_if_due(&self, now: u64, len: usize) {
        let mut last = self.last_clean.lock().unwrap_or_else(|e| e.into_inner());
        if now.saturating_sub(*last) < 300_000 && len < 50_000 {
            return;
        }
        *last = now;
        drop(last);
        self.clean(now);
    }

    /// Removes every window that has ended.
    pub fn clean(&self, now: u64) {
        let mut m = self.map.lock().unwrap_or_else(|e| e.into_inner());
        m.retain(|_, (start, win, _)| now.saturating_sub(*start) < *win);
    }

    /// Number of live counters.
    pub fn len(&self) -> usize {
        self.map.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

static LIMITER: LazyLock<Limiter> = LazyLock::new(Limiter::default);

/// What the budget check decided for one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gate {
    pub ok: bool,
    pub keyed: bool,
    pub limit: u32,
    pub remaining: u32,
    pub reset_secs: u64,
}

/// The read budget for a request: per key when `key_hash` is a verified key, else per address.
pub fn gate(lim: &Limiter, key_hash: Option<&str>, ip: &str, now: u64) -> Gate {
    let (key, limit, keyed) = match key_hash {
        Some(h) => (format!("k:{h}"), KEY_PER_MINUTE, true),
        None => (format!("ip:{ip}"), ANON_PER_MINUTE, false),
    };
    let h = lim.hit(&key, limit, MINUTE_MS, now);
    Gate { ok: h.ok, keyed, limit, remaining: h.remaining, reset_secs: h.reset_secs }
}

/// True for POSTs that mint something with no credential (accounts, sessions, OAuth clients and tokens).
pub fn is_create(method: &Method, path: &str) -> bool {
    if method != Method::POST {
        return false;
    }
    matches!(
        path,
        "/v1/me/session"
            | "/v1/me/signup"
            | "/v1/oauth/register"
            | "/v1/oauth/token"
            | "/v1/apps/users/anonymous"
            | "/v1/apps/users/google"
            | "/v1/apps/users/email/start"
            | "/v1/apps/users/email/verify"
    )
}

// ------------------------------------------------------------------ keys

#[derive(Clone)]
struct KeyInfo {
    ok: bool,
    until: u64,
    user_id: Option<String>,
    key_id: Option<String>,
}

static KEY_CACHE: LazyLock<Mutex<HashMap<String, KeyInfo>>> = LazyLock::new(Default::default);

/// The caller's token from `Authorization: Bearer` or `x-api-key`.
fn caller_token(h: &HeaderMap) -> String {
    let auth = h.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
    let bearer = auth.get(..7).filter(|p| p.eq_ignore_ascii_case("bearer ")).map(|_| auth[7..].trim().to_string());
    bearer.filter(|s| !s.is_empty()).unwrap_or_else(|| h.get("x-api-key").and_then(|v| v.to_str().ok()).unwrap_or("").trim().to_string())
}

fn client_ip(h: &HeaderMap) -> String {
    let get = |k: &str| h.get(k).and_then(|v| v.to_str().ok()).map(|s| s.split(',').next().unwrap_or("").trim().to_string());
    get("cf-connecting-ip").or_else(|| get("x-forwarded-for")).or_else(|| get("x-real-ip")).filter(|s| !s.is_empty()).unwrap_or_else(|| "0.0.0.0".into())
}

/// The key hash (and account ids) when the token is a valid key or session, cached five minutes.
async fn verified_key(app: &crate::App, token: &str) -> Option<(String, KeyInfo)> {
    if token.is_empty() || token.len() > 512 {
        return None;
    }
    let hash: String = crate::psx::accounts::hash_secret(token).chars().take(32).collect();
    let now = now_ms();
    if let Some(k) = KEY_CACHE.lock().unwrap_or_else(|e| e.into_inner()).get(&hash).filter(|k| k.until > now).cloned() {
        return k.ok.then_some((hash, k));
    }
    let db = app.index.db.as_ref()?;
    let info = match crate::psx::accounts::resolve_auth(db, token).await {
        Ok(Some(a)) => KeyInfo { ok: true, until: now + KEY_OK_TTL_MS, user_id: Some(a.user.id.clone()), key_id: a.api_key_id.clone() },
        Ok(None) | Err((401..=404, _)) => KeyInfo { ok: false, until: now + KEY_BAD_TTL_MS, user_id: None, key_id: None },
        Err(_) => return None, // cannot tell; the anonymous limit applies this time
    };
    let mut c = KEY_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if c.len() > 5000 {
        c.clear();
    }
    c.insert(hash.clone(), info.clone());
    info.ok.then_some((hash, info))
}

// ------------------------------------------------------------------ responses

fn resp(status: u16, content_type: &str, body: impl Into<Body>, extra: &[(&str, &str)]) -> Response {
    let mut r = Response::new(body.into());
    *r.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_str(content_type).unwrap_or(HeaderValue::from_static("text/plain")));
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    h.insert("access-control-allow-origin", HeaderValue::from_static("*"));
    if !extra.iter().any(|(k, _)| *k == "cache-control") {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    for (k, v) in extra {
        if let (Ok(k), Ok(v)) = (header::HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(v)) {
            h.insert(k, v);
        }
    }
    r
}

fn json_resp(status: u16, v: &Value, extra: &[(&str, &str)]) -> Response {
    resp(status, "application/json; charset=utf-8", serde_json::to_vec(v).unwrap_or_default(), extra)
}

fn text_resp(body: &'static str, ct: &str, extra: &[(&str, &str)]) -> Response {
    resp(200, ct, body, extra)
}

fn rate_limited(g: &Gate) -> Response {
    let message = if g.keyed {
        format!("rate limit exceeded: {KEY_PER_MINUTE} requests a minute per API key")
    } else {
        format!("rate limit exceeded: {ANON_PER_MINUTE} requests a minute per address. Send a free API key (https://psxlens.com/api-access) for {KEY_PER_MINUTE} a minute.")
    };
    json_resp(429, &json!({"error": "RATE_LIMITED", "message": message, "limit_per_minute": g.limit}), &[("retry-after", "60"), ("x-ratelimit-limit", &g.limit.to_string()), ("x-ratelimit-remaining", "0"), ("x-ratelimit-reset", &g.reset_secs.to_string())])
}

fn create_limited() -> Response {
    json_resp(429, &json!({"error": "RATE_LIMITED", "message": "too many accounts or clients created from this address; try again in an hour"}), &[("retry-after", "3600")])
}

// ------------------------------------------------------------------ middleware

/// Per-process secret that loopback calls (the MCP tools) send so they are not counted against 127.0.0.1.
pub(crate) fn internal_key() -> &'static str {
    static K: OnceLock<String> = OnceLock::new();
    K.get_or_init(|| std::env::var("PSX_INTERNAL_KEY").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| format!("{}{}", crate::psx::accounts::compact_uuid(), crate::psx::accounts::compact_uuid())))
}

fn is_internal(h: &HeaderMap) -> bool {
    h.get("x-internal-key").and_then(|v| v.to_str().ok()).is_some_and(|v| crate::psx::accounts::secret_equals(v, internal_key()))
}

fn norm_path(p: &str) -> String {
    let t = p.trim_end_matches('/');
    if t.is_empty() { "/".into() } else { t.to_string() }
}

/// Budget check shared by the middleware and the MCP route. `Err` is the 429 to send.
async fn check_budget(app: &crate::App, headers: &HeaderMap, method: &Method, path: &str) -> Result<(Gate, Option<KeyInfo>), Response> {
    let token = caller_token(headers);
    let key = verified_key(app, &token).await;
    let ip = client_ip(headers);
    let now = now_ms();
    let g = gate(&LIMITER, key.as_ref().map(|(h, _)| h.as_str()), &ip, now);
    if !g.ok {
        return Err(rate_limited(&g));
    }
    if is_create(method, path) && !LIMITER.hit(&format!("create:{ip}"), CREATE_LIMIT, CREATE_WINDOW_MS, now).ok {
        return Err(create_limited());
    }
    Ok((g, key.map(|(_, k)| k)))
}

/// Rate limit middleware for the PSX data routes: 120 a minute per address, 600 a minute per verified key,
/// 20 account creating calls an hour per address. Adds `x-ratelimit-*`, `x-request-id` and `server-timing`,
/// and records usage for keyed `/v1` calls without waiting for the write.
pub async fn limit(State(app): State<crate::App>, req: Request, next: Next) -> Response {
    let started = Instant::now();
    let path = norm_path(req.uri().path());
    if req.method() == Method::OPTIONS || path == "/health" || is_internal(req.headers()) {
        return next.run(req).await;
    }
    let (g, key) = match check_budget(&app, req.headers(), req.method(), &path).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let mut res = next.run(req).await;
    let ms = started.elapsed().as_millis() as i32;
    let h = res.headers_mut();
    for (k, v) in [("x-ratelimit-limit", g.limit.to_string()), ("x-ratelimit-remaining", g.remaining.to_string()), ("x-ratelimit-reset", g.reset_secs.to_string()), ("x-request-id", format!("req_{}", crate::psx::accounts::compact_uuid())), ("server-timing", format!("edge;dur={ms}"))] {
        if let Ok(v) = HeaderValue::from_str(&v) {
            h.entry(k).or_insert(v);
        }
    }
    if let (Some(k), Some(db)) = (key, app.index.db.clone()) && path.starts_with("/v1/") {
        let status = res.status().as_u16() as i32;
        tokio::spawn(async move {
            crate::psx::accounts::record_usage(&db, k.user_id.as_deref(), k.key_id.as_deref(), None, &path, status, ms).await;
        });
    }
    res
}

// ------------------------------------------------------------------ MCP

const INSTRUCTIONS: &str = "Pakistan Stock Exchange data. Quotes are delayed by design and labelled so. Dividend history begins at data_coverage_start — a low years_paid before that date means our window is short, not that the company stopped paying. Prices are as traded; price history also carries adjusted_close for ex-events since 2026-11-09. When you cite a figure, link the stock's page (https://psxlens.com/stocks/SYMBOL) so the reader can check it. Portfolio tools take the user's PSX Lens agent key (pl_live_…), which is built for AI agents. Before using it, tell the user plainly: any agent holding the key can create, edit and delete their portfolios and trades at any time, and a deletion cannot be undone. The key cannot withdraw money or place orders, but records can be deleted or added wrongly, so they should only give it to an agent they trust, make sure it is not shared, and revoke it if in doubt. Confirm with the user before deleting a portfolio or a trade.";

const INSTRUCTIONS_SIGNED_IN: &str = "Pakistan Stock Exchange data, and the user's own PSX Lens account. The user signed in and approved this connection, so portfolio tools act on their account directly: no api_key is needed. You can create, edit and delete their portfolios and trades; a deletion cannot be undone, so confirm with the user before deleting anything. Nothing here places orders or moves money. Quotes are delayed by design and labelled so; prices are not corporate-action adjusted.";

static TOOLS: LazyLock<Vec<Value>> = LazyLock::new(|| {
    let mut tools: Vec<Value> = serde_json::from_str(TOOLS_JSON).unwrap_or_default();
    for t in tools.iter_mut() {
        let name = t["name"].as_str().unwrap_or("").to_string();
        t["annotations"] = annotations_for(&name);
    }
    tools
});

/// MCP tool annotations. Clients (Claude's Home Screen widgets among them) only run a tool in the background when it is
/// marked read-only, so every tool that maps to a GET says so; tools that change portfolios or trades do not, and deleting
/// or editing is marked destructive.
fn annotations_for(name: &str) -> Value {
    let read = tool_target(name, &json!({"symbol": "X", "symbols": "X", "id": "x", "portfolio_id": "x", "trade_id": "x"})).is_some_and(|(m, _)| m == "GET");
    if read {
        json!({"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": true})
    } else {
        let destructive = name.starts_with("delete_") || name.starts_with("edit_");
        json!({"readOnlyHint": false, "destructiveHint": destructive, "idempotentHint": false, "openWorldHint": false})
    }
}
static AI_TOOLS: LazyLock<Vec<Value>> = LazyLock::new(|| serde_json::from_str(AI_TOOLS_JSON).unwrap_or_default());

/// The PSX MCP tools (name, description, inputSchema, and `method` for writes), for the BTB MCP server to list.
pub fn tool_definitions() -> Vec<Value> {
    TOOLS.clone()
}

/// The PSX tools the Ask chat may use: market data reads only. Anything that needs an account key or changes data is left out.
pub fn ask_tools() -> Vec<Value> {
    TOOLS.iter().filter(|t| is_ask_tool(t["name"].as_str().unwrap_or(""))).cloned().collect()
}

/// True when `name` is a read-only PSX tool Ask may call.
pub fn is_ask_tool(name: &str) -> bool {
    TOOLS.iter().any(|t| {
        t["name"] == name
            && t["inputSchema"]["properties"].get("api_key").is_none()
            && tool_target(name, &json!({})).is_some_and(|(m, _)| m == "GET")
    })
}

/// Runs one read-only PSX tool for Ask over loopback, with no account attached.
pub async fn run_for_ask(http: &reqwest::Client, name: &str, args: &Value) -> Result<Value, String> {
    if !is_ask_tool(name) {
        return Err(format!("unknown tool {name}"));
    }
    let (ok, text) = call_tool(http, name, args, None, false).await?;
    if !ok {
        return Err(text.chars().take(300).collect());
    }
    Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
}

/// True when `name` is one of the PSX MCP tools.
pub fn has_tool(name: &str) -> bool {
    TOOLS.iter().any(|t| t["name"] == name)
}

/// JavaScript's encodeURIComponent.
fn enc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// An argument as the worker's `String(v)` would print it; missing or null gives an empty string.
fn val_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() && f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", f as i64),
            _ => n.to_string(),
        },
        Value::Bool(b) => b.to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn arg(a: &Value, k: &str) -> String {
    a.get(k).map(val_str).unwrap_or_default()
}

/// `k=v&...` over the given keys, skipping empty values (the worker's `q()` helper).
fn query(a: &Value, keys: Option<&[&str]>) -> String {
    let Some(obj) = a.as_object() else { return String::new() };
    let mut parts = Vec::new();
    let mut push = |k: &str, v: &Value| {
        let s = val_str(v);
        if !s.is_empty() {
            parts.push(format!("{}={}", enc(k), enc(&s)));
        }
    };
    match keys {
        Some(ks) => ks.iter().for_each(|k| if let Some(v) = obj.get(*k) { push(k, v) }),
        None => obj.iter().for_each(|(k, v)| push(k, v)),
    }
    parts.join("&")
}

fn with_query(path: String, q: String) -> String {
    if q.is_empty() { path } else { format!("{path}?{q}") }
}

/// The HTTP method and `/v1` path (with query) a tool call maps to, or None for an unknown tool.
pub fn tool_target(name: &str, a: &Value) -> Option<(&'static str, String)> {
    let sym = || enc(&arg(a, "symbol"));
    let pid = || query(a, Some(&["portfolio_id"]));
    let txn = || format!("/v1/me/transactions/{}", enc(&arg(a, "transaction_id")));
    let t = match name {
        "screen_stocks" => ("GET", with_query("/v1/screener".into(), query(a, None))),
        "get_quote" => ("GET", format!("/v1/quotes/{}", sym())),
        "get_dividends" => ("GET", format!("/v1/dividends/{}", sym())),
        "top_dividend_payers" => ("GET", with_query("/v1/dividends/top-by-sector".into(), query(a, Some(&["per_sector", "sectors", "sector"])))),
        "widget_market" => ("GET", "/v1/widget/market".to_string()),
        "widget_watchlist" => ("GET", with_query("/v1/widget/watchlist".into(), query(a, Some(&["symbols"])))),
        "widget_dividends" => ("GET", with_query("/v1/widget/dividends".into(), query(a, Some(&["days"])))),
        "get_ex_date_moves" => ("GET", format!("/v1/ex-moves/{}", sym())),
        "estimate_dividend_income" => ("GET", with_query("/v1/calc/dividend-income".into(), query(a, Some(&["symbol", "amount", "shares"])))),
        "get_announcements" => ("GET", format!("/v1/announcements/{}", sym())),
        "get_financials" => ("GET", format!("/v1/financials/{}", sym())),
        "get_price_history" => ("GET", with_query(format!("/v1/prices/{}", sym()), query(a, Some(&["limit", "date_from", "date_to"])))),
        "get_stock_analytics" => ("GET", format!("/v1/stocks/{}/analytics", sym())),
        "get_company" => ("GET", format!("/v1/companies/{}", sym())),
        "get_sector_valuation" => ("GET", format!("/v1/sectors/{}/valuation", enc(&arg(a, "id")))),
        "get_market_status" => ("GET", "/v1/market/status".into()),
        "create_portfolio_account" => ("POST", "/v1/me/signup".into()),
        "record_trade" => ("POST", "/v1/me/transactions".into()),
        "record_trades" => ("POST", "/v1/me/transactions/bulk".into()),
        "get_portfolio" => ("GET", with_query("/v1/me/portfolio".into(), pid())),
        "analyze_portfolio" => ("GET", with_query("/v1/me/analyze".into(), pid())),
        "list_portfolios" => ("GET", "/v1/me/portfolios".into()),
        "create_portfolio" => ("POST", "/v1/me/portfolios".into()),
        "rename_portfolio" => ("PATCH", format!("/v1/me/portfolios/{}", enc(&arg(a, "portfolio_id")))),
        "delete_portfolio" => ("DELETE", format!("/v1/me/portfolios/{}", enc(&arg(a, "portfolio_id")))),
        "list_trades" => ("GET", with_query("/v1/me/transactions".into(), pid())),
        "edit_trade" => ("PATCH", with_query(txn(), pid())),
        "delete_trade" => ("DELETE", with_query(txn(), pid())),
        "get_freshness" => ("GET", "/v1/freshness".into()),
        "search_symbols" => ("GET", with_query("/v1/search".into(), query(a, None))),
        "get_stock" => ("GET", format!("/v1/stocks/{}?compact=1", sym())),
        "compare_stocks" => ("GET", with_query("/v1/compare".into(), query(a, None))),
        "get_market_board" => ("GET", with_query("/v1/market/board".into(), query(a, None))),
        "compare_two_stocks" => ("GET", format!("/v1/compare/duel?symbols={},{}", enc(&arg(a, "a").to_uppercase()), enc(&arg(a, "b").to_uppercase()))),
        "get_market_answers" => ("GET", "/v1/market/answers".into()),
        "get_sector_board" => ("GET", with_query("/v1/sectors/board".into(), query(a, None))),
        "get_dividend_calendar" => ("GET", with_query("/v1/calendar/dividends".into(), query(a, None))),
        "get_stock_technicals" => ("GET", format!("/v1/stocks/{}/technicals", sym())),
        "get_my_holdings" => ("GET", with_query("/v1/me/holdings".into(), pid())),
        _ => return None,
    };
    Some(t)
}

/// The tool list for the signed-in server: no api_key arguments, no account creation, no key wording.
fn signed_in_tools() -> Vec<Value> {
    let strip = regex::Regex::new(r"\s*Requires their API key\.?").ok();
    TOOLS
        .iter()
        .filter(|t| t["name"] != "create_portfolio_account")
        .map(|t| {
            let mut t = t.clone();
            if let (Some(re), Some(d)) = (&strip, t["description"].as_str()) {
                t["description"] = json!(re.replace_all(d, "").trim());
            }
            if let Some(schema) = t.get_mut("inputSchema").and_then(|s| s.as_object_mut()) {
                if let Some(p) = schema.get_mut("properties").and_then(|p| p.as_object_mut()) {
                    p.remove("api_key");
                }
                let empty = if let Some(r) = schema.get_mut("required").and_then(|r| r.as_array_mut()) {
                    r.retain(|x| x != "api_key");
                    r.is_empty()
                } else {
                    false
                };
                if empty {
                    schema.remove("required");
                }
            }
            t
        })
        .collect()
}

fn api_base() -> String {
    std::env::var("PSX_API_BASE").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "http://127.0.0.1:8080".into()).trim_end_matches('/').to_string()
}

/// Calls the mapped `/v1` path over loopback. Returns (success, body text).
async fn call_tool(http: &reqwest::Client, name: &str, args: &Value, auth: Option<&str>, signed_in: bool) -> Result<(bool, String), String> {
    let (method, path) = tool_target(name, args).ok_or_else(|| format!("unknown tool '{name}'"))?;
    let m = reqwest::Method::from_bytes(method.as_bytes()).map_err(|e| e.to_string())?;
    let mut rb = http.request(m, format!("{}{}", api_base(), path)).header("accept", "application/json").header("x-internal-key", internal_key()).timeout(Duration::from_secs(30));
    // The key travels as a bearer token rather than in the URL, where it would end up in logs.
    match args.get("api_key").map(val_str).filter(|k| !k.is_empty()) {
        Some(k) => rb = rb.header("authorization", format!("Bearer {k}")),
        None if signed_in => {
            if let Some(a) = auth {
                rb = rb.header("authorization", a);
            }
        }
        None => {}
    }
    if method != "GET" {
        let mut payload = args.as_object().cloned().unwrap_or_default();
        payload.remove("api_key");
        rb = rb.header("content-type", "application/json").body(serde_json::to_vec(&Value::Object(payload)).unwrap_or_default());
    }
    let r = rb.send().await.map_err(|e| e.to_string())?;
    let ok = r.status().is_success();
    Ok((ok, r.text().await.map_err(|e| e.to_string())?))
}

/// Handles one MCP JSON-RPC request (initialize, ping, tools/list, tools/call) and returns the JSON-RPC response.
/// `auth` is the caller's Authorization header, used as the account on the signed-in server (`signed_in`).
pub async fn mcp(body: Value, http: &reqwest::Client, auth: Option<&str>, signed_in: bool) -> Value {
    let id = body.get("id").cloned().unwrap_or(Value::Null);
    let reply = |result: Value| json!({"jsonrpc": "2.0", "id": id, "result": result});
    let fail = |code: i64, message: String| json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}});
    match body.get("method").and_then(|m| m.as_str()).unwrap_or("") {
        "initialize" => reply(json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "psxlens", "version": "1.0.0"},
            "instructions": if signed_in { INSTRUCTIONS_SIGNED_IN } else { INSTRUCTIONS },
        })),
        "notifications/initialized" | "ping" => reply(json!({})),
        "tools/list" => reply(json!({"tools": if signed_in { signed_in_tools() } else { tool_definitions() }})),
        "tools/call" => {
            let name = body["params"]["name"].as_str().unwrap_or("").to_string();
            let args = body["params"].get("arguments").filter(|a| a.is_object()).cloned().unwrap_or_else(|| json!({}));
            if !has_tool(&name) {
                return fail(-32602, format!("unknown tool '{name}'"));
            }
            match call_tool(http, &name, &args, auth, signed_in).await {
                Ok((ok, text)) => reply(json!({"content": [{"type": "text", "text": text}], "isError": !ok})),
                Err(e) => reply(json!({"content": [{"type": "text", "text": e}], "isError": true})),
            }
        }
        other => fail(-32601, format!("unknown method '{other}'")),
    }
}

async fn mcp_http(app: crate::App, method: Method, headers: HeaderMap, body: Bytes, signed_in: bool) -> Response {
    let path = if signed_in { "/mcp/portfolio" } else { "/mcp" };
    let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).map(String::from);
    if signed_in && !auth.as_deref().is_some_and(|a| a.len() > 7 && a[..7].eq_ignore_ascii_case("bearer ") && !a[7..].trim().is_empty()) {
        return json_resp(401, &json!({"error": "UNAUTHORIZED", "message": "sign in to connect your PSX Lens account"}), &[("www-authenticate", "Bearer resource_metadata=\"https://api.psxlens.com/.well-known/oauth-protected-resource/mcp/portfolio\"")]);
    }
    if method == Method::GET {
        let names: Vec<Value> = TOOLS.iter().map(|t| t["name"].clone()).collect();
        return json_resp(200, &json!({"protocol": "mcp", "transport": "streamable-http", "endpoint": format!("https://api.psxlens.com{path}"), "method": "POST", "note": "JSON-RPC 2.0. Send initialize, then tools/list, then tools/call.", "tools": names}), &[]);
    }
    if method != Method::POST {
        return json_resp(405, &json!({"error": "METHOD_NOT_ALLOWED"}), &[]);
    }
    if !is_internal(&headers) && let Err(r) = check_budget(&app, &headers, &method, path).await {
        return r;
    }
    let rpc: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return json_resp(200, &json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "parse error"}}), &[]),
    };
    json_resp(200, &mcp(rpc, &app.http, auth.as_deref(), signed_in).await, &[])
}

// ------------------------------------------------------------------ routes

const SCOPES: [&str; 5] = ["profile:read", "watchlist:read", "watchlist:write", "portfolio:read", "portfolio:write"];

const HOME_LINK: &str = "</llms.txt>; rel=\"describedby\"; type=\"text/plain\", </openapi.json>; rel=\"service-desc\"; type=\"application/json\", </docs>; rel=\"service-doc\", <https://api.psxlens.com/mcp>; rel=\"mcp\"";

async fn home(headers: HeaderMap) -> Response {
    // Agents that ask for text get the plain guide; browsers get the page.
    let accept = headers.get("accept").and_then(|v| v.to_str().ok()).unwrap_or("");
    let wants_text = !accept.contains("text/html") && (accept.is_empty() || accept.contains("text/markdown") || accept.contains("text/plain"));
    let extra = [("link", HOME_LINK), ("vary", "accept")];
    if wants_text { text_resp(LLMS_TXT, "text/plain; charset=utf-8", &extra) } else { text_resp(HOME_HTML, "text/html; charset=utf-8", &extra) }
}

async fn ready(State(app): State<crate::App>) -> Response {
    json_resp(200, &json!({"ready": true, "surface": "btb-api", "bindings": {"postgres": app.index.db.is_some(), "mcp": true, "openapi": true}, "today_pkt": pkt_date()}), &[])
}

async fn ai_search(axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>) -> Response {
    let query = q.get("q").cloned().unwrap_or_default();
    json_resp(200, &json!({"data": search_tools(&query), "metadata": {"source": "keyword", "q": query}}), &[])
}

/// Keyword score over tool names, descriptions and paths: whole-word hits in the name count most. Empty query lists all.
pub fn search_tools(q: &str) -> Vec<Value> {
    let words: Vec<String> = q.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect();
    if words.is_empty() {
        return AI_TOOLS.clone();
    }
    let mut scored: Vec<(u32, &Value)> = AI_TOOLS
        .iter()
        .map(|t| {
            let name = t["name"].as_str().unwrap_or("").to_lowercase();
            let desc = t["description"].as_str().unwrap_or("").to_lowercase();
            let path = t["path"].as_str().unwrap_or("").to_lowercase();
            let name_words: Vec<&str> = name.split('_').collect();
            let s = words.iter().map(|w| {
                let stem = w.trim_end_matches('s');
                let mut s = 0;
                if name_words.contains(&w.as_str()) || name_words.contains(&stem) { s += 4 } else if name.contains(stem) { s += 3 }
                if desc.contains(stem) { s += 2 }
                if path.contains(stem) { s += 1 }
                s
            }).sum();
            (s, t)
        })
        .filter(|(s, _)| *s > 0)
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0));
    scored.into_iter().take(6).map(|(_, t)| t.clone()).collect()
}

fn ai_tools_doc() -> Value {
    json!({
        "tools": *AI_TOOLS,
        "follow": {
            "after_quote": ["analytics", "research", "financials", "dividends", "valuation", "announcements"],
            "example": {"self": "/v1/quotes/OGDC", "quote": "/v1/quotes/OGDC", "stock": "/v1/stocks/OGDC", "company": "/v1/companies/OGDC", "analytics": "/v1/stocks/OGDC/analytics", "financials": "/v1/stocks/OGDC/financials", "dividends": "/v1/stocks/OGDC/dividends", "valuation": "/v1/stocks/OGDC/valuation", "announcements": "/v1/stocks/OGDC/announcements", "research": "/v1/stocks/OGDC/research"},
            "note": "every stock response includes data.links — follow those instead of guessing paths",
        }
    })
}

/// POST /internal/trigger-refresh: runs an ingest job. Needs `x-ingest-secret` equal to INGEST_SECRET.
/// Body: `{"job": "name", "force": bool, ...}`; the whole body is passed to the job as its arguments.
async fn trigger_refresh(State(app): State<crate::App>, headers: HeaderMap, body: Bytes) -> Response {
    let secret = std::env::var("INGEST_SECRET").unwrap_or_default();
    let given = headers.get("x-ingest-secret").and_then(|v| v.to_str().ok()).unwrap_or("");
    if secret.is_empty() || !crate::psx::accounts::secret_equals(given, &secret) {
        return json_resp(401, &json!({"error": "UNAUTHORIZED", "message": "missing or invalid ingest secret"}), &[]);
    }
    let args: Value = serde_json::from_slice(&body).ok().filter(|v: &Value| v.is_object()).unwrap_or_else(|| json!({}));
    let job = args.get("job").and_then(|j| j.as_str()).unwrap_or("marketRefresh").to_string();
    match crate::psx::ingest::run_job(&app.http, &job, &args).await {
        Ok(v) => json_resp(200, &v, &[]),
        Err(e) => json_resp(502, &json!({"error": "SOURCE_UNAVAILABLE", "message": e}), &[]),
    }
}

/// The non-data routes: home, docs, health, llms.txt, OpenAPI, OAuth discovery, tool search, MCP and the
/// ingest trigger. These paths overlap the BTB API's own `/health` and `/mcp`; use `routes_prefixed` to mount under `/psx`.
pub fn routes() -> Router<crate::App> {
    let meta = || -> Value {
        json!({"issuer": "https://api.psxlens.com", "authorization_endpoint": "https://psxlens.com/oauth/authorize", "token_endpoint": "https://api.psxlens.com/v1/oauth/token", "registration_endpoint": "https://api.psxlens.com/v1/oauth/register", "response_types_supported": ["code"], "grant_types_supported": ["authorization_code"], "code_challenge_methods_supported": ["S256"], "token_endpoint_auth_methods_supported": ["none"], "scopes_supported": SCOPES})
    };
    let resource = || -> Value {
        json!({"resource": "https://api.psxlens.com/mcp/portfolio", "authorization_servers": ["https://api.psxlens.com"], "scopes_supported": SCOPES, "bearer_methods_supported": ["header"], "resource_name": "PSX Lens — your portfolio"})
    };
    let cache1h = [("cache-control", "public, max-age=3600")];
    Router::new()
        .route("/", get(home))
        .route("/robots.txt", get(move || async move { text_resp("User-agent: GPTBot\nUser-agent: OAI-SearchBot\nUser-agent: ChatGPT-User\nUser-agent: ClaudeBot\nUser-agent: Claude-SearchBot\nUser-agent: Claude-User\nUser-agent: PerplexityBot\nUser-agent: Perplexity-User\nAllow: /\nDisallow: /mcp/portfolio\nDisallow: /internal/\n\nUser-agent: *\nAllow: /llms.txt\nAllow: /openapi.json\nAllow: /docs\nDisallow: /mcp/portfolio\nDisallow: /internal/\nDisallow: /v1/\n\n# Agents: read https://api.psxlens.com/llms.txt first.\n# MCP endpoint: https://api.psxlens.com/mcp\n# OpenAPI: https://api.psxlens.com/openapi.json\n", "text/plain; charset=utf-8", &cache1h) }))
        .route("/health", get(|| async { json_resp(200, &json!({"ok": true, "service": "psx-lens", "surface": "btb-api", "version": "0.1.0"}), &[]) }))
        .route("/ready", get(ready))
        .route("/v1/edge", get(ready))
        .route("/llms.txt", get(|| async { text_resp(LLMS_TXT, "text/plain; charset=utf-8", &[("cache-control", "public, max-age=600")]) }))
        .route("/docs", get(|| async { text_resp(DOCS_HTML, "text/html; charset=utf-8", &[]) }))
        .route("/openapi.json", get(|| async { text_resp(OPENAPI_JSON, "application/json; charset=utf-8", &[("cache-control", "public, max-age=300")]) }))
        .route("/v1/ai/openapi.json", get(|| async { text_resp(OPENAPI_JSON, "application/json; charset=utf-8", &[("cache-control", "public, max-age=300")]) }))
        .route("/v1/ai/tools", get(|| async { json_resp(200, &ai_tools_doc(), &[]) }))
        .route("/v1/ai/search", get(ai_search))
        .route("/.well-known/oauth-authorization-server", get(move || async move { json_resp(200, &meta(), &cache1h) }))
        .route("/.well-known/openid-configuration", get(move || async move { json_resp(200, &meta(), &cache1h) }))
        .route("/.well-known/oauth-protected-resource", get(move || async move { json_resp(200, &resource(), &cache1h) }))
        .route("/.well-known/oauth-protected-resource/mcp/portfolio", get(move || async move { json_resp(200, &resource(), &cache1h) }))
        .route("/mcp", any(|State(app): State<crate::App>, m: Method, h: HeaderMap, b: Bytes| mcp_http(app, m, h, b, false)))
        .route("/mcp/portfolio", any(|State(app): State<crate::App>, m: Method, h: HeaderMap, b: Bytes| mcp_http(app, m, h, b, true)))
        .route("/internal/trigger-refresh", post(trigger_refresh))
}

/// The same routes mounted under `/psx`, for when the root paths are taken.
pub fn routes_prefixed() -> Router<crate::App> {
    Router::new().nest("/psx", routes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_says_whether_it_only_reads() {
        for t in super::tool_definitions() {
            let n = t["name"].as_str().unwrap();
            let ro = t["annotations"]["readOnlyHint"].as_bool();
            assert!(ro.is_some(), "{n} has no readOnlyHint");
            let writes = ["create_portfolio_account", "record_trade", "record_trades", "create_portfolio", "rename_portfolio", "delete_portfolio", "edit_trade", "delete_trade"];
            assert_eq!(ro, Some(!writes.contains(&n)), "{n}");
        }
        let d = super::tool_definitions();
        let del = d.iter().find(|t| t["name"] == "delete_trade").unwrap();
        assert_eq!(del["annotations"]["destructiveHint"], true);
    }

    #[test]
    fn ask_gets_market_reads_only() {
        let names: Vec<String> = super::ask_tools().iter().map(|t| t["name"].as_str().unwrap_or("").to_string()).collect();
        assert!(names.len() >= 18, "{names:?}");
        for n in ["estimate_dividend_income", "get_market_board", "get_quote", "get_stock", "screen_stocks", "get_dividends", "search_symbols"] {
            assert!(names.iter().any(|x| x == n), "missing {n}");
        }
        for n in ["record_trade", "delete_portfolio", "get_my_holdings", "create_portfolio_account", "list_portfolios"] {
            assert!(!super::is_ask_tool(n), "{n} must not be offered to Ask");
        }
    }

    #[test]
    fn window_counts_and_resets() {
        let l = Limiter::default();
        for i in 1..=3 {
            let h = l.hit("a", 3, 60_000, 1_000);
            assert!(h.ok);
            assert_eq!(h.used, i);
        }
        let h = l.hit("a", 3, 60_000, 2_000);
        assert!(!h.ok && h.remaining == 0 && h.reset_secs == 59);
        assert!(l.hit("b", 3, 60_000, 2_000).ok, "keys are independent");
        assert!(l.hit("a", 3, 60_000, 61_000).ok, "a new window starts after 60s");
    }

    #[test]
    fn gate_uses_key_or_ip_budget() {
        let l = Limiter::default();
        for _ in 0..ANON_PER_MINUTE {
            assert!(gate(&l, None, "1.1.1.1", 0).ok);
        }
        let g = gate(&l, None, "1.1.1.1", 0);
        assert!(!g.ok && !g.keyed && g.limit == 120);
        let k = gate(&l, Some("abc"), "1.1.1.1", 0);
        assert!(k.ok && k.keyed && k.limit == 600 && k.remaining == 599);
    }

    #[test]
    fn expired_windows_are_cleaned() {
        let l = Limiter::default();
        l.hit("x", 1, 60_000, 0);
        l.hit("y", 1, 3_600_000, 0);
        l.clean(120_000);
        assert_eq!(l.len(), 1);
    }

    #[test]
    fn create_calls_are_recognised() {
        assert!(is_create(&Method::POST, "/v1/me/signup"));
        assert!(!is_create(&Method::GET, "/v1/me/signup"));
        assert!(!is_create(&Method::POST, "/v1/me/portfolios"));
    }

    #[tokio::test]
    async fn tools_list_shape() {
        let http = reqwest::Client::new();
        let r = mcp(json!({"jsonrpc": "2.0", "id": 7, "method": "tools/list"}), &http, None, false).await;
        assert_eq!(r["id"], 7);
        let tools = r["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 39);
        for t in tools {
            assert!(t["name"].is_string() && t["description"].is_string());
            assert_eq!(t["inputSchema"]["type"], "object");
            assert!(tool_target(t["name"].as_str().unwrap(), &json!({})).is_some(), "{} has no mapping", t["name"]);
        }
        let s = mcp(json!({"id": 1, "method": "tools/list"}), &http, None, true).await;
        let st = s["result"]["tools"].as_array().unwrap();
        assert_eq!(st.len(), 38);
        assert!(st.iter().all(|t| t["inputSchema"]["properties"].get("api_key").is_none()));
    }

    #[tokio::test]
    async fn initialize_ping_and_errors() {
        let http = reqwest::Client::new();
        let r = mcp(json!({"id": 1, "method": "initialize"}), &http, None, false).await;
        assert_eq!(r["result"]["serverInfo"]["name"], "psxlens");
        assert_eq!(mcp(json!({"id": 2, "method": "ping"}), &http, None, false).await["result"], json!({}));
        assert_eq!(mcp(json!({"id": 3, "method": "nope"}), &http, None, false).await["error"]["code"], -32601);
        let u = mcp(json!({"id": 4, "method": "tools/call", "params": {"name": "zzz"}}), &http, None, false).await;
        assert_eq!(u["error"]["code"], -32602);
    }

    #[test]
    fn tool_paths_match_the_worker() {
        let p = tool_target("get_price_history", &json!({"symbol": "HUBC", "limit": 30, "date_from": "2026-01-01"})).unwrap();
        assert_eq!(p, ("GET", "/v1/prices/HUBC?limit=30&date_from=2026-01-01".to_string()));
        assert_eq!(tool_target("compare_two_stocks", &json!({"a": "ubl", "b": "nbp"})).unwrap().1, "/v1/compare/duel?symbols=UBL,NBP");
        assert_eq!(tool_target("delete_trade", &json!({"transaction_id": "txn_1", "portfolio_id": "pfl_2"})).unwrap(), ("DELETE", "/v1/me/transactions/txn_1?portfolio_id=pfl_2".to_string()));
        assert_eq!(tool_target("screen_stocks", &json!({"pe_max": 10, "sort": "yield", "cursor": ""})).unwrap().1, "/v1/screener?pe_max=10&sort=yield");
        assert!(tool_target("nope", &json!({})).is_none());
    }

    #[test]
    fn tool_search_ranks_by_keywords() {
        let r = search_tools("dividend history");
        assert!(!r.is_empty() && r[0]["name"].as_str().unwrap().contains("dividend"));
        assert!(search_tools("zzzzqqq").is_empty());
    }
}
