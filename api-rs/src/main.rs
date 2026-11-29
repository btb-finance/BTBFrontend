//! BTB Finance API for agents, in Rust, built to run long-lived on Flux with its data warm in memory.
//!
//! Moved here so far (src/tools.rs): the pool tools (top_pools, search_pools, chain_summary, pool_details, compare_pools,
//! best_pools_for, estimate_lp_earnings, lp_plan, add_liquidity_link) and token_safety. Every other tool and REST path is
//! forwarded to the TypeScript connector (UPSTREAM_URL, default https://btb.finance), so this server always offers
//! the whole API while parts move over one at a time. It holds no secrets.
//!
//!   POST /api/mcp (or /mcp)  MCP (Streamable HTTP, JSON responses)
//!   GET  /api/v1/...         REST, same paths and answers as https://btb.finance/api/v1
//!   GET  /health

mod builders;
mod extra;
mod indexers;
mod overview;
mod solana;
mod portfolio;
mod btb;
mod keys;
mod rpcpool;
mod poolsync;
mod positions;
mod tokens;
mod launchpads;
mod pumpmeta;
mod lite;
mod pools;
mod rates;
mod registry;
mod snapshot;
mod store;
mod signlink;
mod slips;
mod swap;
mod tools;
mod txstatus;
mod yields;

use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
use serde_json::{json, Map, Value};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::sync::RwLock;

const INSTRUCTIONS: &str = "BTB Finance: live liquidity pools across Base, Ethereum, BNB Chain, Robinhood Chain and more, with a risk grade (A best .. E worst) per pool, token tools, wallet reads, a registry of DeFi protocols and unsigned transaction builders. This server never signs. Not financial advice.";

#[derive(Clone)]
struct App {
    snap: snapshot::Shared,
    http: reqwest::Client,
    upstream: String,
    convex: String,
    index: store::Index,
    rates: rates::Feed,
    catalog: txstatus::Catalog,
    /// Steps people signed from btb.finance/sign links: link id → (step, hash, unix time). Kept one day.
    signed: Arc<signlink::Signed>,
    tokens: swap::Catalog,
    /// Anonymous REST calls per IP per minute, counted here instead of in Convex.
    limits: Arc<std::sync::Mutex<HashMap<String, (u64, u32)>>>,
    /// The upstream connector's tools/list, kept for 10 minutes.
    upstream_tools: Arc<RwLock<Option<(std::time::Instant, Vec<Value>)>>>,
}

/// Flux allows 20 environment variables per app and 400 characters per value, so the rest arrive bundled: BTB_ENV_1,
/// BTB_ENV_2, ... joined in order are base64 of gzip-compressed JSON (name → value). Each entry is set unless that
/// name is already set on its own (a direct variable wins).
fn unpack_env_bundle() {
    use base64::Engine;
    use std::io::Read;
    let mut joined = String::new();
    for i in 1..=19 {
        match std::env::var(format!("BTB_ENV_{i}")) {
            Ok(part) => joined.push_str(part.trim()),
            Err(_) => break,
        }
    }
    if joined.is_empty() {
        return;
    }
    let vars = base64::engine::general_purpose::STANDARD.decode(&joined).ok().and_then(|bytes| {
        let mut text = String::new();
        flate2::read::GzDecoder::new(&bytes[..]).read_to_string(&mut text).ok()?;
        serde_json::from_str::<Map<String, Value>>(&text).ok()
    });
    let Some(vars) = vars else {
        eprintln!("BTB_ENV_1..n are set but do not decode (base64 of gzip JSON); ignored");
        return;
    };
    let mut n = 0;
    for (k, v) in vars {
        if std::env::var_os(&k).is_none() && let Some(s) = v.as_str() {
            // Safe: main() calls this before the async runtime starts any threads.
            unsafe { std::env::set_var(&k, s) };
            n += 1;
        }
    }
    eprintln!("BTB_ENV bundle: {n} variables loaded");
}

fn main() {
    // Before the async runtime starts any threads, so setting variables is safe.
    unpack_env_bundle();
    tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("runtime").block_on(run());
}

