//! BTB Finance API for agents, in Rust, built to run long-lived on Flux with its data warm in memory.
//!
//! Every tool and REST path is answered here. Convex is still read for the daily Smart LPs list, and gets a copy of
//! the managed positions for the old site (src/autolp.rs, OLD_SITE_COPY).
//!
//!   POST /api/mcp (or /mcp)  MCP (Streamable HTTP, JSON responses)
//!   GET  /api/v1/...         REST
//!   GET  /health

mod aavev4;
mod activity;
mod aero;
mod aerostaked;
mod pairwhere;
mod alerts;
mod telegram;
mod lastrun;
mod mcpmodern;
mod feedgen;
mod makers;
mod mcpdata;
mod watchdog;
mod autotools;
mod autolp;
mod autostart;
mod btbbal;
mod hints;
mod inbox;
mod borrow;
mod builders;
mod logos;
mod pnl;
mod contracts;
mod extra;
mod outside;
mod indexers;
mod overview;
mod solana;
mod soldex;
mod soltx;
mod meteora;
mod kamino;
mod damm;
mod solpos;

/// A Solana pool address from a tool's `pool` ("solana:ADDR") or `pool` plus `chain` "solana".
pub fn soldex_key(a: &serde_json::Map<String, serde_json::Value>) -> Option<String> {
    let pool = a.get("pool")?.as_str()?.trim();
    let chain = a.get("chain").and_then(|c| c.as_str()).unwrap_or("").trim().to_lowercase();
    let id = match pool.split_once(':') {
        Some((c, i)) if c.eq_ignore_ascii_case("solana") => i,
        Some(_) => return None,
        None if chain == "solana" => pool,
        None => return None,
    };
    crate::solana::is_address(id).then(|| id.to_string())
}
mod portfolio;
mod btb;
mod arcvaults;
mod bundle;
mod plan;
mod onecall;
mod held;
mod toktest;
mod universe;
mod outcome;
mod send;
mod btbpairs;
mod keys;
mod rpcpool;
mod pricepast;
mod prices;
mod psx;
mod worldprice;
mod assets;
mod lphistory;
mod poolmap;
mod metric;
mod quickx;
mod poolsync;
mod realapr;
mod positions;
mod tokens;
mod launchpads;
mod pumpmeta;
mod lend;
mod loans;
mod loops;
mod loop_preview;
mod crashtest;
mod crosschain;
mod jup;
mod lite;
mod merkl;
mod missed;
mod liquidity;
mod pendle;
mod pendle_build;
mod pt_loop;
mod persist;
mod pools;
mod categories;
mod preview;
mod rangesim;
mod rangeyield;
mod morpho_blue;
mod ownprice;
mod ownrates;
mod rates;
mod registry;
mod registry_tools;
mod snapshot;
mod split;
mod store;
mod issuers;
mod assetstore;
mod rwa;
mod rwasources;
mod follow;
mod funding;
mod scan;
mod scanners;
mod stocktracker;
mod safe;
mod safequeue;
mod safelogin;
mod signlink;
mod sim;
mod stats;
mod bigjson;
mod v4owners;
mod vaults;
mod walletcache;
mod walletcheck;
mod reprice;
mod retention;
mod options;
mod pairprice;
mod webhooks;
mod x402;
mod security;
mod intel;
mod screen;
mod memreport;
mod edgecache;
mod agentready;
mod agentsearch;
mod accounts;
mod backup;
mod web;
mod sui;
mod swap;
mod sellmany;
mod revoke;
mod rewards;
mod tools;
mod txstatus;
mod yields;
mod indexnow;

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

#[global_allocator]
static GLOBAL: memreport::Counting = memreport::Counting;

tokio::task_local! {
    /// The request's Accept-Encoding, for answers served ready compressed.
    static ACCEPT_ENCODING: String;
}

/// A REST answer kept ready to send: plain, gzip and brotli, made once per snapshot.
struct ReadyBody {
    plain: Bytes,
    gzip: Bytes,
    br: Bytes,
}

type ReadyMap = HashMap<String, Arc<ReadyBody>>;
static READY: std::sync::LazyLock<std::sync::RwLock<(usize, ReadyMap)>> = std::sync::LazyLock::new(Default::default);
static TTL_READY: std::sync::LazyLock<std::sync::RwLock<HashMap<String, (std::time::Instant, u64, Arc<ReadyBody>)>>> =
    std::sync::LazyLock::new(Default::default);

/// Tools whose answer depends only on the arguments and the pool snapshot.
fn snapshot_pure(tool: &str) -> bool {
    matches!(
        tool,
        "top_pools"
            | "search_pools"
            | "chain_summary"
            | "dex_summary"
            | "best_pools_for"
            | "where_to_lp"
            | "pool_details"
            | "compare_pools"
            | "lp_range_sim"
            | "lp_plan"
    )
}

/// Tools built only on feeds that refresh every 15 to 60 minutes (yields, lending, staking, Pendle, Merkl): their answers
/// are kept up to 10 minutes while no feed has stored anything new, instead of the usual 60 seconds.
fn feed_built(tool: &str) -> bool {
    matches!(tool, "compare_yield" | "lending_rates" | "staking_rates" | "borrow_options" | "pendle_markets" | "merkl_incentives")
}

/// How long a kept answer stays good: built at `at` when the feed counter was `generation`.
fn ttl_ready_ok(tool: &str, at: std::time::Instant, generation: u64) -> bool {
    let age = at.elapsed().as_secs();
    age < 60 || (feed_built(tool) && age < 600 && generation == feedgen::current())
}

/// Public read tools backed by periodic indexers/feeds: safe to cache for 60s in pre-compressed Bytes.
fn ttl_public_read(tool: &str) -> bool {
    matches!(
        tool,
        "compare_yield"
            | "lending_rates"
            | "staking_rates"
            | "pendle_markets"
            | "rwa_tokens"
            | "smart_lps"
            | "borrow_options"
            | "merkl_incentives"
            | "btb_rewards"
            | "perp_markets"
            | "prediction_markets"
            | "protocol_tvl"
            | "stablecoin_flows"
            | "defi_hacks"
            | "gas_prices"
            | "resolve_name"
            | "market_sentiment"
            | "market_now"
    )
}

fn ready_body(v: &Value) -> ReadyBody {
    use std::io::Write;
    let plain = serde_json::to_vec(v).expect("json");
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let _ = gz.write_all(&plain);
    let gzip = gz.finish().unwrap_or_default();
    let mut br = Vec::new();
    {
        let mut w = brotli::CompressorWriter::new(&mut br, 4096, 4, 22);
        let _ = w.write_all(&plain);
    }
    ReadyBody { plain: Bytes::from(plain), gzip: Bytes::from(gzip), br: Bytes::from(br) }
}

/// The ready answer in the encoding the client accepts, with edge-cacheable headers for public reads.
fn send_ready(b: &ReadyBody) -> Response {
    let accept = ACCEPT_ENCODING.try_with(|a| a.clone()).unwrap_or_default();
    let (body, enc) = if accept.contains("br") { (b.br.clone(), Some("br")) } else if accept.contains("gzip") { (b.gzip.clone(), Some("gzip")) } else { (b.plain.clone(), None) };
    let mut r = (
        StatusCode::OK,
        [
            ("content-type", "application/json; charset=utf-8"),
            ("cache-control", "public, max-age=15, s-maxage=30, stale-while-revalidate=60"),
            ("vary", "accept-encoding"),
        ],
        body,
    )
        .into_response();
    if let Some(e) = enc {
        r.headers_mut().insert("content-encoding", axum::http::HeaderValue::from_static(e));
    }
    r
}

const INSTRUCTIONS: &str = "BTB Finance: DeFi across Ethereum, Base, BNB Chain, Arbitrum, Robinhood Chain, Solana, Sui (Suilend, NAVI, Cetus) and more. Pools with a risk grade (A best .. E worst) and lp_range_sim for range widths; yields (compare_yield, lending_rates, staking_rates for ETH and SOL, pendle_markets for fixed rates, merkl_incentives for sponsored rewards); borrowing (borrow_options, loan_health, build_borrow, build_repay); wallets (wallet_overview, read in full once an hour and answered from that read in between; wallet_activity for what changed); tokens (find_token, quick_token_check, rwa_tokens for real world assets with who can buy them); swaps and bridges on EVM chains and on Solana through Jupiter; any contract (get_abi, read_contract, build_tx) and explain_tx to decode any sign link or transaction before signing. Every build is dry run step by step and comes back as a sign link; no link is made when a step would fail. Every build result carries a preview (what will change with balances before and after, fees, timing, the dry run check): show the person that first, in that order, then give them the clickable signLink AND a scannable QR code so they can easily scan and sign on mobile (embed signQrUrl as `![Scan to sign](signQrUrl)`, or generate a QR code for signLink if your client blocks external images), and never paste calldata. This server never signs. Not financial advice.";

#[derive(Clone)]
struct App {
    snap: snapshot::Shared,
    http: reqwest::Client,
    convex: String,
    index: store::Index,
    rates: rates::Feed,
    catalog: txstatus::Catalog,
    /// Steps people signed from btb.finance/sign links: link id → (step, hash, unix time). Kept one day.
    signed: Arc<signlink::Signed>,
    tokens: swap::Catalog,
    /// Anonymous REST calls per IP per minute, counted here instead of in Convex.
    limits: Arc<std::sync::Mutex<HashMap<String, (u64, u32)>>>,
}

/// Flux allows 20 environment variables per app and 400 characters per value, so the rest arrive bundled: BTB_ENV_1,
/// BTB_ENV_2, ... joined in order are base64 of gzip-compressed JSON (name → value). Each entry is set unless that
/// name is already set on its own (a direct variable wins). PSX_ENV_1, PSX_ENV_2, ... are a second bundle in the
/// same format (the PSX Lens settings), so they can be pasted on Flux as one value.
fn unpack_env_bundle() {
    unpack_bundle("BTB_ENV");
    unpack_bundle("PSX_ENV");
}

