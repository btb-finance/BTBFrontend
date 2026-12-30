//! PSX Lens, merged into the BTB API (2026-12): Pakistan Stock Exchange data, its collectors, routes and accounts.
//! Ported from github.com/btb-finance/psxlens (convex/ on Cloudflare Workers + D1), which this replaces.

pub mod parse;
mod bars;
pub mod store;
pub mod calendar;
pub mod mktsummary;
pub mod validate;
pub mod metrics;
pub mod research;
pub mod beta;
pub mod render;
pub mod technicals;
pub mod explain;
pub mod accounts;
pub mod api_market;
pub mod api_stocks;
pub mod ingest;
pub mod eodcheck;
pub mod web;
pub mod edge;
pub mod widget;

use axum::{extract::Request, response::Response, Router};

/// Every PSX /v1 data and account route (served on every host; rate limited by edge::limit).
pub fn data_routes(app: &crate::App) -> Router<crate::App> {
    api_market::routes()
        .merge(api_stocks::routes())
        .merge(widget::routes())
        // Public market and stock answers are shared through one cache (edgecache.rs), inside the rate limit.
        .layer(axum::middleware::from_fn(crate::edgecache::api))
        .merge(accounts::routes())
        .layer(axum::middleware::from_fn_with_state(app.clone(), edge::limit))
        .merge(admin_routes())
}

static HTTP: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();

/// A symbol PSX Lens has not seen: fetch its company page once (api_stocks rate limits these).
fn discover(symbol: &str) {
    let (Some(http), symbol) = (HTTP.get().cloned(), symbol.to_string()) else { return };
    tokio::spawn(async move {
        let _ = ingest::run_job(&http, "companiesRefresh", &serde_json::json!({ "symbols": [symbol], "limit": 1 })).await;
    });
}

/// Loads PSX data into memory, creates the account tables, starts the collectors (only with PSX_INGEST=1).
pub async fn init(app: &crate::App) {
    store::open(app.index.db.clone()).await;
    if let Some(db) = &app.index.db {
        accounts::init(db).await;
        // Used and expired sign-in codes go once a day.
        let db = db.clone();
        tokio::spawn(async move {
            loop {
                match accounts::prune_codes(&db).await {
                    Ok(n) if n > 0 => tracing::info!(codes = n, "psx: old sign-in codes deleted"),
                    Ok(_) => {}
                    Err(_) => tracing::warn!("psx: could not delete old sign-in codes"),
                }
                tokio::time::sleep(std::time::Duration::from_hours(24)).await;
            }
        });
    }
    let _ = HTTP.set(app.http.clone());
    api_stocks::set_discover_hook(discover);
    let classified = ingest::classify_companies().await;
    if classified["fixed"].as_u64().unwrap_or(0) > 0 {
        tracing::info!(fixed = %classified["fixed"], "psx: reclassified stored companies on startup");
    }
    seed_dividends().await;
    tokio::spawn(seed_market());
    ingest::start(app.http.clone());
}

/// PSX Lens's market data from before it moved here (price history from 2024, companies, announcements, financials, news,
/// index history), bundled with the program: no account data, only public market tables. If the live store is missing any of it,
/// it is filled in once at start, in the background. Rows already stored are never overwritten (what the collectors wrote
/// since is newer), and a marker row stops it running again.
const MARKET_SEED: &[u8] = include_bytes!("../../data/psx_market_seed.sql.gz");
const MARKET_SEED_KEY: &str = "seed_market_v1";