async fn run() {
    tracing_subscriber::fmt().with_env_filter(std::env::var("RUST_LOG").unwrap_or_else(|_| "info".into())).init();
    let convex = std::env::var("CONVEX_URL").unwrap_or_else(|_| "https://grateful-oyster-780.convex.cloud".into());
    let upstream = std::env::var("UPSTREAM_URL").unwrap_or_else(|_| "https://btb.finance".into());
    let port: u16 = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8080);
    let http = reqwest::Client::builder().user_agent("btb-api/0.1").build().expect("http client");
    rpcpool::start(http.clone());
    let app = App { snap: Arc::new(RwLock::new(None)), http: http.clone(), upstream, convex: convex.clone(), index: store::Index::open().await, rates: rates::Feed::default(), catalog: txstatus::Catalog::default(), tokens: swap::Catalog::default(), signed: Arc::new(std::sync::Mutex::new(HashMap::new())), limits: Arc::new(std::sync::Mutex::new(HashMap::new())), upstream_tools: Arc::new(RwLock::new(None)) };
    // Old minute windows are dropped every few minutes so the table stays small.
    {
        let limits = app.limits.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_mins(5)).await;
                let now = minute_now();
                limits.lock().map(|mut m| m.retain(|_, (w, _)| *w + 1 >= now)).ok();
            }
        });
    }
    snapshot::keep_fresh(app.snap.clone(), http.clone(), convex, Duration::from_mins(5));
    // BTB's own yield index: every lending market, vault and staking token, refreshed in the background.
    {
        let (i, h) = (app.index.clone(), http.clone());
        indexers::every("aave", Duration::from_mins(30), move || { let (i, h) = (i.clone(), h.clone()); async move { indexers::aave(&i, &h).await } });
        let (i, h) = (app.index.clone(), http.clone());
        indexers::every("morpho", Duration::from_mins(30), move || { let (i, h) = (i.clone(), h.clone()); async move { indexers::morpho(&i, &h).await } });
        let (i, h) = (app.index.clone(), http.clone());
        indexers::every("llama", Duration::from_hours(1), move || { let (i, h) = (i.clone(), h.clone()); async move { indexers::llama(&i, &h).await } });
        // The Discover pool pipeline moving off Convex, in shadow (src/poolsync.rs): built hourly, compared, not served.
        let (h, cv) = (http.clone(), app.convex.clone());
        indexers::every("poolsync", Duration::from_hours(6), move || { let (h, cv) = (h.clone(), cv.clone()); async move { poolsync::refresh(&h, &cv).await } });
    }

    let router = rest_routes(Router::new())
        .route("/health", get(health))
        .route("/api/v1/pools/shadow", get(pools_shadow))
        .route("/api/v1/pools/built", get(pools_built))
        .route("/", get(front_page))
        .route("/w", get(wallet_home))
        .route("/w/{wallet}", get(wallet_slip))
        .route("/s", get(|| async { html(StatusCode::OK, slips::action_redirect(), "public, max-age=3600") }))
        .route("/s/{token}", get(action_slip))
        .route("/launch", get(|Query(q): Query<HashMap<String, String>>| async move { html(StatusCode::OK, slips::launch(None, &q), "public, max-age=300") }))
        .route("/launch/build", get(launch_build))
        .route("/p/{chain}/{pool}", get(pool_slip))
        .route("/p/{chain}/{pool}/add", get(pool_add))
        .route("/api/mcp", post(mcp).get(mcp_get))
        // The old btb-mcp image answered at /mcp too; existing client URLs keep working.
        .route("/mcp", post(mcp).get(mcp_get))
        .route("/api/v1/sign-status", post(sign_report))
        .route("/api/v1/sign-status/{id}", get(sign_read))
        .route("/api/v1/solana/pump/meta/{id}", get(pump_meta))
        .route("/api/v1/solana/pump/img/{id}", get(pump_img))
        .fallback(forward_rest)
        .layer(tower_http::cors::CorsLayer::permissive())
        .with_state(app);
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await.expect("bind");
    tracing::info!(port, "btb-api listening");
    axum::serve(listener, router).await.expect("serve");
}

// ---- JSON as the TypeScript server writes it (JSON.stringify(value, null, 1)) ----

fn pretty(v: &Value) -> String {
    let mut out = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b" ");
    let mut ser = serde_json::Serializer::with_formatter(&mut out, fmt);
    serde::Serialize::serialize(v, &mut ser).expect("json");
    String::from_utf8(out).expect("utf8")
}

fn json_response(status: StatusCode, v: &Value) -> Response {
    (status, [("content-type", "application/json; charset=utf-8"), ("cache-control", "no-store")], pretty(v)).into_response()
}

fn rest_error(status: StatusCode, code: &str, message: &str) -> Response {
    json_response(status, &json!({ "error": { "code": code, "message": message } }))
}

async fn snapshot_now(app: &App) -> Option<Arc<snapshot::Snapshot>> {
    app.snap.read().await.clone()
}

/// The Rust pool pipeline (shadow) against the live Convex snapshot.
async fn pools_shadow(State(app): State<App>) -> Response {
    let snap = app.snap.read().await.clone();
    let live = snap.as_ref().map(|s| s.pools.as_slice()).unwrap_or(&[]);
    let sources: HashMap<String, String> = live.iter().map(|p| (p.id.to_lowercase(), p.source.clone().unwrap_or_else(|| "?".into()))).collect();
    json_response(StatusCode::OK, &poolsync::compare(live, &sources))
}

fn html(status: StatusCode, body: String, cache: &'static str) -> Response {
    (status, [("content-type", "text/html; charset=utf-8"), ("cache-control", cache)], body).into_response()
}

async fn pool_page(app: &App, chain: &str, pool: &str, error: Option<&str>, form: &HashMap<String, String>) -> Response {
    let Some(snap) = snapshot_now(app).await else {
        return html(StatusCode::SERVICE_UNAVAILABLE, slips::action_error("Starting up.", "Pool data is still loading. Try again in a few seconds."), "no-store");
    };
    let ctx = tools::Ctx { snap: &snap, http: &app.http, convex: &app.convex, index: &app.index, rates: &app.rates, catalog: &app.catalog, tokens: &app.tokens, signed: &app.signed };
    let mut a = Map::new();
    a.insert("chain".into(), json!(chain));
    a.insert("pool".into(), json!(pool));
    match tools::call("pool_details", &a, &ctx).await {
        Ok(d) => html(if error.is_some() { StatusCode::BAD_REQUEST } else { StatusCode::OK }, slips::pool(chain, pool, &d, error, form), if error.is_some() { "no-store" } else { "public, max-age=120" }),
        Err(e) => html(StatusCode::NOT_FOUND, slips::action_error("Pool not found.", &e.0), "no-store"),
    }
}