fn unpack_bundle(prefix: &str) {
    use base64::Engine;
    use std::io::Read;
    let mut joined = String::new();
    for i in 1..=19 {
        match std::env::var(format!("{prefix}_{i}")) {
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
        eprintln!("{prefix}_1..n are set but do not decode (base64 of gzip JSON); ignored");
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
    eprintln!("{prefix} bundle: {n} variables loaded");
}

fn main() {
    // Before the async runtime starts any threads, so setting variables is safe.
    unpack_env_bundle();
    // At least 4 workers even on a 1 vCore host: with a single worker, one heavy background job (pool build, gzip,
    // compression) blocked every request and the health check, and Docker restarted the container as unhealthy.
    let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).max(4);
    // 8 MB of stack instead of 2: only what is used takes memory, and an overflow ends the whole server.
    tokio::runtime::Builder::new_multi_thread().worker_threads(workers).thread_stack_size(8 << 20).enable_all().build().expect("runtime").block_on(run());
}

async fn run() {
    // Logs go to stderr so stdout stays clean for the MCP stdio transport (`btb-api --stdio`).
    tracing_subscriber::fmt().with_writer(std::io::stderr).with_env_filter(std::env::var("RUST_LOG").unwrap_or_else(|_| "info".into())).init();
    lastrun::start();
    // The same image runs as the backup receiver (a second Flux app) with BTB_MODE=backup.
    if std::env::var("BTB_MODE").is_ok_and(|m| m == "backup") {
        let port: u16 = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8080);
        backup::serve_receiver(port).await;
        return;
    }
    let convex = std::env::var("CONVEX_URL").unwrap_or_else(|_| "https://grateful-oyster-780.convex.cloud".into());
    let port: u16 = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8080);
    // Over stdio nothing listens on the port, so the watchdog would stop a healthy server.
    let stdio = std::env::args().any(|a| a == "--stdio");
    if !stdio {
        watchdog::start(port);
        agentsearch::start(port);
    }
    let http = reqwest::Client::builder()
        .user_agent("btb-api/0.1")
        .connect_timeout(Duration::from_secs(3))
        .tcp_nodelay(true)
        .build()
        .expect("http client");
    rpcpool::start(http.clone());
    let app = App { snap: Arc::new(RwLock::new(None)), http: http.clone(), convex, index: store::Index::open().await, rates: rates::Feed::default(), catalog: txstatus::Catalog::default(), tokens: swap::Catalog::default(), signed: Arc::new(std::sync::Mutex::new(HashMap::new())), limits: Arc::new(std::sync::Mutex::new(HashMap::new())), };
    memreport::step("index");
    prices::start(http.clone(), app.snap.clone());
    pricepast::start();
    // The page cache opens in the background with a time limit: pages are served without it until it is ready, so it can
    // never hold back the port.
    tokio::spawn(async {
        if tokio::time::timeout(Duration::from_secs(120), edgecache::init()).await.is_err() {
            tracing::warn!("psx answer cache: not opened within 2 minutes; serving without it");
        }
    });
    psx::init(&app).await;
    memreport::step("psx");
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
    snapshot::keep_fresh(app.snap.clone(), http.clone(), Duration::from_mins(5));
    memreport::step("wallets");
    accounts::init(&app.index.db).await;
    follow::init(&app.index.db).await;
    stats::init(&app.index.db).await;
    signlink::init(&app.index.db).await;
    memreport::step("accounts, stats, links");
    arcvaults::start(app.http.clone());
    universe::start(app.http.clone());
    v4owners::start(app.http.clone());
    vaults::start(app.http.clone(), app.index.clone());
    tokens::warm(app.http.clone());
    memreport::step("lists");
    retention::init(&app.index.db).await;
    rangeyield::smart::init(&app.index.db).await;
    rangeyield::smart::start(http.clone(), app.snap.clone(), app.convex.clone());
    rewards::init(&app.index.db).await;
    rewards::start(http.clone());
    btbbal::init(&app.index.db).await;
    inbox::init(&app.index.db).await;
    inbox::start(http.clone(), app.convex.clone());
    autolp::init(&app.index.db).await;
    autolp::start(http.clone(), app.convex.clone());
    btbpairs::start(http.clone());
    memreport::step("rewards, auto");
    indexnow::start(app.clone());
    // Pre-warm the LI.FI chain list in the background so the very first /swap/bridge load is instant.
    let lifi_http = app.http.clone();
    tokio::spawn(async move { let _ = builders::lifi_chains(&lifi_http).await; });
    web::ask::store::init(&app.index.db).await;
    backup::start(http.clone(), app.index.db.clone());
    rwa::load_saved();
    memreport::step("ask, backup, rwa");
    {
        let h = http.clone();
        tokio::spawn(async move { let _ = rwa::refresh_coinbase(&h).await; });
    }
    assets::start(http.clone());
    funding::start(http.clone(), app.index.clone());
    aerostaked::start(http.clone());
    memreport::step("assets, funding, aero");
    // BTB's own yield index: every lending market, vault and staking token, refreshed in the background.
    {
        let (i, h) = (app.index.clone(), http.clone());
        indexers::every("aave", Duration::from_mins(30), move || { let (i, h) = (i.clone(), h.clone()); async move { indexers::aave(&i, &h).await } });
        let (i, h) = (app.index.clone(), http.clone());
        indexers::every("morpho", Duration::from_mins(30), move || { let (i, h) = (i.clone(), h.clone()); async move { indexers::morpho(&i, &h).await } });
        let (i, h) = (app.index.clone(), http.clone());
        indexers::every("rates", Duration::from_mins(30), move || { let (i, h) = (i.clone(), h.clone()); async move { indexers::rates(&i, &h).await } });
        // The Discover pool pipeline (src/poolsync.rs): built hourly.
        let h = http.clone();
        rwa::start(http.clone(), app.index.db.clone(), app.snap.clone());
        // The Discover pool list, built here and served (src/poolsync.rs), every 3 hours.
        indexers::every("poolsync", Duration::from_hours(3), move || { let h = h.clone(); async move { poolsync::refresh(&h).await } });
        // What fixed ranges of the biggest pools earned over 30 days (src/realapr.rs), a few pools at a time.
        {
            let h = http.clone();
            tokio::spawn(async move {
                loop {
                    // The saved list after a restart: the first new one takes a while.
                    let wait = match poolsync::rows_or_saved() {
                        Some(rows) if !rows.is_empty() => {
                            lastrun::job("real APRs", "start");
                            realapr::refresh(&h, &rows).await;
                            lastrun::job("real APRs", "done");
                            realapr::EVERY
                        }
                        _ => Duration::from_mins(5),
                    };
                    tokio::time::sleep(wait).await;
                }
            });
        }
        // Measured ±5% range APRs (src/rangeyield.rs), daily, on the pipeline's pools once they exist.
        {
            let h = http.clone();
            tokio::spawn(async move {
                loop {
                    let rows = poolsync::rows_or_saved();
                    match rows {
                        Some(rows) if !rows.is_empty() => {
                            lastrun::job("range yields", "start");
                            let n = rangeyield::refresh(&h, &rows).await;
                            lastrun::job("range yields", "done");
                            tracing::info!(measured = n, "range yields done");
                            // Orca and Raydium on Solana, the same ±5% method.
                            if let Some((m, c, o)) = rangeyield::sol::refresh(&h, &rows).await {
                                tracing::info!(measured = m, closed = c, opened = o, "range yields done on Solana");
                            }
                            // Not held through the day: a new list comes every three hours.
                            drop(rows);
                            tokio::time::sleep(Duration::from_hours(24)).await;
                        }
                        _ => tokio::time::sleep(Duration::from_mins(2)).await,
                    }
                }
            });
        }
    }

    if stdio {
        serve_stdio(app).await;
        return;
    }

    let router = web::routes(rest_routes(Router::new()))
        .route("/livez", get(|| async { "ok" }))
        .route("/health", get(health))
        .route("/api/v1/site", get(|| async { web::SITE_MARK }))
        .route("/api/v1/pools/shadow", get(pools_shadow))
        .route("/api/v1/discover/index", get(|h: HeaderMap| async move {
            match poolsync::discover_index(&base_url(&h)) {
                Some(v) => (StatusCode::OK, [("content-type", "application/json"), ("cache-control", "public, max-age=60"), ("access-control-allow-origin", "*")], v.to_string()).into_response(),
                None => rest_error(StatusCode::SERVICE_UNAVAILABLE, "warming_up", "The pool list is being built. Retry in a minute."),
            }
        }))
        .route("/api/v1/discover/chain/{chain}", get(|Path(c): Path<String>| async move {
            match poolsync::discover_chain_file(&c) {
                Some(b) => (StatusCode::OK, [("content-type", "application/octet-stream"), ("cache-control", "public, max-age=3600"), ("access-control-allow-origin", "*")], b).into_response(),
                None => rest_error(StatusCode::NOT_FOUND, "not_found", "No pool file for that chain."),
            }
        }))
        .route("/api/v1/pools/built", get(pools_built))
        .route("/api/mcp", post(mcp).get(mcp_get))
        .route("/api/v1", get(api_index))
        .route("/api/v1/logos/token", get(logos::api_token_logos))
        .route("/logo/token/{chain}/{address}", get(logos::token_logo_redirect))
        .route("/logo/chain/{chain}", get(logos::chain_logo_redirect))
        .route("/logo/{kind}/{name}", get(logos::funding_logo))
        .route("/logo/protocol/{slug}", get(logos::protocol_logo_redirect))
        .route("/api/v1/stats", get(|| async { json_response(StatusCode::OK, &stats::report()) }))
        .route("/api/v1/prices/stream", get(|Query(q): Query<HashMap<String, String>>| async move { prices::stream(q) }))
        .route("/api/v1/auth/message", get(accounts::http_message))
        .route("/api/v1/auth/verify", axum::routing::post(accounts::http_verify))
        .route("/api/v1/auth/safe", get(safelogin::http_message).post(safelogin::http_verify))
        .route("/api/v1/auth/google", get(accounts::http_google_start))
        .route("/api/v1/auth/google/callback", get(accounts::http_google_callback))
        .route(accounts::GOOGLE_BACK, get(accounts::http_google_callback))
        .route("/api/v1/auth/logout", axum::routing::post(accounts::http_logout))
        .route("/api/v1/account", get(accounts::http_account))
        .route("/api/v1/account/key", axum::routing::post(accounts::http_new_key))
        .route("/api/v1/account/heard", axum::routing::post(accounts::http_heard))
        .route("/api/v1/account/key/{id}", axum::routing::delete(accounts::http_revoke_key))
        .route("/api/v1/followed-pools", get(follow::http).post(follow::http).delete(follow::http))
        .route("/api/v1/account/topup", axum::routing::post(accounts::http_topup))
        .route("/api/v1/pricing", get(|State(app): State<App>| async move { json_response(StatusCode::OK, &x402::pricing_json(&app.http).await) }))
        // The old btb-mcp image answered at /mcp too; existing client URLs keep working.
        .route("/mcp", post(mcp).get(mcp_get))
        .route("/mcp/data", post(mcpdata::mcp_data).get(mcp_get))
        .route("/mcp/{group}", post(mcp_group).get(mcp_get))
        .route("/api/v1/sign-status", post(sign_report))
        .route("/api/v1/solana/send", post(solana_send))
        .route("/api/v1/admin/rewards/import", post(rewards_import))
        .route("/api/v1/admin/rewards/award", post(rewards_award))
        .route("/api/v1/rewards/status", get(api_rewards_status))
        .route("/api/v1/rewards/checkin", post(api_rewards_checkin))
        .route("/api/v1/rewards/chest", post(api_rewards_chest))
        .route("/api/v1/rewards/predict", post(api_rewards_predict))
        .route("/api/v1/rewards/upgrade", post(api_rewards_upgrade))
        .route("/api/v1/rewards/partner-domain", post(api_rewards_partner_domain))
        .route("/embed/mine.js", get(web::mine_page::embed_mine_js))
        .route("/api/v1/admin/auto-manage/import", post(auto_import))
        .route("/api/v1/admin/auto-manage/command", post(auto_command))
        .route("/api/v1/auto-manage/start", post(auto_start))
        .route("/api/v1/auto-manage/{id}", post(auto_change))
        .route("/api/v1/inbox", get(inbox::http_list))
        .route("/api/v1/inbox/read", post(inbox::http_read))
        .route("/api/v1/positions/labels", get(inbox::http_labels).post(inbox::http_set_label))
        .route("/api/v1/auto-manage/{id}/left", post(auto_left))
        .route("/api/v1/admin/balances/import", post(balances_import))
        .route("/api/v1/btb-balance/topup", post(balance_topup))
        .route("/api/v1/safe/prepare/{token}", get(safe::http_prepare))
        .route("/api/v1/safe/propose", post(safe::http_propose))
        .route("/api/v1/safe/confirm", post(safequeue::http_confirm))
        .route("/api/v1/safe/tx/{chain}/{hash}", get(safequeue::http_one))
        .route("/api/v1/sign/fresh/{token}/{step}", get(sign_fresh))
        .route("/api/v1/sign/option/{token}/{step}", axum::routing::post(sign_option))
        .route("/api/v1/sign/rest/{token}", get(sign_rest))
        .route("/manifest.json", get(safe_manifest))
        .route("/sign/{token}/manifest.json", get(safe_manifest))
        .route("/api/v1/sign-status/{id}", get(sign_read))
        .route("/api/v1/solana/pump/meta/{id}", get(pump_meta))
        .route("/api/v1/solana/pump/img/{id}", get(pump_img))
        .route("/.well-known/mcp/server-card.json", get(mcp_server_card))
        .route("/.well-known/mcp.json", get(mcp_server_card))
        .route("/.well-known/ard.json", get(ard_manifest_json))
        .route("/.well-known/ai-catalog.json", get(ai_catalog_json))
        .route("/.well-known/ai-plugin.json", get(ai_plugin_json))
        .route("/.well-known/agent.json", get(a2a_agent_card))
        .route("/.well-known/agent-card.json", get(a2a_agent_card))
        .route("/.well-known/x402.json", get(x402_manifest))
        .route("/x402.json", get(x402_manifest))
        .route("/.well-known/api-catalog", get(agentready::api_catalog))
        .route("/.well-known/search", axum::routing::any(agentsearch::search))
        .route("/.well-known/agent-skills/index.json", get(agentready::skills_index))
        .route("/.well-known/agent-skills/btb-finance-defi/SKILL.md", get(agentready::skill_md))
        .route("/auth.md", get(agentready::auth_md))
        .route("/webmcp.js", get(agentready::webmcp_js))
        .route("/server.json", get(mcp_registry_server_json))
        .merge(psx::data_routes(&app))
        .fallback(no_route)
        .layer(axum::middleware::from_fn(with_caller))
        .layer(tower_http::cors::CorsLayer::permissive())
        .layer(axum::middleware::from_fn_with_state(app.clone(), web::ai_md::middleware))
        // Fast gzip/brotli (quality 4 instead of Brotli's default archival q=11, cutting compression latency 70-95%).
        .layer(tower_http::compression::CompressionLayer::new().quality(tower_http::compression::CompressionLevel::Precise(4)).compress_when({
            use tower_http::compression::predicate::{DefaultPredicate, NotForContentType, Predicate};
            DefaultPredicate::new().and(NotForContentType::const_new("application/octet-stream"))
        }))
        .layer(axum::middleware::from_fn(agentready::link_header))
        .with_state(app.clone());
    // psxlens.com and api.psxlens.com are served from this same server (PSX Lens merged in, 2026-12).
    let compress = || tower_http::compression::CompressionLayer::new().quality(tower_http::compression::CompressionLevel::Precise(4));
    let web_site = psx::web::routes().layer(axum::middleware::from_fn(edgecache::web)).layer(axum::middleware::from_fn(agentready::markdown_pages)).layer(compress()).with_state(app.clone());
    let edge_site = psx::edge::routes().layer(tower_http::cors::CorsLayer::permissive()).layer(compress()).with_state(app.clone());
    let router = psx::by_host(router, web_site, edge_site);
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await.expect("bind");
    tracing::info!(port, "btb-api listening");
    // Keep the slow-to-build answers warm, so nobody ever waits for a cold page: the home page (built from live tool answers),
    // the pool and DEX pages, the swap token lists and the Smart LPs and Mine data. Every minute, for each public host.
    {
        let http = app.http.clone();
        let hosts: Vec<String> = std::env::var("WARM_HOSTS").unwrap_or_else(|_| format!("btb.finance,mcp.btb.finance,localhost:{port}")).split(',').map(|h| h.trim().to_string()).filter(|h| !h.is_empty()).collect();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(20)).await;
            loop {
                for host in &hosts {
                    let _ = http.get(format!("http://127.0.0.1:{port}/")).header("host", host).timeout(Duration::from_secs(30)).send().await;
                }
                if let Some(host) = hosts.first() {
                    for path in ["/swap/catalog?chain=ethereum", "/swap/catalog?chain=base", "/swap/catalog?chain=robinhood"] {
                        let _ = http.get(format!("http://127.0.0.1:{port}{path}")).header("host", host).timeout(Duration::from_secs(30)).send().await;
                    }
                }
                tokio::time::sleep(Duration::from_secs(60)).await;
            }
        });
    }
    // Background price, APR, and LP range alerts evaluator (checks every 5 minutes).
    alerts::start(app.clone());
    webhooks::start(app.clone());
    let db_shutdown = app.index.db.clone();
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .expect("serve");
    tracing::info!("btb-api: flushing stats before exit");
    stats::flush_now(&db_shutdown).await;
    retention::flush_now(&db_shutdown).await;
    tracing::info!("btb-api: clean shutdown complete");
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            sig.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => { tracing::info!("btb-api: received SIGINT"); lastrun::clean("SIGINT"); }
        _ = terminate => { tracing::info!("btb-api: received SIGTERM"); lastrun::clean("SIGTERM"); }
    }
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
    let body = Bytes::from(serde_json::to_vec(v).expect("json"));
    (status, [("content-type", "application/json; charset=utf-8"), ("cache-control", "no-store")], body).into_response()
}

/// A report that carries error texts from inside the server, with every secret blanked.
fn cleaned(v: &Value) -> Response {
    let body = keys::clean(serde_json::to_string(v).expect("json"));
    (StatusCode::OK, [("content-type", "application/json; charset=utf-8"), ("cache-control", "no-store")], body).into_response()
}

fn rest_error(status: StatusCode, code: &str, message: &str) -> Response {
    rest_error_with(status, code, message, None)
}

/// An error with how to fix the call (hints.rs) next to the message.
fn rest_error_with(status: StatusCode, code: &str, message: &str, fix: Option<hints::Fix>) -> Response {
    let mut e = json!({ "code": code, "message": keys::clean(message) });
    if let Some(f) = fix {
        e["hint"] = json!(f.hint);
        if let Some(x) = f.example {
            e["example"] = x;
        }
    }
    if status.is_client_error() {
        e["help"] = json!(hints::HELP);
    }
    json_response(status, &json!({ "error": e }))
}

async fn snapshot_now(app: &App) -> Option<Arc<snapshot::Snapshot>> {
    app.snap.read().await.clone()
}

/// Every Rust tool call goes through here (MCP, REST, the web app): wallet reads come from the hourly cache.
pub(crate) fn run_tool<'a>(app: &'a App, name: &'a str, args: &'a Map<String, Value>) -> ToolRun<'a> {
    Box::pin(async move {
        // The game needs the whole app, not only what a tool gets. Asked for its schema, it answers like any other.
        if (name == "btb_mining" || (name == "manage" && args.get("action").and_then(|a| a.as_str()) == Some("mining"))) && args.get("schema") != Some(&json!(true)) {
            return rewards::play(app, &registry_tools::flatten_group_args(args)).await.map_err(tools::ToolError);
        }
        let track = registry_tools::find_by_legacy(name)
            .map(|spec| registry_tools::track_of(spec.group, spec.read_only))
            .unwrap_or("portfolio");
        if walletcache::TOOLS.contains(&name) {
            let r = walletcache::get(app, name, args).await.map_err(|e| tools::ToolError(keys::clean(e.0)));
            if let Ok(v) = &r {
                rewards::track_tool_call(name, track, args, v);
            }
            return r;
        }
        let r = run_tool_now(app, name, args).await.map_err(|e| tools::ToolError(keys::clean(e.0)));
        if let Ok(v) = &r && !registry_tools::is_meta(name) && !registry_tools::is_group(name) {
            rewards::track_tool_call(name, track, args, v);
        }
        r
    })
}

/// A running tool with its type closed off. Every tool lives inside this one future; left open, each page and route
/// that calls a tool carried all of them, and a small change to a page took the compiler minutes.
pub(crate) type ToolRun<'a> = std::pin::Pin<Box<dyn Future<Output = Result<Value, tools::ToolError>> + Send + 'a>>;

/// A tool call without the wallet cache.
pub(crate) fn run_tool_now<'a>(app: &'a App, name: &'a str, args: &'a Map<String, Value>) -> ToolRun<'a> {
    Box::pin(async move {
        let snap = snapshot_now(app).await.ok_or_else(|| tools::ToolError("The pool snapshot is still loading. Retry in a few seconds.".into()))?;
        tools::call(name, args, &tools::Ctx { snap: &snap, http: &app.http, convex: &app.convex, index: &app.index, rates: &app.rates, catalog: &app.catalog, tokens: &app.tokens, signed: &app.signed }).await
    })
}