async fn seed_market() {
    if store::get("dataset_freshness", MARKET_SEED_KEY).is_some() {
        fill_companies_from_seed().await;
        return;
    }
    let started = std::time::Instant::now();
    let (tx, mut rx) = tokio::sync::mpsc::channel::<(String, Vec<serde_json::Value>)>(4);
    // Read and parse on a blocking thread, handing over batches of new rows.
    let reader = tokio::task::spawn_blocking(move || {
        use std::io::BufRead;
        let lines = std::io::BufReader::with_capacity(1 << 20, flate2::read::GzDecoder::new(MARKET_SEED)).lines();
        let mut batches: std::collections::HashMap<String, Vec<serde_json::Value>> = std::collections::HashMap::new();
        for line in lines.map_while(Result::ok) {
            let Some((table, doc)) = store::parse_d1_line(&line) else { continue };
            let Some(key) = store::key_of(&table, &doc) else { continue };
            if store::get(&table, &key).is_some() {
                continue;
            }
            let b = batches.entry(table.clone()).or_default();
            b.push(doc);
            if b.len() >= 5000 && tx.blocking_send((table.clone(), std::mem::take(b))).is_err() {
                return;
            }
        }
        for (table, docs) in batches {
            if !docs.is_empty() && tx.blocking_send((table, docs)).is_err() {
                return;
            }
        }
    });
    let mut added: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    while let Some((table, docs)) = rx.recv().await {
        *added.entry(table.clone()).or_default() += store::put(&table, docs).await;
    }
    let _ = reader.await;
    store::put("dataset_freshness", vec![serde_json::json!({ "dataset": MARKET_SEED_KEY, "status": "fresh", "updated_at": chrono::Utc::now().to_rfc3339(), "retrieved_at": chrono::Utc::now().to_rfc3339(), "note": "bundled market data loaded once" })]).await;
    tracing::info!(secs = started.elapsed().as_secs(), added = ?added, "psx: loaded the bundled market data");
    if added.get("companies").copied().unwrap_or(0) > 0 {
        let _ = ingest::classify_companies().await;
    }
    fill_companies_from_seed().await;
    // Liquidity, drawdowns and 52 week ranges read the history that just arrived.
    if added.get("daily_prices").copied().unwrap_or(0) > 0 {
        let _ = ingest::recompute_screener_batch().await;
    }
}

const COMPANY_FILL_KEY: &str = "seed_company_fill_v1";

/// Empty company fields filled from the bundled copy, once.
///
/// On the first start here, a startup job created a company for every symbol in the latest end of day file while the
/// bundled data was still loading. Those rows had only the file's short name: no sector, share count or profile. The
/// seed then skipped them because the key existed, so most companies had no sector and the sector board showed one
/// (2026-12-14). This fills each field that is empty with the bundled value and never replaces a value already held,
/// then rebuilds the screener and sector figures that read them.
async fn fill_companies_from_seed() {
    if store::get("dataset_freshness", COMPANY_FILL_KEY).is_some() {
        return;
    }
    let docs = tokio::task::spawn_blocking(|| {
        use std::io::BufRead;
        let lines = std::io::BufReader::with_capacity(1 << 20, flate2::read::GzDecoder::new(MARKET_SEED)).lines();
        let mut out: Vec<serde_json::Value> = Vec::new();
        for line in lines.map_while(Result::ok) {
            if !line.starts_with("INSERT INTO \"companies\"") {
                continue;
            }
            let Some((_, seed)) = store::parse_d1_line(&line) else { continue };
            let Some(key) = store::key_of("companies", &seed) else { continue };
            let Some(cur) = store::get("companies", &key) else { continue };
            if let Some(filled) = fill_nulls(&cur, &seed) {
                out.push(filled);
            }
        }
        out
    })
    .await
    .unwrap_or_default();
    let filled = store::put("companies", docs).await;
    tracing::info!(filled, "psx: filled empty company fields from the bundled copy");
    if filled > 0 {
        let now = chrono::Utc::now().to_rfc3339();
        let _ = ingest::recompute_screener_batch().await;
        let _ = ingest::rebuild_sectors(&now).await;
    }
    store::put("dataset_freshness", vec![serde_json::json!({ "dataset": COMPANY_FILL_KEY, "status": "fresh", "updated_at": chrono::Utc::now().to_rfc3339(), "retrieved_at": chrono::Utc::now().to_rfc3339(), "note": format!("{filled} companies had empty fields filled from the bundled copy") })]).await;
}