/// `/launch/build?...`: builds the launch and goes to its action slip.
async fn launch_build(State(app): State<App>, Query(q): Query<HashMap<String, String>>) -> Response {
    let again = |e: &str| html(StatusCode::BAD_REQUEST, slips::launch(Some(e), &q), "no-store");
    let Some(snap) = snapshot_now(&app).await else { return again("Starting up. Try again in a few seconds.") };
    let ctx = tools::Ctx { snap: &snap, http: &app.http, convex: &app.convex, index: &app.index, rates: &app.rates, catalog: &app.catalog, tokens: &app.tokens, signed: &app.signed };
    let pad = q.get("launchpad").map(String::as_str).unwrap_or("clanker");
    let mut a = Map::new();
    for k in ["wallet", "name", "symbol", "description", "imageUrl"] {
        if let Some(v) = q.get(k).map(|v| v.trim()).filter(|v| !v.is_empty()) {
            a.insert(k.into(), json!(if k == "symbol" { v.trim_start_matches('$').to_string() } else { v.to_string() }));
        }
    }
    let tool = if pad == "pump" { "build_pump_launch" } else {
        a.insert("launchpad".into(), json!(pad));
        "build_token_launch"
    };
    match tools::call(tool, &a, &ctx).await {
        Ok(r) => match r["slipLink"].as_str().and_then(|l| l.split_once("/s/")).map(|(_, t)| format!("/s/{t}")).or_else(|| r["signLink"].as_str().map(String::from)) {
            Some(to) => (StatusCode::SEE_OTHER, [("location", to)]).into_response(),
            None => again("The launch was built but no slip came back (this server has no signing secret)."),
        },
        // Agent wording (field names) is rewritten for the person at the form.
        Err(e) if e.0.contains("cannot host coin metadata") => again("Coin details cannot be stored right now, so the launch cannot be written. Try again later."),
        Err(e) => again(e.0.trim_start_matches("Input validation error: ")),
    }
}

/// `/`: the home slip.
async fn front_page(State(app): State<App>) -> Response {
    let pools = match snapshot_now(&app).await {
        Some(snap) => {
            let ctx = tools::Ctx { snap: &snap, http: &app.http, convex: &app.convex, index: &app.index, rates: &app.rates, catalog: &app.catalog, tokens: &app.tokens, signed: &app.signed };
            let mut a = Map::new();
            a.insert("sortBy".into(), json!("fees"));
            a.insert("maxRisk".into(), json!("C"));
            a.insert("minTvlUsd".into(), json!(1_000_000));
            a.insert("limit".into(), json!(8));
            tools::call("top_pools", &a, &ctx).await.ok().and_then(|v| v["pools"].as_array().cloned()).unwrap_or_default()
        }
        None => vec![],
    };
    html(StatusCode::OK, slips::front(&pools), "public, max-age=300")
}

/// `/p/{chain}/{pool}`: a pool slip.
async fn pool_slip(State(app): State<App>, Path((chain, pool)): Path<(String, String)>) -> Response {
    pool_page(&app, &chain, &pool, None, &HashMap::new()).await
}

/// `/p/{chain}/{pool}/add?wallet&token&amount&range`: builds the deposit (build_add_liquidity) and goes to its slip.
async fn pool_add(State(app): State<App>, Path((chain, pool)): Path<(String, String)>, Query(q): Query<HashMap<String, String>>) -> Response {
    let wallet = q.get("wallet").map(|w| w.trim().to_string()).unwrap_or_default();
    let amount = q.get("amount").map(|a| a.trim().replace(',', "")).unwrap_or_default();
    let token = q.get("token").cloned().unwrap_or_default();
    if !(wallet.len() == 42 && wallet.starts_with("0x") && wallet[2..].chars().all(|c| c.is_ascii_hexdigit())) {
        return pool_page(&app, &chain, &pool, Some("Enter the 0x wallet that will sign and own the position."), &q).await;
    }
    if amount.parse::<f64>().map(|x| !(x > 0.0)).unwrap_or(true) {
        return pool_page(&app, &chain, &pool, Some("Enter an amount above zero, like 100 or 0.5."), &q).await;
    }
    let range = match q.get("range").map(String::as_str) { Some("full") => Value::Null, Some(r) => r.parse::<f64>().ok().filter(|x| *x > 0.0 && *x <= 500.0).map(|x| json!(x)).unwrap_or(json!(5)), None => json!(5) };
    let msg = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "build_add_liquidity", "arguments": { "chain": chain, "pool": pool, "wallet": wallet, "token": token, "amount": amount, "rangePct": range } } });
    let answer = match upstream_rpc(&app, &msg).await {
        Ok(v) => v,
        Err(e) => return pool_page(&app, &chain, &pool, Some(&format!("Could not build the deposit right now ({e}). Try again in a moment.")), &q).await,
    };
    let res = &answer["result"];
    let text = res["content"][0]["text"].as_str().unwrap_or("");
    if res["isError"] == true || answer.get("error").is_some() {
        let why = if text.is_empty() { answer["error"]["message"].as_str().unwrap_or("the builder refused").to_string() } else { text.trim_matches('"').to_string() };
        return pool_page(&app, &chain, &pool, Some(&why), &q).await;
    }
    let built: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let Some(link) = built["signLink"].as_str() else {
        return pool_page(&app, &chain, &pool, Some("The deposit was built but no slip came back. Try again in a moment."), &q).await;
    };
    // Links this server can open become its slip; otherwise the btb.finance sign page that made them.
    let to = match (signlink::open(link), link.split_once('#')) {
        (signlink::Opened::Ok(_), Some((_, token))) => format!("/s/{token}"),
        _ => link.to_string(),
    };
    (StatusCode::SEE_OTHER, [("location", to)]).into_response()
}