/// Compared the Rust pool pipeline with the Convex list while it moved. The served list is the Rust one now, so this
/// compares it with itself. Announced as going away (Deprecation and Sunset headers): remove it after 2027-03-01.
async fn pools_shadow(State(app): State<App>) -> Response {
    let snap = app.snap.read().await.clone();
    let live = snap.as_ref().map(|s| s.pools.as_slice()).unwrap_or(&[]);
    let sources: HashMap<String, String> = live.iter().map(|p| (p.id.to_lowercase(), p.source.clone().unwrap_or_else(|| "?".into()))).collect();
    let mut r = json_response(StatusCode::OK, &poolsync::compare(live, &sources));
    r.headers_mut().insert("deprecation", axum::http::HeaderValue::from_static("@1797897600"));
    r.headers_mut().insert("sunset", axum::http::HeaderValue::from_static("Mon, 01 Mar 2027 00:00:00 GMT"));
    r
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

/// The memory report for /health (memreport.rs): every sizeable in-memory cache, largest first.
async fn memory_report(app: &App, snap: &snapshot::Snapshot) -> Value {
    let markets = app.index.markets.read().await.len();
    memreport::cached(|| {
        use memreport::line;
        let mut m = Map::new();
        let body = |b: &ReadyBody| b.plain.len() + b.gzip.len() + b.br.len();
        if let Ok(g) = READY.read() {
            m.insert("poolAnswers".into(), line(g.1.len(), g.1.iter().map(|(k, b)| k.capacity() + body(b)).sum()));
            let plain: usize = g.1.values().map(|b| b.plain.len()).sum();
            m.insert("poolAnswersPlainCopies".into(), json!({ "entries": g.1.len(), "mb": memreport::mb(plain), "partOf": "poolAnswers" }));
        }
        if let Ok(g) = TTL_READY.read() {
            m.insert("feedAnswers".into(), line(g.len(), g.iter().map(|(k, (_, _, b))| k.capacity() + body(b)).sum()));
        }
        let pool_strings: usize = snap.pools.iter().map(|p| p.id.capacity() + p.project.capacity() + p.chain.capacity() + p.pair.capacity() + p.underlying_tokens.as_ref().map_or(0, |t| t.iter().map(|x| x.capacity() + 24).sum())).sum();
        m.insert("poolSnapshot".into(), line(snap.pools.len(), snap.pools.len() * std::mem::size_of::<pools::Pool>() + pool_strings));
        m.insert("yieldMarkets".into(), line(markets, markets * 600));
        if let Ok(g) = app.signed.lock() {
            m.insert("signedLinks".into(), line(g.len(), g.iter().map(|(k, v)| k.capacity() + v.len() * 120).sum()));
        }
        if let Ok(g) = app.limits.lock() {
            m.insert("rateLimitIps".into(), line(g.len(), g.iter().map(|(k, _)| k.capacity() + 48).sum()));
        }
        for (k, v) in walletcache::mem_stats().into_iter().chain(portfolio::mem_stats()).chain(stats::mem_stats()).chain(psx::store::mem_stats()) {
            m.insert(k.into(), v);
        }
        m.insert("tokenLogos".into(), logos::mem_stats());
        m.insert("fundingPast".into(), funding::mem_stats());
        m.insert("options".into(), options::mem_stats());
        m.insert("vaults".into(), vaults::mem_stats());
        if let Some((_, rows)) = poolsync::rows() {
            m.insert("poolRows".into(), line(rows.len(), rows.iter().map(memreport::value_bytes).sum()));
        }
        m.insert("ownRates".into(), ownrates::mem_stats());
        m.insert("siteSearch".into(), agentsearch::mem_stats());
        m.insert("psxAnswerParts".into(), psx::api_stocks::mem_stats());
        m.insert("v4Owners".into(), v4owners::mem_stats());
        m.insert("aeroStaking".into(), aerostaked::mem_stats());
        m.insert("psxAnswerCache".into(), edgecache::mem_stats());
        m.insert("psxBulkAnswers".into(), psx::api_market::bulk_mem_stats());
        m.insert("psxPageInputs".into(), psx::web::mem_stats());
        m.insert("contractAbis".into(), contracts::mem_stats());
        let (n, bytes) = rangeyield::smart::mem_stats();
        m.insert("smartLps".into(), line(n, bytes));
        m
    })
}

async fn health(State(app): State<App>) -> Response {
    match snapshot_now(&app).await {
        Some(s) => cleaned(&json!({ "memory": memory_report(&app, &s).await, "ok": true, "pools": s.pools.len(), "updatedAt": s.updated_at, "database": app.index.db.is_some(), "ipfs": crate::pumpmeta::pinata_auth().is_some(), "keys": { "blockscout": crate::keys::get("BLOCKSCOUT_API_KEY").is_some(), "alchemy": crate::keys::get("ALCHEMY_KEY").is_some(), "solana": crate::keys::get("SOLANA_RPC_URL").is_some(), "cdp": x402::cdp_on(), "rewards": crate::keys::get("REWARDS_PRIVATE_KEY").is_some() }, "rpc": rpcpool::summary(), "oneCall": onecall::status(), "rewards": rewards::health().await, "autoManage": autolp::health().await, "balances": btbbal::health().await, "inbox": inbox::health().await, "lastRun": lastrun::report() })),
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
        tools::legacy_definitions()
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

struct ReqMeta {
    ip: String,
    ua: String,
    origin: String,
    wallet: Option<String>,
    kind: &'static str,
}

fn req_meta(h: &HeaderMap, kind: &'static str, wallet: Option<String>) -> ReqMeta {
    let hdr = |k: &str| h.get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let origin = {
        let o = hdr("origin");
        if !o.is_empty() { o } else { hdr("referer") }
    };
    ReqMeta { ip: client_ip(h), ua: hdr("user-agent"), origin, wallet, kind }
}

/// An answer from a saved copy counts for the daily quests like a fresh one.
fn played(tool: &str, args: &Map<String, Value>) {
    if let Some(s) = registry_tools::find_by_legacy(tool) {
        rewards::track_tool_call(tool, registry_tools::track_of(s.group, s.read_only), args, &Value::Null);
    }
}

async fn run_rest(app: &App, tool: &str, args: Map<String, Value>, meta: &ReqMeta) -> Response {
    let Some(snap) = snapshot_now(app).await else {
        return rest_error(StatusCode::SERVICE_UNAVAILABLE, "warming_up", "The pool snapshot is still loading. Retry in a few seconds.");
    };
    let started = std::time::Instant::now();
    let client_lbl = format!("{} (REST)", stats::client_of(&meta.ua));
    let record = |ok: bool| {
        stats::record_caller(
            stats::CallerInfo {
                transport: "rest",
                kind: meta.kind,
                client: &client_lbl,
                wallet: meta.wallet.as_deref(),
                ip: &meta.ip,
                user_agent: &meta.ua,
                origin: &meta.origin,
            },
            tool,
            ok,
            started,
        );
    };
    // Repeated questions on the pool snapshot or periodic indexers: finished, pre-compressed Bytes in RAM.
    let cache_arg_key = || {
        let sorted: std::collections::BTreeMap<&String, &Value> = args.iter().collect();
        format!("{tool}{}", serde_json::to_string(&sorted).unwrap_or_default())
    };
    let ready_key = snapshot_pure(tool).then(|| {
        (Arc::as_ptr(&snap) as usize ^ snap.updated_at.unwrap_or(0.0).to_bits() as usize ^ snap.pools.len(), cache_arg_key())
    });
    if let Some((id, key)) = &ready_key && let Some(b) = READY.read().ok().filter(|g| g.0 == *id).and_then(|g| g.1.get(key).cloned()) {
        record(true);
        played(tool, &args);
        return send_ready(&b);
    }
    let ttl_key = (ready_key.is_none() && ttl_public_read(tool) && !args.contains_key("wallet")).then(cache_arg_key);
    if let Some(key) = &ttl_key
        && let Some(b) = TTL_READY
            .read()
            .ok()
            .and_then(|g| g.get(key).filter(|(t, generation, _)| ttl_ready_ok(tool, *t, *generation)).map(|(_, _, b)| b.clone()))
    {
        record(true);
        played(tool, &args);
        return send_ready(&b);
    }
    // The feed counter before the run: a feed that refreshes during it marks this answer stale, never fresh.
    let generation = feedgen::current();
    let result = run_tool(app, tool, &args).await;
    record(result.is_ok());
    match result {
        Ok(mut v) => {
            hints::note(tool, &args, &mut v);
            if let Some((id, key)) = ready_key {
                let b = Arc::new(ready_body(&v));
                if let Ok(mut g) = READY.write() {
                    if g.0 != id || g.1.len() >= 2_000 {
                        *g = (id, ReadyMap::new());
                    }
                    g.1.insert(key, b.clone());
                }
                send_ready(&b)
            } else if let Some(key) = ttl_key {
                let b = Arc::new(ready_body(&v));
                if let Ok(mut g) = TTL_READY.write() {
                    if g.len() >= 512 {
                        g.retain(|_, (t, _, _)| t.elapsed().as_secs() < 600);
                        if g.len() >= 512 {
                            g.clear();
                        }
                    }
                    g.insert(key, (std::time::Instant::now(), generation, b.clone()));
                }
                send_ready(&b)
            } else {
                json_response(StatusCode::OK, &v)
            }
        }
        Err(tools::ToolError(msg)) => {
            // The same codes the TypeScript API gives (src/lib/api/v1.ts callTool).
            // src/lib/api/v1.ts callTool: /not found|not in the BTB registry|No function/i is a 404.
            let lower = msg.to_lowercase();
            let not_found = lower.contains("not found") || lower.contains("not in the btb registry") || lower.contains("no function");
            let code = if not_found { "not_found" } else if msg.starts_with("Input validation error") { "invalid_arguments" } else { "tool_error" };
            rest_error_with(if not_found { StatusCode::NOT_FOUND } else { StatusCode::BAD_REQUEST }, code, &msg, hints::rest(tool, &args, &msg))
        }
    }
}

fn body_args(body: &Bytes) -> Map<String, Value> {
    serde_json::from_slice::<Value>(body).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default()
}

/// Calls a minute per IP without an API key, the same as btb.finance/api/v1.
/// 20 unless BTB_ANON_PER_MINUTE says otherwise (load tests).
static ANON_PER_MINUTE: std::sync::LazyLock<u32> = std::sync::LazyLock::new(|| std::env::var("BTB_ANON_PER_MINUTE").ok().and_then(|v| v.parse().ok()).unwrap_or(20));

fn minute_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 60).unwrap_or(0)
}

/// The secret Cloudflare adds to every request it passes on (header x-btb-edge, a Transform Rule in each zone). With
/// EDGE_SECRET set, the caller address Cloudflare names is only believed together with it: anyone can send
/// cf-connecting-ip straight to the server's own address. Without EDGE_SECRET the header is believed as it is.
static EDGE_SECRET: std::sync::LazyLock<Option<String>> = std::sync::LazyLock::new(|| std::env::var("EDGE_SECRET").ok().map(|s| s.trim().to_string()).filter(|s| s.len() >= 16));

/// Who is calling, for limits and the hashed caller records.
pub(crate) fn client_ip(h: &HeaderMap) -> String {
    one_line(caller_address(h, EDGE_SECRET.as_deref()))
}

/// One internet connection as one caller: an IPv6 line gets at least a /64 (billions of addresses), so only that part
/// counts. Otherwise changing the address on every call would escape every limit.
fn one_line(ip: String) -> String {
    match ip.parse::<std::net::IpAddr>().map(|a| a.to_canonical()) {
        Ok(std::net::IpAddr::V6(a)) => {
            let s = a.segments();
            format!("{}/64", std::net::Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
        }
        Ok(a) => a.to_string(),
        Err(_) => ip,
    }
}

fn caller_address(h: &HeaderMap, secret: Option<&str>) -> String {
    let get = |k: &str| h.get(k).and_then(|v| v.to_str().ok()).map(|s| s.split(',').next().unwrap_or("").trim().to_string()).filter(|s| !s.is_empty());
    if let Some(secret) = secret {
        let given = h.get("x-btb-edge").map(|v| v.as_bytes()).unwrap_or_default();
        let same = given.len() == secret.len() && given.iter().zip(secret.as_bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0;
        if !same {
            // Not through Cloudflare: nothing the caller wrote names it, so all such calls share one limit.
            return "direct".into();
        }
    }
    get("cf-connecting-ip").or_else(|| get("x-forwarded-for")).or_else(|| get("x-real-ip")).unwrap_or_else(|| "unknown".into())
}

tokio::task_local! {
    /// The address behind the request being answered, for limits deep inside a tool (alerts.rs).
    pub(crate) static CALLER_IP: String;
    /// Partner wallet or code for BTB Mining attribution (header, query param, or registered Origin/Referer).
    pub(crate) static CALLER_PARTNER: Option<String>;
    /// End-user EVM wallet for BTB Mining quest/level attribution (header, query param, or btb_wallet cookie).
    pub(crate) static CALLER_USER: Option<String>;
}

fn is_evm_addr(w: &str) -> bool {
    w.len() == 42 && w.starts_with("0x") && w[2..].chars().all(|c| c.is_ascii_hexdigit())
}

fn cookie_wallet(h: &HeaderMap) -> Option<String> {
    let c = h.get("cookie")?.to_str().ok()?;
    let w = c.split(';').filter_map(|p| p.trim().strip_prefix("btb_wallet=")).next()?.trim();
    is_evm_addr(w).then(|| w.to_lowercase())
}

fn query_param(query: Option<&str>, key: &str) -> Option<String> {
    query?.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        if k != key {
            return None;
        }
        let v = v.trim();
        (!v.is_empty()).then(|| v.to_string())
    })
}

async fn with_caller(req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let (ip, mut partner, origin, user) = {
        let h = req.headers();
        let ip = client_ip(h);
        let hdr = |k: &str| {
            h.get(k)
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
        };
        let q = req.uri().query();
        let partner = hdr("x-btb-partner").or_else(|| query_param(q, "partner"));
        let origin = if partner.is_none() { hdr("origin").or_else(|| hdr("referer")) } else { None };
        let user = hdr("x-btb-user")
            .filter(|w| is_evm_addr(w))
            .or_else(|| query_param(q, "wallet").filter(|w| is_evm_addr(w)))
            .or_else(|| cookie_wallet(h))
            .map(|w| w.to_lowercase());
        (ip, partner, origin, user)
    };
    if partner.is_none()
        && let Some(origin) = origin
    {
        partner = rewards::resolve_partner_domain(&origin).await;
    }
    let page = (req.method() == axum::http::Method::GET).then(|| req.uri().path().to_string());
    let run = async move {
        let r = next.run(req).await;
        // Pages come from saved copies, so the visit itself ticks the quest.
        if r.status().is_success() && let Some(p) = page {
            rewards::page_seen(&p);
        }
        r
    };
    CALLER_IP.scope(ip, CALLER_PARTNER.scope(partner, CALLER_USER.scope(user, run))).await
}

fn has_api_key(h: &HeaderMap, q: &HashMap<String, String>) -> bool {
    h.contains_key("authorization") || h.contains_key("x-api-key") || q.contains_key("api_key")
}

const KEY_PER_MINUTE: u32 = 120;
/// Free calls a minute from one address with any keys together: a second or third account behind the same address still
/// works in full, a pile of accounts made to multiply the free limit does not. Calls paid from a balance never count.
const KEYS_PER_ADDRESS_MINUTE: u32 = 360;
/// Sign page reports: one per signed step, so a person never comes near it.
const REPORTS_PER_MINUTE: u32 = 60;

/// The API key a request carries: x-api-key, Authorization: Bearer, or ?api_key=.
fn api_key_of(h: &HeaderMap, q: &HashMap<String, String>) -> Option<String> {
    h.get("x-api-key").and_then(|v| v.to_str().ok()).map(String::from)
        .or_else(|| h.get("authorization").and_then(|v| v.to_str().ok()).and_then(|a| a.strip_prefix("Bearer ").map(String::from)))
        .or_else(|| q.get("api_key").cloned())
        .map(|k| k.trim().to_string())
}

/// Counts one call against a per minute limit for `id`; Err(seconds to wait) when over it.
fn take_limited(app: &App, id: &str, limit: u32) -> Result<(u32, u64), u64> {
    let now = minute_now();
    let mut m = app.limits.lock().map_err(|_| 1u64)?;
    let e = m.entry(id.to_string()).or_insert((now, 0));
    if e.0 != now {
        *e = (now, 0);
    }
    if e.1 >= limit {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        return Err(60 - secs % 60);
    }
    e.1 += 1;
    Ok((limit - e.1, (now + 1) * 60))
}

/// The free limits of a call with a key: the account's own, then all keys of the caller's address together.
fn take_keyed(app: &App, wallet: &str, ip: &str) -> Result<(), (u64, String)> {
    take_limited(app, &format!("key:{wallet}"), KEY_PER_MINUTE).map_err(|w| (w, format!("This key's free limit of {KEY_PER_MINUTE} calls a minute is reached")))?;
    take_limited(app, &format!("keys:{ip}"), KEYS_PER_ADDRESS_MINUTE).map_err(|w| (w, format!("The free limit of {KEYS_PER_ADDRESS_MINUTE} calls a minute for all keys used from one address is reached")))?;
    Ok(())
}

/// A call with a BTB Data key (btb_...): paid from the balance when it covers the price (no rate limit), else free at
/// the key's rate limit, then 402 with the ways to pay.
async fn rest_keyed(app: App, key: &str, tool: &str, rename: &'static [(&'static str, &'static str)], path: HashMap<String, String>, mut q: HashMap<String, String>, body: Option<Bytes>, url: &str, headers: &HeaderMap) -> Response {
    q.remove("api_key");
    let Some(acct) = accounts::get_by_key(&app, key).await else {
        return rest_error(StatusCode::UNAUTHORIZED, "bad_key", "Unknown API key. Sign in at /account to see or make yours.");
    };
    let cost = (x402::price(tool) * 1_000_000.0).round() as i64;
    let paid = cost > 0 && acct.balance >= cost;
    if !paid && let Err((wait, why)) = take_keyed(&app, &acct.wallet, &client_ip(headers)) {
        // A free tool has no price to pay, so its only way on is to wait.
        if cost == 0 {
            let mut r = rest_error(StatusCode::TOO_MANY_REQUESTS, "rate_limited", &format!("{why}. Retry in {wait}s."));
            r.headers_mut().insert("retry-after", wait.into());
            return r;
        }
        let mut r = x402::payment_required(&app.http, tool, url, &format!("{why} and this account's balance is empty: top up at /account, retry in {wait}s, or pay for this call with x402.")).await;
        r.headers_mut().insert("retry-after", wait.into());
        return r;
    }
    let meta = req_meta(headers, "key", Some(acct.wallet.clone()));
    let mut r = follow::as_owner(&acct.wallet, rest_inner(app.clone(), tool, rename, path, q, body, &meta)).await;
    if r.status().is_success() {
        let charged = accounts::charge(&app.index.db, &acct.wallet, tool, if paid { cost } else { 0 }).await;
        if charged && paid && cost > 0 {
            stats::record_paid(tool, cost as f64 / 1e6, "key");
        }
        let left = acct.balance - if charged { cost } else { 0 };
        if let Ok(v) = format!("{:.6}", left as f64 / 1e6).parse() {
            r.headers_mut().insert("x-btb-balance-usd", v);
        }
    }
    r
}

/// One REST route: path parameters, then the query string, then (POST) the JSON body, as the TypeScript API merges them.
/// Calls with a BTB account key are paid from the account's balance; any other key is refused.
async fn rest(app: App, tool: &str, rename: &'static [(&'static str, &'static str)], path: HashMap<String, String>, q: HashMap<String, String>, body: Option<Bytes>, headers: HeaderMap, _method: axum::http::Method, uri: axum::http::Uri) -> Response {
    if let Some(key) = api_key_of(&headers, &q).filter(|k| k.starts_with("btb_") || k.starts_with("pl_live_")) {
        let url = format!("{}{}", base_url(&headers), uri.path().to_string());
        return rest_keyed(app, &key, tool, rename, path, q, body, &url, &headers).await;
    }
    if has_api_key(&headers, &q) {
        return rest_error(StatusCode::UNAUTHORIZED, "invalid_api_key", "This API key is not recognised. Create a key on your BTB account page.");
    }
    let url = format!("{}{}", base_url(&headers), uri.path_and_query().map(|p| p.as_str()).unwrap_or(""));
    // A receipt from a paid call answers the same call again for free for five minutes.
    let call = x402::call_key(tool, &path, &q, body.as_deref());
    if x402::reread_ok(&headers, call) {
        let meta = req_meta(&headers, "x402", None);
        return rest_inner(app, tool, rename, path, q, body, &meta).await;
    }
    // Paid with x402: no rate limit; charged only when the tool answered.
    if let Some(payment) = x402::payment_of(&headers) && x402::price(tool) > 0.0 {
        let verified = match x402::verify(&app.http, tool, &url, &payment).await {
            Ok(v) => v,
            Err(e) => return x402::payment_required(&app.http, tool, &url, &e).await,
        };
        let meta = req_meta(&headers, "x402", None);
        let mut r = rest_inner(app.clone(), tool, rename, path, q, body, &meta).await;
        if r.status().is_success() {
            match x402::settle(&app.http, &verified).await {
                Ok(s) => {
                    x402::attach_settlement(&mut r, &s);
                    x402::attach_receipt(&mut r, call);
                    stats::record_paid(tool, x402::price(tool), "x402");
                }
                Err(e) => return x402::payment_required(&app.http, tool, &url, &e).await,
            }
        }
        return r;
    }
    let (remaining, reset) = match take_limited(&app, &client_ip(&headers), *ANON_PER_MINUTE) {
        Ok(x) => x,
        Err(wait) if x402::price(tool) > 0.0 => {
            let mut r = x402::payment_required(&app.http, tool, &url, &format!("Free limit of {} calls a minute reached: retry in {wait}s for free, pay for this call with x402 (USDC on Base, Polygon, Arbitrum or Solana), or use a key (sign in at /account).", *ANON_PER_MINUTE)).await;
            r.headers_mut().insert("retry-after", wait.into());
            return r;
        }
        Err(wait) => {
            let mut r = rest_error(StatusCode::TOO_MANY_REQUESTS, "rate_limited", &format!("Limit of {} calls a minute reached. Retry in {wait}s, or get a free key at /account for {KEY_PER_MINUTE} a minute.", *ANON_PER_MINUTE));
            r.headers_mut().insert("retry-after", wait.into());
            r.headers_mut().insert("x-ratelimit-limit", (*ANON_PER_MINUTE).into());
            r.headers_mut().insert("x-ratelimit-remaining", 0u32.into());
            return r;
        }
    };
    let meta = req_meta(&headers, "rest", None);
    let mut r = rest_inner(app, tool, rename, path, q, body, &meta).await;
    r.headers_mut().insert("x-ratelimit-limit", (*ANON_PER_MINUTE).into());
    r.headers_mut().insert("x-ratelimit-remaining", remaining.into());
    r.headers_mut().insert("x-ratelimit-reset", reset.into());
    r
}

async fn rest_inner(app: App, tool: &str, rename: &'static [(&'static str, &'static str)], path: HashMap<String, String>, q: HashMap<String, String>, body: Option<Bytes>, meta: &ReqMeta) -> Response {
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
    run_rest(&app, tool, a, meta).await
}

/// Every REST route and the tool behind it, recorded as the routes are registered (GET /api/v1 lists them).
static REST_ROUTES: std::sync::LazyLock<std::sync::Mutex<Vec<(&'static str, &'static str, Vec<(&'static str, &'static str)>)>>> = std::sync::LazyLock::new(Default::default);

macro_rules! route_tool {
    ($router:expr_2021, $path:literal, $tool:literal, $rename:expr_2021) => {{
        REST_ROUTES.lock().unwrap().push(($path, $tool, $rename.iter().map(|(a, b): &(&'static str, &'static str)| (*a, *b)).collect()));
        $router.route(
            $path,
            get(|State(app): State<App>, Path(p): Path<HashMap<String, String>>, Query(q): Query<HashMap<String, String>>, h: HeaderMap, m: axum::http::Method, u: axum::http::Uri| async move {
                let enc = h.get("accept-encoding").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
                ACCEPT_ENCODING.scope(enc, rest(app, $tool, $rename, p, q, None, h, m, u)).await
            })
            .post(|State(app): State<App>, Path(p): Path<HashMap<String, String>>, Query(q): Query<HashMap<String, String>>, h: HeaderMap, m: axum::http::Method, u: axum::http::Uri, body: Bytes| async move {
                let enc = h.get("accept-encoding").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
                ACCEPT_ENCODING.scope(enc, rest(app, $tool, $rename, p, q, Some(body), h, m, u)).await
            }),
        )
    }};
}

pub(crate) fn rest_route_list() -> Vec<(&'static str, &'static str, Vec<(&'static str, &'static str)>)> {
    REST_ROUTES.lock().unwrap().clone()
}

/// The REST catalog (each route, its tool, renamed parameters), the MCP address and the limits, for `base`.
fn rest_catalog(base: &str) -> Value {
    let routes: Vec<Value> = REST_ROUTES.lock().unwrap().iter().map(|(path, tool, rename)| json!({
        "path": path, "methods": ["GET", "POST"], "tool": tool,
        "pathParams": path.split('/').filter_map(|seg| seg.strip_prefix('{').and_then(|x| x.strip_suffix('}'))).map(|p| rename.iter().find(|(a, _)| *a == p).map(|(_, b)| *b).unwrap_or(p)).collect::<Vec<_>>(),
        "renamed": rename.iter().map(|(a, b)| json!({ "param": a, "toolArgument": b })).collect::<Vec<_>>(),
    })).collect();
    json!({
        // The server's root answers MCP (POST); /api/mcp stays for clients set up with it.
        "name": "BTB API", "base": format!("{base}/api/v1"), "mcp": base.to_string(), "mcpAlso": format!("{base}/api/mcp"),
        "howToCall": "GET with tool arguments as query parameters (path parameters fill the rest), or POST a JSON body of arguments. Every route answers with the same JSON the MCP tool returns. Any MCP tool can also be called directly at GET/POST /api/v1/tools/{name}.",
        "limits": { "anonymousPerMinute": *ANON_PER_MINUTE, "withFreeKeyPerMinute": KEY_PER_MINUTE, "allKeysFromOneAddressPerMinute": KEYS_PER_ADDRESS_MINUTE, "getAKey": format!("Sign in at {base}/account") },
        "routes": routes,
        "tools": "MCP tools/list at the mcp address describes every tool and its arguments.",
    })
}

/// This server's public address as the request names it (http only for localhost).
pub(crate) fn base_url(h: &HeaderMap) -> String {
    let host = h.get("host").and_then(|v| v.to_str().ok()).unwrap_or("btbmcp.app.runonflux.io");
    if host.starts_with("localhost") || host.starts_with("127.") { format!("http://{host}") } else { format!("https://{host}") }
}

/// GET /api/v1: the REST catalog.
async fn api_index(h: HeaderMap) -> Response {
    json_response(StatusCode::OK, &rest_catalog(&base_url(&h)))
}

fn rest_routes(r: Router<App>) -> Router<App> {
    let r = route_tool!(r, "/api/v1/solana/swap", "build_swap", &[]);
    let r = route_tool!(r, "/api/v1/pools", "top_pools", &[]);
    let r = route_tool!(r, "/api/v1/pools/search", "search_pools", &[("q", "query")]);
    let r = route_tool!(r, "/api/v1/pools/best", "best_pools_for", &[]);
    let r = route_tool!(r, "/api/v1/pools/where", "where_to_lp", &[]);
    let r = route_tool!(r, "/api/v1/pools/compare", "compare_pools", &[]);
    let r = route_tool!(r, "/api/v1/safe/{chain}/{address}", "safe_audit", &[]);
    let r = route_tool!(r, "/api/v1/wallet/approvals/{chain}/{wallet}", "wallet_approvals", &[]);
    let r = route_tool!(r, "/api/v1/perps", "perp_markets", &[]);
    let r = route_tool!(r, "/api/v1/perps/positions/{wallet}", "perp_positions", &[]);
    let r = route_tool!(r, "/api/v1/perps/history/{wallet}", "perp_history", &[]);
    let r = route_tool!(r, "/api/v1/screen/{address}", "address_screen", &[]);
    let r = route_tool!(r, "/api/v1/tokens/{chain}/{token}/holders", "token_holders", &[]);
    let r = route_tool!(r, "/api/v1/predictions", "prediction_markets", &[]);
    let r = route_tool!(r, "/api/v1/protocols/tvl", "protocol_tvl", &[]);
    let r = route_tool!(r, "/api/v1/stablecoins", "stablecoin_flows", &[]);
    let r = route_tool!(r, "/api/v1/hacks", "defi_hacks", &[]);
    let r = route_tool!(r, "/api/v1/market-now", "market_now", &[]);
    let r = route_tool!(r, "/api/v1/gas", "gas_prices", &[]);
    let r = route_tool!(r, "/api/v1/resolve/{name}", "resolve_name", &[]);
    let r = route_tool!(r, "/api/v1/sentiment", "market_sentiment", &[]);
    let r = route_tool!(r, "/api/v1/pools/{chain}/{pool}", "pool_details", &[]);
    let r = route_tool!(r, "/api/v1/pools/{chain}/{pool}/earnings", "estimate_lp_earnings", &[]);
    let r = route_tool!(r, "/api/v1/pools/{chain}/{pool}/link", "add_liquidity_link", &[]);
    let r = route_tool!(r, "/api/v1/plan", "lp_plan", &[]);
    let r = route_tool!(r, "/api/v1/dexes", "dex_summary", &[]);
    let r = route_tool!(r, "/api/v1/prices/{chain}", "token_price", &[]);
    let r = route_tool!(r, "/api/v1/prices/{chain}/{token}", "token_price", &[]);
    let r = route_tool!(r, "/api/v1/pool-price/{chain}/{pool}", "pool_price", &[]);
    let r = route_tool!(r, "/api/v1/price/list", "price_list", &[("q", "query")]);
    let r = route_tool!(r, "/api/v1/price/{symbol}", "price", &[]);
    let r = route_tool!(r, "/api/v1/chains", "chain_summary", &[]);
    let r = route_tool!(r, "/api/v1/chains/{chain}", "chain_summary", &[]);
    let r = route_tool!(r, "/api/v1/yield", "compare_yield", &[]);
    let r = route_tool!(r, "/api/v1/vaults", "find_vaults", &[]);
    let r = route_tool!(r, "/api/v1/protocols", "list_protocols", &[]);
    let r = route_tool!(r, "/api/v1/protocols/{protocol}", "get_protocol", &[]);
    let r = route_tool!(r, "/api/v1/tokens/{chain}/{token}/quick-check", "quick_token_check", &[]);
    let r = route_tool!(r, "/api/v1/bridge/status/{hash}", "bridge_status", &[]);
    let r = route_tool!(r, "/api/v1/lending", "lending_rates", &[]);
    let r = route_tool!(r, "/api/v1/rwa", "rwa_tokens", &[]);
    let r = route_tool!(r, "/api/v1/staking", "staking_rates", &[]);
    let r = route_tool!(r, "/api/v1/tx/{chain}/{hash}", "tx_status", &[]);
    let r = route_tool!(r, "/api/v1/tokens/find", "find_token", &[("q", "query")]);
    let r = r
        .route("/api/v1/tokens/popular", get(api_tokens_popular))
        .route("/api/v1/tokens/catalog", get(api_tokens_catalog))
        .route("/api/v1/bridge/chains", get(api_bridge_chains))
        .route("/api/v1/webhooks", get(api_webhooks).post(api_webhooks))
        .route("/api/v1/webhooks/{id}", axum::routing::delete(api_webhooks_delete))
        .route("/api/v1/alerts", get(api_alerts_list).post(api_alerts_create))
        .route("/api/v1/alerts/{id}", axum::routing::delete(api_alerts_delete))
        .route("/api/v1/alerts/telegram", post(api_alerts_telegram).delete(api_alerts_telegram_off))
        .route("/api/v1/tools", get(api_tools_list))
        .route("/api/v1/tools/{name}", get(api_tool_get).post(api_tool_post))
        .route("/api/x402/{name}", get(x402_tool_get).post(x402_tool_post))
        .route("/api/x402/price/{symbol}", get(x402_price_get));
    let r = route_tool!(r, "/api/v1/quote", "quote_swap", &[]);
    let r = route_tool!(r, "/api/v1/sign/status", "sign_status", &[]);
    let r = route_tool!(r, "/api/v1/safe/queue", "safe_queue", &[]);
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
    let r = route_tool!(r, "/api/v1/wallets/{address}/pnl", "wallet_pnl", &[("address", "wallet")]);
    let r = route_tool!(r, "/api/v1/wallets/{address}/activity", "wallet_activity", &[("address", "wallet")]);
    let r = route_tool!(r, "/api/v1/wallets/{address}/loan-health", "loan_health", &[("address", "wallet")]);
    let r = route_tool!(r, "/api/v1/wallets/{address}/crash-test", "crash_test", &[("address", "wallet")]);
    let r = route_tool!(r, "/api/v1/wallets/{address}/auto-manage", "auto_manage_status", &[]);
    let r = route_tool!(r, "/api/v1/auto-manage/setup", "auto_manage_setup", &[]);
    let r = route_tool!(r, "/api/v1/borrow", "borrow_options", &[]);
    let r = route_tool!(r, "/api/v1/pools/range-sim", "lp_range_sim", &[]);
    let r = route_tool!(r, "/api/v1/simulate", "lp_range_sim", &[]);
    let r = route_tool!(r, "/api/v1/pools/lp-history", "lp_history", &[]);
    let r = route_tool!(r, "/api/v1/merkl", "merkl_incentives", &[]);
    let r = route_tool!(r, "/api/v1/pendle", "pendle_markets", &[]);
    let r = route_tool!(r, "/api/v1/smart-lps", "smart_lps", &[]);
    let r = route_tool!(r, "/api/v1/aero/allocate", "aero_allocate", &[]);
    let r = route_tool!(r, "/api/v1/aero/positions/{wallet}", "aero_positions", &[("wallet", "wallet")]);
    let r = route_tool!(r, "/api/v1/aero/staked-yield", "staked_yield", &[]);
    let r = route_tool!(r, "/api/v1/btb/rewards", "btb_rewards", &[]);
    let r = route_tool!(r, "/api/v1/contracts/{chain}/{address}/abi", "get_abi", &[]);
    let r = route_tool!(r, "/api/v1/contracts/read", "read_contract", &[]);
    let r = route_tool!(r, "/api/v1/tx/explain", "explain_tx", &[]);
    let r = route_tool!(r, "/api/v1/build/swap", "build_swap", &[]);
    let r = route_tool!(r, "/api/v1/build/sell-many", "build_sell_many", &[]);
    let r = route_tool!(r, "/api/v1/build/sell-many-status", "sell_many_status", &[]);
    let r = route_tool!(r, "/api/v1/build/add-liquidity", "build_add_liquidity", &[]);
    let r = route_tool!(r, "/api/v1/build/zap-liquidity", "build_zap_liquidity", &[]);
    let r = route_tool!(r, "/api/v1/build/manage-position", "build_manage_position", &[]);
    let r = route_tool!(r, "/api/v1/build/auto-manage", "build_auto_manage", &[]);
    let r = route_tool!(r, "/api/v1/wallets/{address}/position", "position_details", &[("address", "wallet")]);
    let r = route_tool!(r, "/api/v1/build/lend", "build_lend", &[]);
    let r = route_tool!(r, "/api/v1/build/withdraw", "build_withdraw", &[]);
    let r = route_tool!(r, "/api/v1/build/borrow", "build_borrow", &[]);
    let r = route_tool!(r, "/api/v1/build/repay", "build_repay", &[]);
    let r = route_tool!(r, "/api/v1/build/pendle", "build_pendle", &[]);
    let r = route_tool!(r, "/api/v1/options", "options_markets", &[]);
    let r = route_tool!(r, "/api/v1/wallets/{address}/options", "option_positions", &[("address", "wallet")]);
    let r = route_tool!(r, "/api/v1/build/option", "build_option", &[]);
    let r = route_tool!(r, "/api/v1/build/morpho-loan", "build_morpho_loan", &[]);
    let r = route_tool!(r, "/api/v1/build/vault-deposit", "build_vault_deposit", &[]);
    let r = route_tool!(r, "/api/v1/build/vault-withdraw", "build_vault_withdraw", &[]);
    let r = route_tool!(r, "/api/v1/build/bridge", "build_bridge", &[]);
    let r = route_tool!(r, "/api/v1/build/bridge-and-zap", "build_bridge_and_zap", &[]);
    let r = route_tool!(r, "/api/v1/build/merkl-claim", "build_merkl_claim", &[]);
    let r = route_tool!(r, "/api/v1/build/tx", "build_tx", &[]);
    let r = route_tool!(r, "/api/v1/tokens/{chain}/{token}/safety", "token_safety", &[]);
    let r = route_tool!(r, "/api/v1/tokens/{chain}/{token}/scan", "token_scan", &[]);
    r.route("/api/v1/{group}/{action}", get(api_group_get).post(api_group_post))
}

/// Any path with no route.
async fn no_route(uri: axum::http::Uri, h: HeaderMap) -> Response {
    if let Some(to) = web::without_last_slash(&uri) {
        return (StatusCode::MOVED_PERMANENTLY, [("location", to)]).into_response();
    }
    if !uri.path().starts_with("/api") && web::lost_page::wants_page(&h) {
        return web::lost_page::page();
    }
    let fix = uri.path().strip_prefix("/api/").and_then(|p| hints::unknown(p.trim_start_matches("v1/")));
    rest_error_with(StatusCode::NOT_FOUND, "not_found", "Not found. This server answers /api/mcp, /api/v1 and the btb.finance pages.", fix)
}

// ---- MCP (JSON-RPC over POST, JSON responses) ----

async fn mcp_get(h: HeaderMap) -> Response {
    // A person who opens the address in a browser gets the page that says how to connect.
    let accept = h.get("accept").and_then(|v| v.to_str().ok()).unwrap_or("");
    if accept.contains("text/html") && !accept.contains("text/event-stream") {
        return (StatusCode::FOUND, [("location", "/developers#connect"), ("cache-control", "no-store"), ("vary", "accept")]).into_response();
    }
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
    if !is_error && v.is_object() {
        r["structuredContent"] = v.clone();
    }
    if is_error {
        r["isError"] = json!(true);
    }
    r
}

fn mcp_server_info() -> Value {
    json!({
        "name": "btb-finance",
        "title": "BTB Finance",
        "version": "1.1.0",
        "websiteUrl": pools::SITE,
        "icons": [{ "src": "https://btb.finance/logo.png", "mimeType": "image/png", "sizes": ["192x192"] }],
    })
}

fn mcp_capabilities() -> Value {
    json!({
        "tools": { "listChanged": false },
        "prompts": { "listChanged": false },
        "resources": { "subscribe": false, "listChanged": false },
    })
}

fn mcp_prompts_list() -> Value {
    json!([
        {
            "name": "play-mining",
            "title": "Play BTB Mining and get today's update",
            "description": "Plays today's BTB Mining for a wallet and tells what is new: market, hacks, the wallet, and where coins earn more.",
            "arguments": [{ "name": "wallet", "description": "0x EVM wallet address", "required": true }]
        },
        {
            "name": "audit-wallet",
            "title": "Audit wallet portfolio & LP health",
            "description": "Full wallet audit: token balances, LP positions, out-of-range warnings, unclaimed fees, and projected monthly fee income.",
            "arguments": [{ "name": "wallet", "description": "0x EVM wallet address", "required": true }]
        },
        {
            "name": "best-yield",
            "title": "Find best safe yield",
            "description": "Compare lending, Morpho vaults, Pendle fixed rates, and LP pools for a token across all chains.",
            "arguments": [
                { "name": "token", "description": "Token symbol (default USDC)", "required": false },
                { "name": "amountUsd", "description": "Deposit size in USD (default 1000)", "required": false }
            ]
        },
        {
            "name": "find-lp-pool",
            "title": "Find & simulate best LP pool",
            "description": "Find top liquid, low-risk LP pools on a chain and simulate ±2%, ±5%, and ±20% range widths.",
            "arguments": [
                { "name": "chain", "description": "Chain name (e.g. base, arbitrum, robinhood)", "required": false },
                { "name": "token", "description": "Token to pair (e.g. USDC, WETH)", "required": false },
                { "name": "amountUsd", "description": "Position size in USD (default 1000)", "required": false }
            ]
        },
        {
            "name": "token-safety-check",
            "title": "Check if a token is safe to buy",
            "description": "Run honeypot, buy/sell tax, liquidity, holder concentration, and contract verification checks.",
            "arguments": [
                { "name": "chain", "description": "Chain name (e.g. base, ethereum, solana)", "required": true },
                { "name": "token", "description": "Token symbol or contract/mint address", "required": true }
            ]
        },
        {
            "name": "bridge-and-zap",
            "title": "Bridge across chains & deposit into LP",
            "description": "Move funds from any of LI.FI's EVM chains directly into a target liquidity pool.",
            "arguments": [
                { "name": "fromChain", "description": "Source chain (e.g. arbitrum, scroll, base)", "required": true },
                { "name": "tokenIn", "description": "Token to bridge (e.g. USDC, ETH)", "required": true },
                { "name": "amount", "description": "Amount in whole units", "required": true },
                { "name": "pool", "description": "Target pool key (e.g. base:0x...)", "required": true },
                { "name": "wallet", "description": "0x wallet address", "required": true }
            ]
        }
    ])
}

fn mcp_prompt_get(name: &str, args: &Map<String, Value>) -> Option<Value> {
    let g = |k: &str, def: &str| args.get(k).and_then(|v| v.as_str()).filter(|s| !s.is_empty()).unwrap_or(def).to_string();
    let (desc, text) = match name {
        "play-mining" => {
            let w = g("wallet", "<wallet>");
            ("BTB Mining and today's update", format!("Play today's BTB Mining for wallet {w}: call manage with action mining and do=checkin, then make the calls in dailyUpdate. Tell me what is new in plain words: market, hacks, my wallet, and where my coins could earn more, with the numbers and what I can do about it. Show me the market, then ask me for my Market Call. Open the chest when three quests are done, and finish with what I earned and what the next level needs."))
        }
        "audit-wallet" => {
            let w = g("wallet", "<wallet>");
            ("Wallet audit", format!("Audit wallet {w}: call wallet_overview, wallet_pnl, and loan_health. Summarize total net worth, out-of-range LP positions, unclaimed fees, projected monthly fee income, and any risks."))
        }
        "best-yield" => {
            let tok = g("token", "USDC");
            let amt = g("amountUsd", "1000");
            ("Best yield comparison", format!("Compare the best safe yields for ${amt} of {tok}: call compare_yield(token=\"{tok}\") and best_pools_for(token=\"{tok}\", amountUsd={amt}). Present top 5 options ranked by risk-adjusted return."))
        }
        "find-lp-pool" => {
            let ch = g("chain", "base");
            let tok = g("token", "USDC");
            let amt = g("amountUsd", "1000");
            ("Find and simulate LP pool", format!("Find the best LP pool for ${amt} of {tok} on {ch} using best_pools_for, then run lp_range_sim on the top pool to compare ±2%, ±5%, and ±20% ranges."))
        }
        "token-safety-check" => {
            let ch = g("chain", "base");
            let tok = g("token", "<token>");
            ("Token safety check", format!("Check whether {tok} on {ch} is safe to buy: call quick_token_check and token_safety, and report verdict, taxes, liquidity, and any red flags."))
        }
        "bridge-and-zap" => {
            let fc = g("fromChain", "arbitrum");
            let ti = g("tokenIn", "USDC");
            let amt = g("amount", "100");
            let pool = g("pool", "<pool>");
            let w = g("wallet", "<wallet>");
            ("Bridge and zap", format!("Call build_bridge_and_zap with fromChain=\"{fc}\", tokenIn=\"{ti}\", amount=\"{amt}\", pool=\"{pool}\", wallet=\"{w}\". Present the Stage 1 bridge quote, signLink + QR code, and Stage 2 deposit summary."))
        }
        _ => return None,
    };
    Some(json!({
        "description": desc,
        "messages": [{ "role": "user", "content": { "type": "text", "text": text } }]
    }))
}

fn mcp_resources_list() -> Value {
    json!([
        { "uri": "btb://chains", "name": "Indexed DeFi chains", "description": "Live chain list with pool counts, TVL, and median APRs.", "mimeType": "application/json" },
        { "uri": "btb://bridge/chains", "name": "LI.FI bridge chains", "description": "All mainnet EVM chains supported for cross-chain bridging.", "mimeType": "application/json" },
        { "uri": "btb://protocols", "name": "Verified DeFi protocols", "description": "Every protocol in BTB's contract registry.", "mimeType": "application/json" },
        { "uri": "btb://pricing", "name": "API & x402 pricing", "description": "Free tier limits and per-tool USDC pricing.", "mimeType": "application/json" },
        { "uri": "btb://llms.txt", "name": "BTB Agent Guide (llms.txt)", "description": "Plain-text guide to using BTB Finance tools and endpoints.", "mimeType": "text/plain" }
    ])
}

async fn mcp_resource_read(app: &App, uri: &str) -> Option<Value> {
    let (mime, text) = match uri {
        "btb://chains" => {
            let v = run_tool(app, "chain_summary", &Map::new()).await.ok()?;
            ("application/json", pretty(&v))
        }
        "btb://bridge/chains" => {
            let list = crosschain::all(&app.http).await;
            let chains: Vec<Value> = list.iter().map(|c| json!({ "id": c.id, "type": crosschain::kind(c.id).vm(), "key": c.key, "name": c.name, "nativeSymbol": c.native_symbol })).collect();
            ("application/json", pretty(&json!({ "count": chains.len(), "chains": chains })))
        }
        "btb://protocols" => {
            let v = run_tool(app, "list_protocols", &Map::new()).await.ok()?;
            ("application/json", pretty(&v))
        }
        "btb://pricing" => ("application/json", pretty(&x402::pricing_json(&app.http).await)),
        "btb://llms.txt" => ("text/plain", include_str!("../assets/llms.txt").to_string()),
        _ => return None,
    };
    Some(json!({ "contents": [{ "uri": uri, "mimeType": mime, "text": text }] }))
}

/// `GET /.well-known/ard.json`: Agentic Resource Discovery (ARD v0.91) manifest.
/// What the Safe app reads to open BTB as a Safe App. It asks next to the address it opens, so sign links have it too.
async fn safe_manifest() -> Response {
    (StatusCode::OK, [("content-type", "application/json"), ("access-control-allow-origin", "*")], json!({ "name": "BTB Finance", "description": "Use BTB with your Safe: pools, swaps, deposits, loans and claims, each one checked before you sign.", "iconPath": "logo.png" }).to_string()).into_response()
}
async fn ard_manifest_json(h: HeaderMap) -> Response {
    let base = base_url(&h);
    json_response(StatusCode::OK, &json!({
        "specVersion": "0.91",
        "host": {
            "displayName": "BTB Finance",
            "identifier": "btb.finance"
        },
        "entries": [
            {
                "identifier": "urn:air:btb.finance:mcp:defi",
                "displayName": "BTB Finance MCP Server",
                "type": "application/json",
                "url": format!("{base}/mcp"),
                "description": "Streamable HTTP MCP server with grouped DeFi tools and find_tool discovery across 50+ chains.",
                "representativeQueries": [
                    "What is the best place to earn USDC yield today?",
                    "Find top WETH-USDC liquidity pools on Base",
                    "Show live crypto funding rate arbitrage opportunities",
                    "Check wallet portfolio, DeFi positions, and token approvals"
                ]
            },
            {
                "identifier": "urn:air:btb.finance:openapi:rest",
                "displayName": "BTB Finance OpenAPI 3.0 Spec",
                "type": "application/json",
                "url": format!("{base}/openapi.json"),
                "description": "Machine-readable REST API specification for all BTB Finance endpoints.",
                "representativeQueries": [
                    "Fetch OpenAPI schema for BTB DeFi REST endpoints",
                    "Call multi-chain liquidity pool and yield APIs over REST"
                ]
            },
            {
                "identifier": "urn:air:btb.finance:llms:guide",
                "displayName": "BTB Finance llms.txt",
                "type": "text/plain",
                "url": format!("{base}/llms.txt"),
                "description": "Concise guide for AI agents covering MCP, REST, live yield pages, and transaction signing.",
                "representativeQueries": [
                    "How do AI agents connect to BTB Finance?",
                    "List BTB Finance DeFi data endpoints and MCP tools"
                ]
            },
            {
                "identifier": "urn:air:btb.finance:a2a:agent-card",
                "displayName": "BTB Finance A2A Agent Card",
                "type": "application/json",
                "url": format!("{base}/.well-known/agent-card.json"),
                "description": "Agent-to-Agent discovery card and x402 payment metadata.",
                "representativeQueries": [
                    "Discover BTB Finance A2A agent capabilities and x402 pricing",
                    "Check BTB Finance agent authentication and rate limits"
                ]
            }
        ]
    }))
}

/// `GET /.well-known/ai-catalog.json`: domain-level AI & agent discovery catalog.
async fn ai_catalog_json(h: HeaderMap) -> Response {
    let base = base_url(&h);
    json_response(StatusCode::OK, &json!({
        "name": "BTB Finance",
        "description": "Free multi-chain DeFi API & MCP server (DeBank, Moralis & Zerion alternative).",
        "mcp": format!("{base}/.well-known/mcp.json"),
        "openapi": format!("{base}/openapi.json"),
        "llms": format!("{base}/llms.txt"),
        "llmsFull": format!("{base}/llms-full.txt"),
        "agentCard": format!("{base}/.well-known/agent-card.json"),
        "agentCardLegacy": format!("{base}/.well-known/agent.json"),
        "x402": format!("{base}/.well-known/x402.json"),
        "pricing": format!("{base}/api/v1/pricing"),
        "docs": format!("{base}/developers"),
        "alternatives": format!("{base}/alternatives"),
    }))
}

/// `GET /.well-known/ai-plugin.json`: ChatGPT / OpenAI Actions discovery manifest.
async fn ai_plugin_json(h: HeaderMap) -> Response {
    let base = base_url(&h);
    json_response(StatusCode::OK, &json!({
        "schema_version": "v1",
        "name_for_human": "BTB Finance DeFi API",
        "name_for_model": "btb_finance",
        "description_for_human": "Free multi-chain DeFi data, wallet portfolios, LP positions, liquidity pools, 2 KB token logos, swaps, LI.FI bridging, and alerts.",
        "description_for_model": "Query live multi-chain DeFi data across 50+ EVM chains and Solana: wallet portfolios, LP positions and P&L, wash-filtered liquidity pools, popular tokens and compressed logos, lending rates, swap quotes, LI.FI bridges, alerts, and unsigned dry-run transactions. Permanent free tier (120 req/min with free API key).",
        "auth": { "type": "none" },
        "api": { "type": "openapi", "url": format!("{base}/openapi.json") },
        "logo_url": format!("{base}/logo-512.png"),
        "contact_email": "hello@btb.finance",
        "legal_info_url": "https://btb.finance/terms"
    }))
}

/// `GET /.well-known/agent.json` & `/.well-known/agent-card.json`: A2A + x402 agent discovery card for
/// Gemini, Virtuals ACP, OpenServ, Questflow, Daydreams, Kite AI, BlockRun, and autonomous agents.
async fn a2a_agent_card(h: HeaderMap) -> Response {
    let base = base_url(&h);
    let body = Bytes::from(serde_json::to_vec(&json!({
        "name": "BTB Finance",
        "description": "Multi-chain DeFi intelligence, wash-filtered liquidity pools, wallet portfolios, yields, RWAs, and dry-run unsigned transaction builders across 50+ EVM chains and Solana (tools via MCP, REST, and x402).",
        "url": format!("{base}/"),
        "version": "1.2.0",
        "documentationUrl": format!("{base}/developers"),
        "provider": { "organization": "BTB Finance", "url": "https://btb.finance" },
        "protocols": ["mcp", "a2a", "x402-v2", "rest", "openapi-3.1"],
        "endpoints": {
            "mcp": format!("{base}/"),
            "mcpCard": format!("{base}/.well-known/mcp.json"),
            "rest": format!("{base}/api/v1"),
            "openapi": format!("{base}/openapi.json"),
            "x402": format!("{base}/.well-known/x402.json"),
            "pricing": format!("{base}/api/v1/pricing")
        },
        "payment": {
            "protocol": "x402-v2",
            "manifestUrl": format!("{base}/.well-known/x402.json"),
            "freeTier": { "anonymousPerMinute": 20, "apiKeyPerMinute": 120 },
            "networks": ["eip155:8453", "eip155:137", "eip155:42161", "solana:5eykt4UsFv8P8NJdTREpY1vzqKqZKvdp"],
            "asset": "USDC",
            "payTo": { "evm": "0xfed2Ff614E0289D41937139730B49Ee158D02299", "solana": "6rwjqXtsz8m8b6ufMEAGfqEAaSdsGEQ9bDjP1fjDJ5fv" }
        },
        "capabilities": {
            "streaming": false, "pushNotifications": true, "stateTransitionHistory": false,
            // SealKeeper ownership claim: it reads this again every day, so it stays.
            "extensions": [{ "uri": "https://sealkeeper.run/ext/claim", "params": { "token": "dvsUmRGEKl4j_0n0zDjWLJJZLsxfOIwb1VpvY70nfGA" } }]
        },
        "defaultInputModes": ["application/json", "text/plain"],
        "defaultOutputModes": ["application/json", "text/plain"],
        "skills": [
            { "id": "wallet-portfolio", "name": "Multi-Chain Wallet Portfolio & LP P&L", "description": "Read balances, LP positions, unclaimed fees, and projected monthly fee income across 40+ EVM chains and Solana." },
            { "id": "liquidity-pools", "name": "Liquidity Pools & Range Simulation", "description": "Find wash-filtered pools with risk grades (A-E), fee APRs, and simulate concentrated LP ranges." },
            { "id": "yield-and-lending", "name": "DeFi Yield, Lending & Borrowing", "description": "Compare lending, Morpho/Yearn vaults, Pendle fixed rates, ETH/SOL staking, and borrow options across chains." },
            { "id": "rwa-tokens", "name": "Tokenized Real-World Assets (RWA)", "description": "Track tokenized stocks, treasuries, and commodities with issuers, prices, yields, and access rules." },
            { "id": "swap-and-bridge", "name": "Swaps & LI.FI Bridge + LP Zap", "description": "Live swap quotes and dry-run unsigned cross-chain bridge and single-token LP zap transactions." },
            { "id": "alerts", "name": "Price, APR & LP Range Alerts", "description": "Subscribe to webhook alerts for token prices, pool APRs, and out-of-range LP positions." }
        ]
    })).expect("json"));
    (StatusCode::OK, [("content-type", "application/json; charset=utf-8"), ("cache-control", "public, max-age=300")], body).into_response()
}

/// `GET /.well-known/x402.json` & `/x402.json`: full x402 v2 Bazaar & agent marketplace discovery manifest.
async fn x402_manifest(h: HeaderMap) -> Response {
    let base = base_url(&h);
    let routes_owned = rest_route_list();
    let route_pairs: Vec<(&str, &str)> = routes_owned.iter().map(|(p, t, _)| (*p, *t)).collect();
    let descs: HashMap<String, String> = tools::definitions()
        .iter()
        .filter_map(|t| Some((t["name"].as_str()?.to_string(), t["description"].as_str()?.to_string())))
        .collect();
    let body = Bytes::from(serde_json::to_vec(&x402::discovery_manifest(&base, &route_pairs, &descs)).expect("json"));
    (StatusCode::OK, [("content-type", "application/json; charset=utf-8"), ("cache-control", "public, max-age=300")], body).into_response()
}

/// `GET /server.json`: Official MCP Registry (`registry.modelcontextprotocol.io`) server metadata format.
async fn mcp_registry_server_json(h: HeaderMap) -> Response {
    let base = base_url(&h);
    json_response(StatusCode::OK, &json!({
        "$schema": "https://static.modelcontextprotocol.io/schemas/2025-10-17/server.schema.json",
        "name": "finance.btb/defi",
        "description": "Free multi-chain DeFi API & MCP server: wallet portfolios, LP positions & P&L, wash-filtered pools, 2 KB token logos, swaps, LI.FI bridge, lending, RWA, alerts, and dry-run tx builders.",
        "version": "1.1.0",
        "websiteUrl": "https://btb.finance",
        "remotes": [
            { "type": "streamable-http", "url": format!("{base}/") },
            { "type": "streamable-http", "url": format!("{base}/api/mcp") }
        ]
    }))
}

/// `GET /.well-known/mcp/server-card.json` and `/.well-known/mcp.json`: machine-readable MCP discovery card.
async fn mcp_server_card(h: HeaderMap) -> Response {
    let base = base_url(&h);
    json_response(StatusCode::OK, &json!({
        "name": "btb-finance",
        "title": "BTB Finance",
        "version": "1.1.0",
        "description": "Live multi-chain DeFi data, compressed logos, swaps, LI.FI bridging, lending, alerts, wallet P&L, and unsigned transaction builders.",
        "websiteUrl": pools::SITE,
        "mcpEndpoint": format!("{base}/"),
        "mcpAlso": format!("{base}/api/mcp"),
        "restEndpoint": format!("{base}/api/v1"),
        "openApiUrl": format!("{base}/openapi.json"),
        "docsUrl": format!("{base}/developers"),
        "llmsTxtUrl": format!("{base}/llms.txt"),
        "supportedProtocolVersions": ["2026-07-28", "2025-11-25", "2025-06-18", "2025-03-26"],
        "transport": "streamable-http",
        "stateless": true,
        "capabilities": mcp_capabilities(),
        "icons": [{ "src": format!("{base}/logo.png"), "mimeType": "image/png", "sizes": ["192x192"] }],
        "counts": { "tools": tools::definitions().len(), "prompts": 5, "resources": 5 },
        "auth": { "anonymous": true, "apiKeyHeader": "x-api-key", "x402": true }
    }))
}

/// `btb-api --stdio`: MCP over stdin and stdout (one JSON-RPC message per line), for clients that start the server as a
/// local process. Same tools as the HTTP endpoint; no HTTP port is opened.
async fn serve_stdio(app: App) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    tracing::info!("btb-api: MCP over stdio");
    let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
    let mut out = tokio::io::stdout();
    while let Ok(Some(line)) = lines.next_line().await {
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Err(_) => Some(rpc_error(&Value::Null, -32700, "Parse error")),
            Ok(Value::Array(batch)) => {
                let mut replies = Vec::new();
                for m in batch {
                    if let Some(r) = handle_rpc(&app, m).await {
                        replies.push(r);
                    }
                }
                (!replies.is_empty()).then_some(Value::Array(replies))
            }
            Ok(m) => {
                let mut era = mcpmodern::Era::of(&HeaderMap::new(), &m);
                match era.refuse() {
                    Some(r) => Some(r),
                    None => handle_rpc(&app, m).await.map(|r| era.complete(r, &mcp_server_info())),
                }
            }
        };
        if let Some(r) = reply {
            let mut bytes = serde_json::to_vec(&r).expect("json");
            bytes.push(b'\n');
            if out.write_all(&bytes).await.is_err() || out.flush().await.is_err() {
                break;
            }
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
            "protocolVersion": mcp_version(msg["params"]["protocolVersion"].as_str()),
            "capabilities": mcp_capabilities(),
            "serverInfo": mcp_server_info(),
            "instructions": INSTRUCTIONS,
        })),
        "server/discover" => rpc_result(&id, mcpmodern::discover(mcp_capabilities(), INSTRUCTIONS)),
        "ping" => rpc_result(&id, json!({})),
        "tools/list" => {
            rpc_result(&id, json!({ "tools": tools::definitions() }))
        }
        "prompts/list" => rpc_result(&id, json!({ "prompts": mcp_prompts_list() })),
        "prompts/get" => {
            let name = msg["params"]["name"].as_str().unwrap_or("");
            let args = msg["params"]["arguments"].as_object().cloned().unwrap_or_default();
            match mcp_prompt_get(name, &args) {
                Some(p) => rpc_result(&id, p),
                None => rpc_error(&id, -32602, &format!("Unknown prompt: {name}")),
            }
        }
        "resources/list" => rpc_result(&id, json!({ "resources": mcp_resources_list() })),
        // Asked during setup by clients that read resources (ChatGPT among them); an error here fails their setup.
        "resources/templates/list" => rpc_result(&id, json!({ "resourceTemplates": [] })),
        "logging/setLevel" => rpc_result(&id, json!({})),
        "resources/read" => {
            let uri = msg["params"]["uri"].as_str().unwrap_or("");
            match mcp_resource_read(app, uri).await {
                Some(r) => rpc_result(&id, r),
                None => rpc_error(&id, -32602, &format!("Unknown resource: {uri}")),
            }
        }
        "tools/call" => {
            let name = msg["params"]["name"].as_str().unwrap_or("").to_string();
            if tools::has(&name) {
                let args = msg["params"]["arguments"].as_object().cloned().unwrap_or_default();
                match run_tool(app, &name, &args).await {
                    Ok(mut v) => {
                        hints::note(&name, &args, &mut v);
                        rpc_result(&id, text_content(&v, false))
                    }
                    Err(tools::ToolError(m)) => rpc_result(&id, text_content(&json!(hints::mcp(&name, &args, &m)), true)),
                }
            } else {
                rpc_error(&id, -32602, &format!("Unknown tool: {name}"))
            }
        }
        _ => rpc_error(&id, -32601, &format!("Method not found: {method}")),
    })
}