/// `cur` with every null or missing field taken from `seed`; None when nothing would change.
fn fill_nulls(cur: &serde_json::Value, seed: &serde_json::Value) -> Option<serde_json::Value> {
    let (Some(c), Some(sd)) = (cur.as_object(), seed.as_object()) else { return None };
    let mut out = c.clone();
    let mut changed = false;
    for (k, v) in sd {
        if v.is_null() || k.starts_with('_') {
            continue;
        }
        let empty = match out.get(k) {
            None | Some(serde_json::Value::Null) => true,
            Some(serde_json::Value::String(x)) => x.is_empty(),
            _ => false,
        };
        if empty {
            out.insert(k.clone(), v.clone());
            changed = true;
        }
    }
    changed.then_some(serde_json::Value::Object(out))
}

/// The dividends and corporate actions PSX Lens recorded up to 2026-09-08 (from its old database), kept with the program. PSX's own
/// payouts listing stopped answering in late August 2026, so without them every dividend figure (trailing dividends per share,
/// yields, five year history) comes back empty. Loaded once, when the dividends table is empty or nearly empty; the collectors
/// add new payouts on top. Rows already stored are kept (a payout is only written when its key is not there yet).
const DIVIDEND_SEED: &str = include_str!("../../data/psx_dividends.sql");

async fn seed_dividends() {
    if store::count("dividends") >= 200 {
        return;
    }
    let (mut dividends, mut actions) = (Vec::new(), Vec::new());
    for line in DIVIDEND_SEED.lines() {
        let Some((table, doc)) = store::parse_d1_line(line) else { continue };
        let key = store::key_of(&table, &doc);
        if key.as_deref().is_some_and(|k| store::get(&table, k).is_some()) {
            continue;
        }
        match table.as_str() {
            "dividends" => dividends.push(doc),
            "corporate_actions" => actions.push(doc),
            _ => {}
        }
    }
    let (d, a) = (store::put("dividends", dividends).await, store::put("corporate_actions", actions).await);
    tracing::info!(dividends = d, corporate_actions = a, "psx: seeded dividends from the bundled copy");
}

#[cfg(test)]
mod seed_tests {
    #[test]
    fn the_market_seed_parses_and_has_no_accounts() {
        use std::io::BufRead;
        let mut counts: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
        for line in std::io::BufReader::new(flate2::read::GzDecoder::new(super::MARKET_SEED)).lines().map_while(Result::ok) {
            let (t, doc) = super::store::parse_d1_line(&line).expect("every line parses");
            assert!(super::store::key_of(&t, &doc).is_some(), "{t} row has a key");
            *counts.entry(t).or_default() += 1;
        }
        assert_eq!(counts["daily_prices"], 535_668);
        assert_eq!(counts["companies"], 809);
        for secret in ["users", "sessions", "api_keys", "linked_accounts", "portfolios", "portfolio_transactions", "oauth_codes"] {
            assert!(!counts.contains_key(secret), "{secret} must not be bundled");
        }
    }

    #[test]
    fn the_bundled_seed_parses() {
        let (mut d, mut a, mut other) = (0, 0, 0);
        for line in super::DIVIDEND_SEED.lines() {
            match super::store::parse_d1_line(line) {
                Some((t, doc)) if t == "dividends" && super::store::key_of(&t, &doc).is_some() => d += 1,
                Some((t, doc)) if t == "corporate_actions" && super::store::key_of(&t, &doc).is_some() => a += 1,
                _ => other += 1,
            }
        }
        assert_eq!((d, a, other), (631, 7, 0));
    }
}

/// Which PSX Lens site a request is for, by its host.
#[derive(Clone, Copy, PartialEq)]
pub enum Site {
    Web,
    Api,
    Other,
}

pub fn site_of(req: &Request) -> Site {
    let h = req.headers();
    let host = h.get("x-forwarded-host").or_else(|| h.get("host")).and_then(|v| v.to_str().ok()).unwrap_or("").split(':').next().unwrap_or("").to_lowercase();
    match host.as_str() {
        // *.localhost resolves to this machine in browsers: local previews of the two sites.
        "psxlens.com" | "www.psxlens.com" | "psxlens.localhost" => Site::Web,
        "api.psxlens.com" | "api.psxlens.localhost" => Site::Api,
        _ => Site::Other,
    }
}