/// `/s/{plan}.{sig}`: an action slip, read straight from the sealed link (no storage), with what was signed so far.
async fn action_slip(State(app): State<App>, Path(token): Path<String>) -> Response {
    let plan = match signlink::open(&token) {
        signlink::Opened::Ok(p) => p,
        signlink::Opened::Invalid => return html(StatusCode::NOT_FOUND, slips::action_error("Not a BTB slip.", "This link was changed or cut short. Ask whoever sent it for a new one."), "no-store"),
        signlink::Opened::Unavailable => return html(StatusCode::SERVICE_UNAVAILABLE, slips::action_error("Slips are not set up here.", "This server has no signing secret."), "no-store"),
    };
    let mut a = Map::new();
    a.insert("signLink".into(), json!(token));
    let status = signlink::sign_status(&a, &app.http, &app.catalog, &app.signed).await.ok();
    html(StatusCode::OK, slips::action(&token, &plan, status.as_ref()), "no-store")
}

/// `/w`, and `/w?wallet=...` from its form: on to that wallet's slip.
async fn wallet_home(Query(q): Query<HashMap<String, String>>) -> Response {
    match q.get("wallet").map(|w| w.trim()).filter(|w| !w.is_empty()) {
        None => html(StatusCode::OK, slips::home(None), "public, max-age=300"),
        Some(w) => match slips::wallet_key(w) {
            Some(_) => (StatusCode::SEE_OTHER, [("location", format!("/w/{w}"))]).into_response(),
            None => html(StatusCode::BAD_REQUEST, slips::home(Some("That is not a wallet address. Paste a 0x address or a Solana address.")), "no-store"),
        },
    }
}

/// `/w/{wallet}`: the wallet slip, read in the background on first visit (the page refreshes itself meanwhile).
async fn wallet_slip(State(app): State<App>, Path(wallet): Path<String>, h: HeaderMap) -> Response {
    let wallet = wallet.trim().to_string();
    let Some(key) = slips::wallet_key(&wallet) else {
        return html(StatusCode::BAD_REQUEST, slips::home(Some("That is not a wallet address. Paste a 0x address or a Solana address.")), "no-store");
    };
    let host = h.get("host").and_then(|v| v.to_str().ok()).unwrap_or("btbmcp.app.runonflux.io");
    let local = host.starts_with("localhost") || host.starts_with("127.0.0.1");
    let base = format!("{}://{host}", if local { "http" } else { "https" });
    match slips::lookup(&key) {
        slips::Lookup::Ready(Ok(o), at) => html(StatusCode::OK, slips::wallet(&wallet, &o, at, &base), "public, max-age=60"),
        slips::Lookup::Ready(Err(e), _) => html(StatusCode::BAD_GATEWAY, slips::failed(&wallet, &e), "no-store"),
        slips::Lookup::Reading => html(StatusCode::OK, slips::reading(&wallet), "no-store"),
        slips::Lookup::Start => {
            let (app, k, w) = (app.clone(), key.clone(), wallet.clone());
            tokio::spawn(async move {
                let _permit = slips::READS.acquire().await;
                let result = match snapshot_now(&app).await {
                    None => Err("the server is still starting".to_string()),
                    Some(snap) => {
                        let ctx = tools::Ctx { snap: &snap, http: &app.http, convex: &app.convex, index: &app.index, rates: &app.rates, catalog: &app.catalog, tokens: &app.tokens, signed: &app.signed };
                        let mut args = Map::new();
                        args.insert("wallet".into(), json!(w));
                        tools::call("wallet_overview", &args, &ctx).await.map_err(|e| e.0)
                    }
                };
                slips::store(&k, result);
            });
            html(StatusCode::OK, slips::reading(&wallet), "no-store")
        }
    }
}

/// The Rust-built Discover rows (full EarnPool shape), optionally one chain: `?chain=Base`. Not read by the site yet.
async fn pools_built(Query(q): Query<HashMap<String, String>>) -> Response {
    let Some((at, rows)) = poolsync::rows() else {
        return json_response(StatusCode::SERVICE_UNAVAILABLE, &json!({ "error": "pool list still building" }));
    };
    let rows: Vec<&serde_json::Value> = match q.get("chain") {
        Some(c) => rows.iter().filter(|p| p["chain"].as_str().is_some_and(|x| x.eq_ignore_ascii_case(c))).collect(),
        None => rows.iter().collect(),
    };
    json_response(StatusCode::OK, &json!({ "updatedAt": at * 1000, "total": rows.len(), "pools": rows }))
}

async fn health(State(app): State<App>) -> Response {
    match snapshot_now(&app).await {
        Some(s) => json_response(StatusCode::OK, &json!({ "ok": true, "pools": s.pools.len(), "updatedAt": s.updated_at, "database": app.index.db.is_some(), "ipfs": crate::pumpmeta::pinata_auth().is_some(), "keys": { "blockscout": crate::keys::get("BLOCKSCOUT_API_KEY").is_some(), "alchemy": crate::keys::get("ALCHEMY_KEY").is_some(), "solana": crate::keys::get("SOLANA_RPC_URL").is_some() } })),
        None => json_response(StatusCode::SERVICE_UNAVAILABLE, &json!({ "ok": false, "note": "pool snapshot still loading" })),
    }
}