/// handle_rpc, counted: tool calls by tool and client (User-Agent), connections by the app's own name.
async fn counted_rpc(app: &App, msg: Value, client: &str, meta: &ReqMeta) -> Option<Value> {
    match msg["method"].as_str() {
        Some("tools/call") => {
            let tool = msg["params"]["name"].as_str().unwrap_or("?").to_string();
            let started = std::time::Instant::now();
            let r = handle_rpc(app, msg).await;
            stats::record_caller(
                stats::CallerInfo {
                    transport: "mcp",
                    kind: meta.kind,
                    client,
                    wallet: meta.wallet.as_deref(),
                    ip: &meta.ip,
                    user_agent: &meta.ua,
                    origin: &meta.origin,
                },
                &tool,
                stats::ok_of(&r),
                started,
            );
            r
        }
        Some("initialize") => {
            stats::connected(msg["params"]["clientInfo"]["name"].as_str().unwrap_or(""));
            handle_rpc(app, msg).await
        }
        // Clients of the 2026-07-28 version never send initialize: this is how they connect.
        Some("server/discover") => {
            stats::connected(msg["params"]["_meta"]["io.modelcontextprotocol/clientInfo"]["name"].as_str().unwrap_or(""));
            handle_rpc(app, msg).await
        }
        _ => handle_rpc(app, msg).await,
    }
}