/// Paths the api.psxlens.com edge answers itself (the rest of that host is the shared /v1 API).
pub fn edge_path(path: &str) -> bool {
    matches!(path, "/" | "/robots.txt" | "/health" | "/ready" | "/v1/edge" | "/llms.txt" | "/docs" | "/openapi.json" | "/v1/ai/openapi.json" | "/v1/ai/tools" | "/v1/ai/search" | "/mcp" | "/mcp/portfolio" | "/internal/trigger-refresh")
        || path.starts_with("/.well-known/")
}

/// One URL per page on the website: where a request should be sent instead, or None to serve it.
///
/// Search Console showed what happens without this: www.psxlens.com answered every page with a 200, so Google
/// crawled the whole site twice and filed the www copies as "alternate page with proper canonical", and old links
/// (/stock/X, /privacy-policy, /screener/) that the Next.js app used to redirect became 404s. Runs before the edge
/// cache, whose key has no host, so a redirect meant for www can never be served on the apex.
pub fn web_redirect(host: &str, path: &str, query: Option<&str>) -> Option<String> {
    let www = host == "www.psxlens.com";
    let mut q = query.filter(|q| !q.is_empty()).map(str::to_string);
    let trimmed = if path.len() > 1 { path.trim_end_matches('/') } else { path };
    let trimmed = if trimmed.is_empty() { "/" } else { trimmed };
    let segs: Vec<&str> = trimmed.split('/').skip(1).collect();
    let moved: Option<String> = match segs.as_slice() {
        ["stock"] => Some("/screener".into()),
        ["stock", sym, rest @ ..] => Some(format!("/stocks/{}{}", sym.to_uppercase(), rest.iter().map(|s| format!("/{s}")).collect::<String>())),
        ["research"] => {
            let sym = q.as_deref().and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("symbol="))).filter(|s| !s.is_empty()).map(str::to_uppercase);
            q = None;
            Some(sym.map(|s| format!("/stocks/{s}")).unwrap_or_else(|| "/screener".into()))
        }
        ["disclaimer"] => Some("/terms#disclaimer".into()),
        ["privacy-policy"] => Some("/privacy".into()),
        ["about-us"] => Some("/about".into()),
        ["contact-us"] => Some("/contact".into()),
        ["stocks", sym, ..] if sym.chars().any(|c| c.is_ascii_lowercase()) => Some(segs.iter().enumerate().map(|(i, s)| if i == 1 { format!("/{}", s.to_uppercase()) } else { format!("/{s}") }).collect()),
        _ => None,
    };
    if !www && moved.is_none() && trimmed == path {
        return None;
    }
    let target = moved.unwrap_or_else(|| trimmed.to_string());
    let q = q.map(|q| format!("?{q}")).unwrap_or_default();
    // A fragment must come after the query.
    Some(match target.split_once('#') {
        Some((p, f)) => format!("https://psxlens.com{p}{q}#{f}"),
        None => format!("https://psxlens.com{target}{q}"),
    })
}