/// Hosted coin metadata and images for Pump launches (pumpmeta.rs). Content-addressed, so cached for good.
async fn pump_meta(State(app): State<App>, Path(id): Path<String>) -> Response {
    match pumpmeta::meta(app.index.db.as_ref(), id.trim_suffix(".json")).await {
        Some(v) => {
            let mut r = json_response(StatusCode::OK, &v);
            r.headers_mut().insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("public, max-age=31536000, immutable"));
            r
        }
        None => rest_error(StatusCode::NOT_FOUND, "not_found", "No coin metadata with that id."),
    }
}
async fn pump_img(State(app): State<App>, Path(id): Path<String>) -> Response {
    match pumpmeta::image(app.index.db.as_ref(), &id).await {
        Some((ct, bytes)) => Response::builder()
            .header(axum::http::header::CONTENT_TYPE, ct)
            .header(axum::http::header::CACHE_CONTROL, "public, max-age=31536000, immutable")
            .body(axum::body::Body::from(bytes))
            .unwrap(),
        None => rest_error(StatusCode::NOT_FOUND, "not_found", "No coin image with that id."),
    }
}

// ---- REST ----

/// The JSON type a tool's schema declares for one argument ("number", "boolean", ...), read once per tool.
fn param_type(tool: &str, arg: &str) -> Option<String> {
    static TYPES: std::sync::OnceLock<HashMap<String, HashMap<String, String>>> = std::sync::OnceLock::new();
    let t = TYPES.get_or_init(|| {
        tools::definitions()
            .iter()
            .filter_map(|d| {
                let props = d["inputSchema"]["properties"].as_object()?;
                let m = props.iter().filter_map(|(k, v)| Some((k.clone(), v["type"].as_str()?.to_string()))).collect();
                Some((d["name"].as_str()?.to_string(), m))
            })
            .collect()
    });
    t.get(tool)?.get(arg).cloned()
}

/// Query strings → typed arguments, as src/lib/api/v1.ts coerces them from each tool's schema.
fn rest_args(tool: &str, q: &HashMap<String, String>, rename: &[(&str, &str)]) -> Map<String, Value> {
    let mut m = Map::new();
    for (k, v) in q {
        if k == "api_key" {
            continue;
        }
        let name = rename.iter().find(|(from, _)| from == k).map(|(_, to)| *to).unwrap_or(k.as_str());
        let number = |v: &str| v.parse::<f64>().ok().filter(|n| n.is_finite()).map(pools::num).unwrap_or_else(|| json!(v));
        let val = match (tool, name) {
            ("compare_pools", "pools") => {
                if v.trim_start().starts_with('[') {
                    serde_json::from_str(v).unwrap_or_else(|_| json!(v))
                } else {
                    json!(v.split(',').map(str::trim).filter(|x| !x.is_empty()).collect::<Vec<_>>())
                }
            }
            ("compare_yield", "kinds") => json!(v.split(',').map(str::trim).filter(|x| !x.is_empty()).collect::<Vec<_>>()),
            (_, "limit" | "minTvlUsd" | "amountUsd" | "days" | "pools") => number(v),
            (_, "stableOnly") => json!(v == "true" || v == "1"),
            // Everything else takes the type the tool's own schema declares, so a new number or boolean
            // argument works over GET without being listed here.
            _ => match param_type(tool, name).as_deref() {
                Some("number" | "integer") => number(v),
                Some("boolean") => json!(v == "true" || v == "1"),
                _ => json!(v),
            },
        };
        m.insert(name.to_string(), val);
    }
    m
}

async fn run_rest(app: &App, tool: &str, args: Map<String, Value>) -> Response {
    let Some(snap) = snapshot_now(app).await else {
        return rest_error(StatusCode::SERVICE_UNAVAILABLE, "warming_up", "The pool snapshot is still loading. Retry in a few seconds.");
    };
    let ctx = tools::Ctx { snap: &snap, http: &app.http, convex: &app.convex, index: &app.index, rates: &app.rates, catalog: &app.catalog, tokens: &app.tokens, signed: &app.signed };
    match tools::call(tool, &args, &ctx).await {
        Ok(v) => json_response(StatusCode::OK, &v),
        Err(tools::ToolError(msg)) => {
            // The same codes the TypeScript API gives (src/lib/api/v1.ts callTool).
            // src/lib/api/v1.ts callTool: /not found|not in the BTB registry|No function/i is a 404.
            let lower = msg.to_lowercase();
            let not_found = lower.contains("not found") || lower.contains("not in the btb registry") || lower.contains("no function");
            let code = if not_found { "not_found" } else if msg.starts_with("Input validation error") { "invalid_arguments" } else { "tool_error" };
            rest_error(if not_found { StatusCode::NOT_FOUND } else { StatusCode::BAD_REQUEST }, code, &msg)
        }
    }
}

fn body_args(body: &Bytes) -> Map<String, Value> {
    serde_json::from_slice::<Value>(body).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default()
}

/// Calls a minute per IP without an API key, the same as btb.finance/api/v1.
const ANON_PER_MINUTE: u32 = 20;

fn minute_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 60).unwrap_or(0)
}

fn client_ip(h: &HeaderMap) -> String {
    let get = |k: &str| h.get(k).and_then(|v| v.to_str().ok()).map(|s| s.split(',').next().unwrap_or("").trim().to_string());
    get("cf-connecting-ip").or_else(|| get("x-forwarded-for")).or_else(|| get("x-real-ip")).filter(|s| !s.is_empty()).unwrap_or_else(|| "unknown".into())
}