const MCP_ANON_PER_MINUTE: u32 = 60;

/// Who pays for an MCP call: an account by its key (?key= in the connector URL, x-api-key or Bearer), else the IP.
enum Caller {
    Account(accounts::Account, String),
    Anonymous(String),
}

/// One MCP message with paying: tools/call is charged to the key's balance when it covers the price, else free at the
/// key's (or the IP's) rate limit; over the limit the call answers with how to continue instead of running.
async fn paid_rpc(app: &App, m: Value, client: &str, caller: &Caller, meta: &ReqMeta) -> Option<Value> {
    if m["method"].as_str() != Some("tools/call") {
        return counted_rpc(app, m, client, meta).await;
    }
    let tool = m["params"]["name"].as_str().unwrap_or("").to_string();
    let id = m.get("id").cloned().unwrap_or(Value::Null);
    let cost = (x402::price(&tool) * 1_000_000.0).round() as i64;
    let (wallet, paid) = match caller {
        Caller::Account(a, ip) => {
            let paid = cost > 0 && a.balance >= cost;
            if !paid && let Err((wait, why)) = take_keyed(app, &a.wallet, ip) {
                return Some(rpc_result(&id, text_content(&json!(format!("{why} and this account's balance is empty. Top up at https://btb.finance/account, or wait {wait}s.")), true)));
            }
            (Some(a.wallet.clone()), paid)
        }
        Caller::Anonymous(ip) => {
            if let Err(wait) = take_limited(app, &format!("mcp:{ip}"), MCP_ANON_PER_MINUTE) {
                return Some(rpc_result(&id, text_content(&json!(format!("Free limit of {MCP_ANON_PER_MINUTE} calls a minute reached: wait {wait}s, or add your BTB key to the connector address (https://btb.finance/?key=btb_...; get one at https://btb.finance/account).")), true)));
            }
            (None, false)
        }
    };
    let run = counted_rpc(app, m, client, meta);
    let r = match &wallet { Some(w) => follow::as_owner(w, run).await, None => run.await };
    if let Some(w) = wallet && stats::ok_of(&r) && accounts::charge(&app.index.db, &w, &tool, if paid { cost } else { 0 }).await && paid && cost > 0 {
        stats::record_paid(&tool, cost as f64 / 1e6, "key");
    }
    r
}