/// The whole server as one service: psxlens.com gets the PSX website, api.psxlens.com the PSX edge, the rest BTB.
pub fn by_host(main: Router, web_site: Router, edge_site: Router) -> Router {
    Router::new().fallback(move |req: Request| {
        let (main, web_site, edge_site) = (main.clone(), web_site.clone(), edge_site.clone());
        async move {
            use axum::response::IntoResponse;
            use tower::ServiceExt;
            let path = req.uri().path().to_string();
            // One address for the site: www.btb.finance goes to btb.finance, the page and its question kept.
            let named = req.headers().get("x-forwarded-host").or_else(|| req.headers().get("host")).and_then(|v| v.to_str().ok()).unwrap_or("");
            if named.eq_ignore_ascii_case("www.btb.finance") && matches!(*req.method(), axum::http::Method::GET | axum::http::Method::HEAD) {
                let to = format!("https://btb.finance{}", req.uri().path_and_query().map_or("/", |x| x.as_str()));
                return (axum::http::StatusCode::MOVED_PERMANENTLY, [(axum::http::header::LOCATION, to)]).into_response();
            }
            if site_of(&req) == Site::Web && !path.starts_with("/v1/") && matches!(*req.method(), axum::http::Method::GET | axum::http::Method::HEAD) {
                let h = req.headers();
                let host = h.get("x-forwarded-host").or_else(|| h.get("host")).and_then(|v| v.to_str().ok()).unwrap_or("").split(':').next().unwrap_or("").to_lowercase();
                if let Some(to) = web_redirect(&host, &path, req.uri().query()) {
                    return (axum::http::StatusCode::MOVED_PERMANENTLY, [(axum::http::header::LOCATION, to)]).into_response();
                }
            }
            let site = site_of(&req);
            let target = match site {
                Site::Web if !path.starts_with("/v1/") => web_site,
                Site::Api if edge_path(&path) => edge_site,
                _ => main,
            };
            let mut r: Response = target.oneshot(req).await.unwrap_or_else(|e| match e {});
            if site == Site::Api {
                r.headers_mut().insert(
                    axum::http::header::HeaderName::from_static("x-robots-tag"),
                    axum::http::HeaderValue::from_static("noindex, nofollow"),
                );
            }
            r
        }
    })
}

/// Numbers as JavaScript prints them (PSX Lens's clients saw 418, not 418.0): whole floats become integers in place.
pub fn js_numbers_mut(v: &mut serde_json::Value) {
    use serde_json::Value;
    match v {
        Value::Number(n) if n.is_f64() => {
            if let Some(f) = n.as_f64() && f.is_finite() && f.fract() == 0.0 && f.abs() < 9.0e15 {
                *v = Value::from(f as i64);
            }
        }
        Value::Array(a) => {
            for x in a.iter_mut() {
                js_numbers_mut(x);
            }
        }
        Value::Object(m) => {
            for (_, x) in m.iter_mut() {
                js_numbers_mut(x);
            }
        }
        _ => {}
    }
}

pub fn js_numbers(mut v: serde_json::Value) -> serde_json::Value {
    js_numbers_mut(&mut v);
    v
}

/// PSX Lens account tables of a D1 export and their tables here (columns are named like the doc fields).
const ACCOUNT_TABLES: &[(&str, &str)] = &[
    ("users", "psx_users"), ("sessions", "psx_sessions"), ("api_keys", "psx_api_keys"), ("linked_accounts", "psx_linked_accounts"),
    ("oauth_clients", "psx_oauth_clients"), ("oauth_codes", "psx_oauth_codes"), ("email_codes", "psx_email_codes"), ("portfolios", "psx_portfolios"),
    ("watchlist", "psx_watchlist"), ("portfolio_transactions", "psx_portfolio_transactions"), ("api_usage", "psx_api_usage"),
];