fn has_api_key(h: &HeaderMap, q: &HashMap<String, String>) -> bool {
    h.contains_key("authorization") || h.contains_key("x-api-key") || q.contains_key("api_key")
}

/// Counts one anonymous call; Err(seconds to wait) once the IP is over its minute's limit.
fn take_anon(app: &App, ip: &str) -> Result<(u32, u64), u64> {
    let now = minute_now();
    let mut m = app.limits.lock().map_err(|_| 1u64)?;
    let e = m.entry(ip.to_string()).or_insert((now, 0));
    if e.0 != now {
        *e = (now, 0);
    }
    if e.1 >= ANON_PER_MINUTE {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        return Err(60 - secs % 60);
    }
    e.1 += 1;
    Ok((ANON_PER_MINUTE - e.1, (now + 1) * 60))
}

/// One REST route: path parameters, then the query string, then (POST) the JSON body, as the TypeScript API merges them.
/// Calls with an API key go to btb.finance, where keys live (Convex), so this server holds no secrets.
async fn rest(app: App, tool: &'static str, rename: &'static [(&'static str, &'static str)], path: HashMap<String, String>, q: HashMap<String, String>, body: Option<Bytes>, headers: HeaderMap, method: axum::http::Method, uri: axum::http::Uri) -> Response {
    if has_api_key(&headers, &q) {
        return forward_rest(State(app), method, uri, headers, body.unwrap_or_default()).await;
    }
    let (remaining, reset) = match take_anon(&app, &client_ip(&headers)) {
        Ok(x) => x,
        Err(wait) => {
            let mut r = rest_error(StatusCode::TOO_MANY_REQUESTS, "rate_limited", &format!("Limit of {ANON_PER_MINUTE} calls a minute reached. Retry in {wait}s, or get a free key (POST /api/v1/keys) for 120 a minute."));
            r.headers_mut().insert("retry-after", wait.into());
            r.headers_mut().insert("x-ratelimit-limit", ANON_PER_MINUTE.into());
            r.headers_mut().insert("x-ratelimit-remaining", 0u32.into());
            return r;
        }
    };
    let mut r = rest_inner(app, tool, rename, path, q, body).await;
    r.headers_mut().insert("x-ratelimit-limit", ANON_PER_MINUTE.into());
    r.headers_mut().insert("x-ratelimit-remaining", remaining.into());
    r.headers_mut().insert("x-ratelimit-reset", reset.into());
    r
}

async fn rest_inner(app: App, tool: &'static str, rename: &'static [(&'static str, &'static str)], path: HashMap<String, String>, q: HashMap<String, String>, body: Option<Bytes>) -> Response {
    let mut a = rest_args(tool, &q, rename);
    for (k, v) in path {
        let name = rename.iter().find(|(from, _)| *from == k).map(|(_, to)| to.to_string()).unwrap_or(k);
        a.insert(name, json!(v));
    }
    if let Some(b) = body {
        for (k, v) in body_args(&b) {
            let name = rename.iter().find(|(from, _)| *from == k).map(|(_, to)| to.to_string()).unwrap_or(k);
            a.insert(name, v);
        }
    }
    run_rest(&app, tool, a).await
}

macro_rules! route_tool {
    ($router:expr_2021, $path:literal, $tool:literal, $rename:expr_2021) => {
        $router.route(
            $path,
            get(|State(app): State<App>, Path(p): Path<HashMap<String, String>>, Query(q): Query<HashMap<String, String>>, h: HeaderMap, m: axum::http::Method, u: axum::http::Uri| async move {
                rest(app, $tool, $rename, p, q, None, h, m, u).await
            })
            .post(|State(app): State<App>, Path(p): Path<HashMap<String, String>>, Query(q): Query<HashMap<String, String>>, h: HeaderMap, m: axum::http::Method, u: axum::http::Uri, body: Bytes| async move {
                rest(app, $tool, $rename, p, q, Some(body), h, m, u).await
            }),
        )
    };
}