async fn mcp(State(app): State<App>, h: HeaderMap, Query(q): Query<HashMap<String, String>>, body: Bytes) -> Response {
    let client = stats::client_of(h.get("user-agent").and_then(|v| v.to_str().ok()).unwrap_or(""));
    let Ok(parsed) = serde_json::from_slice::<Value>(&body) else {
        return json_response(StatusCode::BAD_REQUEST, &rpc_error(&Value::Null, -32700, "Parse error"));
    };
    let key = q.get("key").cloned().or_else(|| api_key_of(&h, &q)).filter(|k| k.starts_with("btb_") || k.starts_with("pl_live_"));
    let caller = match key {
        Some(k) => match accounts::get_by_key(&app, &k).await {
            Some(a) => Caller::Account(a, client_ip(&h)),
            None => return json_response(StatusCode::UNAUTHORIZED, &rpc_error(&parsed.get("id").cloned().unwrap_or(Value::Null), -32001, "Unknown BTB key in the connector address. See or make yours at https://btb.finance/account.")),
        },
        None => Caller::Anonymous(client_ip(&h)),
    };
    let meta = match &caller {
        Caller::Account(a, _) => req_meta(&h, "key", Some(a.wallet.clone())),
        Caller::Anonymous(_) => req_meta(&h, "mcp", None),
    };
    match parsed {
        Value::Array(batch) => {
            let mut out = Vec::new();
            for m in batch {
                if let Some(r) = paid_rpc(&app, m, client, &caller, &meta).await {
                    out.push(r);
                }
            }
            if out.is_empty() { StatusCode::ACCEPTED.into_response() } else { json_response(StatusCode::OK, &Value::Array(out)) }
        }
        m => {
            let mut era = mcpmodern::Era::of(&h, &m);
            let reply = match era.refuse() { Some(r) => Some(r), None => paid_rpc(&app, m, client, &caller, &meta).await };
            era.respond(reply, &mcp_server_info())
        }
    }
}

// ---- sign status: the sign page reports each step it sent, agents read it back (sign_status tool) ----

/// POST {id, step, hash}: a step of a sign link was sent. Anyone can report; the sign_status tool checks every hash on
/// chain (sent from the link's wallet, to the step's contract) before believing it.
/// Sends a Solana transaction the wallet and any extra key have already signed (the sign page signs a new
/// position or mint key after the wallet, as Phantom asks, so the wallet cannot send it itself). Only relays:
/// it cannot sign or change anything, and the network rejects a transaction with a missing signature.
async fn solana_send(State(app): State<App>, body: Bytes) -> Response {
    let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let tx = v["transaction"].as_str().unwrap_or("");
    let raw = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, tx).unwrap_or_default();
    if raw.is_empty() || raw.len() > 1232 {
        return rest_error(StatusCode::BAD_REQUEST, "invalid_arguments", "Send {transaction: base64 of a signed Solana transaction, up to 1232 bytes}.");
    }
    match crate::solana::rpc(&app.http, "sendTransaction", json!([tx, { "encoding": "base64", "preflightCommitment": "confirmed", "maxRetries": 5 }])).await {
        Ok(sig) => json_response(StatusCode::OK, &json!({ "signature": sig })),
        Err(e) => rest_error(StatusCode::BAD_GATEWAY, "send_failed", &e),
    }
}

async fn sign_report(State(app): State<App>, h: HeaderMap, body: Bytes) -> Response {
    if let Err(wait) = take_limited(&app, &format!("report:{}", client_ip(&h)), REPORTS_PER_MINUTE) {
        let mut r = rest_error(StatusCode::TOO_MANY_REQUESTS, "rate_limited", &format!("Too many reports. Retry in {wait}s."));
        r.headers_mut().insert("retry-after", wait.into());
        return r;
    }
    let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let id = v["id"].as_str().unwrap_or("");
    let hash = v["hash"].as_str().unwrap_or("");
    let step = v["step"].as_u64().unwrap_or(0) as u32;
    let is_safe = v["safe"] == true;
    let is_batch = v["batch"] == true;
    let hex = |s: &str, n: usize| s.len() == n + 2 && s.starts_with("0x") && s[2..].chars().all(|c| c.is_ascii_hexdigit());
    // EVM hashes are 0x + 64 hex; Solana signatures are base58 of 64 bytes (kept as they are: base58 is case sensitive).
    // Sui digests are base58 of 32 bytes.
    let solana_sig = bs58::decode(hash).into_vec().map(|b| b.len() == 64 || b.len() == 32).unwrap_or(false);
    if !(16..=64).contains(&id.len()) || !id.chars().all(|c| c.is_ascii_hexdigit()) || !(hex(hash, 64) || solana_sig) || !(if is_safe { 0..=60 } else { 1..=60 }).contains(&step) {
        return rest_error(StatusCode::BAD_REQUEST, "invalid_arguments", "Send {id, step (1-60), hash (0x + 64 hex, a Solana signature or a Sui digest)}.");
    }
    let hash = if solana_sig { hash.to_string() } else if is_safe { format!("safe:{}", hash.to_lowercase()) } else if is_batch { format!("batch:{}", hash.to_lowercase()) } else { hash.to_lowercase() };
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
    // With the plan as well, which outlives a restart: a bundle must never do a finished step twice.
    signlink::change(id, |p| {
        let mut l = p["reports"].as_array().cloned().unwrap_or_default();
        l.retain(|r| r["step"].as_u64() != Some(step as u64));
        l.push(json!({ "step": step, "hash": hash }));
        p["reports"] = json!(l);
    });
    if !solana_sig && !is_safe && !is_batch {
        rewards::reported(&app.http, id, &hash);
    }
    json_response(StatusCode::ACCEPTED, &json!({ "ok": true }))
}

/// POST, header x-btb-forward: copies the weekly rewards data from Convex and moves rewards here (src/rewards.rs).
async fn rewards_import(State(app): State<App>, h: HeaderMap) -> Response {
    let given = h.get("x-btb-forward").and_then(|v| v.to_str().ok());
    if !rewards::secret_ok(given) {
        return rest_error(StatusCode::UNAUTHORIZED, "unauthorized", "Wrong or missing secret.");
    }
    let secret = given.unwrap_or_default().to_string();
    match rewards::import(&app.http, &app.convex, &secret).await {
        Ok(v) => json_response(StatusCode::OK, &v),
        Err(e) => rest_error(StatusCode::CONFLICT, "import_failed", &e),
    }
}

/// POST, header x-btb-forward: XP that Convex still awards after the move.
async fn rewards_award(h: HeaderMap, body: Bytes) -> Response {
    if !rewards::secret_ok(h.get("x-btb-forward").and_then(|v| v.to_str().ok())) {
        return rest_error(StatusCode::UNAUTHORIZED, "unauthorized", "Wrong or missing secret.");
    }
    let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    match rewards::forwarded_award(&v).await {
        Ok(v) => json_response(StatusCode::OK, &v),
        Err(e) => rest_error(StatusCode::BAD_REQUEST, "invalid_arguments", &e),
    }
}

fn cors_json(status: StatusCode, v: &Value) -> Response {
    let body = Bytes::from(serde_json::to_vec(v).expect("json"));
    (
        status,
        [
            ("content-type", "application/json; charset=utf-8"),
            ("cache-control", "no-store"),
            ("access-control-allow-origin", "*"),
        ],
        body,
    )
        .into_response()
}

/// GET /api/v1/rewards/status?wallet=0x...: BTB Mining level, multiplier, daily quests, chest, prediction, and Friday share.
async fn api_rewards_status(State(app): State<App>, Query(q): Query<HashMap<String, String>>, h: HeaderMap) -> Response {
    let wallet = q
        .get("wallet")
        .map(|s| s.trim().to_string())
        .filter(|w| is_evm_addr(w))
        .or_else(|| accounts::session_wallet(&h))
        .or_else(|| cookie_wallet(&h))
        .map(|w| w.to_lowercase())
        .unwrap_or_default();
    let v = rewards::game_status(&app, &wallet).await;
    cors_json(StatusCode::OK, &v)
}