/// Imports a whole PSX Lens D1 export: data into store, accounts into the psx_* tables (existing rows kept).
/// Rows are written in batches of 5,000 as they are read, so memory stays small.
pub async fn import_d1(db: Option<&sqlx::PgPool>, sql: &str) -> serde_json::Value {
    use std::collections::{BTreeMap, HashMap};
    let mut data: BTreeMap<String, usize> = BTreeMap::new();
    let mut batch: HashMap<String, Vec<serde_json::Value>> = HashMap::new();
    let mut account_rows: HashMap<String, Vec<serde_json::Value>> = HashMap::new();
    for line in sql.lines() {
        let Some((t, d)) = store::parse_d1_line(line) else { continue };
        if ACCOUNT_TABLES.iter().any(|(s, _)| *s == t) {
            account_rows.entry(t).or_default().push(d);
            continue;
        }
        let b = batch.entry(t.clone()).or_default();
        b.push(d);
        if b.len() >= 5000 {
            let docs = std::mem::take(b);
            *data.entry(t.clone()).or_default() += store::put(&t, docs).await;
        }
    }
    for (t, docs) in batch {
        if !docs.is_empty() {
            *data.entry(t.clone()).or_default() += store::put(&t, docs).await;
        }
    }
    let mut accounts = serde_json::Map::new();
    if let Some(db) = db {
        for (src, dst) in ACCOUNT_TABLES {
            let Some(docs) = account_rows.get(*src) else { continue };
            let (mut ok, mut failed) = (0usize, 0usize);
            // Names come from the fixed list above, never from the request.
            let q = format!("INSERT INTO {dst} SELECT * FROM jsonb_populate_record(NULL::{dst}, $1) ON CONFLICT DO NOTHING");
            for d in docs {
                // Assistants that registered themselves (ChatGPT, Claude, Cursor) have rows without the newer columns, and the
                // generic insert leaves those null where the table wants a list, so this table is written column by column.
                let res = if *src == "oauth_clients" { insert_oauth_client(db, d).await } else { sqlx::query(sqlx::AssertSqlSafe(q.clone())).bind(d).execute(db).await.map(|_| ()) };
                match res {
                    Ok(_) => ok += 1,
                    Err(e) => {
                        failed += 1;
                        if failed <= 3 {
                            tracing::warn!(error = %e, table = dst, "psx account import");
                        }
                    }
                }
            }
            accounts.insert((*src).into(), serde_json::json!({ "imported": ok, "failed": failed }));
        }
    }
    serde_json::json!({ "data": data, "accounts": accounts, "database": db.is_some() })
}