fn rest_routes(r: Router<App>) -> Router<App> {
    let r = route_tool!(r, "/api/v1/pools", "top_pools", &[]);
    let r = route_tool!(r, "/api/v1/pools/search", "search_pools", &[("q", "query")]);
    let r = route_tool!(r, "/api/v1/pools/best", "best_pools_for", &[]);
    let r = route_tool!(r, "/api/v1/pools/compare", "compare_pools", &[]);
    let r = route_tool!(r, "/api/v1/pools/{chain}/{pool}", "pool_details", &[]);
    let r = route_tool!(r, "/api/v1/pools/{chain}/{pool}/earnings", "estimate_lp_earnings", &[]);
    let r = route_tool!(r, "/api/v1/pools/{chain}/{pool}/link", "add_liquidity_link", &[]);
    let r = route_tool!(r, "/api/v1/plan", "lp_plan", &[]);
    let r = route_tool!(r, "/api/v1/chains", "chain_summary", &[]);
    let r = route_tool!(r, "/api/v1/chains/{chain}", "chain_summary", &[]);
    let r = route_tool!(r, "/api/v1/yield", "compare_yield", &[]);
    let r = route_tool!(r, "/api/v1/protocols", "list_protocols", &[]);
    let r = route_tool!(r, "/api/v1/protocols/{protocol}", "get_protocol", &[]);
    let r = route_tool!(r, "/api/v1/tokens/{chain}/{token}/quick-check", "quick_token_check", &[]);
    let r = route_tool!(r, "/api/v1/bridge/status/{hash}", "bridge_status", &[]);
    let r = route_tool!(r, "/api/v1/lending", "lending_rates", &[]);
    let r = route_tool!(r, "/api/v1/staking", "staking_rates", &[]);
    let r = route_tool!(r, "/api/v1/tx/{chain}/{hash}", "tx_status", &[]);
    let r = route_tool!(r, "/api/v1/tokens/find", "find_token", &[("q", "query")]);
    let r = route_tool!(r, "/api/v1/quote", "quote_swap", &[]);
    let r = route_tool!(r, "/api/v1/sign/status", "sign_status", &[]);
    let r = route_tool!(r, "/api/v1/wallets/{address}/portfolio", "wallet_portfolio", &[("address", "wallet")]);
    let r = route_tool!(r, "/api/v1/wallets/{address}/overview", "wallet_overview", &[("address", "wallet")]);
    let r = route_tool!(r, "/api/v1/solana/pump/claim", "build_pump_claim", &[]);
    let r = route_tool!(r, "/api/v1/solana/pump/launch", "build_pump_launch", &[]);
    let r = route_tool!(r, "/api/v1/launch", "build_token_launch", &[]);
    let r = route_tool!(r, "/api/v1/launch/claim", "build_launch_claim", &[]);
    let r = route_tool!(r, "/api/v1/btb", "build_btb", &[]);
    let r = route_tool!(r, "/api/v1/wallets/{address}/tokens", "wallet_tokens", &[("address", "wallet")]);
    let r = route_tool!(r, "/api/v1/wallets/{address}/balance", "token_balance", &[("address", "wallet")]);
    let r = route_tool!(r, "/api/v1/wallets/{address}/positions", "wallet_positions", &[]);
    let r = route_tool!(r, "/api/v1/build/swap", "build_swap", &[]);
    let r = route_tool!(r, "/api/v1/build/lend", "build_lend", &[]);
    let r = route_tool!(r, "/api/v1/build/withdraw", "build_withdraw", &[]);
    let r = route_tool!(r, "/api/v1/build/vault-deposit", "build_vault_deposit", &[]);
    let r = route_tool!(r, "/api/v1/build/vault-withdraw", "build_vault_withdraw", &[]);
    let r = route_tool!(r, "/api/v1/build/bridge", "build_bridge", &[]);
    route_tool!(r, "/api/v1/tokens/{chain}/{token}/safety", "token_safety", &[])
}

/// Anything not moved yet: the same request to the TypeScript server, answer passed through.
async fn forward_rest(State(app): State<App>, method: axum::http::Method, uri: axum::http::Uri, headers: HeaderMap, body: Bytes) -> Response {
    let path = uri.path_and_query().map(|p| p.as_str()).unwrap_or("/");
    if !path.starts_with("/api/") && !path.starts_with("/llms.txt") {
        return rest_error(StatusCode::NOT_FOUND, "not_found", "This server answers /api/mcp, /api/v1 and /health.");
    }
    let mut req = app.http.request(method, format!("{}{}", app.upstream, path)).timeout(Duration::from_secs(30)).body(body);
    for h in ["content-type", "accept", "authorization", "x-api-key", "cf-connecting-ip", "x-forwarded-for"] {
        if let Some(v) = headers.get(h) {
            req = req.header(h, v);
        }
    }
    match req.send().await {
        Ok(r) => {
            let status = StatusCode::from_u16(r.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
            let ct = r.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("application/json").to_string();
            let bytes = r.bytes().await.unwrap_or_default();
            (status, [("content-type", ct)], bytes).into_response()
        }
        Err(e) => rest_error(StatusCode::BAD_GATEWAY, "upstream_unavailable", &format!("Could not reach the BTB connector: {e}")),
    }
}

// ---- MCP (JSON-RPC over POST, JSON responses) ----

async fn mcp_get() -> Response {
    // No server-initiated stream: every answer comes back on the POST.
    (StatusCode::METHOD_NOT_ALLOWED, [("allow", "POST")], "").into_response()
}

fn rpc_result(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}
fn rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}
fn text_content(v: &Value, is_error: bool) -> Value {
    let text = match v {
        Value::String(s) => s.clone(),
        other => pretty(other),
    };
    let mut r = json!({ "content": [{ "type": "text", "text": text }] });
    if is_error {
        r["isError"] = json!(true);
    }
    r
}

/// One JSON-RPC message from the upstream connector (it may answer as JSON or as one Server-Sent Event).
async fn upstream_rpc(app: &App, msg: &Value) -> Result<Value, String> {
    let r = app
        .http
        .post(format!("{}/api/mcp", app.upstream))
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .json(msg)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let text = r.text().await.map_err(|e| e.to_string())?;
    let body = if text.trim_start().starts_with('{') {
        text
    } else {
        text.lines().filter_map(|l| l.strip_prefix("data:")).map(str::trim).filter(|l| !l.is_empty()).last().unwrap_or("").to_string()
    };
    serde_json::from_str(&body).map_err(|e| format!("bad upstream answer: {e}"))
}

async fn upstream_tools(app: &App) -> Vec<Value> {
    if let Some((at, tools)) = app.upstream_tools.read().await.as_ref() && at.elapsed() < Duration::from_mins(10) {
        return tools.clone();
    }
    let msg = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} });
    match upstream_rpc(app, &msg).await {
        Ok(v) => {
            let tools = v["result"]["tools"].as_array().cloned().unwrap_or_default();
            *app.upstream_tools.write().await = Some((std::time::Instant::now(), tools.clone()));
            tools
        }
        Err(e) => {
            tracing::warn!(error = %e, "upstream tools/list failed");
            app.upstream_tools.read().await.as_ref().map(|(_, t)| t.clone()).unwrap_or_default()
        }
    }
}