/// POST /api/v1/rewards/checkin: daily Tap to Mine check-in via session, wallet cookie, or forwarded secret.
async fn api_rewards_checkin(State(app): State<App>, h: HeaderMap, body: Bytes) -> Response {
    let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let hv = |k: &str| {
        h.get(k)
            .and_then(|x| x.to_str().ok())
            .map(|s| s.split(',').next().unwrap_or("").trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let forwarded = rewards::secret_ok(hv("x-btb-forward").as_deref());
    let (wallet, ip) = if forwarded {
        (v["walletAddress"].as_str().or_else(|| v["wallet"].as_str()).map(str::to_lowercase), hv("x-client-ip").unwrap_or_default())
    } else {
        (accounts::session_wallet(&h).or_else(|| cookie_wallet(&h)), client_ip(&h))
    };
    let Some(wallet) = wallet.filter(|w| is_evm_addr(w)) else {
        return rest_error(StatusCode::UNAUTHORIZED, "unauthorized", "Connect an EVM wallet or sign in first.");
    };
    let signal = rewards::Signal {
        ip,
        device_id: rewards::clean_id(v["deviceId"].as_str()),
        fp_hash: rewards::clean_id(v["fpHash"].as_str()),
    };
    match rewards::check_in(&app, &wallet, signal, v["ref"].as_str()).await {
        Ok(r) => cors_json(StatusCode::OK, &r),
        Err(e) => rest_error(StatusCode::BAD_REQUEST, "checkin_failed", &e),
    }
}

/// POST /api/v1/rewards/chest: opens the Daily Chest after completing at least 3 daily quests.
async fn api_rewards_chest(h: HeaderMap) -> Response {
    let Some(wallet) = accounts::session_wallet(&h).or_else(|| cookie_wallet(&h)).filter(|w| is_evm_addr(w)) else {
        return rest_error(StatusCode::UNAUTHORIZED, "unauthorized", "Connect an EVM wallet or sign in first.");
    };
    match rewards::open_daily_chest(&wallet).await {
        Ok(r) => cors_json(StatusCode::OK, &r),
        Err(e) => rest_error(StatusCode::BAD_REQUEST, "chest_failed", &e),
    }
}

/// POST /api/v1/rewards/predict { asset, direction }: places the free daily Up/Down Market Call.
async fn api_rewards_predict(State(app): State<App>, h: HeaderMap, body: Bytes) -> Response {
    let Some(wallet) = accounts::session_wallet(&h).or_else(|| cookie_wallet(&h)).filter(|w| is_evm_addr(w)) else {
        return rest_error(StatusCode::UNAUTHORIZED, "unauthorized", "Connect an EVM wallet or sign in first.");
    };
    let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let asset = v["asset"].as_str().unwrap_or("").trim().to_string();
    let direction = v["direction"].as_str().unwrap_or("").trim().to_string();
    if asset.is_empty() || direction.is_empty() {
        return rest_error(StatusCode::BAD_REQUEST, "invalid_arguments", "Send { asset, direction } (e.g. { \"asset\": \"BTC\", \"direction\": \"up\" }).");
    }
    match rewards::place_market_call(&app, &wallet, &asset, &direction).await {
        Ok(r) => cors_json(StatusCode::OK, &r),
        Err(e) => rest_error(StatusCode::BAD_REQUEST, "predict_failed", &e),
    }
}

/// POST /api/v1/rewards/upgrade: upgrades the caller's BTB Mining level when eligible.
async fn api_rewards_upgrade(State(app): State<App>, h: HeaderMap) -> Response {
    let Some(wallet) = accounts::session_wallet(&h).or_else(|| cookie_wallet(&h)).filter(|w| is_evm_addr(w)) else {
        return rest_error(StatusCode::UNAUTHORIZED, "unauthorized", "Connect an EVM wallet or sign in first.");
    };
    match rewards::upgrade_level(&app, &wallet).await {
        Ok(r) => cors_json(StatusCode::OK, &r),
        Err(e) => rest_error(StatusCode::BAD_REQUEST, "upgrade_failed", &e),
    }
}

/// POST /api/v1/rewards/partner-domain { domain }: links a partner website origin to the signed-in wallet.
async fn api_rewards_partner_domain(State(app): State<App>, h: HeaderMap, body: Bytes) -> Response {
    let Some(wallet) = accounts::session_wallet(&h).filter(|w| is_evm_addr(w)) else {
        return rest_error(StatusCode::UNAUTHORIZED, "unauthorized", "Sign in with your EVM wallet first.");
    };
    let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let domain = v["domain"].as_str().unwrap_or("").trim().to_string();
    if domain.is_empty() {
        return rest_error(StatusCode::BAD_REQUEST, "invalid_arguments", "Send { \"domain\": \"example.com\" }.");
    }
    match rewards::register_partner_domain(&app.http, &domain, &wallet).await {
        Ok(r) => cors_json(StatusCode::OK, &r),
        Err(e) => rest_error(StatusCode::BAD_REQUEST, "partner_domain_failed", &e),
    }
}

/// POST, header x-btb-forward: copies the auto managed positions from Convex and moves them here (src/autolp.rs).
async fn auto_import(State(app): State<App>, h: HeaderMap) -> Response {
    let given = h.get("x-btb-forward").and_then(|v| v.to_str().ok());
    if !rewards::secret_ok(given) {
        return rest_error(StatusCode::UNAUTHORIZED, "unauthorized", "Wrong or missing secret.");
    }
    match autolp::import(&app.http, &app.convex, given.unwrap_or_default()).await {
        Ok(v) => json_response(StatusCode::OK, &v),
        Err(e) => rest_error(StatusCode::CONFLICT, "import_failed", &e),
    }
}

/// POST, header x-btb-forward: copies the BTB balances from Convex and moves them here (src/btbbal.rs).
async fn balances_import(State(app): State<App>, h: HeaderMap) -> Response {
    if !rewards::secret_ok(h.get("x-btb-forward").and_then(|v| v.to_str().ok())) {
        return rest_error(StatusCode::UNAUTHORIZED, "unauthorized", "Wrong or missing secret.");
    }
    let done = match &app.index.db {
        Some(db) => autolp::import_balances(&app.http, &app.convex, db).await,
        None => Err("no database".into()),
    };
    match done {
        Ok(v) => json_response(StatusCode::OK, &v),
        Err(e) => rest_error(StatusCode::CONFLICT, "import_failed", &e),
    }
}

/// POST /api/v1/btb-balance/topup {chainId, tx}: credits a payment to the BTB Safe to the wallet that sent it. Needs no
/// sign in: the money can only go to its sender.
async fn balance_topup(State(app): State<App>, body: Bytes) -> Response {
    let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    match btbbal::topup(&app.http, v["chainId"].as_i64().unwrap_or(0), v["tx"].as_str().unwrap_or("")).await {
        Ok(v) => json_response(StatusCode::OK, &v),
        Err(e) => rest_error(StatusCode::BAD_REQUEST, "invalid_arguments", &e),
    }
}

/// POST, header x-btb-forward: what an owner changed on btb.finance, passed on by Convex after the move.
async fn auto_command(h: HeaderMap, body: Bytes) -> Response {
    if !rewards::secret_ok(h.get("x-btb-forward").and_then(|v| v.to_str().ok())) {
        return rest_error(StatusCode::UNAUTHORIZED, "unauthorized", "Wrong or missing secret.");
    }
    match autolp::command(&serde_json::from_slice(&body).unwrap_or(Value::Null)).await {
        Ok(v) => json_response(StatusCode::OK, &v),
        Err(e) => rest_error(StatusCode::BAD_REQUEST, "invalid_arguments", &e),
    }
}

/// POST /api/v1/auto-manage/{id} {active?, every?, compound?}: the signed in owner changes one of their positions.
async fn auto_change(h: HeaderMap, axum::extract::Path(id): axum::extract::Path<String>, body: Bytes) -> Response {
    let Some(w) = accounts::session_wallet(&h) else {
        return rest_error(StatusCode::UNAUTHORIZED, "unauthorized", "Sign in with the wallet that owns the position first.");
    };
    match autolp::owner_change(&w, &id, &serde_json::from_slice(&body).unwrap_or(Value::Null)).await {
        Ok(v) => json_response(StatusCode::OK, &v),
        Err(e) => rest_error(StatusCode::BAD_REQUEST, "invalid_arguments", &e),
    }
}

fn auto_answer(r: Result<Value, autostart::Refused>) -> Response {
    match r {
        Ok(v) => json_response(StatusCode::OK, &v),
        Err(e) => json_response(if e.sign_in { StatusCode::UNAUTHORIZED } else if e.retry { StatusCode::CONFLICT } else { StatusCode::BAD_REQUEST }, &json!({ "error": { "code": if e.sign_in { "unauthorized" } else if e.retry { "not_yet" } else { "invalid_arguments" }, "message": e.why } })),
    }
}

/// POST /api/v1/auto-manage/start: starts looking after a position that is in the owner's BTB smart wallet (src/autostart.rs).
async fn auto_start(State(app): State<App>, h: HeaderMap, body: Bytes) -> Response {
    if let Err(wait) = take_limited(&app, &format!("autostart:{}", client_ip(&h)), REPORTS_PER_MINUTE) {
        return rest_error(StatusCode::TOO_MANY_REQUESTS, "rate_limited", &format!("Too many tries. Retry in {wait}s."));
    }
    auto_answer(autostart::register(&app.http, accounts::session_wallet(&h), &serde_json::from_slice(&body).unwrap_or(Value::Null)).await)
}

/// POST /api/v1/auto-manage/{id}/left: the position is back in its owner's wallet, so its job ends.
async fn auto_left(State(app): State<App>, h: HeaderMap, axum::extract::Path(id): axum::extract::Path<String>) -> Response {
    if let Err(wait) = take_limited(&app, &format!("autostart:{}", client_ip(&h)), REPORTS_PER_MINUTE) {
        return rest_error(StatusCode::TOO_MANY_REQUESTS, "rate_limited", &format!("Too many tries. Retry in {wait}s."));
    }
    auto_answer(autostart::left(&app.http, &id).await)
}

/// GET /api/v1/tokens/popular?chain=base&limit=20: liquidity-ranked popular tokens on a chain with unified logos.
async fn api_tokens_popular(State(app): State<App>, Query(q): Query<HashMap<String, String>>) -> Response {
    let chain = q.get("chain").map(String::as_str).unwrap_or("base");
    let Some(id) = lite::token_chain_id(chain) else {
        return (StatusCode::BAD_REQUEST, [("content-type", "application/json")], json!({ "error": format!("Unknown chain: {chain}") }).to_string()).into_response();
    };
    let limit = q.get("limit").and_then(|s| s.parse::<usize>().ok()).unwrap_or(20).clamp(1, 100);
    let snap = app.snap.read().await.clone();
    let (popular, tokens) = tokens::catalog_for_chain(&app.http, snap.as_deref(), id, limit).await;
    (
        StatusCode::OK,
        [("content-type", "application/json"), ("cache-control", "public, max-age=300"), ("access-control-allow-origin", "*")],
        json!({ "chain": chain, "chainId": id, "count": popular.len(), "tokensCount": tokens.len(), "popular": popular }).to_string(),
    )
        .into_response()
}

/// GET /api/v1/tokens/catalog?chain=base: full liquidity-ranked token catalog + popular tokens with unified logos.
async fn api_tokens_catalog(State(app): State<App>, Query(q): Query<HashMap<String, String>>) -> Response {
    let chain = q.get("chain").map(String::as_str).unwrap_or("base");
    let Some(id) = lite::token_chain_id(chain) else {
        return (StatusCode::BAD_REQUEST, [("content-type", "application/json")], json!({ "error": format!("Unknown chain: {chain}") }).to_string()).into_response();
    };
    let limit = q.get("popularLimit").and_then(|s| s.parse::<usize>().ok()).unwrap_or(8).clamp(1, 100);
    let snap = app.snap.read().await.clone();
    let (popular, tokens) = tokens::catalog_for_chain(&app.http, snap.as_deref(), id, limit).await;
    (
        StatusCode::OK,
        [("content-type", "application/json"), ("cache-control", "public, max-age=300"), ("access-control-allow-origin", "*")],
        json!({ "chain": chain, "chainId": id, "popular": popular, "tokens": tokens }).to_string(),
    )
        .into_response()
}

/// GET /api/v1/bridge/chains: every chain bridges reach: Solana, Sui and LI.FI's mainnet EVM chains. `id` works as fromChain and toChain.
async fn api_bridge_chains(State(app): State<App>) -> Response {
    let list = crosschain::all(&app.http).await;
    let chains: Vec<Value> = list
        .iter()
        .map(|c| {
            json!({
                "id": c.id,
                "type": crosschain::kind(c.id).vm(),
                "key": c.key,
                "name": c.name,
                "nativeSymbol": c.native_symbol,
                "logo": logos::chain_logo_path(&c.name),
            })
        })
        .collect();
    (
        StatusCode::OK,
        [("content-type", "application/json"), ("cache-control", "public, max-age=3600"), ("access-control-allow-origin", "*")],
        json!({ "count": chains.len(), "chains": chains }).to_string(),
    )
        .into_response()
}

/// GET /api/v1/tools: lists the unified grouped tools (/api/v1/{group}/{action}) plus compatible older tool names.
async fn api_tools_list(h: HeaderMap) -> Response {
    let base = base_url(&h);
    let groups: Vec<Value> = registry_tools::GROUPS
        .iter()
        .map(|g| {
            let actions: Vec<Value> = registry_tools::group_actions(g.name)
                .into_iter()
                .map(|a| json!({
                    "action": a.action,
                    "summary": a.summary,
                    "readOnly": a.read_only,
                    "restEndpoint": format!("{base}/api/v1/{}/{}", a.group, a.action),
                    "compatibleName": a.legacy,
                }))
                .collect();
            json!({
                "group": g.name,
                "title": g.title,
                "summary": g.summary,
                "readOnly": g.read_only,
                "mcpEndpoint": format!("{base}/mcp/{}", g.name),
                "actions": actions,
            })
        })
        .collect();
    let compat: Vec<Value> = registry_tools::ACTIONS
        .iter()
        .map(|a| json!({
            "name": a.legacy,
            "restEndpoint": format!("{base}/api/v1/tools/{}", a.legacy),
            "grouped": {
                "restEndpoint": format!("{base}/api/v1/{}/{}", a.group, a.action),
                "mcpTool": a.group,
                "action": a.action,
            },
        }))
        .collect();
    json_response(StatusCode::OK, &json!({
        "howToCall": "Call grouped actions over REST at GET/POST /api/v1/{group}/{action} or over MCP using the grouped tool name with action and args. Use find_tool to search actions and inspect full schemas. Older tool names at /api/v1/tools/{name} continue to work.",
        "groups": groups,
        "compatibleNames": compat,
    }))
}

fn attach_legacy_headers(mut resp: Response, name: &str) -> Response {
    if let Some(spec) = registry_tools::find_by_legacy(name) {
        let repl = format!("/api/v1/{}/{}", spec.group, spec.action);
        if let Ok(v) = axum::http::HeaderValue::from_str(&repl) {
            resp.headers_mut().insert(axum::http::header::HeaderName::from_static("x-btb-replacement"), v);
        }
    }
    resp
}

async fn api_group_get(State(app): State<App>, Path((group, action)): Path<(String, String)>, Query(q): Query<HashMap<String, String>>, h: HeaderMap, m: axum::http::Method, u: axum::http::Uri) -> Response {
    let Some(spec) = registry_tools::find_action(&group, &action) else {
        return rest_error_with(StatusCode::NOT_FOUND, "unknown_action", &format!("Unknown action \"{group}/{action}\". GET /api/v1/tools for all groups and actions."), hints::unknown(&format!("{group} {action}")));
    };
    let enc = h.get("accept-encoding").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    ACCEPT_ENCODING.scope(enc, rest(app, spec.legacy, &[], HashMap::new(), q, None, h, m, u)).await
}

async fn api_group_post(State(app): State<App>, Path((group, action)): Path<(String, String)>, Query(q): Query<HashMap<String, String>>, h: HeaderMap, m: axum::http::Method, u: axum::http::Uri, body: Bytes) -> Response {
    let Some(spec) = registry_tools::find_action(&group, &action) else {
        return rest_error_with(StatusCode::NOT_FOUND, "unknown_action", &format!("Unknown action \"{group}/{action}\". GET /api/v1/tools for all groups and actions."), hints::unknown(&format!("{group} {action}")));
    };
    let enc = h.get("accept-encoding").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    ACCEPT_ENCODING.scope(enc, rest(app, spec.legacy, &[], HashMap::new(), q, Some(body), h, m, u)).await
}

async fn api_tool_get(State(app): State<App>, Path(name): Path<String>, Query(q): Query<HashMap<String, String>>, h: HeaderMap, m: axum::http::Method, u: axum::http::Uri) -> Response {
    if !tools::has(&name) {
        return rest_error_with(StatusCode::NOT_FOUND, "unknown_tool", &format!("Unknown tool \"{name}\". GET /api/v1/tools for the full list."), hints::unknown(&name));
    }
    let enc = h.get("accept-encoding").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let resp = ACCEPT_ENCODING.scope(enc, rest(app, &name, &[], HashMap::new(), q, None, h, m, u)).await;
    attach_legacy_headers(resp, &name)
}

async fn api_tool_post(State(app): State<App>, Path(name): Path<String>, Query(q): Query<HashMap<String, String>>, h: HeaderMap, m: axum::http::Method, u: axum::http::Uri, body: Bytes) -> Response {
    if !tools::has(&name) {
        return rest_error_with(StatusCode::NOT_FOUND, "unknown_tool", &format!("Unknown tool \"{name}\". GET /api/v1/tools for the full list."), hints::unknown(&name));
    }
    let enc = h.get("accept-encoding").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let resp = ACCEPT_ENCODING.scope(enc, rest(app, &name, &[], HashMap::new(), q, Some(body), h, m, u)).await;
    attach_legacy_headers(resp, &name)
}

async fn mcp_group_one(app: &App, spec: &'static registry_tools::GroupSpec, m: Value, client: &str, caller: &Caller, meta: &ReqMeta) -> Option<Value> {
    let id = m.get("id").cloned().unwrap_or(Value::Null);
    match m["method"].as_str().unwrap_or("") {
        "tools/list" => Some(rpc_result(&id, json!({ "tools": [registry_tools::group_tool_def(spec), registry_tools::find_tool_def()] }))),
        "tools/call" => {
            let name = m["params"]["name"].as_str().unwrap_or("");
            let ok = name == spec.name || name == "find_tool" || registry_tools::find_by_legacy(name).is_some_and(|a| a.group == spec.name);
            if !ok {
                return Some(rpc_error(&id, -32602, &format!("{name} is not in /mcp/{}. Use /mcp for all groups.", spec.name)));
            }
            paid_rpc(app, m, client, caller, meta).await
        }
        _ => paid_rpc(app, m, client, caller, meta).await,
    }
}

/// Per-group MCP endpoint (`/mcp/{group}`, e.g. `/mcp/stocks`, `/mcp/wallet`): exposes only that group plus `find_tool`.
async fn mcp_group(State(app): State<App>, Path(group): Path<String>, h: HeaderMap, body: Bytes) -> Response {
    let Some(spec) = registry_tools::GROUPS.iter().find(|g| g.name == group) else {
        return json_response(StatusCode::NOT_FOUND, &rpc_error(&Value::Null, -32602, &format!("Unknown MCP group \"{group}\".")));
    };
    let client = stats::client_of(h.get("user-agent").and_then(|v| v.to_str().ok()).unwrap_or(""));
    let Ok(parsed) = serde_json::from_slice::<Value>(&body) else {
        return json_response(StatusCode::BAD_REQUEST, &rpc_error(&Value::Null, -32700, "Parse error"));
    };
    let caller = Caller::Anonymous(client_ip(&h));
    let meta = req_meta(&h, "mcp", None);
    match parsed {
        Value::Array(batch) => {
            let mut out = Vec::new();
            for m in batch {
                if let Some(r) = mcp_group_one(&app, spec, m, client, &caller, &meta).await {
                    out.push(r);
                }
            }
            if out.is_empty() { StatusCode::ACCEPTED.into_response() } else { json_response(StatusCode::OK, &Value::Array(out)) }
        }
        m => {
            let mut era = mcpmodern::Era::of(&h, &m);
            let reply = match era.refuse() { Some(r) => Some(r), None => mcp_group_one(&app, spec, m, client, &caller, &meta).await };
            era.respond(reply, &mcp_server_info())
        }
    }
}

async fn x402_tool_get(State(app): State<App>, Path(name): Path<String>, Query(q): Query<HashMap<String, String>>, h: HeaderMap, u: axum::http::Uri) -> Response {
    let enc = h.get("accept-encoding").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    ACCEPT_ENCODING.scope(enc, x402_tool(app, name, q, None, h, u)).await
}

async fn x402_tool_post(State(app): State<App>, Path(name): Path<String>, Query(q): Query<HashMap<String, String>>, h: HeaderMap, u: axum::http::Uri, body: Bytes) -> Response {
    let enc = h.get("accept-encoding").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    ACCEPT_ENCODING.scope(enc, x402_tool(app, name, q, Some(body), h, u)).await
}

/// `GET /api/x402/price/{symbol}`: the paid price route in its plain form (`/api/x402/price/BTC`).
async fn x402_price_get(State(app): State<App>, Path(symbol): Path<String>, Query(mut q): Query<HashMap<String, String>>, h: HeaderMap, u: axum::http::Uri) -> Response {
    q.insert("symbol".into(), symbol);
    let enc = h.get("accept-encoding").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    ACCEPT_ENCODING.scope(enc, x402_tool(app, "price".into(), q, None, h, u)).await
}

/// `/api/x402/{tool}`: the same tool as `/api/v1`, but every call is paid with x402 (no rate limit, no key). A call
/// without a payment gets 402 before its arguments are read, as x402 marketplaces probe. Free use stays at /api/v1.
async fn x402_tool(app: App, name: String, q: HashMap<String, String>, body: Option<Bytes>, h: HeaderMap, u: axum::http::Uri) -> Response {
    if !x402::paid_listed(&name) {
        return rest_error(StatusCode::NOT_FOUND, "unknown_tool", &format!("No paid route for \"{name}\". GET /api/v1/pricing lists the paid tools; builders are free at /api/v1."));
    }
    let url = format!("{}{}", base_url(&h), u.path());
    let call = x402::call_key(&name, &HashMap::new(), &q, body.as_deref());
    if x402::reread_ok(&h, call) {
        let meta = req_meta(&h, "x402", None);
        return rest_inner(app.clone(), &name, &[], HashMap::new(), q, body, &meta).await;
    }
    let Some(payment) = x402::payment_of(&h) else {
        return x402::payment_required(&app.http, &name, &url, "This route is paid per call with x402 (USDC on Base, Polygon, Arbitrum or Solana). The same data is free at /api/v1 within rate limits.").await;
    };
    let verified = match x402::verify(&app.http, &name, &url, &payment).await {
        Ok(v) => v,
        Err(e) => return x402::payment_required(&app.http, &name, &url, &e).await,
    };
    let meta = req_meta(&h, "x402", None);
    let mut r = rest_inner(app.clone(), &name, &[], HashMap::new(), q, body, &meta).await;
    if r.status().is_success() {
        match x402::settle(&app.http, &verified).await {
            Ok(s) => {
                x402::attach_settlement(&mut r, &s);
                x402::attach_receipt(&mut r, call);
                stats::record_paid(&name, x402::price(&name), "x402");
            }
            Err(e) => return x402::payment_required(&app.http, &name, &url, &e).await,
        }
    }
    r
}

/// GET /api/v1/webhooks lists an account's data webhooks, POST makes one. Both need the account's key.
async fn api_webhooks(State(app): State<App>, m: axum::http::Method, u: axum::http::Uri, h: HeaderMap, Query(q): Query<HashMap<String, String>>, body: Bytes) -> Response {
    let post = m == axum::http::Method::POST;
    rest(app, if post { "create_webhook" } else { "list_webhooks" }, &[], HashMap::new(), q, post.then_some(body), h, m, u).await
}

/// DELETE /api/v1/webhooks/{id}
async fn api_webhooks_delete(State(app): State<App>, Path(p): Path<HashMap<String, String>>, m: axum::http::Method, u: axum::http::Uri, h: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    rest(app, "delete_webhook", &[], p, q, None, h, m, u).await
}

async fn api_alerts_list(Query(q): Query<HashMap<String, String>>) -> Response {
    let mut a = Map::new();
    for k in ["wallet", "id", "ids"] {
        if let Some(v) = q.get(k) {
            a.insert(k.into(), json!(v));
        }
    }
    match alerts::list(&a) {
        Ok(v) => (StatusCode::OK, [("content-type", "application/json"), ("access-control-allow-origin", "*")], v.to_string()).into_response(),
        Err(e) => rest_error_with(StatusCode::BAD_REQUEST, "invalid_request", &e.0, hints::rest("list_alerts", &a, &e.0)),
    }
}

async fn api_alerts_create(State(app): State<App>, axum::Json(body): axum::Json<Value>) -> Response {
    let a = body.as_object().cloned().unwrap_or_default();
    match run_tool_now(&app, "create_alert", &a).await {
        Ok(v) => (StatusCode::OK, [("content-type", "application/json"), ("access-control-allow-origin", "*")], v.to_string()).into_response(),
        Err(e) => rest_error_with(StatusCode::BAD_REQUEST, "invalid_request", &e.0, hints::rest("create_alert", &a, &e.0)),
    }
}

/// POST /api/v1/alerts/telegram: connect_telegram. The keys come in the body, so they are in no address.
async fn api_alerts_telegram(axum::Json(body): axum::Json<Value>) -> Response {
    alert_answer("connect_telegram", telegram::connect(&body.as_object().cloned().unwrap_or_default()))
}

/// DELETE /api/v1/alerts/telegram {telegramKey}: disconnect_telegram.
async fn api_alerts_telegram_off(axum::Json(body): axum::Json<Value>) -> Response {
    alert_answer("disconnect_telegram", telegram::disconnect(&body.as_object().cloned().unwrap_or_default()))
}

fn alert_answer(tool: &str, r: Result<Value, tools::ToolError>) -> Response {
    match r {
        Ok(v) => (StatusCode::OK, [("content-type", "application/json"), ("cache-control", "no-store")], v.to_string()).into_response(),
        Err(e) => rest_error_with(StatusCode::BAD_REQUEST, "invalid_request", &e.0, hints::rest(tool, &Map::new(), &e.0)),
    }
}

/// DELETE /api/v1/alerts/{id}: needs the alert's manage key (header x-alert-key or ?manageKey=).
async fn api_alerts_delete(Path(id): Path<String>, h: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    let Some(key) = h.get("x-alert-key").and_then(|v| v.to_str().ok()).map(str::to_string).or_else(|| q.get("manageKey").cloned()) else {
        return rest_error(StatusCode::BAD_REQUEST, "invalid_request", "manageKey is required (header x-alert-key or ?manageKey=).");
    };
    match alerts::delete(&id, &key) {
        Ok(v) => (StatusCode::OK, [("content-type", "application/json"), ("access-control-allow-origin", "*")], v.to_string()).into_response(),
        Err(e) => rest_error(StatusCode::BAD_REQUEST, "invalid_request", &e.0),
    }
}

/// GET /api/v1/sign/fresh/{token}/{step}: a swap step rebuilt at the current price just before it is signed (quotes
/// go stale in a minute or two); other steps come back as they are.
async fn sign_fresh(State(app): State<App>, Path((token, step)): Path<(String, usize)>) -> Response {
    let plan = match signlink::open(&token) {
        signlink::Opened::Ok(p) => p,
        _ => return rest_error(StatusCode::BAD_REQUEST, "invalid_link", "Not a valid sign link."),
    };
    let Some(st) = plan["steps"].get(step.saturating_sub(1)) else { return rest_error(StatusCode::NOT_FOUND, "not_found", "No such step.") };
    let Some(sw) = st["swap"].as_object() else { return json_response(StatusCode::OK, &json!({ "to": st["to"], "data": st["data"], "value": st["value"], "fresh": false })) };
    if options::is_sale(st) { return rest_error(StatusCode::BAD_REQUEST, "sign_on_page", "The price of an option is asked by the signer's own browser: open the sign link."); }
    let mut a = Map::new();
    for k in ["chainId", "tokenIn", "tokenOut", "amount", "slippageBps", "recipient"] {
        if let Some(v) = sw.get(k) { a.insert(if k == "chainId" { "chain".into() } else { k.into() }, if k == "chainId" { json!(v.to_string()) } else { v.clone() }); }
    }
    a.insert("wallet".into(), plan["wallet"].clone());
    let bridge = sw.get("kind").is_some_and(|k| k == "bridge");
    if bridge { for k in ["fromChain", "toChain"] { a.insert(k.into(), sw.get(k).cloned().unwrap_or(Value::Null)); } }
    match run_tool_now(&app, if bridge { "build_bridge" } else { "build_swap" }, &a).await {
        Ok(mut v) => {
            if bridge { v["quote"]["minReceived"] = json!(v["quote"]["receiveAtLeast"].as_str().and_then(|x| x.split(' ').next())); }
            // Less than the least that was shown: the person decides again, once.
            let least = |x: &Value| x.as_str().and_then(|s| s.replace(',', "").parse::<f64>().ok());
            let changed = match (least(&sw.get("minReceived").cloned().unwrap_or(Value::Null)), least(&v["quote"]["minReceived"])) {
                (Some(was), Some(is)) if is < was * 0.999 => Some(format!("The price moved: you now get at least {is} {}, not {was}.", sw.get("symbolOut").and_then(|s| s.as_str()).unwrap_or(""))),
                _ => None,
            };
            let last = v["transactions"].as_array().and_then(|t| t.last()).cloned().unwrap_or(Value::Null);
            json_response(StatusCode::OK, &json!({ "to": last["to"], "data": last["data"], "value": last["value"], "fresh": true, "quote": v["quote"], "changed": changed }))
        }
        Err(tools::ToolError(e)) => rest_error(StatusCode::BAD_REQUEST, "rebuild_failed", &e),
    }
}

/// POST /api/v1/sign/option/{token}/{step}: the firm price the signer's browser got for an option sale, checked and run dry.
async fn sign_option(State(app): State<App>, h: HeaderMap, Path((token, step)): Path<(String, usize)>, axum::Json(quote): axum::Json<Value>) -> Response {
    if let Err(wait) = take_limited(&app, &format!("option:{}", client_ip(&h)), 20) {
        return rest_error(StatusCode::TOO_MANY_REQUESTS, "rate_limited", &format!("Too many tries. Wait {wait}s."));
    }
    let signlink::Opened::Ok(plan) = signlink::open(&token) else { return rest_error(StatusCode::BAD_REQUEST, "invalid_link", "Not a valid sign link.") };
    match options::fresh(&app.http, &plan, step, &quote).await {
        Ok(v) => json_response(StatusCode::OK, &v),
        Err(tools::ToolError(e)) => rest_error(StatusCode::BAD_REQUEST, "rebuild_failed", &e),
    }
}

/// GET /api/v1/sign/rest/{token}: what is left of a bundle's link, built again from the chain as it is now.
async fn sign_rest(State(app): State<App>, h: HeaderMap, Path(token): Path<String>) -> Response {
    if let Err(wait) = take_limited(&app, &format!("rest:{}", client_ip(&h)), 30) {
        return rest_error(StatusCode::TOO_MANY_REQUESTS, "rate_limited", &format!("Too many tries. Wait {wait}s."));
    }
    let status = match run_tool_now(&app, "sign_status", &Map::from_iter([("signLink".to_string(), json!(token))])).await {
        Ok(s) => s,
        Err(tools::ToolError(e)) => return rest_error(StatusCode::BAD_REQUEST, "invalid_link", &e),
    };
    let Some(snap) = snapshot_now(&app).await else { return rest_error(StatusCode::SERVICE_UNAVAILABLE, "starting", "BTB is starting. Try again in a moment.") };
    let ctx = tools::Ctx { snap: &snap, http: &app.http, convex: &app.convex, index: &app.index, rates: &app.rates, catalog: &app.catalog, tokens: &app.tokens, signed: &app.signed };
    match bundle::refresh(&token, &status, &ctx).await {
        Ok(v) => json_response(StatusCode::OK, &v),
        Err(tools::ToolError(e)) => rest_error(StatusCode::BAD_REQUEST, "rebuild_failed", &e),
    }
}

async fn sign_read(State(app): State<App>, Path(id): Path<String>) -> Response {
    let steps = app.signed.lock().ok().and_then(|m| m.get(&id.to_lowercase()).cloned()).unwrap_or_default();
    json_response(StatusCode::OK, &json!({
        "id": id.to_lowercase(),
        "steps": steps.iter().map(|(s, h, t)| json!({ "step": s, "hash": h, "reportedAt": t })).collect::<Vec<_>>(),
    }))
}

#[cfg(test)]
mod feed_cache_tests {
    use std::time::{Duration, Instant};

    #[test]
    fn numbers_in_a_link_reach_the_tool_as_numbers() {
        let q = super::HashMap::from([("amountSaero".to_string(), "1000".to_string()), ("chain".to_string(), "base".to_string())]);
        let a = super::rest_args("aero_allocate", &q, &[]);
        assert!(a["amountSaero"].is_number() && a["chain"] == "base", "{a:?}");
    }

    #[test]
    fn feed_answers_kept_until_a_feed_refreshes() {
        let g = super::feedgen::current();
        let old = Instant::now() - Duration::from_secs(300);
        assert!(super::ttl_ready_ok("compare_yield", old, g), "5 minutes, no new feed data: kept");
        assert!(!super::ttl_ready_ok("btb_rewards", old, g), "other tools keep 60 s");
        assert!(super::ttl_ready_ok("btb_rewards", Instant::now(), g));
        assert!(!super::ttl_ready_ok("compare_yield", Instant::now() - Duration::from_secs(700), g), "10 minute limit");
        super::feedgen::bump();
        assert!(!super::ttl_ready_ok("compare_yield", old, g), "a feed refreshed: rebuilt");
    }
}

/// MCP protocol versions this server speaks, newest first.
pub const MCP_VERSIONS: [&str; 4] = ["2026-07-28", "2025-11-25", "2025-06-18", "2025-03-26"];

/// The version to answer `initialize` with: the client's own when this server speaks it, else the latest one that has a
/// handshake (2026-07-28 has none, see mcpmodern.rs); the client then decides whether it can go on.
pub fn mcp_version(asked: Option<&str>) -> &'static str {
    asked.and_then(|v| MCP_VERSIONS[1..].iter().find(|x| **x == v).copied()).unwrap_or("2025-11-25")
}

#[cfg(test)]
mod caller_tests {
    use super::*;

    #[test]
    fn a_caller_cannot_name_its_own_address() {
        let secret = Some("0123456789abcdef");
        let mut h = HeaderMap::new();
        h.insert("cf-connecting-ip", "1.2.3.4".parse().unwrap());
        assert_eq!(caller_address(&h, None), "1.2.3.4");
        assert_eq!(caller_address(&h, secret), "direct");
        h.insert("x-btb-edge", "0123456789abcdeX".parse().unwrap());
        assert_eq!(caller_address(&h, secret), "direct");
        h.insert("x-btb-edge", "0123456789abcdef".parse().unwrap());
        assert_eq!(caller_address(&h, secret), "1.2.3.4");
    }

    #[test]
    fn one_connection_is_one_caller() {
        let l = |s: &str| one_line(s.into());
        assert_eq!(l("2001:db8:1:2::1"), l("2001:db8:1:2:ffff:1:2:3"));
        assert_ne!(l("2001:db8:1:2::1"), l("2001:db8:1:3::1"));
        assert_eq!(l("::ffff:1.2.3.4"), "1.2.3.4");
        assert_eq!((l("1.2.3.4"), l("direct")), ("1.2.3.4".into(), "direct".into()));
    }
}

#[cfg(test)]
mod mcp_get_tests {
    use super::*;

    async fn ask(accept: &'static str) -> Response {
        let mut h = HeaderMap::new();
        h.insert("accept", axum::http::HeaderValue::from_static(accept));
        mcp_get(h).await
    }

    #[tokio::test]
    async fn people_get_the_guide_and_clients_get_405() {
        let r = ask("text/html,application/xhtml+xml,*/*;q=0.8").await;
        assert_eq!((r.status(), r.headers()["location"].to_str().unwrap()), (StatusCode::FOUND, "/developers#connect"));
        for a in ["text/event-stream", "application/json, text/event-stream", "*/*", "text/html, text/event-stream"] {
            assert_eq!(ask(a).await.status(), StatusCode::METHOD_NOT_ALLOWED, "{a}");
        }
    }
}