fn text_list(v: &serde_json::Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

/// One OAuth client row of a D1 export; missing lists become empty and existing clients are kept.
async fn insert_oauth_client(db: &sqlx::PgPool, d: &serde_json::Value) -> Result<(), sqlx::Error> {
    let s = |k: &str| d[k].as_str().map(String::from);
    let (Some(id), Some(name)) = (s("client_id"), s("client_name")) else { return Ok(()) };
    sqlx::query(
        "INSERT INTO psx_oauth_clients (client_id, client_name, redirect_uris, created_at, owner_user_id, website, deleted_at, publishable_key, secret_key_hash, secret_key_prefix, google_client_ids, user_limit) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(name)
    .bind(text_list(&d["redirect_uris"]))
    .bind(s("created_at").unwrap_or_default())
    .bind(s("owner_user_id"))
    .bind(s("website"))
    .bind(s("deleted_at"))
    .bind(s("publishable_key"))
    .bind(s("secret_key_hash"))
    .bind(s("secret_key_prefix"))
    .bind(text_list(&d["google_client_ids"]))
    .bind(d["user_limit"].as_i64().map(|n| n as i32))
    .execute(db)
    .await
    .map(|_| ())
}

/// POST /internal/import-d1 (header x-ingest-secret = INGEST_SECRET): body is the D1 export SQL, gzip or plain.
pub fn admin_routes() -> Router<crate::App> {
    use axum::{body::Bytes, extract::State, http::{HeaderMap, StatusCode}, response::IntoResponse, routing::post};
    Router::new()
        .route(
            "/internal/import-d1",
            post(|State(app): State<crate::App>, h: HeaderMap, body: Bytes| async move {
                let want = std::env::var("INGEST_SECRET").unwrap_or_default();
                let got = h.get("x-ingest-secret").and_then(|v| v.to_str().ok()).unwrap_or("");
                if want.len() < 8 || got.len() != want.len() || got.bytes().zip(want.bytes()).fold(0u8, |a, (x, y)| a | (x ^ y)) != 0 {
                    return (StatusCode::UNAUTHORIZED, "bad secret").into_response();
                }
                let text = if body.starts_with(&[0x1f, 0x8b]) {
                    use std::io::Read;
                    let mut s = String::new();
                    if flate2::read::GzDecoder::new(&body[..]).read_to_string(&mut s).is_err() {
                        return (StatusCode::BAD_REQUEST, "bad gzip").into_response();
                    }
                    s
                } else {
                    String::from_utf8_lossy(&body).into_owned()
                };
                let r = import_d1(app.index.db.as_ref(), &text).await;
                (StatusCode::OK, [("content-type", "application/json")], r.to_string()).into_response()
            }),
        )
        .layer(axum::extract::DefaultBodyLimit::max(400 * 1024 * 1024))
}

#[cfg(test)]
mod fill_tests {
    use serde_json::json;

    #[test]
    fn fills_only_empty_fields() {
        let cur = json!({"symbol": "AABS", "name": "Al-Abbas Sugar", "sector_id": null, "sector_name": "", "shares_outstanding": null, "kse100": false});
        let seed = json!({"symbol": "AABS", "name": "Al-Abbas Sugar Mills Limited", "sector_id": "sugar-allied-industries", "sector_name": "SUGAR & ALLIED INDUSTRIES", "shares_outstanding": 17360000, "kse100": true, "description": null});
        let out = super::fill_nulls(&cur, &seed).unwrap();
        assert_eq!(out["name"], "Al-Abbas Sugar");
        assert_eq!(out["sector_id"], "sugar-allied-industries");
        assert_eq!(out["sector_name"], "SUGAR & ALLIED INDUSTRIES");
        assert_eq!(out["shares_outstanding"], 17360000);
        assert_eq!(out["kse100"], false);
        assert!(out["description"].is_null());
        assert_eq!(super::fill_nulls(&out, &seed), None);
    }
}

#[cfg(test)]
mod redirect_tests {
    use super::web_redirect as r;

    #[test]
    fn www_goes_to_the_apex_with_path_and_query() {
        assert_eq!(r("www.psxlens.com", "/", None).as_deref(), Some("https://psxlens.com/"));
        assert_eq!(r("www.psxlens.com", "/screener", Some("w=pays")).as_deref(), Some("https://psxlens.com/screener?w=pays"));
        assert_eq!(r("www.psxlens.com", "/stock/ogdc", None).as_deref(), Some("https://psxlens.com/stocks/OGDC"));
    }

    #[test]
    fn canonical_apex_urls_are_served() {
        assert_eq!(r("psxlens.com", "/", None), None);
        assert_eq!(r("psxlens.com", "/stocks/OGDC", Some("range=1y")), None);
        assert_eq!(r("psxlens.com", "/stocks/OGDC/dividends", None), None);
        assert_eq!(r("psxlens.com", "/logos/ogdc.png", None), None);
    }

    #[test]
    fn old_links_and_variants_redirect() {
        assert_eq!(r("psxlens.com", "/screener/", None).as_deref(), Some("https://psxlens.com/screener"));
        assert_eq!(r("psxlens.com", "/stock", None).as_deref(), Some("https://psxlens.com/screener"));
        assert_eq!(r("psxlens.com", "/stock/OGDC/dividends", None).as_deref(), Some("https://psxlens.com/stocks/OGDC/dividends"));
        assert_eq!(r("psxlens.com", "/research", Some("symbol=ppl")).as_deref(), Some("https://psxlens.com/stocks/PPL"));
        assert_eq!(r("psxlens.com", "/research", None).as_deref(), Some("https://psxlens.com/screener"));
        assert_eq!(r("psxlens.com", "/disclaimer", None).as_deref(), Some("https://psxlens.com/terms#disclaimer"));
        assert_eq!(r("psxlens.com", "/privacy-policy", None).as_deref(), Some("https://psxlens.com/privacy"));
        assert_eq!(r("psxlens.com", "/about-us", None).as_deref(), Some("https://psxlens.com/about"));
        assert_eq!(r("psxlens.com", "/contact-us/", None).as_deref(), Some("https://psxlens.com/contact"));
        assert_eq!(r("psxlens.com", "/stocks/to", None).as_deref(), Some("https://psxlens.com/stocks/TO"));
        assert_eq!(r("psxlens.com", "/stocks/ogdc/dividends", Some("a=1")).as_deref(), Some("https://psxlens.com/stocks/OGDC/dividends?a=1"));
    }
}