async fn handle_rpc(app: &App, msg: Value) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    // Notifications (no id) get no answer.
    let id = id?;
    Some(match method {
        "initialize" => rpc_result(&id, json!({
            "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": { "tools": { "listChanged": false } },
            "serverInfo": { "name": "btb-finance", "title": "BTB Finance", "version": "1.0.0", "websiteUrl": pools::SITE },
            "instructions": INSTRUCTIONS,
        })),
        "ping" => rpc_result(&id, json!({})),
        "tools/list" => {
            let mut list = tools::definitions();
            list.extend(upstream_tools(app).await.into_iter().filter(|t| !tools::has(t["name"].as_str().unwrap_or(""))));
            rpc_result(&id, json!({ "tools": list }))
        }
        "tools/call" => {
            let name = msg["params"]["name"].as_str().unwrap_or("").to_string();
            if tools::has(&name) {
                let args = msg["params"]["arguments"].as_object().cloned().unwrap_or_default();
                match snapshot_now(app).await {
                    None => rpc_result(&id, text_content(&json!("The pool snapshot is still loading. Retry in a few seconds."), true)),
                    Some(snap) => match tools::call(&name, &args, &tools::Ctx { snap: &snap, http: &app.http, convex: &app.convex, index: &app.index, rates: &app.rates, catalog: &app.catalog, tokens: &app.tokens, signed: &app.signed }).await {
                        Ok(v) => rpc_result(&id, text_content(&v, false)),
                        Err(tools::ToolError(m)) => rpc_result(&id, text_content(&json!(m), true)),
                    },
                }
            } else {
                match upstream_rpc(app, &msg).await {
                    Ok(v) => v,
                    Err(e) => rpc_error(&id, -32603, &format!("Could not reach the BTB connector: {e}")),
                }
            }
        }
        _ => rpc_error(&id, -32601, &format!("Method not found: {method}")),
    })
}

async fn mcp(State(app): State<App>, body: Bytes) -> Response {
    let Ok(parsed) = serde_json::from_slice::<Value>(&body) else {
        return json_response(StatusCode::BAD_REQUEST, &rpc_error(&Value::Null, -32700, "Parse error"));
    };
    match parsed {
        Value::Array(batch) => {
            let mut out = Vec::new();
            for m in batch {
                if let Some(r) = handle_rpc(&app, m).await {
                    out.push(r);
                }
            }
            if out.is_empty() { StatusCode::ACCEPTED.into_response() } else { json_response(StatusCode::OK, &Value::Array(out)) }
        }
        m => match handle_rpc(&app, m).await {
            Some(r) => json_response(StatusCode::OK, &r),
            None => StatusCode::ACCEPTED.into_response(),
        },
    }
}

// ---- sign status: the sign page reports each step it sent, agents read it back (sign_status tool) ----

/// POST {id, step, hash}: a step of a sign link was sent. Anyone can report; the sign_status tool checks every hash on
/// chain (sent from the link's wallet, to the step's contract) before believing it.
async fn sign_report(State(app): State<App>, body: Bytes) -> Response {
    let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let id = v["id"].as_str().unwrap_or("");
    let hash = v["hash"].as_str().unwrap_or("");
    let step = v["step"].as_u64().unwrap_or(0) as u32;
    let hex = |s: &str, n: usize| s.len() == n + 2 && s.starts_with("0x") && s[2..].chars().all(|c| c.is_ascii_hexdigit());
    // EVM hashes are 0x + 64 hex; Solana signatures are base58 of 64 bytes (kept as they are: base58 is case sensitive).
    let solana_sig = bs58::decode(hash).into_vec().map(|b| b.len() == 64).unwrap_or(false);
    if !(16..=64).contains(&id.len()) || !id.chars().all(|c| c.is_ascii_hexdigit()) || !(hex(hash, 64) || solana_sig) || !(1..=10).contains(&step) {
        return rest_error(StatusCode::BAD_REQUEST, "invalid_arguments", "Send {id, step (1-10), hash (0x + 64 hex, or a Solana signature)}.");
    }
    let hash = if solana_sig { hash.to_string() } else { hash.to_lowercase() };
    let now = chrono::Utc::now().timestamp();
    if let Ok(mut m) = app.signed.lock() {
        m.retain(|_, steps| steps.iter().any(|s| now - s.2 < 86_400));
        if m.len() > 50_000 {
            return rest_error(StatusCode::SERVICE_UNAVAILABLE, "busy", "Too many open sign links. Try again later.");
        }
        let steps = m.entry(id.to_lowercase()).or_default();
        steps.retain(|s| s.0 != step);
        steps.push((step, hash.clone(), now));
        steps.sort_by_key(|s| s.0);
    }
    json_response(StatusCode::ACCEPTED, &json!({ "ok": true }))
}

async fn sign_read(State(app): State<App>, Path(id): Path<String>) -> Response {
    let steps = app.signed.lock().ok().and_then(|m| m.get(&id.to_lowercase()).cloned()).unwrap_or_default();
    json_response(StatusCode::OK, &json!({
        "id": id.to_lowercase(),
        "steps": steps.iter().map(|(s, h, t)| json!({ "step": s, "hash": h, "reportedAt": t })).collect::<Vec<_>>(),
    }))
}
